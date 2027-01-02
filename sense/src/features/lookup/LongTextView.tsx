import { useCallback, useContext, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { api, type LanguagePair, type WordGloss } from "../../lib/ipc";
import { confirmedSourceCode, paneTitles } from "../../lib/languages";
import type { LongDraft } from "../../lib/store";
import type { StudyIssue } from "../../lib/studyNotes";
import { UiScaleContext } from "../../lib/uiScaleContext";
import {
  glossPosition,
  isEcho,
  lastBlockIsOpen,
  LOOKUP_MAX_CHARS,
  sliceAround,
  splitMarked,
  spokenLang,
  STUDY_OPEN_CHARS,
  studyRequest,
  upsertGlossCache,
  type GlossCacheEntry,
} from "./reading";
import { createScrollSync } from "./scrollSync";
import {
  AUTO_TRANSLATE_DELAY_MS,
  isImmediateTranslateShortcut,
  issuesStillRelevant,
  mirrorSelectionRect,
  readTextareaSelection,
  shouldAutoTranslate,
} from "./sourceEdit";
import { SpeakButton, SpeakProblem, useSpeakProblemId } from "./SpeakButton";
import { StudyPanel } from "./StudyPanel";
import { useStudyNotes } from "./useStudyNotes";

/** 复制到剪贴板：优先 Clipboard API，不行就退回 textarea + execCommand。 */
async function copyText(value: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(value);
    return true;
  } catch {
    try {
      const area = document.createElement("textarea");
      area.value = value;
      area.style.position = "fixed";
      area.style.opacity = "0";
      document.body.appendChild(area);
      area.select();
      const ok = document.execCommand("copy");
      document.body.removeChild(area);
      return ok;
    } catch {
      return false;
    }
  }
}

/**
 * 选区所在段落里、以选中词为中心的上下文。
 * 有语法标注时一个段落会被切成好几个文本节点，所以取最近的块级元素，再用 Range 算出准确偏移。
 */
function selectionContext(selection: Selection | null): string {
  if (!selection || selection.rangeCount === 0) return "";
  const range = selection.getRangeAt(0);
  const container = range.startContainer;
  // 起点落在元素节点上（比如从段落之间的空隙开始拖）时，startOffset 是子节点序号，不是字符偏移，
  // 拿它去切文本会取到文档开头。这种情况没有可靠的上下文，只给选中的内容本身
  if (container.nodeType === Node.ELEMENT_NODE && !(container as Element).closest("p, li, h3")) {
    return range.toString().trim();
  }
  const element = container.nodeType === Node.ELEMENT_NODE ? (container as Element) : container.parentElement;
  const block = element?.closest("p, li, h3");
  if (!block) return sliceAround(container.textContent ?? "", range.startOffset, range.toString().length);

  const before = document.createRange();
  before.selectNodeContents(block);
  before.setEnd(range.startContainer, range.startOffset);
  return sliceAround(block.textContent ?? "", before.toString().length, range.toString().length);
}

/** 一块能选、能读的正文：`box` 是滚动的那一层，`body` 是里面的文字 */
type Block = { place: "source" | "target" | "notes"; box: Element; body: Element };

/** 选区的两头，用来比较选区变没变 */
const selectionEnds = () => {
  const selection = window.getSelection();
  return [selection?.anchorNode, selection?.anchorOffset, selection?.focusNode, selection?.focusOffset];
};

/**
 * 拖到一栏外面才松手，浏览器会一路选进另一栏，连按钮上的字都带上。收回到开始的那一栏：
 * 停在这一栏里离松手处（`point`）最近的地方；不知道松手处、或者那里没有字，就到这一栏的头或尾。
 */
function keepSelectionIn({ box, body }: Block, selection: Selection, point: { x: number; y: number } | null): void {
  const { anchorNode, anchorOffset, focusNode } = selection;
  if (!anchorNode || !focusNode || body.contains(focusNode)) return;
  if (point) {
    const [seen, text] = [box.getBoundingClientRect(), body.getBoundingClientRect()];
    const x = Math.max(text.left + 1, Math.min(point.x, text.right - 1));
    const y = Math.max(seen.top, text.top) + 1;
    const near = document.caretRangeFromPoint?.(x, Math.max(y, Math.min(point.y, Math.min(seen.bottom, text.bottom) - 1)));
    if (near && body.contains(near.startContainer)) {
      selection.setBaseAndExtent(anchorNode, anchorOffset, near.startContainer, near.startOffset);
      return;
    }
  }
  const forward = Boolean(anchorNode.compareDocumentPosition(focusNode) & Node.DOCUMENT_POSITION_FOLLOWING);
  selection.setBaseAndExtent(anchorNode, anchorOffset, body, forward ? body.childNodes.length : 0);
}

const NO_ISSUES: StudyIssue[] = [];

/** 选中文字后弹出的浮层：能朗读；`lookup` 为真时还查它的意思 */
type GlossState = {
  text: string;
  /** 用哪种语言念；null 是不知道，不给朗读 */
  lang: string | null;
  lookup: boolean;
  data: WordGloss | null;
  error: string | null;
  x: number;
  y: number;
} | null;

