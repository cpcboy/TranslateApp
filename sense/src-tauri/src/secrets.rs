//! 密钥读写、目标地址绑定、临时草稿句柄与错误脱敏：
//! 只走 macOS Keychain（`keyring` → Security.framework）与进程内存草稿表。
//!
//! 这里没有任何「把明文 Key 交给前端」或「接收前端明文 Key」的接口。
//! 前端只能拿到掩码（`sk-****abcd`）与不透明临时句柄（`draft_id`）。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use sha2::{Digest, Sha256};

use crate::settings;

const SERVICE: &str = "com.sense.app";

/// 规整接入点 URL 作为凭证绑定标识：
/// - 合法 URL 走 `reqwest::Url::parse`（协议与主机小写、默认端口 443/80 归并、剥离 `#fragment`、保留区分账号的路径与查询串）；
/// - 去掉末尾斜杠与首尾空白。
pub fn normalize_base_url(url: &str) -> String {
    let trimmed = url.trim();
    if let Ok(mut parsed) = reqwest::Url::parse(trimmed) {
        parsed.set_fragment(None);
        return parsed.as_str().trim_end_matches('/').to_string();
    }
    trimmed.trim_end_matches('/').to_string()
}

fn legacy_account(provider: &str) -> String {
    format!("provider:{provider}")
}

/// 目标地址绑定的 Keychain 账号名：不同区域（`.cn` vs `.ai`）或不同网关路径隔离存储。
pub fn endpoint_account(provider: &str, normalized_base_url: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(normalized_base_url.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    format!("provider:{provider}@{hex}")
}

/// 不可逆的完整 256-bit 凭证绑定指纹（存入 `settings.json` 的 `key_fingerprint`）。
///
/// 绝不用 4 位掩码后缀代表账号身份：只有当钥匙串条目的完整 SHA-256 指纹与配置中记录一致、
/// 且不存在旧版 `provider:<id>` 冲突条目时，才允许发送凭证。
pub fn key_fingerprint(provider: &str, normalized_base_url: &str, key: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"sense-key-v1\n");
    hasher.update(provider.as_bytes());
    hasher.update(b"\n");
    hasher.update(normalized_base_url.as_bytes());
    hasher.update(b"\n");
    hasher.update(key.trim().as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    hex
}

fn entry_for_account(account: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new(SERVICE, account).map_err(|err| format!("打开钥匙串失败: {err}"))
}

/// 只暴露掩码：`sk-****abcd`。长度不足时一律 `****`。
pub fn mask(key: &str) -> String {
    let chars: Vec<char> = key.chars().collect();
    if chars.len() < 8 {
        return "****".to_string();
    }
    let tail: String = chars[chars.len() - 4..].iter().collect();
    let prefix = if key.starts_with("sk-") { "sk-" } else { "" };
    format!("{prefix}****{tail}")
}

pub fn set_key_for_endpoint(provider: &str, base_url: &str, key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("Key 不能为空".to_string());
    }
    let normalized = normalize_base_url(base_url);
    entry_for_account(&endpoint_account(provider, &normalized))?
        .set_password(key)
        .map_err(|err| format!("写入钥匙串失败: {err}"))
}

pub fn get_key_for_endpoint(provider: &str, base_url: &str) -> Result<Option<String>, String> {
    let normalized = normalize_base_url(base_url);
    match entry_for_account(&endpoint_account(provider, &normalized))?.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(err) => Err(format!("读取钥匙串失败: {err}")),
    }
}

pub fn set_legacy_key(provider: &str, key: &str) -> Result<(), String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("Key 不能为空".to_string());
    }
    entry_for_account(&legacy_account(provider))?
        .set_password(key)
        .map_err(|err| format!("写入钥匙串失败: {err}"))
}

pub fn get_legacy_key(provider: &str) -> Result<Option<String>, String> {
    match entry_for_account(&legacy_account(provider))?.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(err) => Err(format!("读取钥匙串失败: {err}")),
    }
}

