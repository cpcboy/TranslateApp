//! 设置页的命令：provider 列表、保存、原生 Key 弹窗与不透明草稿管理、模型列表、测试连接。
//!
//! 硬约束：明文 API Key 绝不进入 WebView，也不经由 Tauri IPC 双向传递。
//! 密钥输入由原生 macOS 弹窗（`sense-ocr --prompt-key`）完成，直接写入系统钥匙串
//! 或 Rust 进程内存草稿表（返回不透明 `draft_id` 与掩码 `sk-****abcd`），
//! 并严格绑定到已确认的 `(provider_id, normalized_base_url)`。

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, State};

use crate::providers::{self, openai_compat};
use crate::secrets::{self, DraftKeyStore};
use crate::{capture, settings, window};

const PROMPT_KEY_TIMEOUT: Duration = Duration::from_secs(180);

/// 进程级单实例锁：防止重复弹出重叠的原生 API Key 窗口导致后关的旧窗覆盖新窗配置。
static PROMPT_KEY_ACTIVE: AtomicBool = AtomicBool::new(false);

struct PromptSingleFlightGuard;

impl PromptSingleFlightGuard {
    fn try_acquire() -> Result<Self, String> {
        PROMPT_KEY_ACTIVE
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map(|_| Self)
            .map_err(|_| "已有一个 API Key 输入窗口打开，请先完成或取消该窗口。".to_string())
    }
}

impl Drop for PromptSingleFlightGuard {
    fn drop(&mut self) {
        PROMPT_KEY_ACTIVE.store(false, Ordering::SeqCst);
    }
}

#[derive(Debug, Serialize)]
pub struct ProviderView {
    pub id: String,
    pub label: String,
    pub base_url: String,
    pub model: String,
    pub requires_key: bool,
    pub key_masked: Option<String>,
    /// 已保存 API Key 严格绑定的规整目标地址（旧版未记录时隐式等同于已保存的 `base_url`）。
    pub key_base_url: Option<String>,
    pub active: bool,
}

#[derive(Debug, Serialize)]
pub struct TestResult {
    pub ok: bool,
    /// `true` 表示服务端返回了非空模型列表且确认包含当前模型；
    /// 合法空列表返回 `ok: true, model_verified: false` 以区分「地址连通」与「模型已校验」。
    pub model_verified: bool,
    pub model: String,
    pub latency_ms: u128,
    pub message: String,
    pub models: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct ProviderModelsResult {
    pub models: Vec<String>,
    pub latency_ms: u128,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum PromptKeyResult {
    Saved { mask: String, base_url: String },
    Draft { draft_id: String, mask: String, base_url: String },
    Cancelled,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct CommitDraftResult {
    pub mask: String,
    pub base_url: String,
}

#[derive(Debug, Deserialize)]
struct HelperPromptOutput {
    action: String,
    #[serde(default)]
    key: Option<String>,
}

#[tauri::command]
pub fn list_providers(app: AppHandle) -> Vec<ProviderView> {
    let active_id = providers::active_id(&app);
    providers::presets()
        .into_iter()
        .map(|preset| {
            let resolved = providers::resolve(&app, &preset.id).unwrap_or(preset);
            let (key_masked, explicit_bound) = secrets::key_binding_meta(&app, &resolved.id);
            let key_base_url = explicit_bound.or_else(|| {
                key_masked
                    .as_ref()
                    .map(|_| secrets::normalize_base_url(&resolved.base_url))
            });
            ProviderView {
                key_masked,
                key_base_url,
                active: resolved.id == active_id,
                id: resolved.id,
                label: resolved.label,
                base_url: resolved.base_url,
                model: resolved.model,
                requires_key: resolved.requires_key,
            }
        })
        .collect()
}

/// 校验并规整 `base_url`：保存、绑定 Key、获取模型列表和「测试连接」共用同一套规则，
/// 杜绝明文 http 向非本机地址发送 API Key。
fn validate_base_url(base_url: &str) -> Result<String, String> {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return Err("base_url 不能为空".to_string());
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return Err("base_url 必须以 http:// 或 https:// 开头".to_string());
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|_| "base_url 格式不合法，请检查地址".to_string())?;
    if parsed.fragment().is_some() {
        return Err("base_url 不能包含 # 片段".to_string());
    }
    let normalized = parsed.as_str().trim_end_matches('/').to_string();
    // 明文 http 只允许本地模型（Ollama）；远端一律 https，别把 Key 裸奔发出去。
    // 「是不是本地」和选客户端用同一个判断：使用 reqwest URL 解析器，防止 `@localhost` 绕过。
    if parsed.scheme() == "http" && !crate::is_loopback(&normalized) {
        return Err("远端地址请用 https://；明文 http 只允许本地模型".to_string());
    }
    Ok(normalized)
}

/// 校验并规整一组 (base_url, model)：保存和「测试连接」用同一套规则，
/// 不然会出现「测试通过、保存却被拒」或反过来。
fn validate_endpoint(base_url: &str, model: &str) -> Result<(String, String), String> {
    let trimmed_url = base_url.trim();
    let model = model.trim().to_string();
    if trimmed_url.is_empty() || model.is_empty() {
        return Err("base_url 与 model 不能为空".to_string());
    }
    let base_url = validate_base_url(trimmed_url)?;
    Ok((base_url, model))
}

fn ensure_known_provider(id: &str) -> Result<providers::Provider, String> {
    providers::presets()
        .into_iter()
        .find(|preset| preset.id == id)
        .ok_or_else(|| format!("未知的 provider：{id}"))
}

fn validate_api_key(key: &str) -> Result<&str, String> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err("Key 不能为空".to_string());
    }
    if !trimmed.is_ascii() || trimmed.bytes().any(|b| b.is_ascii_control()) {
        return Err("API Key 包含非法字符或换行，请重新粘贴".to_string());
    }
    Ok(trimmed)
}