export function LongTextView({
  source,
  sourceRev = 0,
  savedDraft = null,
  inPlacePending = false,
  routingPending = false,
  onDraftChange,
  text,
  busy,
  truncated,
  incomplete,
  error,
  languages,
  autoTarget,
  onStop,
  onRetry,
  onTranslate,
  onBack,
}: {
  source: string;
  /** 外部提交/切换新原文时递增；左栏原地编辑重新翻译时不变 */
  sourceRev?: number;
  /** 切换标签页后恢复的未发送草稿（与 `sourceRev` 匹配时生效） */
  savedDraft?: LongDraft | null;
  /** 是否有原地重翻正在等待上一条 cancelTranslate 完成 */
  inPlacePending?: boolean;
  /** 顶部输入框短文本是否正在等待路由判定（期间挂起旧防抖） */
  routingPending?: boolean;
  onDraftChange?: (draft: LongDraft | null) => void;
  text: string;
  busy: boolean;
  truncated: boolean;
  /** 没有正常写完的原因（被停止、内容策略、没收到结束标记……）；完整时为 null */
  incomplete: string | null;
  error: string | null;
  /** 原文语言与目标语言（Rust 翻译一开始就发来）；还没到为 null */
  languages: LanguagePair | null;
  /** 目标语言现在就是「自动」：提示里不能再叫人改回「自动」 */
  autoTarget: boolean;
  onStop: () => void;
  onRetry: () => void;
  /** 左栏原文编辑后触发重新翻译（带发起时的文档版本与是否由防抖自动发起） */
  onTranslate?: (text: string, expectedSourceRev: number, auto?: boolean) => void;
  onBack: () => void;
}) {
  const initialDraft = savedDraft && savedDraft.rev === sourceRev ? savedDraft : null;
  const [draft, setDraft] = useState(initialDraft ? initialDraft.text : source);
  const [copied, setCopied] = useState<"source" | "target" | null>(null);
  const [gloss, setGloss] = useState<GlossState>(null);
  // 界面缩放倍数：划词浮层是 fixed 定位，要靠它把视口坐标换算回 zoom 里的长度
  const scale = useContext(UiScaleContext);

  const sourceRef = useRef<HTMLTextAreaElement>(null);
  const mirrorRef = useRef<HTMLDivElement>(null);
  const draftRef = useRef(draft);
  const latestSourceRef = useRef(source);
  const inPlacePendingRef = useRef(inPlacePending);
  const routingPendingRef = useRef(routingPending);
  const savedDraftRef = useRef(savedDraft);
  const triggerTranslateRef = useRef<(raw?: string, rev?: number, auto?: boolean) => void>(() => {});
  const composingRef = useRef(false);
  const autoPausedRef = useRef(Boolean(initialDraft && !initialDraft.pending));
  const debounceTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const localSubmitsRef = useRef<string[]>([]);
  const lastSyncedSourceRef = useRef(source);
  const lastEffectSourceRef = useRef(source);
  const lastSourceRevRef = useRef(sourceRev);
  const skipLeftScrollResetRef = useRef(false);

  draftRef.current = draft;
  latestSourceRef.current = source;
  inPlacePendingRef.current = inPlacePending;
  routingPendingRef.current = routingPending;
  savedDraftRef.current = savedDraft;

  const clearDebounce = useCallback(() => {
    if (debounceTimerRef.current !== null) {
      clearTimeout(debounceTimerRef.current);
      debounceTimerRef.current = null;
    }
  }, []);

  const syncStoreDraft = useCallback(
    (next: string, pending: boolean) => {
      if (!onDraftChange) return;
      // 若仍有挂起的原地提交（含跨标签页返回后 store 仍在等待 cancelTranslate 的情形），
      // 即使文本撤回到旧原文 A 也不能清掉草稿，否则迟到的 B 回显会覆盖 A
      const hasPendingSubmit = inPlacePendingRef.current || localSubmitsRef.current.length > 0;
      if (next === latestSourceRef.current && !hasPendingSubmit) {
        onDraftChange(null);
      } else {
        onDraftChange({
          rev: lastSourceRevRef.current,
          text: next,
          pending:
            !autoPausedRef.current &&
            !composingRef.current &&
            (pending || (hasPendingSubmit && next.trim().length > 0)),
        });
      }
    },
    [onDraftChange],
  );

  // 区分「外部换篇」与「左栏原地编辑提交后的回显」：
  // 外部换篇时覆盖草稿并重置左栏滚动；原地回显时不冲掉用户继续敲的新字、也不把左栏拉回顶部
  if (sourceRev !== lastSourceRevRef.current) {
    lastSourceRevRef.current = sourceRev;
    lastSyncedSourceRef.current = source;
    localSubmitsRef.current = [];
    skipLeftScrollResetRef.current = false;
    autoPausedRef.current = false;
    if (debounceTimerRef.current !== null) {
      clearTimeout(debounceTimerRef.current);
      debounceTimerRef.current = null;
    }
    if (draft !== source) {
      draftRef.current = source;
      setDraft(source);
    }
  } else if (source !== lastSyncedSourceRef.current) {
    const hit = localSubmitsRef.current.indexOf(source);
    // 同一 sourceRev 下的外部换篇一定会递增 sourceRev 并清空 savedDraft；
    // 若切页重挂载后 localSubmitsRef 已清空但 savedDraft 仍在，同样视为原地回显，避免冲掉更新的 B2 草稿
    if (hit >= 0 || (savedDraft !== null && savedDraft.rev === sourceRev)) {
      if (hit >= 0) localSubmitsRef.current.splice(0, hit + 1);
      lastSyncedSourceRef.current = source;
      skipLeftScrollResetRef.current = true;
    } else {
      lastSyncedSourceRef.current = source;
      localSubmitsRef.current = [];
      skipLeftScrollResetRef.current = draft === source;
      autoPausedRef.current = false;
      if (debounceTimerRef.current !== null) {
        clearTimeout(debounceTimerRef.current);
        debounceTimerRef.current = null;
      }
      if (draft !== source) {
        draftRef.current = source;
        setDraft(source);
      }
    }
  }

  useEffect(() => clearDebounce, [clearDebounce]);

  // 学习笔记放在译文之后（先出译文，笔记后到）：要不要、拿哪一段去要，规则见 studyRequest
  const request = studyRequest({ busy, text, source, error, incomplete, languages });
  const sourceLang = confirmedSourceCode(languages);
  const { study: found, check: studyChecks, retry: retryStudy } = useStudyNotes(request, source, busy, sourceLang === "en");
  // 模型说这段不是英文：当没有这回事。Rust 确认是英文的除外，那得说一声没检查
  const study = found?.status === "done" && !found.notes.english && !found.notes.disputed ? null : found;
  const issues = study?.status === "done" ? study.notes.issues : NO_ISSUES;
  // 短的直接展开，长文先收成一行；用户点过之后听他的，换了一篇再按长短来
  const [toggled, setToggled] = useState<{ source: string; open: boolean } | null>(null);
  const studyOpen = toggled?.source === source ? toggled.open : source.length <= STUDY_OPEN_CHARS;

  const dirty = shouldAutoTranslate(draft, source);
  const hasDraft = draft.trim().length > 0;
  // 正在编辑时，只保留还对得上的未改错误；全选换了无关文字就立刻清掉旧波浪线
  const visibleIssues = useMemo(() => issuesStillRelevant(source, draft, issues), [source, draft, issues]);
  const markedPieces = useMemo(
    () => (visibleIssues.length > 0 ? splitMarked(draft, visibleIssues) : [draft]),
    [draft, visibleIssues],
  );
  // 真正画出来的标记数，不是模型给的问题条数
  const marks = useMemo(
    () => markedPieces.reduce((count, piece) => count + (typeof piece === "string" ? 0 : 1), 0),
    [markedPieces],
  );
  const titles = paneTitles(languages);

  const leftRef = useRef<HTMLDivElement>(null);
  const rightRef = useRef<HTMLDivElement>(null);
  // 两栏按比例同步滚动；写对方 scrollTop 引出的回响事件怎么挡住的，见 scrollSync.ts
  const [scrollSync] = useState(() => createScrollSync());

  // 划词请求的序号：连续选词时，先发的请求后返回，不能盖掉后选的那个词的浮层
  const glossSeq = useRef(0);
  // 同一个词 + 同一段上下文，再选一次直接用上次的答案，不再花一次请求；recorded 标记是否已因展示而计入排行，seq 防止并发旧回复覆盖新答案
  const glossCache = useRef(new Map<string, GlossCacheEntry<WordGloss>>());
  useEffect(
    () => () => {
      glossSeq.current += 1;
    },
    [],
  );

  // 两栏的滚动位置只归用户：译文边出边长、写完、中断，都不许替他滚（以前右栏自动跟到底，还带着左栏一起跑，没法读）。
  // 唯一的例外是新开始一次翻译（译文还是空的）：两栏回到开头，不留着上一篇的位置（左栏原地编辑时不拉回顶部）
  const fresh = busy && !text;
  useLayoutEffect(() => {
    if (!fresh) return;
    const preserveLeftScroll = skipLeftScrollResetRef.current;
    skipLeftScrollResetRef.current = false;
    if (!preserveLeftScroll && leftRef.current) leftRef.current.scrollTop = 0;
    if (rightRef.current) rightRef.current.scrollTop = 0;
    // 换了一篇：上一篇的浮层收起来，它正在读的和还在路上的释义也跟着停
    glossSeq.current += 1;
    setGloss(null);
    scrollSync.reset();
  }, [fresh, source, scrollSync]);

  const dismissGloss = useCallback(() => {
    glossSeq.current += 1;
    setGloss(null);
  }, []);

  const triggerTranslate = useCallback(
    (raw?: string, expectedRev?: number, auto = false) => {
      if (composingRef.current) return;
      clearDebounce();
      const rev = expectedRev ?? lastSourceRevRef.current;
      if (rev !== lastSourceRevRef.current) return;
      if (auto && routingPendingRef.current) return;
      const trimmed = (raw ?? draftRef.current).trim();
      if (!trimmed) return;
      if (trimmed !== latestSourceRef.current) {
        if (localSubmitsRef.current.length >= 20) localSubmitsRef.current.shift();
        localSubmitsRef.current.push(trimmed);
      }
      skipLeftScrollResetRef.current = true;
      if (onTranslate) {
        if (auto) onTranslate(trimmed, rev, true);
        else onTranslate(trimmed, rev);
      } else {
        onRetry();
      }
    },
    [clearDebounce, onTranslate, onRetry],
  );
  triggerTranslateRef.current = triggerTranslate;

  const scheduleAutoTranslate = useCallback(
    (next: string) => {
      clearDebounce();
      const rev = lastSourceRevRef.current;
      if (composingRef.current || routingPendingRef.current || !shouldAutoTranslate(next, latestSourceRef.current)) return;
      debounceTimerRef.current = setTimeout(() => {
        debounceTimerRef.current = null;
        if (rev !== lastSourceRevRef.current) return;
        const latestDraft = draftRef.current;
        if (composingRef.current || routingPendingRef.current || !shouldAutoTranslate(latestDraft, latestSourceRef.current)) {
          return;
        }
        triggerTranslateRef.current(latestDraft, rev, true);
      }, AUTO_TRANSLATE_DELAY_MS);
    },
    [clearDebounce],
  );

  // 原地提交的回显到达后，或切回标签页恢复待翻译草稿时，重新核对草稿与最新 source：
  // 已一致（如仅多了尾随空格）就清掉旧定时器防重复付费；
  // 等待 cancelTranslate 期间被撤回成旧原文（A→B→A）或从其他标签页切回，则补挂防抖。
  // 仅在 source 真正变化且无挂起提交时才清掉已一致的 store 草稿，避免重挂载误清 savedDraft
  useEffect(() => {
    const sourceChanged = lastEffectSourceRef.current !== source;
    lastEffectSourceRef.current = source;
    const currentDraft = draftRef.current;
    if (!shouldAutoTranslate(currentDraft, source)) {
      clearDebounce();
      if (
        sourceChanged &&
        currentDraft === source &&
        localSubmitsRef.current.length === 0 &&
        !inPlacePendingRef.current
      ) {
        onDraftChange?.(null);
      }
    } else if (!autoPausedRef.current && !composingRef.current) {
      syncStoreDraft(currentDraft, true);
      if (!routingPendingRef.current && debounceTimerRef.current === null) scheduleAutoTranslate(currentDraft);
    }
  }, [source, clearDebounce, scheduleAutoTranslate, syncStoreDraft, onDraftChange]);

  // 顶部短输入等待路由期间挂起旧防抖；若该次路由被取消且仍停留在原文档，恢复待翻译草稿的防抖（不重复调度已在等待取消的原地提交）
  useEffect(() => {
    if (routingPending) {
      clearDebounce();
      return;
    }
    const currentDraft = draftRef.current;
    const trimmed = currentDraft.trim();
    const matchesPendingSubmit =
      inPlacePendingRef.current &&
      (localSubmitsRef.current[localSubmitsRef.current.length - 1] === trimmed ||
        (savedDraftRef.current?.rev === lastSourceRevRef.current &&
          !savedDraftRef.current.pending &&
          savedDraftRef.current.text.trim() === trimmed));
    if (
      !matchesPendingSubmit &&
      shouldAutoTranslate(currentDraft, source) &&
      !autoPausedRef.current &&
      !composingRef.current &&
      debounceTimerRef.current === null
    ) {
      scheduleAutoTranslate(currentDraft);
    }
  }, [routingPending, source, clearDebounce, scheduleAutoTranslate]);

  const handleSourceChange = useCallback(
    (next: string) => {
      autoPausedRef.current = false;
      draftRef.current = next;
      setDraft(next);
      dismissGloss();
      syncStoreDraft(next, !composingRef.current && shouldAutoTranslate(next, latestSourceRef.current));
      scheduleAutoTranslate(next);
    },
    [dismissGloss, syncStoreDraft, scheduleAutoTranslate],
  );

  const retryFromNotice = useCallback(() => {
    if (composingRef.current) return;
    if (!draftRef.current.trim()) {
      autoPausedRef.current = false;
      draftRef.current = latestSourceRef.current;
      setDraft(latestSourceRef.current);
      onDraftChange?.(null);
      triggerTranslate(latestSourceRef.current);
      return;
    }
    triggerTranslate(draftRef.current);
  }, [onDraftChange, triggerTranslate]);

  const handleCompositionStart = useCallback(() => {
    composingRef.current = true;
    dismissGloss();
    clearDebounce();
    syncStoreDraft(draftRef.current, false);
  }, [clearDebounce, dismissGloss, syncStoreDraft]);

  const handleCompositionEnd = useCallback(
    (value: string) => {
      composingRef.current = false;
      autoPausedRef.current = false;
      syncStoreDraft(value, shouldAutoTranslate(value, latestSourceRef.current));
      scheduleAutoTranslate(value);
    },
    [syncStoreDraft, scheduleAutoTranslate],
  );

  const handleStop = useCallback(() => {
    autoPausedRef.current = true;
    localSubmitsRef.current = [];
    inPlacePendingRef.current = false;
    clearDebounce();
    onStop();
    syncStoreDraft(draftRef.current, false);
  }, [clearDebounce, syncStoreDraft, onStop]);

  /** 仅在释义真正展示给用户时计入一次学习排行（缓存命中后若之前未计入，本次补记一次） */
  const recordGlossOnce = useCallback((entry: GlossCacheEntry<WordGloss>, term: string, context: string) => {
    if (entry.recorded) return;
    entry.recorded = true;
    if (typeof api.recordGlossStudy === "function") {
      void api
        .recordGlossStudy({
          term: entry.data.term || term,
          pos: entry.data.pos,
          gloss: entry.data.gloss,
          note: entry.data.note,
          context,
        })
        .catch(() => {});
    }
  }, []);

  /** 打开浮层：鼠标划选后调用，键盘快捷键也走这里。`context` 为 null 时只给朗读，不查词、不发请求 */
  const explain = useCallback(async (term: string, lang: string | null, context: string | null, x: number, y: number) => {
    const my = ++glossSeq.current;
    const opened = { text: term, lang, data: null, error: null, x, y };
    if (context === null || term.length > LOOKUP_MAX_CHARS) {
      setGloss(lang ? { ...opened, lookup: false } : null); // 不查词、又不能读，就没有可弹的；开着的那个也过时了
      return;
    }
    const cacheKey = `${term}\u0000${context}`;
    const cached = glossCache.current.get(cacheKey);
    if (cached) {
      recordGlossOnce(cached, term, context);
      setGloss({ ...opened, lookup: true, data: cached.data });
      return;
    }
    setGloss({ ...opened, lookup: true });
    try {
      const data = await api.explainWord(term, context);
      // 先缓存再看有没有被顶掉：钱已经花了，下次选同一个词就不用再付；
      // 若并发请求已有更新序号或已展示记录，不能被迟到的旧回复覆盖
      const entry = upsertGlossCache(glossCache.current, cacheKey, data, my, my === glossSeq.current);
      if (my !== glossSeq.current) return;
      recordGlossOnce(entry, term, context);
      setGloss((current) => (current ? { ...current, data: entry.data } : current));
    } catch (err) {
      if (my !== glossSeq.current) return;
      setGloss((current) =>
        current ? { ...current, error: String(err).replace(/^Error:\s*/, "") } : current,
      );
    }
  }, [recordGlossOnce]);

  // 同一篇再译一遍时，语言会先清空、过一会儿再到：这中间沿用上次认出来的，不然「朗读原文」会消失一下，正在读的就断了
  const lastPair = useRef<{ source: string; pair: LanguagePair } | null>(null);
  if (languages) lastPair.current = { source, pair: languages };
  const pair = languages ?? (lastPair.current?.source === source ? lastPair.current.pair : null);
  // 没把握的原文按英文算；模型看过、说不是英文的（笔记改从译文里挑词也是因为这个），就不知道是什么语言了
  const notEnglish =
    pair?.source_confident === false &&
    ((found?.status === "done" && !found.notes.english) || (request?.check === true && !studyChecks));
  const sourceCode = notEnglish ? null : (pair?.source?.code ?? null);
  const sourceSpeakLang = dirty ? spokenLang(draft, sourceCode) : sourceCode;
  const targetCode = pair?.target.code ?? null;
  /** 一个节点在哪一块正文里（原文走 textarea 单独读）；别处（标题、按钮、浮层、栏里的报错和说明）为 null */
  const blockOf = useCallback((node: Node | null): Block | null => {
    if (!node) return null;
    const box = rightRef.current;
    const body = box?.firstElementChild;
    if (box && body?.contains(node)) return { place: "target", box, body };
    const element = node.nodeType === Node.ELEMENT_NODE ? (node as Element) : node.parentElement;
    const notes = element?.closest("[data-notes]");
    return notes ? { place: "notes", box: notes, body: notes } : null;
  }, []);
  /** 读取原文 textarea 里选中的文字和朗读语言 */
  const readSourceSelection = useCallback(() => {
    const picked = readTextareaSelection(sourceRef.current);
    if (!picked) return null;
    const lang = spokenLang(picked.text, sourceCode);
    return {
      ...picked,
      lang: !dirty && notEnglish && lang === "en" ? null : lang,
    };
  }, [dirty, notEnglish, sourceCode]);
  /** 选中的文字、用哪种语言念、在哪一块；什么都没选为 null。`point` 是鼠标松开的地方 */
  const readSelection = useCallback((point: { x: number; y: number } | null) => {
    const selection = window.getSelection();
    if (!selection) return null;
    const block = blockOf(selection.anchorNode);
    if (block) keepSelectionIn(block, selection, point); // 标亮的就是要读的
    const text = selection.toString().trim();
    if (!/[\p{L}\p{N}]/u.test(text)) return null; // 只有标点、表情：没有意思可查，也没有字可念
    const place = block?.place ?? null;
    const pane = place === "target" ? targetCode : null;
    // 两栏以外的字（学习笔记、标题）不是正文，不能当成上下文交给模型
    const context = place === "target" ? selectionContext(selection) : "";
    const lang = spokenLang(text, pane);
    return { text, lang, context, place, selection };
  }, [blockOf, targetCode]);

  // 选区从正文里开始的才算划选；松手在哪儿都行（选一整句时，多半会拖到文字外面才松手）。
  // 点按钮、拖滚动条、点在已经选中的字上，原来的选区都还在：从按下到松手没变过就不算，不能让浮层自己又弹出来。
  // 按下在捕获阶段听整个窗口：浮层和别处的按下也得记，不然会拿着更早一次的（右键菜单会吞掉松手）。
  // 记在 ref 里：拖到一半语言到了，下面这个 effect 会重来，按下的那一次不能跟着丢
  const pressed = useRef<ReturnType<typeof selectionEnds> | null>(null);
  const changed = useRef(false);
  const pressedSourceRef = useRef<[number | null, number | null] | null>(null);
  const sourceSelectChangedRef = useRef(false);
  useEffect(() => {
    const onDown = (event: MouseEvent) => {
      if (event.button !== undefined && event.button !== 0) {
        pressed.current = null;
        pressedSourceRef.current = null;
        return;
      }
      if ((event.target as Element | null)?.closest?.("button")) {
        pressed.current = null;
        pressedSourceRef.current = null;
        return;
      }
      if (sourceRef.current && event.target === sourceRef.current) {
        sourceSelectChangedRef.current = false;
        pressedSourceRef.current = [sourceRef.current.selectionStart, sourceRef.current.selectionEnd];
        pressed.current = null;
        return;
      }
      pressedSourceRef.current = null;
      changed.current = false;
      pressed.current = selectionEnds();
    };
    // 又选了一遍同样的字：两头和原来一样，但中间变过
    const onChange = () => {
      changed.current = true;
    };
    const onUp = (event: MouseEvent) => {
      if (pressedSourceRef.current) {
        const before = pressedSourceRef.current;
        pressedSourceRef.current = null;
        const area = sourceRef.current;
        const sameRange = area ? area.selectionStart === before[0] && area.selectionEnd === before[1] : true;
        if (!sourceSelectChangedRef.current && sameRange && (event.detail ?? 1) < 2) return;
        const picked = readSourceSelection();
        if (!picked) return;
        void explain(picked.text, picked.lang, picked.context, event.clientX, event.clientY);
        return;
      }
      const before = pressed.current;
      if (!before || (!changed.current && selectionEnds().every((end, at) => end === before[at]))) return;
      // 连点三下选一整段：浏览器把尾巴放在下一块的开头，该到段尾，不是鼠标的位置
      const picked = readSelection(event.detail > 2 ? null : { x: event.clientX, y: event.clientY });
      if (!picked?.place) return;
      // 笔记里的词已经写着意思，选中了只给朗读
      const context = picked.place === "notes" ? null : picked.context;
      void explain(picked.text, picked.lang, context, event.clientX, event.clientY);
    };
    window.addEventListener("mousedown", onDown, true);
    document.addEventListener("selectionchange", onChange);
    window.addEventListener("mouseup", onUp);
    return () => {
      window.removeEventListener("mousedown", onDown, true);
      document.removeEventListener("selectionchange", onChange);
      window.removeEventListener("mouseup", onUp);
    };
  }, [explain, readSelection, readSourceSelection]);

  // Esc 处理器要知道浮层开没开，但不想每次开关都重新挂监听
  const glossOpen = useRef(false);
  useEffect(() => {
    glossOpen.current = gloss !== null;
  }, [gloss]);

  // 键盘可达：选中后 ⌘⇧D 打开浮层（鼠标不是唯一入口）
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      if (event.key === "Escape") {
        // 输入法组字时的 Esc 是取消候选词，不拦。
        if (event.isComposing || event.keyCode === 229) return;
        // 浮层开着时这个 Esc 只关浮层：不失焦编辑器，也不退掉整篇译文。
        if (glossOpen.current) {
          event.preventDefault();
          event.stopImmediatePropagation();
          dismissGloss();
          return;
        }
        // 原文编辑器聚焦时，先失焦编辑器，不直接把整篇译文退掉
        if (sourceRef.current && document.activeElement === sourceRef.current) {
          event.preventDefault();
          event.stopImmediatePropagation();
          sourceRef.current.blur();
          return;
        }
        return;
      }
      if (!(event.metaKey && event.shiftKey) || event.key.toLowerCase() !== "d") return;

      if (sourceRef.current && document.activeElement === sourceRef.current) {
        const sourcePicked = readSourceSelection();
        if (!sourcePicked) return;
        event.preventDefault();
        const fallback = sourceRef.current.getBoundingClientRect?.() ?? { left: 216, top: 192 };
        const pos = mirrorSelectionRect(mirrorRef.current, sourcePicked.start, sourcePicked.end, fallback);
        void explain(sourcePicked.text, sourcePicked.lang, sourcePicked.context, pos.left, pos.bottom);
        return;
      }
      const picked = readSelection(null);
      if (!picked) return;
      event.preventDefault();
      const rect = picked.selection.rangeCount
        ? picked.selection.getRangeAt(0).getBoundingClientRect()
        : ({ left: 240, bottom: 240 } as DOMRect);
      void explain(picked.text, picked.lang, picked.context, rect.left, rect.bottom);
    };

    // 捕获阶段：保证排在 App 的冒泡监听之前，与挂载先后无关
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [dismissGloss, explain, readSelection, readSourceSelection]);

  // 点别处收起浮层（浮层内部的 mousedown 已 stopPropagation）
  useEffect(() => {
    const close = () => dismissGloss();
    window.addEventListener("mousedown", close);
    return () => window.removeEventListener("mousedown", close);
  }, [dismissGloss]);

  const syncScroll = (from: "left" | "right") => () => {
    // 译文还在长：按「只出了一部分的译文」算比例，右栏动一下左栏就会窜出老远。写完再同步
    if (busy) return;
    const a = from === "left" ? leftRef.current : rightRef.current;
    const b = from === "left" ? rightRef.current : leftRef.current;
    if (a && b) scrollSync(a, b);
  };
  // 写完的那一刻光标撤掉、译文换成定稿，右栏会矮一点；用户正停在最底下时，浏览器会把它往回夹，
  // 冒出一个不是用户滚的 scroll 事件。认下现在的位置，别让它把左栏带走
  useLayoutEffect(() => {
    if (!busy && rightRef.current) scrollSync.hold(rightRef.current);
  }, [busy, text, scrollSync]);
  // 学习笔记出现、展开、收起、换了内容，都会改变两栏的高度：变高时浏览器可能把停在底部的那一栏往回夹。
  // 同样不是用户滚的，两栏的位置都认下来，不许互相带动；高度变了比例也跟着变，所以还要以这两个位置为准接着同步
  useLayoutEffect(() => {
    if (busy) return;
    if (leftRef.current && rightRef.current) scrollSync.hold(leftRef.current, rightRef.current);
  }, [busy, study, studyOpen, scrollSync]);

  const copy = async (which: "source" | "target", value: string) => {
    if (!value) return;
    if (await copyText(value)) {
      setCopied(which);
      window.setTimeout(() => setCopied(null), 1400);
    }
  };

  // 朗读的说明也钉在栏的底部：它是读着的时候冒出来的，放在标题栏里会把正文往下推。
  // 原文的在左栏，选中文字的在浮层里；译文的、学习笔记里那些词的在右栏（写在笔记里会把词和「停止」顶走）
  const sourceSpeakId = useId();
  const glossSpeakId = useId();
  const problemId = useSpeakProblemId();
  const rightProblem = problemId === sourceSpeakId || problemId === glossSpeakId ? null : problemId;

  // 「译文不完整」这类提示：有译文时钉在右栏底部、不随正文滚，不用滚动也看得见；没有译文时就放在正文的位置
  const notices = !busy && (error || incomplete || truncated) && (
    <div className="space-y-3">
      {/* 有半篇译文时也必须报错：不许把中途断掉的结果当成完整译文 */}
      {error && (
        <div role="alert" className="rounded-lg border border-[rgba(255,82,48,0.35)] bg-[rgba(255,82,48,0.08)] px-4 py-3">
          <p className="text-[13.5px] leading-relaxed text-[#f6b09b]">
            {text ? `译文不完整：${error.replace(/[。.\s]+$/, "")}。上面只是已经收到的部分。` : error}
          </p>
          <button
            type="button"
            onClick={retryFromNotice}
            className="mt-2 rounded-md border border-line-strong px-3 py-1.5 text-[13px] text-paper hover:bg-[rgba(248,246,241,0.06)]"
          >
            {text ? "重新翻译" : "重试"}
          </button>
        </div>
      )}

      {/* 没报错、但也没正常写完（停止、内容策略、连接提前关闭）：同样要明说 */}
      {!error && incomplete && (
        <div role="status" className="rounded-lg border border-[rgba(240,180,94,0.35)] bg-[rgba(240,180,94,0.08)] px-4 py-3">
          <p className="text-[13.5px] leading-relaxed text-[#f0b45e]">
            {text ? `译文不完整：${incomplete}。上面只是已经收到的部分。` : `没有译文：${incomplete}。`}
          </p>
          <button
            type="button"
            onClick={retryFromNotice}
            className="mt-2 rounded-md border border-line-strong px-3 py-1.5 text-[13px] text-paper hover:bg-[rgba(248,246,241,0.06)]"
          >
            重新翻译
          </button>
        </div>
      )}

      {truncated && (
        <p className="rounded-lg border border-[rgba(240,180,94,0.35)] bg-[rgba(240,180,94,0.08)] px-3 py-2 text-[13px] leading-relaxed text-[#f0b45e]">
          译文触到输出上限，最后一段可能不完整。可以选中剩余部分再翻一次。
        </p>
      )}
    </div>
  );
  const pinned = text ? notices : null;
  const glossAt =
    gloss &&
    glossPosition({ x: gloss.x, y: gloss.y }, { width: window.innerWidth, height: window.innerHeight }, scale);

  return (
    <div className="flex h-full min-h-0 flex-col gap-3">
      <div className="flex min-h-[192px] flex-1 gap-3">
        <Pane
          title={titles.source}
          hint={
            dirty ? (
              <>
                <span className="whitespace-nowrap">待翻译</span>
                <span className="hidden @min-[340px]:inline"> · {draft.length} 字符</span>
              </>
            ) : marks > 0 ? (
              `${marks} 处标记`
            ) : (
              `${draft.length} 字符`
            )
          }
          className="transition-colors focus-within:border-line-strong"
          bodyClassName="flex flex-col p-0 cursor-text"
          action={
            <div className="flex flex-wrap items-center gap-1.5">
              <button
                type="button"
                onClick={onBack}
                aria-label="返回查词"
                title="返回查词"
                className="whitespace-nowrap rounded-md px-2 py-1 text-[12.5px] text-subtle hover:text-paper"
              >
                ←<span className="hidden @min-[340px]:inline"> 返回</span>
              </button>
              {dirty && (
                <button
                  type="button"
                  title="立即翻译（⌘↵）"
                  onMouseDown={(event) => {
                    if (!composingRef.current) event.preventDefault();
                  }}
                  onClick={() => {
                    if (!composingRef.current) triggerTranslate();
                  }}
                  className="whitespace-nowrap rounded-md border border-[rgba(255,107,74,0.5)] bg-[rgba(255,82,48,0.12)] px-2.5 py-1 text-[12.5px] text-acc hover:bg-[rgba(255,82,48,0.2)]"
                >
                  翻译
                  <span className="ml-1 hidden font-mono text-[11px] opacity-80 @min-[420px]:inline">⌘↵</span>
                </button>
              )}
              {/* 不等译完就能听。没把握的按英文念（多半是写错的短句）；认不出、或者模型说不是英文的，不给读 */}
              {sourceSpeakLang && (
                <SpeakButton
                  text={draft}
                  lang={sourceSpeakLang}
                  label="朗读原文"
                  caption="朗读"
                  captionClassName="hidden @min-[400px]:inline"
                  disabled={!hasDraft}
                  speakId={sourceSpeakId}
                />
              )}
              <CopyButton
                label="复制原文"
                copied={copied === "source"}
                disabled={!hasDraft}
                onClick={() => void copy("source", draft)}
              />
            </div>
          }
          scrollRef={leftRef}
          onScroll={syncScroll("left")}
          footer={problemId === sourceSpeakId && <SpeakProblem id={sourceSpeakId} />}
        >
          <div className="relative grid w-full flex-[1_0_auto] grid-cols-1">
            <div
              ref={mirrorRef}
              aria-hidden="true"
              dir="auto"
              className="pointer-events-none col-start-1 row-start-1 min-w-0 select-none whitespace-pre-wrap [overflow-wrap:break-word] break-normal [unicode-bidi:plaintext] px-4 py-3 font-sans text-[15px] font-normal leading-[1.75] tracking-normal text-transparent"
            >
              {markedPieces.map((piece, key) =>
                typeof piece === "string" ? (
                  piece
                ) : (
                  <span
                    key={`i${key}`}
                    data-issue-mark
                    className="underline decoration-[#ff6b4a] decoration-wavy decoration-2 underline-offset-[3px]"
                  >
                    {piece.text}
                  </span>
                ),
              )}
              {draft.endsWith("\n") || draft.length === 0 ? "\u200b" : ""}
            </div>
            <textarea
              ref={sourceRef}
              data-source-editor
              dir="auto"
              rows={1}
              spellCheck={false}
              autoCorrect="off"
              autoCapitalize="off"
              aria-label="原文"
              value={draft}
              onChange={(event) => handleSourceChange(event.currentTarget.value)}
              onCompositionStart={handleCompositionStart}
              onCompositionEnd={(event) => handleCompositionEnd(event.currentTarget.value)}
              onSelect={() => {
                sourceSelectChangedRef.current = true;
              }}
              onKeyDown={(event) => {
                if (
                  !composingRef.current &&
                  isImmediateTranslateShortcut({
                    key: event.key,
                    metaKey: event.metaKey,
                    ctrlKey: event.ctrlKey,
                    isComposing: event.nativeEvent.isComposing,
                    keyCode: event.nativeEvent.keyCode,
                  })
                ) {
                  event.preventDefault();
                  triggerTranslate();
                }
              }}
              className="relative z-10 col-start-1 row-start-1 h-full w-full min-w-0 resize-none overflow-hidden border-0 bg-transparent whitespace-pre-wrap [overflow-wrap:break-word] break-normal px-4 py-3 font-sans text-[15px] font-normal leading-[1.75] tracking-normal text-[#e6e1d8] caret-acc focus:outline-none"
            />
            {draft.length === 0 && (
              <span
                aria-hidden="true"
                className="pointer-events-none col-start-1 row-start-1 px-4 py-3 text-[15px] leading-[1.75] text-subtle"
              >
                输入或粘贴原文…
              </span>
            )}
          </div>
        </Pane>

        <Pane
          title={titles.target}
          hint={
            busy
              ? "生成中…"
              : text
                ? `${!hasDraft ? "上一版 · " : ""}${error || incomplete ? "不完整 · " : ""}${text.length} 字符`
                : ""
          }
          action={
            <div className="flex flex-wrap items-center gap-2">
              {/* 不知道译成了什么语言就不给读：拿错嗓子念出来的是噪音 */}
              {languages && (
                <SpeakButton
                  text={text}
                  lang={languages.target.code}
                  label="朗读译文"
                  caption="朗读"
                  disabled={!text || busy}
                />
              )}
              <CopyButton
                label="复制译文"
                copied={copied === "target"}
                disabled={!text || busy}
                onClick={() => void copy("target", text)}
              />
              {busy && (
                <button
                  type="button"
                  onClick={handleStop}
                  className="whitespace-nowrap rounded-md border border-[rgba(255,107,74,0.5)] px-2.5 py-1 text-[12.5px] text-acc hover:bg-[rgba(255,107,74,0.12)]"
                >
                  停止
                </button>
              )}
            </div>
          }
          scrollRef={rightRef}
          onScroll={syncScroll("right")}
          footer={
            (pinned || rightProblem) && (
              <div className="space-y-3">
                {rightProblem && <SpeakProblem id={rightProblem} />}
                {pinned}
              </div>
            )
          }
        >
          <Prose text={text} tone="target" streaming={busy} />

          {busy && <span className="ml-[1px] inline-block h-[1.1em] w-[2px] animate-pulse bg-acc align-middle" />}

          {!text && notices}

          {/* 写完了、没出错，译文却和原文一样：说一声，别让人以为是坏了 */}
          {!busy && !error && !incomplete && text && isEcho(source, text) && (
            <EchoNotice
              target={languages?.target.name ?? null}
              sourceKnown={sourceLang !== null && sourceLang !== languages?.target.code}
              auto={autoTarget}
            />
          )}
        </Pane>
      </div>

      {study && (
        <StudyPanel
          study={study}
          check={studyChecks}
          open={studyOpen}
          onToggle={() => setToggled({ source, open: !studyOpen })}
          onRetry={retryStudy}
        />
      )}

      {gloss && glossAt && (
        <div
          className="fixed z-50 flex w-[300px] flex-col rounded-xl border border-line-strong bg-[#16161b] px-4 py-3 shadow-[0_18px_50px_-20px_rgba(0,0,0,0.9)]"
          // fixed 定位的坐标来自视口，而这里在界面缩放（CSS zoom）的子树里：写进去的长度会被再乘一遍倍数
          // 位置按大概的高度算；真比它高时不许伸到窗口外：释义自己滚，按钮和「没读成」的说明一直看得见
          style={{ ...glossAt, maxHeight: (window.innerHeight - 12) / scale - glossAt.top }}
          onMouseDown={(event) => event.stopPropagation()}
        >
          {/* 朗读按钮一直在同一个位置：查到了释义、换了内容，它都不重建，正在读的不会断 */}
          <div className="flex shrink-0 items-start justify-between gap-2.5">
            <div className="min-w-0 flex-1 pt-0.5 [overflow-wrap:anywhere]">
              {!gloss.lookup ? (
                <p className="text-[13px] leading-relaxed text-muted">
                  {gloss.text.length > LOOKUP_MAX_CHARS ? `选中了 ${gloss.text.length} 个字符` : gloss.text}
                </p>
              ) : gloss.error ? (
                <p className="text-[13px] leading-relaxed text-[#f6b09b]">{gloss.error}</p>
              ) : !gloss.data ? (
                <p className="text-[13px] leading-relaxed text-muted">查询中…</p>
              ) : (
                <div className="flex flex-wrap items-baseline gap-x-2">
                  <span className="text-[16px] font-semibold text-paper">{gloss.data.term}</span>
                  {gloss.data.pos && <span className="text-[12px] text-subtle">{gloss.data.pos}</span>}
                </div>
              )}
            </div>
            {gloss.lang && (
              <SpeakButton text={gloss.text} lang={gloss.lang} label="朗读选中的文字" caption="朗读" speakId={glossSpeakId} />
            )}
          </div>
          {gloss.data && (
            <div className="min-h-0 overflow-y-auto">
              <p className="mt-1.5 text-[14px] leading-relaxed text-[#e6e1d8]">{gloss.data.gloss}</p>
              {gloss.data.note && (
                <p className="mt-1 text-[13px] leading-relaxed text-subtle">{gloss.data.note}</p>
              )}
              <p className="mt-2 font-mono text-[11px] text-subtle">Esc 关闭 · 选中词后 ⌘⇧D</p>
            </div>
          )}
          {problemId === glossSpeakId && (
            <p className="mt-2 shrink-0">
              <SpeakProblem id={glossSpeakId} />
            </p>
          )}
        </div>
      )}
    </div>
  );
}

