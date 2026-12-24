/**
 * 把要读的文字切成小段，一段一次请求。
 * 按字数收费，而且是整段整段收：长文切开、快听完了才取下一段，听到一半就停的人不用为没听的付钱。
 */

/** 一段最多多少计费字符：英文约一分钟，中文约两分钟 */
const PIECE_LIMIT = 1_000;

/** 计费字符数（与 Rust 的 `billed` 同一套规则）：汉字算 2，其它算 1 */
export function billedChars(text: string): number {
  let count = 0;
  for (const char of text) count += /\p{Script=Han}/u.test(char) ? 2 : 1;
  return count;
}

function segments(text: string, granularity: "sentence" | "word"): string[] {
  return Array.from(new Intl.Segmenter(undefined, { granularity }).segment(text), (item) => item.segment);
}

/** 只在句子之间切；一句就超了，才在词之间切 */
export function splitForSpeech(text: string, limit = PIECE_LIMIT): string[] {
  if (billedChars(text) <= limit) return [text];
  const units = segments(text, "sentence").flatMap((sentence) =>
    billedChars(sentence) <= limit ? [sentence] : segments(sentence, "word"),
  );
  const pieces: string[] = [];
  let piece = "";
  let size = 0;
  for (const unit of units) {
    const cost = billedChars(unit);
    if (size + cost > limit) {
      pieces.push(piece);
      piece = "";
      size = 0;
    }
    piece += unit;
    size += cost;
  }
  pieces.push(piece);
  // 只有符号的一段没东西可读，接口会当成错误退回来
  return pieces.map((item) => item.trim()).filter((item) => /[\p{L}\p{N}]/u.test(item));
}

const CURRENCY: Record<string, [one: string, many: string]> = {
  $: ["dollar", "dollars"],
  "£": ["pound", "pounds"],
  "€": ["euro", "euros"],
  "¥": ["yuan", "yuan"],
  "￥": ["yuan", "yuan"],
};
const FRACTION: Record<string, string> = {
  "1/2": "one half",
  "1/3": "one third",
  "2/3": "two thirds",
  "1/4": "one quarter",
  "3/4": "three quarters",
};

const SIGN = "[$£€¥￥]";
/** 金额：$1,200.50 */
const AMOUNT = String.raw`\d+(?:,\d{3})*(?:\.\d+)?`;
const LONG_SIZE = "thousand|million|billion|trillion";
/** 量级：写全的可以隔空格或连字符；缩写必须紧贴数字（$100 B&B、$15 K-pop、$2 M&Ms 都不是量级） */
const SIZE = String.raw`(?:[\s-]?(${LONG_SIZE})\b|(bn|[kmb])\b)?`;
const SHORT_SIZE: Record<string, string> = { k: "thousand", m: "million", b: "billion", bn: "billion" };
const SCALE: Record<string, number> = { thousand: 1e3, million: 1e6, billion: 1e9, trillion: 1e12 };
/** 后面还连着数字或字母，说明没认全（$10x）：整个不动，别改一半 */
const WHOLE = String.raw`(?![.,]?\d|[A-Za-z])`;
/** 前面连着字母的（HK$、CA$）不是美元，不动；US$ 是。a / an 后面多半跟着名词（a $20 bill），单位用单数 */
const START = String.raw`(^|\ban?\s|[^A-Za-z\d–-]|\bUS)(${SIGN})\s?(${AMOUNT})${SIZE}`;
const MONEY = new RegExp(START + WHOLE, "gi");
/** 连在一起的两个金额：$10-20 million、$10 – $20、$1 to $2 billion、$50-to-$100。后面还在算的（= 50、- $20）不是 */
const MONEY_RANGE = new RegExp(
  String.raw`${START}(\s?[-–]\s?|[\s-]to[\s-])((?:US)?\2)?(${AMOUNT})${SIZE}${WHOLE}(?!\s*[=+*×÷]|\s*[-–/]\s*${SIGN}?\d)`,
  "gi",
);
/** between $50 and $100 million：前一个借用后一个的量级，照原话只说一次单位 */
const MONEY_PAIR = new RegExp(String.raw`${START}(\s(?:and|or)\s)((?:US)?\2)(${AMOUNT})${SIZE}${WHOLE}`, "gi");
/**
 * $10 to 50 thousand、$10 – 50 thousand、between $5 and 10 million：
 * 后一个数是钱（1 万到 5 万美元）还是别的东西（给 5 万个孩子 10 美元），光看文字分不清
 */
