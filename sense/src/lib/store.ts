import { create } from "zustand";
import { parseCorrection, type Correction } from "./correction";
import { buildTextHistoryInput, buildWordHistoryInput, registerTextHistory } from "./history";
import { api, onDelta, type LanguagePair, type LookupError } from "./ipc";
import { parsePair } from "./languages";
import { buildTextStudyInput, buildWordStudyInput } from "./rankings";
import { isLongText, routeOf, type Route } from "./route";
import { detectLang, parseWordEntry, type WordEntry } from "./schema";
import { parseFinal, tryParsePartial, type PartialEntry } from "./stream";
import { asEnglishEntry, isSentenceReply, translationProblem } from "./translated";

export type LookupStatus = "idle" | "loading" | "streaming" | "done" | "error";

export type LookupMeta = {
  source: "cache" | "network";
  model: string;
  /** 第一个 token 到达（首字节） */
  firstDeltaMs: number;
  /** 第一个完整义项可以渲染，这才是用户眼里的「出结果」；没测到就是 null */
  firstSenseMs: number | null;
  totalMs: number;
};

export type LongDraft = {
  /** 该草稿所属的文档版本；只有与当前 `sourceRev` 匹配时才恢复 */
  rev: number;
  text: string;
  /** 切走标签页前是否还有待自动翻译的防抖任务 */
  pending: boolean;
};

type LookupState = {
  status: LookupStatus;
  query: string;
  buffer: string;
  /** 流式过程中已完整的义项（每个都过了 zod，仅用于先画出来） */
  partial: PartialEntry | null;
  entry: WordEntry | null;
  warnings: string[];
  /** 中文输入没能译成英文，卡片是降级展示的中文词条（界面在卡片上方明说） */
  untranslated: boolean;
  /** 英文输入写错了：改正后的写法和原因（卡片解析的是改正后的词）；没写错为 null */
  correction: Correction | null;
  error: LookupError | null;
  meta: LookupMeta | null;
  /** 长文模式：原文、外部更新计数、暂存草稿、原地重翻是否仍在等待取消、流式译文、是否还在生成 */
  longSource: string | null;
  longSourceRev: number;
  longDraft: LongDraft | null;
  longInPlacePending: boolean;
  /** 顶部短输入是否正在等待异步路由判定（期间暂停左栏旧防抖，避免先发旧稿） */
  routingPending: boolean;
  longText: string;
  longBusy: boolean;
  longTruncated: boolean;
  /** 译文没有正常写完的原因（被停止、内容策略、没收到结束标记……）；完整时为 null */
  longIncomplete: string | null;
  /** 这一篇的原文语言与目标语言（翻译一开始 Rust 就发来）；还没到为 null */
  longLang: LanguagePair | null;
  setLongDraft: (draft: LongDraft | null) => void;
  run: (word: string) => Promise<void>;
  runLong: (text: string, options?: { inPlace?: boolean; expectedSourceRev?: number; auto?: boolean }) => Promise<void>;
  cancelLong: () => Promise<void>;
  reset: () => void;
};

const empty = {
  status: "idle" as LookupStatus,
  query: "",
  buffer: "",
  partial: null,
  entry: null,
  warnings: [] as string[],
  untranslated: false,
  correction: null as Correction | null,
  error: null,
  meta: null,
  longSource: null,
  longDraft: null as LongDraft | null,
  longInPlacePending: false,
  longText: "",
  longBusy: false,
  longTruncated: false,
  longIncomplete: null,
  longLang: null as LanguagePair | null,
};

/**
 * 查询序号：每次 run 自增。
 * 所有 set 之前都要确认「我还是最新的那一次」，否则旧查询会覆盖新查询的结果。
 */
let epoch = 0;
/**
 * 用户点「停止」时已取消到的查询序号：
 * 若有 runLong 仍在等待 cancelTranslate 或订阅事件，恢复后看到 `my <= cancelledEpoch` 就直接放弃，不再发新请求。
 */
let cancelledEpoch = 0;
/**
 * 外部切换原文的序号：从顶部输入框、历史记录或查词卡转入新原文时自增；
 * 左栏原地编辑触发重新翻译时保持不变，方便组件区分「外部换篇」和「自己提交的回显」。
 */
