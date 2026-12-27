import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { cn } from "../../lib/cn";
import {
  api,
  onRankingsUpdated,
  type MistakeSubKind,
  type RankingBoard,
  type RankingItem,
  type RankingListResponse,
} from "../../lib/ipc";
import {
  boardDescription,
  boardLabel,
  formatWindowRange,
  frequencyPercent,
  lookupTargetWord,
  RANKING_LIMIT,
  RANKING_PAGE_SIZE,
  RANKING_WINDOW_DAYS,
  subKindLabel,
} from "../../lib/rankings";
import { useSpeech } from "../../lib/speech";
import { SpeakButton } from "../lookup/SpeakButton";

const BOARDS: ReadonlyArray<{ value: RankingBoard; label: string }> = [
  { value: "lookup_word", label: "高频查词" },
  { value: "lookup_grammar", label: "高频语法" },
  { value: "mistake", label: "高频易错" },
];

type MistakeFilter = "all" | MistakeSubKind;

const MISTAKE_FILTERS: ReadonlyArray<{ value: MistakeFilter; label: string }> = [
  { value: "all", label: "全部" },
  { value: "mistake_word", label: "易错词" },
  { value: "mistake_grammar", label: "易错语法" },
  { value: "mistake_pattern", label: "易错句型" },
];

/**
 * 滚动 30 天学习排行榜：
 * - 高频查词（直接查词、划词查义与跨句重复实词/短语）
 * - 高频语法（跨句重复出现的英文语法结构与句型）
 * - 高频易错（易错词、易错语法、易错句型）
 * 每日按本地自然日自动滚动重排，每榜上限 1000 条。
 */
