import { describe, expect, it } from "vitest";
import {
  boardDescription,
  boardLabel,
  buildNotesStudyInput,
  buildTextStudyInput,
  buildWordStudyInput,
  formatWindowRange,
  frequencyPercent,
  lookupTargetWord,
  RANKING_LIMIT,
  RANKING_WINDOW_DAYS,
  subKindLabel,
} from "./rankings";
import type { StudyNotes } from "./studyNotes";
import { makeEntry } from "./testing";

describe("排行榜纯逻辑与事件构造", () => {
  it("常量与榜单标签定义一致（近 30 天、上限 1000 条）", () => {
    expect(RANKING_WINDOW_DAYS).toBe(30);
    expect(RANKING_LIMIT).toBe(1000);
    expect(boardLabel("lookup_word")).toBe("高频查词");
    expect(boardLabel("lookup_grammar")).toBe("高频语法");
    expect(boardLabel("mistake")).toBe("高频易错");
    expect(boardDescription("lookup_word")).toContain("不同句子");
    expect(subKindLabel("mistake_pattern")).toBe("易错句型");
  });

  it("窗口区间格式化：同年省年份、跨年保年份", () => {
    expect(formatWindowRange("2026-11-28", "2026-12-27")).toBe("11-28 ~ 12-27");
    expect(formatWindowRange("2026-12-15", "2027-01-13")).toBe("2026-12-15 ~ 2027-01-13");
    expect(formatWindowRange("", "")).toBe("近 30 天");
  });

  it("频次条宽度归一化且保底可见宽度", () => {
    expect(frequencyPercent(0, 10)).toBe(0);
    expect(frequencyPercent(10, 10)).toBe(100);
    expect(frequencyPercent(1, 100)).toBe(4);
    expect(frequencyPercent(5, 10)).toBe(50);
  });

  it("仅英文查词项与英文易错词提供跳查词入口", () => {
    expect(lookupTargetWord({ board: "lookup_word", sub_kind: "word", display_label: "receive" })).toBe("receive");
    expect(lookupTargetWord({ board: "mistake", sub_kind: "mistake_word", display_label: "discuss" })).toBe("discuss");
    expect(lookupTargetWord({ board: "lookup_grammar", sub_kind: "grammar", display_label: "现在完成时" })).toBeNull();
    expect(lookupTargetWord({ board: "mistake", sub_kind: "mistake_grammar", display_label: "时态错误" })).toBeNull();
  });

  it("查词与文本翻译学习事件准确携带词头、纠错和语言信息", () => {
    const wordInput = buildWordStudyInput({
      query: "recieve",
      entry: makeEntry("receive", "en"),
      untranslated: false,
      correction: { corrected: "receive", explanation: "c 后面写 ei。" },
    });
    expect(wordInput.headword).toBe("receive");
    expect(wordInput.phoneticPos).toContain("/x/");
    expect(wordInput.glossSummary).not.toContain("/x/");
    expect(wordInput.glossSummary).toContain("充电");
    expect(wordInput.corrected).toBe("receive");
    expect(wordInput.correctionExplanation).toBe("c 后面写 ei。");

    const textInput = buildTextStudyInput({
      source: "I have finished it.",
      text: "我已经完成了。",
      languages: {
        source: { code: "en", name: "英文", native: "English" },
        source_confident: true,
        target: { code: "zh", name: "中文", native: "简体中文" },
      },
    });
    expect(textInput.sourceLang).toBe("en");
    expect(textInput.sourceConfident).toBe(true);
    expect(textInput.targetLang).toBe("zh");
  });

  it("学习笔记事件为每条错误准确匹配所在原句", () => {
    const notes: StudyNotes = {
      english: true,
      disputed: false,
      issues: [
        {
          fragment: "He go",
          replacement: "He went",
          category: "tense",
          explanation: "昨天发生的事用过去式。",
        },
      ],
      vocab: [
        { term: "resilient", pos: "adj", meaning: "有韧性的", synonyms: ["tough"] },
      ],
      dropped: 0,
      droppedIssues: 0,
      capped: false,
      truncated: false,
    };
    const input = buildNotesStudyInput(true, notes, "The first sentence is fine. He go to work yesterday.");
    expect(input.issues).toHaveLength(1);
    expect(input.issues[0].sentence).toBe("He go to work yesterday.");
    expect(input.vocab).toHaveLength(1);
  });
});
