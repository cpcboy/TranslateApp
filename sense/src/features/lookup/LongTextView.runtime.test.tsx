// 真的 LongTextView + 真的 useStudyNotes，跑在最小的 hooks 运行时上。和 useStudyNotes.runtime.test.tsx 的差别：
// 这里的 useSyncExternalStore 真的订阅，只有「通知了、而且快照真的变了」才重画——笔记回来了界面却不动，这里会红。
import { isValidElement, type ReactElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { api, type LanguagePair } from "../../lib/ipc";
import type { StudyNotes } from "../../lib/studyNotes";

type Cell = Record<string, unknown>;
const rt = vi.hoisted(() => ({ cells: [] as Cell[], idx: 0, effects: [] as Array<() => void>, dirty: false, off: () => {} }));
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
    // 依赖没变就还是原来那个，和真的一样：不然每画一次，听事件的 effect 都会重来
    useCallback: (fn: unknown, deps: unknown[]) => {
      const state = cell(() => ({}));
      const last = state.deps as unknown[] | undefined;
      if (!last?.every((dep, at) => Object.is(dep, deps[at]))) Object.assign(state, { fn, deps });
      return state.fn;
    },
    useLayoutEffect: effect,
    useEffect: effect,
    useSyncExternalStore: (subscribe: (listener: () => void) => () => void, get: () => unknown) => {
      const seen = get();
      rt.off();
      rt.off = subscribe(() => {
        if (!Object.is(get(), seen)) rt.dirty = true;
      });
      return seen;
    },
  };
});
const lib = vi.hoisted(() => ({ fetchStudyNotes: vi.fn() }));
vi.mock("../../lib/studyNotes", async (original) => ({ ...(await original<object>()), ...lib }));
const sync = vi.hoisted(() => ({ hold: vi.fn() }));
vi.mock("./scrollSync", () => ({ createScrollSync: () => Object.assign(() => {}, { hold: sync.hold, reset() {} }) }));
// 朗读不归这里管（见 speech.*.test.ts 和 wiring.test.ts）；它的 zustand 用的是真 React，在这个运行时上跑不起来
const speech = vi.hoisted(() => ({ problem: null as string | null }));
vi.mock("./SpeakButton", () => ({ SpeakButton: () => null, SpeakProblem: () => null, useSpeakProblemId: () => speech.problem }));
/** 没有 DOM：窗口只记住谁在听，选区由用例给 */
const page = vi.hoisted(() => ({ heard: [] as Array<{ type: string; fn: (event: object) => void }>, selection: null as object | null }));
const fire = (type: string, event: object = {}) => page.heard.filter((item) => item.type === type).forEach((item) => item.fn(event));
const target = {
  addEventListener: (type: string, fn: (event: object) => void) => void page.heard.push({ type, fn }),
  removeEventListener: (type: string, fn: unknown) => void (page.heard = page.heard.filter((item) => item.type !== type || item.fn !== fn)),
};
const near = vi.fn();
vi.stubGlobal("window", {
  innerWidth: 960,
  innerHeight: 900,
  ...target,
  getSelection: () => page.selection,
});
vi.stubGlobal("document", { ...target, caretRangeFromPoint: near });
vi.stubGlobal("Node", { ELEMENT_NODE: 1, DOCUMENT_POSITION_FOLLOWING: 4 });

import { useLookup } from "../../lib/store";
import { LongTextView, Pane, Prose } from "./LongTextView";
import { SpeakButton, SpeakProblem } from "./SpeakButton";
import { StudyPanel } from "./StudyPanel";

type Props = { children?: ReactNode; [key: string]: unknown };
/** 摊平元素树；`expand` 时把没有 hooks 的小组件也展开 */
function walk(node: ReactNode, expand = false): Array<ReactElement<Props>> {
  if (Array.isArray(node)) return node.flatMap((item) => walk(item, expand));
  if (!isValidElement(node)) return [];
  const element = node as ReactElement<Props>;
  const inside =
    expand && typeof element.type === "function"
      ? (element.type as (props: Props) => ReactNode)(element.props)
      : element.props.children;
  return [element, ...walk(inside, expand)];
}

