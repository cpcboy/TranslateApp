//! Provider 预设与解析。
//!
//! 预设只是起点：用户在设置里改过的 base_url / model / requires_key
//! 会覆盖预设值，并写进 `settings.json` 的 `providers` 字段。

pub mod openai_compat;

use serde::{Deserialize, Serialize};

use crate::settings;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub label: String,
    pub base_url: String,
    pub model: String,
    pub requires_key: bool,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ProviderOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_key: Option<bool>,
}

/// 内置预设。顺序就是设置页里的展示顺序。
pub fn presets() -> Vec<Provider> {
    vec![
        Provider {
            id: "deepseek".into(),
            label: "DeepSeek".into(),
            base_url: "https://api.deepseek.com/v1".into(),
            model: "deepseek-chat".into(),
            requires_key: true,
        },
        Provider {
            id: "kimi".into(),
            label: "Kimi".into(),
            base_url: "https://api.moonshot.cn/v1".into(),
            model: "kimi-k3.2-flash".into(),
            requires_key: true,
        },
        Provider {
            id: "qwen".into(),
            label: "通义千问".into(),
            base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1".into(),
            model: "qwen-plus".into(),
            requires_key: true,
        },
        Provider {
            id: "openrouter".into(),
            label: "OpenRouter".into(),
            base_url: "https://openrouter.ai/api/v1".into(),
            model: "deepseek/deepseek-chat-v3.1".into(),
            requires_key: true,
        },
        Provider {
            id: "ollama".into(),
            label: "Ollama（本地）".into(),
            base_url: "http://127.0.0.1:11434/v1".into(),
            model: "qwen2.5:7b".into(),
            requires_key: false,
        },
    ]
}

/// 严格校验 `settings.json` 中某 provider 记录的字段形状与类型：
/// 绝不因为某字段类型错误（如 `model: 2026`）或记录为 `null` 而静默丢弃整条覆盖、回退到公网默认地址。
pub fn validate_provider_record(
    doc: &serde_json::Value,
    id: &str,
) -> Result<Option<ProviderOverride>, String> {
    let Some(providers_val) = doc.get("providers") else {
        return Ok(None);
    };
    let Some(providers_obj) = providers_val.as_object() else {
        return Err("settings.json 的 providers 字段格式损坏（应为对象），已阻止回退默认地址。".to_string());
    };
    let Some(entry) = providers_obj.get(id) else {
        return Ok(None);
    };
    let Some(obj) = entry.as_object() else {
        return Err(format!("settings.json 中 `{id}` 的配置格式损坏（应为对象），已阻止使用该服务商。"));
    };

    for field in [
        "base_url",
        "model",
        "key_mask",
        "key_base_url",
        "key_fingerprint",
    ] {
        if let Some(val) = obj.get(field) {
            if !val.is_string() {
                return Err(format!(
                    "settings.json 中 `{id}.{field}` 类型无效，已阻止回退默认地址或使用旧密钥。"
                ));
            }
        }
    }
    for field in ["requires_key", "key_legacy_bound"] {
        if let Some(val) = obj.get(field) {
            if !val.is_boolean() {
                return Err(format!(
                    "settings.json 中 `{id}.{field}` 类型无效，已阻止回退默认地址或使用旧密钥。"
                ));
            }
        }
    }

    Ok(Some(ProviderOverride {
        base_url: obj.get("base_url").and_then(|v| v.as_str()).map(str::to_string),
        model: obj.get("model").and_then(|v| v.as_str()).map(str::to_string),
        requires_key: obj.get("requires_key").and_then(|v| v.as_bool()),
    }))
}

/// 纯函数：按已读取的 `settings.json` 文档解析指定 provider；配置损坏时 fail-closed 报错。
pub fn resolve_from_doc(doc: &serde_json::Value, id: &str) -> Result<Provider, String> {
    let mut provider = presets()
        .into_iter()
        .find(|item| item.id == id)
        .ok_or_else(|| format!("未知的 provider：{id}"))?;

    if let Some(over) = validate_provider_record(doc, id)? {
        if let Some(base_url) = over.base_url {
            if !base_url.trim().is_empty() {
                provider.base_url = base_url.trim().to_string();
            }
        }
        if let Some(model) = over.model {
            if !model.trim().is_empty() {
                provider.model = model.trim().to_string();
            }
        }
        if let Some(requires_key) = over.requires_key {
            provider.requires_key = requires_key;
        }
    }

    Ok(provider)
}

/// 预设 + 用户覆盖。找不到 id 或配置记录损坏时直接报错，绝不静默退回公网默认地址。
pub fn resolve(app: &tauri::AppHandle, id: &str) -> Result<Provider, String> {
    let value = settings::read_value(app)?;
    resolve_from_doc(&value, id)
}

