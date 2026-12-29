// 真的 SettingsView + 真的 ModelPicker，跑在最小 hooks 运行时上，覆盖全部 8 项评审整改与 5 项验收标准。
import { isValidElement, type ReactElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ProviderView } from "../../lib/ipc";
import type { UpdateController } from "../update/useUpdate";

type Cell = Record<string, unknown>;
const rt = vi.hoisted(() => ({
  cells: [] as Cell[],
  idx: 0,
  effects: [] as Array<() => void>,
  dirty: false,
}));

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
    useMemo: (make: () => unknown) => make(),
    useCallback: (fn: unknown, deps: unknown[]) => {
      const state = cell(() => ({}));
      const last = state.deps as unknown[] | undefined;
      if (!last?.every((dep, at) => Object.is(dep, deps[at]))) Object.assign(state, { fn, deps });
      return state.fn;
    },
    useEffect: effect,
    useId: () => cell(() => ({ id: `id${rt.idx}` })).id as string,
  };
});

const ipcMock = vi.hoisted(() => ({
  listProviders: vi.fn(),
  saveProvider: vi.fn(),
  setActiveProvider: vi.fn(),
  promptApiKey: vi.fn(),
  commitDraftApiKey: vi.fn(),
  confirmLegacyApiKey: vi.fn(),
  discardDraftApiKey: vi.fn(),
  clearApiKey: vi.fn(),
  fetchProviderModels: vi.fn(),
  testConnection: vi.fn(),
  hotkeyList: vi.fn(),
  setHotkey: vi.fn(),
  speechVoice: vi.fn(),
  setSpeechVoice: vi.fn(),
}));

const studyMock = vi.hoisted(() => ({ forgetStudyNotes: vi.fn() }));

vi.mock("../../lib/ipc", () => ({ api: ipcMock }));
vi.mock("../lookup/useStudyNotes", () => studyMock);
vi.mock("./VoiceCard", () => ({ VoiceCard: () => null }));
vi.mock("../update/UpdateCard", () => ({ UpdateCard: () => null }));

import { SettingsView } from "./SettingsView";

type El = ReactElement<Record<string, unknown>>;

function expand(node: ReactNode): ReactNode {
  if (Array.isArray(node)) return node.map(expand);
  if (!isValidElement(node)) return node;
  const el = node as El;
  if (typeof el.type === "function") {
    return expand((el.type as (props: Record<string, unknown>) => ReactNode)(el.props));
  }
  if (el.props.children !== undefined) {
    return { ...el, props: { ...el.props, children: expand(el.props.children as ReactNode) } };
  }
  return el;
}

function walk(node: ReactNode, fn: (el: El) => void): void {
  if (Array.isArray(node)) {
    node.forEach((child) => walk(child, fn));
    return;
  }
  if (!isValidElement(node)) return;
  const el = node as El;
  fn(el);
  if (el.props.children !== undefined) walk(el.props.children as ReactNode, fn);
}

function textOf(node: ReactNode): string {
  if (typeof node === "string" || typeof node === "number") return String(node);
  if (Array.isArray(node)) return node.map(textOf).join("");
  if (isValidElement(node)) return textOf((node as El).props.children as ReactNode);
  return "";
}

function findButton(tree: ReactNode, label: string): El | null {
  let found: El | null = null;
  walk(tree, (el) => {
    if (!found && el.type === "button" && textOf(el).includes(label)) found = el;
  });
  return found;
}

function findAll(tree: ReactNode, pred: (el: El) => boolean): El[] {
  const out: El[] = [];
  walk(tree, (el) => {
    if (pred(el)) out.push(el);
  });
  return out;
}

function deferred<T>() {
  let release!: (x: T) => void;
  let reject!: (err: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    release = res;
    reject = rej;
  });
  return { promise, release, reject };
}

const dummyUpdate = {} as UpdateController;

function makeProviders(over: Partial<Record<string, Partial<ProviderView>>> = {}): ProviderView[] {
  const base: ProviderView[] = [
    {
      id: "deepseek",
      label: "DeepSeek",
      base_url: "https://api.deepseek.com/v1",
      model: "deepseek-chat",
      requires_key: true,
      key_masked: "sk-****1111",
      key_base_url: "https://api.deepseek.com/v1",
      active: true,
    },
    {
      id: "kimi",
      label: "Kimi",
      base_url: "https://api.moonshot.cn/v1",
      model: "kimi-k3.2-flash",
      requires_key: true,
      key_masked: null,
      key_base_url: null,
      active: false,
    },
    {
      id: "ollama",
      label: "Ollama（本地）",
      base_url: "http://127.0.0.1:11434/v1",
      model: "qwen2.5:7b",
      requires_key: false,
      key_masked: null,
      key_base_url: null,
      active: false,
    },
  ];
  return base.map((item) => ({ ...item, ...(over[item.id] ?? {}) }));
}

function mountSettings() {
  rt.cells = [];
  rt.idx = 0;
  rt.effects = [];
  rt.dirty = false;
  let tree: ReactNode = null;
  const renderOnce = () => {
    rt.idx = 0;
    rt.effects = [];
    rt.dirty = false;
    tree = expand(<SettingsView onBack={() => {}} update={dummyUpdate} />);
    const pending = rt.effects.splice(0);
    for (const run of pending) run();
  };
  const settle = async () => {
    for (let i = 0; i < 10; i++) {
      await Promise.resolve();
      await Promise.resolve();
      if (rt.dirty) renderOnce();
    }
  };
  const unmount = () => {
    for (const cell of rt.cells) {
      if (typeof cell.off === "function") (cell.off as () => void)();
    }
    rt.cells = [];
    rt.idx = 0;
    rt.effects = [];
    rt.dirty = false;
  };
  renderOnce();
  return {
    get tree() {
      return tree;
    },
    renderOnce,
    settle,
    unmount,
  };
}

async function press(app: ReturnType<typeof mountSettings>, label: string) {
  const btn = findButton(app.tree, label);
  if (!btn) throw new Error(`missing button: ${label}`);
  if (!btn.props.disabled) (btn.props.onClick as () => void)();
  await app.settle();
}

