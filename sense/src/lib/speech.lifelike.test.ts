import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SAMPLE_RATE } from "./pcmPlayer";

type Args = { id: number; text: string; lang: string };
type Call = Args & {
  audio: (seconds: number) => void;
  done: (engine?: "lifelike" | "system", reason?: string | null) => void;
  fail: (message: string) => void;
};

const backend = vi.hoisted(() => ({ calls: [] as unknown[], stopped: [] as number[] }));
const calls = backend.calls as Call[];

vi.mock("./ipc", () => ({
  api: {
    speakText: (args: Args, onAudio: (pcm: ArrayBuffer) => void) =>
      new Promise((resolve, reject) => {
        backend.calls.push({
          ...args,
          audio: (seconds: number) => onAudio(new Int16Array(seconds * 24_000).fill(16_384).buffer),
          done: (engine = "lifelike", reason = null) => resolve({ engine, reason }),
          fail: (message: string) => reject(message),
        });
      }),
    stopSpeech: async (id: number) => void backend.stopped.push(id),
  },
}));

/** 时钟跟着假定时器走的 AudioContext；`running` 为 false 时时钟不走（声音设备出了问题） */
class FakeContext {
  static last: FakeContext;
  static broken = false;
  running = false;
  sources: Array<{ at: number; samples: Float32Array<ArrayBufferLike>; stopped: boolean }> = [];
  destination = {};
  private origin = Date.now();
  constructor(readonly options: { sampleRate: number }) {
    FakeContext.last = this;
  }
  get currentTime() {
    return FakeContext.broken ? 0 : (Date.now() - this.origin) / 1_000;
  }
  async resume() {
    this.running = true;
  }
  async suspend() {
    this.running = false;
  }
  createBuffer(_channels: number, length: number, rate: number) {
    const samples = new Float32Array(length);
    return { duration: length / rate, getChannelData: () => samples };
  }
  createBufferSource() {
    const record = { at: -1, samples: new Float32Array() as Float32Array<ArrayBufferLike>, stopped: false };
    this.sources.push(record);
    return {
      set buffer(value: { getChannelData: () => Float32Array }) {
        record.samples = value.getChannelData();
      },
      onended: null,
      connect: () => {},
      start: (at: number) => void (record.at = at),
      stop: () => void (record.stopped = true),
    };
  }
}

class FakeUtterance {
  lang = "";
  onend: (() => void) | null = null;
  onerror: ((event: { error: string }) => void) | null = null;
  constructor(readonly text: string) {}
}
const synth = {
  spoken: [] as FakeUtterance[],
  voices: [{ lang: "en-GB" }, { lang: "zh-CN" }, { lang: "fr-FR" }],
  getVoices: () => synth.voices,
  speak: (utterance: FakeUtterance) => void synth.spoken.push(utterance),
  cancel: () => {},
};

let useSpeech: typeof import("./speech").useSpeech;
const state = () => useSpeech.getState();
const flush = () => vi.advanceTimersByTimeAsync(0);
const toggle = async (id: string, text: string, lang = "en") => {
  state().toggle(id, text, lang);
  await flush();
};

