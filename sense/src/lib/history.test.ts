import { beforeEach, describe, expect, it } from "vitest";
import {
  buildTextHistoryInput,
  buildWordHistoryInput,
  clearTextHistoryLinks,
  findTextHistoryIds,
  formatHistoryTime,
  HISTORY_LIMIT,
  historyDirectionLabel,
  historyKindLabel,
  historyLanguagePair,
  neighborIds,
  onTextHistorySaved,
  parseSavedStudyNotes,
  parseWordHistoryPayload,
  registerTextHistory,
  serializeSavedStudyNotes,
  summarizeWordEntry,
} from "./history";
import type { StudyNotes } from "./studyNotes";
import { makeEntry } from "./testing";

beforeEach(() => {
  clearTextHistoryLinks();
});

describe("查词历史构建与校验", () => {
  it("英文查词：保存完整卡片、拼写改正、可搜索摘要与中英方向", () => {
    const entry = makeEntry("receive", "en");
    const input = buildWordHistoryInput({
      query: "recieve",
      entry,
      warnings: ["测试提示"],
      untranslated: false,
      correction: { corrected: "receive", explanation: "c 后面写 ei。" },
      model: "deepseek-chat",
    });

    expect(input.kind).toBe("word");
    expect(input.sourceText).toBe("recieve");
    expect(input.headword).toBe("receive");
    expect(input.resultText).toBe(summarizeWordEntry(entry));
    expect(input.resultText).toContain("充电");
    expect(input.sourceLang).toBe("en");
    expect(input.targetLang).toBe("zh");
    expect(input.untranslated).toBe(false);

    const parsed = parseWordHistoryPayload("recieve", input.payloadJson ?? null);
    expect(parsed.ok).toBe(true);
    if (!parsed.ok) return;
    expect(parsed.entry.word).toBe("receive");
    expect(parsed.warnings).toEqual(["测试提示"]);
    expect(parsed.untranslated).toBe(false);
    expect(parsed.correction).toEqual({ corrected: "receive", explanation: "c 后面写 ei。" });
  });

  it("中文输入先译英文与未译成英文的降级卡都能如实保留标记", () => {
    const okInput = buildWordHistoryInput({
      query: "充电",
      entry: makeEntry("recharge", "en"),
      warnings: [],
      untranslated: false,
      correction: null,
      model: "deepseek-chat",
    });
    expect(okInput.sourceLang).toBe("zh");
    expect(okInput.targetLang).toBe("en");
    expect(okInput.headword).toBe("recharge");

    const degradedInput = buildWordHistoryInput({
      query: "充电",
      entry: makeEntry("充电", "zh"),
      warnings: [],
      untranslated: true,
      correction: null,
      model: "deepseek-chat",
    });
    expect(degradedInput.sourceLang).toBe("zh");
    expect(degradedInput.targetLang).toBe("zh");
    expect(degradedInput.untranslated).toBe(true);
    const parsed = parseWordHistoryPayload("充电", degradedInput.payloadJson ?? null);
    expect(parsed.ok && parsed.untranslated).toBe(true);
  });

  it("损坏或缺失的 payload（含版本、warnings、untranslated 字段损坏）返回 ok: false，不崩也不假装成功", () => {
    expect(parseWordHistoryPayload("charge", null)).toEqual({ ok: false });
    expect(parseWordHistoryPayload("charge", "{bad json")).toEqual({ ok: false });
    expect(parseWordHistoryPayload("charge", JSON.stringify({ version: 1, entry: { word: "x" }, warnings: [], untranslated: false }))).toEqual({
      ok: false,
    });
    const entry = makeEntry("charge", "en");
    expect(parseWordHistoryPayload("charge", JSON.stringify({ version: 2, entry, warnings: [], untranslated: false }))).toEqual({ ok: false });
    expect(parseWordHistoryPayload("charge", JSON.stringify({ version: 1, entry, warnings: [123], untranslated: false }))).toEqual({ ok: false });
    expect(parseWordHistoryPayload("charge", JSON.stringify({ version: 1, entry, warnings: [], untranslated: "yes" }))).toEqual({ ok: false });
    expect(parseWordHistoryPayload("charge", JSON.stringify({ version: 1, entry, warnings: [], untranslated: false, correction: 42 }))).toEqual({
      ok: false,
    });
  });
});

