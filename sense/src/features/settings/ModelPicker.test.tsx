import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { ModelPicker, type ModelPickerProps } from "./ModelPicker";
import modelPickerSource from "./ModelPicker.tsx?raw";
import settingsViewSource from "./SettingsView.tsx?raw";

function makeProps(over: Partial<ModelPickerProps> = {}): ModelPickerProps {
  return {
    model: "kimi-k3.2-flash",
    onChange: () => {},
    models: [],
    fetched: false,
    loading: false,
    error: null,
    open: false,
    onOpenChange: () => {},
    onRefresh: () => {},
    needsKeyHint: false,
    ...over,
  };
}

describe("ModelPicker 渲染与边界守卫", () => {
  it("不用原生 <select>，且设置页彻底移除 WebView 明文密码输入框（遵循 Key 永不进 WebView 红线）", () => {
    const stripComments = (src: string) => src.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/.*$/gm, "");
    expect(stripComments(modelPickerSource)).not.toMatch(/<select[\s>]/);
    expect(stripComments(settingsViewSource)).not.toMatch(/<select[\s>]/);
    expect(stripComments(settingsViewSource)).not.toMatch(/type="password"/);
    expect(stripComments(settingsViewSource)).toContain("api.promptApiKey");
  });

  it("未拉取且未填 Key 时展示提示和「获取模型」按钮", () => {
    const html = renderToStaticMarkup(<ModelPicker {...makeProps({ needsKeyHint: true })} />);
    expect(html).toContain("获取模型");
    expect(html).toContain("请先为当前地址输入并保存");
    expect(html).not.toContain("选择模型");
  });

  it("展开时展示服务商返回的全部模型（不按当前模型名过滤），高亮当前已选模型并标明临时 Key 预览态", () => {
    const models = ["kimi-k3", "kimi-k3.1-pro", "kimi-k3.1-pro-highspeed", "kimi-k3.2-flash"];
    const html = renderToStaticMarkup(
      <ModelPicker {...makeProps({ models, fetched: true, open: true, model: "kimi-k3.2-flash" })} />,
    );
    expect(html).toContain("共 4 个可用");
    expect(html).toContain("收起列表 ▴");
    expect(html).toContain("刷新模型");
    expect(html.match(/role="option"/g)).toHaveLength(4);
    for (const id of models) {
      expect(html).toContain(id);
    }
    expect(html).toContain('aria-selected="true"');
    expect(html).toContain("✓ 当前");
    expect(html).not.toContain('aria-label="筛选模型"');

    const draftHtml = renderToStaticMarkup(
      <ModelPicker {...makeProps({ models, fetched: true, open: true, catalogSource: "draft" })} />,
    );
    expect(draftHtml).toContain("临时 Key 预览 · 共 4 个可用");
  });

  it("模型超过 6 个（如通义千问 / OpenRouter）时显示搜索筛选框与常驻滚动条", () => {
    const models = Array.from({ length: 10 }, (_, idx) => `provider/model-${idx + 1}`);
    const html = renderToStaticMarkup(
      <ModelPicker {...makeProps({ models, fetched: true, open: true, model: models[0] })} />,
    );
    expect(html).toContain('aria-label="筛选模型"');
    expect(html).toContain("筛选模型（共 10 个）");
    expect(html).toContain("[&amp;::-webkit-scrollbar]");
    expect(html.match(/role="option"/g)).toHaveLength(10);
  });

  it("disabled=true 时锁定模型输入框与列表选项，防止保存/切换期间被中途改写", () => {
    const models = ["kimi-k3", "kimi-k3.1-pro"];
    const html = renderToStaticMarkup(
      <ModelPicker {...makeProps({ models, fetched: true, open: true, disabled: true })} />,
    );
    expect(html).toMatch(/aria-label="模型"[^>]*disabled=""|disabled=""[^>]*aria-label="模型"/);
    expect(html.match(/role="option"[^>]*disabled=""|disabled=""[^>]*role="option"/g)).toHaveLength(2);
  });

  it("当前模型不在服务端列表里时给出柔和提示；拉取失败时以 alert 告知并保留手动输入", () => {
    const missing = renderToStaticMarkup(
      <ModelPicker
        {...makeProps({
          models: ["kimi-k3.1-pro", "kimi-k3.2-flash"],
          fetched: true,
          model: "kimi-k2.5",
        })}
      />,
    );
    expect(missing).toContain("当前模型不在服务商返回列表里");

    const failed = renderToStaticMarkup(
      <ModelPicker {...makeProps({ error: "Key 无效或已过期" })} />,
    );
    expect(failed).toContain('role="alert"');
    expect(failed).toContain("获取模型列表失败：Key 无效或已过期（仍可手动输入模型名）");
  });
});
