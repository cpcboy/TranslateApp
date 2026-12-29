import { useEffect, useMemo, useState } from "react";
import { cn } from "../../lib/cn";
import { filterModels } from "./form";

/**
 * 与 TargetPicker 一致的常驻细滚动条：macOS WebKit 的默认叠加滚动条平时隐藏，
 * 模型较多（如通义千问 / OpenRouter 数百个模型）时用户一眼就能看出可滚动。
 */
const VISIBLE_SCROLLBAR =
  "[&::-webkit-scrollbar]:w-2.5 [&::-webkit-scrollbar-track]:bg-transparent [&::-webkit-scrollbar-thumb]:rounded-[5px] " +
  "[&::-webkit-scrollbar-thumb]:border-2 [&::-webkit-scrollbar-thumb]:border-transparent " +
  "[&::-webkit-scrollbar-thumb]:bg-[rgba(248,246,241,0.4)] [&::-webkit-scrollbar-thumb]:bg-clip-content";

export type ModelPickerProps = {
  model: string;
  onChange: (value: string) => void;
  models: readonly string[];
  fetched: boolean;
  loading: boolean;
  error: string | null;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onRefresh: () => void;
  needsKeyHint: boolean;
  disabled?: boolean;
};

/**
 * 模型输入 + 服务商全量模型选择器。
 *
 * 与 TargetPicker 同理：
 * 1. 不用原生 `<select>`：macOS 无边框窗口打开系统下拉框会失焦隐藏；
 * 2. 展开在文档流内（非悬浮浮层），兼容 CSS `zoom` 缩放，不会被外层滚动容器裁切；
 * 3. 输入框与下拉列表解耦：展开时默认展示服务商返回的**全部**模型，不按当前已填模型名过滤掉其他选项。
 */
