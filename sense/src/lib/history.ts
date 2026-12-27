import { z } from "zod";
import { parseCorrection, type Correction } from "./correction";
import type { HistoryDetail, HistoryKind, HistorySummary, Language, LanguagePair, SaveHistoryInput } from "./ipc";
import { CAPTURE_LANGUAGES } from "./languages";
import { detectLang, parseWordEntry, posSchema, type WordEntry } from "./schema";
import type { StudyNotes } from "./studyNotes";

/** 与 Rust `cache::HISTORY_MAX_ENTRIES` 保持一致。 */
export const HISTORY_LIMIT = 100;

export type WordHistoryPayload = {
  version: 1;
  entry: WordEntry;
  warnings: string[];
  untranslated: boolean;
  correction: Correction | null;
};

export type ParsedWordHistory =
  | {
      ok: true;
      entry: WordEntry;
      warnings: string[];
      untranslated: boolean;
      correction: Correction | null;
    }
  | { ok: false };

export type SavedStudyNotes = {
  version: 1;
  check: boolean;
  notes: StudyNotes;
};

/** 把查词结果拼成可搜索的摘要字符串：音标 / 拼音 + 全部中文义项。 */
export function summarizeWordEntry(entry: WordEntry): string {
  const phonetics = entry.pronunciation.ipa ?? entry.pronunciation.pinyin ?? "";
  const glosses = entry.senses.map((sense) => sense.gloss_zh).join("；");
  return phonetics ? `${phonetics} · ${glosses}` : glosses;
}

/** 构造一条「查词卡」历史写入参数（包含完整卡片数据，离线复看 0 请求）。 */
export function buildWordHistoryInput(params: {
  query: string;
  entry: WordEntry;
  warnings: string[];
  untranslated: boolean;
  correction: Correction | null;
  model: string;
}): SaveHistoryInput {
  const query = params.query.trim();
  const inputLang = detectLang(query);
  const sourceLang = inputLang;
  const sourceLangName = inputLang === "zh" ? "中文" : "英文";
  const targetLang = inputLang === "zh" ? (params.untranslated ? "zh" : "en") : "zh";
  const targetLangName = targetLang === "en" ? "英文" : "中文";
  const payload: WordHistoryPayload = {
    version: 1,
    entry: params.entry,
    warnings: params.warnings,
    untranslated: params.untranslated,
    correction: params.correction,
  };

  return {
    kind: "word",
    sourceText: query,
    resultText: summarizeWordEntry(params.entry),
    headword: params.entry.word,
    payloadJson: JSON.stringify(payload),
    sourceLang,
    sourceLangName,
    sourceConfident: true,
    targetLang,
    targetLangName,
    model: params.model,
    truncated: false,
    untranslated: params.untranslated,
  };
}

/** 构造一条「句子 / 长文翻译」历史写入参数。 */
export function buildTextHistoryInput(params: {
  source: string;
  text: string;
  languages: LanguagePair | null;
  model?: string;
  truncated: boolean;
}): SaveHistoryInput {
  const pair = params.languages;
  return {
    kind: "text",
    sourceText: params.source.trim(),
    resultText: params.text.trim(),
    headword: null,
    payloadJson: JSON.stringify({ version: 1, truncated: params.truncated }),
    sourceLang: pair?.source?.code ?? null,
    sourceLangName: pair?.source?.name ?? null,
    sourceConfident: pair?.source_confident ?? false,
    targetLang: pair?.target.code ?? null,
    targetLangName: pair?.target.name ?? null,
    model: params.model ?? "",
    truncated: params.truncated,
    untranslated: false,
  };
}

const wordHistoryEnvelopeSchema = z.object({
  version: z.literal(1),
  entry: z.unknown(),
  warnings: z.array(z.string()),
  untranslated: z.boolean(),
  correction: z
    .union([
      z.null(),
      z.object({
        corrected: z.string(),
        explanation: z.string(),
      }),
    ])
    .optional(),
});

/**
 * 反序列化并重新用 zod 校验一条查词历史。
 * 损坏或格式不对的记录返回 `{ ok: false }`，界面据此如实降级展示摘要（不假装成功、不崩）。
 */
export function parseWordHistoryPayload(query: string, raw: string | null): ParsedWordHistory {
  if (!raw) return { ok: false };
  let decoded: unknown;
  try {
    decoded = JSON.parse(raw);
  } catch {
    return { ok: false };
  }
  const envelope = wordHistoryEnvelopeSchema.safeParse(decoded);
  if (!envelope.success) return { ok: false };

  const parsed = parseWordEntry(envelope.data.entry);
  if (!parsed.ok) return { ok: false };

  const warnings = envelope.data.warnings;
  const untranslated = envelope.data.untranslated;
  const correction = parseCorrection(query, { correction: envelope.data.correction ?? null });
  return {
    ok: true,
    entry: parsed.entry,
    warnings: [...warnings, ...parsed.warnings.filter((w) => !warnings.includes(w))],
    untranslated,
    correction,
  };
}

