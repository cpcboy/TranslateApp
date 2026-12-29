import { useCallback, useEffect, useRef, useState } from "react";
import { api, type HotkeyView, type ProviderView } from "../../lib/ipc";
import { forgetStudyNotes } from "../lookup/useStudyNotes";
import { UpdateCard } from "../update/UpdateCard";
import type { UpdateController } from "../update/useUpdate";
import {
  isUnsavedForm,
  KIMI_ENDPOINTS,
  modelCacheKey,
  modelPickerEscHandler,
  normalizeBaseUrl,
} from "./form";
import { ModelPicker } from "./ModelPicker";
import { VoiceCard } from "./VoiceCard";

export function SettingsView({ onBack, update }: { onBack: () => void; update: UpdateController }) {
  const [providers, setProviders] = useState<ProviderView[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [baseUrl, setBaseUrl] = useState("");
  const [model, setModel] = useState("");
  const [keyDirty, setKeyDirty] = useState(false);
  // 明文 Key 只经过 DOM 节点，不进 React state / 任何可序列化的 store。
  const keyRef = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [hotkeys, setHotkeys] = useState<HotkeyView[]>([]);
  const [capturing, setCapturing] = useState<string | null>(null);
  const [hotkeyError, setHotkeyError] = useState<string | null>(null);
  const [notice, setNotice] = useState<{ ok: boolean; text: string } | null>(null);

  // 服务商可用模型列表：按 `(providerId, normalizedBaseUrl)` 缓存，避免切 tab 或换接入点串台。
  const [modelsCache, setModelsCache] = useState<Record<string, string[]>>({});
  const [modelsLoading, setModelsLoading] = useState(false);
  const [modelsError, setModelsError] = useState<string | null>(null);
  const [modelPickerOpen, setModelPickerOpen] = useState(false);
  const modelsSeqRef = useRef(0);
  const activeFormRef = useRef({ id: "", baseUrl: "" });

  const refresh = useCallback(async () => {
    try {
      const list = await api.listProviders();
      setProviders(list);
      setSelectedId((current) => current ?? list.find((item) => item.active)?.id ?? list[0]?.id ?? null);
    } catch (err) {
      setNotice({ ok: false, text: String(err) });
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useEffect(() => {
    void api
      .hotkeyList()
      .then(setHotkeys)
      .catch(() => {
        /* 取不到就不显示这一栏 */
      });
  }, []);

  // 改键：按下的下一个组合直接生效（Esc 取消）
  useEffect(() => {
    if (!capturing) return;
    const onKey = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      if (event.key === "Escape") {
        setCapturing(null);
        setHotkeyError(null);
        return;
      }
      const parsed = comboFrom(event);
      if ("error" in parsed) {
        setHotkeyError(parsed.error);
        return;
      }
      void api
        .setHotkey(capturing, parsed.spec)
        .then((view) => {
          setHotkeys((list) => list.map((item) => (item.kind === view.kind ? view : item)));
          setCapturing(null);
          setHotkeyError(null);
        })
        .catch((err) => {
          setHotkeyError(String(err).replace(/^Error:\s*/, ""));
          // 失败时 Rust 可能已经装不回旧键（它会把旧键忘掉）：重新取一次，行上才会标「未生效」
          void api
            .hotkeyList()
            .then(setHotkeys)
            .catch(() => {});
        });
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [capturing]);

  const selected = providers.find((item) => item.id === selectedId) ?? null;
  activeFormRef.current = {
    id: selected?.id ?? "",
    baseUrl: normalizeBaseUrl(baseUrl),
  };

  const currentCacheKey = selected ? modelCacheKey(selected.id, baseUrl) : "";
  const modelsFetched = selected !== null && Object.prototype.hasOwnProperty.call(modelsCache, currentCacheKey);
  const availableModels = modelsFetched ? modelsCache[currentCacheKey] : [];

  // 模型列表真正可见且展开时，Esc 只收起列表、不退出设置页
  useEffect(() => {
    if (!modelPickerOpen || availableModels.length === 0 || capturing) return;
    const onKey = modelPickerEscHandler(() => setModelPickerOpen(false));
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [modelPickerOpen, availableModels.length, capturing]);

  const loadModels = useCallback(
    async (
      providerId: string,
      targetBaseUrl: string,
      typedKey: string,
      options?: { openOnSuccess?: boolean },
    ) => {
      const normalized = normalizeBaseUrl(targetBaseUrl);
      const seq = ++modelsSeqRef.current;
      setModelsLoading(true);
      setModelsError(null);
      try {
        const result = await api.fetchProviderModels(providerId, {
          baseUrl: targetBaseUrl,
          key: typedKey,
        });
        if (
          seq !== modelsSeqRef.current ||
          activeFormRef.current.id !== providerId ||
          activeFormRef.current.baseUrl !== normalized
        ) {
          return;
        }
        const key = modelCacheKey(providerId, normalized);
        setModelsCache((prev) => ({ ...prev, [key]: result.models }));
        if (result.models.length === 0) {
          setModelPickerOpen(false);
        } else if (options?.openOnSuccess) {
          setModelPickerOpen(true);
        }
      } catch (err) {
        if (
          seq !== modelsSeqRef.current ||
          activeFormRef.current.id !== providerId ||
          activeFormRef.current.baseUrl !== normalized
        ) {
          return;
        }
        setModelsError(String(err).replace(/^Error:\s*/, ""));
      } finally {
        if (seq === modelsSeqRef.current) {
          setModelsLoading(false);
        }
      }
    },
    [],
  );

  useEffect(() => {
    if (!selected) return;
    setBaseUrl(selected.base_url);
    setModel(selected.model);
    if (keyRef.current) keyRef.current.value = "";
    setKeyDirty(false);
    setNotice(null);
    setModelPickerOpen(false);
    setModelsError(null);
    setModelsLoading(false);
    modelsSeqRef.current += 1;
    // 更新同步引用，避免下面紧接着发起的拉取在首帧完成时因 ref 还是旧 provider 被丢弃
    activeFormRef.current = {
      id: selected.id,
      baseUrl: normalizeBaseUrl(selected.base_url),
    };

    const cacheKey = modelCacheKey(selected.id, selected.base_url);
    const hasCached = Object.prototype.hasOwnProperty.call(modelsCache, cacheKey);
    if (!hasCached && (!selected.requires_key || selected.key_masked !== null)) {
      void loadModels(selected.id, selected.base_url, "");
    }
    // 只在切换 provider 时重置表单并按需拉取模型列表
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selected?.id]);

  async function guard(label: string, task: () => Promise<void>) {
    setBusy(label);
    setNotice(null);
    try {
      await task();
    } catch (err) {
      setNotice({ ok: false, text: String(err) });
    } finally {
      setBusy(null);
    }
  }

  if (!selected) {
    return <p className="p-6 text-[16px] text-muted">读取配置中…</p>;
  }

  const hasUnsavedConfig = isUnsavedForm(selected, { baseUrl, model, key: "" });
  const normalizedBaseUrl = normalizeBaseUrl(baseUrl);

  const handleBaseUrlChange = (nextUrl: string, autoFetch = false) => {
    const nextNormalized = normalizeBaseUrl(nextUrl);
    if (autoFetch && nextNormalized === normalizedBaseUrl) return;
    setBaseUrl(nextUrl);
    setModelPickerOpen(false);
    setModelsError(null);
    setModelsLoading(false);
    modelsSeqRef.current += 1;
    activeFormRef.current = {
      id: selected.id,
      baseUrl: nextNormalized,
    };
    if (autoFetch) {
      const typedKey = keyRef.current?.value.trim() ?? "";
      if (!selected.requires_key || selected.key_masked !== null || typedKey !== "") {
        void loadModels(selected.id, nextUrl, typedKey);
      }
    }
  };

  return (
    <div className="flex h-full min-h-0 flex-col gap-3">
      <div className="flex flex-wrap gap-2">
        {providers.map((provider) => (
          <button
            key={provider.id}
            type="button"
            disabled={busy !== null}
            onClick={() => setSelectedId(provider.id)}
            className={
              provider.id === selected.id
                ? "rounded-full border border-acc/60 bg-[rgba(255,82,48,0.12)] px-4 py-2.5 text-[15px] text-paper disabled:opacity-60"
                : "rounded-full border border-line px-4 py-2.5 text-[15px] text-muted hover:border-line-strong hover:text-paper disabled:opacity-60"
            }
          >
            {provider.label}
            {provider.active && <span className="ml-1 text-acc">●</span>}
          </button>
        ))}
      </div>

      <div className="min-h-0 flex-1 space-y-3 overflow-y-auto pr-0.5">
        <div className="rounded-lg border border-line px-4 py-3">
          <label htmlFor="sense-base-url" className="block text-[13.5px] tracking-[0.08em] text-muted">
            Base URL
          </label>
          <div className="mt-1.5">
            <input
              id="sense-base-url"
              value={baseUrl}
              onChange={(event) => handleBaseUrlChange(event.currentTarget.value)}
              spellCheck={false}
              className="w-full bg-transparent font-mono text-[16px] text-paper focus:outline-none"
            />
          </div>
          {selected.id === "kimi" && (
            <div className="mt-2 flex flex-wrap items-center gap-2">
              {KIMI_ENDPOINTS.map((endpoint) => {
                const active = normalizedBaseUrl === endpoint.baseUrl;
                return (
                  <button
                    key={endpoint.baseUrl}
                    type="button"
                    onClick={() => handleBaseUrlChange(endpoint.baseUrl, true)}
                    className={
                      active
                        ? "rounded-md border border-acc/60 bg-[rgba(255,82,48,0.12)] px-2.5 py-1 text-[13px] text-paper"
                        : "rounded-md border border-line px-2.5 py-1 text-[13px] text-muted hover:border-line-strong hover:text-paper"
                    }
                  >
                    {endpoint.label}
                  </button>
                );
              })}
              <span className="text-[12.5px] text-subtle">中国站与国际站的 Key 互不通用</span>
            </div>
          )}
        </div>

        <ModelPicker
          model={model}
          onChange={setModel}
          models={availableModels}
          fetched={modelsFetched}
          loading={modelsLoading}
          error={modelsError}
          open={modelPickerOpen}
          onOpenChange={setModelPickerOpen}
          onRefresh={() => {
            // 明文 Key 只在这一刻从输入框读出来、交给 Rust 用一次；不进 state，也不保存
            const typedKey = keyRef.current?.value.trim() ?? "";
            void loadModels(selected.id, baseUrl, typedKey, { openOnSuccess: true });
          }}
          needsKeyHint={selected.requires_key && selected.key_masked === null && !keyDirty}
          disabled={busy !== null}
        />

        <div className="rounded-lg border border-line px-3.5 py-3">
          <div className="flex items-center justify-between">
            <span className="text-[13.5px] tracking-[0.08em] text-muted">API Key</span>
            {selected.key_masked ? (
              <span className="font-mono text-[14px] text-muted">{selected.key_masked}</span>
            ) : (
              <span className="text-[14px] text-muted">
                {selected.requires_key ? "未设置" : "本地模型，无需 Key"}
              </span>
            )}
          </div>

          <div className="mt-2 flex items-center gap-2">
            <div className="relative min-w-0 flex-1">
              <input
                ref={keyRef}
                type="password"
                onChange={(event) => setKeyDirty(event.currentTarget.value.trim().length > 0)}
                autoComplete="off"
                spellCheck={false}
                aria-label="API Key"
                className="w-full min-w-0 bg-transparent font-mono text-[16px] text-paper focus:outline-none"
              />
              {/* 自绘占位符：WKWebView 里 input 的 placeholder 渲染不出中文 */}
              {!keyDirty && (
                <span aria-hidden="true" className="pointer-events-none absolute inset-y-0 left-0 flex items-center font-mono text-[16px] text-subtle">
                  {selected.requires_key ? "粘贴 Key" : "本地模型可留空"}
                </span>
              )}
            </div>
            <button
              type="button"
              disabled={!keyDirty || busy !== null}
              onClick={() =>
                guard("key", async () => {
                  const value = keyRef.current?.value.trim() ?? "";
                  if (!value) {
                    setNotice({ ok: false, text: "Key 不能为空" });
                    return;
                  }
                  const targetId = selected.id;
                  const targetBase = baseUrl;
                  const targetNorm = normalizeBaseUrl(targetBase);
                  const mask = await api.setApiKey(targetId, value);
                  if (keyRef.current) keyRef.current.value = "";
                  setKeyDirty(false);
                  setModelPickerOpen(false);
                  // 新 Key 可能对应不同账号/权限，清掉该服务商旧的模型缓存并立即拉取最新模型列表
                  setModelsCache((prev) => {
                    const next: Record<string, string[]> = {};
                    const prefix = `${targetId}\n`;
                    for (const [k, v] of Object.entries(prev)) {
                      if (!k.startsWith(prefix)) next[k] = v;
                    }
                    return next;
                  });
                  await refresh();
                  setNotice({ ok: true, text: `已存进钥匙串，设置页只显示 ${mask}` });
                  if (
                    activeFormRef.current.id === targetId &&
                    activeFormRef.current.baseUrl === targetNorm
                  ) {
                    void loadModels(targetId, targetBase, "");
                  }
                })
              }
              className="shrink-0 rounded-md border border-line-strong px-3.5 py-2.5 text-[14.5px] text-paper disabled:opacity-60"
            >
              保存 Key
            </button>
            {selected.key_masked && (
              <button
                type="button"
                disabled={busy !== null}
                onClick={() =>
                  guard("clear", async () => {
                    await api.clearApiKey(selected.id);
                    modelsSeqRef.current += 1;
                    setModelsLoading(false);
                    setModelsError(null);
                    setModelPickerOpen(false);
                    setModelsCache((prev) => {
                      const next: Record<string, string[]> = {};
                      const prefix = `${selected.id}\n`;
                      for (const [k, v] of Object.entries(prev)) {
                        if (!k.startsWith(prefix)) next[k] = v;
                      }
                      return next;
                    });
                    await refresh();
                    setNotice({ ok: true, text: "已从钥匙串删除" });
                  })
                }
                className="shrink-0 rounded-md px-3 py-2.5 text-[14.5px] text-muted hover:text-acc"
              >
                删除
              </button>
            )}
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            disabled={busy !== null}
            onClick={() =>
              guard("save", async () => {
                await api.saveProvider(selected.id, baseUrl, model);
                // 正在用的换了地址或模型：旧模型的学习笔记不作数。没换就留着，免得来一趟设置就重新花钱
                if (selected.active && isUnsavedForm(selected, { baseUrl, model, key: "" })) forgetStudyNotes();
                await refresh();
                setNotice({ ok: true, text: "配置已保存" });
              })
            }
            className={
              hasUnsavedConfig
                ? "rounded-md border border-acc/60 bg-[rgba(255,82,48,0.12)] px-4 py-2.5 text-[14.5px] text-paper disabled:opacity-60"
                : "rounded-md border border-line-strong px-4 py-2.5 text-[14.5px] text-paper disabled:opacity-60"
            }
          >
            {hasUnsavedConfig ? "保存配置 *" : "保存配置"}
          </button>

          <button
            type="button"
            disabled={busy !== null}
            onClick={() =>
              guard("test", async () => {
                // 明文 Key 只在这一刻从输入框读出来、交给 Rust 用一次；不进 state，也不保存
                const typedKey = keyRef.current?.value.trim() ?? "";
                const targetId = selected.id;
                const targetBase = normalizeBaseUrl(baseUrl);
                const result = await api.testConnection(targetId, { baseUrl, model, key: typedKey });
                if (
                  (result.ok || result.models.length > 0) &&
                  activeFormRef.current.id === targetId &&
                  activeFormRef.current.baseUrl === targetBase
                ) {
                  modelsSeqRef.current += 1;
                  setModelsLoading(false);
                  setModelsCache((prev) => ({
                    ...prev,
                    [modelCacheKey(targetId, targetBase)]: result.models,
                  }));
                  setModelsError(null);
                  if (result.models.length === 0) {
                    setModelPickerOpen(false);
                  } else if (!result.ok) {
                    setModelPickerOpen(true);
                  }
                }
                // 测的是表单里的值：和已保存的不一样时要说清，免得用户以为测的是生效的那份
                const unsaved = isUnsavedForm(selected, { baseUrl, model, key: typedKey });
                setNotice({
                  ok: result.ok,
                  text:
                    (result.ok
                      ? `连接正常 · ${result.model} · ${result.latency_ms}ms`
                      : result.message) + (unsaved ? "（测的是表单里还没保存的值）" : ""),
                });
              })
            }
            className="rounded-md bg-acc-strong px-4 py-2.5 text-[14.5px] font-semibold text-[#0a0a0b] disabled:opacity-60"
          >
            {busy === "test" ? "测试中…" : "测试连接"}
          </button>

          {!selected.active && (
            <button
              type="button"
              disabled={busy !== null}
              onClick={() =>
                guard("active", async () => {
                  // 选好模型或改了接入点后直接点「设为当前」，顺手把当前表单落盘，避免静默沿用旧模型
                  if (isUnsavedForm(selected, { baseUrl, model, key: "" })) {
                    await api.saveProvider(selected.id, baseUrl, model);
                  }
                  await api.setActiveProvider(selected.id);
                  forgetStudyNotes();
                  await refresh();
                  setNotice({ ok: true, text: `已切换到 ${selected.label}` });
                })
              }
              className="rounded-md px-4 py-2.5 text-[14.5px] text-muted hover:text-paper"
            >
              设为当前
            </button>
          )}

          <button
            type="button"
            onClick={onBack}
            className="ml-auto rounded-md px-3.5 py-2.5 text-[14.5px] text-muted hover:text-paper"
          >
            返回查词
          </button>
        </div>

        {notice && (
          <p
            className={
              notice.ok
                ? "rounded-md bg-[rgba(108,138,90,0.14)] px-4 py-3 text-[14.5px] leading-relaxed text-[#b8d3a9]"
                : "rounded-md bg-[rgba(255,82,48,0.12)] px-4 py-3 text-[14.5px] leading-relaxed text-[#f6b09b]"
            }
          >
            {notice.text}
          </p>
        )}

        <div className="rounded-lg border border-line px-4 py-3">
          <div className="text-[13.5px] tracking-[0.08em] text-muted">快捷键</div>
          {hotkeys.map((item) => (
            <div key={item.kind} className="mt-2 flex items-center justify-between gap-3">
              <span className="text-[14.5px] text-paper">
                {item.kind === "lookup" ? "查词" : "截屏翻译"}
              </span>
              <div className="flex items-center gap-2">
                <kbd
                  className={
                    capturing === item.kind
                      ? "rounded border border-acc/60 bg-[rgba(255,82,48,0.12)] px-2.5 py-1 font-mono text-[13.5px] text-paper"
                      : "rounded border border-line px-2.5 py-1 font-mono text-[13.5px] text-muted"
                  }
                >
                  {capturing === item.kind ? "按下新组合…" : item.display}
                </kbd>
                {!item.active && capturing !== item.kind && (
                  <span className="text-[13px] text-[#f6b09b]">未生效 · 多半被别的 App 占了</span>
                )}
                <button
                  type="button"
                  onClick={() => {
                    setModelPickerOpen(false);
                    setHotkeyError(null);
                    setCapturing(capturing === item.kind ? null : item.kind);
                  }}
                  className="rounded-md px-2.5 py-1 text-[13px] text-muted hover:text-paper"
                >
                  {capturing === item.kind ? "取消" : "修改"}
                </button>
              </div>
            </div>
          ))}
          {hotkeyError && (
            <p className="mt-2 text-[13px] leading-relaxed text-[#f6b09b]">{hotkeyError}</p>
          )}
          <p className="mt-2 text-[13px] leading-relaxed text-subtle">
            至少包含 ⌃ 或 ⌘，主键支持字母、数字、空格。改完立刻生效，不用重启。
          </p>
        </div>

        <VoiceCard />

        <UpdateCard update={update} />

        <p className="text-[13.5px] leading-relaxed text-subtle">
          Key 只写进 macOS 钥匙串，不会出现在界面、日志或配置文件里。
          所有模型请求由 Rust 发起，前端拿不到 Key。
        </p>
      </div>
    </div>
  );
}

/** 键盘事件 → 配置里那种 `ctrl+alt+cmd+x`；不合规就返回原因。 */
function comboFrom(event: KeyboardEvent): { spec: string } | { error: string } {
  if (["Control", "Alt", "Shift", "Meta"].includes(event.key)) {
    return { error: "还差一个主键：按住修饰键再按字母" };
  }

  const modifiers: string[] = [];
  if (event.ctrlKey) modifiers.push("ctrl");
  if (event.altKey) modifiers.push("alt");
  if (event.shiftKey) modifiers.push("shift");
  if (event.metaKey) modifiers.push("cmd");

  if (!modifiers.includes("ctrl") && !modifiers.includes("cmd")) {
    return { error: "至少要有 ⌃ 或 ⌘，否则会抢走所有输入框的按键" };
  }

  let main = "";
  if (event.key === " ") main = "space";
  else if (/^[a-z]$/i.test(event.key)) main = event.key.toLowerCase();
  else if (/^[0-9]$/.test(event.key)) main = event.key;
  else return { error: "只支持字母、数字、空格" };

  return { spec: [...modifiers, main].join("+") };
}