let sourceRev = 0;
/** 当前文档上的草稿编辑序号：每次真实编辑单调递增，用于判断等待 cancelTranslate 期间是否出现更新编辑（即使文本改回旧原文 A） */
let draftEditSeq = 0;
/** 当前 store.longDraft 对应的编辑序号 */
let longDraftEditSeq = 0;
/** 正在等待 cancelTranslate 完成的原地提交 */
let pendingInPlace: { epoch: number; rev: number; editSeq: number; text: string } | null = null;
/** 当前仍在等待 Rust 返回的短输入路由序号 */
let activeRouteSeq: number | null = null;
/** 挂起短输入路由的等待 Promise（复用至最新路由收束或被 dropRoute 取消，避免旧请求抢跑） */
let activeRouteWait: Promise<void> | null = null;
let resolveActiveRouteWait: (() => void) | null = null;

function settleActiveRouteWait(): void {
  const resolve = resolveActiveRouteWait;
  activeRouteWait = null;
  resolveActiveRouteWait = null;
  resolve?.();
}

async function waitForActiveRoute(): Promise<void> {
  while (activeRouteWait) {
    await activeRouteWait;
    // 让出两个微任务：确保 submitInput 在 await routeInput(...) 之后能同步调用 runLong/run 并推进 epoch
    await Promise.resolve();
    await Promise.resolve();
  }
}