/// 原子持久化「地址 + 绑定密钥」：
/// 1. Fail-fast 先读取校验 `settings.json`，并快照同目标地址的原有钥匙串值；
/// 2. 向新目标地址写入钥匙串（失败时原配置与原钥匙串完全不受影响）；
/// 3. 原子更新 `settings.json`（同时落盘 `base_url`、`key_base_url`、`key_mask`；
///    若落盘失败则精确回滚：同地址有旧值就恢复旧值，否则删除新写入的条目）；
/// 4. 两者均成功后，尽力清理旧地址条目与遗留 `provider:<id>` 条目，不留孤儿密钥。
fn save_bound_key_with_ops<FG, FS, FD, FDL>(
    settings_path: &Path,
    id: &str,
    base_url: &str,
    key: &str,
    mut get_endpoint_key: FG,
    mut set_endpoint_key: FS,
    mut delete_endpoint_key: FD,
    mut delete_legacy: FDL,
) -> Result<(String, String), String>
where
    FG: FnMut(&str, &str) -> Result<Option<String>, String>,
    FS: FnMut(&str, &str, &str) -> Result<(), String>,
    FD: FnMut(&str, &str) -> Result<(), String>,
    FDL: FnMut(&str) -> Result<(), String>,
{
    let new_url = validate_base_url(base_url)?;
    let trimmed_key = validate_api_key(key)?;
    let mask = secrets::mask(trimmed_key);

    // 触碰钥匙串前先校验 settings.json 可读可解析，避免配置损坏时误改/误删钥匙串
    let existing_doc = settings::read_at(settings_path)?;
    let old_bound = existing_doc
        .pointer(&format!("/providers/{id}/key_base_url"))
        .and_then(|v| v.as_str())
        .map(secrets::normalize_base_url)
        .filter(|s| !s.is_empty());

    // 快照同地址原有钥匙串值：落盘失败时精确恢复原可用密钥
    let prev_same_url_key = get_endpoint_key(id, &new_url)?;

    // 先写新地址钥匙串；失败时原配置与原钥匙串完全不受影响
    set_endpoint_key(id, &new_url, trimmed_key)?;

    // 原子更新 settings.json：base_url 与 key_base_url / key_mask 同步落盘
    let update_res = settings::update_at(settings_path, |map| {
        let providers = map
            .entry("providers")
            .or_insert_with(|| json!({}))
            .as_object_mut();
        if let Some(providers) = providers {
            let provider = providers
                .entry(id.to_string())
                .or_insert_with(|| json!({}))
                .as_object_mut();
            if let Some(provider) = provider {
                provider.insert("base_url".into(), json!(new_url));
                provider.insert("key_base_url".into(), json!(new_url));
                provider.insert("key_mask".into(), json!(mask));
                provider.remove("key_legacy_bound");
            }
        }
    });

    if let Err(err) = update_res {
        if let Some(prev_key) = prev_same_url_key {
            let _ = set_endpoint_key(id, &new_url, &prev_key);
        } else {
            let _ = delete_endpoint_key(id, &new_url);
        }
        return Err(err);
    }

    // 两侧均已落盘：清理旧目标地址条目与旧版 legacy 条目
    if let Some(prev) = old_bound {
        if prev != new_url {
            let _ = delete_endpoint_key(id, &prev);
        }
    }
    let _ = delete_legacy(id);

    Ok((mask, new_url))
}

#[tauri::command]
pub fn save_provider(
    app: AppHandle,
    id: String,
    base_url: String,
    model: String,
) -> Result<(), String> {
    let old_resolved = providers::resolve(&app, &id)?;
    let (base_url, model) = validate_endpoint(&base_url, &model)?;
    let old_url = secrets::normalize_base_url(&old_resolved.base_url);

    // 逐字段合并：不能整个对象覆盖，否则会把 key_mask / key_base_url 冲掉。
    // 若是旧版升级用户（有 key_mask 但没有 key_base_url）且修改了 base_url，
    // 先把旧 key 锁定到旧地址，绝不让它静默转发到新地址。
    settings::update(&app, |map| {
        let entry = map
            .entry("providers")
            .or_insert_with(|| json!({}))
            .as_object_mut();
        if let Some(providers) = entry {
            let provider = providers
                .entry(id.clone())
                .or_insert_with(|| json!({}))
                .as_object_mut();
            if let Some(provider) = provider {
                let has_mask = provider
                    .get("key_mask")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| !s.trim().is_empty());
                let has_bound = provider
                    .get("key_base_url")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| !s.trim().is_empty());
                if has_mask && !has_bound && old_url != base_url {
                    provider.insert("key_base_url".into(), json!(old_url));
                    provider.insert("key_legacy_bound".into(), json!(true));
                }
                provider.insert("base_url".into(), json!(base_url));
                provider.insert("model".into(), json!(model));
            }
        }
    })?;

    Ok(())
}