const en = { code: "en", name: "英文", native: "English" };
const zh = { code: "zh", name: "中文", native: "中文" };
let known = true;
let arrived = true;
let translation = "译文";
let source = "";
let confident = true;
let busy = false;
let round = 0;
let tree: ReactNode;

const paint = () => {
  do {
    rt.idx = 0;
    rt.dirty = false;
    const languages: LanguagePair | null = arrived ? { source: known ? en : null, source_confident: confident, target: zh } : null;
    const props = { source, languages, text: translation, busy, truncated: false, incomplete: null, error: null, autoTarget: true };
    tree = LongTextView({ ...props, onStop() {}, onRetry() {}, onBack() {} });
    for (const run of rt.effects.splice(0)) run();
  } while (rt.dirty);
};
/** 等在路上的都回来；没人通知就不重画 */
const refresh = async () => {
  await new Promise((resolve) => setTimeout(resolve, 0));
  if (rt.dirty) paint();
};
const open = async () => {
  useLookup.setState({ longSource: source, longText: "译文" });
  paint();
  await refresh();
};
const panel = () => walk(tree).find((element) => element.type === StudyPanel);
const press = async (label: string) => {
  const button = walk(panel(), true).find((item) => item.type === "button" && [item.props.children].flat().includes(label));
  (button?.props.onClick as () => void)();
  if (rt.dirty) paint(); // 点完先画一次（「正在重新检查」），回来了再画一次
  await refresh();
};

const issues = [{ fragment: "He go", replacement: "He goes", category: "agreement", explanation: "单三。" }];
const notes = (over: Partial<StudyNotes> = {}): StudyNotes => ({
  english: true, disputed: false, issues, vocab: [], dropped: 0, droppedIssues: 0, capped: false, truncated: false, ...over,
});

beforeEach(() => {
  round += 1;
  source = `He go home ${round}.`;
  confident = true;
  busy = false;
  known = true;
  arrived = true;
  translation = "译文";
  speech.problem = null;
  Object.assign(page, { heard: [], selection: null });
  Object.assign(rt, { cells: [], effects: [], dirty: false });
  lib.fetchStudyNotes.mockReset();
});

it("笔记回来了：面板自己重画，原文画上波浪线，译文不画", async () => {
  lib.fetchStudyNotes.mockResolvedValue(notes());
  await open();
  expect(panel()?.props.study).toEqual({ status: "done", notes: notes() });
  expect(walk(tree).filter((element) => element.type === Prose).map((element) => element.props.issues)).toEqual([issues, undefined]);
});

it("收起、展开、重试三个按钮都接上了；重试没成，笔记还在", async () => {
  lib.fetchStudyNotes.mockResolvedValueOnce(notes()).mockRejectedValueOnce(new Error("断网"));
  await open();
  await press("收起");
  expect(panel()?.props.open).toBe(false);
  await press("展开");
  expect(panel()?.props.open).toBe(true);
  await press("重试");
  expect(lib.fetchStudyNotes).toHaveBeenCalledTimes(2);
  expect(panel()?.props.study).toEqual({ status: "done", notes: notes(), again: { message: "断网", failed: true } });
});

it("重试时面板换了内容，高度会变：每变一次都把两栏的位置认下来，不让浏览器的回夹带动另一栏", async () => {
  lib.fetchStudyNotes.mockResolvedValueOnce(notes()).mockResolvedValueOnce(notes({ issues: [] }));
  await open();
  const panes = walk(tree).flatMap((element) => (element.props.scrollRef as { current: unknown } | undefined) ?? []);
  expect(panes).toHaveLength(2);
  for (const pane of panes) pane.current = {};
  const both = () => sync.hold.mock.calls.filter((args) => args.length === 2).length;
  const before = both();
  await press("重试"); // 「正在重新检查」、换上新的：各一次
  expect(panel()?.props.study).toMatchObject({ notes: { issues: [] } });
  expect(both() - before).toBe(2);
  await press("收起");
  expect(both() - before).toBe(3);
});