/// 各家的「关掉/压低思考」写法不同，按 provider 与模型名分别给出。
///
/// DeepSeek V4 系列的思考模式**默认开启**、effort 默认 high：不显式关掉，
/// 一次查词要先吐几 k token 的思维链，卡片就慢得没法看。
/// Kimi K3 系列（`kimi-k3` / `kimi-k3.1-pro` / `kimi-k3.2-flash`）思考常开且默认
/// `reasoning_effort = "max"`，传 `"low"` 压低延迟；旧 K2.x（`kimi-k2.5` 等）用 `thinking.type = "disabled"`。
/// 参数名取自各家文档，写错或所选模型不支持时不会静默降级——服务端会回 400，
/// `openai_compat::stream_chat_adaptive` 会去掉这些字段再试一次并按 `(base_url|model)` 记住。
pub fn reasoning_fields_for(id: &str, model: &str) -> Option<serde_json::Value> {
    let model_lower = model.trim().to_ascii_lowercase();
    match id {
        // OpenAI 格式：{"thinking": {"type": "enabled/disabled"}}
        "deepseek" => Some(serde_json::json!({ "thinking": { "type": "disabled" } })),
        // Kimi K2.x 支持显式关闭 thinking；K3+ 思考常开，支持 reasoning_effort（low/medium/high/xhigh/max）
        "kimi" => {
            if model_lower.starts_with("kimi-k2") {
                Some(serde_json::json!({ "thinking": { "type": "disabled" } }))
            } else {
                Some(serde_json::json!({ "reasoning_effort": "low" }))
            }
        }
        // DashScope 兼容模式用 enable_thinking（qwen3 及之后的混合思考模型）
        "qwen" => Some(serde_json::json!({ "enable_thinking": false })),
        // OpenRouter 统一 reasoning 开关
        "openrouter" => Some(serde_json::json!({ "reasoning": { "enabled": false } })),
        // Ollama 的 OpenAI 兼容层认 reasoning_effort；不认的版本会忽略未知字段
        "ollama" => Some(serde_json::json!({ "reasoning_effort": "none" })),
        _ => None,
    }
}

#[cfg(test)]
pub fn reasoning_fields(id: &str) -> Option<serde_json::Value> {
    reasoning_fields_for(id, "")
}

/// 这个服务商 + 模型是否支持在首次请求里传自定义 `temperature`。
///
/// Kimi 官方文档明确要求 `kimi-k3` / `kimi-k3.1-pro` / `kimi-k3.2-flash`（以及 `kimi-k2.5` / `kimi-k2.6` / `kimi-k2-thinking`）
/// 采样参数由服务端固定，调用方应省略 `temperature`——首请求直接省略，免吃一次 400 往返，也不依赖报错措辞。
pub fn supports_custom_temperature(id: &str, model: &str) -> bool {
    if id != "kimi" {
        return true;
    }
    let m = model.trim().to_ascii_lowercase();
    !(m.starts_with("kimi-k3")
        || m.starts_with("kimi-k2.5")
        || m.starts_with("kimi-k2.6")
        || m.starts_with("kimi-k2-thinking"))
}

/// 截断续译（多轮 assistant 历史）时，是否需要把上一轮服务端吐出的 `reasoning_content` 原样带回。
/// Kimi K3 系列采用 Preserved Thinking，官方文档要求续轮保留 assistant 消息里的 `reasoning_content`。
pub fn preserves_reasoning_on_continuation(id: &str, model: &str) -> bool {
    if id != "kimi" {
        return false;
    }
    let m = model.trim().to_ascii_lowercase();
    m.starts_with("kimi-k3") || m.starts_with("kimi-k2-thinking")
}

/// 从已读取的 `settings.json` 文档提取 `active_provider`：
/// 缺失时缺省 `deepseek`；若存在但不是非空字符串（如 `123` / `null`），fail-closed 报错而非静默切回 `deepseek`。
pub fn active_id_from_doc(doc: &serde_json::Value) -> Result<String, String> {
    let Some(val) = doc.get("active_provider") else {
        return Ok("deepseek".to_string());
    };
    let Some(id) = val.as_str().map(str::trim).filter(|s| !s.is_empty()) else {
        return Err("settings.json 的 active_provider 字段类型无效，已阻止静默回退默认服务商。".to_string());
    };
    Ok(id.to_string())
}

