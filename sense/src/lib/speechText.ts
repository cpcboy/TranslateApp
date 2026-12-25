/**
 * 把要读的文字切成小段，一段一次请求。
 * 按字数收费，而且是整段整段收：长文切开、快听完了才取下一段，听到一半就停的人不用为没听的付钱。
 */

/** 一段最多多少计费字符：英文约半分钟，中文快一分钟。断在一段中间时整段要重读，段越短，重听的越少 */
const PIECE_LIMIT = 500;

/** 计费字符数（与 Rust 的 `billed` 差不多，`々` `〇` 这几个字算法不同，不影响切段）：汉字算 2，其它算 1 */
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
 * $10x、€30 000（空格分千位）、€5 bn、$5 mln、$5 hundred、$100+ million、$2½ million、$1/2 million、$5 millions。
 * 单独的加号（$50+、$45 + shipping）不算
 */
const WHOLE = String.raw`(?![.,]?\d|[A-Za-z%％]|\s\d{3}(?!\d)|\s(?:bn|mn|mln|tn|[kmb])\b(?![&-])|\s(?:mill?|bil|hundred|quadrillion|[a-z]*zillion|crore|lakh)\b|\s?[½¼¾⅓⅔]|\+\s?(?:${LONG_SIZE}|bn|[kmb]\b)|\s\d+\/\d|\/\d+\s(?:${LONG_SIZE})|[\s-]?(?:${LONG_SIZE}))`;
/** 前面连着字母的（HK$、CA$）不是美元，不动；US$ 是。a / an 后面多半跟着名词（a $20 bill），单位用单数 */
const START = String.raw`(^|\ban?\s|[^A-Za-z\d–-]|\bUS)(${SIGN})\s?(${AMOUNT})${SIZE}`;
const MONEY = new RegExp(START + WHOLE, "gi");
/** 用横线紧挨着的两个金额是范围：$10-20 million、$10–$20。隔着空格的多半是减号或破折号，后面还在算的（= 50）也不是 */
const MONEY_RANGE = new RegExp(
  String.raw`${START}[-–]((?:US)?\2)?(${AMOUNT})${SIZE}${WHOLE}(?!\s*[=+*×÷]|\s*[-–/]\s*${SIGN}?\d)`,
  "gi",
);
/**
 * 前一个金额没写量级、后一个数写了：$1 to $2 billion、$2 or 3 million、$5, $10 and $15 million、$10 to 50 thousand。
 * 前一个是 1 美元还是 10 亿美元、后一个数是钱还是人，光看文字分不清，整句不动。
 * 前一个大 100 倍以上的例外：$900 to $1 million 不会是「900 百万到 1 百万」
 */
const UNCLEAR = new RegExp(
  String.raw`${SIGN}\s?(${AMOUNT})(?:,\s|,?\s(?:to|and|or)\s(?:(?:perhaps|maybe|even|possibly|about|nearly|almost)\s)?|-to-|\s[-–]\s|\s?[—−]\s?)(?:US)?${SIGN}?(${AMOUNT})(?:[\s-]?(?:${LONG_SIZE})|\s?(?:bn|mn|mln|tn|[kmb]))\b`,
  "gi",
);
const UNIT = "dollars?|pounds?|euros?|yuan";
/** 改坏了的样子：单位后面又冒出量级或单位，或者用横线连着的只改了一半（20 dollars-for-$5、100 dollars-$20） */
const BROKEN = new RegExp(String.raw`\b(?:${UNIT})(?:[\s-]?(?:${LONG_SIZE}|${UNIT})\b|(?:-[a-z]+)*\s?[-–]${SIGN}?\d)`, "i");

const YEAR = String.raw`(?:1[5-9]|20)\d\d`;
/** 范围两头的数：带千分位、小数都行；四位以上只认 0 结尾的（1000-1500），555-1234 是电话 */
const NUMBER = String.raw`(?:\d{1,3}(?:,\d{3})*(?:\.\d+)?|\d{3,}0)`;
const MONTH = "jan(?:uary)?|feb(?:ruary)?|apr(?:il)?|june?|july?|aug(?:ust)?|sept?(?:ember)?|oct(?:ober)?|nov(?:ember)?|dec(?:ember)?";
/** 量词、单位：前面的 3-5 才肯定是范围。光秃秃的 12-24、9-11、7-4 可能是日期、比分、算式、编号，不动 */
const COUNTED =
  "percent|times|people|years?|months?|weeks?|days?|nights?|hours?|hrs?|minutes?|mins?|seconds?|secs?|a\\.?m|p\\.?m|" +
  "meters?|metres?|m|g|ml|miles?|km|cm|mm|kg|lbs?|oz|ounces?|grams?|feet|ft|inch(?:es)?|degrees|cups?|teaspoons?|tablespoons?|tsp|tbsp|" +
  "points|pages|pieces?|pcs|units?|sets?|pairs?|styles?|colou?rs?|samples?|workers?|customers?|users?|students?|guests?|" +
  `dollars|pounds|euros|yuan|rmb|hundred|dozen|${LONG_SIZE}`;
