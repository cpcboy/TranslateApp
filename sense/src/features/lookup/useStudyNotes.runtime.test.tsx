// 与 useUpdate.runtime.test.tsx 同一个办法：node 环境没有 DOM，用手写的最小 hooks 运行时跑真的 hook，
// 测的是它的状态逻辑（换一篇、去设置页、乱序、重试），不是 React 本身。store 是真的，只用它的 setState / getState。
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { StudyNotes, StudyRequest } from "../../lib/studyNotes";

type Cell = { deps: unknown[]; effect: () => void | (() => void); cleanup?: void | (() => void) };
const rt = vi.hoisted(() => ({ hooks: [] as Cell[], idx: 0, queue: [] as Array<() => void> }));

vi.mock("react", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react")>()),
  useSyncExternalStore: (_subscribe: unknown, get: () => unknown) => get(),
  useEffect: (fn: () => void | (() => void), deps: unknown[]) => {
    const index = rt.idx++;
    const last = rt.hooks[index];
    if (last?.deps.every((dep, at) => Object.is(dep, deps[at]))) return;
    const cell: Cell = (rt.hooks[index] = { deps, effect: fn });
    rt.queue.push(() => void (cell.cleanup = fn()));
  },
}));

const lib = vi.hoisted(() => ({ fetchStudyNotes: vi.fn() }));
vi.mock("../../lib/studyNotes", async (original) => ({ ...(await original<object>()), ...lib }));

import { useLookup } from "../../lib/store";
import { forgetStudyNotes, useStudyNotes } from "./useStudyNotes";

/** 渲染一次并跑完依赖变了的 effect，返回再渲染一次看到的结果 */
const render = (request: StudyRequest | null, source: string, busy: boolean) => {
  const pass = () => {
    rt.idx = 0;
    return useStudyNotes(request, source, busy);
  };
  pass();
  for (const effect of rt.queue.splice(0)) effect();
  return pass();
};
/** 开始译这一篇：store 里换成它，界面上还没有要问的 */
const translating = (source: string) => {
  useLookup.setState({ longSource: source, longText: "" });
  return render(null, source, true);
};
/** 译完了：原文是英文，拿原文去问 */
const translated = (source: string, over: Partial<StudyRequest> = {}, text = "译文") => {
  useLookup.setState({ longSource: source, longText: text });
  return render({ text: source, check: true, ...over }, source, false);
};
/** 点了停止、断网：没在译，也没有要问的 */
const stopped = (source: string) => render(null, source, false);
/** 组件卸载（去设置页、退出阅读视图） */
const unmount = () => {
  for (const cell of rt.hooks) cell.cleanup?.();
  rt.hooks = [];
};
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const notes = (term: string, over: Partial<StudyNotes> = {}): StudyNotes => ({
  english: true,
  disputed: false,
  issues: [],
  vocab: [{ term, pos: "v", meaning: "x", synonyms: [] }],
  dropped: 0,
  droppedIssues: 0,
  capped: false,
  truncated: false,
  ...over,
});

/** 每次请求的结果由测试决定什么时候、怎么回 */
let calls: Array<{ request: StudyRequest; wanted: () => boolean; ok: (value: StudyNotes) => void; fail: (err: unknown) => void }>;
/** 笔记放在模块里，跨用例留着：每个用例用自己的文字 */
let round = 0;
let A = "";
let B = "";

beforeEach(() => {
  round += 1;
  A = `text A ${round}`;
  B = `text B ${round}`;
  rt.hooks = [];
  rt.queue = [];
  calls = [];
  lib.fetchStudyNotes.mockReset().mockImplementation(
    (request: StudyRequest, wanted: () => boolean) => new Promise((ok, fail) => calls.push({ request, wanted, ok, fail })),
  );
});

