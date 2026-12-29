import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { createMock, describeRequest, EN_SECTION, LONG_CONTINUE_MARKER, MARKERS, parseDrop, parseModels, ZH_SECTION, type MockServer } from "../../tools/mock-provider.mjs";
import { parseStudyNotes } from "./studyNotes";
// 用 Vite 的 ?raw 读 Rust 源码：不引入 Node 类型依赖
import captureRs from "../../src-tauri/src/capture.rs?raw";
import longtextRs from "../../src-tauri/src/commands/longtext.rs?raw";
import readingRs from "../../src-tauri/src/commands/reading.rs?raw";
import wordPrompt from "../../src-tauri/resources/prompts/system-word.txt?raw";
import studyPrompt from "../../src-tauri/resources/prompts/system-study.txt?raw";
import wordEnPrompt from "../../src-tauri/resources/prompts/system-word-en.txt?raw";
import wordZhPrompt from "../../src-tauri/resources/prompts/system-word-zh.txt?raw";

/**
 * mock 服务靠 system 提示词里的一句话认请求类型。Rust 里的提示词一改、这里没跟上，
 * mock 就悄悄回错数据，无 Key 的端到端验证形同虚设（截屏、长文两条链路就这样失效过）。
 * 所以先逐字对一遍 Rust 源码，再真的打一遍每种请求。
 */
describe("mock-provider 与 Rust 里的提示词保持同步", () => {
  it("每个标记都出现在对应的 Rust 源码里", () => {
    expect(captureRs).toContain(MARKERS.capture);
    expect(longtextRs).toContain(MARKERS.longText);
    expect(longtextRs).toContain(LONG_CONTINUE_MARKER);
    expect(studyPrompt).toContain(MARKERS.study);
    expect(readingRs).toContain(MARKERS.explain);
  });

  it("中文输入那一节的标题：只在中文那份提示词里，英文那份没有（mock 靠它认「被要求先译成英文」）", () => {
    expect(wordZhPrompt).toContain(ZH_SECTION);
    expect(wordZhPrompt).not.toContain(EN_SECTION);
    expect(wordEnPrompt).toContain(EN_SECTION);
    expect(wordEnPrompt).not.toContain(ZH_SECTION);
    expect(wordPrompt).not.toContain(ZH_SECTION);
  });

  it("查词提示词（含中文输入那一节）里没有别的请求类型的标记：mock 才会把它们当查词", () => {
    for (const marker of Object.values(MARKERS)) {
      expect(wordPrompt).not.toContain(marker);
      expect(wordEnPrompt).not.toContain(marker);
      expect(wordZhPrompt).not.toContain(marker);
    }
  });
});

let server: MockServer;
let base = "";

beforeAll(async () => {
  server = createMock({ delay: 1, log: null });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  base = `http://127.0.0.1:${typeof address === "object" && address ? address.port : 0}/v1`;
});

afterAll(() => new Promise<void>((resolve) => server.close(() => resolve())));

/** 按真实请求的形状发一次，把 SSE 增量拼成完整文本（`root` 默认是共用的那个 mock，换一个就问另一个） */
async function ask(system: string, user: string, root = base): Promise<string> {
  const response = await fetch(`${root}/chat/completions`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({
      model: "mock",
      stream: true,
      messages: [
        { role: "system", content: system },
        { role: "user", content: user },
      ],
    }),
  });
  const raw = await response.text();
  let text = "";
  for (const line of raw.split("\n")) {
    if (!line.startsWith("data: ") || line.includes("[DONE]")) continue;
    text += JSON.parse(line.slice(6)).choices?.[0]?.delta?.content ?? "";
  }
  return text;
}