const LISTED =
  `(?:${MONTH}|mar(?:ch)?|may)\\.?|` +
  "pages|pp\\.|lines|chapters|verses|ages?|aged|sizes?|grades|steps|items|questions|numbers|weeks|days|levels|about|around|roughly";
const RANGE = new RegExp(
  String.raw`(^|[\s(])(?:(${YEAR})[-–](${YEAR})|` +
    String.raw`(${NUMBER})[-–](${NUMBER}(?=\s?°|[\s-]?(?:(?:business|working|calendar|percentage)\s)?(?:${COUNTED})\b)|\d{1,2}(?=\s(?:${MONTH})\b))|` +
    // about 9-11、around 7-11 说的多半是那件事、那家店
    String.raw`((?!(?:about|around|roughly)\s[79][-–]11(?!\d))(?:${LISTED})\s)(\d{1,2})[-–](\d{1,2}))(?!\d|[-–]\d|\.\d|\s*[=+*/×÷])`,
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
  if (/^0\d/.test(from) || valueOf(from, "") >= valueOf(to, "")) return whole; // 0-3 months 是范围，03-05 是日期
  return `${before}${listed}${from} to ${to}`;
}

/** my 50 dollars headphones：金额在修饰后面的名词，单位要用单数。只认紧挨着的，中间最多隔一个形容词（a new 5 dollar fee） */
const BEFORE_NOUN = new RegExp(
  String.raw`\b(this|that|these|those|another|one|any|each|(?:an?|the|my|your|his|her|its|our|their|every|(?!(?:it|that|he|she|there|here|what|who|where|let)['’])[a-z]+['’]s)(?:\s(?!(?:an?|the|my|your|his|her|its|our|their)\s)([a-z-]+))?)` +
    String.raw`(\s\d[\d,.]*(?:\s(?:${LONG_SIZE}))?(?:\sto\s\d[\d,.]*(?:\s(?:${LONG_SIZE}))?)?\s)(dollar|pound|euro)s(?=\s([A-Za-z]+))`,
  "gi",
);
/** 前后是这些词时，金额是自己单独说的（the $5 I gave you、his was $20 lower、a dress for $50 last week） */
const NOT_NOUN = new Set(
  ("a an the this that these those my your his her its our their i you he she we they it who which what is are was were am be been " +
    "has have had do does did will would can could should may might must shall in on at to for from of off with by into onto over under " +
    "between through during after before until till since without within per each every apiece and or but nor if when while because as " +
    "than then now today yesterday tomorrow tonight already still just only also too not never always again all total worth cash back " +
    "left more less extra plus gone well online worldwide here there last next later ago so short went came goes comes got gets paid " +
    "pays spent owed owe owes raised needed needs lost won stolen missing sent buys bought made makes cost costs saves gave gives took " +
    "takes instead out ran stays separates covers means helps seems sounds looks works").split(" "),
);

