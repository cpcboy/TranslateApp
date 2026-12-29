export function normalizeBaseUrl(url: string): string {
  const trimmed = url.trim();
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol === "http:" || parsed.protocol === "https:") {
      parsed.hash = "";
      return parsed.href.replace(/\/+$/, "");
    }
  } catch {
    /* 非完整 URL 时保留简单规整 */
  }
  return trimmed.replace(/\/+$/, "");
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

/** 已保存的 API Key 是否经显式确认严格绑定到当前显示的 `baseUrl`（旧版未确认、冲突、损坏或不同区域/网关路径一律视为未绑定）。 */
export function isKeyBoundToUrl(
  saved: {
    key_masked: string | null;
    key_base_url?: string | null;
    key_status?: "none" | "bound" | "legacy_unconfirmed" | "conflict" | "damaged";
    base_url: string;
  },
  baseUrl: string,
): boolean {
  if (saved.key_status !== undefined && saved.key_status !== "bound") return false;
  if (!saved.key_masked) return false;
  const bound = normalizeBaseUrl(saved.key_base_url ?? "");
  const current = normalizeBaseUrl(baseUrl);
  return bound !== "" && bound === current;
}

/** Kimi 官方的两个独立区域接入点（中国站与国际站的 API Key 互不通用）。 */
export const KIMI_ENDPOINTS = [
  { label: "中国站 (.cn)", baseUrl: "https://api.moonshot.cn/v1" },
  { label: "国际站 (.ai)", baseUrl: "https://api.moonshot.ai/v1" },
] as const;

/** 以非敏感账号版本号隔离不同账号的已保存模型缓存。 */
export function modelCacheKey(providerId: string, baseUrl: string, accountRev = 0): string {
  return `${providerId}\n${normalizeBaseUrl(baseUrl)}\n${accountRev}`;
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
