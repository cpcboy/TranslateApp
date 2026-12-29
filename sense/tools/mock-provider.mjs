#!/usr/bin/env node
/**
 * 本地 OpenAI 兼容 mock 服务，只用于端到端测试。
 *
 * 它说的是真协议：GET /v1/models、POST /v1/chat/completions（SSE 分片）、POST /v1/tools/tts（DeepSeek 朗读，回无声的 PCM）。
 * 应用走的代码路径与连真实模型时完全一致，区别只是数据是固定的。
 *
 * 按 system 提示词里的标记认请求类型（见 MARKERS）：查词 / 截屏翻译 / 长文翻译 / 学习笔记 / 划词解析。
 * 提示词一改、标记对不上，`npm test` 里的 mockProvider.test.ts 会红——
 * 以前截屏提示词改成「你是一位翻译」后这里悄悄认不出了，无 Key 端到端验证对两条链路已经失效却没人发现。
 *
 * 用法：
 *   node tools/mock-provider.mjs            # 监听 11434，对应 Ollama 预设
 *   BAD=1 node tools/mock-provider.mjs      # 故意返回残缺包，测降级
 *   UNTRANSLATED=1 node tools/mock-provider.mjs  # 中文输入仍回中文词条（模拟不听话的模型），测中译英的降级
 *   BAD_STUDY=1 node tools/mock-provider.mjs     # 学习笔记的回复不是 JSON，测「学习笔记没有生成」和重试
 *   DROP=3,8 node tools/mock-provider.mjs   # 截屏翻译的回复里故意漏掉编号 3 和 8（重发也漏），测「一部分没译成」的降级
 *   UNCLOSED_LAST=1 node tools/mock-provider.mjs  # 截屏翻译的每个回复（补问也是）里最后一项都少一个 }（译文完整、换行接 ]），测宽松解析收下它、不补问
 *   DELAY=120 PORT=11434 node tools/mock-provider.mjs
 *
 * 每个请求都会追加到 LOG 文件，用来证明「第二次查询 0 请求」。
 */
import { createServer } from "node:http";
import { appendFileSync, realpathSync } from "node:fs";
import { fileURLToPath } from "node:url";

/** 各类请求的 system 提示词里一定出现的一句话；与 Rust 里的提示词逐字对应。 */
export const MARKERS = {
  capture: "你是一位翻译，正在翻译屏幕上一段连续的文字", // capture.rs
  longText: "你是翻译引擎。把 user 给的整篇文本翻译成", // commands/longtext.rs
  study: "你是英语学习助手", // prompts/system-study.txt
  explain: "你是词典。根据上下文解释", // commands/reading.rs
};

/** 长文续译的 user 提示词标记（与 commands/longtext.rs 的 CONTINUE_PROMPT 对应）。 */
export const LONG_CONTINUE_MARKER = "因为输出长度限制中断了";

/**
 * 认出请求类型和翻译目标语言，只用于日志：无 Key 的端到端验证里，靠它看见「发给模型的提示词里目标语言是什么」。
 * 长文和截屏提示词把目标写成「翻译成{语言名}」，语言名就是 lang.rs 语言表里的中文名。
 */
export function describeRequest(body) {
  const system = body?.messages?.[0]?.content ?? "";
  if (system.includes(MARKERS.capture)) return { task: "capture", target: /逐条翻译成(.+?)；/.exec(system)?.[1] ?? null };
  if (system.includes(MARKERS.longText)) return { task: "longText", target: /翻译成(.+?)。/.exec(system)?.[1] ?? null };
  if (system.includes(MARKERS.study)) return { task: "study", target: null };
  if (system.includes(MARKERS.explain)) return { task: "explain", target: null };
  return { task: "word", target: null };
}

/**
 * 中文输入那一节提示词的标题（system-word-zh.txt 的第一行）。
 * 模型是被提示词教会「先译成英文」的：mock 只有在 system 里看到这一节，才像听话的模型那样回英文词条；
 * 看不到就按老办法回中文词条。这样 Rust 一侧要是忘了给中文输入发这一节，无 Key 的端到端会变红，而不是悄悄「成功」。
 */
