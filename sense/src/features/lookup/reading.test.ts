import { describe, expect, it } from "vitest";
import type { LanguagePair } from "../../lib/ipc";
import type { StudyIssue } from "../../lib/studyNotes";
import { findWhole, GLOSS_WIDTH, glossPosition, isEcho, lastBlockIsOpen, markableSegments, markedCount, sliceAround, splitMarked, spokenLang, studyRequest, upsertGlossCache, type GlossCacheEntry } from "./reading";

const issue = (fragment: string): StudyIssue => ({ fragment, replacement: "", category: "other", explanation: "x" });
const marked = (pieces: ReturnType<typeof splitMarked>) =>
  pieces.filter((piece) => typeof piece !== "string").map((piece) => (piece as { text: string }).text);

describe("语法标注：只标整词、每条问题只标一处", () => {
  it("fragment 为 go 时，good / ago / going 不能被标上", () => {
    // 前面的 good / ago / going 里都含有 "go"，裸 indexOf 会先命中它们
    const text = "It was a good idea, long ago, and going well. He go to the office.";
    const pieces = splitMarked(text, [issue("go")]);
    expect(marked(pieces)).toEqual(["go"]);
    // 标的是 He 后面那个 go
    const before = pieces.slice(0, pieces.findIndex((piece) => typeof piece !== "string")).join("");
    expect(before.endsWith("He ")).toBe(true);
  });

  it("同一个片段在文中出现多次：只标第一处", () => {
    const pieces = splitMarked("I has a pen. You has a book.", [issue("has")]);
    expect(marked(pieces)).toEqual(["has"]);
  });

  it("前面的段落已经标过的问题，后面的段落不再重复标", () => {
    const used = new Set<number>();
    const issues = [issue("has")];
    expect(marked(splitMarked("I has a pen.", issues, used))).toEqual(["has"]);
    expect(marked(splitMarked("You has a book.", issues, used))).toEqual([]);
  });

  it("多词片段、带标点的片段照常命中", () => {
    expect(marked(splitMarked("He go to school every day.", [issue("He go")]))).toEqual(["He go"]);
    expect(marked(splitMarked("Its a dog, isnt it?", [issue("isnt it?")]))).toEqual(["isnt it?"]);
  });

  it("找不到、空片段都不标，原文原样返回", () => {
    expect(splitMarked("hello world", [issue("xyz"), issue("")])).toEqual(["hello world"]);
  });

  it("两条问题位置重叠：先到先得，不会把文字切乱", () => {
    const pieces = splitMarked("He go to school", [issue("He go"), issue("go to")]);
    expect(marked(pieces)).toEqual(["He go"]);
    expect(pieces.map((piece) => (typeof piece === "string" ? piece : piece.text)).join("")).toBe("He go to school");
  });

  it("findWhole：词边界", () => {
    expect(findWhole("good go", "go")).toBe(5);
    expect(findWhole("ago", "go")).toBe(-1);
    expect(findWhole("go.", "go")).toBe(0);
    expect(findWhole("a-go-go", "go")).toBe(2);
  });
});

