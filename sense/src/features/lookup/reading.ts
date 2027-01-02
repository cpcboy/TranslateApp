/**
 * 阅读视图里的几条纯逻辑，单独放出来是为了能写单测（组件本身没法在 node 下跑）。
 */
import { findWhole } from "../../lib/corrections";
import type { LanguagePair } from "../../lib/ipc";
import type { StudyIssue, StudyRequest } from "../../lib/studyNotes";

export type Piece = string | { text: string; issue: StudyIssue };

export { findWhole };

/**
 * 把一段文字按语法问题切成「普通文字 / 被标记的片段」。
 *
 * - 每条问题只标第一处整词命中；`used` 在各段之间共用，前面的段落标过的，后面的不再重复标。
 * - 两条问题的命中位置重叠时，先到先得。
 */
export function splitMarked(text: string, issues: StudyIssue[], used: Set<number> = new Set()): Piece[] {
  const hits: { at: number; end: number; issue: StudyIssue; index: number }[] = [];
  issues.forEach((issue, index) => {
    if (used.has(index)) return;
    const at = findWhole(text, issue.fragment);
    if (at >= 0) hits.push({ at, end: at + issue.fragment.length, issue, index });
  });
  hits.sort((a, b) => a.at - b.at);

  const pieces: Piece[] = [];
  let cursor = 0;
  for (const hit of hits) {
    if (hit.at < cursor) continue;
    if (hit.at > cursor) pieces.push(text.slice(cursor, hit.at));
    pieces.push({ text: hit.issue.fragment, issue: hit.issue });
    used.add(hit.index);
    cursor = hit.end;
  }
  if (cursor < text.length) pieces.push(text.slice(cursor));
  return pieces.length > 0 ? pieces : [text];
}