pub fn delete_key_for_endpoint(provider: &str, base_url: &str) -> Result<(), String> {
    let normalized = normalize_base_url(base_url);
    match entry_for_account(&endpoint_account(provider, &normalized))?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(err) => Err(format!("删除钥匙串条目失败: {err}")),
    }
}

pub fn delete_legacy_key(provider: &str) -> Result<(), String> {
    match entry_for_account(&legacy_account(provider))?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(err) => Err(format!("删除钥匙串条目失败: {err}")),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoundKeyError {
    Missing,
    DestinationMismatch { bound_url: String },
    /// 旧版本升级上来的密钥尚未经用户显式确认目标地址，禁止自动发送。
    UnconfirmedLegacy,
    /// `settings.json` 与钥匙串条目存在冲突（例如回退旧版后更换过 Key），禁止静默复用旧账号。
    AccountConflict,
    Keychain(String),
}

impl BoundKeyError {
    pub fn message(&self) -> String {
        match self {
            BoundKeyError::Missing => {
                "还没接入模型。去设置输入并保存一个 API Key，30 秒搞定。".to_string()
            }
            BoundKeyError::DestinationMismatch { bound_url } => format!(
                "当前 Base URL 与已保存 API Key 绑定的地址（{bound_url}）不一致，已阻止向未确认地址发送密钥。请先为当前地址重新输入并保存 API Key。"
            ),
            BoundKeyError::UnconfirmedLegacy => {
                "检测到旧版已保存的 API Key 尚未确认绑定地址，为防止将旧密钥发往错误服务器已暂停请求。请打开设置核对 Base URL 并点击「确认绑定至当前地址」，或重新输入 Key。"
                    .to_string()
            }
            BoundKeyError::AccountConflict => {
                "检测到本机钥匙串与当前设置不一致（可能曾回退旧版并更换或删除过 Key），为防止误用旧账号已暂停请求。请打开设置重新输入并保存 API Key。"
                    .to_string()
            }
            BoundKeyError::Keychain(err) => err.clone(),
        }
    }
}

/// 纯函数：严格校验 `settings.json` 元信息与钥匙串条目的一致性：
/// 1. `key_mask` 缺失时一律返回 `Missing`，绝不静默复活残留的端点条目或旧版条目（防止回退旧版删 Key 后再升级复活旧 Key）；
/// 2. 只有 `key_mask` 没有显式 `key_base_url` 时返回 `UnconfirmedLegacy`，绝不靠已保存的 `base_url` 猜测目标地址（防止升级后把 B 的旧 Key 自动发往 A）；
/// 3. 存在旧版 `provider:<id>` 冲突条目或 256-bit `key_fingerprint` 不一致时返回 `AccountConflict`，绝不靠 4 位掩码后缀判定账号身份。
pub fn resolve_bound_key<FE, FL>(
    provider_id: &str,
    target_url: &str,
    key_mask: Option<&str>,
    key_base_url: Option<&str>,
    expected_fingerprint: Option<&str>,
    mut get_endpoint: FE,
    mut get_legacy: FL,
) -> Result<String, BoundKeyError>
where
    FE: FnMut(&str, &str) -> Result<Option<String>, String>,
    FL: FnMut(&str) -> Result<Option<String>, String>,
{
    let target = normalize_base_url(target_url);
    if target.is_empty() {
        return Err(BoundKeyError::Missing);
    }

    let Some(expected_mask) = key_mask.map(str::trim).filter(|m| !m.is_empty()) else {
        // 设置里已没有 key_mask（例如未设置或在旧版里点过删除）：绝不读取或复活任何残余钥匙串条目
        return Err(BoundKeyError::Missing);
    };

    let Some(bound) = key_base_url
        .map(normalize_base_url)
        .filter(|value| !value.is_empty())
    else {
        // 旧版升级记录没有显式确认过 key_base_url：必须由用户在设置页核对地址并显式确认一次
        return Err(BoundKeyError::UnconfirmedLegacy);
    };

    if target != bound {
        return Err(BoundKeyError::DestinationMismatch { bound_url: bound });
    }

    // 本版本保存/确认时会清理旧版 provider:<id>；若此处仍存在旧版条目，说明旧版覆盖过凭证，直接判冲突
    if get_legacy(provider_id)
        .map_err(BoundKeyError::Keychain)?
        .is_some()
    {
        return Err(BoundKeyError::AccountConflict);
    }

    let Some(key) = get_endpoint(provider_id, &target).map_err(BoundKeyError::Keychain)? else {
        return Err(BoundKeyError::Missing);
    };

    let Some(expected_fp) = expected_fingerprint
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        // 缺少完整 256-bit 绑定指纹（绝不把 4 位掩码后缀当成账号身份证明）
        if mask(&key) != expected_mask {
            return Err(BoundKeyError::AccountConflict);
        }
        return Err(BoundKeyError::UnconfirmedLegacy);
    };

    if key_fingerprint(provider_id, &target, &key) != expected_fp || mask(&key) != expected_mask {
        return Err(BoundKeyError::AccountConflict);
    }

    Ok(key)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyBindingStatus {
    None,
    Bound,
    LegacyUnconfirmed,
    Conflict,
    Damaged,
}

impl KeyBindingStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            KeyBindingStatus::None => "none",
            KeyBindingStatus::Bound => "bound",
            KeyBindingStatus::LegacyUnconfirmed => "legacy_unconfirmed",
            KeyBindingStatus::Conflict => "conflict",
            KeyBindingStatus::Damaged => "damaged",
        }
    }
}