describe("学习笔记什么时候要、拿哪一段去要", () => {
  const language = (code: string) => ({ code, name: code, native: code });
  const pair = (source: string | null, target: string, confident = true): LanguagePair => ({
    source: source === null ? null : language(source),
    source_confident: confident,
    target: language(target),
  });
  const base = {
    busy: false,
    text: "译文",
    source: "He go to school yesterday.",
    error: null as string | null,
    incomplete: null as string | null,
    languages: pair("en", "zh") as LanguagePair | null,
  };

  it("原文是英文：拿原文去，要挑错；短句也要（以前不满 40 个字母就不查）", () => {
    expect(studyRequest(base)).toEqual({ text: base.source, check: true, confirmed: true });
    expect(studyRequest({ ...base, source: "He go" })).toEqual({ text: "He go", check: true, confirmed: true });
  });

  it("英文没把握也要：写错的短句大多认不准，只认确认的就恰好漏掉最该挑错的", () => {
    expect(studyRequest({ ...base, languages: pair("en", "zh", false) })).toEqual({ text: base.source, check: true });
  });

  it("没把握、目标又是英文：带上译文，模型说原文不是英文时好改从译文里挑词；确认是英文的不带", () => {
    const state = { ...base, source: "Joyeux anniversaire", text: "Happy birthday" };
    expect(studyRequest({ ...state, languages: pair("en", "en", false) })).toEqual({
      text: "Joyeux anniversaire",
      check: true,
      translation: "Happy birthday",
    });
    expect(studyRequest({ ...state, languages: pair("en", "zh", false) })?.translation).toBeUndefined();
    expect(studyRequest({ ...base, languages: pair("en", "en") })?.translation).toBeUndefined();
  });

  it("没把握的只照顾像句子的短文字：网址、代码、日志、认不出语种的长文都不拿去问", () => {
    const junk = {
      网址: "https://shop.example.com/category/dresses/item-8841?utm_source=newsletter&utm_campaign=winter",
      CSS: ".card {\n  display: flex;\n  padding: 12px 16px;\n  border-radius: 8px;\n  background: #16161b;\n}",
      JS: "const total = items.reduce((sum, item) => sum + item.price * item.qty, 0);\nconsole.log(total.toFixed(2));",
      SQL: "SELECT id, name, price FROM products WHERE price > 100 AND stock > 0 ORDER BY price DESC;",
      日志: "npm ERR! code ERESOLVE\nnpm ERR! ERESOLVE unable to resolve dependency tree\nnpm ERR! Found: react@19.0.0",
      款号: "E24W1001\nE24W1002\nE24W1003",
      带颜色尺码的款号: "EK24A01-BLK-M\nEK24A01-WHT-L",
      运单号: "SF1234567890123\nJD0098765432\nYT8812345678901",
      提交号: "2377f06\n0b52ae9\nb015124",
      UUID: "550e8400-e29b-41d4-a716-446655440000\n6ba7b810-9dad-11d1-80b4-00c04fd430c8",
      一行CSS: "margin: 10px 20px;\nfont-size: 14px;",
      没有分号的JS: "for (const item of list) {\n  print(item)\n}",
      短SQL: "SELECT id, name, price\nFROM products;",
      长文: "Helsingin kaupunki avasi maanantaina uuden kirjaston keskustassa. ".repeat(8),
    };
    for (const [name, source] of Object.entries(junk)) {
      expect(studyRequest({ ...base, source, languages: pair("en", "zh", false) }), name).toBeNull();
      // 译成英文也不拿原样返回的代码去挑词
      if (name !== "长文") expect(studyRequest({ ...base, source, text: source, languages: pair("en", "en", false) }), name).toBeNull();
    }
    // 认不出语种的长文译成了英文：从译文里挑词
    expect(studyRequest({ ...base, source: junk.长文, text: "Helsinki opened a new library.", languages: pair("en", "en", false) })).toEqual({
      text: "Helsinki opened a new library.",
      check: false,
    });
    // 确认是英文的不受这条限制
    expect(studyRequest({ ...base, source: junk.JS })).toEqual({ text: junk.JS, check: true, confirmed: true });
  });

  it("写错的短句都还在（Rust 对它们没把握的那些）", () => {
    for (const source of [
      "She don't likes apples.",
      "I recieve your letter.",
      "He suggested me to go.",
      "Today weather nice.",
      "I buyed 3 apple and 2 book.",
      "My e-mail is broke, please help me!",
      "“Thanks god,” he say.",
      // 中文输入法、手机上打出来的样子
      "I recieve your letter。",
      "Today weather nice！",
      "I am agree，but he not.",
      "Sorry,I am late yesterday.",
      "Today,I buy a book.",
      "He go home 😂",
      "He go home😂",
      "I eated it 👍🏽",
      "I am agree :)",
      "I don`t konw.",
      "I don‘t konw.",
      "I run 5km today.",
      "I born in 1990s.",
      "Meet me 10am tomorow.",
      "Today weather nice !",
      // 带缩写的
      "He live in USA.",
      "My PPT is broke.",
      "He work in IBM.",
      "He is CEO of IBM.",
      "Please reply me ASAP.",
      // 全大写的词多长都算：品牌、强调
      "My company is EGGKA.",
      "I got COVID yesterday.",
      "He is REALLY angry.",
      // 括号、书名号、引号，全角半角都有，后面不空格
      "I am late（sorry）",
      "I love 《Titanic》.",
      "My name is「Lily」.",
      "He love “Lily”brand.",
      // 句点、冒号、分号后面不空格
      "Sorry.I am late yesterday.",
      "Mr.Li teach us English.",
      "Today:I buy a book.",
      "I am ill;go home.",
      "I recieve your letter;",
      "I buyed 3 apple;\nI buyed 2 book;",
      "He say «go home».",
      // 夹一个不是词的东西
      "I love you <3",
      "I am tired T_T",
      "I love China🇨🇳",
      "I wake up 7 a.m.",
      // 列表、引用：用什么符号都一样
      "* I go home\n* He go school",
      "- I go home\n- He go school",
      "> He go home",
      // 只有两三个词的：一个符号没断开、没去掉，就不够了
      "I like《Friends》",
      "Love China🇨🇳",
      "* recieve\n* tomorow",
      "I am 170cm,55kg.",
    ]) {
      expect(studyRequest({ ...base, source, languages: pair("en", "zh", false) }), source).toEqual({ text: source, check: true });
    }
  });

  it("译成英文：拿译文去，只要词汇，不挑模型自己的错", () => {
    const state = { ...base, source: "她又回复了", text: "She replied again.", languages: pair("zh", "en") };
    expect(studyRequest(state)).toEqual({ text: "She replied again.", check: false });
  });

  it("两端都不是英文：没有", () => {
    for (const source of ["fr", "de", "ja", null]) {
      expect(studyRequest({ ...base, languages: pair(source, "zh") }), String(source)).toBeNull();
    }
  });

  it("还在生成、出错、点了停止、没有译文、语言还没到：不发，别在放弃的译文上再花一次请求", () => {
    expect(studyRequest({ ...base, busy: true })).toBeNull();
    expect(studyRequest({ ...base, error: "断了" })).toBeNull();
    expect(studyRequest({ ...base, incomplete: "你点了停止" })).toBeNull();
    expect(studyRequest({ ...base, text: "" })).toBeNull();
    expect(studyRequest({ ...base, languages: null })).toBeNull();
  });

  it("只有一个词、中文为主的原文：没有语法可言，不查", () => {
    expect(studyRequest({ ...base, source: "charge" })).toBeNull();
    expect(studyRequest({ ...base, source: "这是一段很长的中文原文，提到了 the app 两个词" })).toBeNull();
    expect(studyRequest({ ...base, source: "充电", text: "Recharge", languages: pair("zh", "en") })).toBeNull();
  });
});

