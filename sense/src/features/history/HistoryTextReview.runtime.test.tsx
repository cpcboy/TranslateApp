// 真的 HistoryTextReview，跑在最小 hooks 运行时上：盯住划词并发乱序、缓存补记与卸载取消。
import { isValidElement, type ReactElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { api, type HistoryDetail } from "../../lib/ipc";

type Cell = Record<string, unknown>;
const rt = vi.hoisted(() => ({ cells: [] as Cell[], idx: 0, effects: [] as Array<() => void>, dirty: false }));
vi.mock("react", async (original) => {
  const cell = (make: () => Cell) => {
    rt.cells[rt.idx] ??= make();
    return rt.cells[rt.idx++];
  };
  const effect = (fn: () => void, deps: unknown[]) => {
    const state = cell(() => ({}));
    const last = state.deps as unknown[] | undefined;
    if (!last?.every((dep, at) => Object.is(dep, deps[at]))) {
      rt.effects.push(() => {
        (state.off as (() => void) | undefined)?.();
        state.off = fn();
      });
    }
    state.deps = deps;
  };
  return {
    ...(await original<typeof import("react")>()),
    useState: (init: unknown) => {
      const state = cell(() => ({ value: typeof init === "function" ? init() : init }));
      const set = (next: unknown) => {
        state.value = typeof next === "function" ? next(state.value) : next;
        rt.dirty = true;
      };
      return [state.value, set];
    },
    useRef: (value: unknown) => cell(() => ({ current: value })),
    useContext: () => 1,
    useId: () => (cell(() => ({ id: `id${rt.idx}` })).id as string),
    useMemo: (make: () => unknown) => make(),
    useCallback: (fn: unknown, deps: unknown[]) => {
      const state = cell(() => ({}));
      const last = state.deps as unknown[] | undefined;
      if (!last?.every((dep, at) => Object.is(dep, deps[at]))) Object.assign(state, { fn, deps });
      return state.fn;
    },
    useLayoutEffect: effect,
    useEffect: effect,
  };
});

vi.mock("../lookup/scrollSync", () => ({ createScrollSync: () => Object.assign(() => {}, { hold() {}, reset() {} }) }));
vi.mock("../lookup/SpeakButton", () => ({ SpeakButton: () => null, SpeakProblem: () => null, useSpeakProblemId: () => null }));
vi.mock("../lookup/LongTextView", () => ({
  Pane: ({ children, footer, scrollRef }: { children?: ReactNode; footer?: ReactNode; scrollRef?: unknown }) => ({
    type: "section",
    props: { ref: scrollRef, children: [children, footer] },
  }),
  Prose: ({ text }: { text: string }) => ({ type: "p", props: { children: text } }),
}));

const page = vi.hoisted(() => ({
  heard: [] as Array<{ type: string; fn: (event: object) => void }>,
  selection: null as object | null,
}));
const fire = (type: string, event: object = {}) => page.heard.filter((item) => item.type === type).forEach((item) => item.fn(event));
const target = {
  addEventListener: (type: string, fn: (event: object) => void) => void page.heard.push({ type, fn }),
  removeEventListener: (type: string, fn: unknown) => void (page.heard = page.heard.filter((item) => item.type !== type || item.fn !== fn)),
};
vi.stubGlobal("window", {
  innerWidth: 960,
  innerHeight: 900,
  ...target,
  getSelection: () => page.selection,
});
vi.stubGlobal("document", {
  ...target,
  createRange: () => ({
    startContainer: null,
    startOffset: 0,
    selectNodeContents() {},
    setEnd() {},
    toString: () => "",
  }),
});
vi.stubGlobal("Node", { ELEMENT_NODE: 1, DOCUMENT_POSITION_FOLLOWING: 4 });

import { HistoryTextReview } from "./HistoryTextReview";

type Props = { children?: ReactNode; [key: string]: unknown };
function walk(node: ReactNode): Array<ReactElement<Props>> {
  const found: Array<ReactElement<Props>> = [];
  const visit = (item: ReactNode) => {
    if (Array.isArray(item)) item.forEach(visit);
    else if (item && typeof item === "object" && "props" in item) {
      const element = item as { type?: unknown; props: Props };
      if (isValidElement(item) || typeof element.type === "string") {
        found.push(element as ReactElement<Props>);
        visit(element.props.children);
      }
    }
  };
  visit(node);
  return found;
}

const sampleDetail: HistoryDetail = {
  id: 42,
  kind: "text",
  source_text: "I sent your report to review it again.",
  result_text: "我把报告发回再审查一遍。",
  headword: null,
  source_lang: "en",
  source_lang_name: "英文",
  source_confident: true,
  target_lang: "zh",
  target_lang_name: "中文",
  model: "test-model",
  truncated: false,
  untranslated: false,
  created_at: 1780000000000,
  payload_json: null,
  study_notes_json: null,
};

const flush = async () => {
  await new Promise((resolve) => setTimeout(resolve, 0));
  if (rt.dirty) paint();
};

let tree: ReactNode;
const closeGlossRef: { current: (() => boolean) | null } = { current: null };
const paint = () => {
  do {
    rt.idx = 0;
    rt.dirty = false;
    tree = HistoryTextReview({ detail: sampleDetail, closeGlossRef });
    for (const run of rt.effects.splice(0)) run();
  } while (rt.dirty);
};

const setupSourceDom = () => {
  const panes = walk(tree).filter((el) => el.props.scrollRef !== undefined);
  const leftPane = panes[0];
  const anchorNode = { nodeType: 3, textContent: sampleDetail.source_text, parentElement: { closest: () => null } };
  const body = { contains: (node: unknown) => node === anchorNode, textContent: sampleDetail.source_text };
  const leftRef = leftPane?.props.scrollRef as { current: unknown };
  leftRef.current = { firstElementChild: body, scrollTop: 0 };
  return anchorNode;
};

const selectWord = (anchorNode: object, term: string, seq: number) => {
  const start = sampleDetail.source_text.indexOf(term);
  page.selection = {
    anchorNode,
    anchorOffset: start + seq,
    focusNode: anchorNode,
    focusOffset: start + term.length,
    rangeCount: 1,
    getRangeAt: () => ({
      startContainer: anchorNode,
      startOffset: start,
      toString: () => term,
    }),
    toString: () => term,
  };
  fire("mousedown", { button: 0 });
  fire("selectionchange");
  fire("mouseup", { clientX: 100, clientY: 200, detail: 1 });
  paint();
};

const allText = () =>
  walk(tree)
    .map((el) => el.props.children)
    .flat(4)
    .filter((item) => typeof item === "string")
    .join(" ");

beforeEach(() => {
  Object.assign(rt, { cells: [], effects: [], dirty: false });
  Object.assign(page, { heard: [], selection: null });
  closeGlossRef.current = null;
});

describe("HistoryTextReview 划词并发与缓存语义", () => {
  it("F3：乱序与正序返回均保持展示、重开缓存与排行上报一致为 NEWER-SECOND（仅 1 条）", async () => {
    const explainSpy = vi.spyOn(api, "explainWord");
    const recordSpy = vi.spyOn(api, "recordGlossStudy").mockResolvedValue(true);
    try {
      paint();
      const anchorNode = setupSourceDom();

      for (const [term, reverse] of [["report", true], ["review", false]] as const) {
        explainSpy.mockReset();
        recordSpy.mockClear();
        let resolveFirst: (value: object) => void = () => {};
        let resolveSecond: (value: object) => void = () => {};
        explainSpy
          .mockReturnValueOnce(new Promise((resolve) => (resolveFirst = resolve as typeof resolveFirst)))
          .mockReturnValueOnce(new Promise((resolve) => (resolveSecond = resolve as typeof resolveSecond)));

        selectWord(anchorNode, term, 0);
        closeGlossRef.current?.();
        paint();
        selectWord(anchorNode, term, 1);

        if (reverse) {
          resolveSecond({ term, pos: "n.", gloss: "NEWER-SECOND", note: "" });
          await flush();
          resolveFirst({ term, pos: "n.", gloss: "OLDER-FIRST", note: "" });
          await flush();
        } else {
          resolveFirst({ term, pos: "n.", gloss: "OLDER-FIRST", note: "" });
          await flush();
          resolveSecond({ term, pos: "n.", gloss: "NEWER-SECOND", note: "" });
          await flush();
        }

        expect(allText().includes("NEWER-SECOND"), allText()).toBe(true);
        expect(recordSpy).toHaveBeenCalledTimes(1);
        expect(recordSpy.mock.calls[0][0].gloss).toBe("NEWER-SECOND");

        closeGlossRef.current?.();
        paint();
        selectWord(anchorNode, term, 2);
        expect(allText().includes("NEWER-SECOND"), allText()).toBe(true);
        expect(allText().includes("OLDER-FIRST"), allText()).toBe(false);
        expect(recordSpy).toHaveBeenCalledTimes(1);
        closeGlossRef.current?.();
        paint();
      }
    } finally {
      explainSpy.mockRestore();
      recordSpy.mockRestore();
    }
  });

  it("单次划词被收起后缓存但不上报；重开命中缓存补记 1 次；卸载时丢弃迟到上报", async () => {
    const explainSpy = vi.spyOn(api, "explainWord");
    const recordSpy = vi.spyOn(api, "recordGlossStudy").mockResolvedValue(true);
    try {
      paint();
      const anchorNode = setupSourceDom();

      let resolveOne: (value: object) => void = () => {};
      explainSpy.mockReturnValueOnce(new Promise((resolve) => (resolveOne = resolve as typeof resolveOne)));
      selectWord(anchorNode, "report", 0);
      closeGlossRef.current?.();
      paint();
      resolveOne({ term: "report", pos: "n.", gloss: "报告", note: "" });
      await flush();
      expect(recordSpy).not.toHaveBeenCalled();

      selectWord(anchorNode, "report", 1);
      expect(allText().includes("报告"), allText()).toBe(true);
      expect(recordSpy).toHaveBeenCalledTimes(1);

      let resolveLate: (value: object) => void = () => {};
      explainSpy.mockReturnValueOnce(new Promise((resolve) => (resolveLate = resolve as typeof resolveLate)));
      selectWord(anchorNode, "review", 0);
      for (const cell of rt.cells) {
        if (typeof cell.off === "function") (cell.off as () => void)();
      }
      resolveLate({ term: "review", pos: "v.", gloss: "审查", note: "" });
      await flush();
      expect(recordSpy).toHaveBeenCalledTimes(1);
    } finally {
      explainSpy.mockRestore();
      recordSpy.mockRestore();
    }
  });
});