function newRequestId(): string {
  return `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
}

/**
 * 离开阅读视图、开始新查询时，把还在生成的长文停掉。
 * 前端丢弃增量不等于后端停了：不停的话，那条流会一直生成、一直计费。
 */
function stopLongIfBusy(busy: boolean): Promise<void> {
  return busy ? api.cancelTranslate().catch(() => {}) : Promise.resolve();
}

export const useLookup = create<LookupState>((set, get) => ({
  ...empty,
  routingPending: false,
  longSourceRev: sourceRev,

  setLongDraft: (draft) => {
    if (draft === null) {
      set({ longDraft: null });
      return;
    }
    if (draft.rev !== sourceRev) return;
    const hasPendingInPlace = pendingInPlace !== null && pendingInPlace.rev === sourceRev;
    const prev = get().longDraft;
    if (!hasPendingInPlace && draft.text === get().longSource) {
      draftEditSeq += 1;
      longDraftEditSeq = draftEditSeq;
      set({ longDraft: null });
      return;
    }
    if (!prev || prev.rev !== draft.rev || prev.text !== draft.text || prev.pending !== draft.pending || hasPendingInPlace) {
      draftEditSeq += 1;
      longDraftEditSeq = draftEditSeq;
      set({ longDraft: draft });
    }
  },

  runLong: async (raw: string, options?: { inPlace?: boolean; expectedSourceRev?: number; auto?: boolean }) => {
    const text = raw.trim();
    if (!text) return;
    // 旧文档的防抖/快捷提交不得越过新文档推进 epoch 或打断取消中的换篇
    if (options?.inPlace && options.expectedSourceRev !== undefined && options.expectedSourceRev !== sourceRev) {
      return;
    }
    // 顶部短输入正在等路由结果时，旧自动防抖不能抢跑；显式提交或外部换篇则立即作废更早的短输入路由
    if (options?.inPlace && options.auto && activeRouteSeq !== null) {
      return;
    }
    dropRoute();

    // 先领号并在外部换篇时同步切换 longSource / longSourceRev / 清空草稿，再停掉上一条：
    // 等待 cancelTranslate 期间旧定时器立刻失效，且点「停止」不会丢掉已经清空出顶部输入框的新文章 D；
    // 原地编辑仍等 cancelTranslate 完成再落盘 longSource，以便取消时保留上一版原文
    const wasBusy = get().longBusy;
    const my = ++epoch;
    const requestId = `long-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
    let submittedEditSeq = draftEditSeq;
    if (!options?.inPlace) {
      sourceRev += 1;
      draftEditSeq = 0;
      longDraftEditSeq = 0;
      pendingInPlace = null;
      set({
        ...empty,
        status: "loading",
        query: text.slice(0, 24),
        longSource: text,
        longSourceRev: sourceRev,
        longDraft: null,
        longInPlacePending: false,
        longBusy: true,
      });
    } else {
      submittedEditSeq = draftEditSeq;
      pendingInPlace = { epoch: my, rev: sourceRev, editSeq: submittedEditSeq, text };
      const currentDraft = get().longDraft;
      if (currentDraft && currentDraft.rev === sourceRev && currentDraft.text.trim() === text) {
        set({
          longInPlacePending: true,
          longDraft: currentDraft.pending ? { ...currentDraft, pending: false } : currentDraft,
        });
      } else {
        set({ longInPlacePending: true });
      }
    }
    await stopLongIfBusy(wasBusy);
    // 若等待取消期间顶部接受了更新的短输入路由，等它落定再决定继续还是让位（不覆盖 routingPending）
    if (activeRouteSeq !== null) await waitForActiveRoute();
    if (my !== epoch || my <= cancelledEpoch) {
      if (pendingInPlace?.epoch === my) {
        pendingInPlace = null;
        set({ longInPlacePending: false });
      }
      return;
    }
    if (options?.inPlace) {
      if (pendingInPlace?.epoch === my) pendingInPlace = null;
      const currentDraft = get().longDraft;
      const keptDraft =
        currentDraft &&
        currentDraft.rev === sourceRev &&
        (longDraftEditSeq > submittedEditSeq ? currentDraft.text !== text : currentDraft.text.trim() !== text)
          ? currentDraft
          : null;
      set({
        ...empty,
        status: "loading",
        query: text.slice(0, 24),
        longSource: text,
        longSourceRev: sourceRev,
        longDraft: keptDraft,
        longInPlacePending: false,
        longBusy: true,
      });
    }

    // 增量按 60ms 合流：8192 token 的输出如果每片都 setState，右栏会卡成幻灯片
    let buffer = "";
    let pending: ReturnType<typeof setTimeout> | null = null;
    const flush = () => {
      pending = null;
      // 旧请求的定时器或已被「停止」的请求可能稍后才触发，不能写回 streaming 顶掉已完成态
      if (my !== epoch || my <= cancelledEpoch || !buffer) return;
      const chunk = buffer;
      buffer = "";
      set((state) => ({ longText: state.longText + chunk, status: "streaming" }));
    };

    const { listen } = await import("@tauri-apps/api/event");
    const unlisten = await listen<{ request_id: string; text: string }>(
      "sense://longtext-delta",
      (event) => {
        if (my !== epoch || my <= cancelledEpoch || event.payload.request_id !== requestId) return;
        buffer += event.payload.text;
        if (pending === null) pending = setTimeout(flush, 60);
      },
    );
    // 原文语言与目标语言：翻译一开始 Rust 就发来，两栏的标题据此标出（失败的翻译也有）。
    // 标题只是锦上添花：订阅不上就算了，不能拖垮翻译本身（也不能让上面那个订阅泄漏）
    const unlistenLang = await listen<{ request_id?: string }>("sense://longtext-lang", (event) => {
      if (my !== epoch || event.payload?.request_id !== requestId) return;
      const pair = parsePair(event.payload);
      if (pair) set({ longLang: pair });
    }).catch(() => () => {});

    // 订阅这两个事件的 await 期间被取代、被点「停止」或出现更新的短输入路由：别再发旧请求
    if (activeRouteSeq !== null) await waitForActiveRoute();
    if (my !== epoch || my <= cancelledEpoch) {
      unlisten();
      unlistenLang();
      if (pendingInPlace?.epoch === my) {
        pendingInPlace = null;
        set({ longInPlacePending: false });
      }
      return;
    }

    try {
      // 长文由 Rust 侧按阈值决定单次发送或按段分块并带入对齐多轮上下文（见 commands/longtext.rs）
      const result = await api.translateText(text, requestId);
      if (my !== epoch) return;
      flush();
      const resolvedLang = parsePair(result) ?? get().longLang;
      const incomplete = result.incomplete ?? (my <= cancelledEpoch ? "你点了停止" : null);
      set({
        status: "done",
        longText: result.text,
        longTruncated: result.truncated,
        longIncomplete: incomplete,
        longLang: resolvedLang,
        longBusy: false,
      });
      // 只有写完且有内容才进学习历史（用户点停止或中途异常中断的不污染 100 条复习记录）
      if (!incomplete && result.text.trim().length > 0 && typeof api.saveHistory === "function") {
        void api
          .saveHistory(
            buildTextHistoryInput({
              source: text,
              text: result.text,
              languages: resolvedLang,
              model: result.model,
              truncated: result.truncated,
            }),
          )
          .then((id) => {
            if (typeof id === "number") registerTextHistory(text, result.text, id);
          })
          .catch(() => {});
      }
      if (!incomplete && result.text.trim().length > 0 && typeof api.recordTextStudy === "function") {
        void api
          .recordTextStudy(
            buildTextStudyInput({
              source: text,
              text: result.text,
              languages: resolvedLang,
            }),
          )
          .catch(() => {});
      }
    } catch (err) {
      if (my !== epoch || my <= cancelledEpoch) return;
      // 断流前已收到、还在合流缓冲里的部分也要上屏；界面会把它标成「不完整」
      flush();
      set({
        status: "error",
        longBusy: false,
        error: { code: "longtext", message: String(err).replace(/^Error:\s*/, "") },
      });
      // 语言事件在发请求之前就发出了，按理早到；万一没到（事件和命令回复走两条通道），标题退回只写「原文」「译文」太可惜：
      // 问一次 Rust 补上（本地计算，不发请求）
      if (get().longLang === null) {
        try {
          const pair = parsePair(await api.planTranslation(text));
          if (my === epoch && pair && get().longLang === null) set({ longLang: pair });
        } catch {
          /* 补不上就算了 */
        }
      }
    } finally {
      if (pending !== null) clearTimeout(pending);
      unlisten();
      unlistenLang();
    }
  },

  cancelLong: async () => {
    // 已经结束了（「停止」按钮还没来得及消失就点中）：没什么可停的。
    // 照常往下走会把一篇完整的译文标成「不完整」，还跳过学习笔记
    if (!get().longBusy) return;
    cancelledEpoch = epoch;
    pendingInPlace = null;
    // 先把「不完整」记上并退出 loading/streaming，再通知后端：
    // 若 runLong 正在等待 cancelTranslate 或事件订阅而直接早退，顶栏「查询中」也不会永久卡住
    set({ status: "done", longBusy: false, longIncomplete: "你点了停止", longInPlacePending: false });
    await api.cancelTranslate().catch(() => {});
  },

  reset: () => {
    dropRoute();
    void stopLongIfBusy(get().longBusy);
    epoch += 1;
    sourceRev += 1;
    draftEditSeq = 0;
    longDraftEditSeq = 0;
    pendingInPlace = null;
    set({ ...empty, longSourceRev: sourceRev });
  },

  run: async (rawWord: string) => {
    const word = rawWord.trim();
    if (!word) return;

    dropRoute();
    void stopLongIfBusy(get().longBusy);
    const my = ++epoch;
    sourceRev += 1;
    draftEditSeq = 0;
    longDraftEditSeq = 0;
    pendingInPlace = null;
    // 重试会换新的 requestId：第一轮迟到的增量带的是旧 id，混不进第二轮的预览
    let requestId = newRequestId();
    set({ ...empty, status: "loading", query: word, longSourceRev: sourceRev });

    let buffer = "";
    let attemptStart = performance.now();
    let firstSenseMs: number | null = null;
    let pending: ReturnType<typeof setTimeout> | null = null;
    let dirty = false;

    // 增量合流：每个 token 都解析一次整包 JSON 再重渲染，主线程会被拖住，
    // 看起来比实际更慢。按 66ms（≈4 帧）合并一次足够跟手。
    const flush = () => {
      pending = null;
      // 旧查询的定时器可能在 epoch++ 之后才触发，这里必须再挡一次
      if (my !== epoch || !dirty) return;
      dirty = false;
      const partial = tryParsePartial(buffer);
      if (!firstSenseMs && partial) {
        firstSenseMs = Math.round(performance.now() - attemptStart);
      }
      set({
        buffer,
        partial,
        status: partial ? "streaming" : "loading",
      });
    };

    const unlisten = await onDelta((event) => {
      if (event.request_id !== requestId || my !== epoch) return;
      buffer += event.text;
      dirty = true;
      if (pending === null) pending = setTimeout(flush, 66);
    });

    // 订阅的 await 期间被取代了（离开、又查了别的词）：别再发请求，也别留着监听
    if (my !== epoch) {
      unlisten();
      return;
    }

    try {
      const first = await api.lookup({ word, requestId, temperature: 0.3 });
      if (my !== epoch) return;

      // 模型说这是一句话，不是词：从句子里挑一个词来解析是错的答案，改走整句翻译；
      // 若期间顶部已接受更新的短输入路由，先等它落定，避免调用 runLong 里的 dropRoute() 误杀新输入
      if (isSentenceReply(word, parseFinal(first.raw)?.value)) {
        if (activeRouteSeq !== null) {
          await waitForActiveRoute();
          if (my !== epoch) return;
        }
        await get().runLong(word);
        return;
      }

      let parsed = validate(first.raw, first, word);

      if (!parsed.ok) {
        // 校验失败：先停掉上一轮的合流（否则它会把 attempt-1 的半截写回去），
        // 再把这条缓存标废，用 0.2 重试一次并跳过缓存。
        if (pending !== null) {
          clearTimeout(pending);
          pending = null;
        }
        dirty = false;

        await api.invalidateLookup(word, detectLang(word)).catch(() => {});
        if (my !== epoch) return;

        buffer = "";
        firstSenseMs = null;
        attemptStart = performance.now();
        requestId = newRequestId();
        set({ status: "loading", buffer, partial: null });

        const second = await api.lookup({
          word,
          requestId,
          temperature: 0.2,
          bypassCache: true,
        });
        if (my !== epoch) return;

        if (isSentenceReply(word, parseFinal(second.raw)?.value)) {
          if (activeRouteSeq !== null) {
            await waitForActiveRoute();
            if (my !== epoch) return;
          }
          await get().runLong(word);
          return;
        }

        parsed = validate(second.raw, second, word, true);
        if (!parsed.ok) {
          // 重试写进库的也是坏数据（Rust 只做结构门）：不标废的话，
          // 以后每查一次这个词都是「命中坏缓存 + 一次必然失败的请求」
          await api.invalidateLookup(word, detectLang(word)).catch(() => {});
          if (my !== epoch) return;
          set({
            status: "error",
            error: { code: "invalid_json", message: describeFailure(second, parsed.reason) },
          });
          return;
        }
        if (parsed.untranslated) {
          // 降级展示的中文词条也不留在缓存里：下次查同一个中文词应该重新问模型，而不是直接拿到它
          await api.invalidateLookup(word, detectLang(word)).catch(() => {});
          if (my !== epoch) return;
        }
      }

      set({
        status: "done",
        entry: parsed.entry,
        warnings: parsed.warnings,
        untranslated: parsed.untranslated,
        correction: parsed.correction,
        error: null,
        buffer: "",
        partial: null,
        meta: { ...parsed.meta, firstSenseMs },
      });
      if (typeof api.saveHistory === "function") {
        void api
          .saveHistory(
            buildWordHistoryInput({
              query: word,
              entry: parsed.entry,
              warnings: parsed.warnings,
              untranslated: parsed.untranslated,
              correction: parsed.correction,
              model: parsed.meta.model,
            }),
          )
          .catch(() => {});
      }
      if (typeof api.recordWordStudy === "function") {
        void api
          .recordWordStudy(
            buildWordStudyInput({
              query: word,
              entry: parsed.entry,
              untranslated: parsed.untranslated,
              correction: parsed.correction,
            }),
          )
          .catch(() => {});
      }
    } catch (err) {
      if (my !== epoch) return;
      set({ status: "error", error: toLookupError(err) });
    } finally {
      if (pending !== null) clearTimeout(pending);
      pending = null;
      unlisten();
    }
  },
}));