/** 英文单词数：don't、well-known 各算一个 */
const englishWords = (text: string) => text.match(/[A-Za-z]+(?:['’-][A-Za-z]+)*/g)?.length ?? 0;

/** 表情，国旗也算 */
const EMOJI = /[\p{Extended_Pictographic}\p{Emoji_Modifier}\p{Regional_Indicator}\u200d\ufe0f]/gu;
/** 行首的列表符号、引用符号 */
const BULLET = /^[ \t]*[*>•-][ \t]+/gm;
/** 词与词之间：空白，中英文标点、引号、括号（后面没空格也断开）。句点只在大写字母、空白、引号前或结尾才断：`late.Sorry` 断，`a.com` 不断 */
const BREAK = /[\s,!?;:()[\]"“”«»…~，。！？；：、（）《》「」『』【】]+|\.(?=[\p{Lu}\s."”’)]|$)/u;
/** 一个词只有字母；撇号打成 ’ ‘ ` ´ 的都认。带数字的不是词 */
const WORD = /^['‘’]?\p{L}+(?:['’‘`´-]\p{L}+)*['’]?$/u;
const NUMBER_UNIT = /^\d+\p{L}{1,3}$/u;
/** CSS、SQL、JS 的一行：以 { } 收尾；或者以 ; 收尾，又有代码的符号、SQL 的开头。光是 ; 收尾不算，英文句子也会这么写 */
const isCodeLine = (line: string) =>
  /[{}]\s*$/.test(line) ||
  (/;\s*$/.test(line) && (/[=:()*<>]/.test(line) || /^\s*(?:SELECT|FROM|WHERE|INSERT|UPDATE|DELETE)\b/.test(line)));

/**
 * 像不像一段话：词至少两个，而且不少于「不是词的东西」的两倍。
 * 短句里夹一个怪东西（`<3`、`T_T`、`p.m.`、网址）照样查；单号、款号、哈希、CSS、带分号的 SQL 和 JS 过不了。
 * 数字、数字加单位（5km）、表情、标点都不计。全大写的词认两个，再多就都不算（日志）。
 * 全由普通单词组成的（`npm install foo`、地址拼音）、没有分号花括号的一两行代码，和写错的短句分不开，会放过去。
 */
export function looksLikeProse(text: string): boolean {
  const flat = text.replace(EMOJI, " ").replace(BULLET, "");
  if (flat.split("\n").some(isCodeLine)) return false;
  const tokens = flat.split(BREAK).filter((token) => /\p{L}|[{}<>=|\\*]/u.test(token) && !NUMBER_UNIT.test(token));
  const caps = /\p{Ll}/u.test(flat) ? tokens.filter((token) => /^\p{Lu}{3,}$/u.test(token)).length : 0;
  const words = tokens.filter((token) => WORD.test(token)).length - (caps > 2 ? caps : 0);
  return words >= 2 && words >= (tokens.length - words) * 2;
}

/** 没把握是英文的原文，超过这么长就不拿去问：照顾的是写错的短句，不是认不出语种的长文 */
const UNSURE_MAX_CHARS = 400;

/**
 * 译文写完之后要不要学习笔记、拿哪一段去要。
 *
 * 没写完（出错、被停止、服务端提前收工）就不要：那是在白白花一次请求，
 * 而且用户马上会点「重新翻译」；译文完整了自然会再走到这里。
 *
 * - 原文是英文：拿原文去，挑错 + 重点词汇。
 *   **没把握的也要**（Rust 把认不准的拉丁字母按英文处理）：写错的短句正好缺「有把握」需要的证据词，
 *   「I recieve your letter.」「He suggested me to go.」都是没把握，只认确认的就恰好漏掉最该挑错的。
 *   其中混进来的法语、德语短句由模型自己认（提示词第一步：不是英文只回 `{"english":false}`），不会被硬套英语语法；
 *   目标是英文时把译文一起带上，模型说不是英文就改从译文里挑词。
 *   没把握的只照顾像一段话的短文字（looksLikeProse）：多数网址、代码、日志，和认不出语种的长文，不拿去问。
 * - 原文是别的语言、译成了英文：拿译文去，只要重点词汇（模型自己写的英文，不挑错）。
 * - 两端都不是英文：没有笔记。
 */
export function studyRequest(state: {
  busy: boolean;
  text: string;
  source: string;
  error: string | null;
  incomplete: string | null;
  languages: LanguagePair | null;
}): StudyRequest | null {
  const { busy, text, source, error, incomplete, languages } = state;
  if (busy || !text || !source || error || incomplete || !languages) return null;
  if (languages.source?.code === "en") {
    const latin = (source.match(/[a-zA-Z]/g) ?? []).length;
    const cjk = (source.match(/[一-鿿]/g) ?? []).length;
    // 只有一个词没有语法可言；中文为主的原文不查
    const passage = englishWords(source) >= 2 && cjk * 2 < latin;
    if (languages.source_confident) return passage ? { text: source, check: true, confirmed: true } : null;
    const translation = languages.target.code === "en" && looksLikeProse(text) ? text : undefined;
    if (passage && source.length <= UNSURE_MAX_CHARS && looksLikeProse(source)) {
      return { text: source, check: true, translation };
    }
    return translation ? { text: translation, check: false } : null;
  }
  return languages.target.code === "en" && englishWords(text) >= 2 ? { text, check: false } : null;
}

/** 原文不超过这么多字符，学习笔记直接展开；更长的先收成一行，不抢正在读的长文的地方 */
export const STUDY_OPEN_CHARS = 400;

/**
 * 译文和原文一样（只差空白）：模型原样返回了，或者原文本来就是目标语言、是代码 / 专有名词这类不用翻译的东西。
 * 阅读视图据此在译文下面说一声，免得用户以为"没翻"是坏了（尤其是选了英文、却输入了一个没认出的英文词时）。
 */
export function isEcho(source: string, text: string): boolean {
  const flat = (value: string) => value.split(/\s+/).filter(Boolean).join(" ");
  const a = flat(source);
  return a.length > 0 && a === flat(text);
}

/**
 * 以选中的词为中心，各取 `radius` 个字符作为上下文。
 *
 * 以前取的是文本节点开头 400 字：选中词在长段落后半部时，上下文里根本没有它，
 * 「这个词在这句话里是什么意思」就成了瞎猜。
 */
export function sliceAround(full: string, start: number, length: number, radius = 200): string {
  const from = Math.max(0, start - radius);
  const to = Math.min(full.length, start + length + radius);
  return full.slice(from, to).trim();
}

/**
 * 流式生成时，最后一块还没写完。判成小标题会让一句没写完的话先显示成标题、
 * 写完又变回正文，样式来回跳；所以这一块先按正文显示。
 * 文本以空行结尾，说明最后一块已经收尾了，可以放心判断。
 */
export function lastBlockIsOpen(text: string, streaming: boolean): boolean {
  return streaming && !/\n\s*\n\s*$/.test(text);
}

/** 把正文切成「会被拿去标注的片段」：与 LongTextView 里 Prose 的渲染顺序一致（列表逐项、小标题、段落）。 */
export function markableSegments(text: string): string[] {
  const segments: string[] = [];
  for (const block of text.split(/\n\s*\n/).filter((item) => item.trim().length > 0)) {
    const lines = block.split("\n").filter((line) => line.trim().length > 0);
    if (lines.length > 0 && lines.every((line) => /^\s*[-*•]\s+/.test(line))) {
      for (const line of lines) segments.push(line.replace(/^\s*[-*•]\s+/, ""));
    } else {
      segments.push(block);
    }
  }
  return segments;
}

/**
 * 真正画出了几处标记。标题栏的「N 处标记」要数这个，不能数模型给了几条问题：
 * 整词匹配之后，有的问题在原文里根本找不到位置，数问题条数会说多了。
 */
export function markedCount(text: string, issues: StudyIssue[]): number {
  const used = new Set<number>();
  for (const segment of markableSegments(text)) splitMarked(segment, issues, used);
  return used.size;
}


/** 选中的超过这么长就不查词（释义是给词和词组的），只给朗读 */
export const LOOKUP_MAX_CHARS = 60;

/** 不用拉丁字母书写的语言各用哪些文字（代码见 lang.rs 的语言表）；没列出的都用拉丁字母 */
const SCRIPT_OF: Record<string, RegExp> = {
  zh: /\p{Script=Han}/gu,
  "zh-Hant": /\p{Script=Han}/gu,
  ja: /[\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}]/gu,
  ko: /[\p{Script=Hangul}\p{Script=Han}]/gu,
  ru: /\p{Script=Cyrillic}/gu,
  uk: /\p{Script=Cyrillic}/gu,
  ar: /\p{Script=Arabic}/gu,
  he: /\p{Script=Hebrew}/gu,
  th: /\p{Script=Thai}/gu,
  hi: /\p{Script=Devanagari}/gu,
  el: /\p{Script=Greek}/gu,
};

const CJK_SCRIPTS = String.raw`\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Hangul}`;
const CJK = new RegExp(`[${CJK_SCRIPTS}]`, "u");
/**
 * 引号、括号里没有汉字、假名、谚文的一段：引文。写明不许再遇到开头的那个记号，一长串没合上的也只扫一遍。
 * 这几条都用 `*?`：带 u 的 `[^…]*` 在 WebKit 里往回退一格要从头数一遍，几万字会卡几十秒（Node 里看不出来）
 */
const QUOTED = new RegExp(
  ["“ ”", "„ “”", "‘ ’", "« »", "‹ ›", "「 」", "『 』", "《 》", "〈 〉", "（ ）", "( )", "【 】", "[ \\]", '" "', "' '"]
    .map((pair) => pair.split(" "))
    .map(([open, close]) => `[${open}][^${open}${close}${CJK_SCRIPTS}]*?[${close}]`)
    .join("|"),
  "gu",
);
/** 去掉引文以后还成对的，里面有汉字：只去掉记号，免得把开头的那个当成引文的后半边 */
const WRAPPED = /"([^"]*?)"|'([^']*?)'|“([^“”]*?)”/gu;
/** 合上的引号、括号。`"`、`'` 和德式的 `“` 开合同形：前面是空白、冒号的是开，别的是合 */
const CLOSING = /[^\s:：]["'“]|[”’»›」』》〉）)】\]]/u;
/** 拉丁字母、汉字、假名、谚文以外的字母，一种文字一条，最后一条是没列出的；「ー」这种几种文字共用的字不算 */
const FOREIGN_SCRIPTS = ["Cyrillic", "Arabic", "Hebrew", "Thai", "Devanagari", "Greek"].map((name) => String.raw`\p{Script=${name}}`);
const FOREIGN = [
  ...FOREIGN_SCRIPTS.map((script) => new RegExp(String.raw`(?=${script})\p{L}`, "gu")),
  new RegExp(String.raw`(?![\p{Script=Common}\p{Script=Latin}${CJK_SCRIPTS}${FOREIGN_SCRIPTS.join("")}])\p{L}`, "gu"),
];

/** 词里面的撇号（м’ята、l’Opéra），不是引号：两边是同一类字母。‘Привет’vs‘Hello’ 里的那个是引号 */
const FOREIGN_LETTER = String.raw`(?![\p{Script=Common}\p{Script=Latin}${CJK_SCRIPTS}])\p{L}`;
const APOSTROPHE = new RegExp(String.raw`(\p{Script=Latin})['’](?=\p{Script=Latin})|(${FOREIGN_LETTER})['’](?=${FOREIGN_LETTER})`, "gu");

/** 第一个汉字之前、引文以外有没有外文：有，整句就是外文，不过夹着汉字（Я работаю в 北京大学） */
function opensForeign(text: string): boolean {
  const plain = text.replace(APOSTROPHE, "$1$2").replace(QUOTED, "").replace(WRAPPED, "$1$2$3");
  // 成对的都去掉了还有合上的，就是只选到后半边的引文：只看最后一个合上的后面。
  const rest = plain.slice(0, Math.max(0, plain.search(CJK))).split(CLOSING).pop() ?? "";
  return FOREIGN.some((script) => rest.match(script));
}

/**
 * 选中的这段用哪种语言念；null 是不给读：没有字可念，或者不知道是哪种语言（和「朗读原文」同一条规矩）。
 *
 * 多半就是那一栏的语言。可中文里会夹英文词，英文里也会夹中文、日文，还照那一栏的语言念，
 * 系统语音就用中文嗓子念英文，或者对着中文一声不出：文字对不上那一栏的，按哪种文字为主来认。
 * `pane` 为 null（学习笔记里的、没认出语种的）时只能这么认。
 */
export function spokenLang(text: string, pane: string | null): string | null {
  const count = (script: RegExp) => text.match(script)?.length ?? 0;
  const letters = count(/\p{L}/gu);
  if (letters === 0) return /\p{N}/u.test(text) ? (pane ?? "en") : null;

  const latin = count(/\p{Script=Latin}/gu);
  const kana = count(/[\p{Script=Hiragana}\p{Script=Katakana}]/gu);
  const hangul = count(/\p{Script=Hangul}/gu);
  const cjk = count(/\p{Script=Han}/gu) + kana + hangul;
  // 别的文字里最多的那一种有多少（和 lang.rs 一样各比各的，不加在一起）
  const foreign = Math.max(...FOREIGN.map(count));
  // 外文字母比汉字多（汉字 ×2，和 lang.rs 认中文同一个比法）也可能是中文句子：“Здравствуйте”是什么意思、我们去看Красная площадь。
  // 只有外文开头的、只夹一个汉字的、外文多出太多的，才不当成中文
  const mostlyCjk = cjk > 0 && cjk * 2 >= latin && (cjk * 2 >= foreign || (cjk > 1 && foreign <= cjk * 5 && !opensForeign(text)));
  const mostlyLatin = !mostlyCjk && latin * 2 >= letters;

  if (pane !== null && (SCRIPT_OF[pane] ? count(SCRIPT_OF[pane]) > 0 : mostlyLatin)) return pane;
  // 先看假名、谚文再说是中文：日语、韩语里也写汉字
  if (mostlyCjk) return hangul > 0 ? "ko" : kana > 0 ? "ja" : "zh";
  return mostlyLatin ? "en" : null;
}

/** 划词浮层的尺寸（CSS px）：宽与 LongTextView 里的 `w-[300px]` 一致，高是估计值；边距是浮层到窗口边缘的留白（设备像素） */
export const GLOSS_WIDTH = 300;
const GLOSS_HEIGHT = 150;
const GLOSS_MARGIN_X = 20;
const GLOSS_MARGIN_Y = 50;

/**
 * 划词浮层 `fixed` 定位时该写进 left / top 的值（CSS px）。
 *
 * 点击位置、窗口尺寸都是视口里的设备坐标；浮层在界面缩放（CSS zoom）的子树里，写进去的长度会被再乘一次 `scale`，
 * 所以夹紧在设备坐标里做，最后除以 `scale`；浮层自己的宽高也随 zoom 放大，夹紧时要算进去。
 * `scale` 为 1 时与原来的算法一致（再加一条：不会被夹到负数，窗口再窄也别把浮层推到屏幕左边之外）。
 */
export function glossPosition(
  point: { x: number; y: number },
  viewport: { width: number; height: number },
  scale: number,
): { left: number; top: number } {
  const maxLeft = viewport.width - GLOSS_WIDTH * scale - GLOSS_MARGIN_X;
  const maxTop = viewport.height - GLOSS_HEIGHT * scale - GLOSS_MARGIN_Y;
  return {
    left: Math.max(0, Math.min(point.x, maxLeft)) / scale,
    top: Math.max(0, Math.min(point.y + 14, maxTop)) / scale,
  };
}

/** 划词释义缓存条目：记录请求序号，避免并发乱序返回的旧回复覆盖新答案 */
export type GlossCacheEntry<T> = {
  data: T;
  recorded: boolean;
  seq: number;
};

/**
 * 写入划词释义缓存：
 * - 若已有更新请求（`existing.seq > seq`）的结果，直接保留较新的条目；
 * - 若已有条目已计入学习排行，且当前迟到回复已不再展示给用户（`!isCurrent`），不覆盖已记录的答案；
 * - 否则保留既有 `recorded` 标记并更新为本次答案（仅在新增键且达上限时清空缓存）。
 */
export function upsertGlossCache<T>(
  cache: Map<string, GlossCacheEntry<T>>,
  key: string,
  data: T,
  seq: number,
  isCurrent: boolean,
  maxSize = 50,
): GlossCacheEntry<T> {
  const existing = cache.get(key);
  if (existing && (existing.seq > seq || (existing.recorded && !isCurrent))) {
    return existing;
  }
  if (!existing && cache.size >= maxSize) cache.clear();
  const entry: GlossCacheEntry<T> = { data, recorded: existing?.recorded ?? false, seq };
  cache.set(key, entry);
  return entry;
}
