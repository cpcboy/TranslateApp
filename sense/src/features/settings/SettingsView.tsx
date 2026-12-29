import { useCallback, useEffect, useRef, useState } from "react";
import { api, type HotkeyView, type ProviderView } from "../../lib/ipc";
import { forgetStudyNotes } from "../lookup/useStudyNotes";
import { UpdateCard } from "../update/UpdateCard";
import type { UpdateController } from "../update/useUpdate";
import {
  isKeyBoundToUrl,
  isUnsavedForm,
  KIMI_ENDPOINTS,
  modelCacheKey,
  modelPickerEscHandler,
  normalizeBaseUrl,
} from "./form";
import { ModelPicker } from "./ModelPicker";
import { VoiceCard } from "./VoiceCard";

type DraftKeyRef = {
  draftId: string;
  mask: string;
  providerId: string;
  baseUrl: string;
  /** 进入临时测试模式前表单中的模型名；放弃临时 Key 时恢复，防止临时专属模型串入已保存账号。 */
  prevModel: string;
};

type PendingDraftAction = "save" | "activate" | null;

type DraftCatalog = {
  draftId: string;
  providerId: string;
  baseUrl: string;
  models: string[];
};

type Notice = {
  tone: "ok" | "warn" | "error";
  text: string;
};

export function SettingsView({ onBack, update }: { onBack: () => void; update: UpdateController }) {
  const [providers, setProviders] = useState<ProviderView[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [baseUrl, setBaseUrl] = useState("");
  const [model, setModel] = useState("");
  // 明文 API Key 永不进入 WebView：这里只持有 Rust 原生弹窗返回的不透明草稿句柄与掩码。
  const [draftKey, setDraftKey] = useState<DraftKeyRef | null>(null);
  const [pendingDraftAction, setPendingDraftAction] = useState<PendingDraftAction>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [hotkeys, setHotkeys] = useState<HotkeyView[]>([]);
  const [capturing, setCapturing] = useState<string | null>(null);
  const [hotkeyError, setHotkeyError] = useState<string | null>(null);
  const [notice, setNotice] = useState<Notice | null>(null);

  // 已保存账号的模型列表缓存：按 `(providerId, normalizedBaseUrl, accountRev)` 隔离，防止切号/换地址串台；
  // 临时测试 Key 的目录单独存放在 `draftCatalog`，切页/改地址/弃用草稿立即清空。
  const [savedCatalogs, setSavedCatalogs] = useState<Record<string, string[]>>({});
  const [draftCatalog, setDraftCatalog] = useState<DraftCatalog | null>(null);
  const [accountRev, setAccountRev] = useState(0);
  const [modelsLoading, setModelsLoading] = useState(false);
  const [modelsError, setModelsError] = useState<string | null>(null);
  const [modelPickerOpen, setModelPickerOpen] = useState(false);

  const modelsSeqRef = useRef(0);
  const formRevRef = useRef(0);
  const accountRevRef = useRef(0);
  const busyRef = useRef<string | null>(null);
  const mountedRef = useRef(true);
  const draftKeyRef = useRef<DraftKeyRef | null>(null);
  const activeFormRef = useRef({ id: "", baseUrl: "" });

  const clearDraftOnBackend = useCallback((draft: DraftKeyRef | null) => {
    if (!draft) return;
    void api.discardDraftApiKey(draft.draftId).catch(() => {});
  }, []);

  // 离开设置页时丢弃尚未保存的临时测试 Key，不把临时密钥留在进程内存里
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      clearDraftOnBackend(draftKeyRef.current);
    };
  }, [clearDraftOnBackend]);

  const refresh = useCallback(async () => {
    try {
      const list = await api.listProviders();
      if (!mountedRef.current) return;
      setProviders(list);
      setSelectedId((current) => current ?? list.find((item) => item.active)?.id ?? list[0]?.id ?? null);
    } catch (err) {
      if (!mountedRef.current) return;
      setNotice({ tone: "error", text: String(err) });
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
  const normalizedBaseUrl = normalizeBaseUrl(baseUrl);
  activeFormRef.current = {
    id: selected?.id ?? "",
    baseUrl: normalizedBaseUrl,
  };
  draftKeyRef.current = draftKey;
  accountRevRef.current = accountRev;

  const activeDraft =
    selected &&
    draftKey &&
    draftKey.providerId === selected.id &&
    draftKey.baseUrl === normalizedBaseUrl
      ? draftKey
      : null;

  const savedKeyBoundHere = selected ? isKeyBoundToUrl(selected, baseUrl) : false;

  const activeDraftCatalog =
    activeDraft &&
    draftCatalog &&
    draftCatalog.draftId === activeDraft.draftId &&
    draftCatalog.providerId === activeDraft.providerId &&
    draftCatalog.baseUrl === activeDraft.baseUrl
      ? draftCatalog
      : null;

  const savedCacheKey = selected ? modelCacheKey(selected.id, baseUrl, accountRev) : "";
  const hasSavedCatalog =
    selected !== null &&
    !activeDraft &&
    Object.prototype.hasOwnProperty.call(savedCatalogs, savedCacheKey);
  const modelsFetched = activeDraft ? activeDraftCatalog !== null : hasSavedCatalog;
  const availableModels = activeDraft
    ? (activeDraftCatalog?.models ?? [])
    : hasSavedCatalog
      ? savedCatalogs[savedCacheKey]
      : [];

  // 模型列表真正可见且展开时，Esc 只收起列表、不退出设置页
  useEffect(() => {
    if (!modelPickerOpen || availableModels.length === 0 || capturing) return;
    const onKey = modelPickerEscHandler(() => setModelPickerOpen(false));
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [modelPickerOpen, availableModels.length, capturing]);

  const cancelInFlightCatalogs = useCallback(() => {
    modelsSeqRef.current += 1;
    setModelsLoading(false);
    setModelsError(null);
    setModelPickerOpen(false);
  }, []);

  const loadModels = useCallback(
    async (
      providerId: string,
      targetBaseUrl: string,
      draftId: string | null,
      expectedAccountRev: number,
      options?: { openOnSuccess?: boolean },
    ) => {
      const normalized = normalizeBaseUrl(targetBaseUrl);
      const seq = ++modelsSeqRef.current;
      setModelsLoading(true);
      setModelsError(null);
      try {
        const result = await api.fetchProviderModels(providerId, {
          baseUrl: targetBaseUrl,
          draftId,
        });
        const stillMatchesDraft = draftId
          ? draftKeyRef.current?.draftId === draftId &&
            draftKeyRef.current.providerId === providerId &&
            draftKeyRef.current.baseUrl === normalized
          : draftKeyRef.current === null && accountRevRef.current === expectedAccountRev;
        if (
          !mountedRef.current ||
          seq !== modelsSeqRef.current ||
          activeFormRef.current.id !== providerId ||
          activeFormRef.current.baseUrl !== normalized ||
          !stillMatchesDraft
        ) {
          return;
        }
        if (draftId) {
          setDraftCatalog({
            draftId,
            providerId,
            baseUrl: normalized,
            models: result.models,
          });
        } else {
          const key = modelCacheKey(providerId, normalized, expectedAccountRev);
          setSavedCatalogs((prev) => ({ ...prev, [key]: result.models }));
        }
        if (result.models.length === 0) {
          setModelPickerOpen(false);
        } else if (options?.openOnSuccess) {
          setModelPickerOpen(true);
        }
      } catch (err) {
        const stillMatchesDraft = draftId
          ? draftKeyRef.current?.draftId === draftId
          : draftKeyRef.current === null && accountRevRef.current === expectedAccountRev;
        if (
          !mountedRef.current ||
          seq !== modelsSeqRef.current ||
          activeFormRef.current.id !== providerId ||
          activeFormRef.current.baseUrl !== normalized ||
          !stillMatchesDraft
        ) {
          return;
        }
        setModelsError(String(err).replace(/^Error:\s*/, ""));
      } finally {
        if (mountedRef.current && seq === modelsSeqRef.current) {
          setModelsLoading(false);
        }
      }
    },
    [],
  );

  useEffect(() => {
    if (!selected) return;
    // 切换服务商时立即废止旧草稿与旧目录请求，防止临时账号目录泄漏到已保存账号
    clearDraftOnBackend(draftKeyRef.current);
    draftKeyRef.current = null;
    setDraftKey(null);
    setDraftCatalog(null);
    setPendingDraftAction(null);

    setBaseUrl(selected.base_url);
    setModel(selected.model);
    setNotice(null);
    cancelInFlightCatalogs();
    formRevRef.current += 1;

    const norm = normalizeBaseUrl(selected.base_url);
    activeFormRef.current = { id: selected.id, baseUrl: norm };

    const boundHere = isKeyBoundToUrl(selected, selected.base_url);
    const cacheKey = modelCacheKey(selected.id, selected.base_url, accountRevRef.current);
    const hasCached = Object.prototype.hasOwnProperty.call(savedCatalogs, cacheKey);
    if (!hasCached && (!selected.requires_key || boundHere)) {
      void loadModels(selected.id, selected.base_url, null, accountRevRef.current);
    }
    // 只在切换 provider 时重置表单并按需拉取已绑定地址的模型列表
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selected?.id]);

  async function guard(label: string, task: () => Promise<void>) {
    if (busyRef.current !== null) return;
    busyRef.current = label;
    setBusy(label);
    setNotice(null);
    try {
      await task();
    } catch (err) {
      if (mountedRef.current) {
        setNotice({ tone: "error", text: String(err).replace(/^Error:\s*/, "") });
      }
    } finally {
      busyRef.current = null;
      if (mountedRef.current) {
        setBusy(null);
      }
    }
  }

  if (!selected) {
    return <p className="p-6 text-[16px] text-muted">读取配置中…</p>;
  }

  const hasUnsavedConfig = isUnsavedForm(selected, { baseUrl, model, key: "" });

  const discardActiveDraft = () => {
    const current = draftKeyRef.current;
    if (!current) return;
    clearDraftOnBackend(current);
    draftKeyRef.current = null;
    setDraftKey(null);
    setDraftCatalog(null);
    setPendingDraftAction(null);
    // 恢复进入临时模式前的模型名，杜绝临时账号专属模型滞留到已保存账号表单里
    setModel(current.prevModel);
    cancelInFlightCatalogs();
    formRevRef.current += 1;
  };

  const handleBaseUrlChange = (nextUrl: string, fromRegionPill = false) => {
    if (busyRef.current !== null) return;
    const nextNormalized = normalizeBaseUrl(nextUrl);
    if (fromRegionPill && nextNormalized === normalizedBaseUrl) return;
    // 变更目标地址立即放弃旧地址的临时 Key（并恢复原模型）与过期目录，绝不向新地址转发旧 Key
    if (draftKeyRef.current) {
      const prevModel = draftKeyRef.current.prevModel;
      clearDraftOnBackend(draftKeyRef.current);
      draftKeyRef.current = null;
      setDraftKey(null);
      setDraftCatalog(null);
      setModel(prevModel);
    }
    setPendingDraftAction(null);
    setBaseUrl(nextUrl);
    setNotice(null);
    cancelInFlightCatalogs();
    formRevRef.current += 1;
    activeFormRef.current = { id: selected.id, baseUrl: nextNormalized };

    // 仅当目标地址无需 Key 或已严格绑定至已保存 Key 时才自动拉取
    if (fromRegionPill && (!selected.requires_key || isKeyBoundToUrl(selected, nextUrl))) {
      const cacheKey = modelCacheKey(selected.id, nextUrl, accountRevRef.current);
      if (!Object.prototype.hasOwnProperty.call(savedCatalogs, cacheKey)) {
        void loadModels(selected.id, nextUrl, null, accountRevRef.current);
      }
    }
  };

  const handleModelChange = (nextModel: string) => {
    if (busyRef.current !== null) return;
    setModel(nextModel);
    setPendingDraftAction(null);
    formRevRef.current += 1;
  };

  const dropSavedCatalogsFor = (providerId: string) => {
    setSavedCatalogs((prev) => {
      const next: Record<string, string[]> = {};
      const prefix = `${providerId}\n`;
      for (const [k, v] of Object.entries(prev)) {
        if (!k.startsWith(prefix)) next[k] = v;
      }
      return next;
    });
  };

  const runPromptKey = (defaultMode: "save" | "draft") => {
    if (busyRef.current !== null) return;
    const targetId = selected.id;
    const targetUrl = baseUrl;
    const capturedPrevModel = draftKeyRef.current?.prevModel ?? model;
    // 在 await 之前先取消进行中的旧目录请求，避免旧账号目录在换号途中回填
    cancelInFlightCatalogs();
    setPendingDraftAction(null);
    formRevRef.current += 1;

    void guard("key", async () => {
      const res = await api.promptApiKey(targetId, targetUrl, defaultMode);
      if (!mountedRef.current) {
        if (res.action === "draft") {
          void api.discardDraftApiKey(res.draft_id).catch(() => {});
        }
        return;
      }
      if (res.action === "cancelled") return;

      if (res.action === "draft") {
        const nextDraft: DraftKeyRef = {
          draftId: res.draft_id,
          mask: res.mask,
          providerId: targetId,
          baseUrl: res.base_url,
          prevModel: capturedPrevModel,
        };
        draftKeyRef.current = nextDraft;
        setDraftKey(nextDraft);
        setDraftCatalog(null);
        setBaseUrl(res.base_url);
        activeFormRef.current = { id: targetId, baseUrl: res.base_url };
        setNotice({
          tone: "warn",
          text: `已加载临时测试 Key（${res.mask}，未写入钥匙串，仅用于当前地址的模型拉取与连接测试）`,
        });
        void loadModels(targetId, res.base_url, res.draft_id, accountRevRef.current, { openOnSuccess: true });
        return;
      }

      // action === "saved"：Rust 已原子同步落盘 base_url + key_base_url + key_mask
      draftKeyRef.current = null;
      setDraftKey(null);
      setDraftCatalog(null);
      const nextRev = accountRevRef.current + 1;
      accountRevRef.current = nextRev;
      setAccountRev(nextRev);
      dropSavedCatalogsFor(targetId);
      setBaseUrl(res.base_url);
      activeFormRef.current = { id: targetId, baseUrl: res.base_url };
      await refresh();
      if (!mountedRef.current) return;
      setNotice({
        tone: "ok",
        text: `已存入钥匙串并绑定至 ${res.base_url}，设置页只显示 ${res.mask}`,
      });
      if (activeFormRef.current.id === targetId && activeFormRef.current.baseUrl === res.base_url) {
        void loadModels(targetId, res.base_url, null, nextRev);
      }
    });
  };

  const commitDraftAndRefresh = async (targetId: string, targetUrl: string, draft: DraftKeyRef) => {
    const res = await api.commitDraftApiKey(targetId, targetUrl, draft.draftId);
    draftKeyRef.current = null;
    if (mountedRef.current) {
      setDraftKey(null);
      setDraftCatalog(null);
      const nextRev = accountRevRef.current + 1;
      accountRevRef.current = nextRev;
      setAccountRev(nextRev);
      dropSavedCatalogsFor(targetId);
      setBaseUrl(res.base_url);
      activeFormRef.current = { id: targetId, baseUrl: res.base_url };
    }
    return { res, nextRev: accountRevRef.current };
  };

  const saveSelected = async (mode: "normal" | "commit-draft" | "discard-draft") => {
    cancelInFlightCatalogs();
    setPendingDraftAction(null);
    formRevRef.current += 1;

    await guard("save", async () => {
      let effectiveBaseUrl = baseUrl;
      let effectiveModel = model;
      let committed = false;

      if (mode === "commit-draft" && activeDraft) {
        if (!model.trim()) {
          throw new Error("模型名不能为空");
        }
        const { res } = await commitDraftAndRefresh(selected.id, baseUrl, activeDraft);
        effectiveBaseUrl = res.base_url;
        committed = true;
      } else if (mode === "discard-draft" && activeDraft) {
        effectiveModel = activeDraft.prevModel;
        clearDraftOnBackend(activeDraft);
        draftKeyRef.current = null;
        if (mountedRef.current) {
          setDraftKey(null);
          setDraftCatalog(null);
          setModel(effectiveModel);
        }
      }

      if (!effectiveModel.trim()) {
        throw new Error("模型名不能为空");
      }

      try {
        await api.saveProvider(selected.id, effectiveBaseUrl, effectiveModel);
      } catch (err) {
        if (committed && mountedRef.current) {
          await refresh();
        }
        throw err;
      }
      // 正在用的换了地址或模型：旧模型的学习笔记不作数。没换就留着，免得来一趟设置就重新花钱
      if (selected.active && isUnsavedForm(selected, { baseUrl: effectiveBaseUrl, model: effectiveModel, key: "" })) forgetStudyNotes();
      await refresh();
      if (!mountedRef.current) return;

      if (mode === "commit-draft") {
        setNotice({ tone: "ok", text: "已保存临时 Key 与配置" });
      } else if (mode === "discard-draft") {
        setNotice({ tone: "ok", text: `已放弃临时 Key 并恢复模型 ${effectiveModel}，配置已保存` });
      } else if (selected.requires_key && !savedKeyBoundHere) {
        setNotice({
          tone: "warn",
          text: "配置已保存（注意：当前 Base URL 尚未绑定正式 API Key，请先输入并保存 Key）",
        });
      } else {
        setNotice({ tone: "ok", text: "配置已保存" });
      }
    });
  };

  const activateSelected = async (mode: "normal" | "commit-draft" | "discard-draft") => {
    cancelInFlightCatalogs();
    setPendingDraftAction(null);
    formRevRef.current += 1;

    await guard("active", async () => {
      let effectiveBaseUrl = baseUrl;
      let effectiveModel = model;
      let committed = false;

      if (mode === "commit-draft" && activeDraft) {
        if (!model.trim()) {
          throw new Error("模型名不能为空");
        }
        const { res } = await commitDraftAndRefresh(selected.id, baseUrl, activeDraft);
        effectiveBaseUrl = res.base_url;
        committed = true;
      } else if (mode === "discard-draft" && activeDraft) {
        effectiveModel = activeDraft.prevModel;
        clearDraftOnBackend(activeDraft);
        draftKeyRef.current = null;
        if (mountedRef.current) {
          setDraftKey(null);
          setDraftCatalog(null);
          setModel(effectiveModel);
        }
      }

      if (!effectiveModel.trim()) {
        throw new Error("模型名不能为空");
      }

      try {
        if (
          isUnsavedForm(selected, { baseUrl: effectiveBaseUrl, model: effectiveModel, key: "" }) ||
          mode === "commit-draft"
        ) {
          await api.saveProvider(selected.id, effectiveBaseUrl, effectiveModel);
        }
        await api.setActiveProvider(selected.id);
        forgetStudyNotes();
      } catch (err) {
        if (committed && mountedRef.current) {
          await refresh();
        }
        throw err;
      }
      await refresh();
      if (!mountedRef.current) return;
      setNotice({ tone: "ok", text: `已切换到 ${selected.label}` });
    });
  };

  const noticeClass =
    notice?.tone === "ok"
      ? "rounded-md bg-[rgba(108,138,90,0.14)] px-4 py-3 text-[14.5px] leading-relaxed text-[#b8d3a9]"
      : notice?.tone === "warn"
        ? "rounded-md border border-[rgba(209,163,93,0.45)] bg-[rgba(240,180,94,0.09)] px-4 py-3 text-[14.5px] leading-relaxed text-[#f0b45e]"
        : "rounded-md bg-[rgba(255,82,48,0.12)] px-4 py-3 text-[14.5px] leading-relaxed text-[#f6b09b]";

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
              disabled={busy !== null}
              onChange={(event) => handleBaseUrlChange(event.currentTarget.value)}
              spellCheck={false}
              className="w-full bg-transparent font-mono text-[16px] text-paper focus:outline-none disabled:opacity-60"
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
                    disabled={busy !== null}
                    onClick={() => handleBaseUrlChange(endpoint.baseUrl, true)}
                    className={
                      active
                        ? "rounded-md border border-acc/60 bg-[rgba(255,82,48,0.12)] px-2.5 py-1 text-[13px] text-paper disabled:opacity-60"
                        : "rounded-md border border-line px-2.5 py-1 text-[13px] text-muted hover:border-line-strong hover:text-paper disabled:opacity-60"
                    }
                  >
                    {endpoint.label}
                  </button>
                );
              })}
              <span className="text-[12.5px] text-subtle">中国站与国际站的 Key 互不通用，切换区域需重新输入对应 Key</span>
            </div>
          )}
        </div>

        <ModelPicker
          model={model}
          onChange={handleModelChange}
          models={availableModels}
          fetched={modelsFetched}
          loading={modelsLoading}
          error={modelsError}
          open={modelPickerOpen}
          onOpenChange={setModelPickerOpen}
          onRefresh={() => {
            void loadModels(
              selected.id,
              baseUrl,
              activeDraft?.draftId ?? null,
              accountRevRef.current,
              { openOnSuccess: true },
            );
          }}
          needsKeyHint={selected.requires_key && !savedKeyBoundHere && !activeDraft}
          catalogSource={activeDraft ? "draft" : "saved"}
          disabled={busy !== null}
        />

        <div className="rounded-lg border border-line px-3.5 py-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-[13.5px] tracking-[0.08em] text-muted">API Key</span>
            {activeDraft ? (
              <span className="font-mono text-[13.5px] text-[#f0b45e]">
                临时 Key（未保存）· {activeDraft.mask}
              </span>
            ) : savedKeyBoundHere ? (
              <span className="font-mono text-[14px] text-muted">{selected.key_masked}</span>
            ) : selected.key_masked ? (
              <span className="text-[13.5px] text-[#f0b45e]">
                当前地址未绑定（已存 Key 仅绑定 {selected.key_base_url ?? selected.base_url}）
              </span>
            ) : (
              <span className="text-[14px] text-muted">
                {selected.requires_key ? "未设置" : "本地模型，无需 Key"}
              </span>
            )}
          </div>

          {selected.requires_key ? (
            <div className="mt-2.5 flex flex-wrap items-center gap-2">
              {activeDraft ? (
                <>
                  <button
                    type="button"
                    disabled={busy !== null}
                    onClick={() => {
                      cancelInFlightCatalogs();
                      setPendingDraftAction(null);
                      formRevRef.current += 1;
                      const targetId = selected.id;
                      const targetUrl = baseUrl;
                      const draft = activeDraft;
                      void guard("key", async () => {
                        const { res, nextRev } = await commitDraftAndRefresh(targetId, targetUrl, draft);
                        await refresh();
                        if (!mountedRef.current) return;
                        setNotice({
                          tone: "ok",
                          text: `已将临时 Key 存入钥匙串并绑定至 ${res.base_url}（${res.mask}）`,
                        });
                        if (activeFormRef.current.id === targetId && activeFormRef.current.baseUrl === res.base_url) {
                          void loadModels(targetId, res.base_url, null, nextRev);
                        }
                      });
                    }}
                    className="rounded-md border border-acc/60 bg-[rgba(255,82,48,0.12)] px-3.5 py-2 text-[14px] text-paper disabled:opacity-60"
                  >
                    保存为正式 Key
                  </button>
                  <button
                    type="button"
                    disabled={busy !== null}
                    onClick={() => runPromptKey("draft")}
                    className="rounded-md border border-line-strong px-3.5 py-2 text-[14px] text-paper disabled:opacity-60"
                  >
                    更换临时 Key
                  </button>
                  <button
                    type="button"
                    disabled={busy !== null}
                    onClick={() => {
                      discardActiveDraft();
                      setNotice({ tone: "ok", text: "已放弃临时测试 Key" });
                    }}
                    className="rounded-md px-3 py-2 text-[14px] text-muted hover:text-acc disabled:opacity-60"
                  >
                    放弃临时 Key
                  </button>
                </>
              ) : (
                <>
                  <button
                    type="button"
                    disabled={busy !== null}
                    onClick={() => runPromptKey("save")}
                    className="rounded-md border border-line-strong px-3.5 py-2 text-[14px] text-paper disabled:opacity-60"
                  >
                    {savedKeyBoundHere ? "更换 Key" : "输入并保存 Key"}
                  </button>
                  <button
                    type="button"
                    disabled={busy !== null}
                    onClick={() => runPromptKey("draft")}
                    className="rounded-md border border-line px-3.5 py-2 text-[14px] text-muted hover:border-line-strong hover:text-paper disabled:opacity-60"
                  >
                    临时测试 Key
                  </button>
                  {selected.key_masked && (
                    <button
                      type="button"
                      disabled={busy !== null}
                      onClick={() => {
                        const targetId = selected.id;
                        cancelInFlightCatalogs();
                        setPendingDraftAction(null);
                        formRevRef.current += 1;
                        void guard("clear", async () => {
                          await api.clearApiKey(targetId);
                          draftKeyRef.current = null;
                          if (!mountedRef.current) return;
                          setDraftKey(null);
                          setDraftCatalog(null);
                          const nextRev = accountRevRef.current + 1;
                          accountRevRef.current = nextRev;
                          setAccountRev(nextRev);
                          dropSavedCatalogsFor(targetId);
                          await refresh();
                          if (!mountedRef.current) return;
                          setNotice({ tone: "ok", text: "已从钥匙串删除" });
                        });
                      }}
                      className="rounded-md px-3 py-2 text-[14px] text-muted hover:text-acc disabled:opacity-60"
                    >
                      {savedKeyBoundHere ? "删除" : "删除旧 Key"}
                    </button>
                  )}
                </>
              )}
            </div>
          ) : (
            <p className="mt-2 text-[13px] text-subtle">本地 Ollama 无需 API Key，不会发送 Bearer 凭证。</p>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            disabled={busy !== null}
            onClick={() => {
              if (selected.requires_key && activeDraft) {
                setPendingDraftAction("save");
                setNotice(null);
                return;
              }
              void saveSelected("normal");
            }}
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
            onClick={() => {
              // 废止此前进行中的慢目录拉取，避免它覆盖本次 testConnection 的失败状态
              modelsSeqRef.current += 1;
              setModelsLoading(false);
              setPendingDraftAction(null);
              const targetId = selected.id;
              const targetBase = normalizedBaseUrl;
              const targetDraft = activeDraft?.draftId ?? null;
              const reqAccountRev = accountRevRef.current;
              const reqFormRev = formRevRef.current;
              void guard("test", async () => {
                const result = await api.testConnection(targetId, {
                  baseUrl,
                  model,
                  draftId: targetDraft,
                });
                if (!mountedRef.current || formRevRef.current !== reqFormRev) {
                  return;
                }
                if (
                  (result.ok || result.models.length > 0) &&
                  activeFormRef.current.id === targetId &&
                  activeFormRef.current.baseUrl === targetBase
                ) {
                  modelsSeqRef.current += 1;
                  setModelsLoading(false);
                  if (targetDraft) {
                    setDraftCatalog({
                      draftId: targetDraft,
                      providerId: targetId,
                      baseUrl: targetBase,
                      models: result.models,
                    });
                  } else {
                    setSavedCatalogs((prev) => ({
                      ...prev,
                      [modelCacheKey(targetId, targetBase, reqAccountRev)]: result.models,
                    }));
                  }
                  setModelsError(null);
                  if (result.models.length === 0) {
                    setModelPickerOpen(false);
                  } else if (!result.ok) {
                    setModelPickerOpen(true);
                  }
                }
                // 测的是表单里的值：和已保存的不一样或使用了临时 Key 时要说清
                const unsaved =
                  isUnsavedForm(selected, { baseUrl, model, key: "" }) || targetDraft !== null;
                const suffix = unsaved ? "（测的是表单里还没保存的值）" : "";
                if (result.ok && result.model_verified) {
                  setNotice({
                    tone: "ok",
                    text: `连接正常 · ${result.model} · ${result.latency_ms}ms${suffix}`,
                  });
                } else if (result.ok) {
                  setNotice({
                    tone: "warn",
                    text: `${result.message}${suffix}`,
                  });
                } else {
                  setNotice({
                    tone: "error",
                    text: `${result.message}${suffix}`,
                  });
                }
              });
            }}
            className="rounded-md bg-acc-strong px-4 py-2.5 text-[14.5px] font-semibold text-[#0a0a0b] disabled:opacity-60"
          >
            {busy === "test" ? "测试中…" : "测试连接"}
          </button>

          {!selected.active && (
            <button
              type="button"
              disabled={busy !== null}
              onClick={() => {
                if (selected.requires_key && activeDraft) {
                  setPendingDraftAction("activate");
                  setNotice(null);
                  return;
                }
                if (selected.requires_key && !savedKeyBoundHere) {
                  setNotice({
                    tone: "error",
                    text: "当前地址尚未保存 API Key，请先点击「输入并保存 Key」后再设为当前服务商。",
                  });
                  return;
                }
                void activateSelected("normal");
              }}
              className="rounded-md px-4 py-2.5 text-[14.5px] text-muted hover:text-paper disabled:opacity-60"
            >
              设为当前
            </button>
          )}

          <button
            type="button"
            disabled={busy !== null}
            onClick={onBack}
            className="ml-auto rounded-md px-3.5 py-2.5 text-[14.5px] text-muted hover:text-paper disabled:opacity-60"
          >
            返回查词
          </button>
        </div>

        {pendingDraftAction && activeDraft && (
          <div
            role="region"
            aria-label="确认切换账号"
            className="rounded-lg border border-[rgba(209,163,93,0.45)] bg-[rgba(240,180,94,0.08)] px-4 py-3 text-[14px] leading-relaxed text-[#f0b45e]"
          >
            <p>
              当前正在使用临时测试 Key（{activeDraft.mask}，尚未存入钥匙串）。
              {pendingDraftAction === "activate"
                ? `请选择要使用哪个账号切换到 ${selected.label}（当前选中模型：${model.trim() || selected.model}）：`
                : `请选择如何处理临时 Key 与当前配置（当前选中模型：${model.trim() || selected.model}；原模型：${activeDraft.prevModel}）：`}
            </p>
            <div className="mt-2.5 flex flex-wrap items-center gap-2">
              <button
                type="button"
                disabled={busy !== null}
                onClick={() =>
                  void (pendingDraftAction === "activate"
                    ? activateSelected("commit-draft")
                    : saveSelected("commit-draft"))
                }
                className="rounded-md bg-acc-strong px-3.5 py-2 text-[13.5px] font-semibold text-[#0a0a0b] disabled:opacity-60"
              >
                {pendingDraftAction === "activate" ? "保存临时 Key 并设为当前" : "保存临时 Key 并保存配置"}
              </button>
              {pendingDraftAction === "activate" ? (
                savedKeyBoundHere && (
                  <button
                    type="button"
                    disabled={busy !== null}
                    onClick={() => void activateSelected("discard-draft")}
                    className="rounded-md border border-line-strong px-3.5 py-2 text-[13.5px] text-paper disabled:opacity-60"
                  >
                    放弃临时 Key，用已保存 Key 切换（恢复 {activeDraft.prevModel}）
                  </button>
                )
              ) : (
                <button
                  type="button"
                  disabled={busy !== null}
                  onClick={() => void saveSelected("discard-draft")}
                  className="rounded-md border border-line-strong px-3.5 py-2 text-[13.5px] text-paper disabled:opacity-60"
                >
                  放弃临时 Key，恢复原模型并保存
                </button>
              )}
              <button
                type="button"
                disabled={busy !== null}
                onClick={() => setPendingDraftAction(null)}
                className="rounded-md px-3 py-2 text-[13.5px] text-muted hover:text-paper disabled:opacity-60"
              >
                取消
              </button>
            </div>
          </div>
        )}

        {notice && <p className={noticeClass}>{notice.text}</p>}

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
          Key 通过系统原生窗口输入并只写入 macOS 钥匙串（严格绑定对应地址），绝不进入网页界面、日志或配置文件。
          所有模型请求由 Rust 发起，前端拿不到明文 Key。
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
