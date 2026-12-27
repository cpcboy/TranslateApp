//! 翻译历史命令：查询、详情、保存、挂接学习笔记、删除与清空。
//!
//! 数据存在本地 SQLite（`sense.db` 的 `history` 表，最多保留最新 100 条），
//! 与查词缓存 `entries` 互相独立：清空历史不丢缓存，标废缓存不删历史。

use tauri::{AppHandle, Emitter, State};

use crate::cache::{Cache, HistoryDetail, HistoryListResponse, HistorySaveInput};

/// 历史发生变化时广播给主窗口（例如截屏翻译完成后自动刷新打开着的历史页）。
pub const HISTORY_CHANGED_EVENT: &str = "sense://history-changed";

#[tauri::command]
pub fn list_history(
    cache: State<'_, Cache>,
    query: Option<String>,
    kind: Option<String>,
    limit: Option<i64>,
) -> Result<HistoryListResponse, String> {
    cache.list_history(query.as_deref(), kind.as_deref(), limit)
}

#[tauri::command]
pub fn get_history_detail(
    cache: State<'_, Cache>,
    id: i64,
) -> Result<Option<HistoryDetail>, String> {
    cache.get_history_detail(id)
}

#[tauri::command]
pub fn save_history(
    app: AppHandle,
    cache: State<'_, Cache>,
    entry: HistorySaveInput,
) -> Result<i64, String> {
    let id = cache.save_history(&entry)?;
    let _ = app.emit(HISTORY_CHANGED_EVENT, ());
    Ok(id)
}

#[tauri::command]
pub fn update_history_study_notes(
    app: AppHandle,
    cache: State<'_, Cache>,
    id: i64,
    study_notes_json: String,
) -> Result<bool, String> {
    let updated = cache.update_history_study_notes(id, &study_notes_json)?;
    if updated {
        let _ = app.emit(HISTORY_CHANGED_EVENT, ());
    }
    Ok(updated)
}

#[tauri::command]
pub fn delete_history_item(
    app: AppHandle,
    cache: State<'_, Cache>,
    id: i64,
) -> Result<bool, String> {
    let deleted = cache.delete_history_item(id)?;
    if deleted {
        let _ = app.emit(HISTORY_CHANGED_EVENT, ());
    }
    Ok(deleted)
}

#[tauri::command]
pub fn clear_history(app: AppHandle, cache: State<'_, Cache>) -> Result<usize, String> {
    let deleted = cache.clear_history()?;
    if deleted > 0 {
        let _ = app.emit(HISTORY_CHANGED_EVENT, ());
    }
    Ok(deleted)
}
