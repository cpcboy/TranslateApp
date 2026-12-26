import { beforeEach, describe, expect, it, vi } from "vitest";

const ipc = vi.hoisted(() => ({ studyNotes: vi.fn() }));
vi.mock("./ipc", () => ({ api: ipc }));

import { applyEdits, createAdvice, findWhole, read } from "./corrections";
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
/** 一句的改法；`corrected` 默认是照 `issues` 改出来的 */
const fix = (issues: ReturnType<typeof issue>[] = [issue()], id = 1, text = TEXT, corrected?: string | null) => ({
  id,
  corrected: corrected === undefined ? issues.reduce((now, item) => now.replace(item.fragment, item.replacement), text) : corrected,
  issues,
});
const reply = (over: Record<string, unknown> = {}) =>
  JSON.stringify({ english: true, corrections: [fix()], vocab: [word()], ...over });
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
    for (const raw of ["抱歉", "", "[]", '{"english":true}', '{"corrections":[]}', '{"vocab":[]}', '{"english":true,"issues":[],"vocab":[]}']) {
      expect(parseStudyNotes(raw, { text: TEXT, check: true }).ok, raw).toBe(false);
    }
    // 没要词汇的，缺了那一项也算合格
    expect(parseStudyNotes('{"english":true,"corrections":[]}', { text: TEXT, check: true }, true, false).ok).toBe(true);
  });

  const THREE = "He go home. She like tea. They was late.";
  const one = (id: number, fragment: string, replacement: string, corrected?: string | null) =>
    fix([issue({ fragment, replacement })], id, ["He go home.", "She like tea.", "They was late."][id - 1], corrected);

  it("一句坏的不连累别的：略过它并记数", () => {
    const notes = parse(
      reply({
        corrections: [one(1, "He go", "He goes"), one(2, "nowhere", "x", null), { id: 9, corrected: "x", issues: [] }, { id: 3, corrected: "They were late.", issues: [] }],
        vocab: [word(), { term: "plan" }],
      }),
      THREE,
    );
    expect(notes.issues.map((item) => item.fragment)).toEqual(["He go"]);
    expect(notes.vocab).toHaveLength(1);
    expect(notes.dropped).toBe(4);
    expect(notes.droppedIssues).toBe(3); // 剩下那条是词汇：不影响「有没有错」
  });

  it("按编号对上原文，不看写的先后；同一句报重了只算一次", () => {
    const notes = parse(reply({ corrections: [one(3, "They was", "They were"), one(1, "He go", "He goes"), one(1, "He go", "He went")] }), THREE);
    expect(notes.issues.map((item) => item.replacement)).toEqual(["He goes", "They were"]);
    expect(notes.dropped).toBe(0);
  });

  it("原文是弯引号、中间换行，模型抄成普通写法：认得出来，片段换回原文的写法（波浪线要逐字对得上）", () => {
    const text = "She don\u2019t\nlikes apples.";
    const notes = parse(reply({ corrections: [fix([issue({ fragment: "don't likes", replacement: "doesn't like" })], 1, "She don't likes apples.")] }), text);
    expect(notes.issues[0].fragment).toBe("don\u2019t\nlikes");
    expect(notes.dropped).toBe(0);
  });

  it("改了等于没改的：不展示，也不算略过", () => {
    const notes = parse(reply({ corrections: [fix([issue({ replacement: "He go" })])] }));
    expect(notes.issues).toEqual([]);
    expect(notes.dropped).toBe(0);
  });

  it("前面有同样的字、又是对的：带上左右的词，波浪线标在错的那处", () => {
    const text = "Every day I go to the gym.\n\nYesterday I go to the bank.";
    const notes = parse(reply({ corrections: [fix([issue({ fragment: "I go", replacement: "I went" })], 2, "Yesterday I go to the bank.")] }), text);
    expect(notes.issues[0]).toMatchObject({ fragment: "Yesterday I go", replacement: "Yesterday I went" });
  });

  it("一模一样的错句出现了两次：只列一条、写明次数", () => {
    const text = "He go home. He go home.";
    const notes = parse(reply({ corrections: [fix([issue()], 1, "He go home."), fix([issue()], 2, "He go home.")] }), text);
    expect(notes.issues).toEqual([{ ...issue(), times: 2 }]);
    expect(parse(reply()).issues[0]).not.toHaveProperty("times");
  });

  it("模型列满 20 句：后面可能还有，哪怕其中有略过的；不满 20 句就不标", () => {
    const text = Array.from({ length: 27 }, (_, index) => `He go to place ${index}.`).join(" ");
    const many = Array.from({ length: 27 }, (_, index) => fix([issue()], index + 1, `He go to place ${index}.`));
    expect(parse(reply({ corrections: many.slice(0, 20) }), text).capped).toBe(true);
    expect(parse(reply({ corrections: [...many.slice(0, 19), fix([issue()], 99)] }), text).capped).toBe(true);
    expect(parse(reply({ corrections: many.slice(0, 19) }), text).capped).toBe(false);
    // 不挑错的请求，模型多嘴给了 20 句也不算
    expect(parse(reply({ corrections: many }), text, false).capped).toBe(false);
  });

  describe("模型说正常写完了，JSON 却要修才读得出来", () => {
    const full = { english: true, corrections: [fix()], vocab: [word(), word({ term: "plan", synonyms: ["proposal", "scheme"] })] };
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
      const notes = finished('{"english":true,"corrections":[' + JSON.stringify(fix()) + '],"vocab":[]');
      expect(notes).toMatchObject({ issues: [issue()], vocab: [], truncated: false });
      expect(finished('{"english":true,"vocab":[],"corrections":[' + JSON.stringify(fix()) + "]")).toMatchObject({ issues: [issue()] });
    });

    it("漏的不只是括号：标上没写完，不当成全的；缺了整个字段也有多少给多少", () => {
      const raw = JSON.stringify(full);
      for (const cut of [raw.indexOf('"plan"') + 3, raw.indexOf('"scheme"') + 4, raw.indexOf(',"vocab"') + 9, raw.indexOf('"vocab":[') + 9]) {
        const notes = finished(raw.slice(0, cut));
        expect(notes.truncated, raw.slice(cut - 12, cut)).toBe(true);
        expect(notes.issues).toHaveLength(1);
      }
      expect(finished('{"english":true,"corrections":[' + JSON.stringify(fix()) + "]")).toMatchObject({ truncated: true, issues: [issue()] });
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
    const notes = parse(reply({ corrections: [fix([issue({ fragment: "about", replacement: "" })], 1, TEXT, TEXT.replace(" about", ""))] }));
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
    const cut = `{"english":true,"corrections":[${JSON.stringify(fix())},{"id":2,"corrected":"discuss ab`;
    const notes = parse(cut);
    expect(notes.issues).toHaveLength(1);
    expect(notes.truncated).toBe(true);
    expect(parseStudyNotes('{"english":true,"corrections":[{"i', { text: TEXT, check: true }).ok).toBe(false);
  });
});