describe("文本翻译历史与学习笔记序列化", () => {
  it("构造文本历史入参并还原 LanguagePair", () => {
    const input = buildTextHistoryInput({
      source: "Hello world.",
      text: "你好，世界。",
      languages: {
        source: { code: "en", name: "英文", native: "English" },
        source_confident: true,
        target: { code: "zh", name: "中文", native: "简体中文" },
      },
      model: "deepseek-chat",
      truncated: true,
    });
    expect(input.kind).toBe("text");
    expect(input.truncated).toBe(true);
    expect(input.sourceLang).toBe("en");
    expect(input.targetLang).toBe("zh");
    expect(input.model).toBe("deepseek-chat");

    const pair = historyLanguagePair({
      source_lang: input.sourceLang ?? null,
      source_lang_name: input.sourceLangName ?? null,
      source_confident: input.sourceConfident ?? false,
      target_lang: input.targetLang ?? null,
      target_lang_name: input.targetLangName ?? null,
    });
    expect(pair).toEqual({
      source: { code: "en", name: "英文", native: "English" },
      source_confident: true,
      target: { code: "zh", name: "中文", native: "简体中文" },
    });
  });

  it("学习笔记往返序列化保留错误与重点词，坏 JSON 返回 null", () => {
    const notes: StudyNotes = {
      english: true,
      disputed: false,
      issues: [
        {
          fragment: "goes",
          replacement: "go",
          category: "grammar",
          explanation: "第一人称不用三单。",
          times: 2,
        },
      ],
      vocab: [
        {
          term: "resilient",
          pos: "adj",
          meaning: "有韧性的",
          synonyms: ["tough", "adaptable"],
        },
      ],
      dropped: 0,
      droppedIssues: 0,
      capped: false,
      truncated: false,
    };

    const raw = serializeSavedStudyNotes(true, notes);
    const parsed = parseSavedStudyNotes(raw);
    expect(parsed).toEqual({ check: true, notes });

    expect(parseSavedStudyNotes(null)).toBeNull();
    expect(parseSavedStudyNotes("{broken")).toBeNull();
    expect(parseSavedStudyNotes(JSON.stringify({ version: 2, check: true, notes }))).toBeNull();
  });

  it("单条笔记损坏只丢坏条并累增 dropped/droppedIssues；顶层完整性标记损坏直接降级为 null", () => {
    const base = {
      english: true,
      disputed: false,
      issues: [
        { fragment: "goes", replacement: "go", category: "grammar", explanation: "主谓一致。" },
        { fragment: "", replacement: "bad", category: "grammar", explanation: "空片段损坏" },
      ],
      vocab: [
        { term: "resilient", pos: "adj", meaning: "有韧性的", synonyms: ["tough"] },
        { term: "broken", pos: 123, meaning: "坏词性", synonyms: [] },
      ],
      dropped: 1,
      droppedIssues: 0,
      capped: false,
      truncated: false,
    };

    const partial = parseSavedStudyNotes(JSON.stringify({ version: 1, check: true, notes: base }));
    expect(partial).not.toBeNull();
    expect(partial?.notes.issues).toHaveLength(1);
    expect(partial?.notes.vocab).toHaveLength(1);
    expect(partial?.notes.droppedIssues).toBe(1);
    expect(partial?.notes.dropped).toBe(3); // 原 1 + 1 坏错 + 1 坏词

    // 完整性标记或容器损坏：绝不静默抹成 false / 0 / []
    for (const badPatch of [
      { disputed: "yes" },
      { truncated: "true" },
      { capped: 1 },
      { dropped: -1 },
      { droppedIssues: "0" },
      { issues: "not-array" },
      { vocab: null },
    ]) {
      expect(parseSavedStudyNotes(JSON.stringify({ version: 1, check: true, notes: { ...base, ...badPatch } }))).toBeNull();
    }
  });
});

describe("展示文案与顺序复习辅助函数", () => {
  it("时间格式化覆盖刚刚、分钟前、今天、昨天、同年与跨年", () => {
    const now = new Date(2026, 11, 27, 15, 30, 0).getTime();
    expect(formatHistoryTime(now - 10_000, now)).toBe("刚刚");
    expect(formatHistoryTime(now - 5 * 60_000, now)).toBe("5 分钟前");
    expect(formatHistoryTime(new Date(2026, 11, 27, 9, 5, 0).getTime(), now)).toBe("今天 09:05");
    expect(formatHistoryTime(new Date(2026, 11, 26, 21, 8, 0).getTime(), now)).toBe("昨天 21:08");
    expect(formatHistoryTime(new Date(2026, 9, 3, 8, 0, 0).getTime(), now)).toBe("10-03 08:00");
    expect(formatHistoryTime(new Date(2025, 0, 2, 7, 4, 0).getTime(), now)).toBe("2025-01-02 07:04");
  });

  it("类型与语言方向标签清晰准确", () => {
    expect(HISTORY_LIMIT).toBe(100);
    expect(historyKindLabel("word")).toBe("查词");
    expect(historyKindLabel("text")).toBe("翻译");
    expect(historyKindLabel("capture")).toBe("截图");

    expect(
      historyDirectionLabel({
        source_lang: "en",
        source_lang_name: "英文",
        source_confident: true,
        target_lang: "zh",
        target_lang_name: "中文",
      }),
    ).toBe("英 → 中");
    expect(
      historyDirectionLabel({
        source_lang: "en",
        source_lang_name: "英文",
        source_confident: false,
        target_lang: "ja",
        target_lang_name: "日语",
      }),
    ).toBe("→ 日");
  });

  it("neighborIds 正确计算上一条 / 下一条与边界", () => {
    const list = [{ id: 30 }, { id: 20 }, { id: 10 }];
    expect(neighborIds(list, 30)).toEqual({ index: 0, total: 3, prevId: null, nextId: 20 });
    expect(neighborIds(list, 20)).toEqual({ index: 1, total: 3, prevId: 30, nextId: 10 });
    expect(neighborIds(list, 10)).toEqual({ index: 2, total: 3, prevId: 20, nextId: null });
    expect(neighborIds(list, 999)).toEqual({ index: -1, total: 3, prevId: null, nextId: null });
  });

  it("文本历史与学习笔记挂接表支持监听、匹配与清空", () => {
    const seen: number[] = [];
    const off = onTextHistorySaved((link) => seen.push(link.id));
    registerTextHistory("I goes home.", "我回家了。", 42);
    expect(seen).toEqual([42]);
    expect(findTextHistoryIds({ source: "I goes home." })).toEqual([42]);
    expect(findTextHistoryIds({ source: "I goes home.", translation: "我回家了。" })).toEqual([42]);
    expect(findTextHistoryIds({ source: "I goes home.", translation: "别的译文" })).toEqual([]);
    off();
    clearTextHistoryLinks();
    expect(findTextHistoryIds({ source: "I goes home." })).toEqual([]);
  });
});
