import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { cn } from "../../lib/cn";
import {
  formatHistoryTime,
  HISTORY_LIMIT,
  historyDirectionLabel,
  historyKindLabel,
  neighborIds,
  parseWordHistoryPayload,
} from "../../lib/history";
import {
  api,
  onHistoryChanged,
  type HistoryDetail,
  type HistoryKind,
  type HistorySummary,
} from "../../lib/ipc";
import { useSpeech } from "../../lib/speech";
import { ResultCard } from "../lookup/LookupView";
import { HistoryTextReview } from "./HistoryTextReview";

type KindFilter = "all" | HistoryKind;

const FILTERS: ReadonlyArray<{ value: KindFilter; label: string }> = [
  { value: "all", label: "全部" },
  { value: "word", label: "查词" },
  { value: "text", label: "翻译" },
  { value: "capture", label: "截图" },
];

/**
 * 翻译历史视图：展示最近 100 条查词 / 文本翻译 / 截屏翻译记录，
 * 支持搜索、分类筛选、离线复看完整结果与学习笔记、顺序复习（上一条 / 下一条）、单条删除与清空。
 */
export function HistoryView({
  onReopen,
}: {
  /** 用户在详情页点击「重新查询 / 重新翻译 / 按整句翻译」时切回查词页并实时发起 */
  onReopen: (target: { kind: HistoryKind; sourceText: string }) => void;
}) {
  const [items, setItems] = useState<HistorySummary[]>([]);
  const [total, setTotal] = useState(0);
  const [kindFilter, setKindFilter] = useState<KindFilter>("all");
  const [query, setQuery] = useState("");
  const [loading, setLoading] = useState(true);
  const [listError, setListError] = useState<string | null>(null);
  const [confirmClear, setConfirmClear] = useState(false);
  const [busyAction, setBusyAction] = useState(false);

  const [selectedId, setSelectedId] = useState<number | null>(null);
  const [detail, setDetail] = useState<HistoryDetail | null>(null);
  const [detailLoading, setDetailLoading] = useState(false);
  const [detailError, setDetailError] = useState<string | null>(null);
  const [detailMissing, setDetailMissing] = useState(false);

  const listRef = useRef<HTMLDivElement>(null);
  const listScrollTop = useRef(0);
  const listSeq = useRef(0);
  const detailSeq = useRef(0);
  const closeGlossRef = useRef<(() => boolean) | null>(null);

  const selectedIdRef = useRef(selectedId);
  selectedIdRef.current = selectedId;
  const confirmClearRef = useRef(confirmClear);
  confirmClearRef.current = confirmClear;

  const loadList = useCallback(
    async (opts?: { silent?: boolean; query?: string; kind?: KindFilter }) => {
      const q = opts?.query !== undefined ? opts.query : query;
      const k = opts?.kind !== undefined ? opts.kind : kindFilter;
      const my = ++listSeq.current;
      if (!opts?.silent) setLoading(true);
      try {
        const res = await api.listHistory({
          query: q.trim() || undefined,
          kind: k === "all" ? null : k,
          limit: HISTORY_LIMIT,
        });
        if (my !== listSeq.current) return;
        setItems(res.items);
        setTotal(res.total);
        setListError(null);
      } catch (err) {
        if (my !== listSeq.current) return;
        setListError(String(err).replace(/^Error:\s*/, ""));
      } finally {
        if (my === listSeq.current) setLoading(false);
      }
    },
    [query, kindFilter],
  );
  const loadListRef = useRef(loadList);
  loadListRef.current = loadList;

  // 搜索输入微防抖，筛选切换与清空搜索立刻查
  useEffect(() => {
    const trimmed = query.trim();
    if (!trimmed) {
      void loadList({ query: "", kind: kindFilter });
      return;
    }
    const timer = window.setTimeout(() => {
      void loadList({ query: trimmed, kind: kindFilter });
    }, 80);
    return () => window.clearTimeout(timer);
  }, [query, kindFilter, loadList]);

  const loadDetail = useCallback(async (id: number, opts?: { silent?: boolean }) => {
    const my = ++detailSeq.current;
    if (!opts?.silent) {
      setDetailLoading(true);
      setDetailError(null);
      setDetailMissing(false);
      setDetail(null);
    }
    try {
      const found = await api.getHistoryDetail(id);
      if (my !== detailSeq.current) return;
      if (!found) {
        setDetail(null);
        setDetailMissing(true);
      } else {
        setDetail(found);
        setDetailMissing(false);
      }
      setDetailError(null);
    } catch (err) {
      if (my !== detailSeq.current) return;
      setDetailError(String(err).replace(/^Error:\s*/, ""));
    } finally {
      if (my === detailSeq.current) setDetailLoading(false);
    }
  }, []);

  const openDetail = useCallback(
    (id: number) => {
      if (selectedIdRef.current === null && listRef.current) {
        listScrollTop.current = listRef.current.scrollTop;
      }
      // 同步更新 ref：避免 React 提交前触发的 history-changed 事件读到旧 selectedId 把新详情顶掉
      selectedIdRef.current = id;
      useSpeech.getState().stop();
      setConfirmClear(false);
      setSelectedId(id);
      void loadDetail(id);
    },
    [loadDetail],
  );

  const closeDetail = useCallback(() => {
    selectedIdRef.current = null;
    useSpeech.getState().stop();
    detailSeq.current += 1;
    setSelectedId(null);
    setDetail(null);
    setDetailError(null);
    setDetailMissing(false);
    setDetailLoading(false);
  }, []);

  // 从详情返回列表时恢复之前滚到的位置，连续复习不用从头找
  useLayoutEffect(() => {
    if (selectedId === null && listRef.current) {
      listRef.current.scrollTop = listScrollTop.current;
    }
  }, [selectedId]);

  // 监听后台变更（例如截屏翻译完成、或学习笔记异步回写到当前打开的记录）；挂一次，不随输入重建
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void onHistoryChanged(() => {
      void loadListRef.current({ silent: true });
      const current = selectedIdRef.current;
      if (current !== null) void loadDetail(current, { silent: true });
    })
      .then((fn) => {
        if (disposed) fn();
        else unlisten = fn;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [loadDetail]);

  // Esc 优先级：先关划词浮层 → 再取消清空确认 → 再从详情退回列表 → 最后交给 App 退回查词页
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.isComposing || event.keyCode === 229) return;
      if (event.key !== "Escape") return;
      if (closeGlossRef.current?.()) {
        event.preventDefault();
        event.stopImmediatePropagation();
        return;
      }
      if (confirmClearRef.current) {
        event.preventDefault();
        event.stopImmediatePropagation();
        setConfirmClear(false);
        return;
      }
      if (selectedIdRef.current !== null) {
        event.preventDefault();
        event.stopImmediatePropagation();
        closeDetail();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [closeDetail]);

  const nav = useMemo(
    () => (selectedId !== null ? neighborIds(items, selectedId) : { index: -1, total: items.length, prevId: null, nextId: null }),
    [items, selectedId],
  );

  const handleDelete = async (id: number) => {
    if (busyAction) return;
    setBusyAction(true);
    const nextAfterDelete = selectedIdRef.current === id ? (nav.nextId ?? nav.prevId) : null;
    try {
      await api.deleteHistoryItem(id);
      if (selectedIdRef.current === id) {
        if (nextAfterDelete !== null) openDetail(nextAfterDelete);
        else closeDetail();
      }
      await loadListRef.current({ silent: true });
    } catch (err) {
      const msg = String(err).replace(/^Error:\s*/, "");
      if (selectedIdRef.current === id) setDetailError(msg);
      else setListError(msg);
    } finally {
      setBusyAction(false);
    }
  };

  const handleClearAll = async () => {
    if (busyAction) return;
    setBusyAction(true);
    try {
      await api.clearHistory();
      setConfirmClear(false);
      closeDetail();
      setQuery("");
      setKindFilter("all");
      await loadList({ silent: true, query: "", kind: "all" });
    } catch (err) {
      setListError(String(err).replace(/^Error:\s*/, ""));
    } finally {
      setBusyAction(false);
    }
  };

  if (selectedId !== null) {
    return (
      <HistoryDetailPane
        detail={detail}
        loading={detailLoading}
        error={detailError}
        missing={detailMissing}
        nav={nav}
        busyDelete={busyAction}
        closeGlossRef={closeGlossRef}
        onBack={closeDetail}
        onSelect={openDetail}
        onRetryLoad={() => void loadDetail(selectedId)}
        onDelete={() => void handleDelete(selectedId)}
        onReopen={onReopen}
      />
    );
  }

  const filtered = query.trim().length > 0 || kindFilter !== "all";

  return (
    <div className="flex h-full min-h-0 flex-col gap-3">
      {/* 顶部工具条：计数 + 分类筛选 + 清空确认 */}
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2.5">
        <div className="flex flex-wrap items-center gap-2.5">
          <div className="flex items-center gap-1 rounded-lg border border-line bg-black/20 p-1">
            {FILTERS.map((filter) => (
              <button
                key={filter.value}
                type="button"
                aria-pressed={kindFilter === filter.value}
                onClick={() => {
                  setConfirmClear(false);
                  setKindFilter(filter.value);
                }}
                className={cn(
                  "whitespace-nowrap rounded-md px-3 py-1 text-[13.5px]",
                  kindFilter === filter.value
                    ? "bg-[rgba(248,246,241,0.14)] font-medium text-paper"
                    : "text-muted hover:text-paper",
                )}
              >
                {filter.label}
              </button>
            ))}
          </div>
          <span className="font-mono text-[13px] text-subtle">
            {filtered
              ? `命中 ${items.length} 条 · 共 ${total} / ${HISTORY_LIMIT} 条`
              : `共 ${total} / ${HISTORY_LIMIT} 条`}
          </span>
        </div>

        <div className="flex items-center gap-2">
          {confirmClear ? (
            <>
              <span className="text-[13px] text-[#f0b45e]">清空全部 {total} 条历史？</span>
              <button
                type="button"
                disabled={busyAction}
                onClick={() => void handleClearAll()}
                className="whitespace-nowrap rounded-md border border-[rgba(255,107,74,0.55)] bg-[rgba(255,82,48,0.14)] px-3 py-1 text-[13px] font-medium text-[#f6b09b] hover:bg-[rgba(255,82,48,0.22)] disabled:opacity-50"
              >
                确认清空
              </button>
              <button
                type="button"
                disabled={busyAction}
                onClick={() => setConfirmClear(false)}
                className="whitespace-nowrap rounded-md border border-line px-2.5 py-1 text-[13px] text-muted hover:border-line-strong hover:text-paper disabled:opacity-50"
              >
                取消
              </button>
            </>
          ) : (
            <button
              type="button"
              disabled={total === 0 || busyAction}
              onClick={() => setConfirmClear(true)}
              className="whitespace-nowrap rounded-md border border-line px-3 py-1 text-[13px] text-muted hover:border-line-strong hover:text-paper disabled:opacity-40"
            >
              清空历史
            </button>
          )}
        </div>
      </div>

      {/* 搜索框：自绘中文占位符（WKWebView 里 input placeholder 渲染不出中文） */}
      <div className="flex shrink-0 items-center gap-3 rounded-xl border border-line-strong bg-black/25 px-4 py-2.5">
        <span aria-hidden="true" className="font-mono text-[14px] text-subtle">
          ⌕
        </span>
        <div className="relative min-w-0 flex-1">
          <input
            type="text"
            value={query}
            aria-label="搜索历史记录的原文或译文"
            onChange={(event) => setQuery(event.currentTarget.value)}
            className="w-full bg-transparent text-[15.5px] leading-[1.5] text-paper focus:outline-none"
          />
          {query.length === 0 && (
            <span
              aria-hidden="true"
              className="pointer-events-none absolute inset-y-0 left-0 flex items-center text-[15.5px] text-subtle"
            >
              搜索原文、译文或词条（在最近 {HISTORY_LIMIT} 条中全文匹配）
            </span>
          )}
        </div>
        {query.length > 0 && (
          <button
            type="button"
            onClick={() => setQuery("")}
            className="shrink-0 rounded-md border border-line px-2 py-0.5 text-[12.5px] text-muted hover:border-line-strong hover:text-paper"
          >
            清除
          </button>
        )}
      </div>

      {listError && (
        <div
          role="alert"
          className="flex shrink-0 items-center justify-between gap-3 rounded-lg border border-[rgba(255,82,48,0.35)] bg-[rgba(255,82,48,0.08)] px-4 py-2.5 text-[13.5px] text-[#f6b09b]"
        >
          <span>读取历史失败：{listError}</span>
          <button
            type="button"
            onClick={() => void loadList()}
            className="shrink-0 rounded-md border border-line-strong px-2.5 py-1 text-[12.5px] text-paper hover:bg-[rgba(248,246,241,0.06)]"
          >
            重试
          </button>
        </div>
      )}

      {/* 列表主体 */}
      <div ref={listRef} className="min-h-0 flex-1 overflow-y-auto pr-0.5">
        {loading && items.length === 0 ? (
          <div className="flex h-full items-center justify-center text-[15px] text-muted">读取历史记录中…</div>
        ) : listError && items.length === 0 ? null : items.length === 0 ? (
          <HistoryEmpty filtered={filtered} onResetFilter={() => { setQuery(""); setKindFilter("all"); }} />
        ) : (
          <ul className="space-y-2 pb-1">
            {items.map((item) => (
              <HistoryRow
                key={item.id}
                item={item}
                disabled={busyAction}
                onOpen={() => openDetail(item.id)}
                onDelete={() => void handleDelete(item.id)}
              />
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}

export function HistoryRow({
  item,
  disabled,
  onOpen,
  onDelete,
  nowMs,
}: {
  item: HistorySummary;
  disabled?: boolean;
  onOpen: () => void;
  onDelete: () => void;
  nowMs?: number;
}) {
  const direction = historyDirectionLabel(item);
  const showHeadword =
    item.kind === "word" &&
    item.headword &&
    item.headword.trim().toLowerCase() !== item.source_preview.trim().toLowerCase();

  return (
    <li className="group relative rounded-xl border border-line bg-panel transition-colors hover:border-line-strong">
      <div className="flex items-start gap-3 px-4 py-3">
        <button
          type="button"
          onClick={onOpen}
          className="min-w-0 flex-1 text-left focus:outline-none"
        >
          <div className="flex flex-wrap items-center gap-2 text-[12.5px]">
            <span
              className={cn(
                "rounded px-2 py-0.5 font-medium",
                item.kind === "word"
                  ? "bg-[rgba(255,125,94,0.16)] text-acc"
                  : item.kind === "capture"
                    ? "bg-[rgba(143,176,122,0.16)] text-[#a9cf92]"
                    : "bg-[rgba(248,246,241,0.1)] text-muted",
              )}
            >
              {historyKindLabel(item.kind)}
            </span>
            {direction && <span className="font-mono text-subtle">{direction}</span>}
            {item.has_study_notes && (
              <span className="rounded border border-[rgba(143,176,122,0.4)] px-1.5 py-0.2 text-[11.5px] text-[#a9cf92]">
                含笔记
              </span>
            )}
            {item.truncated && (
              <span className="rounded border border-[rgba(240,180,94,0.45)] px-1.5 py-0.2 text-[11.5px] text-[#f0b45e]">
                可能不完整
              </span>
            )}
            {item.untranslated && (
              <span className="rounded border border-[rgba(240,180,94,0.45)] px-1.5 py-0.2 text-[11.5px] text-[#f0b45e]">
                未译成英文
              </span>
            )}
            <span className="ml-auto font-mono text-[12px] text-subtle">
              {formatHistoryTime(item.created_at, nowMs)}
            </span>
          </div>

          <p className="mt-1.5 truncate text-[16px] font-medium leading-snug text-paper">
            {showHeadword ? (
              <>
                <span>{item.source_preview}</span>
                <span aria-hidden="true" className="px-2 font-mono text-acc">
                  →
                </span>
                <span>{item.headword}</span>
              </>
            ) : (
              item.source_preview
            )}
          </p>

          <p className="mt-1 line-clamp-2 text-[14.5px] leading-relaxed text-muted">{item.result_preview}</p>
        </button>

        <button
          type="button"
          aria-label={`删除历史记录 ${item.source_preview}`}
          title="删除这条记录"
          disabled={disabled}
          onClick={(event) => {
            event.stopPropagation();
            onDelete();
          }}
          className="mt-0.5 shrink-0 rounded-md border border-transparent px-2 py-1 text-[12.5px] text-subtle opacity-70 hover:border-line hover:text-[#f6b09b] group-hover:opacity-100 disabled:opacity-30"
        >
          删除
        </button>
      </div>
    </li>
  );
}

export function HistoryDetailPane({
  detail,
  loading,
  error,
  missing,
  nav,
  busyDelete,
  closeGlossRef,
  onBack,
  onSelect,
  onRetryLoad,
  onDelete,
  onReopen,
  nowMs,
}: {
  detail: HistoryDetail | null;
  loading: boolean;
  error: string | null;
  missing: boolean;
  nav: { index: number; total: number; prevId: number | null; nextId: number | null };
  busyDelete: boolean;
  closeGlossRef?: React.MutableRefObject<(() => boolean) | null>;
  onBack: () => void;
  onSelect: (id: number) => void;
  onRetryLoad: () => void;
  onDelete: () => void;
  onReopen: (target: { kind: HistoryKind; sourceText: string }) => void;
  nowMs?: number;
}) {
  const speechProblem = useSpeech((state) => state.problem?.message);
  const parsedWord = useMemo(
    () => (detail?.kind === "word" ? parseWordHistoryPayload(detail.source_text, detail.payload_json) : null),
    [detail],
  );
  const direction = detail ? historyDirectionLabel(detail) : null;

  return (
    <div className="flex h-full min-h-0 flex-col gap-3">
      {/* 详情顶部导航条：返回 + 上/下一条复习 + 元信息 + 重新查询/删除 */}
      <header className="flex shrink-0 flex-wrap items-center justify-between gap-2.5 border-b border-line pb-2.5">
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={onBack}
            className="whitespace-nowrap rounded-md border border-line px-3 py-1 text-[13.5px] text-muted hover:border-line-strong hover:text-paper"
          >
            ← 返回历史
          </button>

          {nav.index >= 0 && (
            <div className="flex items-center gap-1.5">
              <button
                type="button"
                disabled={nav.prevId === null}
                onClick={() => nav.prevId !== null && onSelect(nav.prevId)}
                className="whitespace-nowrap rounded-md border border-line px-2.5 py-1 text-[13px] text-muted hover:border-line-strong hover:text-paper disabled:opacity-40"
              >
                上一条
              </button>
              <span className="font-mono text-[12.5px] text-subtle">
                {nav.index + 1} / {nav.total}
              </span>
              <button
                type="button"
                disabled={nav.nextId === null}
                onClick={() => nav.nextId !== null && onSelect(nav.nextId)}
                className="whitespace-nowrap rounded-md border border-line px-2.5 py-1 text-[13px] text-muted hover:border-line-strong hover:text-paper disabled:opacity-40"
              >
                下一条
              </button>
            </div>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {!loading && !missing && detail && (
            <span className="font-mono text-[12.5px] text-subtle">
              {historyKindLabel(detail.kind)}
              {direction ? ` · ${direction}` : ""}
              {` · ${formatHistoryTime(detail.created_at, nowMs)}`}
              {detail.model ? ` · ${detail.model}` : ""}
            </span>
          )}
          {!loading && !missing && detail && (
            <button
              type="button"
              onClick={() => onReopen({ kind: detail.kind, sourceText: detail.source_text })}
              className="whitespace-nowrap rounded-md border border-line px-2.5 py-1 text-[13px] text-muted hover:border-line-strong hover:text-paper"
            >
              {detail.kind === "word" ? "重新查词" : "重新翻译"}
            </button>
          )}
          <button
            type="button"
            disabled={busyDelete || loading || missing || !detail}
            onClick={onDelete}
            className="whitespace-nowrap rounded-md border border-line px-2.5 py-1 text-[13px] text-subtle hover:border-[rgba(255,107,74,0.45)] hover:text-[#f6b09b] disabled:opacity-40"
          >
            删除
          </button>
        </div>
      </header>

      {loading ? (
        <div className="flex min-h-0 flex-1 items-center justify-center text-[15px] text-muted">读取记录详情中…</div>
      ) : error ? (
        <div
          role="alert"
          className="rounded-xl border border-[rgba(255,82,48,0.35)] bg-[rgba(255,82,48,0.08)] p-5 text-[14.5px] text-[#f6b09b]"
        >
          <p>读取记录失败：{error}</p>
          <div className="mt-3 flex gap-2">
            <button
              type="button"
              onClick={onRetryLoad}
              className="rounded-md border border-line-strong px-3 py-1.5 text-[13px] text-paper hover:bg-[rgba(248,246,241,0.06)]"
            >
              重试
            </button>
            <button
              type="button"
              onClick={onBack}
              className="rounded-md border border-line px-3 py-1.5 text-[13px] text-muted hover:text-paper"
            >
              返回列表
            </button>
          </div>
        </div>
      ) : missing || !detail ? (
        <div className="flex min-h-0 flex-1 flex-col items-center justify-center gap-3 text-center">
          <p className="text-[15.5px] text-muted">这条历史记录已被删除，或已超出最近 {HISTORY_LIMIT} 条上限。</p>
          <button
            type="button"
            onClick={onBack}
            className="rounded-md border border-line-strong px-4 py-1.5 text-[13.5px] text-paper hover:bg-[rgba(248,246,241,0.06)]"
          >
            返回历史列表
          </button>
        </div>
      ) : detail.kind === "word" ? (
        <div className="flex min-h-0 flex-1 flex-col gap-2">
          <div className="min-h-0 flex-1 overflow-y-auto pr-0.5">
            {parsedWord?.ok ? (
              <ResultCard
                query={detail.source_text}
                entry={parsedWord.entry}
                preview={null}
                warnings={parsedWord.warnings}
                untranslated={parsedWord.untranslated}
                correction={parsedWord.correction}
                onTranslateWhole={() => onReopen({ kind: "text", sourceText: detail.source_text })}
              />
            ) : (
              <div className="rounded-2xl border border-line bg-panel p-6">
                <p
                  role="status"
                  className="mb-4 rounded-lg border border-[rgba(240,180,94,0.4)] bg-[rgba(240,180,94,0.08)] px-4 py-2.5 text-[14px] text-[#f0b45e]"
                >
                  这条查词记录的完整卡片数据损坏或缺失，以下为保存的摘要。可以点击右上角「重新查词」重新获取。
                </p>
                <p className="font-serif text-[32px] font-semibold text-paper">
                  {detail.headword || detail.source_text}
                </p>
                {detail.headword && detail.headword !== detail.source_text && (
                  <p className="mt-1 text-[14px] text-subtle">原输入：{detail.source_text}</p>
                )}
                <p className="mt-4 whitespace-pre-wrap text-[16px] leading-relaxed text-[#e6e1d8]">
                  {detail.result_text}
                </p>
              </div>
            )}
          </div>
          {speechProblem && (
            <p role="alert" className="shrink-0 px-1 text-[13px] leading-relaxed text-[#f0b45e]">
              {speechProblem}
            </p>
          )}
        </div>
      ) : (
        <HistoryTextReview detail={detail} closeGlossRef={closeGlossRef} />
      )}
    </div>
  );
}

function HistoryEmpty({ filtered, onResetFilter }: { filtered: boolean; onResetFilter: () => void }) {
  if (filtered) {
    return (
      <div className="flex min-h-full flex-col items-center justify-center px-6 text-center">
        <p className="text-[17px] text-[#e6e1d8]">没有找到匹配的历史记录</p>
        <p className="mt-2 text-[14.5px] text-muted">换个关键词，或者切回「全部」查看最近 {HISTORY_LIMIT} 条记录。</p>
        <button
          type="button"
          onClick={onResetFilter}
          className="mt-4 rounded-md border border-line-strong px-4 py-1.5 text-[14px] text-paper hover:bg-[rgba(248,246,241,0.06)]"
        >
          查看全部记录
        </button>
      </div>
    );
  }
  return (
    <div className="flex min-h-full flex-col items-center justify-center px-6 text-center">
      <p className="text-[18px] text-[#e6e1d8]">还没有翻译历史</p>
      <p className="mt-2.5 text-[15px] leading-relaxed text-muted">
        查词、句子或长文翻译、截屏翻译的结果都会自动存在本地，
        <br />
        最多保留最近 {HISTORY_LIMIT} 条，随时点开离线复习和朗读。
      </p>
    </div>
  );
}