export const ZH_SECTION = "# 中文输入";
/** 英文输入那一节的标题（system-word-en.txt 的第一行）：有它，mock 才会判断整句、改正拼写 */
export const EN_SECTION = "# 英文输入";

const CHUNK = 150;

const sense = (rank, pos, gloss_zh, gloss_en, share, register, domains, collocations, text, translation, span, scene, pitfall, synonyms) => ({
  rank, pos, gloss_zh, gloss_en, share, register, domains, collocations,
  examples: [{ text, translation, target_span: span, scene }],
  pitfall, synonyms,
});

const makeEntry = (word, bad, notes = null) => {
  const entry = {
  schema_version: 1,
  word,
  lang: "en",
  pronunciation: { ipa: "/tʃɑːdʒ/", pinyin: null },
  pos: ["v", "n"],
  frequency: { zipf: 5.6, band: "high" },
  senses: [
    sense(1, "v", "收费；要价", "to ask money for goods or a service", 0.42, "neutral", ["消费", "旅行"],
      ["charge sb for sth", "charge a fee"],
      "The hotel charges 200 dollars a night.", "这家酒店每晚收费 200 美元。", "charges", "旅行",
      "人作主语：They charged me ¥30；免费是 free of charge。", ["bill"]),
    sense(2, "v", "指控；控告", "to accuse someone formally of a crime", 0.26, "legal", ["法律", "新闻"],
      ["be charged with sth"],
      "He was charged with fraud last Friday.", "他上周五被控欺诈。", "charged", "法律",
      null, ["accuse"]),
    sense(3, "v", "充电", "to put electricity into a device", 0.16, "neutral", ["技术", "日常"],
      ["charge your phone"],
      "Charge your phone before we leave.", "走之前把手机充上电。", "Charge", "日常",
      null, []),
    sense(4, "n", "掌管；负责", "the position of controlling something", 0.11, "neutral", ["职场"],
      ["in charge of"],
      "She is in charge of the launch.", "她负责这次发布。", "charge", "职场",
      null, ["control"]),
    sense(5, "n", "电量", "the amount of electricity in a battery", 0.05, "technical", ["技术"],
      ["run out of charge"],
      "My laptop ran out of charge mid-meeting.", "开会开到一半笔记本没电了。", "charge", "技术",
      null, []),
  ],
  confusables: [{ word: "cost", difference: "cost 是主语自身花费，charge 是向别人收取。" }],
  notes,
  };
  if (bad) {
    entry.senses = entry.senses.slice(0, 1).map((item) => ({ rank: item.rank, pos: item.pos }));
  }
  return entry;
};

const parseJson = (text, fallback) => {
  try {
    return JSON.parse(text);
  } catch {
    return fallback;
  }
};

/**
 * 中文输入的查词：提示词要求先译成英文、再解析那个英文词。
 * mock 不会翻译，查一张小表；表里没有的，用 charge 那张卡顶（词条不是重点，形状才是）。
 */
const ZH_TO_EN = {
  充电: { word: "recharge", notes: "也可译 charge" },
  落实: { word: "implement", notes: null },
  交代: { word: "explain", notes: "也可译 confess、hand over" },
  微信: { word: "WeChat", notes: null },
};

/** 模型认得出、前端的规则认不出的短句：提示词要求这时只回 {"kind":"sentence"}，应用改走整句翻译 */
const ZH_SENTENCES = new Set(["老板不在", "明天下午开会"]);

/** 英文输入：没有标点、前端认不出的句子，和写错了的词 */
const EN_SENTENCES = new Set(["he go home", "i very like this song"]);
const EN_CORRECTIONS = {
  recieve: { corrected: "receive", explanation: "字母顺序错了：c 后面多半写 ei，receive、deceive、ceiling 都是。" },
  "discuss about": { corrected: "discuss", explanation: "discuss 是及物动词，直接跟宾语，不加 about：discuss the plan。" },
};