function spellOut(sentence: string): string {
  // $10~20 million、$10 ~ 20 million 也是范围；只有前面空一格的 ~ 是「大约」（By 2030 ~50% of cars）
  const text = sentence.replace(/(\d)(?:(\s?)[~～〜]\2|[\u2010\u2011])(?=(?:US)?[$£€¥￥]?\d)/g, "$1-");
  for (const [, first, second] of text.matchAll(UNCLEAR)) {
    if (valueOf(first, "") < 100 * valueOf(second, "")) return sentence;
  }
  const spoken = text
    .replace(MONEY_RANGE, moneyRange)
    .replace(MONEY, (_, before: string, sign: string, amount: string, long?: string, short?: string) =>
      money(before, sign, [amount, sizeOf(long, short)].filter(Boolean).join(" ")),
    )
    .replace(BEFORE_NOUN, (whole, before: string, between: string | undefined, amount: string, unit: string, next: string) => {
      const alone =
        !/[$£€]/.test(text) || // 原文就写着 another 10 pounds lighter：那是重量，不是金额
        NOT_NOUN.has((between ?? "").toLowerCase()) ||
        NOT_NOUN.has(next.toLowerCase()) ||
        /(?:ed|ly|ing)$/.test(next) ||
        (/^(?:this|that)$/i.test(before) && /[^s]s$/.test(next)); // I think that $20 covers it：that 是「说……」
      return alone ? whole : before + amount + unit;
    })
    // 20%-30% 先并成 20-30%，后面当范围处理；从大到小的可能是减法，不动
    .replace(/(^|[\s(])(\d+(?:\.\d+)?)\s?[%％][-–](?=(\d+(?:\.\d+)?)\s?[%％](?!\s*[-–=]))/g, (whole, before: string, from: string, to: string) =>
      Number(from) < Number(to) ? `${before}${from}-` : whole,
    )
    .replace(/(\d)\s?[%％](?=([A-Za-z])?)/g, (_, digit: string, next?: string) => `${digit} percent${next ? " " : ""}`)
    // 1/2 也可能是日期：后面跟着量词才当分数。2 1/2 cups 是两个半，不是两个「半」
    .replace(/(^|[\s(]|\d\s)([123]\/[234])(?=\s(?:of|cups?|teaspoons?|tablespoons?|inch(?:es)?|miles?|hours?|pounds?)\b)/g, (whole, before: string, fraction: string) =>
      fraction in FRACTION ? before + (/\d/.test(before) ? "and " : "") + FRACTION[fraction] : whole,
    )
    .replace(RANGE, range)
    .replace(/\s&\s/g, " and ");
  return spoken === text || BROKEN.test(spoken) ? sentence : spoken;
}

/**
 * 英文交给 DeepSeek 之前先整理一下：接口没有语言参数，全靠文字让它念对。（系统语音没有这些毛病，不用这一步。）
 *
 * - 数字符号写成单词：它把 `$200` 念成「200 美元」、`12% in` 念成「12% 英寸」、`3-5` 念成「三减五」，
 *   英文句子里冒出中文（2026-12-24 用语音识别听写确认；写成单词就全是英文）。
 *   **只改意思明确的**：金额、百分数、带单位的范围、带量词的 1/2、两边有空格的 &。拿不准的（光秃秃的 12-24、
 *   电话、型号、$1 to $2 billion）、改完不像话的那一句，都原样发——念得别扭也比念错强。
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

/**
 * 发给 DeepSeek 的文字。英文以外的只改它真会念错的（2026-12-24 用真声音念、再听写核对，两个声音都试过）：
 * 中文的 199-299元、3-5天、比分它自己念得对，只有 8-9折 念成「八减九折」；韩语的 ₩ 念成一串怪音，写成 원 就对了；
 * 日语、韩语的百分号、范围、$、¥ 都念得对。
 */
export function textForDeepSeek(text: string, langCode: string): string {
  if (langCode === "en") return englishForSpeech(text);
  if (langCode === "zh" || langCode === "zh-Hant") return text.replace(/(^|[^\d.-])(\d(?:\.\d)?)\s?[-–~～]\s?(\d(?:\.\d)?\s?折)/g, "$1$2到$3");
  if (langCode === "ko") return text.replace(/₩\s?(\d+(?:[,.]\d+)*[천만억조]*)/g, "$1원");
  return text;
}

/**
 * DeepSeek 会念错、改写文字也救不了的，整段用系统语音（它知道是哪种语言）；返回要告诉用户的原因，念得对的返回 null。
 * 同一次测试的结果：
 * - 只有汉字的日语：接口按文字猜语言，会議、返品 都念成了普通话
 * - 越南语、泰语、阿拉伯语：数字一律念成英文，「3 đến 5 ngày」念成 three đến five
 * - 印尼语：单独的数字多半念得对，百分号、范围、金额、150.000 这样的千分位念成英文
 */
export function misreadByDeepSeek(text: string, langCode: string): string | null {
  switch (langCode) {
    case "ja":
      return /\p{Script=Han}/u.test(text) && !/[\p{Script=Hiragana}\p{Script=Katakana}]/u.test(text)
        ? "DeepSeek 会把只有汉字的日语念成中文"
        : null;
    case "vi":
    case "th":
    case "ar":
      return /\p{Nd}/u.test(text) ? "DeepSeek 会把这种语言里的数字念成英文" : null;
    case "id":
      return /\d\s?%|(?:[$£€¥￥]|\bRp\.?)\s?\d|\d\s?[-–~～]\s?\d|\d\.\d{3}(?!\d)/i.test(text) ? "DeepSeek 会把这段里的数字念成英文" : null;
    default:
      return null;
  }
}
