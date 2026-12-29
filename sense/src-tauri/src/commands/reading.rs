//! 阅读视图的两个辅助能力：学习笔记（挑错 + 重点词汇）、划词解析。
//!
//! 都走同一个 provider，但用独立的小提示词：要的是短 JSON，
//! 不套 WordEntry 契约（那是查词卡片用的，太重）。

use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::providers as provider_registry;
use crate::providers::openai_compat;
use crate::{prompts, secrets};

#[derive(Clone, Serialize, Deserialize)]
pub struct WordGloss {
    #[serde(default)]
    pub term: String,
    #[serde(default)]
    pub gloss: String,
    #[serde(default)]
    pub pos: String,
    #[serde(default)]
    pub note: String,
}

/// 从模型输出里抠出第一个 JSON 数组/对象，容忍 ```json 包裹和前后废话。
fn extract_json(raw: &str) -> Result<String, String> {
    let text = raw.trim().trim_start_matches("```json").trim_start_matches("```");
    let text = text.trim_end_matches("```").trim();
    let start = text.find(['[', '{']).ok_or("模型没有返回 JSON")?;
    let end = text.rfind([']', '}']).ok_or("JSON 不完整")?;
    if end <= start {
        return Err("JSON 不完整".to_string());
    }
    Ok(text[start..=end].to_string())
}

async fn ask(
    app: &AppHandle,
    system: &str,
    user: &str,
    temperature: f64,
    max_tokens: u32,
) -> Result<openai_compat::ChatOutcome, String> {
    let provider = provider_registry::active(app)?;
    let key = secrets::key_for_app(app, &provider).map_err(|err| err.message())?;
    let reasoning = provider_registry::reasoning_fields_for(&provider.id, &provider.model);
    let temp = provider_registry::supports_custom_temperature(&provider.id, &provider.model)
        .then_some(temperature);
    let body = openai_compat::build_body(
        &provider.model,
        system,
        user,
        temp,
        reasoning.as_ref(),
        max_tokens,
    );

    openai_compat::stream_chat_adaptive(
        crate::client_for(&provider.base_url),
        &provider,
        key.as_deref(),
        &body,
        reasoning.as_ref(),
        &mut |_delta: &str| {},
        None,
    )
    .await
    .map_err(|err| err.message())
}

/// 学习笔记的原始回复，连同模型怎么停下的：前端据此分清「没写完」和「写完了、JSON 有个小毛病」。
#[derive(Serialize)]
pub struct StudyReply {
    pub text: String,
    pub finish_reason: Option<String>,
    pub done: bool,
}

/// 学习笔记：一段英文里写错的地方（`check` 为 true 时），加上重点词汇和近义词（`words` 为 true 时）。
/// 文字由前端拆成句子送来，模型按编号说哪一句错了（corrections.ts 靠它对上原文）。
///
/// 返回模型的原文，不在这里解释：和查词一样，校验、逐条救援、重试都是前端 zod 的活（studyNotes.ts）。
#[tauri::command]
pub async fn study_notes(
    app: AppHandle,
    sentences: Vec<String>,
    check: bool,
    words: bool,
    temperature: Option<f64>,
) -> Result<StudyReply, String> {
    if sentences.iter().all(|sentence| sentence.trim().is_empty()) {
        return Err("还没有内容".to_string());
    }
    let outcome = ask(
        &app,
        prompts::study_system(),
        &prompts::study_message(&sentences, check, words),
        temperature.unwrap_or(0.3),
        openai_compat::MAX_TOKENS,
    )
    .await?;
    Ok(StudyReply {
        text: outcome.text,
        finish_reason: outcome.finish_reason,
        done: outcome.done,
    })
}

/// 划词解析：这个词在**这句话里**是什么意思。
#[tauri::command]
pub async fn explain_word(
    app: AppHandle,
    term: String,
    context: String,
) -> Result<WordGloss, String> {
    let term = term.trim().to_string();
    if term.is_empty() {
        return Err("没有选中内容".to_string());
    }

    let system = "你是词典。根据上下文解释 user 给的词或短语。\n\
        只输出 JSON 对象：{\"gloss\":\"这个语境下的中文意思\",\"pos\":\"词性缩写，如 n./v./adj.\",\"note\":\"一句话讲解，讲清搭配或易错点\"}。\n\
        不要输出其它文字。";
    let user = serde_json::json!({ "term": term, "context": context }).to_string();

    let raw = ask(&app, system, &user, 0.1, 600).await?.text;
    let json = extract_json(&raw)?;
    let mut gloss: WordGloss =
        serde_json::from_str(&json).map_err(|err| format!("解析失败：{err}"))?;
    if gloss.term.is_empty() {
        gloss.term = term;
    }
    Ok(gloss)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_survives_code_fence_and_chatter() {
        let raw = "好的，结果如下：\n```json\n[{\"fragment\":\"a b\"}]\n```\n以上。";
        assert_eq!(extract_json(raw).unwrap(), "[{\"fragment\":\"a b\"}]");
    }

    #[test]
    fn study_reply_tells_the_frontend_how_the_model_stopped() {
        // 字段名是前端 ipc.ts 的 StudyReply 认的那几个
        let reply = StudyReply { text: "{}".into(), finish_reason: Some("stop".into()), done: true };
        let value = serde_json::to_value(&reply).expect("序列化");
        assert_eq!(value, serde_json::json!({ "text": "{}", "finish_reason": "stop", "done": true }));
    }

    #[test]
    fn broken_json_is_reported() {
        assert!(extract_json("没有 JSON").is_err());
    }
}
