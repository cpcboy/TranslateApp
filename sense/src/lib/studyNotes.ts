import { z } from "zod";
import { api } from "./ipc";
import { detectLang, posSchema } from "./schema";
import { parseFinal } from "./stream";

/**
 * 学习笔记：阅读视图译完之后，从那段英文里挑出「写错的地方」和「重点词汇 + 近义词」。
 * 提示词见 system-study.txt；Rust 只转发模型原文，校验、逐条救援、重试都在这里。
 */

/** 向模型要什么。`check` 为 false：这段英文是模型译出来的，只要词汇，不挑错 */
export type StudyRequest = { text: string; check: boolean };

const issueSchema = z.object({
  fragment: z.string().trim().min(1).max(200),
  replacement: z.string().trim().max(200),
  category: z.string().catch("other"),
  explanation: z.string().trim().min(1).max(300),
});

const vocabSchema = z.object({
  term: z.string().trim().min(1).max(60),
  pos: posSchema,
  meaning: z.string().trim().min(1).max(80),
  synonyms: z.array(z.unknown()).catch([]),
});

export type StudyIssue = z.infer<typeof issueSchema>;
export type StudyWord = { term: string; pos: string; meaning: string; synonyms: string[] };

export type StudyNotes = {
  /** 模型认定这段不是英文（Rust 没把握、按英文处理的那些）：什么也不展示 */
  english: boolean;
  issues: StudyIssue[];
  vocab: StudyWord[];
  /** 格式不对、或者片段在原文里找不到而略过的条数：有略过的就不能说「没发现错误」 */
  dropped: number;
  /** 模型没写完，按已收到的部分展示 */
  truncated: boolean;
};

export type StudyParse = { ok: true; notes: StudyNotes } | { ok: false; reason: string };

const MAX_ISSUES = 20;
const MAX_WORDS = 8;
const MAX_SYNONYMS = 3;

/** 弯引号、不换行空格、换行：模型抄原文时常写成普通的那种。一个字符换一个字符，下标不变 */
const plain = (text: string) =>
  text
    .replace(/[\u2018\u2019\u02bc]/g, "'")
    .replace(/[\u201c\u201d]/g, '"')
    .replace(/[\u00a0\n\r\t]/g, " ");

/** 片段在原文里的真实写法（标波浪线要逐字对得上）；找不到返回 null */
function quoteFrom(text: string, fragment: string): string | null {
  const at = plain(text).indexOf(plain(fragment));
  return at < 0 ? null : text.slice(at, at + fragment.length);
}

export function parseStudyNotes(raw: string, request: StudyRequest): StudyParse {
  const final = parseFinal(raw);
  if (!final || !final.value || typeof final.value !== "object" || Array.isArray(final.value)) {
    return { ok: false, reason: "不是合法的 JSON" };
  }
  const value = final.value as Record<string, unknown>;
  const truncated = final.repaired;
  if (value.english === false) {
    return { ok: true, notes: { english: false, issues: [], vocab: [], dropped: 0, truncated: false } };
  }

  // 没写完的回复可能还没轮到 vocab；写完了却缺字段，才是格式不对
  const rawIssues = Array.isArray(value.issues) ? value.issues : null;
  const rawVocab = Array.isArray(value.vocab) ? value.vocab : null;
  if (!truncated && (!rawIssues || !rawVocab)) return { ok: false, reason: "缺少 issues 或 vocab" };

  let dropped = 0;

  const issues: StudyIssue[] = [];
  // 不挑错的时候模型多嘴给了几条，直接不要，也不算「略过」
  for (const item of request.check ? (rawIssues ?? []) : []) {
    const parsed = issueSchema.safeParse(item);
    const fragment = parsed.success ? quoteFrom(request.text, parsed.data.fragment) : null;
    if (!parsed.success || fragment === null) {
      dropped += 1;
      continue;
    }
    const issue = { ...parsed.data, fragment };
    if (plain(issue.replacement) === plain(fragment)) continue; // 改了等于没改：不是错误
    if (issues.some((seen) => seen.fragment === fragment && seen.replacement === issue.replacement)) continue;
    issues.push(issue);
  }

  const vocab: StudyWord[] = [];
  for (const item of rawVocab ?? []) {
    const parsed = vocabSchema.safeParse(item);
    if (!parsed.success || detectLang(parsed.data.term) === "zh") {
      dropped += 1;
      continue;
    }
    const { term, pos, meaning } = parsed.data;
    if (vocab.some((seen) => same(seen.term, term))) continue;
    vocab.push({ term, pos, meaning, synonyms: cleanSynonyms(parsed.data.synonyms, term) });
  }

  if (truncated && issues.length === 0 && vocab.length === 0) return { ok: false, reason: "模型没有写完" };
  return {
    ok: true,
    notes: {
      english: true,
      issues: issues.slice(0, MAX_ISSUES),
      vocab: vocab.slice(0, MAX_WORDS),
      dropped,
      truncated,
    },
  };
}

const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase();

function cleanSynonyms(items: unknown[], term: string): string[] {
  const kept: string[] = [];
  for (const item of items) {
    const word = typeof item === "string" ? item.trim() : "";
    if (!word || word.length > 40 || same(word, term) || kept.some((seen) => same(seen, word))) continue;
    kept.push(word);
  }
  return kept.slice(0, MAX_SYNONYMS);
}

/** 说有错，但没有一条在原文里对得上：不能当成「没有错误」，值得再问一次 */
const allIssuesLost = (notes: StudyNotes) => notes.english && notes.issues.length === 0 && notes.dropped > 0;

/**
 * 取一份学习笔记。校验不过就把温度降到 0.2 重试一次，再不行就抛错（界面明说没生成）。
 * 网络错误不重试，直接抛。`isCurrent` 为 false（用户已经换了一篇）时不再发第二次请求。
 */
export async function fetchStudyNotes(
  request: StudyRequest,
  isCurrent: () => boolean = () => true,
): Promise<StudyNotes> {
  const first = parseStudyNotes(await api.studyNotes(request.text, request.check, 0.3), request);
  if (first.ok && !allIssuesLost(first.notes)) return first.notes;

  // 第一次虽然不全、但有能看的（词汇）：第二次失败时退回它，好过什么都没有
  const fallback = first.ok ? first.notes : null;
  if (!isCurrent()) return fallback ?? giveUp("已经换了一篇");
  try {
    const second = parseStudyNotes(await api.studyNotes(request.text, request.check, 0.2), request);
    if (second.ok) return second.notes;
    return fallback ?? giveUp(`模型的回复不符合格式（${second.reason}）`);
  } catch (err) {
    if (fallback) return fallback;
    throw err;
  }
}

function giveUp(reason: string): never {
  throw new Error(reason);
}
