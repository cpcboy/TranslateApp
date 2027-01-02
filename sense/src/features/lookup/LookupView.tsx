import { useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { AUTO, useTarget } from "../../lib/languages";
import { parseCorrection, type Correction } from "../../lib/correction";
import { buildPreview } from "../../lib/schema";
import { dropRoute, routeInput, useLookup } from "../../lib/store";
import type { WordEntry } from "../../lib/schema";
import { useSpeech } from "../../lib/speech";
import { previewForDisplay, translatedFrom, untranslatedNotice } from "../../lib/translated";
import { UiScaleContext } from "../../lib/uiScaleContext";
import { cn } from "../../lib/cn";
import { ErrorState } from "./ErrorState";
import { cancelInput, draftAfterTranslate, pickerEscHandler, pickTarget, submitInput } from "./inputFlow";
import { LongTextView } from "./LongTextView";
import { SenseCard } from "./SenseCard";
import { Skeleton } from "./Skeleton";
import { shouldFocusTopInputOnWindowFocus } from "./sourceEdit";
import { TargetButton, TargetPanel } from "./TargetPicker";

const EXAMPLES = ["charge", "落实", "run", "交代"];

export function LookupView({ onOpenSettings }: { onOpenSettings: () => void }) {
  const {
    status,
    query,
    entry,
    partial,
    warnings,
    untranslated,
    correction,
    error,
    meta,
    longSource,
    longSourceRev,
    longDraft,
    longInPlacePending,
    routingPending,
    longText,
    longBusy,
    longTruncated,
    longIncomplete,
    longLang,
    setLongDraft,
    run,
    runLong,
    cancelLong,
    reset,
  } = useLookup();
  const [text, setText] = useState("");
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const readerScrollRef = useRef<HTMLDivElement>(null);
  const scale = useContext(UiScaleContext);
  const topInputMaxHeight = longSource ? 88 : 200;
  const { pref, languages, error: targetError, load: loadTargets, choose, clearError } = useTarget();
  const [pickerOpen, setPickerOpen] = useState(false);
  const closePicker = () => setPickerOpen(false);
  const focusInput = () => inputRef.current?.focus();

  // 能选哪些语言、现在选了哪个：Rust 持有（截屏翻译也用它），进来时取一次
  useEffect(() => {
    void loadTargets();
  }, [loadTargets]);

  // 选择器展开时 Esc 先把它收起来（逻辑在 inputFlow.ts，有单测）
  useEffect(() => {
    if (!pickerOpen) return;
    const onKey = pickerEscHandler({ closePicker: () => setPickerOpen(false), focusInput: () => inputRef.current?.focus() });
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [pickerOpen]);

  // 窗口一显示就聚焦输入框：用户按完快捷键应该能直接打字。
  useEffect(() => {
    inputRef.current?.focus();
  }, []);

  // 模型认出是整句、改走翻译时，原文也进了左栏：输入框同样腾出来，不然下一次粘贴会接在它后面
  useEffect(() => {
    if (longSource) setText((draft) => draftAfterTranslate(draft, longSource));
  }, [longSource]);

  // 输入框跟着内容长高：粘贴长文时不能只露出一行；阅读视图打开时收紧上限，避免小窗口放大后挤掉原文正文的可见高度
  useEffect(() => {
    const node = inputRef.current;
    if (!node) return;
    node.style.height = "auto";
    node.style.height = `${Math.min(node.scrollHeight, topInputMaxHeight)}px`;
  }, [text, topInputMaxHeight]);

  // 最小窗口放大后外层可能已滚动；重新聚焦或继续在原文编辑器里输入时，确保左栏正文顶部回到可视区
  const ensureSourceVisible = useCallback(
    (target: EventTarget | null) => {
      const scroller = readerScrollRef.current;
      if (!scroller || scroller.scrollTop <= 0) return;
      if (!(target instanceof HTMLElement) || !target.hasAttribute("data-source-editor")) return;
      const body = target.parentElement?.parentElement;
      if (!body) return;
      const scrollerRect = scroller.getBoundingClientRect();
      const bodyRect = body.getBoundingClientRect();
      if (bodyRect.top < scrollerRect.top) {
        const delta = Math.ceil((scrollerRect.top - bodyRect.top) / (scale || 1));
        scroller.scrollTop = Math.max(0, scroller.scrollTop - delta);
      }
    },
    [scale],
  );

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    void getCurrentWindow()
      .onFocusChanged(({ payload }) => {
        if (payload && shouldFocusTopInputOnWindowFocus(document.activeElement)) inputRef.current?.focus();
      })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {
        /* 拿不到窗口事件不影响输入 */
      });
    return () => unlisten?.();
  }, []);

  const preview = useMemo(
    () => previewForDisplay(query, partial && !entry ? buildPreview(partial, query) : null),
    [partial, entry, query],
  );

  // 查词卡还是普通翻译：一句话以上走翻译（查词那套 JSON 契约放不下句子和文章），
  // 别的语言、或者手选了别的目标语言，一个词也走翻译（规则见 route.ts 与 lang.rs；流程在 inputFlow.ts，有单测）
  const inputActions = {
    routeInput,
    run: (value: string) => void run(value),
    runLong: (value: string) => void runLong(value),
    clearInput: () => setText(""),
    closePicker,
  };
  const submit = (raw: string = text) => submitInput(raw, inputActions);
  // 重试不碰输入框里的新草稿：失败之后用户可能已经在里面打了别的内容，不能替他清掉
  const retry = (value: string) => submitInput(value, { ...inputActions, clearInput: () => {} });

  const busy = status === "loading" || status === "streaming";
  const cancellable = text.length > 0 || (busy && !longSource);
  const speechProblem = useSpeech((state) => state.problem?.message);

  return (
    <div className="flex h-full min-h-0 flex-col gap-2.5">
      <div className="flex items-center gap-3 rounded-xl border border-line-strong bg-black/25 px-5 py-4">
        <span className="font-mono text-[16px] text-acc">›</span>
        <div className="relative min-w-0 flex-1">
          <textarea
            ref={inputRef}
            value={text}
            rows={1}
            aria-label="查一个词，或粘贴任意语言的文字"
            onChange={(event) => setText(event.currentTarget.value)}
            onKeyDown={(event) => {
              // Enter 翻译，Shift+Enter 换行；输入法组字时不拦。
              // WebKit 里组字结束的那一下 isComposing 已经是 false，keyCode 仍是 229（App.tsx 的 Esc 同理）
              if (
                event.key === "Enter" &&
                !event.shiftKey &&
                !event.nativeEvent.isComposing &&
                event.nativeEvent.keyCode !== 229
              ) {
                event.preventDefault();
                void submit();
              }
            }}
            className={cn(
              longSource ? "max-h-[88px]" : "max-h-[200px]",
              "w-full resize-none overflow-y-auto bg-transparent text-[18px] leading-[1.6] text-paper focus:outline-none",
            )}
          />
          {/* 自绘占位符：WKWebView 里 input 的 placeholder 渲染不出中文 */}
          {text.length === 0 && (
            <span aria-hidden="true" className="pointer-events-none absolute inset-y-0 left-0 flex items-center text-[18px] text-subtle">
              查一个词，或粘贴任意语言的文字
            </span>
          )}
        </div>
        {busy && <span className="font-mono text-[13.5px] text-muted">查询中</span>}
        {languages.length > 0 && (
          <TargetButton
            pref={pref}
            languages={languages}
            open={pickerOpen}
            onClick={() => {
              if (!pickerOpen) clearError(); // 上一回存失败的提示说的是上一回的事
              setPickerOpen(!pickerOpen);
            }}
          />
        )}
        {cancellable && (
          <button
            type="button"
            title={longSource ? "清空输入框" : "清空输入框，回到首页"}
            onMouseDown={(event) => event.preventDefault()} // 不抢焦点：点完接着打字
            onClick={() =>
              cancelInput(longSource !== null, { dropSubmit: dropRoute, reset, clearInput: () => setText(""), closePicker, focusInput })
            }
            className="shrink-0 whitespace-nowrap rounded-md border border-line px-2.5 py-1 text-[13.5px] text-muted hover:border-line-strong hover:text-paper"
          >
            取消
          </button>
        )}
        <kbd className="rounded border border-line px-2 py-1 font-mono text-[13.5px] text-muted">↵</kbd>
      </div>

      {pickerOpen && languages.length > 0 && (
        <TargetPanel
          pref={pref}
          languages={languages}
          error={targetError}
          onChoose={(code) => void pickTarget(code, choose, { closePicker, focusInput })}
        />
      )}

      <div
        ref={readerScrollRef}
        onFocusCapture={(event) => ensureSourceVisible(event.target)}
        onInputCapture={(event) => ensureSourceVisible(event.target)}
        className="min-h-0 flex-1 overflow-y-auto pr-0.5"
      >
        {longSource ? (
          <LongTextView
            source={longSource}
            sourceRev={longSourceRev}
            savedDraft={longDraft?.rev === longSourceRev ? longDraft : null}
            inPlacePending={longInPlacePending}
            routingPending={routingPending}
            onDraftChange={setLongDraft}
            text={longText}
            busy={longBusy}
            truncated={longTruncated}
            incomplete={longIncomplete}
            error={error ? error.message : null}
            languages={longLang}
            autoTarget={pref === AUTO}
            onStop={() => void cancelLong()}
            onRetry={() => void runLong(longSource)}
            onTranslate={(next, expectedSourceRev, auto) => void runLong(next, { inPlace: true, expectedSourceRev, auto })}
            onBack={() => reset()}
          />
        ) : error ? (
          <ErrorState
            error={error}
            onRetry={() => void retry(query)} // 重试也走路由：失败之后换了目标语言再点，要重新分流
            onOpenSettings={onOpenSettings}
          />
        ) : entry || preview ? (
          <ResultCard
            query={query}
            entry={entry}
            preview={preview}
            warnings={warnings}
            untranslated={untranslated}
            // 改正写在词条前面，义项还没到齐时就已经有了：预览阶段就说，免得最后才把卡片往下推
            correction={entry ? correction : parseCorrection(query, partial)}
            onTranslateWhole={() => void runLong(query)}
          />
        ) : busy ? (
          // 还没有能画的卡（正在连接、第一个义项还没到、中文输入的预览被挡住）：骨架屏。
          // 以前只在 loading 时画骨架，streaming 却没有预览时会闪一下首页
          <Skeleton />
        ) : (
          <Empty onPick={(word) => { setText(word); void submit(word); }} />
        )}
      </div>

      {/* 词卡朗读的说明放在滚动区外面：读着的时候冒出来，不能把义项往下推。
          阅读视图有自己的位置；它和设置页的说明不会留到这里：按钮消失时会清掉自己的（SpeakButton 的 stop(id)） */}
      {!longSource && speechProblem && (
        <p role="alert" className="shrink-0 px-1 text-[13px] leading-relaxed text-[#f0b45e]">
          {speechProblem}
        </p>
      )}

      {meta && (
        <footer className="mt-1 flex shrink-0 items-center justify-between border-t border-line pt-3 font-mono text-[13.5px] text-subtle">
          <span>
            {meta.source === "cache"
              ? "本地缓存 · 0 ms"
              : `首义项 ${formatMs(meta.firstSenseMs)} · 总计 ${formatMs(meta.totalMs)}`}
          </span>
          <span className={cn(meta.source === "cache" && "text-[#8fb07a]")}>
            {meta.source === "cache" ? "缓存命中 · 0 请求" : "网络"} · {meta.model}
          </span>
        </footer>
      )}
    </div>
  );
}

