import { useEffect, useSyncExternalStore } from "react";
import { useLookup } from "../../lib/store";
import { fetchStudyNotes, type StudyNotes, type StudyRequest } from "../../lib/studyNotes";

export type StudyState =
  | { status: "loading" }
  | { status: "done"; notes: StudyNotes }
  | { status: "error"; message: string };

const keyOf = (request: StudyRequest) => `${request.check ? "check" : "vocab"}\n${request.text}`;

/**
 * 笔记按「哪一段文字」放在组件外面：打开设置页会卸载整个查词界面，译文还在 store 里，笔记也得在，
 * 不然每去一趟设置就重新花一次请求。还在路上的也算在内：回来接着等，不再问一遍。
 */
const cache = new Map<string, StudyState>();
/** 出错的、不全的：先留着给人看，下次译到这段文字时重新问 */
const redo = new Set<string>();
const listeners = new Set<() => void>();
let version = 0;
const KEEP = 20;

const subscribe = (listener: () => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};
const snapshot = () => version;

function put(key: string, state: StudyState | null) {
  if (state) cache.set(key, state);
  else cache.delete(key);
  version += 1;
  for (const listener of listeners) listener();
}

function markRedo(unfit: (state: StudyState) => boolean) {
  for (const [key, state] of cache) if (unfit(state)) redo.add(key);
}
const failed = (state: StudyState) => state.status === "error";
const incomplete = (state: StudyState) => state.status === "done" && (state.notes.truncated || state.notes.dropped > 0);

function ask(request: StudyRequest, source: string) {
  const key = keyOf(request);
  redo.delete(key);
  if (!cache.has(key) && cache.size >= KEEP) {
    const oldest = [...cache].find(([, state]) => state.status !== "loading");
    if (oldest) cache.delete(oldest[0]);
  }
  // 还有没有人要：看 store 里现在是不是这一篇，不看组件在不在（去设置页时组件不在，这一篇还在）。
  // 换了一篇、退出了阅读视图，不合格的回复就不再重试
  const wanted = () => {
    const now = useLookup.getState();
    return now.longSource === source && (request.check || now.longText === request.text);
  };
  put(key, { status: "loading" });
  void fetchStudyNotes(request, wanted).then(
    (notes) => put(key, { status: "done", notes }),
    (err) =>
      put(
        key,
        wanted()
          ? { status: "error", message: String(err).replace(/^Error:\s*/, "").replace(/[。.\s]+$/, "") }
          : null,
      ),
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
  if (request?.translation && first?.status === "done" && !first.notes.english) {
    wantedNow = { text: request.translation, check: false }; // 原文不是英文：改从英文译文里挑词
  }
  const askKey = wantedNow ? keyOf(wantedNow) : null;

  // 出过错的，回到这个界面就重新问（多半是刚去设置页填了 Key）
  useEffect(() => markRedo(failed), []);
  // 新开始一次翻译：出错的、不全的都不作数了
  useEffect(() => {
    if (busy) markRedo((state) => failed(state) || incomplete(state));
  }, [busy, source]);
  useEffect(() => {
    if (wantedNow && askKey !== null && (!cache.has(askKey) || redo.has(askKey))) ask(wantedNow, source);
  }, [askKey, source]);

  const shown = wantedNow ?? { text: source, check: true };
  const state = cache.get(keyOf(shown)) ?? null;
  return {
    // 上一次的报错说的是上一次的事，正在重新翻译时不留着
    study: !request && state?.status === "error" ? null : state,
    check: shown.check,
    retry: () => ask(shown, source),
  };
}