describe("取学习笔记：重试与降级", () => {
  const request = { text: TEXT, check: true };
  /** Rust 回来的样子；默认是正常写完 */
  const sent = (text: string, over: object = {}) => ({ text, finish_reason: "stop", done: true, ...over });

  /** 改好的再查一遍，没话说 */
  const fine = sent('{"english":true,"corrections":[],"vocab":[]}');
  const GOOD = "He went to school yesterday and discuss about the plan.";

  it("一次合格：温度 0；改好的那段自己再查一遍，不再要词汇", async () => {
    ipc.studyNotes.mockResolvedValueOnce(sent(reply())).mockResolvedValue(fine);
    expect((await fetchStudyNotes(request)).issues).toEqual([issue()]);
    expect(ipc.studyNotes.mock.calls).toEqual([[[TEXT], true, true, 0], [[GOOD], true, false, 0]]);
  });

  it("没有错的、不挑错的：没有改法要查，只发一次；按了重试的头一次用 0.3，换个眼光看", async () => {
    ipc.studyNotes.mockResolvedValue(sent(reply({ corrections: [] })));
    await fetchStudyNotes(request);
    await fetchStudyNotes({ text: TEXT, check: false });
    await fetchStudyNotes(request, undefined, { pressed: true });
    expect(ipc.studyNotes.mock.calls.map((call) => call.slice(1))).toEqual([[true, true, 0], [false, true, 0], [true, true, 0.3]]);
  });

  it("不合格：用温度 0.2 重试一次；还不合格就报错，不假装没有错误", async () => {
    ipc.studyNotes.mockResolvedValueOnce(sent("抱歉")).mockResolvedValueOnce(sent(reply())).mockResolvedValue(fine);
    expect((await fetchStudyNotes(request)).issues).toHaveLength(1);
    expect(ipc.studyNotes.mock.calls.map((call) => call[3])).toEqual([0, 0.2, 0]);

    ipc.studyNotes.mockReset().mockResolvedValue(sent("抱歉"));
    await expect(fetchStudyNotes(request)).rejects.toThrow("不符合格式");
    expect(ipc.studyNotes).toHaveBeenCalledTimes(2);
  });

  const missed = [fix([issue({ fragment: "She goed" })], 1, TEXT, null)];
  const lost = reply({ corrections: missed });

  it("说有错、却一条都对不上原文：再问一次；第二次找出错来就用第二次", async () => {
    ipc.studyNotes.mockResolvedValueOnce(sent(lost)).mockResolvedValueOnce(sent(reply())).mockResolvedValue(fine);
    expect((await fetchStudyNotes(request)).issues).toHaveLength(1);
  });

  it("第二次没找出错、说不是英文、不合格、断网：都留着第一次的，词汇还在，也不会变成「没有错误」", async () => {
    const seconds = [
      () => Promise.resolve(sent(reply({ corrections: [], vocab: [] }))),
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
    const bad = reply({ corrections: [], vocab: [word(), { term: "plan", pos: "n" }] });
    for (const check of [true, false]) {
      ipc.studyNotes.mockReset().mockResolvedValue(sent(bad));
      expect(await fetchStudyNotes({ text: TEXT, check })).toMatchObject({ dropped: 1, droppedIssues: 0 });
      expect(ipc.studyNotes).toHaveBeenCalledTimes(1);
    }
  });

  it("两次各取所长：错误用找得出错的那次，词汇哪次有用哪次", async () => {
    const noWords = reply({ corrections: missed, vocab: [] });
    const clean = reply({ corrections: [], vocab: [word(), word({ term: "plan" })] });
    ipc.studyNotes.mockResolvedValueOnce(sent(noWords)).mockResolvedValueOnce(sent(clean));
    const merged = await fetchStudyNotes(request);
    expect(merged.vocab.map((item) => item.term)).toEqual(["discuss", "plan"]);
    expect(merged).toMatchObject({ issues: [], droppedIssues: 1 }); // 仍然不能说「没有错误」

    ipc.studyNotes.mockReset().mockResolvedValueOnce(sent(lost)).mockResolvedValueOnce(sent(reply({ vocab: [] }))).mockResolvedValue(fine);
    expect(await fetchStudyNotes(request)).toMatchObject({ issues: [issue()], vocab: [word()], dropped: 0 });
  });

  it("自动重试的那次词少、断在半路：第一次给的词都留着", async () => {
    const many = reply({ corrections: missed, vocab: ["discuss", "plan", "school"].map((term) => word({ term })) });
    const stub = reply({ vocab: [word()] });
    for (const second of [sent(stub), sent(stub.slice(0, -1), { finish_reason: "length" })]) {
      ipc.studyNotes.mockReset().mockResolvedValueOnce(sent(many)).mockResolvedValueOnce(second).mockResolvedValue(fine);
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
    const cut = { ...parse(reply({ corrections: [] })), truncated: true };
    expect(combine(cut, parse(reply({ corrections: [] })))).toMatchObject({ issues: [], truncated: false });
  });

  it("只要词汇、模型却说不是英文：重试一次，还这么说就报错，不悄悄收起来", async () => {
    ipc.studyNotes.mockResolvedValue(sent('{"english":false}'));
    await expect(fetchStudyNotes({ text: "Mapo tofu.", check: false })).rejects.toThrow("不是英文");
    expect(ipc.studyNotes).toHaveBeenCalledTimes(2);
  });

  it("有没有写完听模型服务的：stop、或只有 [DONE] 算写完；撞上限、连接提前断了不算", async () => {
    const slip = reply({ corrections: [] }).replace(/\}\]\}$/, "]}"); // 最后一个词少一个 }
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

  describe("照着改完再查，不能说改错了", () => {
    const LAZY = "She don't know it since last week. He like tea.";
    const KNOWN = "She hasn't known it since last week. He likes tea.";
    const agree = (fragment: string, replacement: string, id: number, text: string, explanation = "主谓一致") => fix([issue({ fragment, replacement, explanation })], id, text);
    const half = [agree("don't know", "doesn't know", 1, "She don't know it since last week."), agree("He like", "He likes", 2, "He like tea.")];
    const tense = [agree("doesn't know", "hasn't known", 1, "She doesn't know it since last week.", "since 配完成时")];
    const answer = (corrections: object[], vocab: object[] = []) => sent(JSON.stringify({ english: true, corrections, vocab }));
    /** 取来就记下，像界面那样（useStudyNotes 的 keep） */
    const fetchAndKeep: typeof fetchStudyNotes = async (request, isCurrent, how) => {
      const notes = await fetchStudyNotes(request, isCurrent, how);
      how?.advice?.remember(read(request.text), notes.edits ?? []);
      return notes;
    };
    /** 照界面上列的一条条改 */
    const follow = (text: string, notes: StudyNotes, take = notes.issues.length) =>
      notes.issues.slice(0, take).reduce((now, item) => now.replace(item.fragment, item.replacement), text);

    it("改了一半的，自己再查时发现了：并成一条，直接给最后的写法", async () => {
      ipc.studyNotes.mockResolvedValueOnce(answer(half)).mockResolvedValueOnce(answer(tense)).mockResolvedValue(fine);
      const notes = await fetchStudyNotes({ text: LAZY, check: true });
      expect(notes.issues.map((item) => [item.fragment, item.replacement])).toEqual([["don't know", "hasn't known"], ["He like", "He likes"]]);
      expect(notes.issues[0].explanation).toBe("主谓一致。since 配完成时。");
      expect(follow(LAZY, notes)).toBe(KNOWN);
      expect(ipc.studyNotes.mock.calls.map((call) => call[0].join(" "))).toEqual([LAZY, "She doesn't know it since last week. He likes tea.", KNOWN]);
    });

    it("头一次漏了、再查时才看见的：这次就说，不留到下一次；最多再查两遍", async () => {
      ipc.studyNotes.mockResolvedValueOnce(answer([half[0]])).mockResolvedValue(answer([half[1]]));
      const notes = await fetchStudyNotes({ text: LAZY, check: true });
      expect(notes.issues.map((item) => item.fragment)).toEqual(["don't know", "He like"]);
      expect(ipc.studyNotes).toHaveBeenCalledTimes(3);
    });

    it("再查没查成（断网、不合格、说不是英文）、用户换了一篇：已经有的照样给", async () => {
      for (const bad of [() => Promise.reject("断网"), () => Promise.resolve(sent("抱歉")), () => Promise.resolve(sent('{"english":false}'))]) {
        ipc.studyNotes.mockReset().mockResolvedValueOnce(answer(half)).mockImplementation(bad);
        expect((await fetchStudyNotes({ text: LAZY, check: true })).issues).toHaveLength(2);
        expect(ipc.studyNotes).toHaveBeenCalledTimes(2);
      }
      ipc.studyNotes.mockReset().mockResolvedValue(answer(half));
      expect((await fetchStudyNotes({ text: LAZY, check: true }, () => false)).issues).toHaveLength(2);
      expect(ipc.studyNotes).toHaveBeenCalledTimes(1);
    });

    it("模型下一次偏要挑自己给的写法：全照着改了的没有错，只改了一处的只剩没改的那处，说法不变", async () => {
      const advice = createAdvice();
      ipc.studyNotes.mockResolvedValueOnce(answer(half)).mockResolvedValueOnce(answer(tense)).mockResolvedValue(fine);
      const first = await fetchAndKeep({ text: LAZY, check: true }, undefined, { advice });
      const picky = [agree("hasn't known", "didn't know", 1, "She hasn't known it since last week."), agree("likes tea", "likes the tea", 2, "He likes tea.")];
      for (const pressed of [false, true]) {
        ipc.studyNotes.mockReset().mockResolvedValue(answer(picky, [word()]));
        const again = await fetchAndKeep({ text: follow(LAZY, first), check: true }, undefined, { advice, pressed });
        expect(again).toMatchObject({ issues: [], droppedIssues: 0 });
        expect(again.vocab).toHaveLength(1);
        expect(ipc.studyNotes).toHaveBeenCalledTimes(1);
      }
      ipc.studyNotes.mockReset().mockResolvedValue(answer(picky.slice(0, 1)));
      const partly = await fetchAndKeep({ text: follow(LAZY, first, 1), check: true }, undefined, { advice });
      expect(partly.issues).toEqual([first.issues[1]]);
    });

    it("旁边新写的句子照样查；认得的那句不受牵连", async () => {
      const advice = createAdvice();
      ipc.studyNotes.mockResolvedValueOnce(answer(half)).mockResolvedValueOnce(answer(tense)).mockResolvedValue(fine);
      await fetchAndKeep({ text: LAZY, check: true }, undefined, { advice });
      const more = `Hi Tom. ${KNOWN} They was late.`;
      ipc.studyNotes
        .mockReset()
        .mockResolvedValueOnce(answer([agree("hasn't known", "didn't know", 2, "She hasn't known it since last week."), agree("They was", "They were", 4, "They was late.")]))
        .mockResolvedValue(answer([agree("hasn't known", "didn't know", 2, "She hasn't known it since last week.")]));
      const notes = await fetchAndKeep({ text: more, check: true }, undefined, { advice });
      expect(notes.issues.map((item) => item.fragment)).toEqual(["They was"]);
      expect(ipc.studyNotes).toHaveBeenCalledTimes(2);
    });

    it("有一句只改了一半、旁边又有新的错：自己再查的是两处都改好的样子，跟用户改完会发来的一样", async () => {
      const advice = createAdvice();
      ipc.studyNotes.mockResolvedValueOnce(answer(half)).mockResolvedValueOnce(answer(tense)).mockResolvedValue(fine);
      await fetchAndKeep({ text: LAZY, check: true }, undefined, { advice });
      ipc.studyNotes.mockReset().mockResolvedValueOnce(answer([agree("They was", "They were", 1, "They was late.")])).mockResolvedValue(fine);
      const notes = await fetchAndKeep({ text: `They was late. ${LAZY}`, check: true }, undefined, { advice });
      expect(notes.issues.map((item) => item.fragment)).toEqual(["They was", "don't know", "He like"]);
      expect(ipc.studyNotes.mock.calls[1][0].join(" ")).toBe(`They were late. ${KNOWN}`);
    });

    it("再查时把两句连成了一句：两句并成一处，照着改完正好是查过的那段，也记得住", async () => {
      const advice = createAdvice();
      const text = "Although it rained. We go out yesterday.";
      const joined = "Although it rained, we went out yesterday.";
      ipc.studyNotes
        .mockResolvedValueOnce(answer([fix([issue({ fragment: "rained.", replacement: "rained," })], 1, "Although it rained."), agree("We go", "We went", 2, "We go out yesterday.")]))
        .mockResolvedValueOnce(answer([fix([issue({ fragment: "We", replacement: "we" })], 1, "Although it rained, We went out yesterday.")]))
        .mockResolvedValue(fine);
      const notes = await fetchAndKeep({ text, check: true }, undefined, { advice });
      expect(follow(text, notes)).toBe(joined);
      ipc.studyNotes.mockReset().mockResolvedValue(answer([agree("rained, we", "rained; we", 1, joined)]));
      expect((await fetchAndKeep({ text: joined, check: true }, undefined, { advice })).issues).toEqual([]);
    });

    it("再查时一处改动从前一句跨到后一句：不能悄悄丢了", async () => {
      const text = "I really really really went home. Yes.";
      const goal = "I went home, yes.";
      ipc.studyNotes
        .mockResolvedValueOnce(answer([fix([issue({ fragment: "really really really went home.", replacement: "went home," })], 1, "I really really really went home.")]))
        .mockResolvedValueOnce(answer([fix([issue({ fragment: "went home, Yes", replacement: "went home, yes" })], 1, "I went home, Yes.")]))
        .mockResolvedValue(fine);
      expect(follow(text, await fetchStudyNotes({ text, check: true }))).toBe(goal);
      expect(ipc.studyNotes.mock.lastCall?.[0]).toEqual([goal]);
    });

    it("模型见什么都要挑、还会把句子拆开连上：照着改完再发来，自己改过的句子一处也不再挑", async () => {
      let seed = 5;
      const random = (limit: number) => (seed = (seed * 48271) % 2147483647) % limit;
      const pick = <T,>(items: T[]) => items[random(items.length)];
      const tidy = (value: string) => value.replace(/\s+/g, " ").replace(/ (?=[.,]|$)/g, "").trim();
      let nags = 2;
      let sent = 0; // 这一轮发了几次：第三次（最后一次再查）不挑，查过的那段就是最后的样子
      let seen = "";
      ipc.studyNotes.mockImplementation(async (sentences: string[]) => {
        sent += 1;
        seen = sentences.join(" ");
        if (nags > 1 && sent === 3) return fine;
        return answer(
          sentences.flatMap((text, index) => {
            const found = pick([...text.matchAll(/[A-Za-z]+[.,]?/g)]);
            if (!found || random(nags)) return [];
            const [word] = found;
            const now = /\.$/.test(word) && random(2) ? word.replace(".", ",") : pick(["alpha", "beta gamma", "delta. Then", ""]) + (/[.,]$/.exec(word)?.[0] ?? "");
            const corrected = tidy(text.slice(0, found.index) + now + text.slice(found.index + word.length));
            return /[a-z]/i.test(corrected) ? [{ id: index + 1, corrected, issues: [issue({ fragment: word, replacement: now })] }] : [];
          }),
        );
      });
      let checked = 0;
      for (let round = 0; round < 400; round += 1) {
        const words = ["he", "go", "to", "the", "school", "a", "is", "very", "and", "Tom"];
        const text = Array.from({ length: 1 + random(3) }, () => `The ${Array.from({ length: 2 + random(5) }, () => pick(words)).join(" ")}.`).join(" ");
        const advice = createAdvice();
        nags = 2;
        sent = 0;
        const first = await fetchAndKeep({ text, check: true }, undefined, { advice });
        if (first.issues.length === 0 || first.issues.some((item) => item.times)) continue;
        checked += 1;
        const places = first.issues.map((item) => ({ item, at: findWhole(text, item.fragment) })).sort((x, y) => y.at - x.at);
        const fixed = places.reduce((now, { item, at }) => now.slice(0, at) + item.replacement + now.slice(at + item.fragment.length), text);
        if (sent === 3) expect(tidy(fixed), JSON.stringify([text, first.issues])).toBe(tidy(seen));
        const before = read(text);
        const ours = read(applyEdits(before, first.edits ?? []));
        nags = 1;
        const again = await fetchAndKeep({ text: fixed, check: true }, undefined, { advice });
        // 发回来的那段里，改过的句子（和原来哪句都不一样）一个词都不许再动
        const now = read(fixed);
        const old = before.sentences.map((one) => before.words.slice(one.from, one.to).join(" "));
        const touched = now.sentences
          .filter((one) => !old.includes(now.words.slice(one.from, one.to).join(" ")) && (again.edits ?? []).some((edit) => edit.from < one.to && one.from < edit.to))
          .map((one) => now.words.slice(one.from, one.to).join(" "));
        expect(ours.words.join(" ")).toBe(now.words.join(" "));
        expect(touched, JSON.stringify([text, fixed])).toEqual([]);
      }
      expect(checked).toBeGreaterThan(150);
    });

    it("认得的那句只改了一半，再查时又在别处挑出错来：各列各的，不重复", async () => {
      const advice = createAdvice();
      ipc.studyNotes.mockResolvedValueOnce(answer(half)).mockResolvedValueOnce(answer(tense)).mockResolvedValue(fine);
      await fetchAndKeep({ text: LAZY, check: true }, undefined, { advice });
      const text = `They was late. ${LAZY}`;
      ipc.studyNotes
        .mockReset()
        .mockResolvedValueOnce(answer([agree("They was", "They were", 1, "They was late.")]))
        .mockResolvedValueOnce(answer([agree("were late", "were very late", 1, "They were late.")]))
        .mockResolvedValue(fine);
      const notes = await fetchAndKeep({ text, check: true }, undefined, { advice });
      expect(notes.issues.map((item) => item.fragment)).toEqual(["They was late", "don't know", "He like"]);
      expect(ipc.studyNotes.mock.calls[2][0].join(" ")).toBe(`They were very late. ${KNOWN}`);
    });

    it("原句再发来一次：同样的话给同样的说法；按了重试才重新看", async () => {
      const advice = createAdvice();
      ipc.studyNotes.mockResolvedValueOnce(answer(half)).mockResolvedValueOnce(answer(tense)).mockResolvedValue(fine);
      const first = await fetchAndKeep({ text: LAZY, check: true }, undefined, { advice });
      const other = [agree("don't know", "didn't know", 1, "She don't know it since last week.")];
      ipc.studyNotes.mockReset().mockResolvedValue(answer(other));
      expect((await fetchAndKeep({ text: LAZY, check: true }, undefined, { advice })).issues).toEqual(first.issues);
      ipc.studyNotes.mockReset().mockResolvedValueOnce(answer(other)).mockResolvedValue(fine);
      expect((await fetchAndKeep({ text: LAZY, check: true }, undefined, { advice, pressed: true })).issues[0].replacement).toBe("didn't know");
    });
  });
});