const UNCLEAR = new RegExp(String.raw`(?:${SIGN}\s?${AMOUNT}(?:[\s-]to[\s-]|\s[-–]\s)|\bbetween\s${SIGN}\s?${AMOUNT}\sand\s)${AMOUNT}(?:[\s-]?(?:${LONG_SIZE})|bn|[kmb])\b`, "i");
const UNIT = "dollars?|pounds?|euros?|yuan";
/** 改坏了的样子：单位后面又冒出量级或单位，或者用横线连着的只改了一半（20 dollars-for-$5） */
const BROKEN = new RegExp(String.raw`\b(?:${UNIT})(?:[\s-]?(?:${LONG_SIZE}|${UNIT})\b|(?:-[a-z]+)*[-–]${SIGN}?\d)`, "i");
/** 从小到大的小数目范围（3-5），和年份的范围。从大到小的（7-4、3-2）是减法还是比分说不准，不动。型号（i7-9700、DDR4-3200）不算 */
const RANGE = /(^|[\s(])(\d{1,2}|[12]\d{3})(?:-|\s?–\s?)(\d{1,2}|[12]\d{3})(?!\d|[-–]\d|\.\d|\s*[=+*/×÷])/g;

const sizeOf = (long?: string, short?: string) => (long ?? SHORT_SIZE[short?.toLowerCase() ?? ""] ?? "").toLowerCase();
const numberOf = (amount: string) => Number(amount.replace(/,/g, ""));

function money(before: string, sign: string, spoken: string): string {
  const one = spoken === "1" || /^an?\s$/i.test(before);
  return `${before.toUpperCase() === "US" ? "" : before}${spoken} ${CURRENCY[sign][one ? 0 : 1]}`;
}

/** 两个金额合着说，单位只说一次；不该合的原样退回，由后面一个一个改 */
function joined(whole: string, ...groups: Array<string | undefined>): string {
  const [before = "", sign = "", from = "", longFrom, shortFrom, link = "", secondSign, to = "", longTo, shortTo] = groups;
  const [sizeFrom, sizeTo] = [sizeOf(longFrom, shortFrom), sizeOf(longTo, shortTo)];
  const [low, high] = [numberOf(from), numberOf(to)];
  const borrows = !sizeFrom && Boolean(sizeTo) && low < high; // $1 to $2 billion 的 1 也是 billion
  const word = /[a-z]+/i.exec(link)?.[0].toLowerCase() ?? link.trim(); // to / and / or，或者一条横线
  const rising = low * (SCALE[sizeFrom] ?? 1) < high * (SCALE[sizeTo] ?? 1);

  let together: boolean;
  if (word === "and" || word === "or") together = borrows;
  else if (word === "to") together = Boolean(secondSign) && (borrows || Boolean(sizeFrom) || !sizeTo);
  // 隔着空格的横线多半是减号或破折号：第二个也得带符号。从大到小的是减法（$100 - $20 discount）
  else together = rising && Boolean(secondSign || link === word);
  if (!together) return whole;
  return money(before, sign, [from, sizeFrom, /^[-–]$/.test(word) ? "to" : word, to, sizeTo].filter(Boolean).join(" "));
}

function range(whole: string, before: string, from: string, to: string): string {
  const sameKind = from.length <= 2 && to.length <= 2 ? true : from.length === to.length; // 2026-12 是日期
  if (!sameKind || from.startsWith("0") || Number(from) >= Number(to)) return whole;
  return `${before}${from} to ${to}`;
}

function spellOut(sentence: string): string {
  if (UNCLEAR.test(sentence)) return sentence;
  const spoken = sentence
    .replace(MONEY_RANGE, joined)
    .replace(MONEY_PAIR, joined)
    .replace(MONEY, (_, before: string, sign: string, amount: string, long?: string, short?: string) =>
      money(before, sign, [amount, sizeOf(long, short)].filter(Boolean).join(" ")),
    )
    .replace(/(\d)\s?[%％](?=([A-Za-z])?)/g, (_, digit: string, next?: string) => `${digit} percent${next ? " " : ""}`)
    // 1/2 也可能是日期：后面跟着量词才当分数。2 1/2 cups 是两个半，不是两个「半」
    .replace(/(^|[\s(]|\d\s)([123]\/[234])(?=\s(?:of|cups?|teaspoons?|tablespoons?|inch(?:es)?|miles?|hours?|pounds?)\b)/g, (whole, before: string, fraction: string) =>
      fraction in FRACTION ? before + (/\d/.test(before) ? "and " : "") + FRACTION[fraction] : whole,
    )
    .replace(RANGE, range)
    .replace(/\s&\s/g, " and ");
  return BROKEN.test(spoken) ? sentence : spoken;
}

/**
 * 英文交给 DeepSeek 之前先整理一下：接口没有语言参数，全靠文字让它念对。（系统语音没有这些毛病，不用这一步。）
 *
 * - 数字符号写成单词：它把 `$200` 念成「200 美元」、`12% in` 念成「12% 英寸」、`3-5` 念成「三减五」，
 *   英文句子里冒出中文（2026-12-24 用语音识别听写确认；写成单词就全是英文）。
 *   **只改意思明确的**：拿不准的（日期、电话、型号、算式）、改完不像话的那一句，都原样发——念得别扭也比念错强。
 * - 单独一个词写成一句（`women` → `Women.`）：同一天试了 12 个短词、6 种写法，这样写听写认成英文的最多。
 */
// 正则里不用 (?<!…)：macOS 13.3 之前的 WebKit 不认，一处就会让整个应用打不开
export function englishForSpeech(text: string): string {
  return segments(text, "sentence")
    .map(spellOut)
    .join("")
    .replace(/^[a-z]+(?:[ '-][a-z]+){0,3}$/, (word) => `${word[0].toUpperCase()}${word.slice(1)}.`);
}