#[tauri::command]
pub fn set_active_provider(app: AppHandle, id: String) -> Result<(), String> {
    let provider = providers::resolve(&app, &id)?;
    if provider.requires_key {
        // 激活前确认该服务商的当前已保存地址真的有绑定 Key，避免确认切换后首查直接报 no_key
        secrets::key_for_app(&app, &provider).map_err(|err| err.message())?;
    }
    settings::update(&app, |map| {
        map.insert("active_provider".into(), json!(id));
    })?;
    Ok(())
}

fn parse_prompt_output(stdout: &[u8]) -> Result<HelperPromptOutput, String> {
    serde_json::from_slice::<HelperPromptOutput>(stdout)
        .map_err(|_| "解析原生密钥弹窗结果失败".to_string())
}

/// 呼出原生 macOS 安全密钥弹窗（`sense-ocr --prompt-key`）。
/// 明文 Key 全程只在原生子进程与 Rust 主进程之间经管道流转，绝不进入 WebView / IPC。
#[tauri::command]
pub async fn prompt_api_key(
    app: AppHandle,
    drafts: State<'_, DraftKeyStore>,
    id: String,
    base_url: String,
    default_mode: Option<String>,
) -> Result<PromptKeyResult, String> {
    let _single_flight = PromptSingleFlightGuard::try_acquire()?;
    let preset = ensure_known_provider(&id)?;
    let normalized_url = validate_base_url(&base_url)?;
    let mode = match default_mode.as_deref() {
        Some("draft") => "draft".to_string(),
        _ => "save".to_string(),
    };

    let binary = capture::ocr_binary()?;
    let label = preset.label.clone();
    let url_for_prompt = normalized_url.clone();

    let _modal_guard = window::MainModalGuard::enter(&app);
    let (ok, stdout, stderr) = tauri::async_runtime::spawn_blocking(move || {
        let mut command = Command::new(&binary);
        command
            .arg("--prompt-key")
            .arg(&label)
            .arg(&url_for_prompt)
            .arg(&mode);
        capture::run_with_timeout(command, PROMPT_KEY_TIMEOUT)
    })
    .await
    .map_err(|err| format!("启动密钥弹窗线程失败：{err}"))??;

    if !ok {
        let msg = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(if msg.is_empty() {
            "原生密钥输入框异常退出".to_string()
        } else {
            msg
        });
    }

    let parsed = parse_prompt_output(&stdout)?;
    match parsed.action.as_str() {
        "cancel" => Ok(PromptKeyResult::Cancelled),
        "draft" => {
            let key = parsed
                .key
                .as_deref()
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .ok_or_else(|| "Key 不能为空".to_string())?;
            let (draft_id, mask) = drafts.insert(&id, &normalized_url, key)?;
            Ok(PromptKeyResult::Draft {
                draft_id,
                mask,
                base_url: normalized_url,
            })
        }
        "save" => {
            let key = parsed
                .key
                .as_deref()
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .ok_or_else(|| "Key 不能为空".to_string())?;
            let path = settings::path(&app)?;
            let (mask, saved_url) = save_bound_key_with_ops(
                &path,
                &id,
                &normalized_url,
                key,
                secrets::get_key_for_endpoint,
                secrets::set_key_for_endpoint,
                secrets::delete_key_for_endpoint,
                secrets::delete_legacy_key,
            )?;
            drafts.remove_for_provider(&id);
            Ok(PromptKeyResult::Saved {
                mask,
                base_url: saved_url,
            })
        }
        _ => Err("未知的密钥弹窗操作".to_string()),
    }
}

/// 将 Rust 内存中已绑定的临时测试 Key（按不透明 `draft_id`）正式写入系统钥匙串并同步落盘地址。
#[tauri::command]
pub fn commit_draft_api_key(
    app: AppHandle,
    drafts: State<'_, DraftKeyStore>,
    id: String,
    base_url: String,
    draft_id: String,
) -> Result<CommitDraftResult, String> {
    let _ = ensure_known_provider(&id)?;
    let normalized_url = validate_base_url(&base_url)?;
    let (key, _mask) = drafts.get(&draft_id, &id, &normalized_url)?;
    let path = settings::path(&app)?;
    let (mask, saved_url) = save_bound_key_with_ops(
        &path,
        &id,
        &normalized_url,
        &key,
        secrets::get_key_for_endpoint,
        secrets::set_key_for_endpoint,
        secrets::delete_key_for_endpoint,
        secrets::delete_legacy_key,
    )?;
    drafts.remove(&draft_id);
    Ok(CommitDraftResult {
        mask,
        base_url: saved_url,
    })
}

