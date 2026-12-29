import { beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({
  invoke: invokeMock,
  Channel: class {},
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(),
}));

import { api } from "../../lib/ipc";

describe("api.fetchProviderModels 参数透传守卫", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    invokeMock.mockResolvedValue({ models: [], latency_ms: 0 });
  });

  it("显式传入空串或空白 baseUrl 时原样交给 Rust 校验，绝不强转为 null 回退旧地址", async () => {
    await api.fetchProviderModels("kimi", { baseUrl: "", key: "sk-new" });
    expect(invokeMock).toHaveBeenLastCalledWith("fetch_provider_models", {
      id: "kimi",
      baseUrl: "",
      key: "sk-new",
    });

    await api.fetchProviderModels("kimi", { baseUrl: "   ", key: "   " });
    expect(invokeMock).toHaveBeenLastCalledWith("fetch_provider_models", {
      id: "kimi",
      baseUrl: "   ",
      key: null,
    });
  });

  it("未传 baseUrl 时传 null（使用已保存地址）；正常地址原样传递", async () => {
    await api.fetchProviderModels("kimi");
    expect(invokeMock).toHaveBeenLastCalledWith("fetch_provider_models", {
      id: "kimi",
      baseUrl: null,
      key: null,
    });

    await api.fetchProviderModels("kimi", { baseUrl: "https://api.moonshot.ai/v1" });
    expect(invokeMock).toHaveBeenLastCalledWith("fetch_provider_models", {
      id: "kimi",
      baseUrl: "https://api.moonshot.ai/v1",
      key: null,
    });
  });
});