/** 流式预览出现在最终卡片同一个位置，过渡时 SenseCard 必须是同一个实例——否则用户已经点开的义项会合上 */
const PREVIEW_WARNINGS = ["还在加载，先显示已经完整的义项"];

/**
 * 查词结果卡。没有 hook，纯按入参出树：预览与最终结果两种状态得到的树形（Fragment → [横幅位, SenseCard]）一致，
 * React 才会复用同一个 SenseCard；单测盯着这一点（LookupView.test.tsx）。
 */
export function ResultCard({
  query,
  entry,
  preview,
  warnings,
  untranslated,
  correction = null,
  onTranslateWhole,
}: {
  query: string;
  entry: WordEntry | null;
  preview: WordEntry | null;
  warnings: string[];
  untranslated: boolean;
  /** 英文输入写错了：改正后的写法和原因 */
  correction?: Correction | null;
  onTranslateWhole?: () => void;
}) {
  const card = entry ?? preview;
  if (!card) return null;
  const from = translatedFrom(query, card);
  // 三个字以上才可能是一句话；还在加载时不给，免得刚要出结果就被点掉
  const maybeSentence = entry !== null && from !== null && [...from].length >= 3;
  return (
    <>
      {/* 卡片上方只有一个横幅位（树形要稳定）。两种情况不会同时有：一种是中文输入，一种是英文输入 */}
      {entry && untranslated ? (
        // 中文输入没能译成英文：这张卡不是译好的结果，不能让人当成译好的，所以说在卡片上方
        <p
          role="status"
          className="mb-2.5 rounded-lg border border-[rgba(209,163,93,0.45)] bg-[rgba(240,180,94,0.08)] px-4 py-3 text-[14.5px] leading-relaxed text-[#f0b45e]"
        >
          {untranslatedNotice(query)}
        </p>
      ) : correction ? (
        <CorrectionNotice query={query} correction={correction} />
      ) : null}
      <SenseCard
        entry={card}
        warnings={entry ? warnings : PREVIEW_WARNINGS}
        from={from}
        onTranslateWhole={maybeSentence ? onTranslateWhole : undefined}
      />
    </>
  );
}