/// 立即丢弃 Rust 进程内存中的临时测试 Key。
#[tauri::command]
pub fn discard_draft_api_key(drafts: State<'_, DraftKeyStore>, draft_id: String) {
    drafts.remove(&draft_id);
}

fn clear_api_key_with_ops<FC, FD, FDL>(
    settings_path: &Path,
    id: &str,
    preset_base_url: &str,
    mut clear_drafts: FC,
    mut delete_endpoint_key: FD,
    mut delete_legacy: FDL,
) -> Result<(), String>
where
    FC: FnMut(&str),
    FD: FnMut(&str, &str) -> Result<(), String>,
    FDL: FnMut(&str) -> Result<(), String>,
{
    // Fail-fast：触碰草稿与钥匙串前先校验 settings.json 可读可解析，
    // 防止配置损坏时漏删非默认地址（如 .ai）的真实条目却误删预设（.cn）条目
    let existing_doc = settings::read_at(settings_path)?;
    let bound_url = existing_doc
        .pointer(&format!("/providers/{id}/key_base_url"))
        .and_then(|v| v.as_str())
        .map(secrets::normalize_base_url)
        .filter(|s| !s.is_empty());
    let saved_url = existing_doc
        .pointer(&format!("/providers/{id}/base_url"))
        .and_then(|v| v.as_str())
        .map(secrets::normalize_base_url)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| secrets::normalize_base_url(preset_base_url));

    if let Some(ref url) = bound_url {
        delete_endpoint_key(id, url)?;
    }
    if !saved_url.is_empty() && bound_url.as_deref() != Some(saved_url.as_str()) {
        delete_endpoint_key(id, &saved_url)?;
    }
    delete_legacy(id)?;
    clear_drafts(id);

    settings::update_at(settings_path, |map| {
        let providers = map.get_mut("providers").and_then(|item| item.as_object_mut());
        if let Some(providers) = providers {
            if let Some(provider) = providers.get_mut(id).and_then(|item| item.as_object_mut()) {
                provider.remove("key_mask");
                provider.remove("key_base_url");
                provider.remove("key_legacy_bound");
            }
        }
    })?;
    Ok(())
}

#[tauri::command]
pub fn clear_api_key(
    app: AppHandle,
    drafts: State<'_, DraftKeyStore>,
    id: String,
) -> Result<(), String> {
    let preset = ensure_known_provider(&id)?;
    let path = settings::path(&app)?;
    clear_api_key_with_ops(
        &path,
        &id,
        &preset.base_url,
        |pid| drafts.remove_for_provider(pid),
        secrets::delete_key_for_endpoint,
        secrets::delete_legacy_key,
    )
}

/// 开发期开关：只在 debug 构建里读环境变量，发布版永远返回 null。
#[tauri::command]
pub fn dev_flags() -> serde_json::Value {
    let dev_lookup = if cfg!(debug_assertions) {
        std::env::var("SENSE_DEV_LOOKUP")
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    } else {
        None
    };
    if dev_lookup.is_some() {
        println!("[sense] dev_flags: 触发自动查询 {dev_lookup:?}");
    }
    json!({ "dev_lookup": dev_lookup })
}

async fn fetch_models_with_provider(
    provider: &providers::Provider,
    key: Option<&str>,
) -> Result<ProviderModelsResult, String> {
    if provider.requires_key && key.is_none() {
        return Err("还没填 API Key。先输入或保存 API Key，再获取模型列表。".to_string());
    }
    let client = crate::client_for(&provider.base_url);
    let (latency_ms, models) = openai_compat::list_models(client, provider, key)
        .await
        .map_err(|err| err.message())?;
    Ok(ProviderModelsResult { models, latency_ms })
}

async fn test_connection_with_provider(
    provider: &providers::Provider,
    key: Option<&str>,
) -> TestResult {
    if provider.requires_key && key.is_none() {
        return TestResult {
            ok: false,
            model_verified: false,
            model: provider.model.clone(),
            latency_ms: 0,
            message: "还没填 API Key。先输入或保存 API Key，再测试连接。".to_string(),
            models: Vec::new(),
        };
    }

    // 本地模型要绕开系统代理，和真正查词走同一条路，否则「测试通过、查词不通」
    let client = crate::client_for(&provider.base_url);
    match openai_compat::list_models(client, provider, key).await {
        Ok((latency_ms, models)) => {
            if models.is_empty() {
                return TestResult {
                    ok: true,
                    model_verified: false,
                    model: provider.model.clone(),
                    latency_ms,
                    message: format!(
                        "服务商地址可连通（{}ms），但返回 0 个可发现模型，未能校验 `{}` 是否存在；若该服务商不开放模型列表，请手动核对模型名。",
                        latency_ms, provider.model
                    ),
                    models,
                };
            }
            if !models.iter().any(|item| item == &provider.model) {
                return TestResult {
                    ok: false,
                    model_verified: false,
                    model: provider.model.clone(),
                    latency_ms,
                    message: format!(
                        "连上了，但服务端没有 `{}` 这个模型。可在上方模型列表重新选一个（共 {} 个可用）。",
                        provider.model,
                        models.len()
                    ),
                    models,
                };
            }
            TestResult {
                ok: true,
                model_verified: true,
                model: provider.model.clone(),
                latency_ms,
                message: format!("连接正常，服务端报告 {} 个模型", models.len()),
                models,
            }
        }
        Err(err) => TestResult {
            ok: false,
            model_verified: false,
            model: provider.model.clone(),
            latency_ms: 0,
            message: err.message(),
            models: Vec::new(),
        },
    }
}

