import { beforeEach, describe, expect, it, vi } from "vitest";

const ipc = vi.hoisted(() => ({ studyNotes: vi.fn() }));
vi.mock("./ipc", () => ({ api: ipc }));

import { fetchStudyNotes, parseStudyNotes, type StudyNotes } from "./studyNotes";

const TEXT = "He go to school yesterday and discuss about the plan.";
const issue = (over: Record<string, unknown> = {}) => ({
  fragment: "He go",
  replacement: "He went",
  category: "tense",
  explanation: "yesterday 是过去的时间，动词用过去式。",
  ...over,
});
const word = (over: Record<string, unknown> = {}) => ({
  term: "discuss",
  pos: "v",
  meaning: "讨论",
  synonyms: ["talk about", "go over"],
  ...over,
});
const reply = (over: Record<string, unknown> = {}) =>
  JSON.stringify({ english: true, issues: [issue()], vocab: [word()], ...over });
const parse = (raw: string, text = TEXT, check = true): StudyNotes => {
  const parsed = parseStudyNotes(raw, { text, check });
  if (!parsed.ok) throw new Error(parsed.reason);
  return parsed.notes;
};

beforeEach(() => {
  ipc.studyNotes.mockReset();
});

describe("学习笔记的校验", () => {
  it("合格的回复：错误和词汇都在，没有略过", () => {
    const notes = parse(reply());
    expect(notes).toMatchObject({ english: true, dropped: 0, truncated: false });
    expect(notes.issues).toEqual([issue()]);
    expect(notes.vocab).toEqual([word()]);
  });

  it("模型说不是英文：什么都没有，也不算出错", () => {
    expect(parse('{"english":false}')).toEqual({ english: false, issues: [], vocab: [], dropped: 0, truncated: false });
  });

  it("不是 JSON、缺字段：不合格，交给重试", () => {
    for (const raw of ["抱歉", "", "[]", '{"english":true}', '{"issues":[]}', '{"vocab":[]}']) {
      expect(parseStudyNotes(raw, { text: TEXT, check: true }).ok, raw).toBe(false);
    }
  });

  it("一条坏的不连累别的：略过它并记数", () => {
    const notes = parse(
      reply({ issues: [issue(), issue({ fragment: "She goed" }), issue({ explanation: "" })], vocab: [word(), { term: "plan" }] }),
    );
    expect(notes.issues).toHaveLength(1);
    expect(notes.vocab).toHaveLength(1);
    expect(notes.dropped).toBe(3);
  });

  it("原文是弯引号、中间换行，模型抄成普通写法：认得出来，片段换回原文的写法（波浪线要逐字对得上）", () => {
    const text = "She don\u2019t\nlikes apples.";
    const notes = parse(reply({ issues: [issue({ fragment: "don't likes", replacement: "doesn't like" })] }), text);
    expect(notes.issues[0].fragment).toBe("don\u2019t\nlikes");
    expect(notes.dropped).toBe(0);
  });

  it("改了等于没改、重复的：不展示，也不算略过", () => {
    const notes = parse(reply({ issues: [issue({ replacement: "He go" }), issue(), issue()] }));
    expect(notes.issues).toHaveLength(1);
    expect(notes.dropped).toBe(0);
  });

  it("整段该删：replacement 是空字符串，保留", () => {
    const notes = parse(reply({ issues: [issue({ fragment: "about", replacement: "" })] }));
    expect(notes.issues[0].replacement).toBe("");
  });

  it("不挑错的请求（模型自己的译文）：模型多嘴给的错误一律不要", () => {
    const notes = parse(reply(), TEXT, false);
    expect(notes.issues).toEqual([]);
    expect(notes.dropped).toBe(0);
    expect(notes.vocab).toHaveLength(1);
  });

  it("近义词：去掉自己、重复、空的、不是字符串的，最多 3 个；写成别的形状就当没有", () => {
    const synonyms = ["Discuss", "talk about", "Talk about", " ", 7, "go over", "debate", "review"];
    expect(parse(reply({ vocab: [word({ synonyms })] })).vocab[0].synonyms).toEqual(["talk about", "go over", "debate"]);
    expect(parse(reply({ vocab: [word({ synonyms: "talk about" })] })).vocab[0].synonyms).toEqual([]);
  });

  it("词汇：同一个词只留一次，最多 8 个；词性写全称也认得；写成中文的词不要", () => {
    const many = Array.from({ length: 12 }, (_, index) => word({ term: `word${index}` }));
    expect(parse(reply({ vocab: many })).vocab).toHaveLength(8);
    const notes = parse(reply({ vocab: [word({ pos: "Verb" }), word({ term: "Discuss" }), word({ term: "讨论" })] }));
    expect(notes.vocab.map((item) => [item.term, item.pos])).toEqual([["discuss", "v"]]);
    expect(notes.dropped).toBe(1);
  });

  it("没写完：用已经完整的那几条，标上没写完；一条完整的都没有才算不合格", () => {
    const cut = `{"english":true,"issues":[${JSON.stringify(issue())},{"fragment":"discuss ab`;
    const notes = parse(cut);
    expect(notes.issues).toHaveLength(1);
    expect(notes.truncated).toBe(true);
    expect(parseStudyNotes('{"english":true,"issues":[{"fragm', { text: TEXT, check: true }).ok).toBe(false);
  });
});