describe("mock-provider 对每种请求都回对形状的数据", () => {
  it("截屏翻译：user 是带编号的数组，按同样的编号回译文（编号不连续也照抄）", async () => {
    const items = [{ i: 0, t: "Hello" }, { i: 1, t: "World" }, { i: 5, t: "Again" }];
    const out = JSON.parse(await ask(`${MARKERS.capture}。input 是 JSON 数组`, JSON.stringify(items)));
    expect(out.map((item: { i: number }) => item.i)).toEqual([0, 1, 5]);
    expect(out[0].t).toContain("译文1");
    expect(out[2].t).toContain("译文6");
  });

  it("DROP 环境变量：3,8 → [3, 8]；没设、空、混进不是整数的东西都不报错（README 里 `DROP=3,8 node tools/mock-provider.mjs` 靠它）", () => {
    expect(parseDrop("3,8")).toEqual([3, 8]);
    expect(parseDrop(" 3 , 8 ,")).toEqual([3, 8]);
    expect(parseDrop(undefined)).toEqual([]);
    expect(parseDrop("")).toEqual([]);
    expect(parseDrop("x,2,1.5,-1")).toEqual([2, -1]);
  });

  it("MODELS 环境变量与 /v1/models：默认回 mock-word，支持自定义多模型列表", async () => {
    expect(parseModels(undefined)).toEqual(["mock-word"]);
    expect(parseModels(" ")).toEqual(["mock-word"]);
    expect(parseModels("kimi-k3.2-flash, kimi-k3.1-pro ,")).toEqual(["kimi-k3.2-flash", "kimi-k3.1-pro"]);

    const multi = createMock({ delay: 1, log: null, models: ["kimi-k3.2-flash", "kimi-k3.1-pro"] });
    await new Promise<void>((resolve) => multi.listen(0, "127.0.0.1", resolve));
    const address = multi.address();
    const port = typeof address === "object" && address ? address.port : 0;
    try {
      const response = await fetch(`http://127.0.0.1:${port}/v1/models`);
      const json = (await response.json()) as { data: Array<{ id: string }> };
      expect(json.data.map((item) => item.id)).toEqual(["kimi-k3.2-flash", "kimi-k3.1-pro"]);
    } finally {
      await new Promise<void>((resolve) => multi.close(() => resolve()));
    }
  });

  it("截屏翻译：DROP 的编号不在回复里（测部分没译成的降级），其余照常", async () => {
    const dropping = createMock({ delay: 1, log: null, drop: [1] });
    await new Promise<void>((resolve) => dropping.listen(0, "127.0.0.1", resolve));
    const address = dropping.address();
    const port = typeof address === "object" && address ? address.port : 0;
    try {
      const response = await fetch(`http://127.0.0.1:${port}/v1/chat/completions`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          model: "mock",
          stream: true,
          messages: [
            { role: "system", content: `${MARKERS.capture}。input 是 JSON 数组` },
            { role: "user", content: JSON.stringify([{ i: 0, t: "a" }, { i: 1, t: "b" }, { i: 2, t: "c" }]) },
          ],
        }),
      });
      let text = "";
      for (const line of (await response.text()).split("\n")) {
        if (!line.startsWith("data: ") || line.includes("[DONE]")) continue;
        text += JSON.parse(line.slice(6)).choices?.[0]?.delta?.content ?? "";
      }
      expect(JSON.parse(text).map((item: { i: number }) => item.i)).toEqual([0, 2]);
    } finally {
      await new Promise<void>((resolve) => dropping.close(() => resolve()));
    }
  });

  it("截屏翻译：UNCLOSED_LAST 的回复里最后一项只少一个 }、换行接 ]（整段不是合法 JSON），别的元素和译文照常", async () => {
    const glitchy = createMock({ delay: 1, log: null, unclosedLast: true });
    await new Promise<void>((resolve) => glitchy.listen(0, "127.0.0.1", resolve));
    const address = glitchy.address();
    const root = `http://127.0.0.1:${typeof address === "object" && address ? address.port : 0}/v1`;
    try {
      const system = `${MARKERS.capture}。input 是 JSON 数组`;
      const text = await ask(system, JSON.stringify([{ i: 0, t: "a" }, { i: 1, t: "b" }, { i: 2, t: "c" }]), root);
      expect(() => JSON.parse(text)).toThrow();
      expect(text.endsWith('"\n]')).toBe(true);
      expect(text.match(/\}/g)).toHaveLength(2);
      // 补上那个 } 就是和不开这个开关时一模一样的回复
      const repaired = JSON.parse(text.replace(/\n\]$/, "}]"));
      expect(repaired).toEqual(JSON.parse(await ask(system, JSON.stringify([{ i: 0, t: "a" }, { i: 1, t: "b" }, { i: 2, t: "c" }]))));
      expect(repaired.map((item: { i: number }) => item.i)).toEqual([0, 1, 2]);
      // 没有元素就没有「最后一项」：照常回 []；别的请求类型不受影响
      expect(await ask(system, "[]", root)).toBe("[]");
      expect(JSON.parse(await ask(MARKERS.study, JSON.stringify({ sentences: [{ id: 1, text: "Everything is fine here." }], check: true }), root)).corrections).toEqual([]);
    } finally {
      await new Promise<void>((resolve) => glitchy.close(() => resolve()));
    }
  });

  it("学习笔记：check 决定挑不挑错；不是英文只回 english:false；回的东西过得了应用自己的校验", async () => {
    const study = async (text: string, check: boolean) => {
      const raw = await ask(studyPrompt, JSON.stringify({ sentences: [{ id: 1, text }], check, words: true }));
      const parsed = parseStudyNotes(raw, { text, check });
      if (!parsed.ok) throw new Error(parsed.reason);
      return parsed.notes;
    };
    const wrong = await study("He go to school and discuss about the budget.", true);
    expect(wrong.issues.map((item) => item.fragment)).toEqual(["He go", "discuss about"]);
    expect(wrong.vocab.map((item) => item.term)).toEqual(["discuss", "budget"]);
    expect(wrong.dropped).toBe(0);
    expect((await study("She likes apples.", true)).issues).toEqual([]);
    expect((await study("He go home.", false)).issues).toEqual([]);
    expect((await study("Je suis content", true)).english).toBe(false);
  });

  it("查词（英文输入）：没标点的句子只回 kind，写错的词带 correction、解析改正后的词，写对的 correction 是 null", async () => {
    const look = async (word: string) =>
      JSON.parse(await ask(wordEnPrompt, JSON.stringify({ word, lang: "en", level: "B2", context: null })));
    expect(await look("he go home")).toEqual({ kind: "sentence" });
    expect(await look("recieve")).toMatchObject({ kind: "term", word: "receive", correction: { corrected: "receive" } });
    expect(await look("charge")).toMatchObject({ kind: "term", word: "charge", correction: null });
  });

  it("长文翻译：回纯文本并保留分段，不是 []", async () => {
    const source = "First paragraph.\n\nSecond paragraph.";
    const out = await ask(`${MARKERS.longText}中文。`, source);
    expect(out).not.toBe("[]");
    expect(out.split("\n")).toHaveLength(3);
    expect(out).toContain("【译】First paragraph.");
  });

  it("长文翻译（多轮上下文 / 续译 + LONG_LIMIT）：按最后一条 user 翻译，续译补齐剩余部分", async () => {
    const limited = createMock({ delay: 1, longLimit: 13, log: null });
    await new Promise<void>((resolve) => limited.listen(0, "127.0.0.1", resolve));
    const address = limited.address();
    const root = `http://127.0.0.1:${typeof address === "object" && address ? address.port : 0}/v1`;
    const askMessages = async (messages: Array<{ role: string; content: string }>) => {
      const response = await fetch(`${root}/chat/completions`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ model: "mock", stream: true, messages }),
      });
      let text = "";
      let finishReason: string | null = null;
      for (const line of (await response.text()).split("\n")) {
        if (!line.startsWith("data: ") || line.includes("[DONE]")) continue;
        const parsed = JSON.parse(line.slice(6));
        text += parsed.choices?.[0]?.delta?.content ?? "";
        if (parsed.choices?.[0]?.finish_reason) finishReason = parsed.choices[0].finish_reason;
      }
      return { text, finishReason };
    };
    try {
      const system = `${MARKERS.longText}中文。`;
      // 多轮上下文：只翻最后一条 user
      const chunk2 = await askMessages([
        { role: "system", content: system },
        { role: "user", content: "Prev chunk" },
        { role: "assistant", content: "【译】Prev chunk" },
        { role: "user", content: "Next chunk!" },
      ]);
      expect(chunk2.text).toBe("【译】Next chunk");
      expect(chunk2.finishReason).toBe("length");
      // 续译：返回剩余部分
      const cont = await askMessages([
        { role: "system", content: system },
        { role: "user", content: "Next chunk!" },
        { role: "assistant", content: chunk2.text },
        { role: "user", content: `请继续，${LONG_CONTINUE_MARKER}` },
      ]);
      expect(cont.text).toBe("!");
      expect(cont.finishReason).toBe("stop");
    } finally {
      await new Promise<void>((resolve) => limited.close(() => resolve()));
    }
  });

  it("划词解析：回带 gloss 的对象，词取自请求", async () => {
    const out = JSON.parse(await ask(MARKERS.explain, JSON.stringify({ term: "budget", context: "the budget was cut" })));
    expect(out.gloss).toContain("budget");
  });

  it("查词：卡片里的词就是请求的词", async () => {
    const out = JSON.parse(await ask("# 角色\n词典", JSON.stringify({ word: "round", lang: "en", level: "B2", context: null })));
    expect(out.word).toBe("round");
    expect(out.senses.length).toBeGreaterThan(0);
  });

  it("查词（中文输入）：回译成英文的词条——词是英文、lang 是 en、不含汉字", async () => {
    const out = JSON.parse(await ask(wordZhPrompt, JSON.stringify({ word: "充电", lang: "zh", level: "B2", context: null })));
    expect(out.word).toBe("recharge");
    expect(out.lang).toBe("en");
    expect(out.word).not.toMatch(/[\u4e00-\u9fff]/);
    expect(out.notes).toContain("charge");
    expect(out.pronunciation.ipa).not.toBeNull();
  });

  it("查词（中文输入，system 里没有「中文输入」那一节）：模型没被要求先译成英文，回中文词条", async () => {
    const out = JSON.parse(await ask("# 角色\n词典", JSON.stringify({ word: "充电", lang: "zh", level: "B2", context: null })));
    expect(out.lang).toBe("zh");
    expect(out.word).toBe("充电");
  });

  it("查词（中文输入其实是一句话）：按提示词第零步只回 kind", async () => {
    expect(wordZhPrompt).toContain('只输出 {"kind":"sentence"}');
    const out = JSON.parse(await ask(wordZhPrompt, JSON.stringify({ word: "老板不在", lang: "zh", level: "B2", context: null })));
    expect(out).toEqual({ kind: "sentence" });
  });

  it("查词（中文输入，对照表里没有的词）：照样是英文词条", async () => {
    const out = JSON.parse(await ask(wordZhPrompt, JSON.stringify({ word: "完全没见过的词", lang: "zh", level: "B2", context: null })));
    expect(out.lang).toBe("en");
    expect(out.word).not.toMatch(/[\u4e00-\u9fff]/);
  });
});