describe("useStudyNotes", () => {
  it("没有要问的：不发请求", () => {
    expect(translating(A).study).toBeNull();
    expect(stopped(A).study).toBeNull();
    expect(calls).toHaveLength(0);
  });

  it("先是加载中，回来就是结果；同一份再渲染多少次都只问一次", async () => {
    expect(translated(A).study).toEqual({ status: "loading" });
    calls[0].ok(notes("a"));
    await settle();
    expect(translated(A)).toMatchObject({ study: { status: "done", notes: notes("a") }, check: true });
    translated(A);
    expect(calls).toHaveLength(1);
  });

  it("去一趟设置再回来：笔记还在，不再问；还没回来的接着等，也不再问", async () => {
    translated(A);
    unmount();
    expect(calls[0].wanted()).toBe(true); // 这一篇还在 store 里：不合格照样该重试
    expect(translated(A).study).toEqual({ status: "loading" });
    calls[0].ok(notes("a"));
    await settle();
    for (let trip = 0; trip < 3; trip += 1) {
      unmount();
      expect(translated(A).study).toMatchObject({ status: "done" });
    }
    expect(calls).toHaveLength(1);
  });

  it("去设置页之前是报错：回来自动重新问（多半是去填了 Key）", async () => {
    translated(A);
    calls[0].fail("还没接入模型");
    await settle();
    expect(translated(A).study).toMatchObject({ status: "error" });
    unmount();
    expect(translated(A).study).toEqual({ status: "loading" });
    expect(calls).toHaveLength(2);
  });

  it("笔记还在路上就把同一段再译一遍：接着等那一份，不再问第二次", async () => {
    translated(A);
    translating(A);
    calls[0].ok(notes("a"));
    await settle();
    expect(translated(A).study).toEqual({ status: "done", notes: notes("a") });
    expect(calls).toHaveLength(1);
  });

  it("同一段再译一遍：正在译、点了停止、断网，已有的笔记都还在", async () => {
    translated(A);
    calls[0].ok(notes("a"));
    await settle();
    for (const now of [translating(A), stopped(A), translated(A)]) {
      expect(now).toMatchObject({ study: { status: "done", notes: notes("a") }, check: true });
    }
    expect(calls).toHaveLength(1);
  });

  it("A → B → A：第二次译 A 直接用上次的", async () => {
    for (const [index, source] of [A, B, A].entries()) {
      translating(source);
      translated(source);
      calls[index]?.ok(notes(source));
      await settle();
    }
    expect(translated(A).study).toEqual({ status: "done", notes: notes(A) });
    expect(calls).toHaveLength(2);
  });

  it("出错的、没写完的、有略过的、说不是英文的：再译这一段就重新问；中间夹着一篇没有笔记的也一样", async () => {
    for (const bad of [null, { truncated: true }, { dropped: 1 }, { english: false }]) {
      const text = `${A} ${JSON.stringify(bad)}`;
      const before = calls.length;
      translating(text);
      translated(text);
      if (bad) calls[before].ok(notes("bad", bad));
      else calls[before].fail(new Error("断网"));
      await settle();
      translated(text);
      expect(calls).toHaveLength(before + 1); // 自己不会反复重试
      translating(B);
      stopped(B);
      translating(text);
      translated(text);
      expect(calls).toHaveLength(before + 2);
      calls[before + 1].ok(notes("good"));
      await settle();
      expect(translated(text).study).toMatchObject({ status: "done", notes: { vocab: [{ term: "good" }] } });
    }
  });

  describe("手上已经有笔记，又问了一次", () => {
    const wrong = (count: number) =>
      Array.from({ length: count }, (_, index) => ({ fragment: `f${index}`, replacement: "r", category: "other", explanation: "x" }));
    /** 先拿到一份，再按「重试」，还没回来 */
    const again = async (over: Partial<StudyNotes>) => {
      translated(A);
      calls[0].ok(notes("old", over));
      await settle();
      translated(A).retry();
    };
    const partial = { issues: wrong(3), dropped: 1 };
    const now = async () => {
      await settle();
      return translated(A).study;
    };

    it("问的时候、断网时：原来的一直在，说明没成", async () => {
      await again(partial);
      expect(translated(A).study).toEqual({ status: "done", notes: notes("old", partial), again: "loading" });
      calls[1].fail(new Error("断网"));
      expect(await now()).toEqual({ status: "done", notes: notes("old", partial), again: { message: "断网" } });
    });

    it("不全的：找出来的更少、没找出错、说不是英文，都不换；一样多或更多才换，没给词就留着原来的词", async () => {
      for (const poorer of [{ issues: wrong(1) }, { issues: [] }, { english: false, issues: [], vocab: [] }]) {
        A = `${A}+`;
        calls = [];
        await again(partial);
        calls[1].ok(notes("new", poorer));
        expect(await now()).toMatchObject({ notes: notes("old", partial), again: { message: expect.any(String) } });
      }
      A = `${A}+`;
      calls = [];
      await again(partial);
      calls[1].ok(notes("new", { issues: wrong(4), vocab: [] }));
      expect(await now()).toEqual({ status: "done", notes: notes("old", { issues: wrong(4), dropped: 1 }) }); // 词是原来那份的，略过的条数也跟着它
    });

    it("全的：用户要的是重新看一遍，整份换掉，哪怕错误变少了", async () => {
      await again({ issues: wrong(2) });
      calls[1].ok(notes("new"));
      expect(await now()).toEqual({ status: "done", notes: notes("new") });
    });

    it("全的也不会被一句「不是英文」换掉：那样面板就整个没了", async () => {
      await again({ issues: wrong(2) });
      calls[1].ok(notes("new", { english: false, issues: [], vocab: [] }));
      expect(await now()).toMatchObject({ notes: notes("old", { issues: wrong(2) }), again: { message: expect.any(String) } });
    });

    it("同一段再译一遍引起的重问也一样留着；还在重问时又译一遍，不多问", async () => {
      translated(A);
      calls[0].ok(notes("old", partial));
      await settle();
      translating(A);
      expect(translated(A).study).toMatchObject({ notes: { issues: wrong(3) }, again: "loading" });
      translating(A);
      translated(A);
      expect(calls).toHaveLength(2);
      calls[1].fail(new Error("断网"));
      expect(await now()).toMatchObject({ notes: { issues: wrong(3) }, again: { message: "断网" } });
    });

    it("停了翻译之后按重试、又没成：笔记和原因都在，不会悄悄没了", async () => {
      translated(A);
      calls[0].ok(notes("old", partial));
      await settle();
      translating(A);
      stopped(A).retry();
      calls[1].fail(new Error("断网"));
      await settle();
      expect(stopped(A).study).toMatchObject({ notes: { issues: wrong(3) }, again: { message: "断网" } });
    });
  });

  it("停了翻译之后，没拿到过笔记的报错也说出来，不收走", async () => {
    translated(A);
    calls[0].fail(new Error("断网"));
    await settle();
    expect(translating(A).study).toBeNull();
    expect(stopped(A).study).toEqual({ status: "error", message: "断网" });
  });

  it("换了模型：旧笔记作废，重新问；旧模型还在路上的回复来了也不要", async () => {
    translated(A);
    calls[0].ok(notes("old"));
    await settle();
    translated(B);
    unmount();
    forgetStudyNotes();
    expect(translated(B).study).toEqual({ status: "loading" });
    calls[1].ok(notes("old model"));
    await settle();
    expect(translated(B).study).toEqual({ status: "loading" });
    calls[2].ok(notes("new model"));
    await settle();
    expect(translated(B).study).toMatchObject({ notes: { vocab: [{ term: "new model" }] } });
    expect(translated(A).study).toEqual({ status: "loading" });
  });

  it("正在重新翻译时不留着上一次的报错", async () => {
    translated(A);
    calls[0].fail(new Error("断网"));
    await settle();
    expect(translating(A).study).toBeNull();
  });

  it("换了一篇、退出阅读视图：上一份不合格也不再重试，也不留下报错；它的结果不会画到新的一篇上", async () => {
    translated(A);
    translating(B);
    expect(calls[0].wanted()).toBe(false);
    calls[0].fail(new Error("已经换了一篇"));
    await settle();
    expect(translated(B).study).toEqual({ status: "loading" });
    calls[1].ok(notes("b"));
    await settle();
    expect(translated(B).study).toEqual({ status: "done", notes: notes("b") });
    // 回到 A：没有旧报错，重新问
    expect(translated(A).study).toEqual({ status: "loading" });
    useLookup.setState({ longSource: null, longText: "" });
    expect(calls[2].wanted()).toBe(false);
  });

  it("只要词汇的那种：译文换了，旧译文的那一份就没人要了", () => {
    translated("中文", { text: "Old translation.", check: false }, "Old translation.");
    expect(calls[0].wanted()).toBe(true);
    useLookup.setState({ longText: "New translation." });
    expect(calls[0].wanted()).toBe(false);
  });

  it("模型说原文不是英文、手上有英文译文：改从译文里挑词，只多问这一次", async () => {
    const request = { translation: `Happy birthday ${round}` };
    translated(A, request, request.translation);
    calls[0].ok(notes("x", { english: false, vocab: [] }));
    await settle();
    expect(translated(A, request, request.translation)).toMatchObject({ study: { status: "loading" }, check: false });
    expect(calls[1].request).toEqual({ text: request.translation, check: false });
    calls[1].ok(notes("birthday"));
    await settle();
    expect(translated(A, request, request.translation).study).toEqual({ status: "done", notes: notes("birthday") });
    expect(calls).toHaveLength(2);
    // 再译一遍：「不是英文」重新问一眼，译文没变，词汇不用再问
    translating(A);
    translated(A, request, request.translation);
    expect(calls).toHaveLength(3);
    calls[2].ok(notes("x", { english: false, vocab: [] }));
    await settle();
    expect(translated(A, request, request.translation).study).toEqual({ status: "done", notes: notes("birthday") });
    expect(calls).toHaveLength(3);
  });

  it("StrictMode 把 effect 清理再重跑：同一份仍然只问一次", () => {
    translated(A);
    for (const cell of rt.hooks) {
      cell.cleanup?.();
      cell.cleanup = cell.effect();
    }
    expect(calls).toHaveLength(1);
  });

  it("失败：带原因；点重试重新问，成功就换成结果", async () => {
    translated(A);
    calls[0].fail(new Error("连不上。"));
    await settle();
    const now = translated(A);
    expect(now.study).toEqual({ status: "error", message: "连不上" });
    now.retry();
    expect(translated(A).study).toEqual({ status: "loading" });
    calls[1].ok(notes("a"));
    await settle();
    expect(translated(A).study).toMatchObject({ status: "done" });
    expect(calls).toHaveLength(2);
  });
});