fn resolve_request_key(
    app: &AppHandle,
    drafts: &DraftKeyStore,
    id: &str,
    requires_key: bool,
    target_url: &str,
    saved_url: &str,
    draft_id: Option<&str>,
) -> Result<Option<String>, String> {
    if let Some(token) = draft_id.map(str::trim).filter(|s| !s.is_empty()) {
        // 显式指定临时句柄时，严格按该句柄解析，绝不静默退回已保存账号
        let (key, _mask) = drafts.get(token, id, target_url)?;
        return Ok(Some(key));
    }
    secrets::key_for_target(app, id, requires_key, target_url, saved_url)
        .map_err(|err| err.message())
}

/// 从服务商动态拉取全部可用模型列表（走 `GET /models`，不花 token）。
///
/// 允许传表单当前 `base_url` 与不透明 `draft_id`；若未传 `draft_id`，
/// 则严格要求 `base_url` 与已保存 Key 绑定的地址一致，绝不把旧 Key 发往新地址。
#[tauri::command]
pub async fn fetch_provider_models(
    app: AppHandle,
    drafts: State<'_, DraftKeyStore>,
    id: String,
    base_url: Option<String>,
    draft_id: Option<String>,
) -> Result<ProviderModelsResult, String> {
    let mut provider = providers::resolve(&app, &id)?;
    let saved_url = provider.base_url.clone();
    if let Some(url) = base_url {
        provider.base_url = validate_base_url(&url)?;
    }

    let key = resolve_request_key(
        &app,
        &drafts,
        &id,
        provider.requires_key,
        &provider.base_url,
        &saved_url,
        draft_id.as_deref(),
    )?;

    fetch_models_with_provider(&provider, key.as_deref()).await
}