describe("isEcho：译文和原文一样", () => {
  it("一样（只差空白）就是原样返回", () => {
    expect(isEcho("charge", "charge")).toBe(true);
    expect(isEcho("  charge \n", "charge")).toBe(true);
    expect(isEcho("take  off", "take off")).toBe(true);
    expect(isEcho("第一行\n第二行", "第一行 第二行")).toBe(true);
  });

  it("不一样就不是：大小写、标点、字都算", () => {
    expect(isEcho("charge", "Charge")).toBe(false);
    expect(isEcho("charge", "charge.")).toBe(false);
    expect(isEcho("charge", "充电")).toBe(false);
    expect(isEcho("a b", "ab")).toBe(false); // 空格不能被吃掉
  });

  it("没有内容不算一样（空原文不该冒出提示）", () => {
    expect(isEcho("", "")).toBe(false);
    expect(isEcho("   ", " ")).toBe(false);
  });
});

describe("划词上下文：以选中的词为中心", () => {
  it("选中词在长段落后半部时，上下文里必须有它", () => {
    const paragraph = `${"filler ".repeat(200)}the budget was cut.`;
    const start = paragraph.indexOf("budget");
    const context = sliceAround(paragraph, start, "budget".length);
    expect(context).toContain("budget");
    expect(context.length).toBeLessThanOrEqual(2 * 200 + "budget".length);
    // 旧做法：取开头 400 字，里面没有这个词
    expect(paragraph.slice(0, 400)).not.toContain("budget");
  });

  it("靠近开头或结尾时不越界", () => {
    expect(sliceAround("short text", 0, 5)).toBe("short text");
    expect(sliceAround("short text", 6, 4)).toBe("short text");
  });
});