describe("取学习笔记：重试与降级", () => {
  const request = { text: TEXT, check: true };

  it("一次合格：只发一次，温度 0.3", async () => {
    ipc.studyNotes.mockResolvedValue(reply());
    await fetchStudyNotes(request);
    expect(ipc.studyNotes.mock.calls).toEqual([[TEXT, true, 0.3]]);
  });

  it("不合格：温度降到 0.2 重试一次；还不合格就报错，不假装没有错误", async () => {
    ipc.studyNotes.mockResolvedValueOnce("抱歉").mockResolvedValueOnce(reply());
    expect((await fetchStudyNotes(request)).issues).toHaveLength(1);
    expect(ipc.studyNotes.mock.calls.map((call) => call[2])).toEqual([0.3, 0.2]);

    ipc.studyNotes.mockReset().mockResolvedValue("抱歉");
    await expect(fetchStudyNotes(request)).rejects.toThrow("不符合格式");
    expect(ipc.studyNotes).toHaveBeenCalledTimes(2);
  });

  it("说有错、却一条都对不上原文：再问一次；第二次失败就退回第一次的词汇，带着略过的条数", async () => {
    const lost = reply({ issues: [issue({ fragment: "She goed" })] });
    ipc.studyNotes.mockResolvedValueOnce(lost).mockResolvedValueOnce(reply());
    expect((await fetchStudyNotes(request)).issues).toHaveLength(1);

    for (const second of [() => Promise.resolve("抱歉"), () => Promise.reject("断网")]) {
      ipc.studyNotes.mockReset().mockResolvedValueOnce(lost).mockImplementationOnce(second);
      const notes = await fetchStudyNotes(request);
      expect(notes.vocab).toHaveLength(1);
      expect(notes.dropped).toBe(1);
    }
  });

  it("网络错误不重试，原样抛出", async () => {
    ipc.studyNotes.mockRejectedValue("还没接入模型");
    await expect(fetchStudyNotes(request)).rejects.toBe("还没接入模型");
    expect(ipc.studyNotes).toHaveBeenCalledTimes(1);
  });

  it("等第一次回复时用户换了一篇：不再花第二次请求", async () => {
    ipc.studyNotes.mockResolvedValue("抱歉");
    await fetchStudyNotes(request, () => false).catch(() => {});
    expect(ipc.studyNotes).toHaveBeenCalledTimes(1);
  });
});
