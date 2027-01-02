import { useCallback, useContext, useEffect, useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { historyLanguagePair, parseSavedStudyNotes } from "../../lib/history";
import { api, type HistoryDetail, type WordGloss } from "../../lib/ipc";
import { paneTitles } from "../../lib/languages";
import type { StudyIssue } from "../../lib/studyNotes";
import { UiScaleContext } from "../../lib/uiScaleContext";
import { Pane, Prose } from "../lookup/LongTextView";
import {
  glossPosition,
  LOOKUP_MAX_CHARS,
  markedCount,
  sliceAround,
  spokenLang,
  STUDY_OPEN_CHARS,
} from "../lookup/reading";
import { createScrollSync } from "../lookup/scrollSync";
import { SpeakButton, SpeakProblem, useSpeakProblemId } from "../lookup/SpeakButton";
import { StudyPanel } from "../lookup/StudyPanel";
import type { StudyState } from "../lookup/useStudyNotes";

const NO_ISSUES: StudyIssue[] = [];

type Block = { place: "source" | "target" | "notes"; box: Element; body: Element };

type GlossState = {
  text: string;
  lang: string | null;
  lookup: boolean;
  data: WordGloss | null;
  error: string | null;
  x: number;
  y: number;
} | null;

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

function selectionContext(selection: Selection | null): string {
  if (!selection || selection.rangeCount === 0) return "";
  const range = selection.getRangeAt(0);
  const container = range.startContainer;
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

const selectionEnds = () => {
  const selection = window.getSelection();
  return [selection?.anchorNode, selection?.anchorOffset, selection?.focusNode, selection?.focusOffset];
};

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

/**
 * 句子 / 长文 / 截屏历史记录的只读复习视图。
 * 复用阅读视图的双栏排版、同步滚动、朗读、划词查义与学习笔记面板，但不自动发学习笔记请求（0 额外计费）。
 */
export function HistoryTextReview({
  detail,
  closeGlossRef,
}: {
  detail: HistoryDetail;
  /** 供父级 HistoryView 的 Esc 处理器按优先级先关划词浮层，再退回列表 */
  closeGlossRef?: React.MutableRefObject<(() => boolean) | null>;
}) {
  const [copied, setCopied] = useState<"source" | "target" | null>(null);
  const [gloss, setGloss] = useState<GlossState>(null);
  const scale = useContext(UiScaleContext);

  const languages = useMemo(() => historyLanguagePair(detail), [detail]);
  const savedStudy = useMemo(() => parseSavedStudyNotes(detail.study_notes_json), [detail.study_notes_json]);
  const studyState: StudyState | null = useMemo(() => {
    if (!savedStudy) return null;
    if (!savedStudy.notes.english && !savedStudy.notes.disputed) return null;
    return { status: "done", notes: savedStudy.notes };
  }, [savedStudy]);

  const issues = studyState?.status === "done" && studyState.notes.english ? studyState.notes.issues : NO_ISSUES;
  const [toggled, setToggled] = useState<{ id: number; open: boolean } | null>(null);
  const studyOpen = toggled?.id === detail.id ? toggled.open : detail.source_text.length <= STUDY_OPEN_CHARS;

  const marks = useMemo(() => markedCount(detail.source_text, issues), [detail.source_text, issues]);
  const titles = paneTitles(languages);

  const leftRef = useRef<HTMLDivElement>(null);
  const rightRef = useRef<HTMLDivElement>(null);
  const [scrollSync] = useState(() => createScrollSync());
  const copyTimer = useRef<number | null>(null);

  const glossSeq = useRef(0);
  const glossCache = useRef(new Map<string, { data: WordGloss; recorded: boolean }>());
  const glossOpen = useRef(false);
  useEffect(
    () => () => {
      glossSeq.current += 1;
    },
    [],
  );
  useEffect(() => {
    glossOpen.current = gloss !== null;
  }, [gloss]);

  useEffect(() => {
    if (!closeGlossRef) return;
    closeGlossRef.current = () => {
      if (!glossOpen.current) return false;
      glossOpen.current = false;
      glossSeq.current += 1;
      setGloss(null);
      return true;
    };
    return () => {
      closeGlossRef.current = null;
    };
  }, [closeGlossRef]);

  // 切换到另一条历史记录：两栏回到顶部，收起上一条的浮层和复制状态
  useLayoutEffect(() => {
    if (leftRef.current) leftRef.current.scrollTop = 0;
    if (rightRef.current) rightRef.current.scrollTop = 0;
    glossOpen.current = false;
    glossSeq.current += 1;
    setGloss(null);
    setCopied(null);
    scrollSync.reset();
  }, [detail.id, scrollSync]);

  useEffect(() => {
    return () => {
      if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
    };
  }, []);

  useLayoutEffect(() => {
    if (leftRef.current && rightRef.current) scrollSync.hold(leftRef.current, rightRef.current);
  }, [studyState, studyOpen, scrollSync]);

  const recordGlossOnce = useCallback((entry: { data: WordGloss; recorded: boolean }, term: string, context: string) => {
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

  const explain = useCallback(async (term: string, lang: string | null, context: string | null, x: number, y: number) => {
    const my = ++glossSeq.current;
    const opened = { text: term, lang, data: null, error: null, x, y };
    if (context === null || term.length > LOOKUP_MAX_CHARS) {
      setGloss(lang ? { ...opened, lookup: false } : null);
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
      const existing = glossCache.current.get(cacheKey);
      if (!existing && glossCache.current.size >= 50) glossCache.current.clear();
      const entry = { data, recorded: existing?.recorded ?? false };
      glossCache.current.set(cacheKey, entry);
      if (my !== glossSeq.current) return;
      recordGlossOnce(entry, term, context);
      setGloss((current) => (current ? { ...current, data } : current));
    } catch (err) {
      if (my !== glossSeq.current) return;
      setGloss((current) =>
        current ? { ...current, error: String(err).replace(/^Error:\s*/, "") } : current,
      );
    }
  }, [recordGlossOnce]);

  const notEnglish = languages?.source_confident === false && savedStudy !== null && !savedStudy.notes.english;
  const sourceCode = notEnglish ? null : (languages?.source?.code ?? null);
  const targetCode = languages?.target.code ?? null;

  const blockOf = useCallback((node: Node | null): Block | null => {
    if (!node) return null;
    for (const [place, box] of [["source", leftRef.current], ["target", rightRef.current]] as const) {
      const body = box?.firstElementChild;
      if (box && body?.contains(node)) return { place, box, body };
    }
    const element = node.nodeType === Node.ELEMENT_NODE ? (node as Element) : node.parentElement;
    const notes = element?.closest("[data-notes]");
    return notes ? { place: "notes", box: notes, body: notes } : null;
  }, []);

  const readSelection = useCallback((point: { x: number; y: number } | null) => {
    const selection = window.getSelection();
    if (!selection) return null;
    const block = blockOf(selection.anchorNode);
    if (block) keepSelectionIn(block, selection, point);
    const text = selection.toString().trim();
    if (!/[\p{L}\p{N}]/u.test(text)) return null;
    const place = block?.place ?? null;
    const pane = place === "source" ? sourceCode : place === "target" ? targetCode : null;
    const context = place === "source" || place === "target" ? selectionContext(selection) : "";
    const lang = spokenLang(text, pane);
    return { text, lang: place === "source" && notEnglish && lang === "en" ? null : lang, context, place, selection };
  }, [blockOf, sourceCode, targetCode, notEnglish]);

  const pressed = useRef<ReturnType<typeof selectionEnds> | null>(null);
  const changed = useRef(false);
  useEffect(() => {
    const onDown = (event: MouseEvent) => {
      changed.current = false;
      pressed.current = (event.target as Element | null)?.closest?.("button") ? null : selectionEnds();
    };
    const onChange = () => {
      changed.current = true;
    };
    const onUp = (event: MouseEvent) => {
      const before = pressed.current;
      const didChange = changed.current;
      pressed.current = null;
      changed.current = false;
      if (!before || (!didChange && selectionEnds().every((end, at) => end === before[at]))) return;
      const picked = readSelection(event.detail > 2 ? null : { x: event.clientX, y: event.clientY });
      if (!picked?.place) return;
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
  }, [explain, readSelection]);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (!(event.metaKey && event.shiftKey) || event.key.toLowerCase() !== "d") return;
      const picked = readSelection(null);
      if (!picked) return;
      event.preventDefault();
      const rect = picked.selection.rangeCount
        ? picked.selection.getRangeAt(0).getBoundingClientRect()
        : ({ left: 240, bottom: 240 } as DOMRect);
      void explain(picked.text, picked.lang, picked.context, rect.left, rect.bottom);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [explain, readSelection]);

  useEffect(() => {
    const close = () => {
      glossOpen.current = false;
      glossSeq.current += 1;
      setGloss(null);
    };
    window.addEventListener("mousedown", close);
    return () => window.removeEventListener("mousedown", close);
  }, []);

  const syncScroll = (from: "left" | "right") => () => {
    const a = from === "left" ? leftRef.current : rightRef.current;
    const b = from === "left" ? rightRef.current : leftRef.current;
    if (a && b) scrollSync(a, b);
  };

  const copy = async (which: "source" | "target", value: string) => {
    if (!value) return;
    if (await copyText(value)) {
      setCopied(which);
      if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => {
        copyTimer.current = null;
        setCopied(null);
      }, 1400);
    }
  };

  const sourceSpeakId = useId();
  const glossSpeakId = useId();
  const problemId = useSpeakProblemId();
  const rightProblem = problemId === sourceSpeakId || problemId === glossSpeakId ? null : problemId;

  const glossAt =
    gloss &&
    glossPosition({ x: gloss.x, y: gloss.y }, { width: window.innerWidth, height: window.innerHeight }, scale);

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3">
      <div className="flex min-h-0 flex-1 gap-3">
        <Pane
          title={titles.source}
          hint={marks > 0 ? `${marks} 处标记` : `${detail.source_text.length} 字符`}
          action={
            <div className="flex flex-wrap items-center gap-2">
              {sourceCode && (
                <SpeakButton
                  text={detail.source_text}
                  lang={sourceCode}
                  label="朗读原文"
                  caption="朗读"
                  captionClassName="hidden @min-[400px]:inline"
                  speakId={sourceSpeakId}
                />
              )}
              <CopyButton
                label="复制原文"
                copied={copied === "source"}
                onClick={() => void copy("source", detail.source_text)}
              />
            </div>
          }
          scrollRef={leftRef}
          onScroll={syncScroll("left")}
          footer={problemId === sourceSpeakId && <SpeakProblem id={sourceSpeakId} />}
        >
          <Prose text={detail.source_text} tone="source" issues={issues} />
        </Pane>

        <Pane
          title={titles.target}
          hint={`${detail.truncated ? "可能不完整 · " : ""}${detail.result_text.length} 字符`}
          action={
            <div className="flex flex-wrap items-center gap-2">
              {targetCode && (
                <SpeakButton
                  text={detail.result_text}
                  lang={targetCode}
                  label="朗读译文"
                  caption="朗读"
                  captionClassName="hidden @min-[400px]:inline"
                  disabled={!detail.result_text}
                />
              )}
              <CopyButton
                label="复制译文"
                copied={copied === "target"}
                disabled={!detail.result_text}
                onClick={() => void copy("target", detail.result_text)}
              />
            </div>
          }
          scrollRef={rightRef}
          onScroll={syncScroll("right")}
          footer={
            (detail.truncated || rightProblem) && (
              <div className="space-y-3">
                {rightProblem && <SpeakProblem id={rightProblem} />}
                {detail.truncated && (
                  <p
                    role="status"
                    className="rounded-lg border border-[rgba(240,180,94,0.35)] bg-[rgba(240,180,94,0.08)] px-3 py-2 text-[13px] leading-relaxed text-[#f0b45e]"
                  >
                    {detail.kind === "capture"
                      ? "这条截屏翻译记录有部分区域未能译出，对应片段保留了原文。"
                      : "这条历史记录在翻译时触到输出上限，最后一段可能不完整。"}
                  </p>
                )}
              </div>
            )
          }
        >
          <Prose text={detail.result_text} tone="target" />
        </Pane>
      </div>

      {studyState && savedStudy && (
        <StudyPanel
          study={studyState}
          check={savedStudy.check}
          open={studyOpen}
          onToggle={() => setToggled({ id: detail.id, open: !studyOpen })}
        />
      )}

      {gloss && glossAt && (
        <div
          className="fixed z-50 flex w-[300px] flex-col rounded-xl border border-line-strong bg-[#16161b] px-4 py-3 shadow-[0_18px_50px_-20px_rgba(0,0,0,0.9)]"
          style={{ ...glossAt, maxHeight: (window.innerHeight - 12) / scale - glossAt.top }}
          onMouseDown={(event) => event.stopPropagation()}
        >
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