/** 译文和原文一样时的说明（琥珀色，和别的"不是坏了、但你该知道"的提示同一个样式） */
export function EchoNotice({
  target,
  sourceKnown,
  auto,
}: {
  target: string | null;
  sourceKnown: boolean;
  /** 目标语言已经是「自动」 */
  auto: boolean;
}) {
  return (
    <p
      role="status"
      className="mt-3 rounded-lg border border-[rgba(240,180,94,0.35)] bg-[rgba(240,180,94,0.08)] px-3 py-2 text-[13px] leading-relaxed text-[#f0b45e]"
    >
      {sourceKnown
        ? // 原文的语言已经确认、和目标语言不同（标题上写着「原文 · 英文」）：不能再说原文可能本来就是目标语言
          "译文和原文一样：模型没有翻它。多半是代码、专有名词这类不用翻译的内容；也可以换一种目标语言再试。"
        : `译文和原文一样：原文可能本来就是${target ?? "目标语言"}，或者是代码、专有名词这类不用翻译的内容。${
            auto ? "想译成别的语言，请在输入框旁改目标语言。" : "想查词典，请把输入框旁的目标语言改回「自动」。"
          }`}
    </p>
  );
}

export function Pane({
  title,
  hint,
  action,
  children,
  scrollRef,
  onScroll,
  footer,
  className,
  bodyClassName,
}: {
  title: string;
  hint?: React.ReactNode;
  action: React.ReactNode;
  children: React.ReactNode;
  scrollRef?: React.RefObject<HTMLDivElement | null>;
  onScroll?: () => void;
  /** 钉在滚动区下面的内容：不随正文滚，出现和消失也不挪动正文 */
  footer?: React.ReactNode;
  className?: string;
  bodyClassName?: string;
}) {
  return (
    <section
      className={`@container flex min-h-0 flex-1 flex-col overflow-hidden rounded-2xl border border-line bg-panel${className ? ` ${className}` : ""}`}
    >
      {/* 窄窗口、放大字号时标题 + 提示 + 按钮一行放不下：整块换到下一行，按钮的字不换（以前「停止」会被挤成竖排） */}
      <header className="flex shrink-0 flex-wrap items-center justify-between gap-x-2.5 gap-y-1 border-b border-line px-3 py-2 @min-[340px]:px-4">
        <div className="flex min-w-0 items-baseline gap-2 whitespace-nowrap">
          <span className="truncate text-[14px] font-medium text-paper">{title}</span>
          {hint && <span className="font-mono text-[12px] text-subtle">{hint}</span>}
        </div>
        {action}
      </header>
      <div
        ref={scrollRef}
        onScroll={onScroll}
        className={`min-h-0 flex-1 overflow-y-auto${bodyClassName ? ` ${bodyClassName}` : " px-4 py-3"}`}
      >
        {children}
      </div>
      {footer && <div className="max-h-[30%] shrink-0 overflow-y-auto border-t border-line px-4 py-3">{footer}</div>}
    </section>
  );
}

