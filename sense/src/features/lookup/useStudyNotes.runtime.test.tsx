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

const lib = vi.hoisted(() => ({
  fetchStudyNotes: vi.fn(),
  updateHistoryStudyNotes: vi.fn(async () => true),
  recordNotesStudy: vi.fn(async () => true),
}));
vi.mock("../../lib/studyNotes", async (original) => ({ ...(await original<object>()), ...lib }));
vi.mock("../../lib/ipc", async (original) => {
  const actual = await original<typeof import("../../lib/ipc")>();
  return {
    ...actual,
    api: {
      ...actual.api,
      updateHistoryStudyNotes: lib.updateHistoryStudyNotes,
      recordNotesStudy: lib.recordNotesStudy,
    },
  };
});

import { registerTextHistory } from "../../lib/history";
import { useLookup } from "../../lib/store";
import { forgetStudyNotes, useStudyNotes } from "./useStudyNotes";

/** 渲染一次并跑完依赖变了的 effect，返回再渲染一次看到的结果 */
const render = (request: StudyRequest | null, source: string, busy: boolean, confirmed = false) => {
  const pass = () => {
    rt.idx = 0;
    return useStudyNotes(request, source, busy, confirmed);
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
const stopped = (source: string, confirmed = false) => render(null, source, false, confirmed);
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
      expect(await now()).toEqual({ status: "done", notes: notes("old", partial), again: { message: "断网", failed: true } });
    });

    it("全的：断在半路、每条都对不上的回复不换，说明为什么", async () => {
      const kept = notes("old", { issues: wrong(3) });
      for (const bad of [
        { issues: wrong(1), vocab: [], truncated: true },
        { vocab: [], dropped: 2, droppedIssues: 2 },
      ]) {
        A = `${A}+`;
        calls = [];
        await again({ issues: wrong(3) });
        calls[1].ok(notes("new", bad));
        expect(await now()).toEqual({ status: "done", notes: kept, again: { message: expect.stringContaining("不全"), failed: false } });
      }
    });

    it("错误没列全的：这次全了却更少，错误留原来的、词用新的；从此算全的，再译几遍都不再问", async () => {
      await again({ issues: wrong(3), vocab: [], truncated: true });
      calls[1].ok(notes("new", { issues: wrong(2) }));
      expect(await now()).toEqual({
        status: "done",
        notes: notes("new", { issues: wrong(3) }),
        again: { message: expect.stringContaining("更少"), failed: false },
      });
      for (let pass = 0; pass < 3; pass += 1) {
        translating(A);
        translated(A);
      }
      expect(calls).toHaveLength(2);
      // 误报还能去掉：再按一次重试，两次都是全的，听后一次的
      translated(A).retry();
      calls[2].ok(notes("newer"));
      expect(await now()).toEqual({ status: "done", notes: notes("newer") });
    });

    it("错误没列全的：说不是英文，整份留着；找出来的更多就换，没给词就留着原来的词", async () => {
      const lost = { issues: wrong(3), dropped: 1, droppedIssues: 1 };
      await again(lost);
      calls[1].ok(notes("new", { english: false, issues: [], vocab: [] }));
      expect(await now()).toEqual({ status: "done", notes: notes("old", lost), again: { message: expect.stringContaining("不是英文"), failed: false } });
      translated(A).retry();
      calls[2].ok(notes("new", { issues: wrong(4), vocab: [] }));
      expect(await now()).toMatchObject({ notes: notes("old", { issues: wrong(4) }) });
    });

    it("只略过了一个词：错误那一半是全的，误报照样去得掉", async () => {
      await again({ issues: wrong(1), dropped: 1 });
      calls[1].ok(notes("new"));
      expect(await now()).toEqual({ status: "done", notes: notes("new") });
    });

    it("只略过了一个词、自动重问：没按重试，找出来的错误不会变少；词补上了，也不再问", async () => {
      translated(A);
      calls[0].ok(notes("old", partial));
      await settle();
      translating(A);
      translated(A);
      calls[1].ok(notes("new"));
      expect(await now()).toEqual({
        status: "done",
        notes: notes("new", { issues: wrong(3) }),
        again: { message: "这次找出来的更少，写错的地方留着原来的", failed: false },
      });
      translating(A);
      translated(A);
      expect(calls).toHaveLength(2);
    });

    it("没有错误的那份，又问来一份没写完的、也没找出错：结论不变，词汇更多就换上，没有东西留着原来的，不用说", async () => {
      await again({});
      const vocab = ["a", "b"].flatMap((term) => notes(term).vocab);
      calls[1].ok(notes("new", { vocab, truncated: true }));
      expect(await now()).toEqual({ status: "done", notes: notes("new", { vocab }) });
    });

    it("说明写的是哪一半留着原来的", async () => {
      const vocab = ["a", "b"].flatMap((term) => notes(term).vocab);
      const lost = { dropped: 1, droppedIssues: 1 };
      for (const [reply, message] of [
        [{ issues: wrong(1), ...lost }, "这次的回复不全，留着原来的"],
        [{ issues: wrong(1), ...lost, vocab: [...vocab, ...notes("c").vocab] }, "这次的回复不全，写错的地方留着原来的"],
        [{ issues: wrong(1) }, "这次给的词更少，词汇留着原来的"],
        [{ issues: wrong(3), ...lost }, "这次给的词更少，词汇留着原来的"],
      ] as const) {
        A = `${A}+`;
        calls = [];
        await again({ issues: wrong(2), vocab });
        calls[1].ok(notes("new", reply as Partial<StudyNotes>));
        expect(await now()).toMatchObject({ again: { message, failed: false } });
      }
    });

    it("说有错却对不上原文的：这次全的、说没有错，就是没有错，不再一遍遍问", async () => {
      await again({ dropped: 1, droppedIssues: 1 });
      calls[1].ok(notes("new"));
      expect(await now()).toEqual({ status: "done", notes: notes("new") });
      translating(A);
      translated(A);
      expect(calls).toHaveLength(2);
    });

    it("词汇不会越问越少：给得少的那次不换，说一声", async () => {
      const vocab = ["a", "b", "c"].flatMap((term) => notes(term).vocab);
      await again({ vocab });
      calls[1].ok(notes("new"));
      expect(await now()).toEqual({ status: "done", notes: notes("old", { vocab }), again: { message: expect.stringContaining("词"), failed: false } });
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

    it("没问成的话不会一直留着：不全的，再译一遍、去一趟设置（填了 Key）回来都重新问；全的不再花钱，旧话收走", async () => {
      for (const [over, asked] of [[partial, 3], [{ issues: wrong(3) }, 2]] as const) {
        for (const next of [() => translating(A), unmount]) {
          A = `${A}+`;
          calls = [];
          await again(over);
          calls[1].fail(new Error("还没填 API Key"));
          expect(await now()).toMatchObject({ again: { failed: true } });
          next();
          translated(A);
          expect(calls).toHaveLength(asked);
          calls[2]?.ok(notes("old", { issues: wrong(3) }));
          expect(await now()).toEqual({ status: "done", notes: notes("old", { issues: wrong(3) }) });
        }
      }
    });

    it("问成了、只是没换的：去一趟设置、再译一遍，都不多问，那句话收走", async () => {
      await again({ issues: wrong(3) });
      calls[1].ok(notes("cut", { issues: wrong(1), vocab: [], truncated: true }));
      expect(await now()).toMatchObject({ again: { failed: false } });
      for (const next of [unmount, () => translating(A)]) {
        next();
        expect(translated(A).study).toEqual({ status: "done", notes: notes("old", { issues: wrong(3) }) });
      }
      expect(calls).toHaveLength(2);
      // 原来那份不全的也一样：问成了就不是「没问成」，去一趟设置不再花钱
      A = `${A}+`;
      calls = [];
      await again(partial);
      calls[1].ok(notes("new", { english: false, issues: [], vocab: [] }));
      expect(await now()).toMatchObject({ again: { failed: false } });
      unmount();
      translated(A);
      expect(calls).toHaveLength(2);
    });
  });

  it("停了翻译之后，没拿到过笔记的报错也说出来，不收走", async () => {
    translated(A);
    calls[0].fail(new Error("断网"));
    await settle();
    expect(translating(A).study).toBeNull();
    expect(stopped(A).study).toEqual({ status: "error", message: "断网" });
  });

  it("每次都带上同一本「给过的改法」，按没按重试也说清楚；换了模型就换一本新的", async () => {
    translated(A);
    calls[0].ok(notes("one"));
    await settle();
    translated(A).retry();
    translated(B);
    const extras = () => lib.fetchStudyNotes.mock.calls.map((call) => call[2] as { advice: unknown; pressed: boolean });
    expect(extras().map((extra) => extra.pressed)).toEqual([false, true, false]);
    expect(extras()[0].advice).toBeTruthy();
    expect(new Set(extras().map((extra) => extra.advice)).size).toBe(1);
    forgetStudyNotes();
    translated(A);
    expect(extras()[3].advice).not.toBe(extras()[0].advice);
  });

  it("换了模型：旧笔记作废，重新问；旧模型还在路上的回复来了也不要", async () => {
    translated(A);
    calls[0].ok(notes("old"));
    await settle();
    translated(B);
    unmount();
    expect(calls[1].wanted()).toBe(true);
    forgetStudyNotes();
    expect(calls[1].wanted()).toBe(false); // 不合格也不再重试：第二次会问到新模型头上，回来又不要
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
    // 再译几遍、断了网：译文没变，两样都问过了，不再问，词汇一直在
    for (let pass = 0; pass < 3; pass += 1) {
      translating(A);
      expect(translated(A, request, request.translation).study).toEqual({ status: "done", notes: notes("birthday") });
    }
    expect(calls).toHaveLength(2);
  });

  it("两篇原文译成同一句：后一篇接着等同一份词汇，没成也说出来，能重试", async () => {
    const text = `Thank you very much ${round}.`;
    translated("非常感谢", { text, check: false }, text);
    translated("十分感谢", { text, check: false }, text);
    expect(calls).toHaveLength(1);
    expect(calls[0].wanted()).toBe(true);
    calls[0].fail(new Error("断网"));
    await settle();
    const now = translated("十分感谢", { text, check: false }, text);
    expect(now.study).toEqual({ status: "error", message: "断网" });
    now.retry();
    expect(calls).toHaveLength(2);
  });

  it("确认是英文的：停了翻译、正在重新翻译时点重试，也带着这一条；不然模型说不是英文，面板就悄悄没了", async () => {
    translated(A, { confirmed: true });
    calls[0].fail(new Error("断网"));
    await settle();
    translating(A);
    stopped(A, true).retry();
    expect(calls[1].request).toEqual({ text: A, check: true, confirmed: true });
    // 刚开始重新翻译，语种还没发来：上次确认过的还算数
    calls[1].ok(notes("x", { english: false, disputed: true, vocab: [] }));
    await settle();
    translating(A).retry();
    expect(calls[2].request).toMatchObject({ confirmed: true });
  });

  it("存满了：先走的是最久没用的，不是最早存的；一段的词汇也不会挤掉它自己的「不是英文」", async () => {
    const texts = Array.from({ length: 20 }, (_, index) => `${A} #${index}`);
    const visit = async (source: string, over: Partial<StudyRequest> = {}) => {
      translated(source, over);
      const last = calls[calls.length - 1];
      last.ok(notes("x", over.translation && last.request.check ? { english: false } : {}));
      await settle();
    };
    forgetStudyNotes();
    for (const text of texts) await visit(text);
    expect(calls).toHaveLength(20);
    translated(texts[0]); // 又用了一次
    await visit(B);
    translated(texts[0]);
    expect(calls).toHaveLength(21);
    translated(texts[1]);
    expect(calls).toHaveLength(22);

    forgetStudyNotes();
    calls = [];
    const over = { translation: `Happy birthday ${round}` };
    await visit(texts[0], over);
    for (const text of texts.slice(1)) await visit(text);
    expect(calls).toHaveLength(20);
    await visit(texts[0], over); // 词汇这时才问
    translated(texts[0], over);
    expect(calls.slice(20).map((call) => call.request.check)).toEqual([false]);
    // 词汇那份也按用没用过算：后面又来 18 段，它还在
    for (const text of texts.slice(2)) translated(text);
    translated(texts[0], over);
    for (let index = 0; index < 18; index += 1) await visit(`${B} #${index}`);
    calls = [];
    translated(texts[0], over);
    expect(calls).toHaveLength(0);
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

  it("学习笔记不论先到还是后到，都会回写到对应的翻译历史记录", async () => {
    lib.updateHistoryStudyNotes.mockClear();

    // 情况 1：历史记录先落库，学习笔记异步后到
    registerTextHistory(A, "译文 A", 101);
    translated(A, {}, "译文 A");
    calls[0].ok(notes("resilient"));
    await settle();
    expect(lib.updateHistoryStudyNotes).toHaveBeenCalledWith(101, expect.stringContaining('"resilient"'));

    // 情况 2：学习笔记已命中缓存，之后再次翻译同一句并落库为新历史 id
    lib.updateHistoryStudyNotes.mockClear();
    registerTextHistory(A, "译文 A", 102);
    expect(lib.updateHistoryStudyNotes).toHaveBeenCalledWith(102, expect.stringContaining('"resilient"'));
  });

  it("学习笔记首次成功时写入排行榜，用户点重试不重复计入易错次数", async () => {
    lib.recordNotesStudy.mockClear();
    const s = "He go home yesterday.";
    translated(s, {}, "他昨天回家了。");
    calls[0].ok(
      notes("home", {
        issues: [{ fragment: "He go", replacement: "He went", category: "tense", explanation: "过去式。" }],
      }),
    );
    await settle();
    expect(lib.recordNotesStudy).toHaveBeenCalledTimes(1);
    expect(lib.recordNotesStudy).toHaveBeenCalledWith(
      expect.objectContaining({
        check: true,
        issues: [expect.objectContaining({ fragment: "He go", sentence: "He go home yesterday." })],
      }),
    );

    // 点重试若给回同一份结果，不再重复累加
    lib.recordNotesStudy.mockClear();
    translated(s, {}, "他昨天回家了。").retry();
    calls[1].ok(
      notes("home", {
        issues: [{ fragment: "He go", replacement: "He went", category: "tense", explanation: "过去式。" }],
      }),
    );
    await settle();
    expect(lib.recordNotesStudy).not.toHaveBeenCalled();

    // 首轮失败后点重试成功：必须补记排行榜（不能漏记）
    lib.recordNotesStudy.mockClear();
    const sErr = "She don't know the answer.";
    translated(sErr, {}, "她不知道答案。");
    calls[2].fail(new Error("临时超时"));
    await settle();
    expect(lib.recordNotesStudy).not.toHaveBeenCalled();
    translated(sErr, {}, "她不知道答案。").retry();
    calls[3].ok(
      notes("answer", {
        issues: [{ fragment: "She don't", replacement: "She doesn't", category: "agreement", explanation: "三单。" }],
      }),
    );
    await settle();
    expect(lib.recordNotesStudy).toHaveBeenCalledTimes(1);
    expect(lib.recordNotesStudy).toHaveBeenCalledWith(
      expect.objectContaining({
        check: true,
        issues: [expect.objectContaining({ fragment: "She don't" })],
      }),
    );

    // 首轮残缺（只拿到词汇，缺错误），重试补全错误：只补记新增错误，不重记旧词汇
    lib.recordNotesStudy.mockClear();
    const sPartial = "I very like apples.";
    translated(sPartial, {}, "我非常喜欢苹果。");
    calls[4].ok(notes("apple", { truncated: true, issues: [] }));
    await settle();
    expect(lib.recordNotesStudy).toHaveBeenCalledTimes(1);
    expect(lib.recordNotesStudy).toHaveBeenCalledWith(
      expect.objectContaining({ check: false, issues: [], vocab: [expect.objectContaining({ term: "apple" })] }),
    );
    lib.recordNotesStudy.mockClear();
    translated(sPartial, {}, "我非常喜欢苹果。").retry();
    calls[5].ok(
      notes("apple", {
        truncated: false,
        issues: [{ fragment: "very like", replacement: "really like", category: "chinese_english", explanation: "中式英语。" }],
      }),
    );
    await settle();
    expect(lib.recordNotesStudy).toHaveBeenCalledTimes(1);
    expect(lib.recordNotesStudy).toHaveBeenCalledWith(
      expect.objectContaining({
        check: true,
        issues: [expect.objectContaining({ fragment: "very like" })],
        vocab: [],
      }),
    );
  });
});