describe("流式生成时最后一块先按正文显示", () => {
  it("还在生成、最后一块没收尾：算开着", () => {
    expect(lastBlockIsOpen("标题\n\n正在写的一句", true)).toBe(true);
    expect(lastBlockIsOpen("正在写的一句", true)).toBe(true);
  });

  it("文本以空行结尾（这一块已收尾），或者不是流式：不算开着", () => {
    expect(lastBlockIsOpen("标题\n\n", true)).toBe(false);
    expect(lastBlockIsOpen("标题", false)).toBe(false);
  });
});

describe("标题栏的「N 处标记」数画出来的，不数模型给的条数", () => {
  it("问题在原文里找不到整词位置时不计入", () => {
    // 「go」只出现在 good / ago 里，整词匹配找不到；只有 has 画得出来
    expect(markedCount("A good idea long ago. He has a pen.", [issue("go"), issue("has")])).toBe(1);
  });

  it("多段共用「已标过」：同一条问题只算一处", () => {
    expect(markedCount("I has a pen.\n\nYou has a book.", [issue("has")])).toBe(1);
  });

  it("单行短原文会被渲染成小标题，仍然要能标注", () => {
    expect(markedCount("He go to the school every morning", [issue("He go")])).toBe(1);
  });

  it("列表逐项切分，去掉项目符号", () => {
    expect(markableSegments("- one item\n- another item\n\nPlain paragraph.")).toEqual([
      "one item",
      "another item",
      "Plain paragraph.",
    ]);
  });
});