/// 测试连接：走 `/models`，免费且能拿到模型名与延迟。
///
/// 测的是**表单里当前的值**，不落盘；临时 Key 经不透明 `draft_id` 在 Rust 侧解析。
#[tauri::command]
pub async fn test_connection(
    app: AppHandle,
    drafts: State<'_, DraftKeyStore>,
    id: String,
    base_url: Option<String>,
    model: Option<String>,
    draft_id: Option<String>,
) -> Result<TestResult, String> {
    let mut provider = providers::resolve(&app, &id)?;
    let saved_url = provider.base_url.clone();
    if base_url.is_some() || model.is_some() {
        let (url, name) = validate_endpoint(
            base_url.as_deref().unwrap_or(&provider.base_url),
            model.as_deref().unwrap_or(&provider.model),
        )?;
        provider.base_url = url;
        provider.model = name;
    }

    let key = match resolve_request_key(
        &app,
        &drafts,
        &id,
        provider.requires_key,
        &provider.base_url,
        &saved_url,
        draft_id.as_deref(),
    ) {
        Ok(key) => key,
        Err(message) => {
            return Ok(TestResult {
                ok: false,
                model_verified: false,
                model: provider.model.clone(),
                latency_ms: 0,
                message,
                models: Vec::new(),
            });
        }
    };

    Ok(test_connection_with_provider(&provider, key.as_deref()).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_is_trimmed_and_validated_like_save() {
        assert_eq!(
            validate_endpoint(" https://api.deepseek.com/v1/ ", " deepseek-chat ").unwrap(),
            (
                "https://api.deepseek.com/v1".to_string(),
                "deepseek-chat".to_string()
            )
        );
        assert!(
            validate_endpoint("http://127.0.0.1:11434/v1", "m").is_ok(),
            "本地明文 http 放行"
        );
        assert!(
            validate_endpoint("http://api.example.com/v1", "m").is_err(),
            "远端明文 http 拒绝"
        );
        assert!(
            validate_endpoint("http://[::1]:11434/v1", "m").is_ok(),
            "IPv6 本地地址放行"
        );
        assert!(
            validate_endpoint("http://LocalHost:11434/v1", "m").is_ok(),
            "主机名不分大小写"
        );
        assert!(
            validate_endpoint("http://localhost:80@evil.example/v1", "m").is_err(),
            "userinfo 里写 localhost 不能骗过本地判断：Key 会明文发给 @ 后面的主机"
        );
        assert!(validate_endpoint("http://127.0.0.1:1@evil.example/v1", "m").is_err());
        for sneaky in [
            "http://evil.example?@localhost/v1",
            "http://evil.example#@localhost/v1",
            "http://evil.example\\@localhost/v1",
            "http://evil.example:80?@127.0.0.1/v1",
        ] {
            assert!(
                validate_endpoint(sneaky, "m").is_err(),
                "{sneaky}：真实主机是远端，明文 http 必须拒绝"
            );
        }
        assert!(validate_endpoint("ftp://x", "m").is_err());
        assert!(validate_endpoint("", "m").is_err());
        assert!(validate_endpoint("https://a/v1", "  ").is_err());
        assert_eq!(
            validate_base_url(" https://api.moonshot.cn/v1/ ").unwrap(),
            "https://api.moonshot.cn/v1"
        );
        assert!(validate_base_url("https://api.moonshot.cn/v1#frag").is_err());
        assert!(validate_base_url("http://api.moonshot.cn/v1").is_err());
        assert!(validate_base_url("").is_err());
    }

    #[test]
    fn prompt_single_flight_rejects_overlapping_prompts_and_releases_on_drop() {
        let first = PromptSingleFlightGuard::try_acquire().expect("首个弹窗应拿到锁");
        assert!(
            PromptSingleFlightGuard::try_acquire().is_err(),
            "已有原生弹窗打开时必须拒绝并发启动第二个"
        );
        drop(first);
        let second = PromptSingleFlightGuard::try_acquire().expect("释放后可再次打开");
        drop(second);
    }

    #[test]
    fn save_bound_key_persists_url_and_key_together_and_preserves_prior_pair_on_failure() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("sense-bound-key-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("创建临时目录");
        let path = dir.join("settings.json");

        let store = std::cell::RefCell::new(std::collections::HashMap::<String, String>::new());
        let get_op = |id: &str, url: &str| Ok(store.borrow().get(&format!("{id}@{url}")).cloned());
        let set_op = |id: &str, url: &str, k: &str| {
            store.borrow_mut().insert(format!("{id}@{url}"), k.to_string());
            Ok(())
        };
        let del_op = |id: &str, url: &str| {
            store.borrow_mut().remove(&format!("{id}@{url}"));
            Ok(())
        };

        // 先保存 A + Key A
        let (mask_a, url_a) = save_bound_key_with_ops(
            &path,
            "kimi",
            "https://api.moonshot.cn/v1/",
            "sk-kimi-cn-1111",
            get_op,
            set_op,
            del_op,
            |_| Ok(()),
        )
        .expect("首次保存应成功");
        assert_eq!(mask_a, "sk-****1111");
        assert_eq!(url_a, "https://api.moonshot.cn/v1");

        // 含非 ASCII 或换行符的 Key 必须被拦截
        assert!(save_bound_key_with_ops(
            &path,
            "kimi",
            "https://api.moonshot.cn/v1",
            "sk-bad\nkey",
            get_op,
            set_op,
            del_op,
            |_| Ok(()),
        )
        .is_err());

        // 换成 B 时若钥匙串写入失败，必须原样保留 A + Key A
        let fail = save_bound_key_with_ops(
            &path,
            "kimi",
            "https://api.moonshot.ai/v1",
            "sk-kimi-ai-2222",
            get_op,
            |_, _, _| Err("keychain locked".into()),
            |_, _| Ok(()),
            |_| Ok(()),
        );
        assert!(fail.is_err());
        let doc_after_fail = settings::read_at(&path).expect("读取配置");
        assert_eq!(
            doc_after_fail.pointer("/providers/kimi/base_url").and_then(|v| v.as_str()),
            Some("https://api.moonshot.cn/v1")
        );
        assert_eq!(
            doc_after_fail.pointer("/providers/kimi/key_base_url").and_then(|v| v.as_str()),
            Some("https://api.moonshot.cn/v1")
        );
        assert_eq!(
            store.borrow().get("kimi@https://api.moonshot.cn/v1").map(String::as_str),
            Some("sk-kimi-cn-1111")
        );

        // 同地址替换 Key 时若 settings.json 写盘失败（模拟只读目录），必须精确回滚恢复原 Key A
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).expect("设只读");
            let write_fail = save_bound_key_with_ops(
                &path,
                "kimi",
                "https://api.moonshot.cn/v1",
                "sk-kimi-cn-new9",
                get_op,
                set_op,
                del_op,
                |_| Ok(()),
            );
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("恢复权限");
            assert!(write_fail.is_err(), "只读目录写 settings.json 必须失败");
            assert_eq!(
                store.borrow().get("kimi@https://api.moonshot.cn/v1").map(String::as_str),
                Some("sk-kimi-cn-1111"),
                "写盘失败后必须恢复原 Key A，绝不残留新 Key 或误删原 Key"
            );
        }

        // settings.json 损坏时必须 fail-fast，绝不触碰或删除钥匙串中现存的 Key A
        let backup_json = std::fs::read_to_string(&path).expect("备份配置");
        std::fs::write(&path, "{ broken json").expect("写坏配置");
        let corrupt_fail = save_bound_key_with_ops(
            &path,
            "kimi",
            "https://api.moonshot.cn/v1",
            "sk-kimi-cn-new9",
            get_op,
            set_op,
            del_op,
            |_| Ok(()),
        );
        assert!(corrupt_fail.is_err());
        assert_eq!(
            store.borrow().get("kimi@https://api.moonshot.cn/v1").map(String::as_str),
            Some("sk-kimi-cn-1111"),
            "配置损坏时绝不能修改或删除已有钥匙串条目"
        );
        std::fs::write(&path, backup_json).expect("恢复配置");

        // 换成 B 成功：base_url、key_base_url、key_mask 同步切到 B，旧 A 密钥清理
        let (mask_b, url_b) = save_bound_key_with_ops(
            &path,
            "kimi",
            "https://api.moonshot.ai/v1/",
            "sk-kimi-ai-2222",
            get_op,
            set_op,
            del_op,
            |_| Ok(()),
        )
        .expect("切换到 B 应成功");
        assert_eq!(mask_b, "sk-****2222");
        assert_eq!(url_b, "https://api.moonshot.ai/v1");
        let doc_after_ok = settings::read_at(&path).expect("读取配置");
        assert_eq!(
            doc_after_ok.pointer("/providers/kimi/base_url").and_then(|v| v.as_str()),
            Some("https://api.moonshot.ai/v1")
        );
        assert_eq!(
            doc_after_ok.pointer("/providers/kimi/key_base_url").and_then(|v| v.as_str()),
            Some("https://api.moonshot.ai/v1")
        );
        assert!(!store.borrow().contains_key("kimi@https://api.moonshot.cn/v1"));
        assert_eq!(
            store.borrow().get("kimi@https://api.moonshot.ai/v1").map(String::as_str),
            Some("sk-kimi-ai-2222")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clear_api_key_fails_fast_on_corrupt_settings_and_deletes_bound_non_preset_endpoint() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("sense-clear-key-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("创建临时目录");
        let path = dir.join("settings.json");

        // 1. settings.json 损坏时必须 fail-fast，零钥匙串删除、零草稿清理
        std::fs::write(&path, "{ invalid json").expect("写坏配置");
        let deleted = std::cell::RefCell::new(Vec::<String>::new());
        let drafts_cleared = std::cell::Cell::new(false);
        let err = clear_api_key_with_ops(
            &path,
            "kimi",
            "https://api.moonshot.cn/v1",
            |_| drafts_cleared.set(true),
            |id, url| {
                deleted.borrow_mut().push(format!("{id}@{url}"));
                Ok(())
            },
            |id| {
                deleted.borrow_mut().push(format!("legacy:{id}"));
                Ok(())
            },
        );
        assert!(err.is_err(), "损坏的 settings.json 必须拦截删除");
        assert!(deleted.borrow().is_empty(), "配置损坏时绝不能触碰钥匙串");
        assert!(!drafts_cleared.get(), "配置损坏时绝不能误清草稿");

        // 2. 合法的非预设（.ai）配置：精确删除 .ai 绑定条目（不误删 .cn 预设）并清理 settings.json 元数据
        settings::write_at(
            &path,
            &json!({
                "providers": {
                    "kimi": {
                        "base_url": "https://api.moonshot.ai/v1",
                        "key_base_url": "https://api.moonshot.ai/v1",
                        "key_mask": "sk-****ai99",
                        "key_legacy_bound": true
                    }
                }
            }),
        )
        .expect("写合法配置");
        clear_api_key_with_ops(
            &path,
            "kimi",
            "https://api.moonshot.cn/v1",
            |_| drafts_cleared.set(true),
            |id, url| {
                deleted.borrow_mut().push(format!("{id}@{url}"));
                Ok(())
            },
            |id| {
                deleted.borrow_mut().push(format!("legacy:{id}"));
                Ok(())
            },
        )
        .expect("合法配置删除应成功");
        assert!(drafts_cleared.get());
        assert_eq!(
            *deleted.borrow(),
            vec![
                "kimi@https://api.moonshot.ai/v1".to_string(),
                "legacy:kimi".to_string()
            ],
            "只删 .ai 绑定条目与 legacy，不误删未使用的 .cn 预设"
        );
        let after = settings::read_at(&path).expect("读删除后配置");
        assert!(after.pointer("/providers/kimi/key_mask").is_none());
        assert!(after.pointer("/providers/kimi/key_base_url").is_none());
        assert!(after.pointer("/providers/kimi/key_legacy_bound").is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn spawn_models_server(status_line: &'static str, body: &'static str, count: usize) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("绑定端口");
        let port = listener.local_addr().expect("取端口").port();
        std::thread::spawn(move || {
            for _ in 0..count {
                let Ok((mut socket, _)) = listener.accept() else { break };
                let mut buf = [0u8; 2048];
                let _ = socket.read(&mut buf);
                let resp = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes());
                let _ = socket.flush();
            }
        });
        format!("http://127.0.0.1:{port}/v1")
    }

    #[tokio::test]
    async fn fetch_models_enforces_key_and_returns_sorted_models() {
        let missing_provider = providers::Provider {
            id: "kimi".into(),
            label: "Kimi".into(),
            base_url: "https://api.moonshot.cn/v1".into(),
            model: "kimi-k3.2-flash".into(),
            requires_key: true,
        };
        let err = fetch_models_with_provider(&missing_provider, None)
            .await
            .expect_err("需要 Key 但未填时必须拦截");
        assert!(err.contains("API Key"), "{err}");

        let base_url = spawn_models_server(
            "200 OK",
            r#"{"object":"list","data":[{"id":"kimi-k3.2-flash"},{"id":"kimi-k3.1-pro"},{"id":"kimi-k3"}]}"#,
            2,
        );
        let kimi = providers::Provider {
            id: "kimi".into(),
            label: "Kimi".into(),
            base_url: base_url.clone(),
            model: "kimi-k3.2-flash".into(),
            requires_key: true,
        };
        let fetched = fetch_models_with_provider(&kimi, Some("sk-test"))
            .await
            .expect("有 Key 时应返回服务商全部模型");
        assert_eq!(
            fetched.models,
            vec!["kimi-k3", "kimi-k3.1-pro", "kimi-k3.2-flash"]
        );

        let ollama = providers::Provider {
            id: "ollama".into(),
            label: "Ollama".into(),
            base_url,
            model: "kimi-k3".into(),
            requires_key: false,
        };
        let local = fetch_models_with_provider(&ollama, None)
            .await
            .expect("不需要 Key 的服务商可直接拉取");
        assert_eq!(local.models.len(), 3);
    }

    #[tokio::test]
    async fn test_connection_distinguishes_verified_empty_mismatch_and_error_envelopes() {
        let base_url = spawn_models_server(
            "200 OK",
            r#"{"object":"list","data":[{"id":"kimi-k3.2-flash"},{"id":"kimi-k3.1-pro"}]}"#,
            2,
        );
        let matched = providers::Provider {
            id: "kimi".into(),
            label: "Kimi".into(),
            base_url: base_url.clone(),
            model: "kimi-k3.2-flash".into(),
            requires_key: true,
        };
        let ok_res = test_connection_with_provider(&matched, Some("sk-test")).await;
        assert!(ok_res.ok && ok_res.model_verified);
        assert_eq!(ok_res.models, vec!["kimi-k3.1-pro", "kimi-k3.2-flash"]);

        let mismatched = providers::Provider {
            id: "kimi".into(),
            label: "Kimi".into(),
            base_url,
            model: "removed-model".into(),
            requires_key: true,
        };
        let bad_res = test_connection_with_provider(&mismatched, Some("sk-test")).await;
        assert!(!bad_res.ok && !bad_res.model_verified);
        assert!(bad_res.message.contains("模型列表"), "{}", bad_res.message);
        assert_eq!(bad_res.models, vec!["kimi-k3.1-pro", "kimi-k3.2-flash"]);

        // 合法空目录：ok=true 但 model_verified=false，明确告知未能校验模型名
        let empty_url = spawn_models_server("200 OK", r#"{"object":"list","data":[]}"#, 1);
        let empty_p = providers::Provider {
            id: "kimi".into(),
            label: "Kimi".into(),
            base_url: empty_url,
            model: "kimi-k3.2-flash".into(),
            requires_key: true,
        };
        let empty_res = test_connection_with_provider(&empty_p, Some("sk-test")).await;
        assert!(empty_res.ok && !empty_res.model_verified);
        assert!(empty_res.message.contains("0 个可发现模型"), "{}", empty_res.message);

        // HTTP 200 应用层错误信封必须失败
        let app_err_url = spawn_models_server(
            "200 OK",
            r#"{"error":{"message":"invalid api key sk-secret-marker-999"}}"#,
            1,
        );
        let app_err_p = providers::Provider {
            id: "kimi".into(),
            label: "Kimi".into(),
            base_url: app_err_url,
            model: "kimi-k3.2-flash".into(),
            requires_key: true,
        };
        let app_err_res =
            test_connection_with_provider(&app_err_p, Some("sk-secret-marker-999")).await;
        assert!(!app_err_res.ok && !app_err_res.model_verified);
        assert!(!app_err_res.message.contains("sk-secret-marker-999"));

        // HTTP 200 未知 JSON 对象必须失败
        let malformed_url = spawn_models_server("200 OK", r#"{"hello":"world"}"#, 1);
        let malformed_p = providers::Provider {
            id: "kimi".into(),
            label: "Kimi".into(),
            base_url: malformed_url,
            model: "kimi-k3.2-flash".into(),
            requires_key: true,
        };
        let malformed_res = test_connection_with_provider(&malformed_p, Some("sk-test")).await;
        assert!(!malformed_res.ok && !malformed_res.model_verified);

        // HTTP 400 回显密钥绝不能透传到设置页报错
        let reflect_url = spawn_models_server(
            "400 Bad Request",
            r#"{"error":{"message":"bad token DUMMY-SECRET-MARKER-777"}}"#,
            1,
        );
        let reflect_p = providers::Provider {
            id: "kimi".into(),
            label: "Kimi".into(),
            base_url: reflect_url,
            model: "kimi-k3.2-flash".into(),
            requires_key: true,
        };
        let reflect_res =
            test_connection_with_provider(&reflect_p, Some("DUMMY-SECRET-MARKER-777")).await;
        assert!(!reflect_res.ok);
        assert!(
            !reflect_res.message.contains("DUMMY-SECRET-MARKER-777"),
            "上游回显密钥绝不能泄露到界面：{}",
            reflect_res.message
        );
    }
}