/// 纯函数：计算设置页应展示的凭证绑定状态，同时不静默掩盖冲突或未确认旧版密钥。
pub fn inspect_key_status<FE, FL>(
    provider_id: &str,
    key_mask: Option<&str>,
    key_base_url: Option<&str>,
    expected_fingerprint: Option<&str>,
    get_endpoint: FE,
    get_legacy: FL,
) -> (KeyBindingStatus, Option<String>)
where
    FE: FnMut(&str, &str) -> Result<Option<String>, String>,
    FL: FnMut(&str) -> Result<Option<String>, String>,
{
    let Some(_) = key_mask.map(str::trim).filter(|m| !m.is_empty()) else {
        return (KeyBindingStatus::None, None);
    };
    let Some(bound) = key_base_url
        .map(normalize_base_url)
        .filter(|s| !s.is_empty())
    else {
        return (KeyBindingStatus::LegacyUnconfirmed, None);
    };
    match resolve_bound_key(
        provider_id,
        &bound,
        key_mask,
        Some(&bound),
        expected_fingerprint,
        get_endpoint,
        get_legacy,
    ) {
        Ok(_) => (KeyBindingStatus::Bound, Some(bound)),
        Err(BoundKeyError::UnconfirmedLegacy) => (KeyBindingStatus::LegacyUnconfirmed, None),
        Err(BoundKeyError::AccountConflict | BoundKeyError::Missing) => {
            (KeyBindingStatus::Conflict, None)
        }
        Err(BoundKeyError::DestinationMismatch { .. } | BoundKeyError::Keychain(_)) => {
            (KeyBindingStatus::Conflict, None)
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct KeyBindingState {
    pub key_mask: Option<String>,
    pub key_base_url: Option<String>,
    pub key_fingerprint: Option<String>,
}

/// 从已读取且严格校验过的 `settings.json` 文档提取某 provider 的凭证元信息。
pub fn key_binding_from_doc(
    doc: &serde_json::Value,
    id: &str,
) -> Result<KeyBindingState, String> {
    // 复用严格形状校验：providers 为非对象、providers[id] 为 null 或字段类型错误一律 fail-closed
    let _ = crate::providers::validate_provider_record(doc, id)?;
    let key_mask = doc
        .pointer(&format!("/providers/{id}/key_mask"))
        .and_then(|item| item.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let key_base_url = doc
        .pointer(&format!("/providers/{id}/key_base_url"))
        .and_then(|item| item.as_str())
        .map(normalize_base_url)
        .filter(|s| !s.is_empty());
    let key_fingerprint = doc
        .pointer(&format!("/providers/{id}/key_fingerprint"))
        .and_then(|item| item.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    Ok(KeyBindingState {
        key_mask,
        key_base_url,
        key_fingerprint,
    })
}

/// 读取 settings.json 中某 provider 的凭证绑定状态；配置文件或记录损坏时 fail-closed 返回错误。
pub fn key_binding_state(app: &tauri::AppHandle, id: &str) -> Result<KeyBindingState, String> {
    let value = settings::read_value(app)?;
    key_binding_from_doc(&value, id)
}

/// 为某次请求（目标地址 `target_url`）取出严格校验通过的已保存 Key。
pub fn key_for_target(
    app: &tauri::AppHandle,
    provider_id: &str,
    requires_key: bool,
    target_url: &str,
) -> Result<Option<String>, BoundKeyError> {
    if !requires_key {
        return Ok(None);
    }
    let state = key_binding_state(app, provider_id).map_err(BoundKeyError::Keychain)?;
    resolve_bound_key(
        provider_id,
        target_url,
        state.key_mask.as_deref(),
        state.key_base_url.as_deref(),
        state.key_fingerprint.as_deref(),
        get_key_for_endpoint,
        get_legacy_key,
    )
    .map(Some)
}

/// 查词、长文、阅读辅助、截屏、朗读统一入口：校验已保存 Key 严格绑定于当前 provider 的 `base_url`。
pub fn key_for_app(
    app: &tauri::AppHandle,
    provider: &crate::providers::Provider,
) -> Result<Option<String>, BoundKeyError> {
    key_for_target(app, &provider.id, provider.requires_key, &provider.base_url)
}

// ───────────────────────── 不透明临时测试 Key 存储（仅驻留 Rust 内存） ─────────────────────────

#[derive(Debug, Clone)]
struct DraftEntry {
    provider_id: String,
    base_url: String,
    key: String,
    mask: String,
}

#[derive(Default)]
pub struct DraftKeyStore {
    entries: Mutex<HashMap<String, DraftEntry>>,
}

fn generate_draft_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let mut bytes = [0u8; 16];
    let filled = std::fs::File::open("/dev/urandom")
        .and_then(|mut file| {
            use std::io::Read;
            file.read_exact(&mut bytes)
        })
        .is_ok();
    if !filled {
        let mut hasher = Sha256::new();
        hasher.update(std::process::id().to_le_bytes());
        hasher.update(COUNTER.fetch_add(1, Ordering::SeqCst).to_le_bytes());
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        hasher.update(nanos.to_le_bytes());
        let digest = hasher.finalize();
        bytes.copy_from_slice(&digest[..16]);
    }
    let mut hex = String::with_capacity(32);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    format!("draft-{hex}")
}

impl DraftKeyStore {
    /// 存入临时测试 Key（绑定到 provider 与规整后的 base_url），只返回不透明句柄与掩码。
    pub fn insert(
        &self,
        provider_id: &str,
        base_url: &str,
        key: &str,
    ) -> Result<(String, String), String> {
        let trimmed = key.trim();
        if trimmed.is_empty() {
            return Err("Key 不能为空".to_string());
        }
        if !trimmed.is_ascii() || trimmed.bytes().any(|b| b.is_ascii_control()) {
            return Err("API Key 包含非法字符或换行，请重新粘贴".to_string());
        }
        let normalized = normalize_base_url(base_url);
        let draft_id = generate_draft_id();
        let masked = mask(trimmed);
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // 每个 provider 至多保留当前一条草稿，避免反复测试堆积旧密钥
        guard.retain(|_, entry| entry.provider_id != provider_id);
        guard.insert(
            draft_id.clone(),
            DraftEntry {
                provider_id: provider_id.to_string(),
                base_url: normalized,
                key: trimmed.to_string(),
                mask: masked.clone(),
            },
        );
        Ok((draft_id, masked))
    }

    /// 按不透明句柄取临时 Key；严格核对 provider 与规整后的目标地址，防止串发。
    pub fn get(
        &self,
        draft_id: &str,
        provider_id: &str,
        base_url: &str,
    ) -> Result<(String, String), String> {
        let normalized = normalize_base_url(base_url);
        let guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(entry) = guard.get(draft_id) else {
            return Err("临时 API Key 已失效，请重新输入。".to_string());
        };
        if entry.provider_id != provider_id || entry.base_url != normalized {
            return Err("临时 API Key 与当前服务商或 Base URL 不匹配，已阻止发送。".to_string());
        }
        Ok((entry.key.clone(), entry.mask.clone()))
    }

    pub fn remove(&self, draft_id: &str) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.remove(draft_id);
    }

    pub fn remove_for_provider(&self, provider_id: &str) {
        let mut guard = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.retain(|_, entry| entry.provider_id != provider_id);
    }
}

// ───────────────────────── 错误信息与日志脱敏 ─────────────────────────

fn percent_encode_ascii(input: &str, lowercase: bool) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            use std::fmt::Write;
            if lowercase {
                let _ = write!(&mut out, "%{byte:02x}");
            } else {
                let _ = write!(&mut out, "%{byte:02X}");
            }
        }
    }
    out
}