pub fn active(app: &tauri::AppHandle) -> Result<Provider, String> {
    let doc = settings::read_value(app)?;
    let id = active_id_from_doc(&doc)?;
    resolve_from_doc(&doc, &id)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_can_turn_thinking_off() {
        for preset in presets() {
            let fields = reasoning_fields_for(&preset.id, &preset.model);
            assert!(fields.is_some(), "{} 缺关/降思考参数，查词会慢", preset.id);
            let text = fields.unwrap().to_string();
            assert!(
                text.contains("disabled")
                    || text.contains("false")
                    || text.contains("\"none\"")
                    || text.contains("\"low\""),
                "{} 的关/降思考参数看起来没降下来：{text}",
                preset.id
            );
        }
        assert!(reasoning_fields("unknown-provider").is_none());
        assert_eq!(
            reasoning_fields_for("kimi", "kimi-k3.2-flash"),
            Some(serde_json::json!({ "reasoning_effort": "low" }))
        );
        assert_eq!(
            reasoning_fields_for("kimi", "kimi-k2.5"),
            Some(serde_json::json!({ "thinking": { "type": "disabled" } }))
        );
    }

    #[test]
    fn presets_are_unique_and_complete() {
        let items = presets();
        assert!(items.len() >= 5, "至少五个预设（含 Kimi）");
        let kimi = items.iter().find(|item| item.id == "kimi").expect("应包含 Kimi 预设");
        assert_eq!(kimi.label, "Kimi");
        assert_eq!(kimi.base_url, "https://api.moonshot.cn/v1");
        assert_eq!(kimi.model, "kimi-k3.2-flash");
        assert!(kimi.requires_key);
        let mut ids: Vec<&str> = items.iter().map(|item| item.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), items.len(), "预设 id 不能重复");
        for item in &items {
            assert!(!item.base_url.is_empty(), "{} 缺 base_url", item.id);
            assert!(!item.model.is_empty(), "{} 缺 model", item.id);
        }
    }

    #[test]
    fn kimi_fixed_temperature_and_preserved_reasoning_rules() {
        assert!(!supports_custom_temperature("kimi", "kimi-k3.2-flash"));
        assert!(!supports_custom_temperature("kimi", "kimi-k3.1-pro"));
        assert!(!supports_custom_temperature("kimi", "kimi-k3"));
        assert!(!supports_custom_temperature("kimi", "kimi-k2.5"));
        assert!(!supports_custom_temperature("kimi", "kimi-k2-thinking"));
        assert!(supports_custom_temperature("kimi", "moonshot-v1-8k"));
        assert!(supports_custom_temperature("deepseek", "deepseek-chat"));

        assert!(preserves_reasoning_on_continuation("kimi", "kimi-k3.2-flash"));
        assert!(preserves_reasoning_on_continuation("kimi", "kimi-k3.1-pro"));
        assert!(!preserves_reasoning_on_continuation("kimi", "moonshot-v1-8k"));
        assert!(!preserves_reasoning_on_continuation("deepseek", "deepseek-chat"));
    }

    #[test]
    fn only_ollama_skips_key() {
        let items = presets();
        let ollama = items.iter().find(|item| item.id == "ollama").unwrap();
        assert!(!ollama.requires_key, "本地模型不需要 Key");
        assert!(items
            .iter()
            .filter(|item| item.id != "ollama")
            .all(|item| item.requires_key));
    }

    #[test]
    fn malformed_provider_override_fails_closed_instead_of_falling_back_to_public_default() {
        let valid_doc = serde_json::json!({
            "providers": {
                "deepseek": {
                    "base_url": "https://gateway.example/v1",
                    "model": "2026"
                }
            }
        });
        let ok = resolve_from_doc(&valid_doc, "deepseek").expect("合法覆盖应生效");
        assert_eq!(ok.base_url, "https://gateway.example/v1");
        assert_eq!(ok.model, "2026");

        let numeric_model = serde_json::json!({
            "providers": {
                "deepseek": {
                    "base_url": "https://gateway.example/v1",
                    "model": 2026
                }
            }
        });
        let err = resolve_from_doc(&numeric_model, "deepseek")
            .expect_err("model 为数字时绝不能静默丢弃自定义 gateway 回退到公网默认地址");
        assert!(err.contains("model"), "{err}");

        let null_entry = serde_json::json!({ "providers": { "kimi": null } });
        assert!(resolve_from_doc(&null_entry, "kimi").is_err());

        let bad_providers = serde_json::json!({ "providers": [] });
        assert!(resolve_from_doc(&bad_providers, "kimi").is_err());

        assert_eq!(active_id_from_doc(&serde_json::json!({})).unwrap(), "deepseek");
        assert_eq!(
            active_id_from_doc(&serde_json::json!({ "active_provider": "kimi" })).unwrap(),
            "kimi"
        );
        assert!(active_id_from_doc(&serde_json::json!({ "active_provider": 123 })).is_err());
        assert!(active_id_from_doc(&serde_json::json!({ "active_provider": null })).is_err());
    }
}
