import { describe, expect, it } from "vitest";
// 用 Vite 的 ?raw 读源码：不引入 DOM 测试库，也不装依赖
import appSource from "../../App.tsx?raw";
import longTextViewSource from "./LongTextView.tsx?raw";
import lookupViewSource from "./LookupView.tsx?raw";
import senseCardSource from "./SenseCard.tsx?raw";
import speakButtonSource from "./SpeakButton.tsx?raw";
import voiceCard from "../settings/VoiceCard.tsx?raw";

/**
 * 接线钉子。
 *
 * LookupView / LongTextView 在 node 下渲染不出交互（没有 DOM，effect 不执行），逻辑已经抽成纯函数单测了
 * （`inputFlow.ts`、`reading.ts`、`languages.ts`、`store.ts`），但「组件有没有把它们接上」没人盯着：
 * 评审员往这些接线里打了 31 个变异，17 个存活（重试改回绕过路由、Esc 监听挂在冒泡阶段、打开选择器不清旧错误、语法检查写死英文……）。
 *
 * 这里只钉最容易悄悄坏掉的几处，写法有意宽松（折叠空白后按片段匹配）。它们是**接线**钉子，不是行为测试：
 * 行为由真实二进制和浏览器里的实测验证过（见 CHANGELOG）。改了接线、这里变红时，先确认新写法是对的，再改这里的片段。
 */
const flat = (source: string) => source.replace(/\s+/g, " ");
const lookupView = flat(lookupViewSource);
const longTextView = flat(longTextViewSource);
const app = flat(appSource);