describe("选中的文字用哪种语言念", () => {
  it("多半就是那一栏的语言", () => {
    expect(spokenLang("go home", "en")).toBe("en");
    expect(spokenLang("rentrer à la maison", "fr")).toBe("fr");
    expect(spokenLang("回家", "zh-Hant")).toBe("zh-Hant");
    expect(spokenLang("会議", "ja")).toBe("ja"); // 日语里也有只写汉字的词
    expect(spokenLang("домой", "ru")).toBe("ru");
    expect(spokenLang("2026", "ko")).toBe("ko");
  });

  it("夹在里面的另一种语言：中文、日语、俄语里的英文词按英文，英文、法语里以汉字为主的按中文", () => {
    for (const pane of ["zh", "zh-Hant", "ja", "ko", "ru", "ar"]) expect(spokenLang("iPhone 15 Pro", pane), pane).toBe("en");
    for (const pane of ["en", "fr", "ru"]) expect(spokenLang("红烧肉", pane), pane).toBe("zh");
    expect(spokenLang("AI 时代来了", "zh")).toBe("zh");
    expect(spokenLang("I like 红烧肉 very much.", "en")).toBe("en");
  });

  it("日语、韩语里的汉字不当成中文，不管在哪一栏；对不上那一栏、又认不出的文字不给读", () => {
    for (const pane of ["en", "fr", null]) {
      expect(spokenLang("会議は明日です", pane), String(pane)).toBe("ja");
      expect(spokenLang("東京タワー", pane), String(pane)).toBe("ja");
      expect(spokenLang("こんにちは", pane), String(pane)).toBe("ja");
      expect(spokenLang("あーーー", pane), String(pane)).toBe("ja"); // 长音符不算别的文字
      expect(spokenLang("안녕하세요", pane), String(pane)).toBe("ko");
      expect(spokenLang("Привет", pane), String(pane)).toBeNull();
    }
    expect(spokenLang("こんにちは", "zh")).toBe("ja");
    expect(spokenLang("会議は明日です", "ja")).toBe("ja");
    expect(spokenLang("Привет, iPhone", "ru")).toBe("ru");
    expect(spokenLang("I like すし very much.", "en")).toBe("en");
  });

  it("俄文、阿拉伯文这些为主、夹着个把汉字的不当成中文；汉字为主、引了一句外文的仍是中文", () => {
    for (const pane of ["en", "fr", null]) {
      for (const text of ["Здравствуйте 你", "مرحبا بالعالم 你", "Γειά σου κόσμε 你", "Здравствуйте あ", "Здравствуйте 한",
        "Я работаю в 北京大学", "Он учится в “北京大学”", "“Здравствуйте” 你", "“Зал” 你", "请把“Привет, как дела? Всё хорошо, спасибо большое”翻译成中文",
        "Он учится в “北京大学", "Он учится в \"北京大学\"", "«Зенит» играет в 北京大学", "Меня зовут 王小明", "Как перевести 是什么意思", "你好 Здравствуйте, я работаю в школе 谢谢",
        // 外文开头、后面才引一句的，引号紧挨着汉字也一样
        "Слово «привет» 中文意思", "Слово „привет“ 中文意思", "Слово ‹привет› 中文意思", "Слово （привет） 中文意思", "Я работаю в “МГУ”, 北京大学", "Он учится (здесь) 北京大学", "Как перевести“是什么意思”", "Как перевести\"是什么意思\"", "“Слово «привет» 中文意思”", "Я очень люблю l’Opéra 北京大学", "Я очень люблю ‘l’Opéra’ 北京大学", "Она сказала:“北京大学"]) {
        expect(spokenLang(text, pane), `${pane} ${text}`).toBeNull();
      }
      // 外文字母比汉字多，整句仍是中文：引了一句外文（各种引号，只选到半边的也算），或者不是外文开头
      for (const text of ["会议 Зал", "Зал 会议", "“Привет”是什么意思", "“Здравствуйте”是什么意思", "请把\"Доброе утро друзья\"翻译成中文", "（صباح الخير يا أصدقائي）是什么意思呢",
        "Здравствуйте”是什么意思", "请你翻译“Здравствуйте", "请翻译“Здравствуйте”", "“Здравствуйте”怎么读", "“Здравствуйте”的意思", "“Здравствуйте”是Hello的意思", "我们去Красная площадь玩",
        "他说“Спасибо”", "《Война и мир》好看", "我爱吃Пельмени", "我们去看Красная площадь", "他叫Александр", "他说：Спасибо", "我们去Красная площадь玩OK", "A：我们去Красная площадь玩",
        "“我们去Красная площадь玩”", "（我们去Красная площадь玩）", "他说：“我们去Красная площадь玩”",
        "Здравствуйте\"是什么意思", "Здравствуйте)是什么意思", "Здравствуйте’是什么意思", "请你翻译\"Здравствуйте",
        "«Здравствуйте»是什么意思", "„Здравствуйте“是什么意思", "请翻译«Доброе утро»",
        "“Здравствуйте”（表示问候）", "“Здравствуйте” (表示问候)", "Здравствуйте” (表示问候)", "'Здравствуйте'是什么意思", "‹Здравствуйте›是什么意思", "“Здравствуйте“是什么意思", "Привет :) друзья”是什么意思", "“«Здравствуйте»是什么意思”", "Здравствуйте\"是\"Hello\"的意思", "Здравствуйте!\"是什么意思", "Здравствуйте 12\"是什么意思", "Здравствуйте”Hello是什么意思", "'Сім'я і кар'єра'是什么意思"]) {
        expect(spokenLang(text, pane), `${pane} ${text}`).toBe("zh");
      }
      expect(spokenLang("「Здравствуйте」は挨拶です", pane), String(pane)).toBe("ja");
      // 几种别的文字各比各的，不加在一起
      for (const text of ["非常感谢 спасибо شكرا", "спасибо شكرا 非常感谢"]) expect(spokenLang(text, pane), `${pane} ${text}`).toBe("zh");
    }
    expect(spokenLang("Здравствуйте 你", "ru")).toBe("ru");
  });

  it("外文、引号、句末标点、汉字挨个组合：引文后面是中文的读中文，外文开头的不读", () => {
    const phrases = ["Здравствуйте, друзья", "Сім'я і кар'єра в місті", "пам’ять і свіжа м’ята", "Как дела́? Всё хорошо́", "مرحبا، كيف حالك اليوم", "สวัสดีครับ สบายดีไหม ขอบคุณมาก", "नमस्ते दुनिया आप कैसे हो शुक्रिया मित्र", "বাংলা ভাষা খুব সুন্দর এবং সহজ লাগে"]; // 都在 15 到 25 个字母之间：比汉字多，又不到 5 倍
    const wrong: string[] = [];
    const check = (text: string, want: string | null) => { if (spokenLang(text, null) !== want) wrong.push(text); };
    for (const phrase of phrases) for (const end of ["", ".", "…", "！", "؟", "।", ",", "2"]) {
      check(`${phrase}${end} 北京大学和清华`, null);
      for (const [open, close] of ["“”", "„“", "‘’", "«»", "‹›", "「」", "（）", "()", "[]", '""', "''"]) {
        for (const tail of ["是什么意思呢", "（表示问候的话）", "Hello是什么意思", "vs你好哪个更好", `vs${open}Hi${close}有什么区别吗`]) {
          check(`${open}${phrase}${end}${close}${tail}`, "zh");
          if (!tail.includes(open)) check(`${phrase}${end}${close}${tail}`, "zh"); // 只选到后半边
        }
        for (const gap of [" ", ":", "："]) {
          check(`${phrase}${end}${gap}${open}北京大学和清华${close}`, null);
          check(`${phrase}${end}${gap}${open}北京大学和清华`, null);
          check(`${phrase}${end}${gap}${open}мир${close} 北京大学和清华`, null);
        }
      }
    }
    expect(wrong.slice(0, 10)).toEqual([]);
  });

  it("很长的一串记号也不卡", () => {
    const start = performance.now();
    for (const text of ["〇".repeat(20000) + "я", "〇 × 〇 〇\n".repeat(5000) + "OK", ...["“", "„", "”", "\"", "'", "«", "(", ")", "[", "“ ", "\" "].map((mark) => mark.repeat(50000) + "привет 你好"),
      ...["“я", "\"я", "я' ", "(я)", "я“"].map((mark) => mark.repeat(20000) + "你".repeat(5000))]) spokenLang(text, "en");
    expect(performance.now() - start).toBeLessThan(1000);
  });

  it("只有标点、表情：没有字可念", () => {
    for (const text of ["…", "😀", "—— !!!", " "]) for (const pane of ["en", "zh", null]) expect(spokenLang(text, pane), text).toBeNull();
  });

  it("学习笔记里的、没认出语种的：看以哪种文字为主，别的文字不给读", () => {
    expect(spokenLang("put off", null)).toBe("en");
    expect(spokenLang("推迟，延期", null)).toBe("zh");
    expect(spokenLang("want 后面接动词要加 to。", null)).toBe("zh");
    expect(spokenLang("want open door→want to open the door语法", null)).toBe("en"); // 一整行改法
    expect(spokenLang("2026", null)).toBe("en");
    expect(spokenLang("বাংলা", null)).toBeNull();
  });
});