fn replace_ascii_case_insensitive(input: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() || !needle.is_ascii() {
        return input.replace(needle, replacement);
    }
    let hay_bytes = input.as_bytes();
    let needle_bytes = needle.as_bytes();
    if needle_bytes.len() > hay_bytes.len() {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < hay_bytes.len() {
        if i + needle_bytes.len() <= hay_bytes.len()
            && hay_bytes[i..i + needle_bytes.len()].eq_ignore_ascii_case(needle_bytes)
        {
            out.push_str(replacement);
            i += needle_bytes.len();
        } else {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+' | b'/' | b'=' | b':')
}

/// 清除文本中可能被上游回显的密钥（已知活跃 Key 的原文、大小写折叠、JSON 转义/斜杠转义、
/// 大小写 URL 编码形式，以及 `Bearer ...`、`sk-...` 等常见凭证形态）。
pub fn redact_secrets(text: &str, known_secrets: &[&str]) -> String {
    let mut out = text.to_string();
    for secret in known_secrets {
        let trimmed = secret.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut variants: Vec<String> = vec![trimmed.to_string()];
        if let Ok(json_quoted) = serde_json::to_string(trimmed) {
            let json_inner = json_quoted
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(&json_quoted)
                .to_string();
            if json_inner != trimmed {
                variants.push(json_inner.clone());
            }
            if json_inner.contains('/') {
                variants.push(json_inner.replace('/', "\\/"));
            }
        }
        let pct_upper = percent_encode_ascii(trimmed, false);
        if pct_upper != trimmed {
            variants.push(pct_upper);
            variants.push(percent_encode_ascii(trimmed, true));
        }

        for variant in variants {
            if variant.is_empty() {
                continue;
            }
            if out.contains(&variant) {
                out = out.replace(&variant, "[REDACTED]");
            }
            if variant.len() >= 6 && variant.is_ascii() {
                out = replace_ascii_case_insensitive(&out, &variant, "[REDACTED]");
            }
        }
    }

    // 脱敏 `Bearer <token>`（支持空格/制表符/换行及引号包裹，不区分大小写）
    out = redact_bearer_tokens(&out);
    // 脱敏 `sk-<token>`（长度 >= 6 的后缀，含 `:` 分隔的复合 token）
    out = redact_sk_tokens(&out);
    out
}

fn redact_bearer_tokens(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if prev_ok
            && i + 7 <= bytes.len()
            && bytes[i..i + 6].eq_ignore_ascii_case(b"bearer")
            && bytes[i + 6].is_ascii_whitespace()
        {
            out.push_str(&input[i..i + 6]);
            let mut j = i + 6;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                out.push(bytes[j] as char);
                j += 1;
            }
            let quote = if j < bytes.len() && matches!(bytes[j], b'"' | b'\'') {
                let q = bytes[j];
                out.push(q as char);
                j += 1;
                Some(q)
            } else {
                None
            };
            let tok_start = j;
            while j < bytes.len() && is_token_char(bytes[j]) {
                j += 1;
            }
            if j > tok_start {
                out.push_str("[REDACTED]");
                if let Some(q) = quote {
                    if j < bytes.len() && bytes[j] == q {
                        out.push(q as char);
                        j += 1;
                    }
                }
                i = j;
                continue;
            }
            i = tok_start;
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn redact_sk_tokens(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if prev_ok
            && i + 3 <= bytes.len()
            && bytes[i].eq_ignore_ascii_case(&b's')
            && bytes[i + 1].eq_ignore_ascii_case(&b'k')
            && bytes[i + 2] == b'-'
        {
            let mut j = i + 3;
            while j < bytes.len() && is_token_char(bytes[j]) {
                j += 1;
            }
            if j - (i + 3) >= 6 {
                out.push_str("[REDACTED]");
                i = j;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_keeps_only_last_four() {
        assert_eq!(mask("sk-1234567890abcd"), "sk-****abcd");
        assert_eq!(mask("12345678"), "****5678");
    }

    #[test]
    fn normalize_and_endpoint_account_separate_regions_and_paths() {
        assert_eq!(
            normalize_base_url(" HTTPS://API.MOONSHOT.CN:443/v1/// "),
            "https://api.moonshot.cn/v1"
        );
        assert_eq!(
            normalize_base_url("https://api.moonshot.cn/v1#frag"),
            "https://api.moonshot.cn/v1",
            "#fragment 必须被剥离"
        );
        assert_ne!(
            endpoint_account("kimi", &normalize_base_url("https://api.moonshot.cn/v1")),
            endpoint_account("kimi", &normalize_base_url("https://api.moonshot.ai/v1"))
        );
        assert_ne!(
            endpoint_account("kimi", &normalize_base_url("https://gw.example/team-a/v1")),
            endpoint_account("kimi", &normalize_base_url("https://gw.example/team-b/v1"))
        );
    }

    #[test]
    fn bound_key_never_forwards_to_different_endpoint() {
        let called_keychain = std::cell::Cell::new(false);
        let fp = key_fingerprint("kimi", "https://api.moonshot.cn/v1", "sk-secret-cn-1111");
        let err = resolve_bound_key(
            "kimi",
            "https://api.moonshot.ai/v1",
            Some("sk-****1111"),
            Some("https://api.moonshot.cn/v1"),
            Some(&fp),
            |_, _| {
                called_keychain.set(true);
                Ok(Some("sk-secret-cn-1111".into()))
            },
            |_| {
                called_keychain.set(true);
                Ok(Some("legacy".into()))
            },
        )
        .expect_err("目标地址与绑定地址不一致时必须阻止读取并报错");
        assert!(!called_keychain.get(), "地址不匹配时绝不能去读钥匙串");
        assert!(matches!(err, BoundKeyError::DestinationMismatch { .. }));

        // 匹配的地址且指纹一致且无 legacy 冲突：正常返回对应端点密钥
        let ok = resolve_bound_key(
            "kimi",
            "https://api.moonshot.cn/v1/",
            Some("sk-****1111"),
            Some("https://api.moonshot.cn/v1"),
            Some(&fp),
            |_, url| {
                assert_eq!(url, "https://api.moonshot.cn/v1");
                Ok(Some("sk-secret-cn-1111".into()))
            },
            |_| Ok(None),
        )
        .expect("绑定地址与指纹匹配应返回密钥");
        assert_eq!(ok, "sk-secret-cn-1111");
    }

    #[test]
    fn legacy_upgrade_and_rollback_conflicts_require_confirmation_and_never_revive_deleted_keys() {
        // 1. 旧版升级（有 key_mask 无 key_base_url）：绝不猜测目标地址并自动发往 A，必须返回 UnconfirmedLegacy
        let called = std::cell::Cell::new(false);
        let upgrade_err = resolve_bound_key(
            "deepseek",
            "https://api.deepseek.com/v1",
            Some("****forB"),
            None,
            None,
            |_, _| {
                called.set(true);
                Ok(None)
            },
            |_| {
                called.set(true);
                Ok(Some("sk-for-B-secret-forB".into()))
            },
        );
        assert_eq!(upgrade_err, Err(BoundKeyError::UnconfirmedLegacy));
        assert!(!called.get(), "未确认旧版密钥绝不触碰钥匙串");

        // 2. 回退旧版替换 Key 再升回：旧版写了 legacy 条目并改了 key_mask，同时保留了 bound 端点条目 -> 必须判 AccountConflict
        let fp_orig = key_fingerprint("deepseek", "https://api.deepseek.com/v1", "sk-original-1111");
        let conflict_legacy = resolve_bound_key(
            "deepseek",
            "https://api.deepseek.com/v1",
            Some("sk-****ered"),
            Some("https://api.deepseek.com/v1"),
            Some(&fp_orig),
            |_, _| Ok(Some("sk-original-1111".into())),
            |_| Ok(Some("sk-reentered-ered".into())),
        );
        assert_eq!(conflict_legacy, Err(BoundKeyError::AccountConflict));

        // 即使两个 Key 恰好拥有完全相同的后 4 位，256-bit 指纹不同依然必须判 AccountConflict
        let same_suffix_conflict = resolve_bound_key(
            "deepseek",
            "https://api.deepseek.com/v1",
            Some("sk-****1111"),
            Some("https://api.deepseek.com/v1"),
            Some(&fp_orig),
            |_, _| Ok(Some("sk-DIFFERENT-1111".into())),
            |_| Ok(None),
        );
        assert_eq!(same_suffix_conflict, Err(BoundKeyError::AccountConflict));

        // 3. 回退旧版删除 Key 再升回：settings.json 没有 key_mask，即使端点条目仍残留在钥匙串也绝不复活
        let deleted_err = resolve_bound_key(
            "deepseek",
            "https://api.deepseek.com/v1",
            None,
            Some("https://api.deepseek.com/v1"),
            Some(&fp_orig),
            |_, _| Ok(Some("sk-original-1111".into())),
            |_| Ok(None),
        );
        assert_eq!(deleted_err, Err(BoundKeyError::Missing));

        // 4. 缺失 key_fingerprint 时绝不把 4 位后缀当成身份证明
        let no_fp = resolve_bound_key(
            "deepseek",
            "https://api.deepseek.com/v1",
            Some("sk-****1111"),
            Some("https://api.deepseek.com/v1"),
            None,
            |_, _| Ok(Some("sk-original-1111".into())),
            |_| Ok(None),
        );
        assert_eq!(no_fp, Err(BoundKeyError::UnconfirmedLegacy));

        // 5. 空目标地址或空白 meta 必须返回 Missing
        let empty = resolve_bound_key(
            "deepseek",
            "   ",
            Some("   "),
            Some("   "),
            None,
            |_, _| Ok(Some("should-not-read".into())),
            |_| Ok(Some("should-not-read".into())),
        );
        assert_eq!(empty, Err(BoundKeyError::Missing));
    }

    #[test]
    fn draft_key_store_enforces_provider_and_base_url_binding() {
        let store = DraftKeyStore::default();
        let (draft_id, masked) = store
            .insert("kimi", "https://api.moonshot.cn/v1/", "sk-draft-secret-9999")
            .expect("存入草稿");
        assert!(draft_id.starts_with("draft-"));
        assert_eq!(masked, "sk-****9999");

        let (key, _) = store
            .get(&draft_id, "kimi", "https://api.moonshot.cn/v1")
            .expect("同服务商同地址应命中");
        assert_eq!(key, "sk-draft-secret-9999");

        assert!(
            store.get(&draft_id, "kimi", "https://api.moonshot.ai/v1").is_err(),
            "换区域地址必须拒绝使用旧草稿 Key"
        );
        assert!(
            store.get(&draft_id, "deepseek", "https://api.moonshot.cn/v1").is_err(),
            "换服务商必须拒绝使用旧草稿 Key"
        );

        store.remove(&draft_id);
        assert!(store.get(&draft_id, "kimi", "https://api.moonshot.cn/v1").is_err());
    }

    #[test]
    fn redact_secrets_strips_exact_key_bearer_and_sk_tokens() {
        let secret = "custom-marker-secret-42";
        let raw = format!("HTTP 400: invalid key '{secret}' in Authorization: Bearer {secret} and sk-live99887766");
        let clean = redact_secrets(&raw, &[secret]);
        assert!(!clean.contains(secret), "{clean}");
        assert!(!clean.contains("sk-live99887766"), "{clean}");
        assert!(clean.contains("[REDACTED]"), "{clean}");

        // 覆盖 JSON 斜杠转义、大小写折叠、小写百分号编码、Bearer 制表符/引号以及带冒号的 sk- token
        let slash_secret = "gw_prod/abc123+xyz456=";
        let json_reflected = r#"{"error":"bad gw_prod\/abc123+xyz456= and gw_prod%2fabc123%2bxyz456%3d"}"#;
        let clean_json = redact_secrets(json_reflected, &[slash_secret]);
        assert!(!clean_json.contains("abc123"), "{clean_json}");
        assert!(!clean_json.contains("xyz456"), "{clean_json}");

        let case_secret = "DUMMY-SECRET-MARKER-777";
        let clean_case = redact_secrets("invalid dummy-secret-marker-777", &[case_secret]);
        assert!(!clean_case.contains("dummy-secret-marker"), "{clean_case}");

        let delim_raw = "Bearer\tTAB-SECRET-9999 and Authorization: Bearer \"QUOTED-SECRET-9999\" and sk-abcdef:tailsecret999";
        let clean_delim = redact_secrets(delim_raw, &[]);
        assert!(!clean_delim.contains("TAB-SECRET-9999"), "{clean_delim}");
        assert!(!clean_delim.contains("QUOTED-SECRET-9999"), "{clean_delim}");
        assert!(!clean_delim.contains("tailsecret999"), "{clean_delim}");

        // 多字节 Unicode / 中文 / Emoji 混合场景无 panic 且完整脱敏
        let unicode_raw = "🚫 鉴权失败：Bearer\t\"TOK-Emoji-888\" 与 中文sk-12345678 以及 gw_prod\\/abc123+xyz456= / dummy-secret-marker-777";
        let clean_unicode = redact_secrets(unicode_raw, &[slash_secret, case_secret]);
        assert!(!clean_unicode.contains("TOK-Emoji-888"), "{clean_unicode}");
        assert!(!clean_unicode.contains("sk-12345678"), "{clean_unicode}");
        assert!(!clean_unicode.contains("abc123"), "{clean_unicode}");
        assert!(!clean_unicode.contains("dummy-secret-marker"), "{clean_unicode}");
        assert!(clean_unicode.contains("🚫 鉴权失败："), "{clean_unicode}");
    }

    #[test]
    fn mask_hides_short_keys_entirely() {
        assert_eq!(mask("short"), "****");
        assert_eq!(mask(""), "****");
        assert_eq!(mask("1234567"), "****");
    }

    #[test]
    fn mask_never_leaks_prefix() {
        let masked = mask("sk-live-abcdefghijkl");
        assert!(!masked.contains("sk-live"), "掩码不能泄露前缀: {masked}");
        assert!(masked.ends_with("ijkl"));
    }
}
