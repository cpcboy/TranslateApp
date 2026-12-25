// 真的 LongTextView + 真的 useStudyNotes，跑在最小的 hooks 运行时上。和 useStudyNotes.runtime.test.tsx 的差别：
// 这里的 useSyncExternalStore 真的订阅，只有「通知了、而且快照真的变了」才重画——笔记回来了界面却不动，这里会红。
import { isValidElement, type ReactElement, type ReactNode } from "react";
import { beforeEach, expect, it, vi } from "vitest";
import type { LanguagePair } from "../../lib/ipc";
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
    if (!last?.every((dep, at) => Object.is(dep, deps[at]))) rt.effects.push(fn);
    state.deps = deps;
  };
  return {
    ...(await original<typeof import("react")>()),
    useState: (init: unknown) => {
      const state = cell(() => ({ value: typeof init === "function" ? init() : init }));
      const set = (next: unknown) => {
        state.value = next;
        rt.dirty = true;
      };
      return [state.value, set];
    },
    useRef: (value: unknown) => cell(() => ({ current: value })),
    useContext: () => 1,
    useId: () => "id",
    useMemo: (make: () => unknown) => make(),
    useCallback: (fn: unknown) => fn,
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
vi.mock("./SpeakButton", () => ({ SpeakButton: () => null, SpeakProblem: () => null, useSpeakProblem: () => null }));
vi.stubGlobal("window", { addEventListener() {}, removeEventListener() {} });

import { useLookup } from "../../lib/store";
import { LongTextView, Prose } from "./LongTextView";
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
let source = "";
let confident = true;
let busy = false;
let round = 0;
let tree: ReactNode;

const paint = () => {
  do {
    rt.idx = 0;
    rt.dirty = false;
    const languages: LanguagePair = { source: en, source_confident: confident, target: zh };
    const props = { source, languages, text: "译文", busy, truncated: false, incomplete: null, error: null, autoTarget: true };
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