const savedIssueSchema = z.object({
  fragment: z.string().trim().min(1),
  replacement: z.string(),
  category: z.string().min(1),
  explanation: z.string(),
  times: z.number().int().positive().optional(),
});

const savedWordSchema = z.object({
  term: z.string().trim().min(1),
  pos: z.string().trim().min(1).max(16).pipe(posSchema),
  meaning: z.string(),
  synonyms: z.array(z.string()),
});

const savedStudyEnvelopeSchema = z.object({
  version: z.literal(1),
  check: z.boolean(),
  notes: z.object({
    english: z.boolean(),
    disputed: z.boolean(),
    issues: z.array(z.unknown()),
    vocab: z.array(z.unknown()),
    dropped: z.number().int().min(0),
    droppedIssues: z.number().int().min(0),
    capped: z.boolean(),
    truncated: z.boolean(),
  }),
});

export function serializeSavedStudyNotes(check: boolean, notes: StudyNotes): string {
  const payload: SavedStudyNotes = {
    version: 1,
    check,
    notes: {
      english: notes.english,
      disputed: notes.disputed,
      issues: notes.issues,
      vocab: notes.vocab,
      dropped: notes.dropped,
      droppedIssues: notes.droppedIssues,
      capped: notes.capped,
      truncated: notes.truncated,
    },
  };
  return JSON.stringify(payload);
}

/**
 * 反序列化并校验已保存的学习笔记。
 * 顶层结构或完整性标记损坏时直接返回 null；单条错误/词汇损坏时逐条剔除并计入 dropped / droppedIssues，
 * 绝不把坏数据静默抹平为「没发现错误」。
 */
export function parseSavedStudyNotes(raw: string | null): { check: boolean; notes: StudyNotes } | null {
  if (!raw) return null;
  let decoded: unknown;
  try {
    decoded = JSON.parse(raw);
  } catch {
    return null;
  }
  const envelope = savedStudyEnvelopeSchema.safeParse(decoded);
  if (!envelope.success) return null;

  const issues: StudyNotes["issues"] = [];
  let extraDroppedIssues = 0;
  for (const item of envelope.data.notes.issues) {
    const parsed = savedIssueSchema.safeParse(item);
    if (parsed.success) issues.push(parsed.data);
    else extraDroppedIssues += 1;
  }

  const vocab: StudyNotes["vocab"] = [];
  let extraDroppedWords = 0;
  for (const item of envelope.data.notes.vocab) {
    const parsed = savedWordSchema.safeParse(item);
    if (parsed.success) vocab.push(parsed.data);
    else extraDroppedWords += 1;
  }

  return {
    check: envelope.data.check,
    notes: {
      english: envelope.data.notes.english,
      disputed: envelope.data.notes.disputed,
      issues,
      vocab,
      dropped: envelope.data.notes.dropped + extraDroppedIssues + extraDroppedWords,
      droppedIssues: envelope.data.notes.droppedIssues + extraDroppedIssues,
      capped: envelope.data.notes.capped,
      truncated: envelope.data.notes.truncated,
    },
  };
}

function findLanguage(code: string | null, name: string | null): Language | null {
  if (!code) return null;
  const known = CAPTURE_LANGUAGES.find((item) => item.code === code);
  if (known) return known;
  const label = name || code;
  return { code, name: label, native: label };
}

/** 把历史记录里的语言字段还原成 `LanguagePair`，供阅读视图标题、朗读选声和划词复用。 */
export function historyLanguagePair(
  item: Pick<HistoryDetail, "source_lang" | "source_lang_name" | "source_confident" | "target_lang" | "target_lang_name">,
): LanguagePair | null {
  const target = findLanguage(item.target_lang, item.target_lang_name);
  if (!target) return null;
  const source = findLanguage(item.source_lang, item.source_lang_name);
  return {
    source,
    source_confident: item.source_confident && source !== null,
    target,
  };
}

export function historyKindLabel(kind: HistoryKind): string {
  if (kind === "word") return "查词";
  if (kind === "capture") return "截图";
  return "翻译";
}

const SHORT_LANG: Record<string, string> = {
  zh: "中",
  "zh-Hant": "繁",
  en: "英",
  ja: "日",
  ko: "韩",
  fr: "法",
  de: "德",
  es: "西",
  pt: "葡",
  it: "意",
  ru: "俄",
};

