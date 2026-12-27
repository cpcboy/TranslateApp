import { findWhole, read, sentenceText } from "./corrections";
import type { Correction } from "./correction";
import { summarizeWordEntry } from "./history";
import type {
  LanguagePair,
  NotesStudyInput,
  RankingBoard,
  RankingSubKind,
  TextStudyInput,
  WordStudyInput,
} from "./ipc";
import type { WordEntry } from "./schema";
import type { StudyNotes } from "./studyNotes";
import { posLabel } from "../features/lookup/labels";

/** 与 Rust `cache::RANKING_MAX_ENTRIES` / `RANKING_WINDOW_DAYS` 保持一致。 */
export const RANKING_LIMIT = 1000;
export const RANKING_WINDOW_DAYS = 30;
/** 前端渐进渲染步长：1000 条满载时也能瞬时首屏。 */
export const RANKING_PAGE_SIZE = 100;

export function boardLabel(board: RankingBoard): string {
  if (board === "lookup_word") return "高频查词";
  if (board === "lookup_grammar") return "高频语法";
  return "高频易错";
}

export function boardDescription(board: RankingBoard): string {
  if (board === "lookup_word") {
    return "含直接查词、划词查义，以及在不同句子中反复出现的高频实词与短语。";
  }
  if (board === "lookup_grammar") {
    return "自动识别并汇总不同句子中反复出现的英文语法结构与高频句型。";
  }
  return "自动统计经常写错的单词拼写、搭配、语法弱项与中式易错句型。";
}

export function subKindLabel(sub: RankingSubKind | string): string {
  switch (sub) {
    case "word":
      return "查词";
    case "sentence_word":
      return "跨句词汇";
    case "grammar":
      return "语法句型";
    case "mistake_word":
      return "易错词";
    case "mistake_grammar":
      return "易错语法";
    case "mistake_pattern":
      return "易错句型";
    default:
      return "学习项";
  }
}

/** 格式化滚动 30 天窗口区间：例如 `11-28 ~ 12-27`（跨年时保留年份）。 */
export function formatWindowRange(start: string, end: string): string {
  if (!start || !end) return `近 ${RANKING_WINDOW_DAYS} 天`;
  const [sy, sm, sd] = start.split("-");
  const [ey, em, ed] = end.split("-");
  if (!sy || !sm || !sd || !ey || !em || !ed) return `${start} ~ ${end}`;
  if (sy === ey) return `${sm}-${sd} ~ ${em}-${ed}`;
  return `${start} ~ ${end}`;
}

/** 频次进度条宽度（百分比，相对当前榜首归一化，保留最小可视宽度）。 */
export function frequencyPercent(hits: number, maxHits: number): number {
  if (hits <= 0 || maxHits <= 0) return 0;
  return Math.max(4, Math.min(100, Math.round((hits / maxHits) * 100)));
}

/** 能否直接跳回查词页查看完整义项卡（英文查词或英文易错词）。 */
export function lookupTargetWord(item: {
  board: RankingBoard;
  sub_kind: RankingSubKind | string;
  display_label: string;
}): string | null {
  if (item.board !== "lookup_word" && item.sub_kind !== "mistake_word") return null;
  const word = item.display_label.trim();
  if (!word || word.length > 64) return null;
  return /^[A-Za-z][A-Za-z\s'-]*$/.test(word) ? word : null;
}

/** 构造查词成功后的学习统计入参（释义摘要不再重复拼接音标，音标已在 `phoneticPos` 展示）。 */
export function buildWordStudyInput(params: {
  query: string;
  entry: WordEntry;
  untranslated: boolean;
  correction: Correction | null;
}): WordStudyInput {
  const ipa = params.entry.pronunciation.ipa ?? params.entry.pronunciation.pinyin ?? "";
  const pos = params.entry.pos.map(posLabel).join(" / ");
  const phoneticPos = [ipa, pos].filter(Boolean).join(" · ");
  const senseGlosses = params.entry.senses
    .slice(0, 3)
    .map((sense) => sense.gloss_zh.trim())
    .filter(Boolean)
    .join("；");
  const glossSummary = senseGlosses || params.entry.notes?.trim() || summarizeWordEntry(params.entry);
  return {
    query: params.query.trim(),
    headword: params.entry.word.trim(),
    phoneticPos,
    glossSummary,
    untranslated: params.untranslated,
    corrected: params.correction?.corrected ?? null,
    correctionExplanation: params.correction?.explanation ?? null,
  };
}

/** 构造文本翻译完成后的跨句词汇/语法统计入参。 */
export function buildTextStudyInput(params: {
  source: string;
  text: string;
  languages: LanguagePair | null;
}): TextStudyInput {
  return {
    source: params.source.trim(),
    translation: params.text.trim(),
    sourceLang: params.languages?.source?.code ?? null,
    sourceConfident: params.languages?.source_confident ?? false,
    targetLang: params.languages?.target.code ?? null,
  };
}

/** 构造学习笔记的易错 + 重点词统计入参，并为每条错误自动匹配所在原句。 */
export function buildNotesStudyInput(check: boolean, notes: StudyNotes, sourceText: string): NotesStudyInput {
  const doc = read(sourceText);
  const sentences = doc.sentences.map((s) => sentenceText(doc, s));

  const findSentence = (fragment: string): string => {
    for (const sentence of sentences) {
      if (findWhole(sentence, fragment) >= 0) return sentence;
    }
    return sourceText;
  };

  return {
    check,
    sourceText,
    issues: check
      ? notes.issues.map((issue) => ({
          fragment: issue.fragment,
          replacement: issue.replacement,
          category: issue.category,
          explanation: issue.explanation,
          times: issue.times,
          sentence: findSentence(issue.fragment),
        }))
      : [],
    vocab: notes.vocab.map((word) => ({
      term: word.term,
      pos: word.pos,
      meaning: word.meaning,
      synonyms: word.synonyms,
    })),
  };
}
