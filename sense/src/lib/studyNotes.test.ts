import { beforeEach, describe, expect, it, vi } from "vitest";

const ipc = vi.hoisted(() => ({ studyNotes: vi.fn() }));
vi.mock("./ipc", () => ({ api: ipc }));

import { combine, fetchStudyNotes, issuesWhole, parseStudyNotes, wordsWhole, type StudyNotes } from "./studyNotes";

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
    expect(parse('{"english":false}')).toEqual({ english: false, disputed: false, issues: [], vocab: [], dropped: 0, droppedIssues: 0, capped: false, truncated: false });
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
    expect(notes.droppedIssues).toBe(2); // 剩下那条是词汇：不影响「有没有错」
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

  it("同样的写法报了几次：只列一条、写明次数。留几条的话，波浪线会标到后面对的那句上", () => {
    const text = "Yesterday I go to the bank.\n\nEvery day I go to the gym.";
    const again = issue({ fragment: "I go", replacement: "I went" });
    const notes = parse(reply({ issues: [again, again] }), text);
    expect(notes.issues).toEqual([{ ...again, times: 2 }]);
    expect(notes.dropped).toBe(0);
    expect(parse(reply()).issues[0]).not.toHaveProperty("times");
  });

  it("模型列满 20 条：后面可能还有，哪怕其中有略过的、改了等于没改的、报重的；不满 20 条就不标", () => {
    const words = Array.from({ length: 27 }, (_, index) => `wrong${index}x`);
    const text = words.join(" ");
    const many = words.map((fragment) => issue({ fragment }));
    const twenty = (last: object) => parse(reply({ issues: [...many.slice(0, 19), last] }), text);
    expect(parse(reply({ issues: many }), text).issues).toHaveLength(20);
    expect(parse(reply({ issues: many }), text).capped).toBe(true);
    for (const last of [many[19], issue({ fragment: "nowhere" }), issue({ fragment: "wrong20x", replacement: "wrong20x" }), many[0]]) {
      expect(twenty(last).capped).toBe(true);
    }
    expect(parse(reply({ issues: many.slice(0, 19) }), text).capped).toBe(false);
    // 不挑错的请求，模型多嘴给了 20 条也不算
    expect(parse(reply({ issues: many }), text, false).capped).toBe(false);
  });

  describe("模型说正常写完了，JSON 却要修才读得出来", () => {
    const full = { english: true, issues: [issue()], vocab: [word(), word({ term: "plan", synonyms: ["proposal", "scheme"] })] };
    const finished = (raw: string) => {
      const parsed = parseStudyNotes(raw, { text: TEXT, check: true }, true);
      if (!parsed.ok) throw new Error(parsed.reason);
      return parsed.notes;
    };
    const whole = finished(JSON.stringify(full));

    it("只是末尾的括号写漏、写多：一个字都不少，算写完了", () => {
      const raw = JSON.stringify(full); // …"scheme"]}]}
      const body = raw.slice(0, -4);
      for (const tail of ["]}]", "]}", "]", "", "]]}", "}]}", "]}]}}", "]}]]}", "]}]}\n```"]) {
        expect(finished(body + tail), JSON.stringify(tail)).toEqual(whole);
      }
    });

    it("短句没有值得记的词、又漏了最后一个括号：找出来的错还在，不用再问", () => {
      const notes = finished('{"english":true,"issues":[' + JSON.stringify(issue()) + '],"vocab":[]');
      expect(notes).toMatchObject({ issues: [issue()], vocab: [], truncated: false });
      expect(finished('{"english":true,"vocab":[],"issues":[' + JSON.stringify(issue()) + "]")).toMatchObject({ issues: [issue()] });
    });

    it("漏的不只是括号：标上没写完，不当成全的；缺了整个字段也有多少给多少", () => {
      const raw = JSON.stringify(full);
      for (const cut of [raw.indexOf('"plan"') + 3, raw.indexOf('"scheme"') + 4, raw.indexOf(',"vocab"') + 9, raw.indexOf('"vocab":[') + 9]) {
        const notes = finished(raw.slice(0, cut));
        expect(notes.truncated, raw.slice(cut - 12, cut)).toBe(true);
        expect(notes.issues).toHaveLength(1);
      }
      expect(finished('{"english":true,"issues":[' + JSON.stringify(issue()) + "]")).toMatchObject({ truncated: true, issues: [issue()] });
    });

    it("没写完的回复不套用：断在哪都标没写完", () => {
      const parsed = parseStudyNotes(JSON.stringify(full).slice(0, -4), { text: TEXT, check: true }, false);
      expect(parsed.ok && parsed.notes.truncated).toBe(true);
    });
  });

  it("模型说不是英文：Rust 确认是英文的标上有争议；只要词汇的（自己译出来的英文）算答错，交给重试", () => {
    const no = '{"english":false}';
    expect(parseStudyNotes(no, { text: TEXT, check: true })).toMatchObject({ ok: true, notes: { english: false, disputed: false } });
    expect(parseStudyNotes(no, { text: TEXT, check: true, confirmed: true })).toMatchObject({ ok: true, notes: { disputed: true } });
    expect(parseStudyNotes(no, { text: TEXT, check: false }).ok).toBe(false);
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
  /** Rust 回来的样子；默认是正常写完 */
  const sent = (text: string, over: object = {}) => ({ text, finish_reason: "stop", done: true, ...over });

  it("一次合格：只发一次，温度 0.3", async () => {
    ipc.studyNotes.mockResolvedValue(sent(reply()));
    await fetchStudyNotes(request);
    expect(ipc.studyNotes.mock.calls).toEqual([[TEXT, true, 0.3]]);
  });

  it("不合格：温度降到 0.2 重试一次；还不合格就报错，不假装没有错误", async () => {
    ipc.studyNotes.mockResolvedValueOnce(sent("抱歉")).mockResolvedValueOnce(sent(reply()));
    expect((await fetchStudyNotes(request)).issues).toHaveLength(1);
    expect(ipc.studyNotes.mock.calls.map((call) => call[2])).toEqual([0.3, 0.2]);

    ipc.studyNotes.mockReset().mockResolvedValue(sent("抱歉"));
    await expect(fetchStudyNotes(request)).rejects.toThrow("不符合格式");
    expect(ipc.studyNotes).toHaveBeenCalledTimes(2);
  });

  const lost = reply({ issues: [issue({ fragment: "She goed" })] });

  it("说有错、却一条都对不上原文：再问一次；第二次找出错来就用第二次", async () => {
    ipc.studyNotes.mockResolvedValueOnce(sent(lost)).mockResolvedValueOnce(sent(reply()));
    expect((await fetchStudyNotes(request)).issues).toHaveLength(1);
  });

  it("第二次没找出错、说不是英文、不合格、断网：都留着第一次的，词汇还在，也不会变成「没有错误」", async () => {
    const seconds = [
      () => Promise.resolve(sent(reply({ issues: [], vocab: [] }))),
      () => Promise.resolve(sent('{"english":false}')),
      () => Promise.resolve(sent("抱歉")),
      () => Promise.reject("断网"),
    ];
    for (const second of seconds) {
      ipc.studyNotes.mockReset().mockResolvedValueOnce(sent(lost)).mockImplementationOnce(second);
      const notes = await fetchStudyNotes(request);
      expect(ipc.studyNotes).toHaveBeenCalledTimes(2);
      expect(notes).toMatchObject({ english: true, dropped: 1, droppedIssues: 1 });
      expect(notes.vocab).toHaveLength(1);
    }
  });

  it("只是一个重点词格式不对：不为它再花一次请求，挑不挑错都一样", async () => {
    const bad = reply({ issues: [], vocab: [word(), { term: "plan", pos: "n" }] });
    for (const check of [true, false]) {
      ipc.studyNotes.mockReset().mockResolvedValue(sent(bad));
      expect(await fetchStudyNotes({ text: TEXT, check })).toMatchObject({ dropped: 1, droppedIssues: 0 });
      expect(ipc.studyNotes).toHaveBeenCalledTimes(1);
    }
  });

  it("两次各取所长：错误用找得出错的那次，词汇哪次有用哪次", async () => {
    const noWords = reply({ issues: [issue({ fragment: "She goed" })], vocab: [] });
    const clean = reply({ issues: [], vocab: [word(), word({ term: "plan" })] });
    ipc.studyNotes.mockResolvedValueOnce(sent(noWords)).mockResolvedValueOnce(sent(clean));
    const merged = await fetchStudyNotes(request);
    expect(merged.vocab.map((item) => item.term)).toEqual(["discuss", "plan"]);
    expect(merged).toMatchObject({ issues: [], droppedIssues: 1 }); // 仍然不能说「没有错误」

    ipc.studyNotes.mockReset().mockResolvedValueOnce(sent(lost)).mockResolvedValueOnce(sent(reply({ vocab: [] })));
    expect(await fetchStudyNotes(request)).toMatchObject({ issues: [issue()], vocab: [word()], dropped: 0 });
  });

  it("自动重试的那次词少、断在半路：第一次给的词都留着", async () => {
    const many = reply({ issues: [issue({ fragment: "She goed" })], vocab: ["discuss", "plan", "school"].map((term) => word({ term })) });
    const stub = reply({ vocab: [word()] });
    for (const second of [sent(stub), sent(stub.slice(0, -1), { finish_reason: "length" })]) {
      ipc.studyNotes.mockReset().mockResolvedValueOnce(sent(many)).mockResolvedValueOnce(second);
      const merged = await fetchStudyNotes(request);
      expect(merged.issues).toEqual([issue()]);
      expect(merged.vocab.map((item) => item.term)).toEqual(["discuss", "plan", "school"]);
    }
  });

  it("combine：怎么合都不丢词；列全了的错误只有同样列全了、或者更多的才换得掉；哪一半列全过一次就不再算不全", () => {
    const wrong = (count: number) => Array.from({ length: count }, (_, at) => ({ ...issue(), fragment: `f${at}` }));
    const words = (count: number) => Array.from({ length: count }, (_, at) => ({ ...word(), term: `t${at}` }));
    const all: StudyNotes[] = [];
    for (const issues of [0, 1, 3]) {
      for (const vocab of [0, 1, 4]) {
        for (const droppedIssues of [0, 1]) {
          for (const droppedWords of [0, 1]) {
            for (const truncated of [false, true]) {
              all.push({ ...parse(reply()), issues: wrong(issues), vocab: words(vocab), droppedIssues, dropped: droppedIssues + droppedWords, truncated });
            }
          }
        }
      }
    }
    for (const first of all) {
      for (const second of all) {
        const merged = combine(first, second, true);
        const label = JSON.stringify([first, second].map((n) => [n.issues.length, n.vocab.length, n.droppedIssues, n.dropped, n.truncated]));
        expect(merged.vocab.length, label).toBe(Math.max(first.vocab.length, second.vocab.length));
        if (!issuesWhole(second)) expect(merged.issues.length, label).toBeGreaterThanOrEqual(first.issues.length);
        if (!issuesWhole(first) && first.issues.length === second.issues.length) expect(merged.issues, label).toBe(second.issues);
        if (issuesWhole(first) && issuesWhole(second)) {
          expect(merged.issues, label).toBe(second.issues);
          // 没按重试：错误只多不少
          expect(combine(first, second).issues.length, label).toBe(Math.max(first.issues.length, second.issues.length));
        }
        // 后一份是全的：合出来也是全的，不会没完没了地重问
        if (issuesWhole(second) && wordsWhole(second)) expect(merged, label).toMatchObject({ dropped: 0, droppedIssues: 0, truncated: false });
        // 说「没发现错误」，得真有一份列全了、说没有错
        if (merged.issues.length === 0 && issuesWhole(merged)) {
          expect([first, second].some((n) => n.issues.length === 0 && issuesWhole(n)), label).toBe(true);
        }
      }
    }
  });

  it("combine：没列全的那份要换掉列全了的，得把原来那几条都带上；不然原来的错误就悄悄没了", () => {
    const list = (...fragments: string[]) => ({ ...parse(reply()), issues: fragments.map((fragment) => ({ ...issue(), fragment })) });
    const names = (notes: StudyNotes) => notes.issues.map((item) => item.fragment);
    const cut = { truncated: true };
    expect(names(combine(list("x"), { ...list("y", "z"), ...cut }, true))).toEqual(["x"]);
    expect(names(combine(list("x"), { ...list("y", "x"), ...cut }, true))).toEqual(["y", "x"]);
    expect(names(combine(list(), { ...list("y"), ...cut }, true))).toEqual(["y"]); // 说没有错，这次找出来了
    // 自动重问也是：全的、但漏了原来的，不换
    expect(names(combine(list("x"), list("y", "z")))).toEqual(["x"]);
    expect(names(combine(list("x"), list("y", "x")))).toEqual(["y", "x"]);
  });

  it("combine：前一份没说过有错，就用后一份的结论", () => {
    const cut = { ...parse(reply({ issues: [] })), truncated: true };
    expect(combine(cut, parse(reply({ issues: [] })))).toMatchObject({ issues: [], truncated: false });
  });

  it("只要词汇、模型却说不是英文：重试一次，还这么说就报错，不悄悄收起来", async () => {
    ipc.studyNotes.mockResolvedValue(sent('{"english":false}'));
    await expect(fetchStudyNotes({ text: "Mapo tofu.", check: false })).rejects.toThrow("不是英文");
    expect(ipc.studyNotes).toHaveBeenCalledTimes(2);
  });

  it("有没有写完听模型服务的：stop、或只有 [DONE] 算写完；撞上限、连接提前断了不算", async () => {
    const slip = reply({ issues: [] }).replace(/\}\]\}$/, "]}"); // 最后一个词少一个 }
    for (const [over, truncated] of [
      [{}, false],
      [{ finish_reason: null }, false],
      [{ finish_reason: "length" }, true],
      [{ finish_reason: null, done: false }, true],
    ] as const) {
      ipc.studyNotes.mockReset().mockResolvedValue(sent(slip, over));
      expect((await fetchStudyNotes(request)).truncated, JSON.stringify(over)).toBe(truncated);
    }
  });

  it("网络错误不重试，原样抛出", async () => {
    ipc.studyNotes.mockRejectedValue("还没接入模型");
    await expect(fetchStudyNotes(request)).rejects.toBe("还没接入模型");
    expect(ipc.studyNotes).toHaveBeenCalledTimes(1);
  });

  it("等第一次回复时用户换了一篇：不再花第二次请求", async () => {
    ipc.studyNotes.mockResolvedValue(sent("抱歉"));
    await fetchStudyNotes(request, () => false).catch(() => {});
    expect(ipc.studyNotes).toHaveBeenCalledTimes(1);
  });
});
