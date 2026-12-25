import { z } from "zod";
import { api, type StudyReply } from "./ipc";
import { detectLang, posSchema } from "./schema";
import { parseFinal } from "./stream";

/**
 * 学习笔记：阅读视图译完之后，从那段英文里挑出「写错的地方」和「重点词汇 + 近义词」。
 * 提示词见 system-study.txt；Rust 只转发模型原文，校验、逐条救援、重试都在这里。
 */

/** 向模型要什么。`check` 为 false：这段英文是模型译出来的，只要词汇，不挑错 */
export type StudyRequest = {
  text: string;
  check: boolean;
  /** Rust 确认是英文：模型要是说不是，得告诉用户没检查，不能悄悄收起来 */
  confirmed?: boolean;
  /** 原文没把握是英文、目标又是英文时带上译文：模型说原文不是英文，就改从这段英文译文里挑词 */
  translation?: string;
};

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

/** `times`：同一个写法、同一个改法报了不止一次时的次数（只列一条，见 parseStudyNotes） */
export type StudyIssue = z.infer<typeof issueSchema> & { times?: number };
export type StudyWord = { term: string; pos: string; meaning: string; synonyms: string[] };

export type StudyNotes = {
  /** 模型认定这段不是英文：Rust 没把握、按英文处理的那些，什么也不展示 */
  english: boolean;
  /** 模型说不是英文、Rust 却确认是：界面要说一声没检查 */
  disputed: boolean;
  issues: StudyIssue[];
  vocab: StudyWord[];
  /** 格式不对、或者片段在原文里找不到而略过的条数，错误和重点词都算 */
  dropped: number;
  /** 其中丢的是「错误」的条数。能不能说「没发现错误」只看它：丢了一个重点词，不影响有没有错 */
  droppedIssues: number;
  /** 错误列满了上限，后面可能还有没列出来的 */
  capped: boolean;
  /** 模型没写完，按已收到的部分展示 */
  truncated: boolean;
};

export type StudyParse = { ok: true; notes: StudyNotes } | { ok: false; reason: string };

export const MAX_ISSUES = 20;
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

const EMPTY: StudyNotes = {
  english: true,
  disputed: false,
  issues: [],
  vocab: [],
  dropped: 0,
  droppedIssues: 0,
  capped: false,
  truncated: false,
};

/**
 * 只动末尾的括号能不能读：正文一个字不删，把结尾那串 `]` `}` 换成该有的。
 * 能读就说明内容是全的，只是括号写漏、写多了。
 * parseFinal 的修法会从最后一个 `}` 切断、丢掉最后一个成员，读得出来也可能少了东西。
 */
