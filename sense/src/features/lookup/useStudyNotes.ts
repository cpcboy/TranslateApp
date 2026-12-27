import { useEffect, useSyncExternalStore } from "react";
import { useLookup } from "../../lib/store";
import { createAdvice, read, type Edit } from "../../lib/corrections";
import {
  clearTextHistoryLinks,
  findTextHistoryIds,
  onTextHistorySaved,
  serializeSavedStudyNotes,
  type TextHistoryLink,
} from "../../lib/history";
import { api } from "../../lib/ipc";
import { buildNotesStudyInput } from "../../lib/rankings";
import { combine, fetchStudyNotes, issuesWhole, wordsWhole, type StudyNotes, type StudyRequest } from "../../lib/studyNotes";

export type StudyState =
  | { status: "loading" }
  /**
   * `again`：已有笔记、又问了一次。正在问，或者问完了要说一声的话。
   * `failed` 是没问成（断网、没填 Key），笔记原样留着；不是 `failed` 的是问成了，但有一部分没换
   */
  | { status: "done"; notes: StudyNotes; again?: "loading" | { message: string; failed: boolean } }
  | { status: "error"; message: string };

const keyOf = (request: StudyRequest) => `${request.check ? "check" : "vocab"}\n${request.text}`;

/**
 * 笔记按「哪一段文字」放在组件外面：打开设置页会卸载整个查词界面，译文还在 store 里，笔记也得在，
 * 不然每去一趟设置就重新花一次请求。还在路上的也算在内：回来接着等，不再问一遍。
 */
const cache = new Map<string, StudyState>();
/** 出错的、不全的、模型说不是英文的：先留着，下次译到这段文字时重新问（不是英文、又有英文译文的不问，直接从译文里挑词） */
const redo = new Set<string>();
/** 给过的改法：照着改完再发来，不能说改错了。只在内存里，换了模型就重新来 */
let advice = createAdvice();
/** 重新看全了、回来时界面上却是别的一篇：等翻回去看到它，没再提的才算没错。存的是重新看之前列的几处 */
const unseen = new WeakMap<StudyNotes, Edit[]>();
/** 已记进滚动 30 天排行的笔记指纹（按 key 分离错误与词汇集合）：首轮失败重试或残缺恢复时补记新增部分，且绝不重复计同一条 */
const recordedNotes = new Map<string, { issues: Set<string>; vocab: Set<string> }>();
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

/** 还在路上：不能淘汰，也不用再问 */
const pending = (state: StudyState) => state.status === "loading" || (state.status === "done" && state.again === "loading");
const incomplete = (notes: StudyNotes) => notes.truncated || notes.dropped > 0;
/** 没问成、手上又没有全的 */
const failed = (state: StudyState) =>
  state.status === "error" ||
  (state.status === "done" && typeof state.again === "object" && state.again.failed && incomplete(state.notes));
/** 说不是英文的多半没有面板、也就没有「重试」：再译一次，让它重新看一眼 */
const unsettled = (state: StudyState) =>
  failed(state) || (state.status === "done" && !pending(state) && (incomplete(state.notes) || !state.notes.english));

/** 重新开始：不合格的记下来重新问；上一次重新检查时说的话是上一次的事，不留着 */
function startOver(unfit: (state: StudyState) => boolean) {
  for (const [key, state] of cache) {
    if (unfit(state)) redo.add(key);
    if (state.status === "done" && typeof state.again === "object") cache.set(key, { status: "done", notes: state.notes });
  }
  notify();
}

/** 刚用过的排到最后：满了以后先淘汰最久没用的 */
function touch(key: string) {
  const state = cache.get(key);
  if (!state) return;
  cache.delete(key);
  cache.set(key, state);
}

/** 换了模型：旧模型的笔记不作数。还在路上的回复也不要了（`era` 对不上就丢掉） */
export function forgetStudyNotes(): void {
  era += 1;
  advice = createAdvice();
  cache.clear();
  redo.clear();
  recordedNotes.clear();
  clearTextHistoryLinks();
  notify();
}