beforeEach(async () => {
  vi.useFakeTimers();
  vi.resetModules();
  calls.length = 0;
  backend.stopped.length = 0;
  synth.spoken = [];
  synth.voices = [{ lang: "en-GB" }, { lang: "zh-CN" }, { lang: "fr-FR" }];
  FakeContext.broken = false;
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  vi.stubGlobal("AudioContext", FakeContext);
  vi.stubGlobal("speechSynthesis", synth);
  vi.stubGlobal("SpeechSynthesisUtterance", FakeUtterance);
  ({ useSpeech } = await import("./speech"));
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("真人声音", () => {
  it("收到第一声就开始放，不等整段；放完按钮复位，声音设备歇下", async () => {
    await toggle("a", " She replied again. ");
    expect(calls[0]).toMatchObject({ text: "She replied again.", lang: "en" });
    expect(state()).toMatchObject({ speaking: "a", loading: true });

    calls[0].audio(1);
    expect(state().loading).toBe(false);
    calls[0].audio(1);
    calls[0].done();
    const { sources, options } = FakeContext.last;
    expect(options.sampleRate).toBe(SAMPLE_RATE);
    expect(sources[0].samples[0]).toBeCloseTo(0.5);
    expect(sources[1].at).toBeCloseTo(sources[0].at + 1); // 两片之间没有缝，也不重叠

    await vi.advanceTimersByTimeAsync(1_900);
    expect(state().speaking).toBe("a"); // 收完了不等于放完了
    await vi.advanceTimersByTimeAsync(1_000);
    expect(state()).toMatchObject({ speaking: null, problem: null });
    expect(FakeContext.last.running).toBe(false);
    expect(synth.spoken).toHaveLength(0);
  });

  it("英文整理过再发；别的语言原样发", async () => {
    await toggle("a", "It costs $200.");
    await toggle("b", "这条裙子卖 $200。", "zh");
    expect(calls.map((call) => call.text)).toEqual(["It costs 200 dollars.", "这条裙子卖 $200。"]);
  });

  it("再点一次：声音停、请求也停，迟到的声音不放", async () => {
    await toggle("a", "hello");
    calls[0].audio(1);
    await toggle("a", "hello");
    expect(backend.stopped).toEqual([calls[0].id]);
    expect(FakeContext.last.sources[0].stopped).toBe(true);
    calls[0].audio(1);
    calls[0].done();
    await flush();
    expect(FakeContext.last.sources).toHaveLength(1);
    expect(state().speaking).toBeNull();
  });

  it("换一段：上一段迟到的声音、结束、报错都不影响下一段；编号一直变大", async () => {
    await toggle("a", "first");
    await toggle("b", "second");
    expect(calls[1].id).toBeGreaterThan(calls[0].id);
    calls[0].audio(1);
    calls[0].fail("断了");
    await flush();
    expect(state()).toMatchObject({ speaking: "b", loading: true, problem: null });
    expect(synth.spoken).toHaveLength(0);
    calls[1].audio(1);
    expect(FakeContext.last.sources).toHaveLength(1);
  });

  it("长文分段取：快听完了才取下一段，中途停下就不再取", async () => {
    const text = Array.from({ length: 60 }, (_, n) => `This is sentence number ${n} of a long article.`).join(" ");
    await toggle("a", text);
    calls[0].audio(60);
    calls[0].done();
    await vi.advanceTimersByTimeAsync(50_000);
    expect(calls).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(3_000);
    expect(calls).toHaveLength(2);
    calls[1].audio(60);
    calls[1].done();
    await vi.advanceTimersByTimeAsync(10_000);
    state().stop();
    await vi.advanceTimersByTimeAsync(120_000);
    expect(calls).toHaveLength(2);
    expect(text).toContain(calls[1].text);
    expect(calls[0].text.endsWith(".")).toBe(true);
  });
});

/** 三段的长文；第一段收完，放到快该取第二段 */
const startLong = async () => {
  await toggle("a", Array.from({ length: 60 }, (_, n) => `This is sentence number ${n} of a long article.`).join(" "));
  calls[0].audio(20);
  calls[0].done();
  await vi.advanceTimersByTimeAsync(13_000);
  expect(calls).toHaveLength(2);
};

describe("长文中间的一段没取到", () => {
  it("一次失败：趁前面的还没放完再试，接着读，不提示", async () => {
    await startLong();
    calls[1].fail("DeepSeek 的朗读服务正忙");
    await vi.advanceTimersByTimeAsync(1_500);
    expect(calls).toHaveLength(3);
    expect(calls[2].text).toBe(calls[1].text);
    calls[2].audio(20);
    calls[2].done();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(state()).toMatchObject({ speaking: "a", problem: null });
    expect(synth.spoken).toHaveLength(0);
  });

  it("一直失败：前面的放完，剩下的交给系统语音，一句不漏也不从头来", async () => {
    await startLong();
    for (const at of [1, 2, 3]) {
      calls[at].fail("DeepSeek 没接受这段文字");
      expect(synth.spoken).toHaveLength(0);
      await vi.advanceTimersByTimeAsync(at < 3 ? 2_100 : 0);
    }
    expect(calls).toHaveLength(4);
    await vi.advanceTimersByTimeAsync(8_000);
    expect(synth.spoken).toHaveLength(1);
    expect(synth.spoken[0].text.startsWith(calls[1].text)).toBe(true);
    expect(synth.spoken[0].text).toContain("sentence number 59 of");
    expect(synth.spoken[0].text).not.toContain("sentence number 0 of");
    expect(state()).toMatchObject({ speaking: "a", problem: { message: "DeepSeek 没接受这段文字，后面用的是系统语音" } });
  });

  it("前面的快放完了才失败：不再试，马上交给系统语音，别让人对着没声音的按钮等", async () => {
    await startLong();
    await vi.advanceTimersByTimeAsync(6_700);
    calls[1].fail("DeepSeek 的朗读服务没有及时响应");
    await vi.advanceTimersByTimeAsync(1_000);
    expect(calls).toHaveLength(2);
    expect(synth.spoken).toHaveLength(1);
  });

  it("等着再试的时候停掉：不再请求，也不出声", async () => {
    await startLong();
    calls[1].fail("DeepSeek 的朗读服务正忙");
    await vi.advanceTimersByTimeAsync(100);
    state().stop();
    await vi.advanceTimersByTimeAsync(20_000);
    expect(calls).toHaveLength(2);
    expect(synth.spoken).toHaveLength(0);
    expect(state()).toMatchObject({ speaking: null, problem: null });
  });
});

describe("真人声音用不了时", () => {
  it("试听时说明为什么不是选中的声音；平时点喇叭不每次都说", async () => {
    state().toggle("a", "hello", "en", true);
    await flush();
    calls[0].done("system", "还没填 DeepSeek Key");
    await flush();
    expect(state().problem?.message).toBe("还没填 DeepSeek Key，这次用的是系统语音");
    await toggle("b", "hello");
    calls[1].done("system", "还没填 DeepSeek Key");
    await vi.advanceTimersByTimeAsync(100);
    expect(synth.spoken).toHaveLength(2);
    expect(state().problem).toBeNull();
  });

  it("多半会念错的（只有汉字的日语）：不请求，直接用系统语音", async () => {
    synth.voices = [{ lang: "ja-JP" }];
    await toggle("a", "返品", "ja");
    expect(calls).toHaveLength(0);
    expect(synth.spoken[0]).toMatchObject({ text: "返品", lang: "ja" });
    expect(state().problem).toBeNull();
  });

  it("DeepSeek 不会念、或选了系统语音：直接用系统语音，不提示出错", async () => {
    await toggle("a", "Bonjour", "fr");
    calls[0].done("system");
    await flush();
    expect(synth.spoken[0]).toMatchObject({ text: "Bonjour", lang: "fr-FR" });
    expect(state()).toMatchObject({ speaking: "a", loading: false, problem: null });
    synth.spoken[0].onend?.();
    expect(state()).toMatchObject({ speaking: null, problem: null });
  });

  it("一声都没出就失败：换系统语音，并写明原因；读完了提示还在", async () => {
    await toggle("a", "hello");
    calls[0].fail("DeepSeek 余额不足");
    await flush();
    const problem = { id: "a", message: "DeepSeek 余额不足，这次用的是系统语音" };
    expect(synth.spoken[0].text).toBe("hello");
    expect(state()).toMatchObject({ speaking: "a", problem });
    calls[0].audio(1); // 报错之后才到的声音不能和系统语音叠在一起
    expect(FakeContext.last.sources).toHaveLength(0);
    synth.spoken[0].onend?.();
    expect(state()).toMatchObject({ speaking: null, problem });
  });

  it("系统也没有这种语言的声音：两个原因都说", async () => {
    synth.voices = [{ lang: "en-GB" }];
    await toggle("a", "สวัสดี", "th");
    calls[0].fail("连不上 DeepSeek 的朗读服务");
    await flush();
    expect(state().speaking).toBeNull();
    expect(state().problem?.message).toMatch(/^连不上 DeepSeek 的朗读服务；这台 Mac 没有这种语言的语音/);
  });

  it("读到一半断了：收到的放完，再用系统语音把这一段从头读，并写明原因", async () => {
    await toggle("a", "hello");
    calls[0].audio(2);
    calls[0].fail("声音传到一半断了");
    await vi.advanceTimersByTimeAsync(1_000);
    expect(state()).toMatchObject({ speaking: "a", problem: null });
    expect(synth.spoken).toHaveLength(0); // 收到的还在放，不能叠着念
    await vi.advanceTimersByTimeAsync(2_000);
    expect(synth.spoken[0].text).toBe("hello");
    expect(state().problem?.message).toBe("声音传到一半断了，这次用的是系统语音");
  });

  it("声音收到了却放不出来：几秒后说明，按钮不会一直停在「正在读」", async () => {
    FakeContext.broken = true;
    await toggle("a", "hello");
    calls[0].audio(1);
    calls[0].done();
    await vi.advanceTimersByTimeAsync(5_000);
    expect(state()).toMatchObject({ speaking: null, problem: { id: "a", message: expect.stringContaining("声音没放出来") } });
  });

  it("打不开声音设备：也退到系统语音", async () => {
    vi.stubGlobal("AudioContext", class {
      constructor() {
        throw new Error("no device");
      }
    });
    await toggle("a", "hello");
    expect(calls).toHaveLength(0);
    expect(synth.spoken).toHaveLength(1);
    expect(state().problem?.message).toBe("no device，这次用的是系统语音");
  });
});