/** 学习笔记：原文里出现左边的写法，就报右边的错；词汇按出现的词给 */
const STUDY_ISSUES = [
  { fragment: "He go", replacement: "He goes", category: "agreement", explanation: "主语是第三人称单数，一般现在时的动词要加 -s 或 -es。" },
  { fragment: "discuss about", replacement: "discuss", category: "collocation", explanation: "discuss 是及物动词，直接跟宾语，不加 about；talk 才说 talk about。" },
  { fragment: "recieve", replacement: "receive", category: "spelling", explanation: "字母顺序错了：c 后面多半写 ei，receive、deceive、ceiling 都是。" },
];
const STUDY_WORDS = [
  { term: "discuss", pos: "v", meaning: "讨论；商量", synonyms: ["talk about", "go over"] },
  { term: "receive", pos: "v", meaning: "收到", synonyms: ["get", "be given"] },
  { term: "budget", pos: "n", meaning: "预算", synonyms: ["funds", "allowance"] },
  { term: "postpone", pos: "v", meaning: "推迟", synonyms: ["put off", "delay"] },
  { term: "reply", pos: "v", meaning: "回复；答复", synonyms: ["respond", "answer"] },
];
function studyAnswer(user) {
  const { sentences = [], check = false, words = true } = parseJson(user, {});
  const text = sentences.map((sentence) => sentence.text).join(" ");
  if (/\b(je|ich|buon)\b/i.test(text)) return JSON.stringify({ english: false });
  const corrections = sentences.flatMap(({ id, text: one }) => {
    const issues = STUDY_ISSUES.filter((issue) => one.includes(issue.fragment)).sort((a, b) => one.indexOf(a.fragment) - one.indexOf(b.fragment));
    const corrected = issues.reduce((now, issue) => now.replace(issue.fragment, issue.replacement), one);
    return issues.length > 0 ? [{ id, corrected, issues }] : [];
  });
  const vocab = STUDY_WORDS.filter((word) => text.toLowerCase().includes(word.term.slice(0, 5)));
  return JSON.stringify({
    english: true,
    corrections: check ? corrections : [],
    vocab: !words ? [] : vocab.length > 0 ? vocab : STUDY_WORDS.slice(0, 2),
  });
}

/** 一个没按提示词来的模型：中文输入仍然给中文词条（以前的行为），用来验证降级路径 */
const chineseEntry = (word, bad) => ({
  ...makeEntry(word, bad),
  lang: "zh",
  pronunciation: { ipa: null, pinyin: "zhōng wén" },
});

/** 长文的假译文：逐行加前缀并保留空行。 */
function mockTranslateLong(text) {
  return String(text)
    .split("\n")
    .map((line) => (line.trim() ? `【译】${line}` : line))
    .join("\n");
}

/**
 * 按请求类型算出整段要回的文本。`drop`：截屏翻译的回复里故意漏掉这些编号，测「部分没译成」的降级。
 * `unclosedLast`：截屏翻译的回复里最后一项少一个 `}`、换行接 `]`——真实模型偶尔这样写，译文本身是完整的。
 * 这里**每个**回复（补问也一样）都这样写，比真实模型狠得多：它是用来看最坏情形的。
 */