function recordFreshNotesForRankings(key: string, request: StudyRequest, notes: StudyNotes): void {
  if (!notes.english || typeof api.recordNotesStudy !== "function") return;
  let seen = recordedNotes.get(key);
  if (!seen) {
    if (recordedNotes.size >= KEEP * 2) {
      const oldestKey = recordedNotes.keys().next().value;
      if (oldestKey !== undefined) recordedNotes.delete(oldestKey);
    }
    seen = { issues: new Set(), vocab: new Set() };
    recordedNotes.set(key, seen);
  }
  const newIssues = request.check
    ? notes.issues.filter((issue) => !seen.issues.has(`${issue.category}\u0000${issue.fragment}\u0000${issue.replacement}`))
    : [];
  const newVocab = notes.vocab.filter((word) => !seen.vocab.has(word.term.trim().toLowerCase()));
  if (newIssues.length === 0 && newVocab.length === 0) return;

  for (const issue of newIssues) seen.issues.add(`${issue.category}\u0000${issue.fragment}\u0000${issue.replacement}`);
  for (const word of newVocab) seen.vocab.add(word.term.trim().toLowerCase());

  void api
    .recordNotesStudy(
      buildNotesStudyInput(
        request.check && newIssues.length > 0,
        { ...notes, issues: newIssues, vocab: newVocab },
        request.text,
      ),
    )
    .catch(() => {});
}

function persistNotesForIds(ids: number[], check: boolean, notes: StudyNotes): void {
  if (!notes.english || ids.length === 0 || typeof api.updateHistoryStudyNotes !== "function") return;
  const serialized = serializeSavedStudyNotes(check, notes);
  for (const id of ids) {
    void api.updateHistoryStudyNotes(id, serialized).catch(() => {});
  }
}

/** 文本翻译刚落库时，如果对应学习笔记已经命中内存缓存，立即挂回那条历史。 */
function syncSavedHistoryNotes(link: TextHistoryLink): void {
  const checked = cache.get(`check\n${link.source}`);
  if (checked?.status === "done" && checked.notes.english) {
    persistNotesForIds([link.id], true, checked.notes);
    return;
  }
  const vocab = cache.get(`vocab\n${link.translation}`);
  if (vocab?.status === "done" && vocab.notes.english) {
    persistNotesForIds([link.id], false, vocab.notes);
  }
}

onTextHistorySaved(syncSavedHistoryNotes);

/**
 * 界面上列的是哪份，就记哪份：没被采纳的不能记（记了，下次就按没给用户看过的说法来），翻回以前查过的那段，又以当时列的为准。
 * `late`：回复到的时候界面上已经是别的一篇。`before`：这份是重新看全了的，以前列的这几处里没再提的就是没错
 */
function keep(request: StudyRequest, notes: StudyNotes, late = false, before?: Edit[]) {
  if (request.check) advice.remember(read(request.text), notes.edits ?? [], late, before);
}

/** 手上有笔记时又问来一份：怎么合见 combine；有一部分还是原来的，说明为什么 */
function settle(kept: StudyNotes | null, notes: StudyNotes, pressed: boolean): Extract<StudyState, { status: "done" }> {
  if (!kept) return { status: "done", notes };
  const say = (merged: StudyNotes, message: string): ReturnType<typeof settle> => ({
    status: "done",
    notes: merged,
    again: { message, failed: false },
  });
  if (!notes.english) return say(kept, "模型这次说这段不是英文，留着原来的");
  const merged = combine(kept, notes, pressed);
  const oldIssues = merged.issues === kept.issues && kept.issues.length > 0;
  const oldWords = merged.vocab === kept.vocab;
  if (!oldIssues && !oldWords) return { status: "done", notes: merged };
  let why = "这次给的词更少";
  if (!(oldIssues ? issuesWhole : wordsWhole)(notes)) why = "这次的回复不全";
  else if (oldIssues) why = notes.issues.length < kept.issues.length ? "这次找出来的更少" : "这次找出来的不一样";
  const what = oldIssues && oldWords ? "" : oldIssues ? "写错的地方" : "词汇";
  return say(merged, `${why}，${what}留着原来的`);
}