function closeBrackets(raw: string): unknown {
  const body = raw.slice(Math.max(0, raw.indexOf("{"))).replace(/\s*(?:```)?\s*$/, "");
  const head = body.replace(/[\]}\s]+$/, "");
  // 停在刚开的括号上：里面的还没写，不是漏了括号
  if (head === body && /[[{]$/.test(head)) return undefined;
  const open: string[] = [];
  let quoted = false;
  for (let at = 0; at < head.length; at += 1) {
    const ch = head[at];
    if (quoted) {
      if (ch === "\\") at += 1;
      else if (ch === '"') quoted = false;
    } else if (ch === '"') quoted = true;
    else if (ch === "{" || ch === "[") open.push(ch === "{" ? "}" : "]");
    else if (ch === "}" || ch === "]") open.pop();
  }
  try {
    return JSON.parse(head + open.reverse().join(""));
  } catch {
    return undefined;
  }
}

/** `finished`：模型服务说它正常写完了。写完了、只是末尾的括号不对的，内容是全的；别的修补都算没写完 */
export function parseStudyNotes(raw: string, request: StudyRequest, finished = false): StudyParse {
  const final = parseFinal(raw);
  const closed = finished && final?.repaired !== false ? closeBrackets(raw) : undefined;
  const parsed = closed ?? final?.value;
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return { ok: false, reason: "不是合法的 JSON" };
  const value = parsed as Record<string, unknown>;
  if (value.english === false) {
    // 只要词汇的那段是应用自己译出来的英文：说它不是英文，是答错了
    if (!request.check) return { ok: false, reason: "把英文说成了不是英文" };
    return { ok: true, notes: { ...EMPTY, english: false, disputed: request.confirmed === true } };
  }

  const repaired = final?.repaired !== false;
  const rawIssues = Array.isArray(value.issues) ? value.issues : null;
  const rawVocab = Array.isArray(value.vocab) ? value.vocab : null;
  const missing = !rawIssues || !rawVocab;
  // 好好的 JSON 却缺字段，是格式不对；靠修补才读出来的，有多少要多少，标上没写完
  if (missing && !repaired) return { ok: false, reason: "缺少 issues 或 vocab" };
  const truncated = missing || (repaired && closed === undefined);

  let droppedIssues = 0;
  let droppedWords = 0;

  const issues: StudyIssue[] = [];
  // 不挑错的时候模型多嘴给了几条，直接不要，也不算「略过」
  for (const item of request.check ? (rawIssues ?? []) : []) {
    const parsed = issueSchema.safeParse(item);
    const fragment = parsed.success ? quoteFrom(request.text, parsed.data.fragment) : null;
    if (!parsed.success || fragment === null) {
      droppedIssues += 1;
      continue;
    }
    const issue = { ...parsed.data, fragment };
    if (plain(issue.replacement) === plain(fragment)) continue; // 改了等于没改：不是错误
    // 同样的写法报了几次：分不清是几处都错，还是同一处报重了（别处可能是对的）。
    // 留几条就会把波浪线标到后面对的那句上，所以只列一条，写明报了几次
    const seen = issues.find((item) => item.fragment === fragment && item.replacement === issue.replacement);
    if (seen) seen.times = (seen.times ?? 1) + 1;
    else issues.push(issue);
  }

  const vocab: StudyWord[] = [];
  for (const item of rawVocab ?? []) {
    const parsed = vocabSchema.safeParse(item);
    if (!parsed.success || detectLang(parsed.data.term) === "zh") {
      droppedWords += 1;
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
      disputed: false,
      issues: issues.slice(0, MAX_ISSUES),
      vocab: vocab.slice(0, MAX_WORDS),
      dropped: droppedIssues + droppedWords,
      droppedIssues,
      // 看模型给了几条，不看留下几条：提示词只许它列 20 条，略过一条不等于后面就没有了
      capped: request.check && (rawIssues?.length ?? 0) >= MAX_ISSUES,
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
const allIssuesLost = (notes: StudyNotes) => notes.issues.length === 0 && notes.droppedIssues > 0;

/** 错误、词汇各自列全了没有：没写完的都不算，有略过的只算它自己那一半不全 */
export const issuesWhole = (notes: StudyNotes) => !notes.truncated && notes.droppedIssues === 0;
export const wordsWhole = (notes: StudyNotes) => !notes.truncated && notes.dropped === notes.droppedIssues;

/** 错误要不要换成后一次的。`recheck`：用户按了「重试」，要的是重新看一遍 */
function takesLaterIssues(first: StudyNotes, second: StudyNotes, recheck: boolean): boolean {
  const more = second.issues.length - first.issues.length;
  if (!issuesWhole(first)) return more >= 0;
  // 前一次列全了：原来那几条得都在，才换；按了重试、后一次也列全了的除外（多出来的错误这样才去得掉）
  const covers = first.issues.every((a) => second.issues.some((b) => b.fragment === a.fragment));
  if (issuesWhole(second)) return recheck || covers;
  // 后一次没列全：更多才换。说有错却一条都对不上原文的也换，不能再说「没发现错误」
  return more > 0 ? covers : more === 0 && allIssuesLost(second);
}

/**
 * 两次问来的合成一份，错误和词汇分开挑。错误见 takesLaterIssues；词汇用多的那份，一样多用后一次的。
 * 后一次把错误列全了，或者哪一次把词汇列全过，那一半的「没写完、略过」就不用再说，也不用再问。
 */
export function combine(first: StudyNotes, second: StudyNotes, recheck = false): StudyNotes {
  const issues = takesLaterIssues(first, second, recheck) ? second : first;
  const words = second.vocab.length >= first.vocab.length ? second : first;
  const checked = issuesWhole(second) ? second : issues;
  const listed = [second, first].find(wordsWhole) ?? words;
  return {
    ...issues,
    vocab: words.vocab,
    droppedIssues: checked.droppedIssues,
    dropped: checked.droppedIssues + (listed.dropped - listed.droppedIssues),
    truncated: checked.truncated || listed.truncated,
  };
}

/** `stop`，或者没给原因但收到了 [DONE]：正常写完 */
const isFinished = (reply: StudyReply) => (reply.finish_reason ? reply.finish_reason === "stop" : reply.done);

/**
 * 取一份学习笔记。校验不过就把温度降到 0.2 重试一次，再不行就抛错（界面明说没生成）。
 * 网络错误不重试，直接抛。`isCurrent` 为 false（用户已经换了一篇）时不再发第二次请求。
 */
export async function fetchStudyNotes(
  request: StudyRequest,
  isCurrent: () => boolean = () => true,
): Promise<StudyNotes> {
  const ask = async (temperature: number) => {
    const reply = await api.studyNotes(request.text, request.check, temperature);
    return parseStudyNotes(reply.text, request, isFinished(reply));
  };
  const first = await ask(0.3);
  if (first.ok && !allIssuesLost(first.notes)) return first.notes;

  // 第一次虽然不全、但有能看的（词汇）：第二次失败时退回它，好过什么都没有
  const fallback = first.ok ? first.notes : null;
  if (!isCurrent()) return fallback ?? giveUp("已经换了一篇");
  try {
    const second = await ask(0.2);
    if (!second.ok) return fallback ?? giveUp(`模型的回复不符合格式（${second.reason}）`);
    if (!fallback) return second.notes;
    // 说有错的那份当后一次：不能拿一句「没有错误」把它盖掉
    return second.notes.english ? combine(second.notes, fallback) : fallback;
  } catch (err) {
    if (fallback) return fallback;
    throw err;
  }
}

function giveUp(reason: string): never {
  throw new Error(reason);
}