describe("mock-provider 的 UNTRANSLATED 模式：模拟不听话的模型", () => {
  it("中文输入仍回中文词条（lang 是 zh、词还是汉字）；英文输入不受影响", async () => {
    const untranslated = createMock({ delay: 1, untranslated: true, log: null });
    await new Promise<void>((resolve) => untranslated.listen(0, "127.0.0.1", resolve));
    const address = untranslated.address();
    const url = `http://127.0.0.1:${typeof address === "object" && address ? address.port : 0}/v1/chat/completions`;
    const ask2 = async (word: string, lang: string) => {
      const response = await fetch(url, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          model: "mock",
          stream: true,
          messages: [
            { role: "system", content: wordZhPrompt },
            { role: "user", content: JSON.stringify({ word, lang, level: "B2", context: null }) },
          ],
        }),
      });
      let text = "";
      for (const line of (await response.text()).split("\n")) {
        if (!line.startsWith("data: ") || line.includes("[DONE]")) continue;
        text += JSON.parse(line.slice(6)).choices?.[0]?.delta?.content ?? "";
      }
      return JSON.parse(text);
    };
    try {
      const zh = await ask2("充电", "zh");
      expect(zh.lang).toBe("zh");
      expect(zh.word).toBe("充电");
      expect((await ask2("charge", "en")).word).toBe("charge");
    } finally {
      await new Promise<void>((resolve) => untranslated.close(() => resolve()));
    }
  });
});