it("确认是英文的，正在重新翻译时点重试：模型说不是英文，面板也还在，说没检查", async () => {
  lib.fetchStudyNotes.mockImplementation(({ confirmed }) => Promise.resolve(notes({ english: false, disputed: confirmed === true, issues: [] })));
  await open();
  busy = true;
  paint();
  await press("重试");
  expect(lib.fetchStudyNotes).toHaveBeenCalledTimes(2);
  expect(panel()?.props.study).toMatchObject({ notes: { disputed: true } });
});

it("没生成时的重试也接上了", async () => {
  lib.fetchStudyNotes.mockRejectedValueOnce(new Error("断网")).mockResolvedValueOnce(notes());
  await open();
  expect(panel()?.props.study).toEqual({ status: "error", message: "断网" });
  await press("重试");
  expect(panel()?.props.study).toMatchObject({ status: "done" });
});

it("模型说不是英文：没把握的收起面板；Rust 确认是英文的留着，说没检查", async () => {
  lib.fetchStudyNotes.mockResolvedValue(notes({ english: false, issues: [] }));
  confident = false;
  await open();
  expect(panel()).toBeUndefined();

  source = `She go home ${round}.`;
  confident = true;
  lib.fetchStudyNotes.mockResolvedValue(notes({ english: false, disputed: true, issues: [] }));
  await open();
  expect(panel()?.props.study).toMatchObject({ notes: { disputed: true } });
});