/** 上面只写「复制」，全名在提示里：多两个字，窄窗口里标题栏就多一行。复制好了打勾，宽度不变，标题栏不会跳 */
function CopyButton({
  label,
  copied,
  onClick,
  disabled,
}: {
  label: string;
  copied: boolean;
  onClick: () => void;
  disabled?: boolean;
}) {
  const name = copied ? "已复制" : label;
  return (
    <button
      type="button"
      aria-label={name}
      title={name}
      onClick={onClick}
      disabled={disabled}
      className="relative whitespace-nowrap rounded-md border border-line px-2.5 py-1 text-[12.5px] text-muted hover:border-line-strong hover:text-paper disabled:opacity-50"
    >
      <span className={copied ? "invisible" : undefined}>复制</span>
      {copied && <span className="absolute inset-0 grid place-items-center text-[#a9cf92]">✓</span>}
    </button>
  );
}

/**
 * 按原文的结构渲染：空行 = 段落间隔，短行且无句末标点 = 小标题，`- `/`• ` = 列表。
 * 语法错误用虚线下划线 + 颜色双编码（不靠颜色单独表意），悬停看解释。
 */
export function Prose({
  text,
  tone,
  issues = [],
  streaming = false,
}: {
  text: string;
  tone: "source" | "target";
  issues?: StudyIssue[];
  /** 还在流式生成：最后一块没写完，不能先判成小标题 */
  streaming?: boolean;
}) {
  const color = tone === "source" ? "text-[#e6e1d8]" : "text-[#f6f3ed]";
  const blocks = text.split(/\n\s*\n/).filter((block) => block.trim().length > 0);
  const openLast = lastBlockIsOpen(text, streaming);
  // 每条语法问题只标一处：已经在前面的段落标过的，后面的段落不再标
  const used = new Set<number>();

  return (
    <div className="space-y-3.5">
      {blocks.map((block, index) => {
        const lines = block.split("\n").filter((line) => line.trim().length > 0);

        if (lines.length > 0 && lines.every((line) => /^\s*[-*•]\s+/.test(line))) {
          return (
            <ul key={index} dir="auto" className={`list-disc space-y-1 ps-5 text-[15px] leading-[1.75] ${color}`}>
              {lines.map((line, item) => (
                <li key={item}>{mark(line.replace(/^\s*[-*•]\s+/, ""), issues, used)}</li>
              ))}
            </ul>
          );
        }

        const trimmed = block.trim();
        const isHeading =
          lines.length === 1 &&
          trimmed.length <= 60 &&
          !/[.!?。！？:：;；]$/.test(trimmed) &&
          !(openLast && index === blocks.length - 1);

        if (isHeading) {
          return (
            <h3 key={index} dir="auto" className="pt-1 font-serif text-[19px] font-semibold leading-snug text-paper">
              {mark(trimmed, issues, used)}
            </h3>
          );
        }

        return (
          <p key={index} dir="auto" className={`whitespace-pre-wrap text-[15px] leading-[1.75] ${color}`}>
            {mark(block, issues, used)}
          </p>
        );
      })}
    </div>
  );
}

/** 把命中的错误片段包成虚线，其余原样输出。命中规则见 reading.ts 的 splitMarked。 */
function mark(text: string, issues: StudyIssue[], used: Set<number>): React.ReactNode {
  if (issues.length === 0) return text;
  return splitMarked(text, issues, used).map((piece, key) =>
    typeof piece === "string" ? (
      piece
    ) : (
      <span
        key={`i${key}`}
        title={piece.issue.explanation + (piece.issue.replacement ? ` → ${piece.issue.replacement}` : "")}
        className="cursor-help underline decoration-[#ff6b4a] decoration-wavy decoration-2 underline-offset-[3px]"
      >
        {piece.text}
      </span>
    ),
  );
}