describe("划词浮层的位置（fixed 定位 + 界面缩放 CSS zoom）", () => {
  const viewport = { width: 960, height: 900 };

  it("不缩放：和原来的算法一样——贴着点击位置，右边放不下就左移，下边放不下就上移", () => {
    // 原来：left = min(x, innerWidth - 320)，top = min(y + 14, innerHeight - 200)
    for (const [x, y] of [
      [100, 100],
      [500, 300],
      [900, 300],
      [300, 850],
      [959, 899],
    ]) {
      expect(glossPosition({ x, y }, viewport, 1)).toEqual({
        left: Math.min(x, viewport.width - 320),
        top: Math.min(y + 14, viewport.height - 200),
      });
    }
  });

  it("放大 / 缩小：浮层落在点击的位置（写进去的长度会被 zoom 再乘一遍，所以先除掉）", () => {
    for (const scale of [0.7, 1.3, 1.6]) {
      const { left, top } = glossPosition({ x: 400, y: 300 }, viewport, scale);
      expect(left * scale).toBeCloseTo(400, 6); // 渲染出来的设备坐标 = 点击位置
      expect(top * scale).toBeCloseTo(314, 6);
    }
  });

  it("放大后靠右 / 靠下点词：浮层整个留在窗口里（实测 130% 时右缘曾到 1040，160% 时落到窗口外）", () => {
    for (const scale of [0.7, 1, 1.3, 1.6]) {
      for (const [x, y] of [
        [940, 450],
        [640, 880],
        [959, 899],
      ]) {
        const { left, top } = glossPosition({ x, y }, viewport, scale);
        const deviceLeft = left * scale;
        const deviceTop = top * scale;
        expect(deviceLeft, `scale=${scale} x=${x}`).toBeGreaterThanOrEqual(0);
        expect(deviceLeft + GLOSS_WIDTH * scale, `scale=${scale} x=${x}`).toBeLessThanOrEqual(viewport.width);
        expect(deviceTop, `scale=${scale} y=${y}`).toBeGreaterThanOrEqual(0);
        expect(deviceTop + 150 * scale, `scale=${scale} y=${y}`).toBeLessThanOrEqual(viewport.height);
      }
    }
  });

  it("窗口比浮层还窄：夹到 0，不会被推到屏幕左边之外", () => {
    const { left, top } = glossPosition({ x: 50, y: 50 }, { width: 200, height: 100 }, 1.6);
    expect(left).toBe(0);
    expect(top).toBe(0);
  });
});