describe("LookupView 的接线", () => {
  it("选择器的 Esc：用 pickerEscHandler，挂在 window 的**捕获阶段**（第三个参数 true），摘的时候也是；没展开时不挂", () => {
    expect(lookupView).toContain("pickerEscHandler({");
    expect(lookupView).toContain('window.addEventListener("keydown", onKey, true)');
    expect(lookupView).toContain('window.removeEventListener("keydown", onKey, true)');
    expect(lookupView).toContain("if (!pickerOpen) return;");
  });

  it("输入框提交走 submitInput（先收选择器、再问路由）", () => {
    expect(lookupView).toContain("submitInput(raw, inputActions)");
    // 回车与示例按钮都走 submit：示例按钮不绕路由
    expect(lookupView).toContain("void submit();");
    expect(lookupView).toContain("void submit(word);");
  });

  it("重试也走路由（失败之后换了目标语言再点要重新分流），但不碰输入框里用户后来打的草稿", () => {
    expect(lookupView).toContain("submitInput(value, { ...inputActions, clearInput: () => {} })");
    expect(lookupView).toContain("onRetry={() => void retry(query)}");
    expect(lookupView).not.toMatch(/onRetry=\{\(\) => void run\(/);
  });

  it("打开选择器时清掉上一回的失败提示", () => {
    expect(lookupView).toContain("if (!pickerOpen) clearError();");
  });

  it("选语言：存成功才收起（pickTarget），面板的 onChoose 接的就是它", () => {
    expect(lookupView).toContain("onChoose={(code) => void pickTarget(code, choose, { closePicker, focusInput })}");
  });

  it("阅读视图拿到两端语言", () => {
    expect(lookupView).toContain("languages={longLang}");
  });

  it("提交动作表：run 接 run、runLong 接 runLong（对调了，句子进查词卡、单词进阅读视图），提交时清输入框、收选择器", () => {
    expect(lookupView).toContain("run: (value: string) => void run(value),");
    expect(lookupView).toContain("runLong: (value: string) => void runLong(value),");
    expect(lookupView).toContain('clearInput: () => setText(""),');
    expect(lookupView).toMatch(/const inputActions = \{ routeInput,[^}]*\bclosePicker,\s*\};/);
  });

  it("回车：输入法组字时不拦（isComposing 与 WebKit 的 keyCode 229 都要查），Shift+Enter 换行", () => {
    expect(lookupView).toContain(
      'event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing && event.nativeEvent.keyCode !== 229',
    );
  });

  it("模型认出是整句、改走翻译时也腾出输入框", () => {
    expect(lookupView).toContain("if (longSource) setText((draft) => draftAfterTranslate(draft, longSource)); }, [longSource]);");
  });

  it("「按整句翻译」拿这次查的原文去翻译；提示知道目标语言是不是「自动」", () => {
    expect(lookupView).toContain("onTranslateWhole={() => void runLong(query)}");
    expect(lookupView).toContain("autoTarget={pref === AUTO}");
    expect(longTextView).toContain("auto={autoTarget}");
  });

  it("选择器按钮能开也能关", () => {
    expect(lookupView).toContain("setPickerOpen(!pickerOpen);");
  });
});

describe("LongTextView 的接线", () => {
  it("译文边出边长时不替用户滚动：没有自动跟到底；写到一半不同步两栏", () => {
    expect(longTextView).not.toMatch(/scrollIntoView|scrollTo\(|scrollBy\(/);
    // 组件自己只在「新开始一次翻译」时写滚动位置，而且只写 0
    expect(longTextView.match(/scrollTop = [^;]+;/g)).toEqual(["scrollTop = 0;", "scrollTop = 0;"]);
    expect(longTextView).toContain("const fresh = busy && !text;");
    expect(longTextView).toContain("if (!fresh) return;");
    expect(longTextView).toContain("}, [fresh, source]);");
    expect(longTextView).toMatch(/const syncScroll = [^{]*\{[^}]*if \(busy\) return;/);
  });

  it("写完时认下右栏的位置：光标撤掉引起的回夹不带动左栏", () => {
    expect(longTextView).toContain("if (!busy && rightRef.current) scrollSync.hold(rightRef.current);");
  });

  it("语法检查的语种来自 Rust 确认的原文语言，不写死", () => {
    expect(longTextView).toContain("const sourceLang = confirmedSourceCode(languages);");
    expect(longTextView).toMatch(/shouldCheckGrammar\(\{[^}]*\bsourceLang\b[^}]*\}\)/);
    expect(longTextView).not.toMatch(/sourceLang\s*[:=]\s*["']en["']/);
  });

  it("两栏标题标语种", () => {
    expect(longTextView).toContain("const titles = paneTitles(languages);");
    expect(longTextView).toContain("title={titles.source}");
    expect(longTextView).toContain("title={titles.target}");
  });

  it("译文和原文一样：写完、没出错、没中断才说", () => {
    expect(longTextView).toContain("!busy && !error && !incomplete && text && isEcho(source, text)");
    expect(longTextView).toContain("<EchoNotice");
  });

  it("译文和原文一样的说明知道原文语言是否已确认（确认了就不说「原文可能本来就是目标语言」）", () => {
    expect(longTextView).toContain("sourceKnown={sourceLang !== null && sourceLang !== languages?.target.code}");
  });
});

describe("朗读的接线", () => {
  it("译文按目标语言选声，没译完、没内容时不能点", () => {
    expect(longTextView).toMatch(
      /languages && \( <SpeakButton text=\{text\} lang=\{languages\.target\.code\}[^>]*disabled=\{!text \|\| busy\}/,
    );
  });

  it("内容换了或按钮没了就停；点喇叭不会连带展开义项", () => {
    expect(flat(speakButtonSource)).toContain("useEffect(() => () => stop(id), [stop, id, text]);");
    expect(flat(speakButtonSource)).toContain("event.stopPropagation();");
    expect(flat(speakButtonSource)).toContain("toggle(id, text, lang, explain);");
  });

  it("读着的时候冒出来的说明，不把正文往下推、不挪动「停止」：词卡和阅读视图钉在底部，设置里另起一行", () => {
    expect(longTextView).toMatch(/caption="朗读" disabled=\{!text \|\| busy\} speakId=\{speakId\}/);
    expect(longTextView).toMatch(/footer=\{ text && \(notices \|\| speakProblem\) \?/);
    expect(speakButtonSource).not.toContain("<SpeakProblem");
    // 词卡：在滚动区外面、页脚上面
    expect(lookupView).toMatch(/<\/div> \{\/\*[^*]*\*\/\} \{!longSource && speechProblem && \( <p role="alert" className="shrink-0 [^>]*> \{speechProblem\} <\/p> \)\} \{meta && \( <footer/);
    expect(flat(voiceCard)).toMatch(/speakId=\{speakId\} explain \/> <\/div>/);
  });

  it("窗口藏起来就停", () => {
    expect(app).toContain("if (document.hidden) useSpeech.getState().stop();");
    expect(app).toContain('document.addEventListener("visibilitychange", onHide);');
  });

  it("词条按文字本身选声：没译成的卡片上词是中文、lang 可能写着 en", () => {
    expect(flat(senseCardSource)).toContain("<SpeakButton text={entry.word} lang={detectLang(entry.word)}");
  });
});

describe("App", () => {
  it("debug 构建的 SENSE_DEV_LOOKUP 走和回车同一条路由", () => {
    expect(app).toContain("const route = await routeInput(input);");
    expect(app).toMatch(/route === "long"\) void runLong\(input\);\s*else if \(route === "word"\) void run\(input\);/);
  });
});