function shortLang(code: string | null, name: string | null): string | null {
  if (!code) return name;
  return SHORT_LANG[code] ?? name ?? code;
}

/** 列表行上的语言方向标签：例如 `英 → 中`、`中 → 英`、`→ 日`。 */
export function historyDirectionLabel(
  item: Pick<HistorySummary, "source_lang" | "source_lang_name" | "source_confident" | "target_lang" | "target_lang_name">,
): string | null {
  const dst = shortLang(item.target_lang, item.target_lang_name);
  if (!dst) return null;
  const src = item.source_confident ? shortLang(item.source_lang, item.source_lang_name) : null;
  return src ? `${src} → ${dst}` : `→ ${dst}`;
}

function pad2(n: number): string {
  return String(n).padStart(2, "0");
}

/** 历史列表与详情里的时间显示：几分钟前 / 今天 / 昨天 / 月-日 / 年-月-日。 */
export function formatHistoryTime(timestampMs: number, nowMs: number = Date.now()): string {
  if (!Number.isFinite(timestampMs) || timestampMs <= 0) return "";
  const diffMs = nowMs - timestampMs;
  if (diffMs >= 0 && diffMs < 60_000) return "刚刚";
  if (diffMs >= 60_000 && diffMs < 3_600_000) return `${Math.floor(diffMs / 60_000)} 分钟前`;

  const date = new Date(timestampMs);
  const now = new Date(nowMs);
  const hhmm = `${pad2(date.getHours())}:${pad2(date.getMinutes())}`;

  const startOf = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  const dayDiff = Math.round((startOf(now) - startOf(date)) / 86_400_000);
  if (dayDiff === 0) return `今天 ${hhmm}`;
  if (dayDiff === 1) return `昨天 ${hhmm}`;
  if (date.getFullYear() === now.getFullYear()) {
    return `${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${hhmm}`;
  }
  return `${date.getFullYear()}-${pad2(date.getMonth() + 1)}-${pad2(date.getDate())} ${hhmm}`;
}

/** 计算详情页里「上一条 / 下一条」的顺序定位。 */
export function neighborIds(
  items: ReadonlyArray<{ id: number }>,
  currentId: number,
): { index: number; total: number; prevId: number | null; nextId: number | null } {
  const index = items.findIndex((item) => item.id === currentId);
  if (index < 0) return { index: -1, total: items.length, prevId: null, nextId: null };
  return {
    index,
    total: items.length,
    prevId: index > 0 ? items[index - 1].id : null,
    nextId: index + 1 < items.length ? items[index + 1].id : null,
  };
}

// ────────────── 文本翻译历史 ↔ 学习笔记的异步挂接 ──────────────

export type TextHistoryLink = { id: number; source: string; translation: string };

const MAX_TEXT_LINKS = 20;
const recentTextHistory: TextHistoryLink[] = [];
const textHistoryListeners = new Set<(link: TextHistoryLink) => void>();

/**
 * 文本翻译落库后记下 `(source, translation) -> id`，并通知 `useStudyNotes`：
 * 不管学习笔记先到（命中内存缓存）还是后到（异步请求），都能准确挂回这一条历史。
 */
export function registerTextHistory(source: string, translation: string, id: number): void {
  const link: TextHistoryLink = { id, source: source.trim(), translation: translation.trim() };
  for (let i = recentTextHistory.length - 1; i >= 0; i -= 1) {
    if (
      recentTextHistory[i].id === link.id ||
      (recentTextHistory[i].source === link.source && recentTextHistory[i].translation === link.translation)
    ) {
      recentTextHistory.splice(i, 1);
    }
  }
  recentTextHistory.push(link);
  if (recentTextHistory.length > MAX_TEXT_LINKS) recentTextHistory.shift();
  for (const listener of textHistoryListeners) listener(link);
}

/** 订阅文本翻译历史落库事件（供 `useStudyNotes` 在缓存已命中时立刻回写）。 */
export function onTextHistorySaved(listener: (link: TextHistoryLink) => void): () => void {
  textHistoryListeners.add(listener);
  return () => void textHistoryListeners.delete(listener);
}

/** 查找与当前学习笔记对应的历史记录 id（按原文匹配；只挑译文词汇时再比对译文）。 */
export function findTextHistoryIds(match: { source: string; translation?: string }): number[] {
  const src = match.source.trim();
  const dst = match.translation?.trim();
  return recentTextHistory
    .filter((item) => item.source === src && (dst === undefined || item.translation === dst))
    .map((item) => item.id);
}

/** 切换模型时清空挂接记录：旧模型算出的学习笔记不再挂回新记录。 */
export function clearTextHistoryLinks(): void {
  recentTextHistory.length = 0;
}