describe("SettingsView 运行时：原生 Key 弹窗、地址绑定、账号隔离与评审回归用例", () => {
  beforeEach(() => {
    rt.cells = [];
    rt.idx = 0;
    rt.effects = [];
    rt.dirty = false;
    vi.clearAllMocks();
    (globalThis as Record<string, unknown>).window = {
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    };
    ipcMock.hotkeyList.mockResolvedValue([]);
    ipcMock.saveProvider.mockResolvedValue(undefined);
    ipcMock.setActiveProvider.mockResolvedValue(undefined);
    ipcMock.discardDraftApiKey.mockResolvedValue(undefined);
  });

  it("P1-1：Kimi 切换区域（.cn → .ai）绝不向未确认区域静默转发旧 Key", async () => {
    ipcMock.listProviders.mockResolvedValue(
      makeProviders({
        deepseek: { active: false },
        kimi: {
          active: true,
          key_masked: "sk-****cn11",
          key_base_url: "https://api.moonshot.cn/v1",
        },
      }),
    );
    ipcMock.fetchProviderModels.mockResolvedValue({
      models: ["kimi-k3.2-flash", "kimi-k3.1-pro"],
      latency_ms: 40,
    });

    const app = mountSettings();
    await app.settle();
    expect(ipcMock.fetchProviderModels).toHaveBeenCalledTimes(1);
    expect(ipcMock.fetchProviderModels).toHaveBeenLastCalledWith("kimi", {
      baseUrl: "https://api.moonshot.cn/v1",
      draftId: null,
    });

    // 点国际站：因为已存 Key 只绑定 .cn，必须零自动请求并明确提示当前地址未绑定
    await press(app, "国际站 (.ai)");
    expect(ipcMock.fetchProviderModels).toHaveBeenCalledTimes(1);
    expect(textOf(app.tree)).toContain("当前地址未绑定");
  });

  it("P1-2A：首次仅用临时 Key 选模型点「设为当前」时，弹出明确确认而非静默激活后首查报 no_key", async () => {
    let providers = makeProviders();
    ipcMock.listProviders.mockImplementation(async () => providers);
    ipcMock.fetchProviderModels.mockImplementation(async (id: string, form?: { draftId?: string | null }) => {
      if (id === "deepseek") return { models: ["deepseek-chat"], latency_ms: 20 };
      if (id === "kimi" && form?.draftId === "draft-first") {
        return { models: ["kimi-k3", "kimi-k3.1-pro", "kimi-k3.2-flash"], latency_ms: 35 };
      }
      return { models: [], latency_ms: 10 };
    });
    ipcMock.promptApiKey.mockResolvedValue({
      action: "draft",
      draft_id: "draft-first",
      mask: "sk-****9999",
      base_url: "https://api.moonshot.cn/v1",
    });
    ipcMock.commitDraftApiKey.mockImplementation(async (id: string, baseUrl: string) => {
      providers = providers.map((p) =>
        p.id === id ? { ...p, base_url: baseUrl, key_base_url: baseUrl, key_masked: "sk-****9999" } : p,
      );
      return { mask: "sk-****9999", base_url: baseUrl };
    });
    ipcMock.saveProvider.mockImplementation(async (id: string, baseUrl: string, model: string) => {
      providers = providers.map((p) => (p.id === id ? { ...p, base_url: baseUrl, model } : p));
    });
    ipcMock.setActiveProvider.mockImplementation(async (id: string) => {
      providers = providers.map((p) => ({ ...p, active: p.id === id }));
    });

    const app = mountSettings();
    await app.settle();
    await press(app, "Kimi");

    // 没填 Key 时点「设为当前」必须被拒绝，不能调用 setActiveProvider
    await press(app, "设为当前");
    expect(ipcMock.setActiveProvider).not.toHaveBeenCalled();
    expect(textOf(app.tree)).toContain("当前地址尚未保存 API Key");

    // 用临时 Key 拉模型并改选 kimi-k3.1-pro
    await press(app, "临时测试 Key");
    expect(textOf(app.tree)).toContain("临时 Key 预览 · 共 3 个可用");
    const proOpt = findAll(app.tree, (e) => e.props.role === "option").find((e) => textOf(e) === "kimi-k3.1-pro")!;
    (proOpt.props.onClick as () => void)();
    await app.settle();

    // 点「设为当前」弹出显式确认，未确认前既不落盘也不激活
    await press(app, "设为当前");
    expect(ipcMock.commitDraftApiKey).not.toHaveBeenCalled();
    expect(ipcMock.setActiveProvider).not.toHaveBeenCalled();
    expect(findButton(app.tree, "保存临时 Key 并设为当前")).not.toBeNull();
    // 没有已保存 Key 时不应出现「用已保存 Key 切换」按钮
    expect(findButton(app.tree, "放弃临时 Key，用已保存 Key 切换")).toBeNull();

    // 显式确认「保存临时 Key 并设为当前」：先 commitDraft -> saveProvider -> setActiveProvider
    await press(app, "保存临时 Key 并设为当前");
    expect(ipcMock.commitDraftApiKey).toHaveBeenCalledWith("kimi", "https://api.moonshot.cn/v1", "draft-first");
    expect(ipcMock.saveProvider).toHaveBeenCalledWith("kimi", "https://api.moonshot.cn/v1", "kimi-k3.1-pro");
    expect(ipcMock.setActiveProvider).toHaveBeenCalledWith("kimi");
    expect(studyMock.forgetStudyNotes).toHaveBeenCalledTimes(1);
  });

  it("P1-2B（评审回归用例 3）：放弃临时账号（切 tab）必须同时丢弃其专属模型目录，不泄漏给已保存账号", async () => {
    ipcMock.listProviders.mockResolvedValue(
      makeProviders({
        deepseek: { active: false },
        kimi: { active: true, key_masked: "sk-****1111", key_base_url: "https://api.moonshot.cn/v1" },
      }),
    );
    ipcMock.fetchProviderModels.mockImplementation(async (_id: string, form?: { draftId?: string | null }) => ({
      models: [form?.draftId ? "temporary-only" : "saved-only"],
      latency_ms: 10,
    }));
    ipcMock.promptApiKey.mockResolvedValue({
      action: "draft",
      draft_id: "draft-temp",
      mask: "sk-****temp",
      base_url: "https://api.moonshot.cn/v1",
    });

    const app = mountSettings();
    await app.settle();
    await press(app, "临时测试 Key");
    expect(textOf(app.tree)).toContain("temporary-only");

    // 切走再切回：临时 Key 丢弃，临时目录不得留存
    await press(app, "DeepSeek");
    expect(ipcMock.discardDraftApiKey).toHaveBeenCalledWith("draft-temp");
    await press(app, "Kimi");
    if (findButton(app.tree, "选择模型")) await press(app, "选择模型");
    const ids = findAll(app.tree, (e) => e.props.role === "option").map((e) => textOf(e));
    expect(ids).not.toContain("temporary-only");
    expect(ids).toContain("saved-only");
  });

  it("P1-2C：覆盖 3 条临时专属模型残留路径（active 点保存配置、inactive 放弃临时 Key 切换、点放弃临时 Key 按钮）", async () => {
    // 路径 1：已激活 provider + 临时 Key 选 draft-only + 点「保存配置」必须弹出确认而非直接保存 draft-only
    ipcMock.listProviders.mockResolvedValue(
      makeProviders({
        deepseek: { active: false },
        kimi: {
          active: true,
          model: "saved-only",
          key_masked: "sk-****1111",
          key_base_url: "https://api.moonshot.cn/v1",
        },
      }),
    );
    ipcMock.fetchProviderModels.mockImplementation(async (_id: string, form?: { draftId?: string | null }) => ({
      models: [form?.draftId ? "draft-only" : "saved-only"],
      latency_ms: 10,
    }));
    ipcMock.promptApiKey.mockResolvedValue({
      action: "draft",
      draft_id: "draft-active",
      mask: "sk-****tmp1",
      base_url: "https://api.moonshot.cn/v1",
    });
    ipcMock.saveProvider.mockResolvedValue(undefined);

    const app1 = mountSettings();
    await app1.settle();
    await press(app1, "临时测试 Key");
    const draftOpt = findAll(app1.tree, (e) => e.props.role === "option").find((e) => textOf(e) === "draft-only")!;
    (draftOpt.props.onClick as () => void)();
    await app1.settle();

    await press(app1, "保存配置");
    expect(ipcMock.saveProvider).not.toHaveBeenCalled();
    expect(findButton(app1.tree, "保存临时 Key 并保存配置")).not.toBeNull();
    await press(app1, "放弃临时 Key，恢复原模型并保存");
    expect(ipcMock.discardDraftApiKey).toHaveBeenCalledWith("draft-active");
    expect(ipcMock.saveProvider).toHaveBeenCalledWith("kimi", "https://api.moonshot.cn/v1", "saved-only");
    // prevModel === selected.model（saved-only），恢复原模型保存不应误清空学习笔记
    expect(studyMock.forgetStudyNotes).not.toHaveBeenCalled();
    app1.unmount();

    // 路径 1B：active provider 先把模型改成新值（未保存），再进入草稿改回旧模型名，放弃草稿保存恢复新值时必须调 forgetStudyNotes()
    vi.clearAllMocks();
    ipcMock.hotkeyList.mockResolvedValue([]);
    ipcMock.discardDraftApiKey.mockResolvedValue(undefined);
    ipcMock.saveProvider.mockResolvedValue(undefined);
    ipcMock.listProviders.mockResolvedValue(
      makeProviders({
        deepseek: { active: false },
        kimi: {
          active: true,
          model: "kimi-k3.2-flash",
          key_masked: "sk-****1111",
          key_base_url: "https://api.moonshot.cn/v1",
        },
      }),
    );
    ipcMock.fetchProviderModels.mockResolvedValue({ models: ["kimi-k3.2-flash", "kimi-k3.1-pro"], latency_ms: 10 });
    ipcMock.promptApiKey.mockResolvedValue({
      action: "draft",
      draft_id: "draft-notes",
      mask: "sk-****tmpn",
      base_url: "https://api.moonshot.cn/v1",
    });
    const app1b = mountSettings();
    await app1b.settle();
    const modelInput1b = findAll(app1b.tree, (e) => e.type === "input" && e.props["aria-label"] === "模型")[0];
    (modelInput1b.props.onChange as (ev: { currentTarget: { value: string } }) => void)({
      currentTarget: { value: "kimi-k3.1-pro" },
    });
    await app1b.settle();
    await press(app1b, "临时测试 Key");
    const flashOpt1b = findAll(app1b.tree, (e) => e.props.role === "option").find((e) => textOf(e) === "kimi-k3.2-flash")!;
    (flashOpt1b.props.onClick as () => void)();
    await app1b.settle();
    await press(app1b, "保存配置");
    await press(app1b, "放弃临时 Key，恢复原模型并保存");
    expect(ipcMock.saveProvider).toHaveBeenCalledWith("kimi", "https://api.moonshot.cn/v1", "kimi-k3.1-pro");
    expect(studyMock.forgetStudyNotes).toHaveBeenCalledTimes(1);
    app1b.unmount();

    // 路径 1C：模型名清空时点「保存临时 Key 并保存配置」必须先拒错，绝不提交草稿覆盖旧钥匙串 Key
    vi.clearAllMocks();
    ipcMock.hotkeyList.mockResolvedValue([]);
    ipcMock.discardDraftApiKey.mockResolvedValue(undefined);
    ipcMock.listProviders.mockResolvedValue(
      makeProviders({
        deepseek: { active: false },
        kimi: {
          active: true,
          model: "kimi-k3.2-flash",
          key_masked: "sk-****1111",
          key_base_url: "https://api.moonshot.cn/v1",
        },
      }),
    );
    ipcMock.fetchProviderModels.mockResolvedValue({ models: ["kimi-k3.2-flash"], latency_ms: 10 });
    ipcMock.promptApiKey.mockResolvedValue({
      action: "draft",
      draft_id: "draft-empty-model",
      mask: "sk-****tmpe",
      base_url: "https://api.moonshot.cn/v1",
    });
    const app1c = mountSettings();
    await app1c.settle();
    await press(app1c, "临时测试 Key");
    const modelInput1c = findAll(app1c.tree, (e) => e.type === "input" && e.props["aria-label"] === "模型")[0];
    (modelInput1c.props.onChange as (ev: { currentTarget: { value: string } }) => void)({
      currentTarget: { value: "   " },
    });
    await app1c.settle();
    await press(app1c, "保存配置");
    await press(app1c, "保存临时 Key 并保存配置");
    expect(ipcMock.commitDraftApiKey).not.toHaveBeenCalled();
    expect(ipcMock.saveProvider).not.toHaveBeenCalled();
    expect(textOf(app1c.tree)).toContain("模型名不能为空");
    app1c.unmount();

    // 路径 2：未激活 provider（已有已保存 Key）+ 选 draft-only + 点「设为当前」→「放弃临时 Key，用已保存 Key 切换」必须恢复原模型
    vi.clearAllMocks();
    ipcMock.hotkeyList.mockResolvedValue([]);
    ipcMock.discardDraftApiKey.mockResolvedValue(undefined);
    ipcMock.listProviders.mockResolvedValue(
      makeProviders({
        deepseek: { active: true },
        kimi: {
          active: false,
          model: "saved-only",
          key_masked: "sk-****1111",
          key_base_url: "https://api.moonshot.cn/v1",
        },
      }),
    );
    ipcMock.fetchProviderModels.mockImplementation(async (id: string, form?: { draftId?: string | null }) => ({
      models: id === "kimi" ? [form?.draftId ? "draft-only" : "saved-only"] : ["deepseek-chat"],
      latency_ms: 10,
    }));
    ipcMock.promptApiKey.mockResolvedValue({
      action: "draft",
      draft_id: "draft-inactive",
      mask: "sk-****tmp2",
      base_url: "https://api.moonshot.cn/v1",
    });
    ipcMock.saveProvider.mockResolvedValue(undefined);
    ipcMock.setActiveProvider.mockResolvedValue(undefined);

    const app2 = mountSettings();
    await app2.settle();
    await press(app2, "Kimi");
    await press(app2, "临时测试 Key");
    const draftOpt2 = findAll(app2.tree, (e) => e.props.role === "option").find((e) => textOf(e) === "draft-only")!;
    (draftOpt2.props.onClick as () => void)();
    await app2.settle();

    await press(app2, "设为当前");
    await press(app2, "放弃临时 Key，用已保存 Key 切换");
    expect(ipcMock.discardDraftApiKey).toHaveBeenCalledWith("draft-inactive");
    expect(ipcMock.saveProvider).not.toHaveBeenCalledWith("kimi", "https://api.moonshot.cn/v1", "draft-only");
    expect(ipcMock.setActiveProvider).toHaveBeenCalledWith("kimi");
    app2.unmount();

    // 路径 3：点「放弃临时 Key」按钮立即恢复原模型，不会把 draft-only 留给后续保存
    vi.clearAllMocks();
    ipcMock.hotkeyList.mockResolvedValue([]);
    ipcMock.discardDraftApiKey.mockResolvedValue(undefined);
    ipcMock.listProviders.mockResolvedValue(
      makeProviders({
        deepseek: { active: false },
        kimi: {
          active: true,
          model: "saved-only",
          key_masked: "sk-****1111",
          key_base_url: "https://api.moonshot.cn/v1",
        },
      }),
    );
    ipcMock.fetchProviderModels.mockImplementation(async (_id: string, form?: { draftId?: string | null }) => ({
      models: [form?.draftId ? "draft-only" : "saved-only"],
      latency_ms: 10,
    }));
    ipcMock.promptApiKey.mockResolvedValue({
      action: "draft",
      draft_id: "draft-btn",
      mask: "sk-****tmp3",
      base_url: "https://api.moonshot.cn/v1",
    });

    const app3 = mountSettings();
    await app3.settle();
    await press(app3, "临时测试 Key");
    const draftOpt3 = findAll(app3.tree, (e) => e.props.role === "option").find((e) => textOf(e) === "draft-only")!;
    (draftOpt3.props.onClick as () => void)();
    await app3.settle();
    await press(app3, "放弃临时 Key");
    const modelInput3 = findAll(app3.tree, (e) => e.type === "input" && e.props["aria-label"] === "模型")[0];
    expect(modelInput3.props.value).toBe("saved-only");
    app3.unmount();
  });

  it("P1-4A（评审回归用例 1）：保存新 Key 期间旧账号慢响应到达且新账号拉取失败时，绝不恢复旧账号专属模型", async () => {
    const oldFetch = deferred<{ models: string[]; latency_ms: number }>();
    const refreshWait = deferred<ProviderView[]>();
    const base = makeProviders({
      deepseek: { active: false },
      kimi: { active: true, key_masked: "sk-****1111", key_base_url: "https://api.moonshot.cn/v1" },
    });

    ipcMock.listProviders.mockResolvedValueOnce(base).mockReturnValueOnce(refreshWait.promise);
    ipcMock.fetchProviderModels
      .mockReturnValueOnce(oldFetch.promise)
      .mockRejectedValueOnce(new Error("new account unavailable"));
    ipcMock.promptApiKey.mockResolvedValue({
      action: "saved",
      mask: "sk-****2222",
      base_url: "https://api.moonshot.cn/v1",
    });

    const app = mountSettings();
    await app.settle();
    await press(app, "更换 Key");

    // 在 listProviders 刷新途中，旧账号目录慢响应返回
    oldFetch.release({ models: ["old-account-only"], latency_ms: 100 });
    await app.settle();

    refreshWait.release(
      base.map((p) => (p.id === "kimi" ? { ...p, key_masked: "sk-****2222" } : p)),
    );
    await app.settle();

    expect(textOf(app.tree)).toContain("new account unavailable");
    if (findButton(app.tree, "选择模型")) await press(app, "选择模型");
    const ids = findAll(app.tree, (e) => e.props.role === "option").map((e) => textOf(e));
    expect(ids).not.toContain("old-account-only");
  });

  it("P1-4B（评审回归用例 2 + 延迟 testConnection + 卸载防草稿泄漏）：异步保存/测试锁定输入与返回，卸载立即丢弃晚到草稿", async () => {
    const promptWait = deferred<{ action: "saved"; mask: string; base_url: string }>();
    const testWait = deferred<{
      ok: boolean;
      model_verified: boolean;
      model: string;
      latency_ms: number;
      message: string;
      models: string[];
    }>();
    ipcMock.listProviders.mockResolvedValue(
      makeProviders({
        deepseek: { active: false },
        kimi: { active: true, key_masked: "sk-****1111", key_base_url: "https://api.moonshot.cn/v1" },
      }),
    );
    ipcMock.fetchProviderModels.mockResolvedValue({ models: ["kimi-k3.2-flash", "kimi-k3.1-pro"], latency_ms: 5 });
    ipcMock.promptApiKey.mockReturnValueOnce(promptWait.promise);
    ipcMock.testConnection.mockReturnValueOnce(testWait.promise);

    const app = mountSettings();
    await app.settle();
    await press(app, "更换 Key");

    // 保存 Key 等待原生弹窗期间，Base URL、模型输入、服务商页签、区域按钮、返回查词全部锁定
    const baseInput = findAll(app.tree, (e) => e.type === "input" && e.props.id === "sense-base-url")[0];
    const modelInput = findAll(app.tree, (e) => e.type === "input" && e.props["aria-label"] === "模型")[0];
    expect(baseInput.props.disabled).toBe(true);
    expect(modelInput.props.disabled).toBe(true);
    expect(findButton(app.tree, "DeepSeek")!.props.disabled).toBe(true);
    expect(findButton(app.tree, "国际站 (.ai)")!.props.disabled).toBe(true);
    expect(findButton(app.tree, "返回查词")!.props.disabled).toBe(true);

    promptWait.release({ action: "saved", mask: "sk-****2222", base_url: "https://api.moonshot.cn/v1" });
    await app.settle();
    expect(findButton(app.tree, "DeepSeek")!.props.disabled).toBe(false);

    // 延迟 testConnection 期间同样锁定全部输入与选项，防测试中途切地址导致绿字错位
    await press(app, "测试连接");
    const baseDuringTest = findAll(app.tree, (e) => e.type === "input" && e.props.id === "sense-base-url")[0];
    expect(baseDuringTest.props.disabled).toBe(true);
    expect(findButton(app.tree, "国际站 (.ai)")!.props.disabled).toBe(true);
    expect(findButton(app.tree, "返回查词")!.props.disabled).toBe(true);
    testWait.release({
      ok: true,
      model_verified: true,
      model: "kimi-k3.2-flash",
      latency_ms: 42,
      message: "连接正常",
      models: ["kimi-k3.2-flash"],
    });
    await app.settle();
    expect(textOf(app.tree)).toContain("连接正常 · kimi-k3.2-flash · 42ms");
    expect(findButton(app.tree, "返回查词")!.props.disabled).toBe(false);

    // 原生弹窗打开期间组件卸载后才返回草稿，必须立即调 discardDraftApiKey 防止进程内存泄漏
    const lateDraft = deferred<{ action: "draft"; draft_id: string; mask: string; base_url: string }>();
    ipcMock.promptApiKey.mockReturnValueOnce(lateDraft.promise);
    await press(app, "临时测试 Key");
    app.unmount();
    lateDraft.release({
      action: "draft",
      draft_id: "draft-after-unmount",
      mask: "sk-****late",
      base_url: "https://api.moonshot.cn/v1",
    });
    await Promise.resolve();
    await Promise.resolve();
    expect(ipcMock.discardDraftApiKey).toHaveBeenCalledWith("draft-after-unmount");
  });

  it("P2-6：合法空目录 testConnection（ok=true, model_verified=false）显示未校验提示而非绿字「连接正常」", async () => {
    ipcMock.listProviders.mockResolvedValue(
      makeProviders({
        deepseek: { active: false },
        kimi: { active: true, key_masked: "sk-****1111", key_base_url: "https://api.moonshot.cn/v1" },
      }),
    );
    ipcMock.fetchProviderModels.mockResolvedValue({ models: [], latency_ms: 10 });
    ipcMock.testConnection.mockResolvedValue({
      ok: true,
      model_verified: false,
      model: "kimi-k3.2-flash",
      latency_ms: 33,
      message: "服务商地址可连通（33ms），但返回 0 个可发现模型，未能校验 `kimi-k3.2-flash` 是否存在",
      models: [],
    });

    const app = mountSettings();
    await app.settle();
    await press(app, "测试连接");

    const text = textOf(app.tree);
    expect(text).toContain("0 个可发现模型");
    expect(text).not.toContain("连接正常 ·");
  });

  it("P2-7（评审回归用例 4）：列表从 7 个刷新收缩到 2 个（及 7→6 边界）时，隐藏的搜索词必须自动失效，展示全部新选项", async () => {
    ipcMock.listProviders.mockResolvedValue(
      makeProviders({
        deepseek: { active: false },
        kimi: { active: true, key_masked: "sk-****1111", key_base_url: "https://api.moonshot.cn/v1" },
      }),
    );
    ipcMock.fetchProviderModels
      .mockResolvedValueOnce({ models: ["alpha", "b", "c", "d", "e", "f", "g"], latency_ms: 1 })
      .mockResolvedValueOnce({ models: ["new-blue", "new-green"], latency_ms: 2 })
      .mockResolvedValueOnce({ models: ["m1", "m2", "m3", "m4", "m5", "m6"], latency_ms: 3 });

    const app = mountSettings();
    await app.settle();
    await press(app, "选择模型");

    const search = findAll(app.tree, (e) => e.props["aria-label"] === "筛选模型")[0];
    (search.props.onChange as (ev: { currentTarget: { value: string } }) => void)({
      currentTarget: { value: "alpha" },
    });
    await app.settle();
    expect(findAll(app.tree, (e) => e.props.role === "option")).toHaveLength(1);

    // 7 → 2 刷新：搜索框隐藏，旧筛选词 "alpha" 立即失效，2 个新模型全部可见
    await press(app, "刷新模型");
    expect(findAll(app.tree, (e) => e.props["aria-label"] === "筛选模型")).toHaveLength(0);
    expect(findAll(app.tree, (e) => e.props.role === "option").map((e) => textOf(e))).toEqual([
      "new-blue",
      "new-green",
    ]);

    // 6 个模型边界同样直接展示全部 6 个
    await press(app, "刷新模型");
    expect(findAll(app.tree, (e) => e.props.role === "option")).toHaveLength(6);
  });

  it("清空 Base URL 点「获取模型」透传空串并报错，空列表刷新自动卸载 Esc 监听", async () => {
    const listeners = new Set<(event: KeyboardEvent) => void>();
    (globalThis as Record<string, unknown>).window = {
      addEventListener: vi.fn((type: string, fn: (event: KeyboardEvent) => void) => {
        if (type === "keydown") listeners.add(fn);
      }),
      removeEventListener: vi.fn((type: string, fn: (event: KeyboardEvent) => void) => {
        if (type === "keydown") listeners.delete(fn);
      }),
    };

    ipcMock.listProviders.mockResolvedValue(makeProviders());
    let phase = 0;
    ipcMock.fetchProviderModels.mockImplementation(async (_id: string, form?: { baseUrl?: string }) => {
      if (!form?.baseUrl?.trim()) throw new Error("base_url 不能为空");
      phase += 1;
      return { models: phase === 1 ? ["deepseek-chat", "deepseek-reasoner"] : [], latency_ms: 15 };
    });

    const app = mountSettings();
    await app.settle();
    await press(app, "选择模型");
    expect(listeners.size).toBe(1);

    await press(app, "刷新模型");
    expect(findAll(app.tree, (e) => e.props.role === "listbox")).toHaveLength(0);
    expect(listeners.size).toBe(0);

    const baseInput = findAll(app.tree, (e) => e.type === "input" && e.props.id === "sense-base-url")[0];
    (baseInput.props.onChange as (ev: { currentTarget: { value: string } }) => void)({
      currentTarget: { value: "   " },
    });
    await app.settle();

    await press(app, "获取模型");
    expect(ipcMock.fetchProviderModels).toHaveBeenLastCalledWith("deepseek", {
      baseUrl: "   ",
      draftId: null,
    });
    expect(textOf(app.tree)).toContain("获取模型列表失败：base_url 不能为空");
  });

  it("复审 P1-1：旧版升级未确认 Key（legacy_unconfirmed）打开设置零自动请求，用户确认绑定后才拉模型", async () => {
    let providers = makeProviders({
      deepseek: { active: false },
      kimi: {
        active: true,
        base_url: "https://api.moonshot.cn/v1",
        key_masked: "sk-****forB",
        key_base_url: null,
        key_status: "legacy_unconfirmed",
      },
    });
    ipcMock.listProviders.mockImplementation(async () => providers);
    ipcMock.confirmLegacyApiKey.mockImplementation(async (id: string, baseUrl: string) => {
      providers = providers.map((p) =>
        p.id === id
          ? { ...p, base_url: baseUrl, key_base_url: baseUrl, key_status: "bound" as const }
          : p,
      );
      return { mask: "sk-****forB", base_url: baseUrl };
    });
    ipcMock.fetchProviderModels.mockResolvedValue({
      models: ["kimi-k3.2-flash", "kimi-k3.1-pro"],
      latency_ms: 28,
    });

    const app = mountSettings();
    await app.settle();

    // 未确认前绝不向 .cn 自动发请求（防止把 B 的旧 Key 发给 A）
    expect(ipcMock.fetchProviderModels).not.toHaveBeenCalled();
    expect(textOf(app.tree)).toContain("旧版 Key 待确认目标地址");
    expect(findButton(app.tree, "确认绑定至当前地址")).not.toBeNull();

    // 用户先切回真正对应的国际站 (.ai)，再显式确认绑定
    await press(app, "国际站 (.ai)");
    expect(ipcMock.fetchProviderModels).not.toHaveBeenCalled();

    await press(app, "确认绑定至当前地址");
    expect(ipcMock.confirmLegacyApiKey).toHaveBeenCalledWith("kimi", "https://api.moonshot.ai/v1");
    expect(ipcMock.fetchProviderModels).toHaveBeenCalledTimes(1);
    expect(ipcMock.fetchProviderModels).toHaveBeenLastCalledWith("kimi", {
      baseUrl: "https://api.moonshot.ai/v1",
      draftId: null,
    });
  });

  it("复审 P1-1/P1-2：配置损坏（damaged）与回退冲突（conflict）零自动请求且阻止激活", async () => {
    ipcMock.listProviders.mockResolvedValue(
      makeProviders({
        deepseek: {
          active: true,
          key_masked: "sk-****old1",
          key_base_url: null,
          key_status: "conflict",
        },
        kimi: {
          active: false,
          key_masked: null,
          key_base_url: null,
          key_status: "damaged",
          config_error: "settings.json 中 `kimi.model` 类型无效",
        },
      }),
    );

    const app = mountSettings();
    await app.settle();

    expect(ipcMock.fetchProviderModels).not.toHaveBeenCalled();
    expect(textOf(app.tree)).toContain("钥匙串与配置冲突");

    await press(app, "Kimi");
    expect(ipcMock.fetchProviderModels).not.toHaveBeenCalled();
    expect(textOf(app.tree)).toContain("settings.json 中 `kimi.model` 类型无效");
    await press(app, "设为当前");
    expect(ipcMock.setActiveProvider).not.toHaveBeenCalled();
  });

  it.each(["draft", "saved"] as const)(
    "复审 P1-4：更换临时 Key（换为 %s）绝不把旧草稿专属模型 draft-one-only 带给新账号",
    async (action) => {
      const CN = "https://api.moonshot.cn/v1";
      let providers = makeProviders({
        deepseek: { active: true },
        kimi: {
          active: false,
          model: "original",
          key_masked: "****0000",
          key_base_url: CN,
          key_status: "bound",
        },
      });
      const update = (id: string, patch: Partial<ProviderView>) => {
        providers = providers.map((p) => (p.id === id ? { ...p, ...patch } : p));
      };
      ipcMock.listProviders.mockImplementation(async () => providers);
      ipcMock.saveProvider.mockImplementation(async (id: string, base_url: string, model: string) =>
        update(id, { base_url, model }),
      );
      ipcMock.setActiveProvider.mockImplementation(async (id: string) => {
        providers = providers.map((p) => ({ ...p, active: p.id === id }));
      });
      const bind = (base_url: string) => {
        update("kimi", { base_url, key_base_url: base_url, key_masked: "****2222", key_status: "bound" });
        return { action: "saved" as const, base_url, mask: "****2222" };
      };
      ipcMock.commitDraftApiKey.mockImplementation(async (_: string, base_url: string) => bind(base_url));
      ipcMock.fetchProviderModels.mockImplementation(async (id: string, f?: { draftId?: string | null }) => ({
        models: [
          id === "deepseek"
            ? "deepseek-chat"
            : f?.draftId === "d1"
              ? "draft-one-only"
              : f?.draftId === "d2" || providers[1].key_masked === "****2222"
                ? "second-only"
                : "original",
        ],
        latency_ms: 4,
      }));
      ipcMock.promptApiKey
        .mockImplementationOnce(async (_: string, base_url: string) => ({
          action: "draft" as const,
          draft_id: "d1",
          mask: "****1111",
          base_url,
        }))
        .mockImplementationOnce(async (_: string, base_url: string) =>
          action === "saved"
            ? bind(base_url)
            : { action: "draft" as const, draft_id: "d2", mask: "****2222", base_url },
        );

      const app = mountSettings();
      await app.settle();
      await press(app, "Kimi");
      await press(app, "临时测试 Key");
      const draftOpt = findAll(app.tree, (e) => e.props.role === "option" && textOf(e) === "draft-one-only")[0];
      expect(draftOpt).toBeDefined();
      (draftOpt.props.onClick as () => void)();
      await app.settle();

      // 更换临时 Key：立即恢复基线模型，不再保留 draft-one-only
      await press(app, "更换临时 Key");
      const modelAfter = findAll(app.tree, (e) => e.props["aria-label"] === "模型")[0].props.value;
      expect(modelAfter).toBe("original");

      // 直接点设为当前：因 original 不在 second-only 目录且非手动输入，应先拦住提示选模型
      await press(app, "设为当前");
      if (action === "draft") await press(app, "保存临时 Key 并设为当前");
      expect(providers[1].model).not.toBe("draft-one-only");
      expect(providers[1].active).toBe(false);
      expect(textOf(app.tree)).toContain("不在当前账号可用列表里");

      // 改选新账号的 second-only 后再激活即可成功
      const secondOpt = findAll(app.tree, (e) => e.props.role === "option" && textOf(e) === "second-only")[0];
      expect(secondOpt).toBeDefined();
      (secondOpt.props.onClick as () => void)();
      await app.settle();
      await press(app, "设为当前");
      if (action === "draft") await press(app, "保存临时 Key 并设为当前");
      expect(providers[1].active).toBe(true);
      expect(providers[1].model).toBe("second-only");
    },
  );

  it("复审 P1-4（离线目录）：更换临时 Key 后新账号目录拉取失败时，绝不残留 draft-one-only", async () => {
    const CN = "https://api.moonshot.cn/v1";
    let providers = makeProviders({
      deepseek: { active: true },
      kimi: {
        active: false,
        model: "original",
        key_masked: "****0000",
        key_base_url: CN,
        key_status: "bound",
      },
    });
    ipcMock.listProviders.mockImplementation(async () => providers);
    ipcMock.saveProvider.mockImplementation(async (id: string, base_url: string, model: string) => {
      providers = providers.map((p) => (p.id === id ? { ...p, base_url, model } : p));
    });
    ipcMock.setActiveProvider.mockImplementation(async (id: string) => {
      providers = providers.map((p) => ({ ...p, active: p.id === id }));
    });
    ipcMock.fetchProviderModels
      .mockResolvedValueOnce({ models: ["deepseek-chat"], latency_ms: 4 })
      .mockResolvedValueOnce({ models: ["original"], latency_ms: 4 })
      .mockResolvedValueOnce({ models: ["draft-one-only"], latency_ms: 4 })
      .mockRejectedValueOnce(new Error("new catalog unavailable"));
    ipcMock.promptApiKey
      .mockImplementationOnce(async (_: string, base_url: string) => ({
        action: "draft" as const,
        draft_id: "d1",
        mask: "****1111",
        base_url,
      }))
      .mockImplementationOnce(async (_: string, base_url: string) => {
        providers = providers.map((p) =>
          p.id === "kimi"
            ? { ...p, base_url, key_base_url: base_url, key_masked: "****2222", key_status: "bound" }
            : p,
        );
        return { action: "saved" as const, base_url, mask: "****2222" };
      });

    const app = mountSettings();
    await app.settle();
    await press(app, "Kimi");
    await press(app, "临时测试 Key");
    const draftOpt = findAll(app.tree, (e) => e.props.role === "option" && textOf(e) === "draft-one-only")[0];
    (draftOpt.props.onClick as () => void)();
    await app.settle();

    await press(app, "更换临时 Key");
    expect(textOf(app.tree)).toContain("new catalog unavailable");
    expect(findAll(app.tree, (e) => e.props["aria-label"] === "模型")[0].props.value).toBe("original");

    await press(app, "设为当前");
    expect(providers[1].model).toBe("original");
    expect(providers[1].model).not.toBe("draft-one-only");
  });

  it("复审 P2-5：已激活服务商切未绑定区域测临时 Key 后放弃草稿，必须同步恢复原可用地址与模型且不报假保存", async () => {
    const CN = "https://api.moonshot.cn/v1";
    let providers = makeProviders({
      deepseek: { active: false },
      kimi: {
        active: true,
        base_url: CN,
        model: "original",
        key_masked: "****0000",
        key_base_url: CN,
        key_status: "bound",
      },
    });
    ipcMock.listProviders.mockImplementation(async () => providers);
    ipcMock.saveProvider.mockImplementation(async (id: string, base_url: string, model: string) => {
      providers = providers.map((p) => (p.id === id ? { ...p, base_url, model } : p));
    });
    ipcMock.fetchProviderModels.mockImplementation(async (_id: string, f?: { draftId?: string | null }) => ({
      models: [f?.draftId === "d1" ? "draft-one-only" : "original"],
      latency_ms: 4,
    }));
    ipcMock.promptApiKey.mockImplementationOnce(async (_: string, base_url: string) => ({
      action: "draft" as const,
      draft_id: "d1",
      mask: "****1111",
      base_url,
    }));

    const app = mountSettings();
    await app.settle();
    await press(app, "国际站 (.ai)");
    expect(ipcMock.fetchProviderModels).toHaveBeenCalledTimes(1);

    await press(app, "临时测试 Key");
    const draftOpt = findAll(app.tree, (e) => e.props.role === "option" && textOf(e) === "draft-one-only")[0];
    (draftOpt.props.onClick as () => void)();
    await app.settle();

    await press(app, "保存配置");
    expect(findButton(app.tree, "放弃临时 Key，恢复原地址与模型")).not.toBeNull();
    await press(app, "放弃临时 Key，恢复原地址与模型");

    expect(ipcMock.commitDraftApiKey).not.toHaveBeenCalled();
    expect(ipcMock.discardDraftApiKey).toHaveBeenCalledWith("d1");
    expect(providers[1].base_url).toBe(CN);
    expect(providers[1].key_base_url).toBe(CN);
    expect(providers[1].model).toBe("original");
    expect(findAll(app.tree, (e) => e.props.id === "sense-base-url")[0].props.value).toBe(CN);
    expect(textOf(app.tree)).not.toContain("配置已保存");
    expect(textOf(app.tree)).toContain("恢复原地址与模型");
  });

  it("复审终检 Blocker 1（Probe 1A / 1B）：已保存账号下拉点选 k1-exclusive 后切入临时草稿或二次换号，绝不把 k1-exclusive 泄漏给 d1 或 k2", async () => {
    const CN = "https://api.moonshot.cn/v1";
    // Probe 1A：k1 点选 k1-exclusive（未保存）-> 进入临时草稿 d1（目录离线）-> 设为当前，不得把 k1-exclusive 保存到 d1
    let providersA = makeProviders({
      deepseek: { active: true },
      kimi: {
        active: false,
        model: "original",
        key_masked: "****1111",
        key_base_url: CN,
        key_status: "bound",
      },
    });
    ipcMock.listProviders.mockImplementation(async () => providersA);
    ipcMock.saveProvider.mockImplementation(async (id: string, base_url: string, model: string) => {
      providersA = providersA.map((p) => (p.id === id ? { ...p, base_url, model } : p));
    });
    ipcMock.setActiveProvider.mockImplementation(async (id: string) => {
      providersA = providersA.map((p) => ({ ...p, active: p.id === id }));
    });
    ipcMock.commitDraftApiKey.mockImplementation(async (_: string, base_url: string) => {
      providersA = providersA.map((p) =>
        p.id === "kimi" ? { ...p, base_url, key_base_url: base_url, key_masked: "****d1d1", key_status: "bound" } : p,
      );
      return { mask: "****d1d1", base_url };
    });
    ipcMock.fetchProviderModels
      .mockResolvedValueOnce({ models: ["deepseek-chat"], latency_ms: 4 })
      .mockResolvedValueOnce({ models: ["original", "k1-exclusive"], latency_ms: 4 })
      .mockRejectedValueOnce(new Error("d1 catalog offline"));
    ipcMock.promptApiKey.mockResolvedValueOnce({
      action: "draft",
      draft_id: "d1",
      mask: "****d1d1",
      base_url: CN,
    });

    const appA = mountSettings();
    await appA.settle();
    await press(appA, "Kimi");
    await press(appA, "选择模型");
    const k1Opt = findAll(appA.tree, (e) => e.props.role === "option" && textOf(e) === "k1-exclusive")[0];
    expect(k1Opt).toBeDefined();
    (k1Opt.props.onClick as () => void)();
    await appA.settle();

    await press(appA, "临时测试 Key");
    expect(findAll(appA.tree, (e) => e.props["aria-label"] === "模型")[0].props.value).toBe("original");
    await press(appA, "设为当前");
    await press(appA, "保存临时 Key 并设为当前");
    expect(providersA[1].model).toBe("original");
    expect(providersA[1].model).not.toBe("k1-exclusive");
    appA.unmount();

    // Probe 1B：k1 点选 k1-exclusive -> d1 点选 d1-only -> 更换临时 Key 为正式 k2（目录离线）-> 设为当前，既不残留 d1-only 也不残留 k1-exclusive
    vi.clearAllMocks();
    ipcMock.hotkeyList.mockResolvedValue([]);
    ipcMock.discardDraftApiKey.mockResolvedValue(undefined);
    let providersB = makeProviders({
      deepseek: { active: true },
      kimi: {
        active: false,
        model: "original",
        key_masked: "****1111",
        key_base_url: CN,
        key_status: "bound",
      },
    });
    ipcMock.listProviders.mockImplementation(async () => providersB);
    ipcMock.saveProvider.mockImplementation(async (id: string, base_url: string, model: string) => {
      providersB = providersB.map((p) => (p.id === id ? { ...p, base_url, model } : p));
    });
    ipcMock.setActiveProvider.mockImplementation(async (id: string) => {
      providersB = providersB.map((p) => ({ ...p, active: p.id === id }));
    });
    ipcMock.fetchProviderModels
      .mockResolvedValueOnce({ models: ["deepseek-chat"], latency_ms: 4 })
      .mockResolvedValueOnce({ models: ["original", "k1-exclusive"], latency_ms: 4 })
      .mockResolvedValueOnce({ models: ["d1-only"], latency_ms: 4 })
      .mockRejectedValueOnce(new Error("k2 catalog offline"));
    ipcMock.promptApiKey
      .mockResolvedValueOnce({ action: "draft", draft_id: "d1", mask: "****d1d1", base_url: CN })
      .mockImplementationOnce(async (_: string, base_url: string) => {
        providersB = providersB.map((p) =>
          p.id === "kimi" ? { ...p, base_url, key_base_url: base_url, key_masked: "****2222", key_status: "bound" } : p,
        );
        return { action: "saved" as const, base_url, mask: "****2222" };
      });

    const appB = mountSettings();
    await appB.settle();
    await press(appB, "Kimi");
    await press(appB, "选择模型");
    (findAll(appB.tree, (e) => e.props.role === "option" && textOf(e) === "k1-exclusive")[0].props.onClick as () => void)();
    await appB.settle();

    await press(appB, "临时测试 Key");
    (findAll(appB.tree, (e) => e.props.role === "option" && textOf(e) === "d1-only")[0].props.onClick as () => void)();
    await appB.settle();

    await press(appB, "更换临时 Key");
    expect(findAll(appB.tree, (e) => e.props["aria-label"] === "模型")[0].props.value).toBe("original");
    await press(appB, "设为当前");
    expect(providersB[1].model).toBe("original");
    expect(providersB[1].model).not.toBe("k1-exclusive");
    expect(providersB[1].model).not.toBe("d1-only");
    appB.unmount();
  });

  it("复审终检 Blocker 2（Probe 2A / 2B + 换正式账号拦截）：同账号手填自定义模型保存与重开均可正常激活，但更换正式账号携带旧模型仍会被拦截", async () => {
    const CN = "https://api.moonshot.cn/v1";
    // Probe 2A：同账号手动输入自定义模型 -> 保存配置 -> 立刻点「设为当前」必须放行
    let providersA = makeProviders({
      deepseek: { active: true },
      kimi: {
        active: false,
        model: "kimi-k3.2-flash",
        key_masked: "****1111",
        key_base_url: CN,
        key_status: "bound",
      },
    });
    ipcMock.listProviders.mockImplementation(async () => providersA);
    ipcMock.saveProvider.mockImplementation(async (id: string, base_url: string, model: string) => {
      providersA = providersA.map((p) => (p.id === id ? { ...p, base_url, model } : p));
    });
    ipcMock.setActiveProvider.mockImplementation(async (id: string) => {
      providersA = providersA.map((p) => ({ ...p, active: p.id === id }));
    });
    ipcMock.fetchProviderModels.mockImplementation(async (id: string) => ({
      models: id === "deepseek" ? ["deepseek-chat"] : ["kimi-k3.2-flash"],
      latency_ms: 4,
    }));

    const appA = mountSettings();
    await appA.settle();
    await press(appA, "Kimi");
    const modelInput = findAll(appA.tree, (e) => e.type === "input" && e.props["aria-label"] === "模型")[0];
    (modelInput.props.onChange as (ev: { currentTarget: { value: string } }) => void)({
      currentTarget: { value: "kimi-custom-v1" },
    });
    await appA.settle();
    await press(appA, "保存配置");
    expect(providersA[1].model).toBe("kimi-custom-v1");
    await press(appA, "设为当前");
    expect(providersA[1].active).toBe(true);
    expect(providersA[1].model).toBe("kimi-custom-v1");
    appA.unmount();

    // Probe 2B：重开设置页时已保存自定义部署模型 `my-deployment-v1` 不在 /models 子集中，直接点「设为当前」必须放行
    vi.clearAllMocks();
    ipcMock.hotkeyList.mockResolvedValue([]);
    ipcMock.discardDraftApiKey.mockResolvedValue(undefined);
    let providersB = makeProviders({
      deepseek: { active: true },
      kimi: {
        active: false,
        model: "my-deployment-v1",
        key_masked: "****1111",
        key_base_url: CN,
        key_status: "bound",
      },
    });
    ipcMock.listProviders.mockImplementation(async () => providersB);
    ipcMock.saveProvider.mockImplementation(async (id: string, base_url: string, model: string) => {
      providersB = providersB.map((p) => (p.id === id ? { ...p, base_url, model } : p));
    });
    ipcMock.setActiveProvider.mockImplementation(async (id: string) => {
      providersB = providersB.map((p) => ({ ...p, active: p.id === id }));
    });
    ipcMock.fetchProviderModels.mockImplementation(async (id: string) => ({
      models: id === "deepseek" ? ["deepseek-chat"] : ["kimi-k3.2-flash"],
      latency_ms: 4,
    }));

    const appB = mountSettings();
    await appB.settle();
    await press(appB, "Kimi");
    await press(appB, "设为当前");
    expect(providersB[1].active).toBe(true);
    expect(providersB[1].model).toBe("my-deployment-v1");
    appB.unmount();

    // Probe 3（换正式账号隔离）：已保存 k1（k1-only）点击「更换 Key」换为 k2（仅返回 k2-only），旧模型标记为 carried，直接激活必须被拦住
    vi.clearAllMocks();
    ipcMock.hotkeyList.mockResolvedValue([]);
    ipcMock.discardDraftApiKey.mockResolvedValue(undefined);
    let providersC = makeProviders({
      deepseek: { active: true },
      kimi: {
        active: false,
        model: "k1-only",
        key_masked: "****1111",
        key_base_url: CN,
        key_status: "bound",
      },
    });
    ipcMock.listProviders.mockImplementation(async () => providersC);
    ipcMock.saveProvider.mockImplementation(async (id: string, base_url: string, model: string) => {
      providersC = providersC.map((p) => (p.id === id ? { ...p, base_url, model } : p));
    });
    ipcMock.setActiveProvider.mockImplementation(async (id: string) => {
      providersC = providersC.map((p) => ({ ...p, active: p.id === id }));
    });
    ipcMock.fetchProviderModels.mockImplementation(async (id: string) => ({
      models: id === "deepseek" ? ["deepseek-chat"] : providersC[1].key_masked === "****2222" ? ["k2-only"] : ["k1-only"],
      latency_ms: 4,
    }));
    ipcMock.promptApiKey.mockImplementationOnce(async (_: string, base_url: string) => {
      providersC = providersC.map((p) =>
        p.id === "kimi" ? { ...p, base_url, key_base_url: base_url, key_masked: "****2222", key_status: "bound" } : p,
      );
      return { action: "saved" as const, base_url, mask: "****2222" };
    });

    const appC = mountSettings();
    await appC.settle();
    await press(appC, "Kimi");
    await press(appC, "更换 Key");
    await press(appC, "设为当前");
    expect(providersC[1].active).toBe(false);
    expect(textOf(appC.tree)).toContain("不在当前账号可用列表里");
    appC.unmount();
  });

  it("复审 Round 2 Blocker 1（B1.1–B1.4）：未确认新账号（carried）经区域往返、开关草稿、切页往返或 Base URL 尾斜杠绝不被洗白成 saved", async () => {
    const CN = "https://api.moonshot.cn/v1";
    const setupSwitchedToK2 = async () => {
      vi.clearAllMocks();
      ipcMock.hotkeyList.mockResolvedValue([]);
      ipcMock.discardDraftApiKey.mockResolvedValue(undefined);
      let providers = makeProviders({
        deepseek: { active: true },
        kimi: {
          active: false,
          model: "k1-only",
          key_masked: "sk-****1111",
          key_base_url: CN,
          key_status: "bound",
        },
      });
      ipcMock.listProviders.mockImplementation(async () => providers);
      ipcMock.saveProvider.mockImplementation(async (id: string, base_url: string, model: string) => {
        providers = providers.map((p) => (p.id === id ? { ...p, base_url, model } : p));
      });
      ipcMock.setActiveProvider.mockImplementation(async (id: string) => {
        providers = providers.map((p) => ({ ...p, active: p.id === id }));
      });
      ipcMock.fetchProviderModels.mockImplementation(async (id: string, f?: { draftId?: string | null }) => ({
        models: [
          id === "deepseek"
            ? "deepseek-chat"
            : f?.draftId === "d1"
              ? "d1-only"
              : providers[1].key_masked === "sk-****2222"
                ? "k2-only"
                : "k1-only",
        ],
        latency_ms: 4,
      }));
      ipcMock.promptApiKey.mockImplementationOnce(async (_: string, base_url: string) => {
        providers = providers.map((p) =>
          p.id === "kimi" ? { ...p, base_url, key_base_url: base_url, key_masked: "sk-****2222", key_status: "bound" } : p,
        );
        return { action: "saved" as const, base_url, mask: "sk-****2222" };
      });
      const app = mountSettings();
      await app.settle();
      await press(app, "Kimi");
      await press(app, "更换 Key");
      return { app, kimi: () => providers[1] };
    };

    // B1.1：国际站 (.ai) -> 中国站 (.cn) 往返后仍拦截 k1-only
    {
      const { app, kimi } = await setupSwitchedToK2();
      await press(app, "国际站 (.ai)");
      await press(app, "中国站 (.cn)");
      await press(app, "设为当前");
      expect(kimi().active).toBe(false);
      expect(textOf(app.tree)).toContain("不在当前账号可用列表里");
      app.unmount();
    }

    // B1.2：进入临时测试 Key 再放弃（按钮 & 设为当前横幅放弃两条路）仍拦截 k1-only
    {
      const { app, kimi } = await setupSwitchedToK2();
      ipcMock.promptApiKey.mockResolvedValueOnce({ action: "draft", draft_id: "d1", mask: "sk-****d1d1", base_url: CN });
      await press(app, "临时测试 Key");
      await press(app, "放弃临时 Key");
      await press(app, "设为当前");
      expect(kimi().active).toBe(false);
      expect(textOf(app.tree)).toContain("不在当前账号可用列表里");

      ipcMock.promptApiKey.mockResolvedValueOnce({ action: "draft", draft_id: "d1", mask: "sk-****d1d1", base_url: CN });
      await press(app, "临时测试 Key");
      await press(app, "设为当前");
      await press(app, "放弃临时 Key，用已保存 Key 切换");
      expect(kimi().active).toBe(false);
      expect(textOf(app.tree)).toContain("不在当前账号可用列表里");
      app.unmount();
    }

    // B1.3：切走 DeepSeek 再切回 Kimi 仍拦截 k1-only
    {
      const { app, kimi } = await setupSwitchedToK2();
      await press(app, "DeepSeek");
      await press(app, "Kimi");
      await press(app, "设为当前");
      expect(kimi().active).toBe(false);
      expect(textOf(app.tree)).toContain("不在当前账号可用列表里");
      app.unmount();
    }

    // B1.4：点选 k2-only 后在 Base URL 末尾敲一个 `/`（同规范地址）不得把模型回退成 k1-only
    {
      const { app, kimi } = await setupSwitchedToK2();
      await press(app, "选择模型");
      (findAll(app.tree, (e) => e.props.role === "option" && textOf(e) === "k2-only")[0].props.onClick as () => void)();
      await app.settle();
      const baseInput = findAll(app.tree, (e) => e.type === "input" && e.props.id === "sense-base-url")[0];
      (baseInput.props.onChange as (ev: { currentTarget: { value: string } }) => void)({
        currentTarget: { value: `${CN}/` },
      });
      await app.settle();
      expect(findAll(app.tree, (e) => e.props["aria-label"] === "模型")[0].props.value).toBe("k2-only");
      await press(app, "设为当前");
      expect(kimi().active).toBe(true);
      expect(kimi().model).toBe("k2-only");
      app.unmount();
    }
  });

  it("复审 Round 2 Blocker 2（B2.1 / B2.2）：跨区域在 .ai 手填模型后开草稿再放弃或切回 .cn，绝不覆盖原 .cn 模型", async () => {
    const CN = "https://api.moonshot.cn/v1";
    const setupAiTypedDraft = async () => {
      vi.clearAllMocks();
      ipcMock.hotkeyList.mockResolvedValue([]);
      ipcMock.discardDraftApiKey.mockResolvedValue(undefined);
      let providers = makeProviders({
        deepseek: { active: false },
        kimi: {
          active: true,
          base_url: CN,
          model: "original",
          key_masked: "sk-****1111",
          key_base_url: CN,
          key_status: "bound",
        },
      });
      ipcMock.listProviders.mockImplementation(async () => providers);
      ipcMock.saveProvider.mockImplementation(async (id: string, base_url: string, model: string) => {
        providers = providers.map((p) => (p.id === id ? { ...p, base_url, model } : p));
      });
      ipcMock.fetchProviderModels.mockImplementation(async (_id: string, f?: { draftId?: string | null }) => ({
        models: [f?.draftId === "d1" ? "ai-draft-only" : "original"],
        latency_ms: 4,
      }));
      ipcMock.promptApiKey.mockImplementationOnce(async (_: string, base_url: string) => ({
        action: "draft" as const,
        draft_id: "d1",
        mask: "sk-****d1d1",
        base_url,
      }));
      const app = mountSettings();
      await app.settle();
      await press(app, "国际站 (.ai)");
      const modelInput = findAll(app.tree, (e) => e.type === "input" && e.props["aria-label"] === "模型")[0];
      (modelInput.props.onChange as (ev: { currentTarget: { value: string } }) => void)({
        currentTarget: { value: "ai-only-custom" },
      });
      await app.settle();
      await press(app, "临时测试 Key");
      return { app, kimi: () => providers[1] };
    };

    // B2.1：点「保存配置」->「放弃临时 Key，恢复原地址与模型」必须恢复 original，绝不把 ai-only-custom 写到 .cn
    {
      const { app, kimi } = await setupAiTypedDraft();
      await press(app, "保存配置");
      expect(textOf(app.tree)).toContain("原模型：original");
      await press(app, "放弃临时 Key，恢复原地址与模型");
      expect(kimi().base_url).toBe(CN);
      expect(kimi().model).toBe("original");
      expect(ipcMock.saveProvider).not.toHaveBeenCalled();
      app.unmount();
    }

    // B2.2：直接点「中国站 (.cn)」切回后，ai-only-custom 标为 carried，点「保存配置」被 .cn 目录拦住，不静默覆盖 original
    {
      const { app, kimi } = await setupAiTypedDraft();
      await press(app, "中国站 (.cn)");
      await press(app, "保存配置");
      expect(kimi().model).toBe("original");
      expect(ipcMock.saveProvider).not.toHaveBeenCalled();
      expect(textOf(app.tree)).toContain("不在当前账号可用列表里");
      app.unmount();
    }
  });

  it("复审 Round 3 Blocker 1 & 2：恢复未缓存地址的草稿放弃与 commitDraft 后 saveProvider 失败均不得洗白 unconfirmedSavedRef", async () => {
    const CN = "https://api.moonshot.cn/v1";

    // Round 3 Blocker 1：k1 -> 换 k2（CN 目录尚未缓存/首次拉取失败）-> 切 .ai 开草稿 -> 放弃恢复原地址与模型 -> 拉到 k2-only -> 设为当前仍拦截 k1-only
    {
      vi.clearAllMocks();
      ipcMock.hotkeyList.mockResolvedValue([]);
      ipcMock.discardDraftApiKey.mockResolvedValue(undefined);
      let providers = makeProviders({
        deepseek: { active: true },
        kimi: {
          active: false,
          base_url: CN,
          model: "k1-only",
          key_masked: "sk-****1111",
          key_base_url: CN,
          key_status: "bound",
        },
      });
      ipcMock.listProviders.mockImplementation(async () => providers);
      ipcMock.saveProvider.mockImplementation(async (id: string, base_url: string, model: string) => {
        providers = providers.map((p) => (p.id === id ? { ...p, base_url, model } : p));
      });
      ipcMock.setActiveProvider.mockImplementation(async (id: string) => {
        providers = providers.map((p) => ({ ...p, active: p.id === id }));
      });
      ipcMock.fetchProviderModels
        .mockResolvedValueOnce({ models: ["deepseek-chat"], latency_ms: 4 })
        .mockResolvedValueOnce({ models: ["k1-only"], latency_ms: 4 })
        .mockRejectedValueOnce(new Error("k2 catalog timeout"))
        .mockResolvedValueOnce({ models: ["ai-draft-only"], latency_ms: 4 })
        .mockResolvedValueOnce({ models: ["k2-only"], latency_ms: 4 });
      ipcMock.promptApiKey
        .mockImplementationOnce(async (_: string, base_url: string) => {
          providers = providers.map((p) =>
            p.id === "kimi"
              ? { ...p, base_url, key_base_url: base_url, key_masked: "sk-****2222", key_status: "bound" }
              : p,
          );
          return { action: "saved" as const, base_url, mask: "sk-****2222" };
        })
        .mockImplementationOnce(async (_: string, base_url: string) => ({
          action: "draft" as const,
          draft_id: "d-ai",
          mask: "sk-****ai11",
          base_url,
        }));

      const app = mountSettings();
      await app.settle();
      await press(app, "Kimi");
      await press(app, "更换 Key");
      await press(app, "国际站 (.ai)");
      await press(app, "临时测试 Key");
      await press(app, "保存配置");
      await press(app, "放弃临时 Key，恢复原地址与模型");
      await press(app, "获取模型");
      await press(app, "设为当前");

      expect(providers[1].active).toBe(false);
      expect(textOf(app.tree)).toContain("不在当前账号可用列表里");
      app.unmount();
    }

    // Round 3 Blocker 2：commitDraftApiKey 成功写入 k2，但后续 saveProvider 失败（settings 仍留 k1-only），切页往返后再拉目录点「设为当前」仍拦截 k1-only
    {
      vi.clearAllMocks();
      ipcMock.hotkeyList.mockResolvedValue([]);
      ipcMock.discardDraftApiKey.mockResolvedValue(undefined);
      let providers = makeProviders({
        deepseek: { active: true },
        kimi: {
          active: false,
          base_url: CN,
          model: "k1-only",
          key_masked: "sk-****1111",
          key_base_url: CN,
          key_status: "bound",
        },
      });
      ipcMock.listProviders.mockImplementation(async () => providers);
      ipcMock.commitDraftApiKey.mockImplementation(async (_: string, base_url: string) => {
        providers = providers.map((p) =>
          p.id === "kimi"
            ? { ...p, base_url, key_base_url: base_url, key_masked: "sk-****2222", key_status: "bound" }
            : p,
        );
        return { mask: "sk-****2222", base_url };
      });
      ipcMock.saveProvider.mockRejectedValueOnce(new Error("settings write failed"));
      ipcMock.setActiveProvider.mockImplementation(async (id: string) => {
        providers = providers.map((p) => ({ ...p, active: p.id === id }));
      });
      ipcMock.fetchProviderModels.mockImplementation(async (id: string, f?: { draftId?: string | null }) => ({
        models: [
          id === "deepseek"
            ? "deepseek-chat"
            : f?.draftId === "d-k2" || providers[1].key_masked === "sk-****2222"
              ? "k2-only"
              : "k1-only",
        ],
        latency_ms: 4,
      }));
      ipcMock.promptApiKey.mockResolvedValueOnce({
        action: "draft",
        draft_id: "d-k2",
        mask: "sk-****2222",
        base_url: CN,
      });

      const app = mountSettings();
      await app.settle();
      await press(app, "Kimi");
      await press(app, "临时测试 Key");
      (findAll(app.tree, (e) => e.props.role === "option" && textOf(e) === "k2-only")[0].props.onClick as () => void)();
      await app.settle();

      await press(app, "保存配置");
      await press(app, "保存临时 Key 并保存配置");
      expect(textOf(app.tree)).toContain("settings write failed");

      // 切页往返：settings 仍残留 k1-only，但 unconfirmedSavedRef 记着 kimi 已换号，绝不能洗白成 saved
      await press(app, "DeepSeek");
      await press(app, "Kimi");
      await press(app, "设为当前");

      expect(providers[1].active).toBe(false);
      expect(textOf(app.tree)).toContain("不在当前账号可用列表里");
      app.unmount();
    }
  });
});