/** 查的英文写错了：错的划掉、对的加粗，再说为什么；下面的卡片解析的是改正后的写法 */
export function CorrectionNotice({ query, correction }: { query: string; correction: Correction }) {
  return (
    <div role="status" className="mb-2.5 rounded-lg border border-[rgba(255,107,74,0.4)] bg-[rgba(255,82,48,0.07)] px-4 py-3">
      <p className="text-[16px] leading-relaxed">
        <span className="mr-2.5 text-[13.5px] text-subtle">写法有误</span>
        <del className="text-[#f6b09b] decoration-[#ff6b4a]">{query.trim()}</del>
        <span aria-hidden="true" className="px-2 font-mono text-subtle">
          →
        </span>
        <span className="sr-only">应为</span>
        <ins className="font-semibold text-[#a9cf92] no-underline">{correction.corrected}</ins>
      </p>
      {correction.explanation && (
        <p className="mt-1 text-[14.5px] leading-relaxed text-muted">{correction.explanation}</p>
      )}
    </div>
  );
}

function Empty({ onPick }: { onPick: (word: string) => void }) {
  return (
    <div className="flex min-h-full flex-col items-center justify-center px-6 text-center">
      <p className="text-[19px] text-[#e6e1d8]">查一个词，给它一张完整的义项卡。</p>
      <p className="mt-3 text-[16px] leading-relaxed text-muted">
        音标、按常用度排序的义项、每个义项的例句和场景。
        <br />
        输入中文，会先译成英文，再解析那个英文词。
        <br />
        查过的词会存本地，第二次不再走网络。
      </p>
      <p className="mt-3 text-[16px] leading-relaxed text-muted">
        粘贴句子、长文或其它语言的文字，会自动识别原文语言再翻译：
        <br />
        默认译成中文，原文是中文则译成英文；输入框右边可以改成别的语言。
        <br />
        英文写错的地方会标出来、讲清为什么，再列出重点词汇和近义词。
      </p>
      <div className="mt-5 flex flex-wrap justify-center gap-2">
        {EXAMPLES.map((word) => (
          <button
            key={word}
            type="button"
            onClick={() => onPick(word)}
            className="rounded-full border border-line px-4 py-2.5 font-mono text-[15px] text-muted hover:border-line-strong hover:text-paper"
          >
            {word}
          </button>
        ))}
      </div>
    </div>
  );
}

function formatMs(ms: number | null | undefined): string {
  if (!ms) return "—";
  return ms >= 1000 ? `${(ms / 1000).toFixed(2)}s` : `${Math.round(ms)}ms`;
}
