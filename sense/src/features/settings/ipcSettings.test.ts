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
import ipcSource from "../../lib/ipc.ts?raw";

describe("设置页 IPC 契约与密钥隔离守卫", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    invokeMock.mockResolvedValue({ models: [], latency_ms: 0 });
  });

  it("前端 IPC 不暴露明文 set_api_key，也不向 fetch_provider_models / test_connection 传明文 key", () => {
    expect(ipcSource).not.toContain('"set_api_key"');
    expect(ipcSource).toContain('"prompt_api_key"');
    expect(ipcSource).toContain('"commit_draft_api_key"');
    expect(ipcSource).toContain('"discard_draft_api_key"');
    expect(ipcSource).toContain('"confirm_legacy_api_key"');
  });

  it("confirmLegacyApiKey 按当前确认地址透传给 Rust", async () => {
    await api.confirmLegacyApiKey("kimi", "https://api.moonshot.ai/v1");
    expect(invokeMock).toHaveBeenLastCalledWith("confirm_legacy_api_key", {
      id: "kimi",
      baseUrl: "https://api.moonshot.ai/v1",
    });
  });

  it("显式传入空串或空白 baseUrl 时原样交给 Rust 校验，绝不强转为 null 回退旧地址", async () => {
    await api.fetchProviderModels("kimi", { baseUrl: "", draftId: "draft-123" });
    expect(invokeMock).toHaveBeenLastCalledWith("fetch_provider_models", {
      id: "kimi",
      baseUrl: "",
      draftId: "draft-123",
    });

    await api.fetchProviderModels("kimi", { baseUrl: "   ", draftId: "   " });
    expect(invokeMock).toHaveBeenLastCalledWith("fetch_provider_models", {
      id: "kimi",
      baseUrl: "   ",
      draftId: null,
    });
  });

  it("未传 baseUrl 时传 null（使用已保存地址）；正常地址与 draftId 原样传递", async () => {
    await api.fetchProviderModels("kimi");
    expect(invokeMock).toHaveBeenLastCalledWith("fetch_provider_models", {
      id: "kimi",
      baseUrl: null,
      draftId: null,
    });

    await api.fetchProviderModels("kimi", { baseUrl: "https://api.moonshot.ai/v1", draftId: "draft-abc" });
    expect(invokeMock).toHaveBeenLastCalledWith("fetch_provider_models", {
      id: "kimi",
      baseUrl: "https://api.moonshot.ai/v1",
      draftId: "draft-abc",
    });
  });
});
