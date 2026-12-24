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
/**
 * 后面还跟着这个数的一部分，说明没认全，整个不动，别把单位插进数字中间：
 * $10x、€30 000（空格分千位）、€5 bn、$5 mln、$100+ million、$2½ million、$5 millions
 */
const WHOLE = String.raw`(?![.,]?\d|[A-Za-z%％]|\s\d{3}(?!\d)|\s(?:bn|mn|mln|tn|[kmb])\b(?![&-])|\s?[+½¼¾⅓⅔]|\s\d+\/\d|[\s-]?(?:${LONG_SIZE}))`;
/** 前面连着字母的（HK$、CA$）不是美元，不动；US$ 是。a / an 后面多半跟着名词（a $20 bill），单位用单数 */
const START = String.raw`(^|\ban?\s|[^A-Za-z\d–-]|\bUS)(${SIGN})\s?(${AMOUNT})${SIZE}`;
const MONEY = new RegExp(START + WHOLE, "gi");
/** 用横线紧挨着的两个金额是范围：$10-20 million、$10–$20。隔着空格的多半是减号或破折号，后面还在算的（= 50）也不是 */
const MONEY_RANGE = new RegExp(
  String.raw`${START}[-–](\2)?(${AMOUNT})${SIZE}${WHOLE}(?!\s*[=+*×÷]|\s*[-–/]\s*${SIGN}?\d)`,
  "gi",
);
/**
 * 前一个金额没写量级、后一个数写了：$1 to $2 billion、$2 or 3 million、$5, $10 and $15 million、$10 to 50 thousand。
 * 前一个是 1 美元还是 10 亿美元、后一个数是钱还是人，光看文字分不清，整句不动
 */
const UNCLEAR = new RegExp(
  String.raw`${SIGN}\s?${AMOUNT}(?:,\s|,?\s(?:to|and|or)\s(?:[a-z]+\s)?|-to-|\s[-–]\s)(?:US)?${SIGN}?${AMOUNT}(?:[\s-]?(?:${LONG_SIZE})|\s?(?:bn|mn|mln|tn|[kmb]))\b`,
  "i",
);
const UNIT = "dollars?|pounds?|euros?|yuan";
/** 改坏了的样子：单位后面又冒出量级或单位，或者用横线连着的只改了一半（20 dollars-for-$5、100 dollars-$20） */
const BROKEN = new RegExp(String.raw`\b(?:${UNIT})(?:[\s-]?(?:${LONG_SIZE}|${UNIT})\b|(?:-[a-z]+)*\s?[-–]${SIGN}?\d)`, "i");

const YEAR = String.raw`(?:1[5-9]|20)\d\d`;
/** 量词、单位：前面的 3-5 才肯定是范围。光秃秃的 12-24、9-11、7-4 可能是日期、比分、算式、编号，不动 */
const COUNTED =
  "percent|times|people|years?|months?|weeks?|days?|nights?|hours?|hrs?|minutes?|mins?|seconds?|secs?|" +
  "miles?|km|cm|mm|kg|lbs?|oz|ounces?|grams?|feet|ft|inch(?:es)?|degrees|points|pages|cups?|teaspoons?|tablespoons?|tsp|tbsp|" +
  `dollars|pounds|euros|hundred|dozen|${LONG_SIZE}`;
const LISTED = "pages|pp\\.|lines|chapters|verses|ages?|aged|sizes?|grades|steps|items|questions|numbers|weeks|days|levels|about|around|roughly";
const RANGE = new RegExp(
  String.raw`(^|[\s(])(?:(${YEAR})[-–](${YEAR})|(\d{1,2})[-–](\d{1,2})(?=[\s-]?(?:${COUNTED})\b)|((?:${LISTED})\s)(\d{1,2})[-–](\d{1,2}))(?!\d|[-–]\d|\.\d|\s*[=+*/×÷])`,
  "gi",
);
/** 开头大写会变成另一个词（polish → Polish）、加了句点会像缩写（sat → Sat.）的词：原样发 */
const PLAIN_WORDS = new Set(
  ("polish august march may job lima nice reading mobile natal tangier rainier concord " +
    "jan feb mar apr jun jul aug sep sept oct nov dec mon tue wed thu fri sat sun " +
    "fig apt no st ave dr mr mrs ms prof gen rep sen gov col capt lt sgt inc ltd co corp dept est vol vs etc").split(" "),
);