describe("upsertGlossCache：并发划词按请求序号与展示语义写入", () => {
  it("乱序返回（新先旧后）保留较新答案与 recorded 状态", () => {
    const cache = new Map<string, GlossCacheEntry<string>>();
    const newer = upsertGlossCache(cache, "report\u0000ctx", "NEWER-SECOND", 3, true);
    newer.recorded = true;
    const stale = upsertGlossCache(cache, "report\u0000ctx", "OLDER-FIRST", 1, false);
    expect(stale.data).toBe("NEWER-SECOND");
    expect(stale.recorded).toBe(true);
    expect(cache.get("report\u0000ctx")).toEqual({ data: "NEWER-SECOND", recorded: true, seq: 3 });
  });

  it("正序返回（旧先被收起、新后展示）更新为较新答案；未展示的旧回复可被缓存", () => {
    const cache = new Map<string, GlossCacheEntry<string>>();
    const first = upsertGlossCache(cache, "review\u0000ctx", "OLDER-FIRST", 1, false);
    expect(first).toEqual({ data: "OLDER-FIRST", recorded: false, seq: 1 });
    const second = upsertGlossCache(cache, "review\u0000ctx", "NEWER-SECOND", 3, true);
    expect(second).toEqual({ data: "NEWER-SECOND", recorded: false, seq: 3 });
  });

  it("已计入排行的条目不会被已收起的迟到回复覆盖；仅在新增键达上限时淘汰", () => {
    const cache = new Map<string, GlossCacheEntry<string>>();
    const shown = upsertGlossCache(cache, "k1", "SHOWN", 1, true, 2);
    shown.recorded = true;
    const lateHidden = upsertGlossCache(cache, "k1", "HIDDEN", 2, false, 2);
    expect(lateHidden.data).toBe("SHOWN");
    expect(lateHidden.recorded).toBe(true);

    upsertGlossCache(cache, "k2", "TWO", 3, true, 2);
    // 更新已有键不触发清空
    upsertGlossCache(cache, "k2", "TWO-NEW", 4, true, 2);
    expect(cache.size).toBe(2);
    // 新增第 3 个键才清空再写入
    upsertGlossCache(cache, "k3", "THREE", 5, true, 2);
    expect(cache.size).toBe(1);
    expect(cache.get("k3")?.data).toBe("THREE");
  });
});
