import { describe, expect, it, vi } from "vitest";
import {
  filterModels,
  isKeyBoundToUrl,
  isUnsavedForm,
  KIMI_ENDPOINTS,
  modelCacheKey,
  modelPickerEscHandler,
  normalizeBaseUrl,
} from "./form";

const saved = { base_url: "https://api.deepseek.com/v1", model: "deepseek-chat" };

describe("测试连接：表单和已保存的配置有没有区别", () => {
  it("一样就不注明（尾部斜杠、空白不算区别）", () => {
    expect(isUnsavedForm(saved, { baseUrl: "https://api.deepseek.com/v1/", model: " deepseek-chat ", key: "" })).toBe(false);
  });

  it("地址、模型、新填的 Key 任何一个不同都要注明", () => {
    expect(isUnsavedForm(saved, { baseUrl: "https://gateway.example.com/v1", model: "deepseek-chat", key: "" })).toBe(true);
    expect(isUnsavedForm(saved, { baseUrl: saved.base_url, model: "other", key: "" })).toBe(true);
    expect(isUnsavedForm(saved, { baseUrl: saved.base_url, model: saved.model, key: "sk-new" })).toBe(true);
  });
});

describe("模型列表与地址绑定辅助函数", () => {
  it("normalizeBaseUrl 规整大小写主机、默认端口、片段与末尾斜杠，modelCacheKey 区分服务商、接入点与账号版本", () => {
    expect(normalizeBaseUrl(" HTTPS://API.Moonshot.CN:443/v1///#frag ")).toBe("https://api.moonshot.cn/v1");
    expect(modelCacheKey("kimi", "https://api.moonshot.cn/v1/", 2)).toBe("kimi\nhttps://api.moonshot.cn/v1\n2");
    expect(modelCacheKey("kimi", "https://api.moonshot.cn/v1", 0)).not.toBe(
      modelCacheKey("kimi", "https://api.moonshot.cn/v1", 1),
    );
    expect(modelCacheKey("kimi", "https://api.moonshot.cn/v1", 0)).not.toBe(
      modelCacheKey("kimi", "https://api.moonshot.ai/v1", 0),
    );
  });

  it("isKeyBoundToUrl 严格区分不同区域与网关路径", () => {
    const provider = {
      key_masked: "sk-****1111",
      key_base_url: "https://api.moonshot.cn/v1",
      base_url: "https://api.moonshot.cn/v1",
    };
    expect(isKeyBoundToUrl(provider, "https://api.moonshot.cn/v1/")).toBe(true);
    expect(isKeyBoundToUrl(provider, "https://api.moonshot.ai/v1")).toBe(false);
    expect(
      isKeyBoundToUrl(
        {
          key_masked: "sk-****1111",
          key_base_url: "https://gw.example/team-a/v1",
          base_url: "https://gw.example/team-a/v1",
        },
        "https://gw.example/team-b/v1",
      ),
    ).toBe(false);
    expect(isKeyBoundToUrl({ key_masked: null, key_base_url: null, base_url: "https://api.moonshot.cn/v1" }, "https://api.moonshot.cn/v1")).toBe(false);
    // 旧版升级记录（有 key_masked 但没有显式 key_base_url）绝不靠 base_url 猜测已绑定
    expect(
      isKeyBoundToUrl(
        { key_masked: "sk-****old1", key_base_url: null, base_url: "https://api.moonshot.cn/v1" },
        "https://api.moonshot.cn/v1",
      ),
    ).toBe(false);
    // 显式非 bound 状态（legacy_unconfirmed / conflict / damaged）一律判未绑定
    for (const key_status of ["legacy_unconfirmed", "conflict", "damaged"] as const) {
      expect(
        isKeyBoundToUrl(
          {
            key_masked: "sk-****1111",
            key_base_url: "https://api.moonshot.cn/v1",
            key_status,
            base_url: "https://api.moonshot.cn/v1",
          },
          "https://api.moonshot.cn/v1",
        ),
      ).toBe(false);
    }
  });

  it("KIMI_ENDPOINTS 包含中国站与国际站两个官方接入点", () => {
    expect(KIMI_ENDPOINTS.map((e) => e.baseUrl)).toEqual([
      "https://api.moonshot.cn/v1",
      "https://api.moonshot.ai/v1",
    ]);
  });

  it("filterModels 空关键词返回全部，有关键词时大小写不敏感子串匹配", () => {
    const models = ["kimi-k3", "kimi-k3.1-pro", "kimi-k3.1-pro-highspeed", "kimi-k3.2-flash"];
    expect(filterModels(models, "")).toEqual(models);
    expect(filterModels(models, "   ")).toEqual(models);
    expect(filterModels(models, "PRO")).toEqual(["kimi-k3.1-pro", "kimi-k3.1-pro-highspeed"]);
    expect(filterModels(models, "flash")).toEqual(["kimi-k3.2-flash"]);
    expect(filterModels(models, "nonexistent")).toEqual([]);
  });

  it("modelPickerEscHandler 只拦截非 IME 的 Escape 并阻止冒泡", () => {
    const close = vi.fn();
    const handler = modelPickerEscHandler(close);

    const makeEvent = (over: Partial<KeyboardEvent>) => {
      const preventDefault = vi.fn();
      const stopPropagation = vi.fn();
      const stopImmediatePropagation = vi.fn();
      const ev = {
        key: "Escape",
        isComposing: false,
        keyCode: 27,
        preventDefault,
        stopPropagation,
        stopImmediatePropagation,
        ...over,
      } as unknown as KeyboardEvent;
      return { ev, preventDefault, stopPropagation, stopImmediatePropagation };
    };

    const composing = makeEvent({ isComposing: true });
    handler(composing.ev);
    expect(close).not.toHaveBeenCalled();

    const ime229 = makeEvent({ keyCode: 229 });
    handler(ime229.ev);
    expect(close).not.toHaveBeenCalled();

    const enter = makeEvent({ key: "Enter" });
    handler(enter.ev);
    expect(close).not.toHaveBeenCalled();

    const esc = makeEvent({});
    handler(esc.ev);
    expect(close).toHaveBeenCalledTimes(1);
    expect(esc.preventDefault).toHaveBeenCalledTimes(1);
    expect(esc.stopPropagation).toHaveBeenCalledTimes(1);
    expect(esc.stopImmediatePropagation).toHaveBeenCalledTimes(1);
  });
});