export function RankingsView({
  onLookupWord,
}: {
  /** 点击词汇项的「查词」时切回查词页查看完整义项卡 */
  onLookupWord: (word: string) => void;
}) {
  const [board, setBoard] = useState<RankingBoard>("lookup_word");
  const [mistakeSub, setMistakeSub] = useState<MistakeFilter>("all");
  const [query, setQuery] = useState("");
  const [data, setData] = useState<RankingListResponse | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [expandedKey, setExpandedKey] = useState<string | null>(null);
  const [visibleCount, setVisibleCount] = useState(RANKING_PAGE_SIZE);
  const [confirmClear, setConfirmClear] = useState(false);
  const [busyAction, setBusyAction] = useState(false);

  const loadSeq = useRef(0);
  const confirmClearRef = useRef(confirmClear);
  confirmClearRef.current = confirmClear;

  const setConfirmClearSync = useCallback((next: boolean) => {
    confirmClearRef.current = next;
    setConfirmClear(next);
  }, []);

  const load = useCallback(
    async (opts?: { silent?: boolean; board?: RankingBoard; sub?: MistakeFilter; query?: string }) => {
      const targetBoard = opts?.board ?? board;
      const targetSub = opts?.sub ?? mistakeSub;
      const targetQuery = opts?.query !== undefined ? opts.query : query;
      const my = ++loadSeq.current;
      if (!opts?.silent) setLoading(true);
      try {
        const res = await api.listRankings({
          board: targetBoard,
          subKind: targetBoard === "mistake" && targetSub !== "all" ? targetSub : null,
          query: targetQuery.trim() || undefined,
          limit: RANKING_LIMIT,
        });
        if (my !== loadSeq.current) return;
        setData(res);
        setLoadError(null);
      } catch (err) {
        if (my !== loadSeq.current) return;
        setLoadError(String(err).replace(/^Error:\s*/, ""));
      } finally {
        if (my === loadSeq.current) setLoading(false);
      }
    },
    [board, mistakeSub, query],
  );
  const loadRef = useRef(load);
  loadRef.current = load;

  useEffect(() => {
    setVisibleCount(RANKING_PAGE_SIZE);
    const trimmed = query.trim();
    if (!trimmed) {
      void load({ board, sub: mistakeSub, query: "" });
      return;
    }
    const timer = window.setTimeout(() => {
      void load({ board, sub: mistakeSub, query: trimmed });
    }, 80);
    return () => window.clearTimeout(timer);
  }, [board, mistakeSub, query, load]);

  // 订阅后台更新（新查词/翻译/学习笔记/每日跨天自动重排）；挂一次不随输入重建
  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void onRankingsUpdated(() => {
      void loadRef.current({ silent: true });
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
  }, []);

  // Esc 优先取消清空确认，否则交给 App 退回查词页
  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.isComposing || event.keyCode === 229) return;
      if (event.key !== "Escape") return;
      if (confirmClearRef.current) {
        event.preventDefault();
        event.stopImmediatePropagation();
        setConfirmClearSync(false);
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [setConfirmClearSync]);

  const items = data?.items ?? [];
  const boardTotal = data?.board_total ?? 0;
  const matchedTotal = data?.matched_total ?? items.length;
  const maxHits = useMemo(() => (items.length > 0 ? Math.max(...items.map((i) => i.total_hits)) : 0), [items]);
  const visibleItems = useMemo(() => items.slice(0, visibleCount), [items, visibleCount]);
  const speechProblem = useSpeech((state) => state.problem?.message);

  const handleDelete = async (item: RankingItem) => {
    if (busyAction) return;
    setBusyAction(true);
    try {
      await api.deleteRankingItem(item.board, item.item_key);
      if (expandedKey === `${item.board}:${item.item_key}`) setExpandedKey(null);
      await loadRef.current({ silent: true });
    } catch (err) {
      setLoadError(String(err).replace(/^Error:\s*/, ""));
    } finally {
      setBusyAction(false);
    }
  };

  const handleClearBoard = async () => {
    if (busyAction) return;
    setBusyAction(true);
    try {
      await api.clearRankings(board);
      setConfirmClearSync(false);
      setExpandedKey(null);
      setQuery("");
      setMistakeSub("all");
      await loadRef.current({ silent: true, board, sub: "all", query: "" });
    } catch (err) {
      setLoadError(String(err).replace(/^Error:\s*/, ""));
    } finally {
      setBusyAction(false);
    }
  };

  const filtered = query.trim().length > 0 || (board === "mistake" && mistakeSub !== "all");
  const windowLabel = data ? formatWindowRange(data.window_start, data.window_end) : `近 ${RANKING_WINDOW_DAYS} 天`;

  return (
    <div className="flex h-full min-h-0 flex-col gap-3">
      {/* 顶部榜单切换 + 滚动窗口信息 + 清空本榜 */}
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2.5">
        <div className="flex flex-wrap items-center gap-2.5">
          <div className="flex items-center gap-1 rounded-lg border border-line bg-black/20 p-1">
            {BOARDS.map((item) => (
              <button
                key={item.value}
                type="button"
                aria-pressed={board === item.value}
                onClick={() => {
                  setConfirmClearSync(false);
                  setExpandedKey(null);
                  setBoard(item.value);
                }}
                className={cn(
                  "whitespace-nowrap rounded-md px-3 py-1 text-[13.5px]",
                  board === item.value
                    ? "bg-[rgba(248,246,241,0.14)] font-medium text-paper"
                    : "text-muted hover:text-paper",
                )}
              >
                {item.label}
              </button>
            ))}
          </div>

          {board === "mistake" && (
            <div className="flex items-center gap-1 rounded-lg border border-line bg-black/15 p-1">
              {MISTAKE_FILTERS.map((sub) => (
                <button
                  key={sub.value}
                  type="button"
                  aria-pressed={mistakeSub === sub.value}
                  onClick={() => {
                    setConfirmClearSync(false);
                    setMistakeSub(sub.value);
                  }}
                  className={cn(
                    "whitespace-nowrap rounded-md px-2.5 py-0.5 text-[12.5px]",
                    mistakeSub === sub.value
                      ? "bg-[rgba(255,125,94,0.18)] font-medium text-acc"
                      : "text-subtle hover:text-paper",
                  )}
                >
                  {sub.label}
                </button>
              ))}
            </div>
          )}
        </div>

        <div className="flex items-center gap-2">
          {confirmClear ? (
            <>
              <span className="text-[13px] text-[#f0b45e]">清空「{boardLabel(board)}」全部 {boardTotal} 条？</span>
              <button
                type="button"
                disabled={busyAction}
                onClick={() => void handleClearBoard()}
                className="whitespace-nowrap rounded-md border border-[rgba(255,107,74,0.55)] bg-[rgba(255,82,48,0.14)] px-3 py-1 text-[13px] font-medium text-[#f6b09b] hover:bg-[rgba(255,82,48,0.22)] disabled:opacity-50"
              >
                确认清空
              </button>
              <button
                type="button"
                disabled={busyAction}
                onClick={() => setConfirmClearSync(false)}
                className="whitespace-nowrap rounded-md border border-line px-2.5 py-1 text-[13px] text-muted hover:border-line-strong hover:text-paper disabled:opacity-50"
              >
                取消
              </button>
            </>
          ) : (
            <button
              type="button"
              disabled={boardTotal === 0 || busyAction}
              onClick={() => setConfirmClearSync(true)}
              className="whitespace-nowrap rounded-md border border-line px-3 py-1 text-[13px] text-muted hover:border-line-strong hover:text-paper disabled:opacity-40"
            >
              清空本榜
            </button>
          )}
        </div>
      </div>

      {/* 滚动 30 天状态条 + 计数 */}
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 px-0.5 text-[13px] text-subtle">
        <span>{boardDescription(board)}</span>
        <span className="font-mono text-[12.5px]">
          近 {RANKING_WINDOW_DAYS} 天（{windowLabel}）· 每日自动更新 ·{" "}
          {filtered
            ? `命中 ${matchedTotal} 条 · 共 ${boardTotal} / ${RANKING_LIMIT} 条`
            : `共 ${boardTotal} / ${RANKING_LIMIT} 条`}
        </span>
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
            aria-label="搜索排行榜中的词条、语法或例句"
            onChange={(event) => setQuery(event.currentTarget.value)}
            className="w-full bg-transparent text-[15.5px] leading-[1.5] text-paper focus:outline-none"
          />
          {query.length === 0 && (
            <span
              aria-hidden="true"
              className="pointer-events-none absolute inset-y-0 left-0 flex items-center text-[15.5px] text-subtle"
            >
              搜索「{boardLabel(board)}」中的词条、规则或例句（最多 {RANKING_LIMIT} 条）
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

      {loadError && (
        <div
          role="alert"
          className="flex shrink-0 items-center justify-between gap-3 rounded-lg border border-[rgba(255,82,48,0.35)] bg-[rgba(255,82,48,0.08)] px-4 py-2.5 text-[13.5px] text-[#f6b09b]"
        >
          <span>读取排行失败：{loadError}</span>
          <button
            type="button"
            onClick={() => void load()}
            className="shrink-0 rounded-md border border-line-strong px-2.5 py-1 text-[12.5px] text-paper hover:bg-[rgba(248,246,241,0.06)]"
          >
            重试
          </button>
        </div>
      )}

      {/* 榜单主体 */}
      <div className="min-h-0 flex-1 overflow-y-auto pr-0.5">
        {loading && items.length === 0 ? (
          <div className="flex h-full items-center justify-center text-[15px] text-muted">计算近 30 天排行中…</div>
        ) : loadError && items.length === 0 ? null : items.length === 0 ? (
          <RankingsEmpty
            board={board}
            filtered={filtered}
            onResetFilter={() => {
              setQuery("");
              setMistakeSub("all");
            }}
          />
        ) : (
          <div className="space-y-2 pb-2">
            <ol className="space-y-2">
              {visibleItems.map((item) => {
                const rowId = `${item.board}:${item.item_key}`;
                return (
                  <RankingRow
                    key={rowId}
                    item={item}
                    maxHits={maxHits}
                    open={expandedKey === rowId}
                    disabled={busyAction}
                    onToggle={() => setExpandedKey((cur) => (cur === rowId ? null : rowId))}
                    onLookupWord={onLookupWord}
                    onDelete={() => void handleDelete(item)}
                  />
                );
              })}
            </ol>

            {visibleCount < items.length && (
              <div className="flex justify-center pt-2">
                <button
                  type="button"
                  onClick={() => setVisibleCount((n) => Math.min(items.length, n + RANKING_PAGE_SIZE))}
                  className="rounded-lg border border-line px-4 py-2 text-[13.5px] text-muted hover:border-line-strong hover:text-paper"
                >
                  加载更多（已显示 {visibleItems.length} / {items.length} 条）
                </button>
              </div>
            )}
          </div>
        )}
      </div>

      {speechProblem && (
        <p role="alert" className="shrink-0 px-1 text-[13px] leading-relaxed text-[#f0b45e]">
          {speechProblem}
        </p>
      )}
    </div>
  );
}

export function RankingRow({
  item,
  maxHits,
  open,
  disabled,
  onToggle,
  onLookupWord,
  onDelete,
}: {
  item: RankingItem;
  maxHits: number;
  open: boolean;
  disabled?: boolean;
  onToggle: () => void;
  onLookupWord: (word: string) => void;
  onDelete: () => void;
}) {
  const barWidth = frequencyPercent(item.total_hits, maxHits);
  const lookupWord = lookupTargetWord(item);
  const isTop3 = item.rank <= 3;

  return (
    <li className="group rounded-xl border border-line bg-panel transition-colors hover:border-line-strong">
      <div className="flex items-start gap-3 px-4 py-3">
        {/* 排名数字 */}
        <span
          className={cn(
            "mt-0.5 w-9 shrink-0 font-mono text-[14px] font-semibold",
            isTop3 ? "text-acc" : "text-subtle",
          )}
        >
          #{item.rank}
        </span>

        {/* 可点击展开例句的主内容区 */}
        <div className="min-w-0 flex-1">
          <button
            type="button"
            aria-expanded={open}
            onClick={onToggle}
            className="w-full text-left focus:outline-none"
          >
            <div className="flex flex-wrap items-baseline gap-x-2.5 gap-y-1">
              <span className="text-[16.5px] font-semibold leading-snug text-paper">{item.display_label}</span>
              <span
                className={cn(
                  "rounded px-1.5 py-0.5 text-[11.5px] font-medium",
                  item.board === "mistake"
                    ? "bg-[rgba(255,82,48,0.14)] text-[#f6b09b]"
                    : item.board === "lookup_grammar"
                      ? "bg-[rgba(143,176,122,0.16)] text-[#a9cf92]"
                      : item.sub_kind === "word"
                        ? "bg-[rgba(255,125,94,0.16)] text-acc"
                        : "bg-[rgba(248,246,241,0.1)] text-muted",
                )}
              >
                {subKindLabel(item.sub_kind)}
              </span>
              {item.secondary_label && (
                <span className="truncate font-mono text-[12.5px] text-subtle">{item.secondary_label}</span>
              )}
              <span className="ml-auto shrink-0 font-mono text-[13px] text-muted">
                <b className="font-semibold text-paper">{item.total_hits}</b> 次 · {item.active_days} 天
                {item.sentence_count > 0 ? ` · ${item.sentence_count} 句` : ""}
              </span>
            </div>

            {item.explanation && (
              <p className="mt-1 line-clamp-2 text-[14px] leading-relaxed text-muted">{item.explanation}</p>
            )}

            {/* 频次条：与 SenseCard 保持统一视觉语言 */}
            <div className="mt-2.5 h-[3px] w-full overflow-hidden rounded-full bg-[rgba(248,246,241,0.1)]">
              <div
                className={cn(
                  "h-full rounded-full",
                  item.board === "mistake"
                    ? "bg-[#ff6b4a]"
                    : item.board === "lookup_grammar"
                      ? "bg-[#8fb07a]"
                      : "bg-acc-strong",
                )}
                style={{ width: `${barWidth}%`, opacity: isTop3 ? 0.95 : 0.65 }}
              />
            </div>
          </button>

          {/* 展开区：展示最近 3 条真实原句 / 错句对照，方便直接复习 */}
          {open && (
            <div className="mt-3 space-y-2 rounded-lg border border-line bg-black/20 px-3.5 py-3">
              {item.examples.length > 0 ? (
                <>
                  <p className="text-[12px] text-subtle">最近遇到的原句 / 错句（共 {item.examples.length} 条）</p>
                  <ul className="space-y-2.5">
                    {item.examples.map((ex, idx) => (
                      <li key={`${ex.day_key}-${idx}`} className="border-b border-[rgba(248,246,241,0.08)] pb-2 last:border-b-0 last:pb-0">
                        {ex.wrong_text && ex.right_text && (
                          <p className="text-[14.5px] leading-relaxed">
                            <del className="text-[#f6b09b] decoration-[#ff6b4a]">{ex.wrong_text}</del>
                            <span aria-hidden="true" className="px-2 font-mono text-subtle">
                              →
                            </span>
                            <ins className="font-semibold text-[#a9cf92] no-underline">{ex.right_text}</ins>
                            {ex.right_text !== "(删掉)" && /^[A-Za-z]/.test(ex.right_text) && (
                              <SpeakButton
                                text={ex.right_text}
                                lang="en"
                                label={`朗读 ${ex.right_text}`}
                                className="ml-2 align-middle"
                              />
                            )}
                          </p>
                        )}
                        {ex.sentence_text && (
                          <p className="mt-0.5 text-[14px] leading-relaxed text-[#e6e1d8]">
                            <span>{ex.sentence_text}</span>
                            {item.board !== "mistake" &&
                              !ex.sentence_text.includes("→") &&
                              /^[A-Za-z"'(]/.test(ex.sentence_text) && (
                                <SpeakButton
                                  text={ex.sentence_text}
                                  lang="en"
                                  label="朗读例句"
                                  className="ml-2 align-middle"
                                />
                              )}
                          </p>
                        )}
                        <div className="mt-0.5 flex flex-wrap items-center justify-between gap-2 text-[12.5px] text-subtle">
                          <span>{ex.explanation}</span>
                          <span className="font-mono">{ex.day_key}</span>
                        </div>
                      </li>
                    ))}
                  </ul>
                </>
              ) : (
                <p className="text-[13.5px] text-subtle">暂无例句上下文。</p>
              )}
            </div>
          )}
        </div>

        {/* 右侧操作：朗读 / 查词 / 删除 */}
        <div className="mt-0.5 flex shrink-0 items-center gap-1.5">
          {lookupWord && (
            <SpeakButton text={lookupWord} lang="en" label={`朗读 ${lookupWord}`} />
          )}
          {lookupWord && (
            <button
              type="button"
              onClick={(event) => {
                event.stopPropagation();
                onLookupWord(lookupWord);
              }}
              className="whitespace-nowrap rounded-md border border-line px-2 py-1 text-[12.5px] text-muted hover:border-line-strong hover:text-paper"
            >
              查词
            </button>
          )}
          <button
            type="button"
            aria-label={`删除排行项 ${item.display_label}`}
            title="从本榜移除"
            disabled={disabled}
            onClick={(event) => {
              event.stopPropagation();
              onDelete();
            }}
            className="whitespace-nowrap rounded-md border border-transparent px-2 py-1 text-[12.5px] text-subtle opacity-70 hover:border-line hover:text-[#f6b09b] group-hover:opacity-100 disabled:opacity-30"
          >
            删除
          </button>
        </div>
      </div>
    </li>
  );
}

function RankingsEmpty({
  board,
  filtered,
  onResetFilter,
}: {
  board: RankingBoard;
  filtered: boolean;
  onResetFilter: () => void;
}) {
  if (filtered) {
    return (
      <div className="flex min-h-full flex-col items-center justify-center px-6 text-center">
        <p className="text-[17px] text-[#e6e1d8]">没有找到匹配的排行条目</p>
        <p className="mt-2 text-[14.5px] text-muted">换个关键词，或者切回「全部」查看近 {RANKING_WINDOW_DAYS} 天记录。</p>
        <button
          type="button"
          onClick={onResetFilter}
          className="mt-4 rounded-md border border-line-strong px-4 py-1.5 text-[14px] text-paper hover:bg-[rgba(248,246,241,0.06)]"
        >
          查看全部
        </button>
      </div>
    );
  }
  return (
    <div className="flex min-h-full flex-col items-center justify-center px-6 text-center">
      <p className="text-[18px] text-[#e6e1d8]">近 {RANKING_WINDOW_DAYS} 天暂无「{boardLabel(board)}」数据</p>
      <p className="mt-2.5 text-[15px] leading-relaxed text-muted">
        {boardDescription(board)}
        <br />
        日常查词、翻译句子或英文纠错后会自动累计，每天按近 {RANKING_WINDOW_DAYS} 天滚动更新排序（最多 {RANKING_LIMIT} 条）。
      </p>
    </div>
  );
}