let routeSeq = 0;

/**
 * 一次提交该走哪条路（规则见 route.ts 的 `routeOf`）。短输入要先问 Rust 目标语言，这一问是异步的：
 * 连按两次回车时，慢的那次不能抢在新的一次后面开跑，所以被更新的一次取代了就返回 null——调用方什么也别做。
 */
export async function routeInput(raw: string): Promise<Route | null> {
  const value = raw.trim();
  if (!value) return null;
  const my = ++routeSeq;
  activeRouteSeq = my;
  if (!activeRouteWait) {
    activeRouteWait = new Promise<void>((resolve) => {
      resolveActiveRouteWait = resolve;
    });
  }
  useLookup.setState({ routingPending: true });
  try {
    const plan = isLongText(value) ? null : await api.planTranslation(value).catch(() => null);
    if (my !== routeSeq) return null;
    return routeOf(value, plan);
  } finally {
    if (activeRouteSeq === my) {
      activeRouteSeq = null;
      useLookup.setState({ routingPending: false });
      settleActiveRouteWait();
    }
  }
}

/** 点了「取消」或被更新的提交取代：还在问走哪条路的那一次不要了 */
export function dropRoute(): void {
  routeSeq += 1;
  if (activeRouteSeq !== null) {
    activeRouteSeq = null;
    useLookup.setState({ routingPending: false });
    settleActiveRouteWait();
  }
}

