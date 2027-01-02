import { describe, expect, it } from "vitest";
// 用 Vite 的 ?raw 读源码：不引入 DOM 测试库，也不装依赖
import appSource from "../../App.tsx?raw";
import longTextViewSource from "./LongTextView.tsx?raw";
import historyTextReviewSource from "../history/HistoryTextReview.tsx?raw";
import settingsViewSource from "../settings/SettingsView.tsx?raw";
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

  it("阅读视图拿到两端语言、sourceRev、草稿暂存、待取消/路由状态与原地重翻回调", () => {
    expect(lookupView).toContain("languages={longLang}");
    expect(lookupView).toContain("sourceRev={longSourceRev}");
    expect(lookupView).toContain("savedDraft={longDraft?.rev === longSourceRev ? longDraft : null}");
    expect(lookupView).toContain("inPlacePending={longInPlacePending}");
    expect(lookupView).toContain("routingPending={routingPending}");
    expect(lookupView).toContain("onDraftChange={setLongDraft}");
    expect(lookupView).toContain(
      "onTranslate={(next, expectedSourceRev, auto) => void runLong(next, { inPlace: true, expectedSourceRev, auto })}",
    );
  });

  it("窗口重新获焦时，焦点在原文编辑器里不抢回顶部输入框", () => {
    expect(lookupView).toContain("if (payload && shouldFocusTopInputOnWindowFocus(document.activeElement)) inputRef.current?.focus();");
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
    expect(longTextView).toContain("scrollSync.reset(); }, [fresh, source, scrollSync]);");
    expect(longTextView).toMatch(/const syncScroll = [^{]*\{[^}]*if \(busy\) return;/);
  });

  it("原文区始终可编辑：带 data-source-editor，接了 ⌘Enter / Ctrl+Enter 快捷重翻与防抖", () => {
    expect(longTextView).toContain("data-source-editor");
    expect(longTextView).toContain("isImmediateTranslateShortcut({");
    expect(longTextView).toContain("AUTO_TRANSLATE_DELAY_MS");
  });

  it("已收起或已过期的划词结果不计入学习排行，且缓存重开与卸载均按展示语义处理（LongTextView 与 HistoryTextReview 同守）", () => {
    const historyTextReview = flat(historyTextReviewSource);
    for (const src of [longTextView, historyTextReview]) {
      const guardAt = src.indexOf("if (my !== glossSeq.current) return;");
      const recordAt = src.indexOf(".recordGlossStudy(");
      const cacheHitAt = src.indexOf("if (cached) { recordGlossOnce(cached, term, context);");
      expect(guardAt).toBeGreaterThan(-1);
      expect(recordAt).toBeGreaterThan(-1);
      expect(cacheHitAt).toBeGreaterThan(-1);
      expect(src).toContain("upsertGlossCache(glossCache.current, cacheKey, data, my, my === glossSeq.current)");
      expect(src).toContain("useEffect( () => () => { glossSeq.current += 1; }, [], );");
    }
    expect(longTextView).toContain("glossSeq.current += 1; setGloss(null); scrollSync.reset();");
  });

  it("写完时认下右栏的位置：光标撤掉引起的回夹不带动左栏", () => {
    expect(longTextView).toContain("if (!busy && rightRef.current) scrollSync.hold(rightRef.current);");
  });

  it("学习笔记：要不要由 studyRequest 按 Rust 认的语言定；模型说不是英文就当没有；波浪线用同一份结果", () => {
    expect(longTextView).toContain("const request = studyRequest({ busy, text, source, error, incomplete, languages });");
    expect(longTextView).toContain('useStudyNotes(request, source, busy, sourceLang === "en")');
    expect(longTextView).toContain('found?.status === "done" && !found.notes.english && !found.notes.disputed ? null : found');
    expect(longTextView).toContain('study?.status === "done" ? study.notes.issues : NO_ISSUES');
    expect(longTextView).toContain("check={studyChecks}");
    // 展开还是收起只对这一篇有效：上一篇长文收起过，不能让下一段短句的错误也藏着
    expect(longTextView).toContain("toggled?.source === source ? toggled.open : source.length <= STUDY_OPEN_CHARS");
  });

  it("学习笔记出现、展开、收起、换了内容时认下两栏的位置：浏览器的回夹不带动另一栏", () => {
    expect(longTextView).toContain("if (leftRef.current && rightRef.current) scrollSync.hold(leftRef.current, rightRef.current); }, [busy, study, studyOpen, scrollSync]);");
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

describe("设置页换了模型，学习笔记作废", () => {
  const settings = flat(settingsViewSource);

  it("切换服务：作废；保存配置：只有正在用的、地址或模型真的变了才作废，来一趟设置不重新花钱", () => {
    expect(settings).toContain("await api.setActiveProvider(selected.id); forgetStudyNotes();");
    // 和「没保存」的提示用同一个比法：末尾多个斜杠、空格，存下来是一样的，不算换；并按实际落盘的 effectiveBaseUrl/effectiveModel 判断
    expect(settings).toContain(
      'if (selected.active && isUnsavedForm(selected, { baseUrl: effectiveBaseUrl, model: effectiveModel, key: "" })) forgetStudyNotes();',
    );
    expect(settings.match(/forgetStudyNotes\(\)/g)).toHaveLength(2);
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
    // 阅读视图：原文的在左栏底部，选中文字的在浮层里，其余（译文、学习笔记里的词）在右栏底部
    expect(longTextView).toContain("footer={problemId === sourceSpeakId && <SpeakProblem id={sourceSpeakId} />}");
    expect(longTextView).toContain("const rightProblem = problemId === sourceSpeakId || problemId === glossSpeakId ? null : problemId;");
    expect(longTextView).toMatch(/footer=\{ \(pinned \|\| rightProblem\) && \(/);
    expect(longTextView).toContain("{problemId === glossSpeakId && (");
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

  it("顶栏有「历史」和「排行」按钮，Esc 能从历史/排行退回查词，两页都能跳回查词", () => {
    expect(app).toContain('<Tab active={view === "history"} onClick={() => setView("history")}> 历史 </Tab>');
    expect(app).toContain('<Tab active={view === "rankings"} onClick={() => setView("rankings")}> 排行 </Tab>');
    expect(app).toContain('if (view === "settings" || view === "history" || view === "rankings") { setView("lookup"); return; }');
    expect(app).toContain("<HistoryView");
    expect(app).toContain("<RankingsView");
  });
});
