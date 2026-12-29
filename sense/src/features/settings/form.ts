export function normalizeBaseUrl(url: string): string {
  return url.trim().replace(/\/+$/, "");
}

/** 表单里的值和已保存的配置不一样吗。「测试连接」据此注明「测的是还没保存的值」。 */
export function isUnsavedForm(
  saved: { base_url: string; model: string },
  form: { baseUrl: string; model: string; key: string },
): boolean {
  return (
    normalizeBaseUrl(form.baseUrl) !== normalizeBaseUrl(saved.base_url) ||
    form.model.trim() !== saved.model ||
    form.key.trim() !== ""
  );
}

/** Kimi 官方的两个独立区域接入点（中国站与国际站的 API Key 互不通用）。 */
export const KIMI_ENDPOINTS = [
  { label: "中国站 (.cn)", baseUrl: "https://api.moonshot.cn/v1" },
  { label: "国际站 (.ai)", baseUrl: "https://api.moonshot.ai/v1" },
] as const;

export function modelCacheKey(providerId: string, baseUrl: string): string {
  return `${providerId}\n${normalizeBaseUrl(baseUrl)}`;
}

/** 过滤服务商返回的模型列表：关键词为空时返回全部，否则大小写不敏感子串匹配。 */
export function filterModels(models: readonly string[], query: string): string[] {
  const needle = query.trim().toLowerCase();
  if (!needle) return [...models];
  return models.filter((item) => item.toLowerCase().includes(needle));
}

/** 模型列表展开时按 Esc 只收起列表，不退出设置页（输入法组字期间不拦截）。 */
export function modelPickerEscHandler(closePicker: () => void) {
  return (event: KeyboardEvent) => {
    if (event.isComposing || event.keyCode === 229) return;
    if (event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    event.stopImmediatePropagation?.();
    closePicker();
  };
}
