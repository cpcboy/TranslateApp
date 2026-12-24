import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { StudyNotes } from "../../lib/studyNotes";
import { StudyPanel, studySummary } from "./StudyPanel";
import type { StudyState } from "./useStudyNotes";

const notes = (over: Partial<StudyNotes> = {}): StudyState => ({
  status: "done",
  notes: {
    english: true,
    issues: [{ fragment: "He go", replacement: "He went", category: "tense", explanation: "yesterday 要用过去式。" }],
    vocab: [{ term: "discuss", pos: "v", meaning: "讨论", synonyms: ["talk about", "go over"] }],
    dropped: 0,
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

  it("整段该删：写「删掉」，不留一个空的改法", () => {
    const html = render(notes({ issues: [{ fragment: "about", replacement: "", category: "x", explanation: "多余。" }] }));
    expect(html).toContain("删掉");
    expect(html).not.toContain("<ins");
    expect(html).toContain("语法"); // 名单外的类别
  });

  it("没有错误：明说没发现；有略过的、没写完的，就不能这么说", () => {
    expect(render(notes({ issues: [] }))).toContain("没发现语法和用词错误");
    for (const over of [{ dropped: 1 }, { truncated: true }]) {
      const html = render(notes({ issues: [], ...over }));
      expect(html).not.toContain("没发现");
      expect(html).toMatch(/已略过|没有写完/);
    }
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
    expect(html).toContain("重试");
  });

  it("标题栏的一句话", () => {
    expect(studySummary({ status: "loading" }, true)).toContain("检查写法");
    expect(studySummary({ status: "loading" }, false)).not.toContain("检查");
    expect(studySummary(notes({ issues: [] }), true)).toBe("没发现错误 · 1 个重点词");
    expect(studySummary(notes({ issues: [], dropped: 2 }), true)).toBe("1 个重点词 · 略过 2 条");
    expect(studySummary(notes({ issues: [], vocab: [] }), false)).toBe("没有要记的词");
  });
});
