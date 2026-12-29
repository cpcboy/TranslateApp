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
  it("不用原生 <select>（避免 macOS 无边框窗口失焦自动隐藏）且 Key 不进 React state", () => {
    const stripComments = (src: string) => src.replace(/\/\*[\s\S]*?\*\//g, "").replace(/\/\/.*$/gm, "");
    expect(stripComments(modelPickerSource)).not.toMatch(/<select[\s>]/);
    expect(stripComments(settingsViewSource)).not.toMatch(/<select[\s>]/);
    expect(settingsViewSource).toContain("const keyRef = useRef<HTMLInputElement>(null);");
    expect(settingsViewSource).not.toMatch(/useState\([^)]*key[^)]*\)/i);
  });

  it("未拉取且未填 Key 时展示提示和「获取模型」按钮", () => {
    const html = renderToStaticMarkup(<ModelPicker {...makeProps({ needsKeyHint: true })} />);
    expect(html).toContain("获取模型");
    expect(html).toContain("填写并保存 API Key 后自动拉取全部可用模型");
    expect(html).not.toContain("选择模型");
  });

  it("展开时展示服务商返回的全部模型（不按当前模型名过滤），高亮当前已选模型", () => {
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