function answerFor(body, bad, untranslated = false, drop = [], unclosedLast = false, badStudy = false) {
  const messages = Array.isArray(body.messages) ? body.messages : [];
  const system = messages[0]?.content ?? "";
  const lastUser = [...messages].reverse().find((msg) => msg?.role === "user")?.content ?? messages[1]?.content ?? "";
  const user = messages[1]?.content ?? "";

  if (system.includes(MARKERS.capture)) {
    // 截屏翻译：user 是 [{"i":编号,"t":原文}…]，按编号回 [{"i":编号,"t":译文}…]（块两头的上下文也照样回，应用会丢掉）
    const items = parseJson(user, []);
    const reply = JSON.stringify(
      items
        .filter((item) => !drop.includes(item.i))
        .map((item) => ({ i: item.i, t: `译文${item.i + 1} ${String(item.t).slice(0, 6)}` })),
    );
    return unclosedLast && reply.endsWith("}]") ? `${reply.slice(0, -2)}\n]` : reply;
  }
  if (system.includes(MARKERS.longText)) {
    // 续译请求：[system, user(整块原文), assistant(已输出部分), user(CONTINUE_PROMPT)]
    if (
      String(lastUser).includes(LONG_CONTINUE_MARKER) &&
      messages.length >= 4 &&
      messages[messages.length - 3]?.role === "user" &&
      messages[messages.length - 2]?.role === "assistant"
    ) {
      const full = mockTranslateLong(messages[messages.length - 3].content ?? "");
      const already = String(messages[messages.length - 2].content ?? "");
      if (full.startsWith(already)) return full.slice(already.length);
      return "";
    }
    // 分块长文翻译携带了前文上下文时，最后一条 user 才是当前要翻译的块
    return mockTranslateLong(lastUser);
  }
  if (system.includes(MARKERS.study)) return badStudy ? "抱歉，我不能回答。" : studyAnswer(user);
  if (system.includes(MARKERS.explain)) {
    const { term = "" } = parseJson(user, {});
    return JSON.stringify({ gloss: `（mock）「${term}」在这句话里的意思`, pos: "n.", note: "mock 数据，不是真实讲解" });
  }
  // 其余都当查词：把请求的词填进卡片
  const { word = "charge", lang = "en" } = parseJson(user, {});
  if (lang === "zh") {
    if (untranslated || !system.includes(ZH_SECTION)) return JSON.stringify(chineseEntry(word, bad));
    if (ZH_SENTENCES.has(word)) return JSON.stringify({ kind: "sentence" });
    const english = ZH_TO_EN[word] ?? { word: "charge", notes: null };
    return JSON.stringify({ kind: "term", ...makeEntry(english.word, bad, english.notes) });
  }
  if (!system.includes(EN_SECTION)) return JSON.stringify(makeEntry(word, bad));
  if (EN_SENTENCES.has(word.toLowerCase())) return JSON.stringify({ kind: "sentence" });
  const correction = EN_CORRECTIONS[word.toLowerCase()] ?? null;
  return JSON.stringify({ kind: "term", correction, ...makeEntry(correction?.corrected ?? word, bad) });
}

/** `DROP=3,8` → [3, 8]；空、没设、混进不是整数的东西都当没有（不是整数的丢掉）。 */
export function parseDrop(value) {
  return String(value ?? "")
    .split(",")
    .map((part) => part.trim())
    .filter(Boolean)
    .map(Number)
    .filter(Number.isInteger);
}

/** `MODELS=a,b,c` → ["a", "b", "c"]；未设或空返回默认 `["mock-word"]`。 */
export function parseModels(value) {
  const list = String(value ?? "")
    .split(",")
    .map((part) => part.trim())
    .filter(Boolean);
  return list.length > 0 ? list : ["mock-word"];
}

