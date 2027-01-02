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
const page = vi.hoisted(() => ({
  heard: [] as Array<{ type: string; fn: (event: object) => void }>,
  selection: null as object | null,
  activeElement: null as object | null,
}));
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
vi.stubGlobal("document", {
  ...target,
  caretRangeFromPoint: near,
  get activeElement() {
    return page.activeElement;
  },
});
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
let sourceRev = 0;
let savedDraft: { rev: number; text: string; pending: boolean } | null = null;
let inPlacePending = false;
let routingPending = false;
let confident = true;
let busy = false;
let round = 0;
let tree: ReactNode;
const onTranslate = vi.fn();
const onDraftChange = vi.fn();
const onStop = vi.fn();
const onRetry = vi.fn();
const onBack = vi.fn();

const paint = () => {
  do {
    rt.idx = 0;
    rt.dirty = false;
    const languages: LanguagePair | null = arrived ? { source: known ? en : null, source_confident: confident, target: zh } : null;
    const props = {
      source,
      sourceRev,
      savedDraft,
      inPlacePending,
      routingPending,
      onDraftChange,
      languages,
      text: translation,
      busy,
      truncated: false,
      incomplete: null,
      error: null,
      autoTarget: true,
    };
    tree = LongTextView({ ...props, onStop, onRetry, onTranslate, onBack });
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
const sourceEditor = () => walk(tree).find((element) => element.type === "textarea" && element.props["data-source-editor"] !== undefined);
const issueMarks = () =>
  walk(tree)
    .filter((element) => element.props["data-issue-mark"] !== undefined)
    .map((element) => element.props.children);
const typeSource = (next: string) => {
  const area = sourceEditor();
  (area?.props.onChange as (event: { currentTarget: { value: string } }) => void)({ currentTarget: { value: next } });
  if (rt.dirty) paint();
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
  sourceRev = 0;
  savedDraft = null;
  inPlacePending = false;
  routingPending = false;
  confident = true;
  busy = false;
  known = true;
  arrived = true;
  translation = "译文";
  speech.problem = null;
  Object.assign(page, { heard: [], selection: null, activeElement: null });
  Object.assign(rt, { cells: [], effects: [], dirty: false });
  lib.fetchStudyNotes.mockReset();
  onTranslate.mockReset();
  onDraftChange.mockReset();
  onStop.mockReset();
  onRetry.mockReset();
  onBack.mockReset();
});

it("笔记回来了：面板自己重画，原文镜像层画上波浪线，译文不画", async () => {
  lib.fetchStudyNotes.mockResolvedValue(notes());
  await open();
  expect(panel()?.props.study).toEqual({ status: "done", notes: notes() });
  expect(issueMarks()).toEqual(["He go"]);
  expect(walk(tree).filter((element) => element.type === Prose).map((element) => element.props.issues)).toEqual([undefined]);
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
  /** 挂载两栏容器与原文 textarea 引用；`source` 走 textarea 选区，其余走 window.getSelection() */
  const attachRefs = (value = sourceEditor()?.props.value as string ?? source) => {
    for (const [index, ref] of walk(tree).flatMap((element) => (element.props.scrollRef as { current: unknown } | undefined) ?? []).entries()) {
      const side = ["source", "target"][index];
      const contains = (node: { place?: string }) => node.place === side;
      const getBoundingClientRect = () => ({ left: 100, right: 400, top: 200, bottom: 600 });
      ref.current = { scrollTop: 0, getBoundingClientRect, firstElementChild: { contains, getBoundingClientRect, body: side, childNodes: [1, 2, 3] } };
    }
    const areaEl = sourceEditor();
    const areaRef = areaEl?.props.ref as { current: Record<string, unknown> | null } | undefined;
    const area = (areaRef?.current ?? {
      value,
      selectionStart: 0,
      selectionEnd: 0,
      blur: vi.fn(),
      getBoundingClientRect: () => ({ left: 100, top: 200 }),
    }) as Record<string, unknown>;
    area.value = value;
    if (areaRef) areaRef.current = area;
    return area;
  };
  /** 在 `place` 按下，选中 `text`，松手。`stray` 改选区的样子 */
  const drag = async (place: Place, text: string, { button = false, detail = 1, ...stray }: Record<string, unknown> = {}) => {
    const area = attachRefs();
    if (place === "source") {
      const areaValue = String(area.value ?? "");
      const foundAt = areaValue.indexOf(text);
      const nextValue = foundAt >= 0 ? areaValue : text;
      const start = foundAt >= 0 ? foundAt : 0;
      const end = start + text.length;
      area.value = nextValue;
      if (!button) page.activeElement = area;
      fire("mousedown", { target: button ? { closest: () => ({}) } : area, button: 0 });
      if (!stray.kept) {
        area.selectionStart = start;
        area.selectionEnd = end;
        (sourceEditor()?.props.onSelect as (() => void) | undefined)?.();
      }
      if (rt.dirty) paint();
      fire("mouseup", { clientX: 10, clientY: 20, detail });
      if (rt.dirty) paint();
      await refresh();
      return;
    }
    page.activeElement = null;
    fire("mousedown", { target: { closest: (what: string) => (what === "button" && button ? {} : null) }, button: 0 });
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
    await drag("target", "译文"); // 先让两栏的容器就位
    fire("mousedown", { target: {}, button: 0 });
    const node = at("target", "译文");
    const range = { startContainer: node, startOffset: 0, toString: () => "译文", getBoundingClientRect: () => ({ left: 1, bottom: 2 }) };
    page.selection = { anchorNode: node, focusNode: node, anchorOffset: 0, focusOffset: 2, rangeCount: 1, getRangeAt: () => range, toString: () => "译文" };
    fire("selectionchange");
    arrived = true;
    paint();
    fire("mouseup", { clientX: 1, clientY: 1, detail: 1 });
    paint();
    expect(popup()).toMatchObject({ text: "译文", lang: "zh" });
  });

  it("选中一个词：照旧查意思，浮层里多一颗朗读；查到以后还是同一颗，读的是选中的那几个字", async () => {
    await open();
    explainWord.mockReturnValue(new Promise(() => {}));
    await drag("source", "go");
    expect(explainWord).toHaveBeenCalledExactlyOnceWith("go", source);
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
    for (const [following, end, found, detail] of [
      [4, 3, true, 1],
      [4, 3, false, 1],
      [4, 3, true, 3],
      [2, 0, false, 1],
    ] as const) {
      const spot = { place: found ? "target" : "elsewhere" };
      near.mockReset().mockReturnValue({ startContainer: spot, startOffset: 9 });
      let whole = "He go home 译文 朗读 复制译文 他回家";
      const setBaseAndExtent = vi.fn(() => void (whole = "译文"));
      const anchorNode = { ...at("target", "x"), compareDocumentPosition: () => following };
      await drag("target", "x", { focusNode: { place: "elsewhere" }, setBaseAndExtent, toString: () => whole, anchorNode, detail });
      const byMouse = detail === 1;
      expect(near.mock.calls).toEqual(byMouse ? [[101, 201]] : []); // 松手在 (10, 20)：挪进这一栏
      const to = found && byMouse ? [spot, 9] : [expect.objectContaining({ body: "target" }), end];
      expect(setBaseAndExtent).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ place: "target" }), 5, ...to);
      expect(popup()).toMatchObject({ text: "译文" });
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
    const area = attachRefs();
    fire("mousedown", { target: area, button: 0 });
    (sourceEditor()?.props.onSelect as (() => void) | undefined)?.();
    fire("mouseup", { clientX: 1, clientY: 1, detail: 1 });
    paint();
    expect(popup()).toMatchObject({ text: "go" });
    fire("mousedown", { target: { closest: () => ({}) }, button: 0 }); // 点别处的按钮：收起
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
    const area = attachRefs("ব".repeat(61));
    area.selectionStart = 0;
    area.selectionEnd = 61;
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

describe("原文实时编辑", () => {
  const explainWord = vi.spyOn(api, "explainWord");
  const actionButtons = (paneIndex: 0 | 1) => {
    const pane = walk(tree).filter((element) => element.type === Pane)[paneIndex];
    return walk(pane?.props.action as ReactNode, true).filter((element) => element.type === "button");
  };
  const buttonNamed = (paneIndex: 0 | 1, label: string) =>
    actionButtons(paneIndex).find((element) => {
      const text = [element.props.children].flat(Infinity).map((child) => (typeof child === "string" ? child : "")).join("");
      return text.includes(label) || element.props["aria-label"] === label || element.props.title === label;
    });

  beforeEach(() => {
    explainWord.mockReset().mockResolvedValue({ term: "go", pos: "v.", gloss: "去", note: "" });
    lib.fetchStudyNotes.mockResolvedValue(notes());
  });

  it("连续编辑 800ms 防抖合并成 1 次 onTranslate", async () => {
    await open();
    vi.useFakeTimers();
    try {
      typeSource("He goes");
      vi.advanceTimersByTime(500);
      typeSource("He goes home.");
      vi.advanceTimersByTime(799);
      expect(onTranslate).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1);
      expect(onTranslate).toHaveBeenCalledExactlyOnceWith("He goes home.", 0, true);
    } finally {
      vi.useRealTimers();
    }
  });

  it("输入法组字期间不触发自动翻译，组字结束后 800ms 才触发", async () => {
    await open();
    vi.useFakeTimers();
    try {
      const area = sourceEditor();
      (area?.props.onCompositionStart as () => void)();
      typeSource("你好");
      vi.advanceTimersByTime(1500);
      expect(onTranslate).not.toHaveBeenCalled();
      (sourceEditor()?.props.onCompositionEnd as (event: { currentTarget: { value: string } }) => void)({
        currentTarget: { value: "你好世界" },
      });
      typeSource("你好世界");
      vi.advanceTimersByTime(799);
      expect(onTranslate).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1);
      expect(onTranslate).toHaveBeenCalledExactlyOnceWith("你好世界", 0, true);
    } finally {
      vi.useRealTimers();
    }
  });

  it("⌘Enter 与「翻译」按钮立即触发并取消挂起的防抖（不会重复发）", async () => {
    await open();
    vi.useFakeTimers();
    try {
      typeSource("He goes home now.");
      const preventDefault = vi.fn();
      (sourceEditor()?.props.onKeyDown as (event: object) => void)({
        key: "Enter",
        metaKey: true,
        ctrlKey: false,
        nativeEvent: { isComposing: false, keyCode: 13 },
        preventDefault,
      });
      expect(preventDefault).toHaveBeenCalledTimes(1);
      expect(onTranslate).toHaveBeenCalledExactlyOnceWith("He goes home now.", 0);
      vi.advanceTimersByTime(1000);
      expect(onTranslate).toHaveBeenCalledTimes(1);

      typeSource("She goes home now.");
      const btn = buttonNamed(0, "翻译");
      expect(btn).toBeDefined();
      (btn?.props.onClick as () => void)();
      expect(onTranslate).toHaveBeenLastCalledWith("She goes home now.", 0);
      expect(onTranslate).toHaveBeenCalledTimes(2);
      vi.advanceTimersByTime(1000);
      expect(onTranslate).toHaveBeenCalledTimes(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("打字或开始组字立刻收起划词浮层，并丢弃迟到的释义", async () => {
    await open();
    let answer: (value: object) => void = () => {};
    explainWord.mockReturnValue(new Promise((resolve) => (answer = resolve as typeof answer)));
    const areaRef = sourceEditor()?.props.ref as { current: Record<string, unknown> | null };
    const area = { value: source, selectionStart: 3, selectionEnd: 5, blur: vi.fn(), getBoundingClientRect: () => ({ left: 10, top: 20 }) };
    areaRef.current = area;
    fire("mousedown", { target: area, button: 0 });
    (sourceEditor()?.props.onSelect as () => void)();
    fire("mouseup", { clientX: 10, clientY: 20, detail: 1 });
    paint();
    expect(walk(tree).some((element) => element.props.children === "查询中…")).toBe(true);

    typeSource("She goes home.");
    answer({ term: "go", pos: "v.", gloss: "去", note: "" });
    await refresh();
    expect(walk(tree).some((element) => element.props.children === "查询中…")).toBe(false);
    expect(walk(tree).some((element) => element.props.children === "去")).toBe(false);

    // 选一个没缓存过的新词测 onCompositionStart 立即收起浮层
    area.selectionStart = 6;
    area.selectionEnd = 10; // "home"
    explainWord.mockReturnValue(new Promise(() => {}));
    fire("mousedown", { target: area, button: 0 });
    (sourceEditor()?.props.onSelect as () => void)();
    fire("mouseup", { clientX: 10, clientY: 20, detail: 1 });
    paint();
    expect(walk(tree).some((element) => element.props.children === "查询中…")).toBe(true);
    (sourceEditor()?.props.onCompositionStart as () => void)();
    if (rt.dirty) paint();
    expect(walk(tree).some((element) => element.props.children === "查询中…")).toBe(false);
  });

  it("清空草稿时不触发翻译、禁用复制与朗读、隐藏「翻译」按钮；非空草稿的复制与朗读用实时内容", async () => {
    await open();
    typeSource("   ");
    expect(buttonNamed(0, "翻译")).toBeUndefined();
    expect(buttonNamed(0, "复制原文")?.props.disabled).toBe(true);
    const speak = walk(walk(tree).filter((element) => element.type === Pane)[0]?.props.action as ReactNode).find(
      (element) => element.type === SpeakButton,
    );
    expect(speak?.props.disabled).toBe(true);

    typeSource("Updated text here.");
    const speakNow = walk(walk(tree).filter((element) => element.type === Pane)[0]?.props.action as ReactNode).find(
      (element) => element.type === SpeakButton,
    );
    expect(speakNow?.props.text).toBe("Updated text here.");
    expect(speakNow?.props.disabled).toBe(false);
    expect(buttonNamed(0, "复制原文")?.props.disabled).toBe(false);
  });

  it("Esc 分层：浮层开着先关浮层不失焦；否则编辑器聚焦时先 blur 并拦住冒泡", async () => {
    await open();
    const areaRef = sourceEditor()?.props.ref as { current: Record<string, unknown> | null };
    const blur = vi.fn();
    const area = { value: source, selectionStart: 3, selectionEnd: 5, blur, getBoundingClientRect: () => ({ left: 10, top: 20 }) };
    areaRef.current = area;
    page.activeElement = area;

    // 先打开浮层
    fire("mousedown", { target: area, button: 0 });
    (sourceEditor()?.props.onSelect as () => void)();
    fire("mouseup", { clientX: 10, clientY: 20, detail: 1 });
    paint();
    const stop1 = vi.fn();
    fire("keydown", { key: "Escape", isComposing: false, keyCode: 27, preventDefault: vi.fn(), stopImmediatePropagation: stop1 });
    paint();
    expect(stop1).toHaveBeenCalledTimes(1);
    expect(blur).not.toHaveBeenCalled();

    // 浮层关了再按 Esc：失焦编辑器并拦住冒泡
    const stop2 = vi.fn();
    fire("keydown", { key: "Escape", isComposing: false, keyCode: 27, preventDefault: vi.fn(), stopImmediatePropagation: stop2 });
    expect(stop2).toHaveBeenCalledTimes(1);
    expect(blur).toHaveBeenCalledTimes(1);
  });

  it("外部 sourceRev 递增时覆盖草稿并重置左栏滚动；原地编辑回显保留滚动且不冲掉后续输入", async () => {
    await open();
    const [leftRef] = walk(tree).flatMap((element) => (element.props.scrollRef as { current: unknown } | undefined) ?? []);
    leftRef.current = { scrollTop: 240 };

    // 原地编辑并提交
    typeSource("Edited once");
    (buttonNamed(0, "翻译")?.props.onClick as () => void)();
    // 在回显回来之前用户又敲了新字
    typeSource("Edited twice");
    // 回显 "Edited once" 到达
    source = "Edited once";
    busy = true;
    translation = "";
    paint();
    expect(sourceEditor()?.props.value).toBe("Edited twice");
    expect((leftRef.current as { scrollTop: number }).scrollTop).toBe(240);

    // 外部换篇：sourceRev 递增
    sourceRev = 1;
    source = "Brand new article.";
    busy = true;
    translation = "";
    paint();
    expect(sourceEditor()?.props.value).toBe("Brand new article.");
    expect((leftRef.current as { scrollTop: number }).scrollTop).toBe(0);
  });

  it("点「停止」或卸载组件时会清掉挂起的防抖定时器", async () => {
    await open();
    vi.useFakeTimers();
    try {
      busy = true;
      paint();
      typeSource("Pending draft while busy");
      (buttonNamed(1, "停止")?.props.onClick as () => void)();
      expect(onStop).toHaveBeenCalledTimes(1);
      vi.advanceTimersByTime(1000);
      expect(onTranslate).not.toHaveBeenCalled();

      typeSource("Pending draft before unmount");
      // 模拟卸载：执行所有 cleanup
      for (const cell of rt.cells) {
        if (typeof cell.off === "function") (cell.off as () => void)();
      }
      vi.advanceTimersByTime(1000);
      expect(onTranslate).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("P1-3：原地提交回显到达时，仅多出尾随空格不重复翻译；撤回成旧原文（A→B→A）则补挂防抖自动对齐", async () => {
    await open();
    vi.useFakeTimers();
    try {
      // A → B → 提交 B → 输入 "B " → 回显 B 到达：不得再发一次 B
      const initial = source;
      typeSource("Hello back.");
      (buttonNamed(0, "翻译")?.props.onClick as () => void)();
      expect(onTranslate).toHaveBeenCalledTimes(1);
      expect(onTranslate).toHaveBeenLastCalledWith("Hello back.", 0);
      typeSource("Hello back. ");
      source = "Hello back.";
      busy = true;
      translation = "";
      paint();
      vi.advanceTimersByTime(1000);
      expect(onTranslate).toHaveBeenCalledTimes(1);

      // A → B → 提交 B → 撤回成 A → 回显 B 到达：应自动补挂防抖并重新翻译 A
      typeSource("Alpha again.");
      (buttonNamed(0, "翻译")?.props.onClick as () => void)();
      expect(onTranslate).toHaveBeenCalledTimes(2);
      expect(onTranslate).toHaveBeenLastCalledWith("Alpha again.", 0);
      typeSource(source); // 撤回成上一版 source ("Hello back.")
      source = "Alpha again.";
      busy = true;
      translation = "";
      paint();
      vi.advanceTimersByTime(799);
      expect(onTranslate).toHaveBeenCalledTimes(2);
      vi.advanceTimersByTime(1);
      expect(onTranslate).toHaveBeenCalledTimes(3);
      expect(onTranslate).toHaveBeenLastCalledWith("Hello back.", 0, true);
      expect(initial.length).toBeGreaterThan(0);
    } finally {
      vi.useRealTimers();
    }
  });

  it("P1-4：出错后清空原文再点「重试」，会先把原文恢复进编辑器再重翻", async () => {
    useLookup.setState({ longSource: source, longText: "" });
    const renderError = () => {
      rt.idx = 0;
      rt.dirty = false;
      tree = LongTextView({
        source,
        sourceRev,
        languages: { source: en, source_confident: true, target: zh },
        text: "",
        busy: false,
        truncated: false,
        incomplete: null,
        error: "网络超时",
        autoTarget: true,
        onStop,
        onRetry,
        onTranslate,
        onBack,
      });
      for (const run of rt.effects.splice(0)) run();
    };
    renderError();
    typeSource("");
    renderError();
    const retryBtn = walk(tree, true).find(
      (element) => element.type === "button" && [element.props.children].flat().includes("重试"),
    );
    expect(retryBtn).toBeDefined();
    (retryBtn?.props.onClick as () => void)();
    renderError();
    expect(onTranslate).toHaveBeenCalledExactlyOnceWith(source, 0);
    expect(sourceEditor()?.props.value).toBe(source);
  });

  it("P1-6：划词查义还没回来就打字取消，迟到的结果不再记入 30 天排行榜", async () => {
    const recordSpy = vi.spyOn(api, "recordGlossStudy").mockResolvedValue(true);
    try {
      await open();
      let answer: (value: object) => void = () => {};
      explainWord.mockReturnValue(new Promise((resolve) => (answer = resolve as typeof answer)));
      const areaRef = sourceEditor()?.props.ref as { current: Record<string, unknown> | null };
      const area = { value: source, selectionStart: 3, selectionEnd: 5, blur: vi.fn(), getBoundingClientRect: () => ({ left: 10, top: 20 }) };
      areaRef.current = area;
      fire("mousedown", { target: area, button: 0 });
      (sourceEditor()?.props.onSelect as () => void)();
      fire("mouseup", { clientX: 10, clientY: 20, detail: 1 });
      paint();

      typeSource("She goes home.");
      answer({ term: "go", pos: "v.", gloss: "去", note: "" });
      await refresh();
      expect(recordSpy).not.toHaveBeenCalled();

      // fresh 开始新翻译收起浮层时，同样必须递增 glossSeq 拦掉迟到的 recordGlossStudy
      let answer2: (value: object) => void = () => {};
      explainWord.mockReturnValue(new Promise((resolve) => (answer2 = resolve as typeof answer2)));
      area.value = "She goes home.";
      area.selectionStart = 4;
      area.selectionEnd = 8; // "goes"
      fire("mousedown", { target: area, button: 0 });
      (sourceEditor()?.props.onSelect as () => void)();
      fire("mouseup", { clientX: 10, clientY: 20, detail: 1 });
      paint();
      busy = true;
      translation = "";
      paint();
      answer2({ term: "goes", pos: "v.", gloss: "去", note: "" });
      await refresh();
      expect(recordSpy).not.toHaveBeenCalled();

      // P2-05：重新选刚才被收起但已进缓存的词，0 次新请求、恰好计入 1 次排行；第三次不再重复计
      explainWord.mockClear();
      area.value = source;
      area.selectionStart = 3;
      area.selectionEnd = 5; // "go"
      fire("mousedown", { target: area, button: 0 });
      (sourceEditor()?.props.onSelect as () => void)();
      fire("mouseup", { clientX: 10, clientY: 20, detail: 1 });
      paint();
      expect(explainWord).not.toHaveBeenCalled();
      expect(recordSpy).toHaveBeenCalledTimes(1);
      fire("mousedown", { target: area, button: 0 });
      (sourceEditor()?.props.onSelect as () => void)();
      fire("mouseup", { clientX: 10, clientY: 20, detail: 1 });
      paint();
      expect(recordSpy).toHaveBeenCalledTimes(1);

      // P2-05：卸载时递增 glossSeq，迟到释义不得写入排行
      let answer3: (value: object) => void = () => {};
      explainWord.mockReturnValue(new Promise((resolve) => (answer3 = resolve as typeof answer3)));
      area.value = "Try another word.";
      area.selectionStart = 4;
      area.selectionEnd = 11; // "another"
      fire("mousedown", { target: area, button: 0 });
      (sourceEditor()?.props.onSelect as () => void)();
      fire("mouseup", { clientX: 10, clientY: 20, detail: 1 });
      paint();
      for (const cell of rt.cells) {
        if (typeof cell.off === "function") (cell.off as () => void)();
      }
      answer3({ term: "another", pos: "det.", gloss: "另一个", note: "" });
      await refresh();
      expect(recordSpy).toHaveBeenCalledTimes(1);
    } finally {
      recordSpy.mockRestore();
    }
  });

  it("P1-02：切走再切回恢复未发送草稿与防抖；清空/停止后的草稿恢复但不自动重翻", async () => {
    await open();
    vi.useFakeTimers();
    try {
      typeSource("Restored pending edit.");
      expect(onDraftChange).toHaveBeenLastCalledWith({ rev: 0, text: "Restored pending edit.", pending: true });

      // 模拟切走标签页（先跑 unmount cleanup）并重新挂载：pending=true 时恢复并补发 1 次
      const unmount = () => {
        for (const cell of rt.cells) {
          if (typeof cell.off === "function") (cell.off as () => void)();
        }
        Object.assign(rt, { cells: [], effects: [], dirty: false });
      };
      unmount();
      savedDraft = { rev: 0, text: "Restored pending edit.", pending: true };
      paint();
      expect(sourceEditor()?.props.value).toBe("Restored pending edit.");
      vi.advanceTimersByTime(799);
      expect(onTranslate).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1);
      expect(onTranslate).toHaveBeenCalledExactlyOnceWith("Restored pending edit.", 0, true);

      // 模拟点「停止」后切走再切回：保留草稿但不自动发请求
      unmount();
      savedDraft = { rev: 0, text: "Stopped edit.", pending: false };
      paint();
      expect(sourceEditor()?.props.value).toBe("Stopped edit.");
      vi.advanceTimersByTime(1000);
      expect(onTranslate).toHaveBeenCalledTimes(1);

      // 模拟清空后切走再切回：保持空串且不发请求
      unmount();
      savedDraft = { rev: 0, text: "", pending: false };
      paint();
      expect(sourceEditor()?.props.value).toBe("");
      vi.advanceTimersByTime(1000);
      expect(onTranslate).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("输入法组字期间点「翻译」不发送，焦点不在原文编辑器时 ⌘⇧D 不重开旧选区", async () => {
    await open();
    typeSource("hanyi");
    (sourceEditor()?.props.onCompositionStart as () => void)();
    (buttonNamed(0, "翻译")?.props.onClick as () => void)();
    expect(onTranslate).not.toHaveBeenCalled();

    const areaRef = sourceEditor()?.props.ref as { current: Record<string, unknown> | null };
    areaRef.current = { value: source, selectionStart: 3, selectionEnd: 5, blur: vi.fn(), getBoundingClientRect: () => ({ left: 10, top: 20 }) };
    page.activeElement = { tagName: "TEXTAREA" }; // 模拟焦点在顶部输入框
    page.selection = null;
    explainWord.mockClear();
    fire("keydown", { key: "D", metaKey: true, shiftKey: true, preventDefault: vi.fn() });
    expect(explainWord).not.toHaveBeenCalled();
  });

  it("P1-C：切页重挂载后收到原地回显 B 不冲掉新草稿 B2；A→B 提交期间撤回 A 仍保持 pending 草稿并补发", async () => {
    await open();
    vi.useFakeTimers();
    try {
      const unmount = () => {
        for (const cell of rt.cells) {
          if (typeof cell.off === "function") (cell.off as () => void)();
        }
        Object.assign(rt, { cells: [], effects: [], dirty: false });
      };

      // Case 1: 重挂载带有 savedDraft=B2，此时回显 B 到达不得把 B2 冲回 B
      unmount();
      savedDraft = { rev: 0, text: "Draft B2.", pending: true };
      paint();
      source = "Submitted B.";
      busy = true;
      translation = "";
      paint();
      expect(sourceEditor()?.props.value).toBe("Draft B2.");
      vi.advanceTimersByTime(800);
      expect(onTranslate).toHaveBeenCalledExactlyOnceWith("Draft B2.", 0, true);

      // Case 2: A→B 提交后立刻撤回成 A，onDraftChange 必须仍保留 pending=true（不能清为 null）
      onDraftChange.mockClear();
      onTranslate.mockClear();
      typeSource("Edit B again.");
      (buttonNamed(0, "翻译")?.props.onClick as () => void)();
      onDraftChange.mockClear();
      typeSource(source); // 撤回成当前 source ("Submitted B.")，此时 localSubmitsRef 仍有 "Edit B again."
      expect(onDraftChange).toHaveBeenLastCalledWith({ rev: 0, text: source, pending: true });

      // 回显到达后补挂防抖并再次同步 store 草稿，切走再切回仍能自动重翻
      const prevSource = source;
      source = "Edit B again.";
      busy = true;
      translation = "";
      paint();
      expect(onDraftChange).toHaveBeenLastCalledWith({ rev: 0, text: prevSource, pending: true });
      vi.advanceTimersByTime(800);
      expect(onTranslate).toHaveBeenLastCalledWith(prevSource, 0, true);

      // Case 3 (Round 2 residual): A→B→A 撤回后切页返回时，source 仍为 A 且 savedDraft={rev:0,text:"A",pending:true}，
      // 挂载 effect 不得把 savedDraft 清成 null，随后迟到的 B 回显不得把草稿覆盖成 B，800ms 后重翻 A
      unmount();
      source = "Original A.";
      busy = true;
      translation = "";
      savedDraft = { rev: 0, text: "Original A.", pending: true };
      inPlacePending = false;
      onDraftChange.mockClear();
      onTranslate.mockClear();
      paint();
      expect(onDraftChange).not.toHaveBeenCalledWith(null);
      expect(sourceEditor()?.props.value).toBe("Original A.");
      source = "Late echo B.";
      paint();
      expect(sourceEditor()?.props.value).toBe("Original A.");
      vi.advanceTimersByTime(799);
      expect(onTranslate).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1);
      expect(onTranslate).toHaveBeenCalledExactlyOnceWith("Original A.", 0, true);

      // Case 4 (F1 return-first): 切回时 inPlacePending=true、savedDraft=B(pending:false)，
      // 返回后再把 B 改回旧原文 A：必须同步保留 pending=true 草稿，迟到 B 回显不得覆盖 A，800ms 后自动重翻 A
      unmount();
      source = "Original A.";
      busy = true;
      translation = "";
      savedDraft = { rev: 0, text: "Submitted B.", pending: false };
      inPlacePending = true;
      onDraftChange.mockClear();
      onTranslate.mockClear();
      paint();
      expect(sourceEditor()?.props.value).toBe("Submitted B.");
      typeSource("Original A.");
      expect(onDraftChange).toHaveBeenLastCalledWith({ rev: 0, text: "Original A.", pending: true });
      savedDraft = { rev: 0, text: "Original A.", pending: true };
      inPlacePending = false;
      source = "Submitted B.";
      paint();
      expect(sourceEditor()?.props.value).toBe("Original A.");
      vi.advanceTimersByTime(799);
      expect(onTranslate).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1);
      expect(onTranslate).toHaveBeenCalledExactlyOnceWith("Original A.", 0, true);
    } finally {
      vi.useRealTimers();
    }
  });

  it("F2：routingPending 暂停旧防抖但不改变 paused/pending；解除后恢复 pending 草稿，停止后不误发；显式提交仍可发出", async () => {
    await open();
    vi.useFakeTimers();
    try {
      typeSource("Pending edit B.");
      routingPending = true;
      paint();
      vi.advanceTimersByTime(1000);
      expect(onTranslate).not.toHaveBeenCalled();

      // 显式 ⌘Enter 在 routingPending 时仍立即发出（2 参数，无 auto）
      (buttonNamed(0, "翻译")?.props.onClick as () => void)();
      expect(onTranslate).toHaveBeenCalledExactlyOnceWith("Pending edit B.", 0);

      // 取消路由后（routingPending=false），未暂停的待翻译草稿恢复 800ms 防抖
      onTranslate.mockClear();
      typeSource("Pending edit C.");
      routingPending = true;
      paint();
      vi.advanceTimersByTime(1000);
      expect(onTranslate).not.toHaveBeenCalled();
      routingPending = false;
      paint();
      vi.advanceTimersByTime(799);
      expect(onTranslate).not.toHaveBeenCalled();
      vi.advanceTimersByTime(1);
      expect(onTranslate).toHaveBeenCalledExactlyOnceWith("Pending edit C.", 0, true);

      // 已点停止的草稿在 routingPending 解除后不自动重发
      onTranslate.mockClear();
      typeSource("Stopped edit D.");
      busy = true;
      paint();
      (buttonNamed(1, "停止")?.props.onClick as () => void)();
      routingPending = true;
      paint();
      routingPending = false;
      paint();
      vi.advanceTimersByTime(1000);
      expect(onTranslate).not.toHaveBeenCalled();

      // P2 #3: routingPending 期间显式提交 B（触发 dropRoute），随后 routingPending=false / inPlacePending=true，
      // 不得给已经提交的 B 再补挂一次 800ms 自动防抖
      onTranslate.mockClear();
      source = "Article A.";
      busy = true;
      savedDraft = null;
      inPlacePending = false;
      routingPending = false;
      paint();
      typeSource("Article B.");
      routingPending = true;
      paint();
      (buttonNamed(0, "翻译")?.props.onClick as () => void)();
      expect(onTranslate).toHaveBeenCalledExactlyOnceWith("Article B.", 0);
      routingPending = false;
      inPlacePending = true;
      savedDraft = { rev: 0, text: "Article B.", pending: false };
      paint();
      vi.advanceTimersByTime(1000);
      expect(onTranslate).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("IME 组字期间拦截所有触发入口（翻译按钮、报错重试、未完成重新翻译、未标记 ⌘Enter）", async () => {
    const renderNotice = (error: string | null, incomplete: string | null) => {
      rt.idx = 0;
      rt.dirty = false;
      tree = LongTextView({
        source,
        sourceRev,
        languages: { source: en, source_confident: true, target: zh },
        text: incomplete ? "半截" : "",
        busy: false,
        truncated: false,
        incomplete,
        error,
        autoTarget: true,
        onStop,
        onRetry,
        onTranslate,
        onBack,
      });
      for (const run of rt.effects.splice(0)) run();
    };
    vi.useFakeTimers();
    try {
      // 1) 报错「重试」与未标记 ⌘Enter + 「翻译」按钮
      renderNotice("网络超时", null);
      typeSource("hanyi");
      renderNotice("网络超时", null);
      (sourceEditor()?.props.onCompositionStart as () => void)();
      (buttonNamed(0, "翻译")?.props.onClick as () => void)();
      (sourceEditor()?.props.onKeyDown as (event: object) => void)({
        key: "Enter",
        metaKey: true,
        ctrlKey: false,
        nativeEvent: { isComposing: false, keyCode: 13 },
        preventDefault: vi.fn(),
      });
      const errorRetryBtn = walk(tree, true).find((el) => el.type === "button" && [el.props.children].flat().includes("重试"));
      expect(errorRetryBtn).toBeDefined();
      (errorRetryBtn?.props.onClick as () => void)();
      expect(onTranslate).not.toHaveBeenCalled();

      // 2) 未完成「重新翻译」
      renderNotice(null, "你点了停止");
      const retranslateBtn = walk(tree, true).find(
        (el) => el.type === "button" && [el.props.children].flat().includes("重新翻译"),
      );
      expect(retranslateBtn).toBeDefined();
      (retranslateBtn?.props.onClick as () => void)();
      expect(onTranslate).not.toHaveBeenCalled();

      (sourceEditor()?.props.onCompositionEnd as (event: { currentTarget: { value: string } }) => void)({
        currentTarget: { value: "含义" },
      });
      typeSource("含义");
      vi.advanceTimersByTime(800);
      expect(onTranslate).toHaveBeenCalledExactlyOnceWith("含义", 0, true);
    } finally {
      vi.useRealTimers();
    }
  });

  it("F3：并发划词（乱序与正序）展示文案、缓存重开文案与上报排行内容一致为 NEWER-SECOND（仅 1 条记录）", async () => {
    const recordSpy = vi.spyOn(api, "recordGlossStudy").mockResolvedValue(true);
    try {
      await open();
      const areaRef = sourceEditor()?.props.ref as { current: Record<string, unknown> | null };
      const area = { value: source, selectionStart: 3, selectionEnd: 5, blur: vi.fn(), getBoundingClientRect: () => ({ left: 10, top: 20 }) };
      areaRef.current = area;
      const selectRange = (start: number, end: number) => {
        area.selectionStart = start;
        area.selectionEnd = end;
        fire("mousedown", { target: area, button: 0 });
        (sourceEditor()?.props.onSelect as () => void)();
        fire("mouseup", { clientX: 10, clientY: 20, detail: 1 });
        paint();
      };
      const popupText = () =>
        walk(tree)
          .flatMap((el) => (Array.isArray(el.props.children) ? el.props.children : [el.props.children]))
          .filter((c): c is string => typeof c === "string")
          .join(" ");

      for (const reverse of [true, false]) {
        recordSpy.mockClear();
        const start = reverse ? 3 : 6;
        const end = reverse ? 5 : 10;
        let resolveFirst: (value: object) => void = () => {};
        let resolveSecond: (value: object) => void = () => {};
        explainWord
          .mockReturnValueOnce(new Promise((resolve) => (resolveFirst = resolve as typeof resolveFirst)))
          .mockReturnValueOnce(new Promise((resolve) => (resolveSecond = resolve as typeof resolveSecond)));

        selectRange(start, end); // req 1
        fire("keydown", { key: "Escape", isComposing: false, keyCode: 27, preventDefault: vi.fn(), stopImmediatePropagation: vi.fn() });
        paint();
        selectRange(start, end); // req 2

        if (reverse) {
          resolveSecond({ term: "go", pos: "v.", gloss: "NEWER-SECOND", note: "" });
          await refresh();
          resolveFirst({ term: "go", pos: "v.", gloss: "OLDER-FIRST", note: "" });
          await refresh();
        } else {
          resolveFirst({ term: "home", pos: "n.", gloss: "OLDER-FIRST", note: "" });
          await refresh();
          resolveSecond({ term: "home", pos: "n.", gloss: "NEWER-SECOND", note: "" });
          await refresh();
        }

        expect(popupText().includes("NEWER-SECOND"), popupText()).toBe(true);
        expect(recordSpy).toHaveBeenCalledTimes(1);
        expect(recordSpy.mock.calls[0][0].gloss).toBe("NEWER-SECOND");

        // 关闭并重开（命中缓存）
        fire("keydown", { key: "Escape", isComposing: false, keyCode: 27, preventDefault: vi.fn(), stopImmediatePropagation: vi.fn() });
        paint();
        selectRange(start, end);
        expect(popupText().includes("NEWER-SECOND"), popupText()).toBe(true);
        expect(popupText().includes("OLDER-FIRST"), popupText()).toBe(false);
        expect(recordSpy).toHaveBeenCalledTimes(1);
      }
    } finally {
      recordSpy.mockRestore();
    }
  });
});
