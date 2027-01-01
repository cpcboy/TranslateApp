import { describe, expect, it } from "vitest";
import type { StudyIssue } from "../../lib/studyNotes";
import {
  AUTO_TRANSLATE_DELAY_MS,
  isImmediateTranslateShortcut,
  issuesStillRelevant,
  mirrorSelectionRect,
  readTextareaSelection,
  shouldAutoTranslate,
  shouldFocusTopInputOnWindowFocus,
} from "./sourceEdit";

const issue = (fragment: string): StudyIssue => ({
  fragment,
  replacement: "fix",
  category: "word_choice",
  explanation: "x",
});

describe("shouldAutoTranslate", () => {
  it("空白、未改动（仅差首尾空白）不触发；有实际改动才触发", () => {
    expect(AUTO_TRANSLATE_DELAY_MS).toBe(800);
    expect(shouldAutoTranslate("", "Hello world.")).toBe(false);
    expect(shouldAutoTranslate("   \n\t ", "Hello world.")).toBe(false);
    expect(shouldAutoTranslate("Hello world.", "Hello world.")).toBe(false);
    expect(shouldAutoTranslate("  Hello world.\n", "Hello world.")).toBe(false);
    expect(shouldAutoTranslate("Hello back.", "Hello world.")).toBe(true);
  });
});

describe("isImmediateTranslateShortcut", () => {
  it("认 ⌘Enter 与 Ctrl+Enter；普通 Enter 或输入法组字时不拦", () => {
    expect(isImmediateTranslateShortcut({ key: "Enter", metaKey: true, ctrlKey: false })).toBe(true);
    expect(isImmediateTranslateShortcut({ key: "Enter", metaKey: false, ctrlKey: true })).toBe(true);
    expect(isImmediateTranslateShortcut({ key: "Enter", metaKey: false, ctrlKey: false })).toBe(false);
    expect(isImmediateTranslateShortcut({ key: "a", metaKey: true, ctrlKey: false })).toBe(false);
    expect(isImmediateTranslateShortcut({ key: "Enter", metaKey: true, ctrlKey: false, isComposing: true })).toBe(false);
    expect(isImmediateTranslateShortcut({ key: "Enter", metaKey: true, ctrlKey: false, keyCode: 229 })).toBe(false);
  });
});

describe("shouldFocusTopInputOnWindowFocus", () => {
  it("焦点在原文编辑器里时不抢回顶部输入框，其余情况照常聚焦顶部", () => {
    expect(shouldFocusTopInputOnWindowFocus(null)).toBe(true);
    expect(shouldFocusTopInputOnWindowFocus({})).toBe(true);
    expect(shouldFocusTopInputOnWindowFocus({ hasAttribute: () => false })).toBe(true);
    expect(shouldFocusTopInputOnWindowFocus({ hasAttribute: (name) => name === "data-source-editor" })).toBe(false);
  });
});

describe("issuesStillRelevant", () => {
  const source = "I sent your report retune to Codex to be fixed.";
  const issues = [issue("retune")];

  it("原文未变或无问题时原样返回；清空时全部收掉", () => {
    expect(issuesStillRelevant(source, source, issues)).toBe(issues);
    expect(issuesStillRelevant(source, "other", [])).toEqual([]);
    expect(issuesStillRelevant(source, "   ", issues)).toEqual([]);
  });

  it("小改几个词保留旧列表；全选换了一段无关文字则立刻清掉", () => {
    expect(issuesStillRelevant(source, "I sent your report back to Codex to be fixed.", issues)).toBe(issues);
    expect(issuesStillRelevant(source, "Completely different sentence about weather tomorrow.", issues)).toEqual([]);
  });

  it("重叠词数按实例计，不能用少量高频词重复凑满阈值", () => {
    expect(issuesStillRelevant("a b c d e f", "a a a a a a", issues)).toEqual([]);
  });
});

describe("readTextareaSelection", () => {
  it("未选中、折叠光标、纯标点或表情都返回 null", () => {
    expect(readTextareaSelection(null)).toBeNull();
    expect(readTextareaSelection({ value: "hello", selectionStart: null, selectionEnd: null })).toBeNull();
    expect(readTextareaSelection({ value: "hello", selectionStart: 2, selectionEnd: 2 })).toBeNull();
    expect(readTextareaSelection({ value: "hello ... 😀", selectionStart: 5, selectionEnd: 12 })).toBeNull();
  });

  it("支持正向与反向选区，去掉选区首尾空白并以选中词为中心切上下文", () => {
    const prefix = "filler ".repeat(100);
    const value = `${prefix}  review  in depth`;
    const start = prefix.length;
    const end = start + "  review  ".length;
    const forward = readTextareaSelection({ value, selectionStart: start, selectionEnd: end });
    const backward = readTextareaSelection({ value, selectionStart: end, selectionEnd: start });
    expect(forward).toEqual({
      text: "review",
      context: expect.stringContaining("review"),
      start,
      end,
    });
    expect(backward).toEqual(forward);
    expect(forward?.context).toContain("in depth");
  });
});

describe("mirrorSelectionRect", () => {
  it("没有 DOM Range 环境或 mirror 为空时回退到容器左上角附近", () => {
    expect(mirrorSelectionRect(null, 0, 4, { left: 100, top: 200 })).toEqual({ left: 124, bottom: 248 });
  });
});