type Validated =
  /** untranslated：中文输入没能译成英文，这张卡是降级展示的中文词条（界面据此在卡片上方明说） */
  | {
      ok: true;
      entry: WordEntry;
      warnings: string[];
      meta: LookupMeta;
      untranslated: boolean;
      correction: Correction | null;
    }
  /** reason 是具体哪一处不合格，会原样进错误提示 */
  | { ok: false; reason: string };

/**
 * 校验一次模型输出。
 *
 * `query` 是用户输入：中文输入必须拿回译成英文的词条（见 translated.ts）。
 * 第一次拿回的不是，就当校验失败去重试；`lastAttempt`（重试那次）还不是，
 * 就降级展示拿到的中文词条并在卡片上明说，不把它当成正常结果。
 */
function validate(
  raw: string,
  result: { source: string; model: string; first_delta_ms: number; total_ms: number },
  query: string,
  lastAttempt = false,
): Validated {
  const final = parseFinal(raw);
  if (!final) return { ok: false, reason: "不是合法的 JSON" };

  const parsed = parseWordEntry(final.value);
  if (!parsed.ok) return { ok: false, reason: parsed.error };

  const warnings = [...parsed.warnings];
  if (final.repaired) {
    warnings.push("模型输出被截断，卡片按已收到的内容修复，义项可能不全");
  }
  if (parsed.degraded) warnings.push("部分义项格式不合法，已略过");

  const untranslated = translationProblem(query, parsed.entry) !== null;
  if (untranslated && !lastAttempt) {
    return { ok: false, reason: "中文输入应当先译成英文再解析，但模型给的词条里的词仍是中文" };
  }

  return {
    ok: true,
    // 词是英文、lang 却照抄成了 zh：内容是对的，lang 归一成 en，不为此重试
    entry: asEnglishEntry(query, parsed.entry),
    warnings,
    untranslated,
    correction: parseCorrection(query, final.value),
    meta: {
      source: result.source === "cache" ? "cache" : "network",
      model: result.model,
      firstDeltaMs: result.first_delta_ms,
      firstSenseMs: null,
      totalMs: result.total_ms,
    },
  };
}