/** 造一个 mock 服务（还没开始监听）。 */
export function createMock({
  delay = 35,
  bad = false,
  untranslated = false,
  drop = [],
  unclosedLast = false,
  badStudy = false,
  longLimit = 0,
  models = ["mock-word"],
  log: logFile = "/tmp/sense-mock-requests.log",
} = {}) {
  const modelList = Array.isArray(models) && models.length > 0 ? models : ["mock-word"];
  const log = (line) => {
    if (!logFile) return;
    try {
      appendFileSync(logFile, `${new Date().toISOString()} ${line}\n`);
    } catch {
      /* 日志写不了不影响服务 */
    }
  };

  return createServer((req, res) => {
  log(`${req.method} ${req.url}`);

  if (req.method === "GET" && req.url?.endsWith("/models")) {
    res.writeHead(200, { "Content-Type": "application/json" });
    res.end(
      JSON.stringify({
        object: "list",
        data: modelList.map((id) => ({ id, object: "model" })),
      }),
    );
    return;
  }

  if (req.method === "POST" && req.url?.endsWith("/chat/completions")) {
    const chunks = [];
    req.on("data", (chunk) => chunks.push(chunk));
    req.resume();
    req.on("end", () => {
      // 把请求体的关键开关记下来：验证「关思考」到底有没有发出去
      let source = "";
      let hitLength = false;
      const body = parseJson(Buffer.concat(chunks).toString("utf8"), null);
      if (body) {
        const thinking =
          body.thinking ?? body.enable_thinking ?? body.reasoning ?? body.reasoning_effort ?? null;
        log(
          `  > model=${body.model} max_tokens=${body.max_tokens ?? "-"} temperature=${body.temperature ?? "-"} thinking=${JSON.stringify(thinking)}`,
        );
        const { task, target } = describeRequest(body);
        log(`  > task=${task} target=${target ?? "-"}`);
        source = answerFor(body, bad, untranslated, drop, unclosedLast, badStudy);
        if (task === "longText" && longLimit > 0 && [...source].length > longLimit) {
          source = [...source].slice(0, longLimit).join("");
          hitLength = true;
        }
      } else {
        log("  > body 解析失败");
        source = answerFor({}, bad, untranslated, drop, unclosedLast);
      }
      res.writeHead(200, {
        "Content-Type": "text/event-stream",
        "Cache-Control": "no-cache",
        Connection: "keep-alive",
      });

      let cursor = 0;
      const timer = setInterval(() => {
        if (cursor >= source.length) {
          clearInterval(timer);
          if (hitLength) {
            res.write(`data: ${JSON.stringify({ choices: [{ delta: {}, finish_reason: "length" }] })}\n\n`);
          } else if (body && describeRequest(body).task === "longText") {
            res.write(`data: ${JSON.stringify({ choices: [{ delta: {}, finish_reason: "stop" }] })}\n\n`);
          }
          res.write("data: [DONE]\n\n");
          res.end();
          return;
        }
        const piece = source.slice(cursor, cursor + CHUNK);
        cursor += CHUNK;
        res.write(`data: ${JSON.stringify({ choices: [{ delta: { content: piece } }] })}\n\n`);
      }, delay);

      // 只在客户端断开（res 关闭）时收尾；req 的 close 会在请求体读完就触发。
      res.on("close", () => clearInterval(timer));
    });
    return;
  }

  if (req.method === "POST" && req.url?.endsWith("/tools/tts")) {
    const chunks = [];
    req.on("data", (chunk) => chunks.push(chunk));
    req.on("end", () => {
      const { text = "", voice_id = "stella", format = "wav" } = parseJson(Buffer.concat(chunks).toString("utf8"), {});
      log(`  > tts voice=${voice_id} format=${format} chars=${[...text].length}`);
      if (!text.trim() || format !== "pcm") {
        res.writeHead(400, { "Content-Type": "application/json" });
        res.end(JSON.stringify({ error: { message: "mock 只会回 pcm，且要有文字" } }));
        return;
      }
      res.writeHead(200, { "Content-Type": "audio/pcm; rate=24000; encoding=signed-integer; bits=16; channels=1" });
      // 每个字符 60 毫秒的无声，分片大小故意不整齐（真接口也是），验证时不会吵到人
      const audio = Buffer.alloc([...text].length * 1_440 * 2);
      for (let cursor = 0; cursor < audio.length; cursor += 4_095) res.write(audio.subarray(cursor, cursor + 4_095));
      res.end();
    });
    return;
  }

  res.writeHead(404, { "Content-Type": "application/json" });
  res.end(JSON.stringify({ error: { message: "not found" } }));
});
}

// 直接 `node tools/mock-provider.mjs` 运行时才监听；被测试 import 时只导出工厂
// 两边都取真实路径：经符号链接启动时 argv[1] 和 import.meta.url 的写法不同，直接比会静默不监听
const isMain = (() => {
  try {
    return realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url));
  } catch {
    return false;
  }
})();
if (isMain) {
  const port = Number(process.env.PORT ?? 11434);
  const delay = Number(process.env.DELAY ?? 35);
  const bad = process.env.BAD === "1";
  const untranslated = process.env.UNTRANSLATED === "1";
  const drop = parseDrop(process.env.DROP);
  const unclosedLast = process.env.UNCLOSED_LAST === "1";
  const badStudy = process.env.BAD_STUDY === "1";
  const longLimit = Number(process.env.LONG_LIMIT ?? 0);
  const models = parseModels(process.env.MODELS);
  createMock({ delay, bad, untranslated, drop, unclosedLast, badStudy, longLimit, models, log: process.env.LOG ?? "/tmp/sense-mock-requests.log" }).listen(port, "127.0.0.1", () => {
    console.log(
      `[mock] listening on http://127.0.0.1:${port}/v1  (models=[${models}], bad=${bad}, untranslated=${untranslated}, drop=[${drop}], unclosedLast=${unclosedLast}, longLimit=${longLimit}, delay=${delay}ms)`,
    );
  });
}