describe("朗读", () => {
  const explainWord = vi.spyOn(api, "explainWord");
  /** 正文、浮层里的，加上两栏标题里的 */
  const speakers = () =>
    walk(tree)
      .flatMap((element) => [element, ...walk(element.type === Pane ? (element.props.action as ReactNode) : null)])
      .filter((element) => element.type === SpeakButton)
      .map((element) => element.props);
  const speaker = (label: string) => speakers().find((props) => props.label === label);
  const footers = () => walk(tree).filter((element) => element.type === Pane).map((element) => walk(element.props.footer as ReactNode));

  type Place = "source" | "target" | "notes" | "title";
  /** 一个文字节点；`place` 说它在哪一块 */
  const at = (place: Place, text: string) => ({
    nodeType: 3,
    place,
    textContent: text,
    parentElement: { nodeType: 1, closest: (what: string) => (what === "[data-notes]" && place === "notes" ? { contains: () => true } : null) },
  });
  /** 在 `press`（缺省是正文）按下，选中 `text`，松手。`stray` 改选区的样子 */
  const drag = async (place: Place, text: string, { button = false, detail = 1, ...stray }: Record<string, unknown> = {}) => {
    for (const [index, ref] of walk(tree).flatMap((element) => (element.props.scrollRef as { current: unknown } | undefined) ?? []).entries()) {
      const side = ["source", "target"][index];
      const contains = (node: { place?: string }) => node.place === side;
      const getBoundingClientRect = () => ({ left: 100, right: 400, top: 200, bottom: 600 });
      ref.current = { getBoundingClientRect, firstElementChild: { contains, getBoundingClientRect, body: side, childNodes: [1, 2, 3] } };
    }
    fire("mousedown", { target: { closest: (what: string) => (what === "button" && button ? {} : null) } });
    if (!stray.kept) {
      const node = at(place, text);
      const range = { startContainer: node, startOffset: 0, toString: () => text, getBoundingClientRect: () => ({ left: 1, bottom: 2 }) };
      page.selection = { anchorNode: node, focusNode: node, anchorOffset: 5, focusOffset: 9, rangeCount: 1, getRangeAt: () => range, toString: () => text, ...stray };
      fire("selectionchange");
    }
    if (rt.dirty) paint();
    fire("mouseup", { clientX: 10, clientY: 20, detail });
    if (rt.dirty) paint();
    await refresh();
  };
  const popup = () => speaker("朗读选中的文字");

  beforeEach(() => {
    explainWord.mockReset().mockResolvedValue({ term: "go", pos: "v.", gloss: "去", note: "" });
    lib.fetchStudyNotes.mockResolvedValue(notes());
  });

  it("原文、译文各有一颗；还在翻译时原文就能听，认不出原文语种就不给", async () => {
    await open();
    expect(speaker("朗读原文")).toMatchObject({ text: source, lang: "en" });
    expect(speaker("朗读原文")?.disabled).toBeFalsy();
    expect(speaker("朗读译文")).toMatchObject({ text: "译文", lang: "zh", disabled: false });
    busy = true;
    paint();
    expect(speaker("朗读原文")?.disabled).toBeFalsy();
    expect(speaker("朗读译文")?.disabled).toBe(true);
    known = false;
    paint();
    expect(speaker("朗读原文")).toBeUndefined();
  });

  it("同一篇再译一遍，语言先清空：「朗读原文」一直在，正在读的不会断；换了一篇就等语言到了再给", async () => {
    await open();
    arrived = false;
    busy = true;
    translation = "";
    paint();
    expect(speaker("朗读原文")).toMatchObject({ text: source, lang: "en" });
    source = `Another text ${round}.`;
    paint();
    expect(speaker("朗读原文")).toBeUndefined();
  });

  it("没把握的原文，模型说不是英文：不再当英文念，选中的也不给读，意思照查；没说之前、确认是英文的，照旧", async () => {
    confident = false;
    let answer: (value: StudyNotes) => void = () => {};
    lib.fetchStudyNotes.mockReturnValue(new Promise((resolve) => (answer = resolve)));
    await open();
    expect(speaker("朗读原文")).toMatchObject({ lang: "en" });
    answer(notes({ english: false, issues: [] }));
    await refresh();
    expect(speaker("朗读原文")).toBeUndefined();
    await drag("source", "anniversaire");
    expect(explainWord).toHaveBeenCalledTimes(1);
    expect(popup()).toBeUndefined();
    await drag("target", "译文");
    expect(popup()).toMatchObject({ lang: "zh" });

    source = `She go home ${round}.`;
    confident = true;
    lib.fetchStudyNotes.mockResolvedValue(notes({ english: false, disputed: true, issues: [] }));
    await open();
    expect(speaker("朗读原文")).toMatchObject({ lang: "en" });
  });

  it("只选中标点、表情：什么都不弹，也不查", async () => {
    await open();
    for (const text of ["…", "😀"]) await drag("source", text);
    expect(popup()).toBeUndefined();
    expect(explainWord).not.toHaveBeenCalled();
  });

  it("拖到一半语言才到：松手照样弹出来", async () => {
    arrived = false;
    await open();
    await drag("source", "home"); // 先让两栏的容器就位
    fire("mousedown", { target: {} });
    const node = at("source", "go");
    const range = { startContainer: node, startOffset: 0, toString: () => "go", getBoundingClientRect: () => ({ left: 1, bottom: 2 }) };
    page.selection = { anchorNode: node, focusNode: node, anchorOffset: 0, focusOffset: 2, rangeCount: 1, getRangeAt: () => range, toString: () => "go" };
    fire("selectionchange");
    arrived = true;
    paint();
    fire("mouseup", { clientX: 1, clientY: 1, detail: 1 });
    paint();
    expect(popup()).toMatchObject({ text: "go", lang: "en" });
  });

  it("选中一个词：照旧查意思，浮层里多一颗朗读；查到以后还是同一颗，读的是选中的那几个字", async () => {
    await open();
    explainWord.mockReturnValue(new Promise(() => {}));
    await drag("source", "go");
    expect(explainWord).toHaveBeenCalledExactlyOnceWith("go", "go");
    const before = popup();
    expect(before).toMatchObject({ text: "go", lang: "en" });
    explainWord.mockResolvedValue({ term: "go home", pos: "phr.", gloss: "回家", note: "" });
    await drag("source", "home");
    expect(popup()).toMatchObject({ text: "home", speakId: before?.speakId });
  });

  it("选中一整段：不查词、不发请求，只给朗读；60 个字符以内的句子两样都有", async () => {
    await open();
    await drag("target", "很".repeat(61));
    expect(explainWord).not.toHaveBeenCalled();
    expect(popup()).toMatchObject({ text: "很".repeat(61), lang: "zh" });
    await drag("target", "很".repeat(60));
    expect(explainWord).toHaveBeenCalledTimes(1);
  });

  it("译文里夹的英文词用英文念；学习笔记里选中的只给朗读，不查词", async () => {
    await open();
    await drag("target", "SENSE");
    expect(popup()).toMatchObject({ lang: "en" });
    await drag("target", "2026"); // 数字按那一栏的语言念
    expect(popup()).toMatchObject({ lang: "zh" });
    await drag("source", "2026");
    expect(popup()).toMatchObject({ lang: "en" });
    explainWord.mockClear();
    await drag("notes", "put off");
    expect(popup()).toMatchObject({ text: "put off", lang: "en" });
    expect(explainWord).not.toHaveBeenCalled();
  });

  it("拖到一栏外面松手：收回到这一栏里离松手处最近的字；那里没有字、或者连点三下选整段，就到这一栏的头或尾", async () => {
    await open();
    for (const [place, following, end, found, detail] of [
      ["source", 4, 3, true, 1],
      ["source", 4, 3, false, 1],
      ["source", 4, 3, true, 3],
      ["target", 2, 0, false, 1],
    ] as const) {
      const spot = { place: found ? place : "elsewhere" };
      near.mockReset().mockReturnValue({ startContainer: spot, startOffset: 9 });
      let whole = "He go home 译文 朗读 复制译文 他回家";
      const setBaseAndExtent = vi.fn(() => void (whole = "He go home"));
      const anchorNode = { ...at(place, "x"), compareDocumentPosition: () => following };
      await drag(place, "x", { focusNode: { place: "elsewhere" }, setBaseAndExtent, toString: () => whole, anchorNode, detail });
      const byMouse = detail === 1;
      expect(near.mock.calls).toEqual(byMouse ? [[101, 201]] : []); // 松手在 (10, 20)：挪进这一栏
      const to = found && byMouse ? [spot, 9] : [expect.objectContaining({ body: place }), end];
      expect(setBaseAndExtent).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ place }), 5, ...to);
      expect(popup()).toMatchObject({ text: "He go home" });
    }
  });

  it("不是划选的不弹：从按钮开始的、选中的是标题或栏里的报错、没选中东西", async () => {
    await open();
    await drag("source", "go", { button: true });
    await drag("title", "译文不完整：断网");
    await drag("source", "  ");
    expect(popup()).toBeUndefined();
    expect(explainWord).not.toHaveBeenCalled();
  });

  it("选区从按下到松手没变过（拖滚动条、点在选中的字上）不弹；又选了一遍同样的字要弹；松手只认一次", async () => {
    await open();
    await drag("source", "go");
    await drag("source", "go", { kept: true });
    expect(popup()).toBeUndefined(); // 按下时收起了，松手不会又弹出来
    fire("mousedown", { target: {} });
    fire("selectionchange");
    fire("mouseup", { clientX: 1, clientY: 1, detail: 1 });
    paint();
    expect(popup()).toMatchObject({ text: "go" });
    fire("mousedown", { target: { closest: () => ({}) } }); // 点别处的按钮：收起
    fire("mouseup", { clientX: 1, clientY: 1, detail: 1 });
    paint();
    expect(popup()).toBeUndefined();
    expect(explainWord).toHaveBeenCalledTimes(1);
  });

  it("换了一篇：浮层收起来，不再读上一篇的字，路上的释义也不要了", async () => {
    await open();
    let answer: (value: object) => void = () => {};
    explainWord.mockReturnValue(new Promise((resolve) => (answer = resolve as typeof answer)));
    await drag("source", "go");
    expect(popup()).toBeDefined();
    source = `A new text ${round}.`;
    busy = true;
    translation = "";
    paint();
    answer({ term: "go", pos: "v.", gloss: "去", note: "" });
    await refresh();
    paint();
    expect(popup()).toBeUndefined();
  });

  it("没认出语种的文字：能查意思，不给朗读；长的什么都不弹", async () => {
    known = false;
    await open();
    await drag("source", "বাংলা");
    expect(explainWord).toHaveBeenCalledTimes(1);
    expect(popup()).toBeUndefined();
    const written = () => walk(tree).flatMap((element) => element.props.children as ReactNode);
    expect(written().includes("去")).toBe(true); // toContain 会拿假的 Node 去做 instanceof
    await drag("source", "ব".repeat(61));
    expect(written().includes("去")).toBe(false);
    expect(written().some((item) => String(item).includes("61 个字符"))).toBe(false);
  });

  it("浮层开着，只用键盘改选了一段查不了也读不了的字：旧浮层收起来，路上的释义到了也不再冒出来", async () => {
    known = false;
    await open();
    let answer: (value: object) => void = () => {};
    explainWord.mockReturnValue(new Promise((resolve) => (answer = resolve as typeof answer)));
    await drag("source", "বাংলা");
    const written = () => walk(tree).flatMap((element) => element.props.children as ReactNode);
    expect(written().includes("查询中…")).toBe(true);
    page.selection = { ...page.selection, toString: () => "ব".repeat(61) };
    fire("keydown", { key: "D", metaKey: true, shiftKey: true, preventDefault() {} });
    answer({ term: "বাংলা", pos: "n.", gloss: "孟加拉语", note: "" });
    await refresh();
    if (rt.dirty) paint();
    expect(written().includes("查询中…")).toBe(false);
    expect(written().includes("孟加拉语")).toBe(false);
  });

  it("学习笔记里的重点词：点哪个读哪个，用英文", async () => {
    const vocab = ["put off", "deal"].map((term) => ({ term, pos: "v", meaning: "推迟", synonyms: [] }));
    lib.fetchStudyNotes.mockResolvedValue(notes({ vocab }));
    await open();
    const words = walk(panel(), true).filter((element) => element.type === SpeakButton);
    expect(words.map((element) => [element.props.text, element.props.lang])).toEqual([["put off", "en"], ["deal", "en"]]);
  });

  it("⌘⇧D：正文里的带上下文；笔记里的能查，但不把界面上的字当上下文交给模型", async () => {
    await open();
    const key = { key: "D", metaKey: true, shiftKey: true, preventDefault() {} };
    await drag("notes", "put off");
    fire("keydown", key);
    expect(explainWord).toHaveBeenLastCalledWith("put off", "");
    await drag("source", "go home");
    explainWord.mockClear();
    fire("keydown", key);
    await refresh();
    expect(explainWord).not.toHaveBeenCalled(); // 刚查过，直接用上次的
    expect(popup()).toMatchObject({ text: "go home" });
  });

  it("没读成的说明各在各的地方：原文的在左栏底部，浮层的在浮层里，其余的在右栏底部", async () => {
    await open();
    await drag("source", "go");
    const shown = () => {
      paint();
      const [left, right] = footers().map((items) => items.some((element) => element.type === SpeakProblem));
      return { left, right, popup: walk(tree).some((element) => element.type === SpeakProblem) }; // walk 不进 footer
    };
    expect(shown()).toEqual({ left: false, right: false, popup: false });
    speech.problem = speaker("朗读原文")?.speakId as string;
    expect(shown()).toEqual({ left: true, right: false, popup: false });
    speech.problem = popup()?.speakId as string;
    expect(shown()).toEqual({ left: false, right: false, popup: true });
    speech.problem = "笔记里的一个词";
    expect(shown()).toEqual({ left: false, right: true, popup: false });
  });
});
