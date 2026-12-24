import { useEffect, useSyncExternalStore } from "react";
import { useLookup } from "../../lib/store";
import { combine, fetchStudyNotes, type StudyNotes, type StudyRequest } from "../../lib/studyNotes";

export type StudyState =
  | { status: "loading" }
  /** `again`：已有笔记、又问了一次。正在问，或者这次没成（原因）；原来的笔记一直留着 */
  | { status: "done"; notes: StudyNotes; again?: "loading" | { message: string } }
  | { status: "error"; message: string };

const keyOf = (request: StudyRequest) => `${request.check ? "check" : "vocab"}\n${request.text}`;

/**
 * 笔记按「哪一段文字」放在组件外面：打开设置页会卸载整个查词界面，译文还在 store 里，笔记也得在，
 * 不然每去一趟设置就重新花一次请求。还在路上的也算在内：回来接着等，不再问一遍。
 */
const cache = new Map<string, StudyState>();
/** 出错的、不全的、模型说不是英文的：先留着，下次译到这段文字时重新问 */
const redo = new Set<string>();
const listeners = new Set<() => void>();
let version = 0;
let era = 0;
const KEEP = 20;

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};
const snapshot = () => version;

function put(key: string, state: StudyState | null) {
  if (state) cache.set(key, state);
  else cache.delete(key);
  notify();
}

function notify() {
  version += 1;
  for (const listener of listeners) listener();
}

function markRedo(unfit: (state: StudyState) => boolean) {
  for (const [key, state] of cache) if (unfit(state)) redo.add(key);
}
/** 还在路上：不能淘汰，也不用再问 */
const pending = (state: StudyState) => state.status === "loading" || (state.status === "done" && state.again === "loading");
const failed = (state: StudyState) => state.status === "error";
const incomplete = (notes: StudyNotes) => notes.truncated || notes.dropped > 0;
/** 说不是英文的没有面板、也就没有「重试」：再译一次是唯一能让它重新看一眼的办法 */
const unsettled = (state: StudyState) =>
  failed(state) || (state.status === "done" && !pending(state) && (incomplete(state.notes) || !state.notes.english));

/** 换了模型：旧模型的笔记不作数。还在路上的回复也不要了（`era` 对不上就丢掉） */
export function forgetStudyNotes(): void {
  era += 1;
  cache.clear();
  redo.clear();
  notify();
}

/** 手上有笔记时又问来一份：更好才换，不然说明为什么没换 */
function settle(kept: StudyNotes | null, notes: StudyNotes): StudyState {
  if (!kept) return { status: "done", notes };
  const keep = (message: string): StudyState => ({ status: "done", notes: kept, again: { message } });
  if (!notes.english) return keep("模型这次说这段不是英文");
  // 原来那份是全的：用户要的是重新看一遍，整份换掉，多出来的错误才去得掉
  if (!incomplete(kept)) return { status: "done", notes };
  if (notes.issues.length < kept.issues.length) return keep("这次找出来的还不如原来的多");
  return { status: "done", notes: combine(kept, notes) };
}

function ask(request: StudyRequest, source: string) {
  const key = keyOf(request);
  redo.delete(key);
  if (!cache.has(key) && cache.size >= KEEP) {
    const oldest = [...cache].find(([, state]) => !pending(state));
    if (oldest) cache.delete(oldest[0]);
  }
  // 还有没有人要：看 store 里现在是不是这一篇，不看组件在不在（去设置页时组件不在，这一篇还在）。
  // 换了一篇、退出了阅读视图，不合格的回复就不再重试
  const wanted = () => {
    const now = useLookup.getState();
    return now.longSource === source && (request.check || now.longText === request.text);
  };
  // 已经有笔记了：问的时候、没问成的时候都留着，花过钱的东西不能因为再问一次就没了
  const before = cache.get(key);
  const kept = before?.status === "done" && before.notes.english ? before.notes : null;
  const my = era;
  put(key, kept ? { status: "done", notes: kept, again: "loading" } : { status: "loading" });
  void fetchStudyNotes(request, wanted).then(
    (notes) => {
      if (my === era) put(key, settle(kept, notes));
    },
    (err) => {
      if (my !== era) return;
      const message = String(err).replace(/^Error:\s*/, "").replace(/[。.\s]+$/, "");
      if (kept) put(key, { status: "done", notes: kept, again: wanted() ? { message } : undefined });
      else put(key, wanted() ? { status: "error", message } : null);
    },
  );
}

/**
 * 学习笔记的取用。`request` 为 null（还在翻译、没写完、两端都不是英文）时不问；
 * 但原文没变，之前从原文里挑出来的笔记仍然是对的，照旧给出来（重新翻译、点了停止、断网时都不收走）。
 * `check` 说的是给出来的这一份有没有挑错。
 */
export function useStudyNotes(
  request: StudyRequest | null,
  source: string,
  busy: boolean,
): { study: StudyState | null; check: boolean; retry: () => void } {
  useSyncExternalStore(subscribe, snapshot, snapshot);

  let wantedNow = request;
  const first = request ? cache.get(keyOf(request)) : undefined;
  if (request?.translation && first?.status === "done" && !first.notes.english && !redo.has(keyOf(request))) {
    wantedNow = { text: request.translation, check: false }; // 原文不是英文：改从英文译文里挑词
  }
  const askKey = wantedNow ? keyOf(wantedNow) : null;

  // 出过错的，回到这个界面就重新问（多半是刚去设置页填了 Key）
  useEffect(() => markRedo(failed), []);
  // 新开始一次翻译：出错的、不全的、说不是英文的，都重新问
  useEffect(() => {
    if (busy) markRedo(unsettled);
  }, [busy, source]);
  useEffect(() => {
    if (wantedNow && askKey !== null && (!cache.has(askKey) || redo.has(askKey))) ask(wantedNow, source);
  }, [askKey, source]);

  const shown = wantedNow ?? { text: source, check: true };
  const state = cache.get(keyOf(shown)) ?? null;
  return {
    // 上一次的报错说的是上一次的事，正在重新翻译时不留着；停了、断网了还是要说，不能悄悄没了
    study: busy && state?.status === "error" ? null : state,
    check: shown.check,
    retry: () => ask(shown, source),
  };
}
