//! 滚动 30 天学习排行榜命令与每日自动刷新调度器。
//!
//! 覆盖三类榜单（每榜上限 1000 条，自动按本地自然日滚动淘汰超 30 天记录并重排）：
//! - `lookup_word`：高频查词与跨句重复词汇
//! - `lookup_grammar`：高频语法与跨句重复句型
//! - `mistake`：高频易错词、易错语法与易错句型

use std::time::Duration;

use serde::Deserialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::cache::{Cache, RankingListResponse};
use crate::study_analyzer::{
    self, StudyIssueSignal, StudyVocabSignal,
};

/// 排行数据变化或每日跨天自动重排后广播给主窗口。
pub const RANKINGS_UPDATED_EVENT: &str = "sense://rankings-updated";

/// 后台检查跨天的周期（15 分钟）：兼顾 Mac 夜间休眠唤醒与零网络/极低 CPU 占用。
const DAILY_ROLLOVER_CHECK_INTERVAL: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WordStudyInput {
    pub query: String,
    pub headword: String,
    #[serde(default)]
    pub phonetic_pos: String,
    #[serde(default)]
    pub gloss_summary: String,
    #[serde(default)]
    pub untranslated: bool,
    #[serde(default)]
    pub corrected: Option<String>,
    #[serde(default)]
    pub correction_explanation: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlossStudyInput {
    pub term: String,
    #[serde(default)]
    pub pos: String,
    #[serde(default)]
    pub gloss: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub context: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextStudyInput {
    pub source: String,
    pub translation: String,
    #[serde(default)]
    pub source_lang: Option<String>,
    #[serde(default)]
    pub source_confident: bool,
    #[serde(default)]
    pub target_lang: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotesStudyInput {
    pub check: bool,
    #[serde(default)]
    pub issues: Vec<StudyIssueSignal>,
    #[serde(default)]
    pub vocab: Vec<StudyVocabSignal>,
    #[serde(default)]
    pub source_text: String,
}

#[tauri::command]
pub fn list_rankings(
    cache: State<'_, Cache>,
    board: String,
    sub_kind: Option<String>,
    query: Option<String>,
    limit: Option<i64>,
) -> Result<RankingListResponse, String> {
    cache.list_rankings(&board, sub_kind.as_deref(), query.as_deref(), limit)
}

#[tauri::command]
pub fn refresh_rankings(app: AppHandle, cache: State<'_, Cache>) -> Result<bool, String> {
    let rolled = cache.refresh_rankings_if_needed()?;
    if rolled {
        let _ = app.emit(RANKINGS_UPDATED_EVENT, ());
    }
    Ok(rolled)
}

#[tauri::command]
pub fn record_word_study(
    app: AppHandle,
    cache: State<'_, Cache>,
    input: WordStudyInput,
) -> Result<bool, String> {
    let events = study_analyzer::build_word_lookup_events(
        &input.query,
        &input.headword,
        &input.phonetic_pos,
        &input.gloss_summary,
        input.untranslated,
        input.corrected.as_deref(),
        input.correction_explanation.as_deref(),
    );
    let wrote = cache.record_study_events(&events)?;
    if wrote {
        let _ = app.emit(RANKINGS_UPDATED_EVENT, ());
    }
    Ok(wrote)
}

#[tauri::command]
pub fn record_gloss_study(
    app: AppHandle,
    cache: State<'_, Cache>,
    input: GlossStudyInput,
) -> Result<bool, String> {
    let Some(event) = study_analyzer::build_gloss_lookup_event(
        &input.term,
        &input.pos,
        &input.gloss,
        &input.note,
        &input.context,
    ) else {
        return Ok(false);
    };
    let wrote = cache.record_study_events(&[event])?;
    if wrote {
        let _ = app.emit(RANKINGS_UPDATED_EVENT, ());
    }
    Ok(wrote)
}

#[tauri::command]
pub fn record_text_study(
    app: AppHandle,
    cache: State<'_, Cache>,
    input: TextStudyInput,
) -> Result<bool, String> {
    let events = study_analyzer::analyze_text_translation(
        &input.source,
        &input.translation,
        input.source_lang.as_deref(),
        input.source_confident,
        input.target_lang.as_deref(),
    );
    let wrote = cache.record_study_events(&events)?;
    if wrote {
        let _ = app.emit(RANKINGS_UPDATED_EVENT, ());
    }
    Ok(wrote)
}

#[tauri::command]
pub fn record_notes_study(
    app: AppHandle,
    cache: State<'_, Cache>,
    input: NotesStudyInput,
) -> Result<bool, String> {
    let events = study_analyzer::analyze_study_notes(
        input.check,
        &input.issues,
        &input.vocab,
        &input.source_text,
    );
    let wrote = cache.record_study_events(&events)?;
    if wrote {
        let _ = app.emit(RANKINGS_UPDATED_EVENT, ());
    }
    Ok(wrote)
}

#[tauri::command]
pub fn delete_ranking_item(
    app: AppHandle,
    cache: State<'_, Cache>,
    board: String,
    item_key: String,
) -> Result<bool, String> {
    let deleted = cache.delete_ranking_item(&board, &item_key)?;
    if deleted {
        let _ = app.emit(RANKINGS_UPDATED_EVENT, ());
    }
    Ok(deleted)
}

#[tauri::command]
pub fn clear_rankings(
    app: AppHandle,
    cache: State<'_, Cache>,
    board: Option<String>,
) -> Result<usize, String> {
    let deleted = cache.clear_rankings(board.as_deref())?;
    if deleted > 0 {
        let _ = app.emit(RANKINGS_UPDATED_EVENT, ());
    }
    Ok(deleted)
}

/// 启动一次性历史回填 + 每日自动滚动刷新守护任务。
pub fn start_daily_scheduler(app: &AppHandle) {
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(cache) = handle.try_state::<Cache>() {
            match cache.backfill_rankings_from_history_once() {
                Ok(n) if n > 0 => {
                    let _ = handle.emit(RANKINGS_UPDATED_EVENT, ());
                }
                Ok(_) => {}
                Err(err) => eprintln!("[sense] 回填学习排行失败：{err}"),
            }
            match cache.refresh_rankings_if_needed() {
                Ok(true) => {
                    let _ = handle.emit(RANKINGS_UPDATED_EVENT, ());
                }
                Ok(false) => {}
                Err(err) => eprintln!("[sense] 初始化每日排行刷新失败：{err}"),
            }
        }

        let mut ticker = tokio::time::interval(DAILY_ROLLOVER_CHECK_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // 跳过启动瞬间那一次立即 tick
        ticker.tick().await;
        loop {
            ticker.tick().await;
            if let Some(cache) = handle.try_state::<Cache>() {
                match cache.refresh_rankings_if_needed() {
                    Ok(true) => {
                        let _ = handle.emit(RANKINGS_UPDATED_EVENT, ());
                    }
                    Ok(false) => {}
                    Err(err) => eprintln!("[sense] 每日排行滚动刷新失败：{err}"),
                }
            }
        }
    });
}
