// 真的 SettingsView + 真的 ModelPicker，跑在最小 hooks 运行时上，验证 Kimi 接入与全量模型选择交互闭环。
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
  setApiKey: vi.fn(),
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
      active: true,
    },
    {
      id: "kimi",
      label: "Kimi",
      base_url: "https://api.moonshot.cn/v1",
      model: "kimi-k3.2-flash",
      requires_key: true,
      key_masked: null,
      active: false,
    },
    {
      id: "ollama",
      label: "Ollama（本地）",
      base_url: "http://127.0.0.1:11434/v1",
      model: "qwen2.5:7b",
      requires_key: false,
      key_masked: null,
      active: false,
    },
  ];
  return base.map((item) => ({ ...item, ...(over[item.id] ?? {}) }));
}

function mountSettings() {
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
    for (let i = 0; i < 8; i++) {
      await Promise.resolve();
      await Promise.resolve();
      if (rt.dirty) renderOnce();
    }
  };
  renderOnce();
  return {
    get tree() {
      return tree;
    },
    renderOnce,
    settle,
  };
}

describe("SettingsView 运行时：Kimi API Key 与全量模型选择", () => {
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
  });

  it("保存 Kimi Key 后自动拉取全部模型，改选模型并点「设为当前」会先保存模型再切换服务商", async () => {
    let providers = makeProviders();
    ipcMock.listProviders.mockImplementation(async () => providers);
    ipcMock.fetchProviderModels.mockImplementation(async (id: string) => {
      if (id === "deepseek") return { models: ["deepseek-chat", "deepseek-reasoner"], latency_ms: 42 };
      if (id === "kimi") {
        return {
          models: ["kimi-k3", "kimi-k3.1-pro", "kimi-k3.1-pro-highspeed", "kimi-k3.2-flash"],
          latency_ms: 68,
        };
      }
      return { models: [], latency_ms: 10 };
    });
    ipcMock.setApiKey.mockImplementation(async (id: string) => {
      providers = providers.map((p) => (p.id === id ? { ...p, key_masked: "sk-****kimi" } : p));
      return "sk-****kimi";
    });
    ipcMock.saveProvider.mockImplementation(async (id: string, baseUrl: string, model: string) => {
      providers = providers.map((p) => (p.id === id ? { ...p, base_url: baseUrl, model } : p));
    });
    ipcMock.setActiveProvider.mockImplementation(async (id: string) => {
      providers = providers.map((p) => ({ ...p, active: p.id === id }));
    });

    const app = mountSettings();
    await app.settle();

    // 初始在 DeepSeek（已填 Key），自动拉取 DeepSeek 模型
    expect(ipcMock.fetchProviderModels).toHaveBeenCalledWith("deepseek", {
      baseUrl: "https://api.deepseek.com/v1",
      key: "",
    });

    // 切到 Kimi：显示中国站/国际站按钮，因尚未填 Key 不擅自发模型请求
    (findButton(app.tree, "Kimi")!.props.onClick as () => void)();
    await app.settle();
    expect(findButton(app.tree, "中国站 (.cn)")).not.toBeNull();
    expect(findButton(app.tree, "国际站 (.ai)")).not.toBeNull();
    expect(ipcMock.fetchProviderModels).toHaveBeenCalledTimes(1);

    // 往 DOM keyRef 写入明文 Key（不进 state）并点「保存 Key」
    const keyInput = findAll(app.tree, (el) => el.type === "input" && el.props["aria-label"] === "API Key")[0];
    const keyRef = keyInput.props.ref as { current: { value: string } | null };
    keyRef.current = { value: "sk-kimi-secret-1234" };
    (keyInput.props.onChange as (ev: { currentTarget: { value: string } }) => void)({
      currentTarget: { value: "sk-kimi-secret-1234" },
    });
    await app.settle();

    (findButton(app.tree, "保存 Key")!.props.onClick as () => void)();
    await app.settle();

    expect(ipcMock.setApiKey).toHaveBeenCalledWith("kimi", "sk-kimi-secret-1234");
    expect(keyRef.current.value).toBe("");
    expect(ipcMock.fetchProviderModels).toHaveBeenCalledWith("kimi", {
      baseUrl: "https://api.moonshot.cn/v1",
      key: "",
    });

    // 点开模型列表并改选 kimi-k3.1-pro
    (findButton(app.tree, "选择模型")!.props.onClick as () => void)();
    await app.settle();
    const options = findAll(app.tree, (el) => el.props.role === "option");
    expect(options.map((el) => textOf(el))).toEqual([
      "kimi-k3",
      "kimi-k3.1-pro",
      "kimi-k3.1-pro-highspeed",
      "kimi-k3.2-flash✓ 当前",
    ]);

    const proOption = options.find((el) => textOf(el) === "kimi-k3.1-pro")!;
    (proOption.props.onClick as () => void)();
    await app.settle();

    // 表单已变化，点「设为当前」应先保存新模型再激活 Kimi
    expect(findButton(app.tree, "保存配置 *")).not.toBeNull();
    (findButton(app.tree, "设为当前")!.props.onClick as () => void)();
    await app.settle();

    expect(ipcMock.saveProvider).toHaveBeenCalledWith("kimi", "https://api.moonshot.cn/v1", "kimi-k3.1-pro");
    expect(ipcMock.setActiveProvider).toHaveBeenCalledWith("kimi");
    expect(studyMock.forgetStudyNotes).toHaveBeenCalledTimes(1);
  });

  it("测试连接发现模型不在列表时回填全部可用模型并自动展开选择器", async () => {
    ipcMock.listProviders.mockResolvedValue(
      makeProviders({
        kimi: { key_masked: "sk-****abcd", model: "deprecated-model" },
      }),
    );
    ipcMock.fetchProviderModels.mockResolvedValue({ models: [], latency_ms: 20 });
    ipcMock.testConnection.mockResolvedValue({
      ok: false,
      model: "deprecated-model",
      latency_ms: 55,
      message: "连上了，但服务端没有 `deprecated-model` 这个模型。",
      models: ["kimi-k3.1-pro", "kimi-k3.2-flash"],
    });

    const app = mountSettings();
    await app.settle();
    (findButton(app.tree, "Kimi")!.props.onClick as () => void)();
    await app.settle();

    (findButton(app.tree, "测试连接")!.props.onClick as () => void)();
    await app.settle();

    const options = findAll(app.tree, (el) => el.props.role === "option");
    expect(options.map((el) => textOf(el))).toEqual(["kimi-k3.1-pro", "kimi-k3.2-flash"]);
  });

  it("快速切换服务商时丢弃旧服务商晚到的模型列表响应（不串台）", async () => {
    ipcMock.listProviders.mockResolvedValue(
      makeProviders({
        kimi: { key_masked: "sk-****abcd" },
      }),
    );

    let resolveDeepseek!: (v: { models: string[]; latency_ms: number }) => void;
    let resolveKimi!: (v: { models: string[]; latency_ms: number }) => void;
    ipcMock.fetchProviderModels.mockImplementation((id: string) => {
      if (id === "deepseek") {
        return new Promise((resolve) => {
          resolveDeepseek = resolve;
        });
      }
      return new Promise((resolve) => {
        resolveKimi = resolve;
      });
    });

    const app = mountSettings();
    await app.settle();

    // DeepSeek 请求还在飞，立刻切到 Kimi
    (findButton(app.tree, "Kimi")!.props.onClick as () => void)();
    await app.settle();

    // Kimi 先回来，DeepSeek 晚到
    resolveKimi({ models: ["kimi-k3.2-flash"], latency_ms: 40 });
    await app.settle();
    resolveDeepseek({ models: ["deepseek-chat"], latency_ms: 999 });
    await app.settle();

    (findButton(app.tree, "选择模型")!.props.onClick as () => void)();
    await app.settle();
    const options = findAll(app.tree, (el) => el.props.role === "option");
    expect(options.map((el) => textOf(el))).toEqual(["kimi-k3.2-flash✓ 当前"]);
  });

  it("切换 Kimi 国际站 (.ai) 会更新 Base URL 并自动拉取新接入点的模型列表", async () => {
    ipcMock.listProviders.mockResolvedValue(
      makeProviders({
        kimi: { key_masked: "sk-****intl" },
      }),
    );
    ipcMock.fetchProviderModels.mockImplementation(async (_id: string, form?: { baseUrl?: string }) => {
      if (form?.baseUrl === "https://api.moonshot.ai/v1") {
        return { models: ["kimi-k3.2-flash", "kimi-k3.1-pro"], latency_ms: 88 };
      }
      return { models: ["kimi-k3.2-flash"], latency_ms: 50 };
    });

    const app = mountSettings();
    await app.settle();
    (findButton(app.tree, "Kimi")!.props.onClick as () => void)();
    await app.settle();

    (findButton(app.tree, "国际站 (.ai)")!.props.onClick as () => void)();
    await app.settle();

    expect(ipcMock.fetchProviderModels).toHaveBeenCalledWith("kimi", {
      baseUrl: "https://api.moonshot.ai/v1",
      key: "",
    });
    expect(textOf(app.tree)).toContain("共 2 个可用");
  });

  it("清空 Base URL 后点「获取模型」把空串透传给后端校验，失败时不缓存也不打开列表", async () => {
    ipcMock.listProviders.mockResolvedValue(
      makeProviders({
        kimi: { key_masked: "sk-****cn" },
      }),
    );
    ipcMock.fetchProviderModels.mockImplementation(async (_id: string, form?: { baseUrl?: string }) => {
      if (!form?.baseUrl?.trim()) {
        throw new Error("base_url 不能为空");
      }
      return { models: ["kimi-k3.2-flash"], latency_ms: 30 };
    });

    const app = mountSettings();
    await app.settle();
    (findButton(app.tree, "Kimi")!.props.onClick as () => void)();
    await app.settle();

    const baseInput = findAll(app.tree, (el) => el.type === "input" && el.props.id === "sense-base-url")[0];
    (baseInput.props.onChange as (ev: { currentTarget: { value: string } }) => void)({
      currentTarget: { value: "   " },
    });
    await app.settle();

    (findButton(app.tree, "获取模型")!.props.onClick as () => void)();
    await app.settle();

    expect(ipcMock.fetchProviderModels).toHaveBeenLastCalledWith("kimi", {
      baseUrl: "   ",
      key: "",
    });
    expect(textOf(app.tree)).toContain("获取模型列表失败：base_url 不能为空");
    expect(findAll(app.tree, (el) => el.props.role === "listbox")).toHaveLength(0);
  });

  it("模型列表展开时刷新返回 0 个模型会收起并卸载 Esc 监听（不再吞掉下一次 Esc）", async () => {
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
    let emptyNext = false;
    ipcMock.fetchProviderModels.mockImplementation(async () => ({
      models: emptyNext ? [] : ["deepseek-chat", "deepseek-reasoner"],
      latency_ms: 20,
    }));

    const app = mountSettings();
    await app.settle();

    (findButton(app.tree, "选择模型")!.props.onClick as () => void)();
    await app.settle();
    expect(listeners.size).toBe(1);

    emptyNext = true;
    (findButton(app.tree, "刷新模型")!.props.onClick as () => void)();
    await app.settle();

    expect(findAll(app.tree, (el) => el.props.role === "listbox")).toHaveLength(0);
    expect(listeners.size).toBe(0);
  });

  it("保存 Key 等待钥匙串期间禁用服务商切换按钮，避免切 tab 串改状态", async () => {
    ipcMock.listProviders.mockResolvedValue(makeProviders());
    ipcMock.fetchProviderModels.mockResolvedValue({ models: ["deepseek-chat"], latency_ms: 15 });
    let finishSetKey!: (mask: string) => void;
    ipcMock.setApiKey.mockImplementation(
      () =>
        new Promise<string>((resolve) => {
          finishSetKey = resolve;
        }),
    );

    const app = mountSettings();
    await app.settle();
    (findButton(app.tree, "Kimi")!.props.onClick as () => void)();
    await app.settle();

    const keyInput = findAll(app.tree, (el) => el.type === "input" && el.props["aria-label"] === "API Key")[0];
    const keyRef = keyInput.props.ref as { current: { value: string } | null };
    keyRef.current = { value: "sk-kimi-wait-1234" };
    (keyInput.props.onChange as (ev: { currentTarget: { value: string } }) => void)({
      currentTarget: { value: "sk-kimi-wait-1234" },
    });
    await app.settle();

    (findButton(app.tree, "保存 Key")!.props.onClick as () => void)();
    await app.settle();

    expect(findButton(app.tree, "DeepSeek")!.props.disabled).toBe(true);
    finishSetKey("sk-****1234");
    await app.settle();
    expect(findButton(app.tree, "DeepSeek")!.props.disabled).toBe(false);
  });
});