const sizeOf = (long?: string, short?: string) => (long ?? SHORT_SIZE[short?.toLowerCase() ?? ""] ?? "").toLowerCase();
const SCALE: Record<string, number> = { thousand: 1e3, million: 1e6, billion: 1e9, trillion: 1e12 };
const valueOf = (amount: string, size: string) => Number(amount.replace(/,/g, "")) * (SCALE[size] ?? 1);

function money(before: string, sign: string, spoken: string): string {
  const one = spoken === "1" || /^an?\s$/i.test(before);
  return `${before.toUpperCase() === "US" ? "" : before}${spoken} ${CURRENCY[sign][one ? 0 : 1]}`;
}

function moneyRange(whole: string, ...groups: Array<string | undefined>): string {
  const [before = "", sign = "", from = "", longFrom, shortFrom, , to = "", longTo, shortTo] = groups;
  const [sizeFrom, sizeTo] = [sizeOf(longFrom, shortFrom), sizeOf(longTo, shortTo)];
  if (valueOf(from, sizeFrom) >= valueOf(to, sizeTo)) return whole; // 从大到小的是减法
  return money(before, sign, [from, sizeFrom, "to", to, sizeTo].filter(Boolean).join(" "));
}

function range(whole: string, before: string, ...groups: Array<string | undefined>): string {
  const [yearFrom, yearTo, countFrom, countTo, listed = "", listFrom, listTo] = groups;
  const [from, to] = [yearFrom ?? countFrom ?? listFrom ?? "", yearTo ?? countTo ?? listTo ?? ""];
  if (from.startsWith("0") || Number(from) >= Number(to)) return whole;
  return `${before}${listed}${from} to ${to}`;
}

function spellOut(sentence: string): string {
  if (UNCLEAR.test(sentence)) return sentence;
  const spoken = sentence
    .replace(MONEY_RANGE, moneyRange)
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
 *   **只改意思明确的**：单独一个金额、百分数、带单位的范围。拿不准的（光秃秃的 12-24、电话、型号、算式）、
 *   改完不像话的那一句，都原样发——念得别扭也比念错强。
 * - 单独一个词写成一句（`women` → `Women.`）：同一天试了 12 个短词、6 种写法，这样写听写认成英文的最多。
 *   大写、加句点会变成别的词的除外。
 */
// 正则里不用 (?<!…)：macOS 13.3 之前的 WebKit 不认，一处就会让整个应用打不开
export function englishForSpeech(text: string): string {
  return segments(text, "sentence")
    .map(spellOut)
    .join("")
    .replace(/^[a-z]+(?:[ '-][a-z]+){0,3}$/, (word) =>
      PLAIN_WORDS.has(word) ? word : `${word[0].toUpperCase()}${word.slice(1)}.`,
    );
}

/** DeepSeek 会用中文念的数字符号：金额、百分号、3-5 */
const SYMBOLS = /[$£€¥￥]\s?\d|\d\s?[$£€¥￥%％٪]|\d[-–]\d/;
/** 中文里带量词的小范围：3-5天。原样发可能念成「三减五」 */
const CHINESE_RANGE = /(^|[^\d.\-–A-Za-z])(\d{1,2})[-–~～](\d{1,2})(?=\s?[天日周週月年个個小分秒人次件条條倍元块塊岁歲米厘公千克斤页頁章节節层層号號点點名位种種张張本杯套万萬亿億%％])/g;

/**
 * 发给 DeepSeek 的文字；null = 它多半念不对，用系统语音（系统语音知道是哪种语言）。
 *
 * 接口按文字猜语言，猜错了就是另一种话。下面两种没有拿真声音试过，先按稳妥的来：
 * - 只有汉字的日语（会議、返品）和中文分不开
 * - 英语、中文以外的语言里带数字符号：英文里实测会冒出中文，这些语言多半也会
 */
export function textForDeepSeek(text: string, langCode: string): string | null {
  if (langCode === "en") return englishForSpeech(text);
  if (langCode === "zh" || langCode === "zh-Hant") {
    return text.replace(CHINESE_RANGE, (whole, before: string, from: string, to: string) =>
      Number(from) < Number(to) ? `${before}${from}到${to}` : whole,
    );
  }
  if (langCode === "ja" && /\p{Script=Han}/u.test(text) && !/[\p{Script=Hiragana}\p{Script=Katakana}]/u.test(text)) return null;
  return SYMBOLS.test(text) ? null : text;
}