describe("mock-provider 的日志认得出翻译目标语言（端到端验证靠它看发给模型的提示词）", () => {
  const body = (system: string) => ({ messages: [{ content: system }, { content: "x" }] });

  it("长文翻译：从「翻译成{语言名}。」里取出语言名", () => {
    for (const name of ["中文", "英文", "日语", "繁体中文", "印度尼西亚语"]) {
      expect(describeRequest(body(`${MARKERS.longText}${name}。\n要求：\n1. 先通读全文再动笔`))).toEqual({
        task: "longText",
        target: name,
      });
    }
  });

  it("截屏翻译：从「逐条翻译成{语言名}；」里取出语言名", () => {
    expect(describeRequest(body(`${MARKERS.capture}。\n1. 先通读全部条目，再逐条翻译成法语；指代、术语前后保持一致。`))).toEqual({
      task: "capture",
      target: "法语",
    });
  });

  it("跟 Rust 里真实的提示词对得上：两处提示词的措辞改了，这里的正则要跟着改", () => {
    // 不是随手写的样例：直接对 Rust 源码里的措辞
    expect(longtextRs).toContain("整篇文本翻译成{}。");
    expect(captureRs).toContain("再逐条翻译成{target}；");
  });

  it("别的请求没有目标语言", () => {
    expect(describeRequest(body(MARKERS.study))).toEqual({ task: "study", target: null });
    expect(describeRequest(body(MARKERS.explain))).toEqual({ task: "explain", target: null });
    expect(describeRequest(body("# 角色\n词典"))).toEqual({ task: "word", target: null });
    expect(describeRequest(null)).toEqual({ task: "word", target: null });
  });
});

describe("mock-provider 的朗读接口", () => {
  const speak = (body: unknown) => fetch(`${base}/tools/tts`, { method: "POST", body: JSON.stringify(body) });

  it("回无声的 PCM，响应头和真接口一样", async () => {
    const response = await speak({ text: "hello", voice_id: "tide", format: "pcm" });
    expect(response.headers.get("content-type")).toBe("audio/pcm; rate=24000; encoding=signed-integer; bits=16; channels=1");
    const audio = new Uint8Array(await response.arrayBuffer());
    expect(audio.length).toBe(5 * 1_440 * 2);
    expect(audio.every((byte) => byte === 0)).toBe(true);
  });

  it("没有文字：400", async () => {
    expect((await speak({ text: " ", format: "pcm" })).status).toBe(400);
  });
});