/**
 * 重试后仍然校验失败时给用户看的说明。
 *
 * finish_reason 是模型服务自己报的结束原因：`stop` 表示它正常写完了，
 * 问题出在内容不符合词典格式，绝不能说成「流被中断」——
 * interj 那次就是被这句话误导，把契约问题当成了网络问题去查。
 * 只有拿不到结束原因时，才说「可能在中途被截断」。
 */
export function describeFailure(
  result: { raw: string; finish_reason?: string | null },
  reason: string,
): string {
  if (result.finish_reason === "content_filter") {
    return "模型服务在输出途中以「内容策略」中止了这次请求，与应用无关——应用不做任何词语过滤。换一个 provider 或模型再试。";
  }
  if (result.finish_reason === "length") {
    return "模型输出撞到长度上限被截断（这次不是格式问题）。可以重试，或换个输出上限更大的模型。";
  }

  // 把模型的原文露出来：多数情况是它没按词典格式回答（比如自己拒答了），
  // 这时候藏着只会让人以为是应用屏蔽了词。
  const flat = result.raw.trim().replace(/\s+/g, " ");
  if (!flat) return "模型返回了空内容，已自动重试一次。";
  const snippet = flat.length > 180 ? `${flat.slice(0, 180)}…` : flat;

  if (result.finish_reason === "stop") {
    return `模型输出不符合词典格式（${reason}）。已收到的内容：「${snippet}」`;
  }
  if (!result.finish_reason) {
    return `没有收到结束标记，输出可能在中途被截断（${reason}）。已收到的内容：「${snippet}」`;
  }
  // 其它结束原因（如 insufficient_system_resource）：是服务端提前收工，不是格式问题
  return `模型服务以「${result.finish_reason}」结束了输出，内容不完整（${reason}）。已收到的内容：「${snippet}」`;
}

function toLookupError(err: unknown): LookupError {
  if (err && typeof err === "object" && "code" in err && "message" in err) {
    const value = err as LookupError;
    return { code: String(value.code), message: String(value.message) };
  }
  if (typeof err === "string") return { code: "unknown", message: err };
  return { code: "unknown", message: "查询失败了，稍后再试。" };
}
