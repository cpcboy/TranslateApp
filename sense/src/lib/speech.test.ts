import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { CAPTURE_LANGUAGES } from "./languages";
import { hasVoiceFor, useSpeech, voiceTag } from "./speech";

class FakeUtterance {
  lang = "";
  onend: (() => void) | null = null;
  onerror: ((event: { error: string }) => void) | null = null;
  constructor(readonly text: string) {}
}

const synth = {
  spoken: [] as FakeUtterance[],
  /** 引擎收到的命令，按先后 */
  log: [] as string[],
  voices: [{ lang: "en-US" }, { lang: "zh-CN" }],
  getVoices: () => synth.voices,
  speak: (utterance: FakeUtterance) => {
    synth.spoken.push(utterance);
    synth.log.push(`speak ${utterance.text}`);
  },
  cancel: () => void synth.log.push("cancel"),
};

beforeEach(() => {
  // 上一条用例可能还留着「正在读」和没到点的定时器：先停掉，再从头计
  useSpeech.getState().stop();
  vi.useFakeTimers();
  synth.spoken = [];
  synth.log = [];
  synth.voices = [{ lang: "en-US" }, { lang: "zh-CN" }];
  vi.stubGlobal("speechSynthesis", synth);
  vi.stubGlobal("SpeechSynthesisUtterance", FakeUtterance);
  useSpeech.setState({ speaking: null, problem: null });
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

const toggle = (id: string, text: string, lang = "en") => useSpeech.getState().toggle(id, text, lang);

describe("朗读：一次只读一段", () => {
  it("按语言选声，读完复位", () => {
    toggle("a", " She replied again. ");
    expect(synth.spoken[0]).toMatchObject({ text: "She replied again.", lang: "en-GB" });
    expect(useSpeech.getState().speaking).toBe("a");
    synth.spoken[0].onend?.();
    expect(useSpeech.getState().speaking).toBeNull();
  });

  it("正在读时再点一次：停，不重新读", () => {
    toggle("a", "hello");
    synth.log = []; // 开始读之前也会 cancel 一次，只看第二次点击做了什么
    toggle("a", "hello");
    expect(synth.log).toEqual(["cancel"]);
    expect(useSpeech.getState().speaking).toBeNull();
  });

  it("换一段读：先停上一段，隔一会儿才开始下一段（同时开始，上一段迟到的「读完了」会记在下一段头上）", () => {
    toggle("a", "first");
    synth.log = [];
    toggle("b", "second");
    expect(synth.log).toEqual(["cancel"]);
    expect(useSpeech.getState().speaking).toBe("b"); // 按钮当场就变，不等
    vi.advanceTimersByTime(500);
    expect(synth.log).toEqual(["cancel", "speak second"]);
  });

  it("没在读别的：点了立刻读，不等", () => {
    toggle("a", "first");
    expect(synth.log).toEqual(["cancel", "speak first"]);
  });

  it("等着开始的那一会儿里停掉、或又换了一段：原来那段不会再冒出来", () => {
    toggle("a", "first");
    toggle("b", "second");
    useSpeech.getState().stop();
    vi.advanceTimersByTime(500);
    expect(synth.spoken.map((item) => item.text)).toEqual(["first"]);

    toggle("a", "first");
    toggle("b", "second");
    toggle("c", "third");
    vi.advanceTimersByTime(500);
    expect(synth.spoken.map((item) => item.text)).toEqual(["first", "first", "third"]);
    expect(useSpeech.getState().speaking).toBe("c");
  });

  it("换一段读：前一段迟到的 canceled 事件不能把后一段标成停了", () => {
    toggle("a", "first");
    toggle("b", "second");
    synth.spoken[0].onerror?.({ error: "canceled" });
    expect(useSpeech.getState()).toMatchObject({ speaking: "b", problem: null });
  });

  it("按钮消失只停它自己那段", () => {
    toggle("b", "second");
    synth.log = [];
    useSpeech.getState().stop("a");
    expect(useSpeech.getState().speaking).toBe("b");
    expect(synth.log).toEqual([]);
    useSpeech.getState().stop("b");
    expect(useSpeech.getState().speaking).toBeNull();
    expect(synth.log).toEqual(["cancel"]);
  });

  it("没有内容就不读", () => {
    toggle("a", "  ");
    expect(synth.spoken).toHaveLength(0);
  });
});

describe("朗读：读不了要明说", () => {
  it("没装这种语言的声音：不拿别的嗓子硬读", () => {
    toggle("a", "สวัสดี", "th");
    expect(synth.spoken).toHaveLength(0);
    expect(useSpeech.getState().problem).toMatchObject({ id: "a", message: expect.stringContaining("没有这种语言的语音") });
  });

  it("内容换了：上一段的「读不了」跟着清掉，别人的留着", () => {
    toggle("a", "สวัสดี", "th");
    useSpeech.getState().stop("b");
    expect(useSpeech.getState().problem?.id).toBe("a");
    useSpeech.getState().stop("a");
    expect(useSpeech.getState().problem).toBeNull();
  });

  it("系统报错：说没读出来；自己停的不算错", () => {
    toggle("a", "hello");
    synth.spoken[0].onerror?.({ error: "synthesis-failed" });
    expect(useSpeech.getState()).toMatchObject({ speaking: null, problem: { id: "a" } });
    toggle("a", "hello");
    synth.spoken[1].onerror?.({ error: "canceled" });
    expect(useSpeech.getState()).toMatchObject({ speaking: null, problem: null });
  });

  it("系统没有朗读功能：说用不了，不抛错", () => {
    vi.stubGlobal("speechSynthesis", undefined);
    toggle("a", "hello");
    expect(useSpeech.getState().problem?.message).toContain("用不了系统朗读");
    expect(() => useSpeech.getState().stop()).not.toThrow();
  });
});

describe("语言代码 → 声音", () => {
  it("简体、繁体、英文各有明确的地区；其余用代码本身", () => {
    expect(["en", "zh", "zh-Hant", "ja"].map(voiceTag)).toEqual(["en-GB", "zh-CN", "zh-TW", "ja"]);
    // 只给 fr / nl，macOS 会挑加拿大、比利时口音
    expect(["fr", "nl"].map(voiceTag)).toEqual(["fr-FR", "nl-NL"]);
    for (const { code } of CAPTURE_LANGUAGES) expect(() => new Intl.Locale(voiceTag(code))).not.toThrow();
  });

  it("按主语言认：ar 用得上 ar-001；列表还没到不算没有", () => {
    expect(hasVoiceFor("ar", [{ lang: "ar-001" }])).toBe(true);
    expect(hasVoiceFor("ar", [{ lang: "en-US" }])).toBe(false);
    expect(hasVoiceFor("ar", [])).toBe(true);
  });
});