/** `pressed`：用户按了「重试」，不是自动重问 */
function ask(request: StudyRequest, source: string, pressed = false) {
  const key = keyOf(request);
  const my = era;
  redo.delete(key);
  if (!cache.has(key) && cache.size >= KEEP) {
    const oldest = [...cache].find(([, state]) => !pending(state));
    if (oldest) {
      cache.delete(oldest[0]);
      redo.delete(oldest[0]);
    }
  }
  // 还有没有人要：看 store 里现在是不是这一篇，不看组件在不在（去设置页时组件不在，这一篇还在）。
  // 换了一篇、退出了阅读视图、换了模型，不合格的回复就不再重试。
  // 只要词汇的按译文存，也按译文看：两篇原文译成同一句时，后一篇也在等这份回复
  const wanted = () => {
    if (my !== era) return false;
    const now = useLookup.getState();
    return request.check ? now.longSource === source : now.longText === request.text;
  };
  // 已经有笔记了：问的时候、没问成的时候都留着；问成了换不换见 settle
  const before = cache.get(key);
  const kept = before?.status === "done" && before.notes.english ? before.notes : null;
  put(key, kept ? { status: "done", notes: kept, again: "loading" } : { status: "loading" });
  // 上次确认过是英文的还算数：刚开始重新翻译、语种还没发来时点「重试」，手上没有这一条
  const known = before?.status === "done" && before.notes.disputed;
  const fresh = pressed && kept !== null;
  void fetchStudyNotes(known ? { ...request, confirmed: true } : request, wanted, { advice, pressed, fresh }).then(
    (notes) => {
      if (my !== era) return;
      const state = settle(kept, notes, pressed);
      // 界面用的是这次列的、又列全了，才能说没再提的都没错
      const before = fresh && state.notes.edits === notes.edits && issuesWhole(notes) && !notes.capped ? kept?.edits : undefined;
      const late = !wanted();
      if (late && before) unseen.set(state.notes, before);
      keep(request, state.notes, late, late ? undefined : before);
      put(key, state);
      // 异步回写到对应的翻译历史，方便以后离线复习（不阻塞、失败不影响前台展示）
      if (state.notes.english) {
        const ids = findTextHistoryIds(request.check ? { source } : { source, translation: request.text });
        persistNotesForIds(ids, request.check, state.notes);
        // 记入滚动 30 天排行：按条目去重，首轮报错重试或残缺恢复能补齐漏掉的错误/词汇，同条重试绝不双计
        recordFreshNotesForRankings(key, request, state.notes);
      }
    },
    (err) => {
      if (my !== era) return;
      const message = String(err).replace(/^Error:\s*/, "").replace(/[。.\s]+$/, "");
      if (kept) put(key, { status: "done", notes: kept, again: wanted() ? { message, failed: true } : undefined });
      else put(key, wanted() ? { status: "error", message } : null);
    },
  );
}

/**
 * 学习笔记的取用。`request` 为 null（还在翻译、没写完、两端都不是英文）时不问；
 * 但原文没变，之前从原文里挑出来的笔记仍然是对的，照旧给出来（重新翻译、点了停止、断网时都不收走）。
 * `check` 说的是给出来的这一份有没有挑错；`confirmed` 是 Rust 确认了原文是英文（没有 `request` 时点「重试」要用）。
 */
export function useStudyNotes(
  request: StudyRequest | null,
  source: string,
  busy: boolean,
  confirmed: boolean,
): { study: StudyState | null; check: boolean; retry: () => void } {
  useSyncExternalStore(subscribe, snapshot, snapshot);

  let wantedNow = request;
  const first = request ? cache.get(keyOf(request)) : undefined;
  if (request?.translation && first?.status === "done" && !first.notes.english) {
    wantedNow = { text: request.translation, check: false }; // 原文不是英文，问过就不再问：改从英文译文里挑词
  }
  const askKey = wantedNow ? keyOf(wantedNow) : null;

  // 没问成的，回到这个界面就重新问（多半是刚去设置页填了 Key）；手上那份是全的，就不再花钱，只把旧话收走
  useEffect(() => startOver(failed), []);
  // 新开始一次翻译：不合格的记下来，译完重新问
  useEffect(() => {
    if (busy) startOver(unsettled);
  }, [busy, source]);
  useEffect(() => {
    if (!request || !wantedNow || askKey === null) return;
    touch(keyOf(request)); // 原文问过的那份也在用：别让它自己的词汇把它挤掉
    touch(askKey);
    if (!cache.has(askKey) || redo.has(askKey)) ask(wantedNow, source);
  }, [askKey, source]);

  const shown = wantedNow ?? { text: source, check: true, confirmed };
  const state = cache.get(keyOf(shown)) ?? null;
  // 换到一段以前查过的：正在重新翻译时也已经摆出来了，不等译完
  useEffect(() => {
    const held = cache.get(keyOf(shown));
    if (held?.status !== "done") return;
    keep(shown, held.notes, false, unseen.get(held.notes));
    unseen.delete(held.notes);
  }, [keyOf(shown)]);
  return {
    // 上一次的报错说的是上一次的事，正在重新翻译时不留着；停了、断网了还是要说，不能悄悄没了
    study: busy && state?.status === "error" ? null : state,
    check: shown.check,
    retry: () => ask(shown, source, true),
  };
}