export function ModelPicker({
  model,
  onChange,
  models,
  fetched,
  loading,
  error,
  open,
  onOpenChange,
  onRefresh,
  needsKeyHint,
  disabled = false,
}: ModelPickerProps) {
  const [filter, setFilter] = useState("");

  useEffect(() => {
    if (!open) setFilter("");
  }, [open]);

  const currentModel = model.trim();
  const visibleModels = useMemo(() => filterModels(models, filter), [models, filter]);
  const showSearch = models.length > 6;
  const currentMissing = fetched && models.length > 0 && currentModel !== "" && !models.includes(currentModel);

  return (
    <div className="rounded-lg border border-line px-4 py-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <span className="text-[13.5px] tracking-[0.08em] text-muted">模型</span>
          {loading ? (
            <span className="text-[13px] text-subtle">正在拉取模型列表…</span>
          ) : fetched && models.length > 0 ? (
            <span className="font-mono text-[13px] text-subtle">共 {models.length} 个可用</span>
          ) : fetched ? (
            <span className="text-[13px] text-subtle">服务端未返回模型列表</span>
          ) : null}
        </div>

        <div className="flex items-center gap-1.5">
          {models.length > 0 && (
            <button
              type="button"
              disabled={disabled}
              aria-expanded={open}
              onClick={() => onOpenChange(!open)}
              className={cn(
                "rounded-md border px-2.5 py-1 text-[13px] disabled:opacity-60",
                open
                  ? "border-acc/60 bg-[rgba(255,82,48,0.12)] text-paper"
                  : "border-line text-muted hover:border-line-strong hover:text-paper",
              )}
            >
              {open ? "收起列表 ▴" : "选择模型 ▾"}
            </button>
          )}
          <button
            type="button"
            disabled={loading || disabled}
            onClick={onRefresh}
            className="rounded-md border border-line px-2.5 py-1 text-[13px] text-muted hover:border-line-strong hover:text-paper disabled:opacity-60"
          >
            {loading ? "拉取中…" : fetched ? "刷新模型" : "获取模型"}
          </button>
        </div>
      </div>

      <div className="relative mt-2">
        <input
          value={model}
          onChange={(event) => onChange(event.currentTarget.value)}
          spellCheck={false}
          aria-label="模型"
          className="w-full bg-transparent font-mono text-[16px] text-paper focus:outline-none"
        />
        {/* 自绘占位符：WKWebView 里 input 的 placeholder 渲染不出中文 */}
        {model.length === 0 && (
          <span
            aria-hidden="true"
            className="pointer-events-none absolute inset-y-0 left-0 flex items-center font-mono text-[16px] text-subtle"
          >
            输入或从服务商列表选择模型
          </span>
        )}
      </div>

      {error ? (
        <p role="alert" className="mt-2 text-[13px] leading-relaxed text-[#f6b09b]">
          获取模型列表失败：{error}（仍可手动输入模型名）
        </p>
      ) : currentMissing ? (
        <p className="mt-2 text-[13px] leading-relaxed text-[#f0b45e]">
          当前模型不在服务商返回列表里，可点击「选择模型」切换可用模型。
        </p>
      ) : !fetched && !loading && needsKeyHint ? (
        <p className="mt-2 text-[13px] leading-relaxed text-subtle">
          填写并保存 API Key 后自动拉取全部可用模型，也可先粘贴 Key 再点「获取模型」。
        </p>
      ) : null}

      {open && models.length > 0 && (
        <div className="mt-3 rounded-lg border border-line bg-black/25 p-2.5">
          {showSearch && (
            <div className="mb-2 flex items-center gap-2 rounded-md border border-line bg-black/25 px-3 py-1.5">
              <div className="relative min-w-0 flex-1">
                <input
                  value={filter}
                  onChange={(event) => setFilter(event.currentTarget.value)}
                  spellCheck={false}
                  aria-label="筛选模型"
                  className="w-full bg-transparent font-mono text-[14px] text-paper focus:outline-none"
                />
                {filter.length === 0 && (
                  <span
                    aria-hidden="true"
                    className="pointer-events-none absolute inset-y-0 left-0 flex items-center text-[14px] text-subtle"
                  >
                    筛选模型（共 {models.length} 个）…
                  </span>
                )}
              </div>
              {filter.length > 0 && (
                <>
                  <span className="shrink-0 font-mono text-[12.5px] text-subtle">
                    {visibleModels.length}/{models.length}
                  </span>
                  <button
                    type="button"
                    aria-label="清空筛选"
                    onClick={() => setFilter("")}
                    className="shrink-0 rounded px-1.5 py-0.5 text-[13px] text-muted hover:text-paper"
                  >
                    ×
                  </button>
                </>
              )}
            </div>
          )}

          {visibleModels.length > 0 ? (
            <div
              role="listbox"
              aria-label="可用模型列表"
              className={cn(VISIBLE_SCROLLBAR, "max-h-[240px] space-y-1 overflow-y-auto pr-1")}
            >
              {visibleModels.map((item) => {
                const active = item === currentModel;
                return (
                  <button
                    key={item}
                    type="button"
                    role="option"
                    aria-selected={active}
                    onClick={() => {
                      onChange(item);
                      onOpenChange(false);
                    }}
                    className={cn(
                      "flex w-full items-center justify-between gap-2 rounded-md border px-3 py-2 text-left font-mono text-[14px]",
                      active
                        ? "border-acc/60 bg-[rgba(255,82,48,0.12)] text-paper"
                        : "border-transparent text-muted hover:border-line hover:bg-white/[0.04] hover:text-paper",
                    )}
                  >
                    <span className="min-w-0 truncate">{item}</span>
                    {active && <span className="shrink-0 font-sans text-[12.5px] text-acc">✓ 当前</span>}
                  </button>
                );
              })}
            </div>
          ) : (
            <div className="flex flex-wrap items-center justify-between gap-2 px-2 py-2.5 text-[13.5px] text-subtle">
              <span>没有匹配「{filter.trim()}」的模型</span>
              {filter.trim() && (
                <button
                  type="button"
                  onClick={() => {
                    onChange(filter.trim());
                    onOpenChange(false);
                  }}
                  className="rounded-md border border-line px-2.5 py-1 font-mono text-[13px] text-paper hover:border-line-strong"
                >
                  直接使用「{filter.trim()}」
                </button>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
