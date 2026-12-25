import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { StudyNotes } from "../../lib/studyNotes";
import { StudyPanel, studySummary } from "./StudyPanel";
import type { StudyState } from "./useStudyNotes";

const notes = (over: Partial<StudyNotes> = {}): StudyState => ({
  status: "done",
  notes: {
    english: true,
    disputed: false,
    issues: [{ fragment: "He go", replacement: "He went", category: "tense", explanation: "yesterday 要用过去式。" }],
    vocab: [{ term: "discuss", pos: "v", meaning: "讨论", synonyms: ["talk about", "go over"] }],
    dropped: 0,
    droppedIssues: 0,
    capped: false,
    truncated: false,
    ...over,
  },
});
const render = (study: StudyState, props: { check?: boolean; open?: boolean } = {}) =>
  renderToStaticMarkup(<StudyPanel study={study} check open onToggle={() => {}} onRetry={() => {}} {...props} />);

describe("学习笔记面板", () => {
  it("写错的地方：原写法、改法、类别、原因都看得见，不用悬停", () => {
    const html = render(notes());
    expect(html).toMatch(/<del[^>]*>He go<\/del>/);
    expect(html).toMatch(/<ins[^>]*>He went<\/ins>/);
    expect(html).toContain("时态");
    expect(html).toContain("yesterday 要用过去式。");
  });

  it("重点词汇：词、词性、词义、近义词", () => {
    const html = render(notes());
    expect(html).toContain("discuss");
    expect(html).toContain("v.");
    expect(html).toContain("讨论");
    expect(html).toContain("talk about / go over");
  });

  it("读屏听得到「改为」，但它不是正文里的字：选中一整行去朗读，不会多念出来", () => {
    const html = render(notes());
    expect(html).toMatch(/<span role="img" aria-label="改为"[^>]*>→<\/span>/);
    expect(html.replace(/<[^>]+>/g, "")).not.toContain("改为");
  });

  it("每个重点词旁边一颗朗读，读的是词本身；收起时没有", () => {
    const vocab = ["discuss", "put off"].map((term) => ({ term, pos: "v", meaning: "x", synonyms: ["y"] }));
    const labels = (html: string) => [...html.matchAll(/aria-label="朗读 ([^"]+)"/g)].map((match) => match[1]);
    expect(labels(render(notes({ vocab })))).toEqual(["discuss", "put off"]);
    expect(labels(render(notes({ vocab }), { open: false }))).toEqual([]);
  });

  it("整段该删：写「删掉」，不留一个空的改法", () => {
    const html = render(notes({ issues: [{ fragment: "about", replacement: "", category: "x", explanation: "多余。" }] }));
    expect(html).toContain("删掉");
    expect(html).not.toContain("<ins");
    expect(html).toContain("语法"); // 名单外的类别
  });

  it("没有错误：明说没发现；有略过的、没写完的，就不能这么说", () => {
    expect(render(notes({ issues: [] }))).toContain("没发现语法和用词错误");
    for (const over of [{ dropped: 1, droppedIssues: 1 }, { truncated: true }]) {
      const html = render(notes({ issues: [], ...over }));
      expect(html).not.toContain("没发现");
      expect(html).toMatch(/已略过|没有写完/);
    }
  });

  it("只是略过了一个重点词：没有错误这句话照说，也说明略过了", () => {
    const html = render(notes({ issues: [], dropped: 1 }));
    expect(html).toContain("没发现语法和用词错误");
    expect(html).toContain("有 1 条");
  });

  it("列满上限：说「至少」，说明后面可能还有", () => {
    const html = render(notes({ capped: true }));
    expect(html).toContain("至少 1 处要改");
    expect(html).toContain("最多列 20 处");
  });

  it("每份笔记都能重试，收起着也能：「没发现错误」可能是模型看漏了", () => {
    for (const over of [{}, { issues: [] }, { truncated: true }, { capped: true }]) {
      for (const open of [true, false]) expect(render(notes(over), { open }).match(/重试/g), JSON.stringify(over)).toHaveLength(1);
    }
  });

  it("正在重问：原来的笔记还在，按钮先不能点；没问成：笔记也在，说清为什么", () => {
    const asking = render({ ...notes(), again: "loading" } as StudyState);
    expect(asking).toContain("He went");
    expect(asking).toContain("正在重新检查");
    expect(asking).toMatch(/<button[^>]*disabled=""[^>]*>重试/);
    const failed = { ...notes(), again: { message: "断网", failed: true } } as StudyState;
    expect(render(failed)).toContain("He went");
    expect(render(failed)).toContain("重新检查没成：断网，上面是原来的笔记");
    expect(render(failed, { open: false })).toContain("重新检查没成"); // 收起时也看得见
    // 问成了、只是没换：不说「没成」
    const same = { ...notes(), again: { message: "这次找出来的更少，留着原来的", failed: false } } as StudyState;
    expect(render(same)).toContain("又查了一次：这次找出来的更少，留着原来的");
    expect(render(same) + render(same, { open: false })).not.toContain("没成");
  });

  it("模型说不是英文、其实确认是：说一声没检查，给重试，不说「没发现错误」", () => {
    const html = render(notes({ english: false, disputed: true, issues: [], vocab: [] }));
    expect(html).toContain("模型认为这段不是英文，没有检查写法");
    expect(html).toContain("重试");
    expect(html).not.toMatch(/没发现|没有要/);
  });

  it("同样的写法报了几次：写明只标出第一处", () => {
    const [first] = (notes() as { notes: StudyNotes }).notes.issues;
    expect(render(notes({ issues: [{ ...first, times: 2 }] }))).toContain("报了 2 次");
    expect(render(notes())).not.toContain("报了");
  });

  it("词没拿到（断在前面、全被略过）不说成「没有要记的词」；真没有才这么说", () => {
    for (const over of [{ truncated: true }, { dropped: 2 }]) {
      const html = render(notes({ vocab: [], ...over }));
      expect(html).toContain("这次没能列出重点词汇");
      expect(html).not.toContain("没有要单独记的词");
    }
    expect(render(notes({ vocab: [], dropped: 1, droppedIssues: 1 }))).toContain("没有要单独记的词");
  });

  it("译成英文的那种：只有词汇，不提写错", () => {
    const html = render(notes({ issues: [] }), { check: false });
    expect(html).not.toContain("写错的地方");
    expect(html).not.toContain("没发现");
    expect(html).toContain("重点词汇");
  });

  it("收起时标题栏仍说得出有几处错、几个词，内容不画", () => {
    const html = render(notes(), { open: false });
    expect(html).toContain("1 处要改 · 1 个重点词");
    expect(html).toContain('aria-expanded="false"');
    expect(html).not.toContain("He went");
  });

  it("收起时也说得出有略过的、没写完的：不能只剩一句「没有要记的词」", () => {
    const html = render(notes({ issues: [], vocab: [], dropped: 1 }), { open: false });
    expect(html).toContain("略过 1 条");
    expect(html).not.toContain("没有要记的词");
    expect(render(notes({ truncated: true }), { open: false })).toContain("没写完");
  });

  it("失败：说明原因、给重试，收起状态下也看得见", () => {
    const html = render({ status: "error", message: "连不上" }, { open: false });
    expect(html).toContain('role="alert"');
    expect(html).toContain("学习笔记没有生成：连不上。");
    // 窗口小、字号大时这一块比面板高：要能滚到「重试」
    expect(html).toMatch(/role="alert" class="min-h-0 overflow-y-auto/);
    expect(html).toContain("重试");
  });

  it("标题栏的一句话", () => {
    expect(studySummary({ status: "loading" }, true)).toContain("检查写法");
    expect(studySummary({ status: "loading" }, false)).not.toContain("检查");
    expect(studySummary(notes({ issues: [] }), true)).toBe("没发现错误 · 1 个重点词");
    expect(studySummary(notes({ issues: [], dropped: 2 }), true)).toBe("没发现错误 · 1 个重点词 · 略过 2 条");
    expect(studySummary(notes({ issues: [], dropped: 2, droppedIssues: 2 }), true)).toBe("1 个重点词 · 略过 2 条");
    expect(studySummary(notes({ issues: [], vocab: [] }), false)).toBe("没有要记的词");
  });
});
