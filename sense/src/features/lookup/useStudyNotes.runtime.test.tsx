// 与 useUpdate.runtime.test.tsx 同一个办法：node 环境没有 DOM，用手写的最小 hooks 运行时跑真的 hook，
// 测的是它的状态逻辑（换一篇、乱序、重试），不是 React 本身。
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { StudyNotes, StudyRequest } from "../../lib/studyNotes";

type Cell = { v?: unknown; current?: unknown; fn?: unknown; deps?: unknown[]; effect?: () => void | (() => void); cleanup?: void | (() => void) };
const rt = vi.hoisted(() => ({ hooks: [] as Cell[], idx: 0, queue: [] as Array<() => void> }));
const unchanged = (cell: Cell | undefined, deps: unknown[]) =>
  Boolean(cell?.deps && cell.deps.every((dep, index) => Object.is(dep, deps[index])));

vi.mock("react", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react")>()),
  useState: (init: unknown) => {
    const cell = (rt.hooks[rt.idx++] ??= { v: init });
    return [cell.v, (next: unknown) => void (cell.v = next)];
  },
  useRef: (init: unknown) => (rt.hooks[rt.idx++] ??= { current: init }),
  useCallback: (fn: unknown, deps: unknown[]) => {
    const index = rt.idx++;
    if (unchanged(rt.hooks[index], deps)) return rt.hooks[index].fn;
    rt.hooks[index] = { fn, deps };
    return fn;
  },
  useEffect: (fn: () => void | (() => void), deps: unknown[]) => {
    const index = rt.idx++;
    if (unchanged(rt.hooks[index], deps)) return;
    const cell: Cell = (rt.hooks[index] = { deps, effect: fn });
    rt.queue.push(() => void (cell.cleanup = fn()));
  },
}));

const lib = vi.hoisted(() => ({ fetchStudyNotes: vi.fn() }));
vi.mock("../../lib/studyNotes", () => lib);

import { useStudyNotes } from "./useStudyNotes";

/** 渲染一次并跑完依赖变了的 effect，返回再渲染一次看到的结果 */
const commit = (request: StudyRequest | null) => {
  const pass = () => {
    rt.idx = 0;
    return useStudyNotes(request);
  };
  pass();
  for (const effect of rt.queue.splice(0)) effect();
  return pass();
};
/** 组件卸载：跑每个 effect 的清理 */
const unmount = () => {
  for (const cell of rt.hooks) cell.cleanup?.();
};
/** 开发模式的 StrictMode：挂载后把所有 effect 清理一遍，再按原样重跑 */
const strictRemount = () => {
  unmount();
  for (const cell of rt.hooks) if (cell.effect) cell.cleanup = cell.effect();
};
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const notes = (term: string): StudyNotes => ({
  english: true,
  issues: [],
  vocab: [{ term, pos: "v", meaning: "x", synonyms: [] }],
  dropped: 0,
  truncated: false,
});
const A: StudyRequest = { text: "text A", check: true };
const B: StudyRequest = { text: "text B", check: true };

/** 每次请求的结果由测试决定什么时候、怎么回 */
let calls: Array<{ request: StudyRequest; isCurrent: () => boolean; ok: (value: StudyNotes) => void; fail: (err: unknown) => void }>;

beforeEach(() => {
  rt.hooks = [];
  rt.queue = [];
  calls = [];
  lib.fetchStudyNotes.mockReset().mockImplementation(
    (request: StudyRequest, isCurrent: () => boolean) =>
      new Promise((ok, fail) => calls.push({ request, isCurrent, ok, fail })),
  );
});

describe("useStudyNotes", () => {
  it("没有要问的：不发请求", () => {
    expect(commit(null).study).toBeNull();
    expect(calls).toHaveLength(0);
  });

  it("先是加载中，回来就是结果；同一份再渲染多少次都只问一次", async () => {
    expect(commit(A).study).toEqual({ status: "loading" });
    calls[0].ok(notes("a"));
    await settle();
    // 每次渲染都是新对象、内容一样
    expect(commit({ ...A }).study).toEqual({ status: "done", notes: notes("a") });
    commit({ ...A });
    expect(calls).toHaveLength(1);
  });

  it("重新翻译（中途没有要问的）之后还是同一份：直接用上次的，不再问", async () => {
    commit(A);
    calls[0].ok(notes("a"));
    await settle();
    expect(commit(null).study).toBeNull(); // 正在重新翻译
    expect(commit(A).study).toMatchObject({ status: "done" });
    expect(calls).toHaveLength(1);
  });

  it("还在路上就开始译另一篇（中途没有要问的）：上一份作废，不再为它重试；回到同一份时重新问", async () => {
    commit(A);
    expect(calls[0].isCurrent()).toBe(true);
    commit(null);
    expect(calls[0].isCurrent()).toBe(false);
    expect(commit(A).study).toEqual({ status: "loading" });
    expect(calls).toHaveLength(2);
    calls[1].ok(notes("new"));
    await settle();
    calls[0].ok(notes("old"));
    await settle();
    expect(commit(A).study).toEqual({ status: "done", notes: notes("new") });
  });

  it("还在路上就退出阅读视图：同样作废", () => {
    commit(A);
    unmount();
    expect(calls[0].isCurrent()).toBe(false);
  });

  it("StrictMode 把 effect 清理再重跑：同一份仍然只问一次，结果照样画出来", async () => {
    commit(A);
    strictRemount();
    expect(calls).toHaveLength(1);
    expect(calls[0].isCurrent()).toBe(true);
    calls[0].ok(notes("a"));
    await settle();
    expect(commit(A).study).toEqual({ status: "done", notes: notes("a") });
  });

  it("换了一篇：上一篇的笔记立刻不画；它迟到的结果也不会画到新的一篇上", async () => {
    commit(A);
    expect(commit(B).study).toEqual({ status: "loading" });
    expect(calls[0].isCurrent()).toBe(false); // 上一篇据此不再重试
    expect(calls[1].isCurrent()).toBe(true);
    calls[1].ok(notes("b"));
    await settle();
    calls[0].ok(notes("a"));
    await settle();
    expect(commit(B).study).toEqual({ status: "done", notes: notes("b") });
  });

  it("同一段文字，挑错和只要词汇是两份", () => {
    commit(A);
    commit({ ...A, check: false });
    expect(calls.map((call) => call.request.check)).toEqual([true, false]);
  });

  it("失败：带原因；点重试重新问，成功就换成结果", async () => {
    commit(A);
    calls[0].fail(new Error("连不上。"));
    await settle();
    const failed = commit(A);
    expect(failed.study).toEqual({ status: "error", message: "连不上" });
    expect(calls).toHaveLength(1); // 不会自己反复重试
    failed.retry();
    expect(commit(A).study).toEqual({ status: "loading" });
    calls[1].ok(notes("a"));
    await settle();
    expect(commit(A).study).toMatchObject({ status: "done" });
    expect(calls).toHaveLength(2);
  });
});
