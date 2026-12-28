//! SQLite 缓存：同一个词第二次查不走网络。
//!
//! 表结构照抄方案 §7.1。缓存里存的是**模型原始输出**，不是校验后的对象：
//! zod 是唯一校验者，缓存命中时前端照样再校验一次（成本可忽略）。

use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};

/// 与前端 `src/lib/schema.ts` 的常量保持一致；改契约/改 prompt 都会让旧缓存失效。
pub const SCHEMA_VERSION: i64 = 1;

/// 缓存条目上限。单条约几 KB，5000 条也就十几 MB；超出时先淘汰最没价值的。
pub const MAX_ENTRIES: i64 = 5000;

/// 翻译历史最多保留条数（按最新时间倒序，超出自动淘汰最旧的）。
pub const HISTORY_MAX_ENTRIES: i64 = 100;

/// 滚动排行统计窗口（含今日共 30 个本地自然日）。
pub const RANKING_WINDOW_DAYS: i64 = 30;

/// 每个榜单最多保留与返回的条目上限（1000 条）。
pub const RANKING_MAX_ENTRIES: i64 = 1000;

/// 每条榜单项目最多保留的最近真实例句/错句数。
const MAX_EXAMPLES_PER_ITEM: i64 = 3;

const ALL_RANKING_BOARDS: &[&str] = &["lookup_word", "lookup_grammar", "mistake"];

/// 写入学习排行的一条例句或错句上下文。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StudyEventExample {
    #[serde(default)]
    pub wrong_text: String,
    #[serde(default)]
    pub right_text: String,
    #[serde(default)]
    pub sentence_text: String,
    #[serde(default)]
    pub explanation: String,
}

/// 写入滚动 30 天排行榜的一条学习统计事件。
#[derive(Debug, Clone)]
pub struct StudyEventInput {
    /// `lookup_word` | `lookup_grammar` | `mistake`
    pub board: String,
    /// `word` | `sentence_word` | `grammar` | `mistake_word` | `mistake_grammar` | `mistake_pattern`
    pub sub_kind: String,
    pub item_key: String,
    pub display_label: String,
    pub secondary_label: String,
    pub explanation: String,
    pub hit_delta: i64,
    pub sentence_delta: i64,
    /// 为 true 时：若窗口内已有该项，只补全词性/释义，不重复增加计数（防学习笔记与句子分析双计）。
    pub enrich_only: bool,
    pub example: Option<StudyEventExample>,
}

/// 返回给前端的榜单条目例句。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RankingExample {
    pub day_key: String,
    pub wrong_text: String,
    pub right_text: String,
    pub sentence_text: String,
    pub explanation: String,
    pub created_at: i64,
}

/// 返回给前端的一条排行榜记录。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RankingItem {
    pub rank: usize,
    pub board: String,
    pub sub_kind: String,
    pub item_key: String,
    pub display_label: String,
    pub secondary_label: String,
    pub explanation: String,
    pub total_hits: i64,
    pub active_days: i64,
    pub sentence_count: i64,
    pub last_seen_at: i64,
    pub examples: Vec<RankingExample>,
}

/// 排行榜查询响应。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RankingListResponse {
    pub board: String,
    pub window_start: String,
    pub window_end: String,
    pub last_refresh_day: String,
    pub last_refreshed_at: i64,
    pub board_total: i64,
    pub matched_total: i64,
    pub items: Vec<RankingItem>,
}

fn valid_ranking_board(board: &str) -> bool {
    matches!(board, "lookup_word" | "lookup_grammar" | "mistake")
}

fn valid_ranking_sub_kind(sub: &str) -> bool {
    matches!(
        sub,
        "word"
            | "sentence_word"
            | "grammar"
            | "mistake_word"
            | "mistake_grammar"
            | "mistake_pattern"
    )
}

fn today_day_key(conn: &Connection) -> Result<String, String> {
    conn.query_row("SELECT date('now', 'localtime')", [], |row| row.get(0))
        .map_err(|err| format!("读取本地日期失败: {err}"))
}

fn cutoff_day_key(conn: &Connection, today: &str) -> Result<String, String> {
    let modifier = format!("-{} days", RANKING_WINDOW_DAYS - 1);
    let cutoff: Option<String> = conn
        .query_row("SELECT date(?1, ?2)", params![today, modifier], |row| row.get(0))
        .map_err(|err| format!("计算 30 天窗口失败: {err}"))?;
    cutoff.ok_or_else(|| format!("非法日期格式: {today}"))
}

fn prune_board_cap(
    conn: &Connection,
    board: &str,
    cutoff: &str,
    today: &str,
) -> rusqlite::Result<()> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(DISTINCT item_key) FROM study_daily_stats
         WHERE board = ?1 AND day_key >= ?2 AND day_key <= ?3",
        params![board, cutoff, today],
        |row| row.get(0),
    )?;
    if count <= RANKING_MAX_ENTRIES {
        return Ok(());
    }
    conn.execute(
        "DELETE FROM study_daily_stats
         WHERE board = ?1 AND item_key NOT IN (
             SELECT item_key FROM study_daily_stats
             WHERE board = ?1 AND day_key >= ?2 AND day_key <= ?3
             GROUP BY item_key
             ORDER BY SUM(hit_count) DESC, COUNT(DISTINCT day_key) DESC, SUM(sentence_count) DESC, MAX(last_seen_at) DESC, item_key ASC
             LIMIT ?4
         )",
        params![board, cutoff, today, RANKING_MAX_ENTRIES],
    )?;
    conn.execute(
        "DELETE FROM study_item_examples
         WHERE board = ?1 AND item_key NOT IN (
             SELECT DISTINCT item_key FROM study_daily_stats WHERE board = ?1
         )",
        params![board],
    )?;
    Ok(())
}

/// 当本地日期切到新的一天时，自动清除超过 30 天的旧日桶、按新窗口重新裁剪 1000 上限并记下刷新日期。
fn refresh_rankings_in_tx(
    tx: &rusqlite::Transaction<'_>,
    today: &str,
    now_ms: i64,
) -> Result<(bool, String), String> {
    let cutoff = cutoff_day_key(tx, today)?;
    let last_day: Option<String> = tx
        .query_row(
            "SELECT value FROM study_ranking_meta WHERE key = 'last_refresh_day'",
            [],
            |row| row.get(0),
        )
        .ok();
    if last_day.as_deref() == Some(today) {
        return Ok((false, cutoff));
    }

    tx.execute(
        "DELETE FROM study_daily_stats WHERE day_key < ?1",
        params![&cutoff],
    )
    .map_err(|err| format!("清理过期排行统计失败: {err}"))?;
    tx.execute(
        "DELETE FROM study_item_examples WHERE day_key < ?1",
        params![&cutoff],
    )
    .map_err(|err| format!("清理过期排行例句失败: {err}"))?;

    for &board in ALL_RANKING_BOARDS {
        prune_board_cap(tx, board, &cutoff, today)
            .map_err(|err| format!("裁剪排行榜上限失败: {err}"))?;
    }

    tx.execute(
        "INSERT INTO study_ranking_meta (key, value) VALUES ('last_refresh_day', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![today],
    )
    .map_err(|err| format!("记录排行刷新日期失败: {err}"))?;
    tx.execute(
        "INSERT INTO study_ranking_meta (key, value) VALUES ('last_refreshed_at', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![now_ms.to_string()],
    )
    .map_err(|err| format!("记录排行刷新时间失败: {err}"))?;

    Ok((true, cutoff))
}

use crate::study_analyzer::has_phonetic_notation;

fn write_events_in_tx(
    tx: &rusqlite::Transaction<'_>,
    events: &[StudyEventInput],
    day_key: &str,
    cutoff: &str,
    today: &str,
    now_ms: i64,
) -> Result<bool, String> {
    let mut touched_boards = std::collections::HashSet::new();
    let mut wrote_any = false;

    for ev in events {
        if !valid_ranking_board(&ev.board) || !valid_ranking_sub_kind(&ev.sub_kind) {
            continue;
        }
        let item_key = ev.item_key.trim();
        let display_label = ev.display_label.trim();
        if item_key.is_empty() || display_label.is_empty() || ev.hit_delta <= 0 {
            continue;
        }

        if ev.enrich_only {
            let existing_day: Option<String> = tx
                .query_row(
                    "SELECT day_key FROM study_daily_stats
                     WHERE board = ?1 AND item_key = ?2 AND day_key >= ?3 AND day_key <= ?4
                     ORDER BY day_key DESC, last_seen_at DESC
                     LIMIT 1",
                    params![&ev.board, item_key, cutoff, today],
                    |row| row.get(0),
                )
                .ok();
            if let Some(target_day) = existing_day {
                if !ev.secondary_label.trim().is_empty() || !ev.explanation.trim().is_empty() {
                    tx.execute(
                        "UPDATE study_daily_stats
                         SET secondary_label = CASE WHEN secondary_label = '' AND ?4 != '' THEN ?4 ELSE secondary_label END,
                             explanation = CASE WHEN explanation = '' AND ?5 != '' THEN ?5 ELSE explanation END
                         WHERE day_key = ?1 AND board = ?2 AND item_key = ?3",
                        params![
                            target_day,
                            &ev.board,
                            item_key,
                            ev.secondary_label.trim(),
                            ev.explanation.trim(),
                        ],
                    )
                    .map_err(|err| format!("补充词汇释义失败: {err}"))?;
                    wrote_any = true;
                }
                continue;
            }
        }

        let ev_sec = ev.secondary_label.trim();
        let ev_expl = ev.explanation.trim();
        let existing_same_day: Option<(String, String, String, String)> = tx
            .query_row(
                "SELECT sub_kind, display_label, secondary_label, explanation
                 FROM study_daily_stats
                 WHERE day_key = ?1 AND board = ?2 AND item_key = ?3",
                params![day_key, &ev.board, item_key],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .ok();

        if let Some((cur_sub, cur_label, cur_sec, cur_expl)) = existing_same_day {
            let cur_word = cur_sub == "word";
            let ev_word = ev.sub_kind == "word";
            let cur_rich = has_phonetic_notation(&cur_sec);
            let ev_rich = has_phonetic_notation(ev_sec);
            let upgrading_to_word = ev_word && !cur_word;
            let demoting_word = cur_word && !ev_word;
            let next_sub = if cur_word {
                cur_sub
            } else {
                ev.sub_kind.clone()
            };
            // 词典直查（word）与真实音标严格优先于划词/句中简释（sentence_word）：
            // 1) 从 sentence_word 升级为 word 时，无条件升级 sub_kind、非空 display_label 与非空 explanation；
            //    secondary_label 仅在原值无真实音标或新值也带真实音标时更新，避免丢失已有音标。
            // 2) 非 word（划词/句中）绝不能覆盖已有 word 的词头与摘要，防止 `v / n / adj` 或 `[formal]` 污染词典卡。
            let next_label = if cur_label.is_empty()
                || (!demoting_word && (upgrading_to_word || (ev_rich && !cur_rich)))
            {
                display_label.to_string()
            } else {
                cur_label
            };
            let next_sec = if cur_sec.is_empty()
                || (demoting_word && ev_rich && !cur_rich)
                || (!demoting_word && !ev_sec.is_empty() && (ev_rich || !cur_rich))
            {
                ev_sec.to_string()
            } else {
                cur_sec
            };
            let next_expl = if cur_expl.is_empty()
                || (!demoting_word && !ev_expl.is_empty() && (upgrading_to_word || ev_rich || !cur_rich))
            {
                ev_expl.to_string()
            } else {
                cur_expl
            };
            tx.execute(
                "UPDATE study_daily_stats
                 SET hit_count = hit_count + ?4,
                     sentence_count = sentence_count + ?5,
                     last_seen_at = MAX(last_seen_at, ?6),
                     sub_kind = ?7,
                     display_label = ?8,
                     secondary_label = ?9,
                     explanation = ?10
                 WHERE day_key = ?1 AND board = ?2 AND item_key = ?3",
                params![
                    day_key,
                    &ev.board,
                    item_key,
                    ev.hit_delta,
                    ev.sentence_delta.max(0),
                    now_ms,
                    next_sub,
                    next_label,
                    next_sec,
                    next_expl,
                ],
            )
            .map_err(|err| format!("更新当日学习统计失败: {err}"))?;
        } else {
            tx.execute(
                "INSERT INTO study_daily_stats (
                    day_key, board, sub_kind, item_key, display_label, secondary_label, explanation,
                    hit_count, sentence_count, last_seen_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    day_key,
                    &ev.board,
                    &ev.sub_kind,
                    item_key,
                    display_label,
                    ev_sec,
                    ev_expl,
                    ev.hit_delta,
                    ev.sentence_delta.max(0),
                    now_ms,
                ],
            )
            .map_err(|err| format!("写入学习统计失败: {err}"))?;
        }

        if let Some(ex) = &ev.example {
            let wrong = ex.wrong_text.trim();
            let right = ex.right_text.trim();
            let sentence = ex.sentence_text.trim();
            let expl = ex.explanation.trim();
            if !wrong.is_empty() || !sentence.is_empty() {
                tx.execute(
                    "DELETE FROM study_item_examples
                     WHERE board = ?1 AND item_key = ?2
                       AND wrong_text = ?3 AND right_text = ?4 AND sentence_text = ?5",
                    params![&ev.board, item_key, wrong, right, sentence],
                )
                .map_err(|err| format!("去重排行例句失败: {err}"))?;
                tx.execute(
                    "INSERT INTO study_item_examples (
                        board, item_key, day_key, wrong_text, right_text, sentence_text, explanation, created_at
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![&ev.board, item_key, day_key, wrong, right, sentence, expl, now_ms],
                )
                .map_err(|err| format!("写入排行例句失败: {err}"))?;
                tx.execute(
                    "DELETE FROM study_item_examples
                     WHERE board = ?1 AND item_key = ?2 AND id NOT IN (
                         SELECT id FROM study_item_examples
                         WHERE board = ?1 AND item_key = ?2
                         ORDER BY created_at DESC, id DESC
                         LIMIT ?3
                     )",
                    params![&ev.board, item_key, MAX_EXAMPLES_PER_ITEM],
                )
                .map_err(|err| format!("裁剪排行例句失败: {err}"))?;
            }
        }

        touched_boards.insert(ev.board.clone());
        wrote_any = true;
    }

    for board in touched_boards {
        prune_board_cap(tx, &board, cutoff, today)
            .map_err(|err| format!("裁剪排行榜上限失败: {err}"))?;
    }

    Ok(wrote_any)
}

/// 列表摘要的最大字符数（避免在列表页传输整篇长文）。
const HISTORY_PREVIEW_CHARS: usize = 200;
/// 列表快路径在 SQL 里预取的字符窗口（折叠连续空白后截到 `HISTORY_PREVIEW_CHARS`）。
const HISTORY_SQL_SNIPPET_CHARS: i64 = 480;

/// 写入一条历史记录的入参。
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySaveInput {
    /// `word`（查词卡）| `text`（句子/长文翻译）| `capture`（截屏翻译）
    pub kind: String,
    pub source_text: String,
    pub result_text: String,
    #[serde(default)]
    pub headword: Option<String>,
    #[serde(default)]
    pub payload_json: Option<String>,
    #[serde(default)]
    pub study_notes_json: Option<String>,
    #[serde(default)]
    pub source_lang: Option<String>,
    #[serde(default)]
    pub source_lang_name: Option<String>,
    #[serde(default)]
    pub source_confident: bool,
    #[serde(default)]
    pub target_lang: Option<String>,
    #[serde(default)]
    pub target_lang_name: Option<String>,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub untranslated: bool,
}

/// 历史列表里的轻量摘要（不含长文全文与完整 payload，按需再查详情）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HistorySummary {
    pub id: i64,
    pub kind: String,
    pub source_preview: String,
    pub source_chars: i64,
    pub result_preview: String,
    pub result_chars: i64,
    pub headword: Option<String>,
    pub source_lang: Option<String>,
    pub source_lang_name: Option<String>,
    pub source_confident: bool,
    pub target_lang: Option<String>,
    pub target_lang_name: Option<String>,
    pub model: String,
    pub has_study_notes: bool,
    pub truncated: bool,
    pub untranslated: bool,
    pub created_at: i64,
}

/// 历史列表查询结果：`total` 是当前库里的总条数（不受筛选/搜索影响，上限 100）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HistoryListResponse {
    pub items: Vec<HistorySummary>,
    pub total: i64,
}

/// 单条历史记录的完整内容（离线复看，0 次网络请求）。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct HistoryDetail {
    pub id: i64,
    pub kind: String,
    pub source_text: String,
    pub result_text: String,
    pub headword: Option<String>,
    pub payload_json: Option<String>,
    pub study_notes_json: Option<String>,
    pub source_lang: Option<String>,
    pub source_lang_name: Option<String>,
    pub source_confident: bool,
    pub target_lang: Option<String>,
    pub target_lang_name: Option<String>,
    pub model: String,
    pub truncated: bool,
    pub untranslated: bool,
    pub created_at: i64,
}

fn valid_history_kind(kind: &str) -> bool {
    matches!(kind, "word" | "text" | "capture")
}

/// 折叠换行与连续空白并截到 `max_chars` 字符，供列表单/双行预览使用。
/// `clipped_input` 表示传入的 `text` 已经被 SQL `SUBSTR` 截短过（仍有未读完的尾部非空白内容）。
fn make_preview(text: &str, max_chars: usize, clipped_input: bool) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    let mut last_ws = true;
    let mut truncated = false;

    for ch in text.chars() {
        if ch.is_whitespace() {
            if !last_ws {
                if count >= max_chars {
                    truncated = true;
                    break;
                }
                out.push(' ');
                count += 1;
                last_ws = true;
            }
        } else {
            if count >= max_chars {
                truncated = true;
                break;
            }
            out.push(ch);
            count += 1;
            last_ws = false;
        }
    }
    let trimmed = out.trim_end();
    if truncated || clipped_input {
        format!("{trimmed}…")
    } else {
        trimmed.to_string()
    }
}

fn normalize_for_search(text: &str) -> String {
    let mut out = String::new();
    let mut last_ws = true;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !last_ws {
                out.push(' ');
                last_ws = true;
            }
        } else {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
            last_ws = false;
        }
    }
    if out.ends_with(' ') {
        out.pop();
    }
    out
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

pub struct Cache {
    conn: Mutex<Connection>,
}

impl Cache {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|err| format!("创建缓存目录失败: {err}"))?;
        }
        let conn = Connection::open(path).map_err(|err| format!("打开缓存库失败: {err}"))?;
        Self::from_conn(conn)
    }

    pub fn in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|err| format!("打开内存库失败: {err}"))?;
        Self::from_conn(conn)
    }

    fn from_conn(conn: Connection) -> Result<Self, String> {
        migrate(&conn).map_err(|err| format!("建表失败: {err}"))?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 命中就把 payload 返回，并把 hit_count 加一。
    pub fn get(&self, key: &str) -> Result<Option<String>, String> {
        let conn = self.lock();
        let payload: Option<String> = conn
            .query_row(
                "SELECT payload FROM entries WHERE key = ?1 AND stale = 0",
                params![key],
                |row| row.get(0),
            )
            .ok();

        if payload.is_some() {
            let _ = conn.execute(
                "UPDATE entries SET hit_count = hit_count + 1 WHERE key = ?1",
                params![key],
            );
        }
        Ok(payload)
    }

    pub fn put(
        &self,
        key: &str,
        word: &str,
        lang: &str,
        model: &str,
        payload: &str,
    ) -> Result<(), String> {
        let created_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(0);

        let conn = self.lock();
        conn.execute(
            "INSERT INTO entries (key, word, lang, model, schema_ver, prompt_ver, payload, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(key) DO UPDATE SET payload = excluded.payload, stale = 0",
            params![key, word, lang, model, SCHEMA_VERSION, 1, payload, created_at],
        )
        .map_err(|err| format!("写缓存失败: {err}"))?;
        evict_over(&conn, MAX_ENTRIES, key).map_err(|err| format!("淘汰旧缓存失败: {err}"))?;
        Ok(())
    }

    /// 标记为过期：校验失败的结果不该被第二次读到。
    pub fn mark_stale(&self, key: &str) -> Result<(), String> {
        self.lock()
            .execute("UPDATE entries SET stale = 1 WHERE key = ?1", params![key])
            .map_err(|err| format!("标记缓存失效失败: {err}"))?;
        Ok(())
    }

    /// 记录一条翻译/查词历史并严格裁到最新 100 条。
    ///
    /// 同一类型、同一原文、同一目标语言再次查询时，合为最新一条（移到顶部、刷新时间与结果；
    /// 若译文没变且入参未带学习笔记，保留之前已经存下的学习笔记），避免反复查同一个词或点重试把 100 个复习名额占满。
    pub fn save_history(&self, input: &HistorySaveInput) -> Result<i64, String> {
        self.save_history_at(input, now_millis())
    }

    fn save_history_at(&self, input: &HistorySaveInput, created_at: i64) -> Result<i64, String> {
        if !valid_history_kind(&input.kind) {
            return Err(format!("不支持的历史类型: {}", input.kind));
        }
        let source_text = input.source_text.trim();
        let result_text = input.result_text.trim();
        if source_text.is_empty() || result_text.is_empty() {
            return Err("历史记录的原文和结果不能为空".to_string());
        }

        let target_norm = input.target_lang.as_deref().unwrap_or("");
        let headword = input
            .headword
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());

        let mut conn = self.lock();
        let tx = conn
            .transaction()
            .map_err(|err| format!("开启历史事务失败: {err}"))?;

        let existing: Option<(String, Option<String>)> = tx
            .query_row(
                "SELECT result_text, study_notes_json FROM history
                 WHERE kind = ?1 AND source_text = ?2 AND COALESCE(target_lang, '') = ?3
                 ORDER BY created_at DESC, id DESC
                 LIMIT 1",
                params![&input.kind, source_text, target_norm],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .ok();

        let study_notes_json: Option<String> = match (&input.study_notes_json, existing) {
            (Some(notes), _) if !notes.trim().is_empty() => Some(notes.clone()),
            (_, Some((prev_result, prev_notes))) if prev_result == result_text => prev_notes,
            _ => None,
        };

        tx.execute(
            "DELETE FROM history
             WHERE kind = ?1 AND source_text = ?2 AND COALESCE(target_lang, '') = ?3",
            params![&input.kind, source_text, target_norm],
        )
        .map_err(|err| format!("去重历史记录失败: {err}"))?;

        tx.execute(
            "INSERT INTO history (
                kind, source_text, result_text, headword, payload_json, study_notes_json,
                source_lang, source_lang_name, source_confident,
                target_lang, target_lang_name, model, truncated, untranslated, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            params![
                &input.kind,
                source_text,
                result_text,
                headword,
                input.payload_json.as_deref(),
                study_notes_json.as_deref(),
                input.source_lang.as_deref(),
                input.source_lang_name.as_deref(),
                i64::from(input.source_confident),
                input.target_lang.as_deref(),
                input.target_lang_name.as_deref(),
                &input.model,
                i64::from(input.truncated),
                i64::from(input.untranslated),
                created_at,
            ],
        )
        .map_err(|err| format!("写入历史记录失败: {err}"))?;

        let new_id = tx.last_insert_rowid();

        tx.execute(
            "DELETE FROM history WHERE id NOT IN (
                 SELECT id FROM history ORDER BY created_at DESC, id DESC LIMIT ?1
             )",
            params![HISTORY_MAX_ENTRIES],
        )
        .map_err(|err| format!("裁剪历史记录失败: {err}"))?;

        tx.commit()
            .map_err(|err| format!("提交历史记录失败: {err}"))?;
        Ok(new_id)
    }

    /// 查历史列表（按最新时间倒序，最多 100 条）。
    ///
    /// 无搜索词时只取每条前 480 字生成预览（不把整篇长文拖过 IPC）；
    /// 有搜索词时在全部 ≤100 条的完整原文、译文、词头上做大小写不敏感的 Unicode 子串匹配。
    pub fn list_history(
        &self,
        query: Option<&str>,
        kind: Option<&str>,
        limit: Option<i64>,
    ) -> Result<HistoryListResponse, String> {
        if let Some(k) = kind.filter(|value| !value.is_empty()) {
            if !valid_history_kind(k) {
                return Err(format!("不支持的历史类型: {k}"));
            }
        }
        let kind_filter = kind.filter(|value| !value.is_empty());
        let cap = limit
            .unwrap_or(HISTORY_MAX_ENTRIES)
            .clamp(1, HISTORY_MAX_ENTRIES);
        let needle = query.map(str::trim).filter(|value| !value.is_empty());

        let conn = self.lock();
        let total: i64 = conn
            .query_row("SELECT COUNT(*) FROM history", [], |row| row.get(0))
            .map_err(|err| format!("统计历史记录失败: {err}"))?;

        if let Some(raw_needle) = needle {
            let needle_norm = normalize_for_search(raw_needle);
            let mut stmt = conn
                .prepare(
                    "SELECT id, kind, source_text, LENGTH(source_text), result_text, LENGTH(result_text),
                            headword, source_lang, source_lang_name, source_confident,
                            target_lang, target_lang_name, model,
                            (study_notes_json IS NOT NULL AND study_notes_json != ''),
                            truncated, untranslated, created_at
                     FROM history
                     WHERE (?1 IS NULL OR kind = ?1)
                     ORDER BY created_at DESC, id DESC
                     LIMIT ?2",
                )
                .map_err(|err| format!("准备历史搜索失败: {err}"))?;

            let rows = stmt
                .query_map(params![kind_filter, HISTORY_MAX_ENTRIES], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, Option<String>>(6)?,
                        row.get::<_, Option<String>>(7)?,
                        row.get::<_, Option<String>>(8)?,
                        row.get::<_, i64>(9)? != 0,
                        row.get::<_, Option<String>>(10)?,
                        row.get::<_, Option<String>>(11)?,
                        row.get::<_, String>(12)?,
                        row.get::<_, i64>(13)? != 0,
                        row.get::<_, i64>(14)? != 0,
                        row.get::<_, i64>(15)? != 0,
                        row.get::<_, i64>(16)?,
                    ))
                })
                .map_err(|err| format!("搜索历史记录失败: {err}"))?;

            let mut items = Vec::new();
            for row in rows {
                let (
                    id,
                    kind,
                    source_text,
                    source_chars,
                    result_text,
                    result_chars,
                    headword,
                    source_lang,
                    source_lang_name,
                    source_confident,
                    target_lang,
                    target_lang_name,
                    model,
                    has_study_notes,
                    truncated,
                    untranslated,
                    created_at,
                ) = row.map_err(|err| format!("读取历史记录失败: {err}"))?;

                let matched = normalize_for_search(&source_text).contains(&needle_norm)
                    || normalize_for_search(&result_text).contains(&needle_norm)
                    || headword
                        .as_deref()
                        .is_some_and(|word| normalize_for_search(word).contains(&needle_norm));
                if !matched {
                    continue;
                }

                items.push(HistorySummary {
                    id,
                    kind,
                    source_preview: make_preview(&source_text, HISTORY_PREVIEW_CHARS, false),
                    source_chars,
                    result_preview: make_preview(&result_text, HISTORY_PREVIEW_CHARS, false),
                    result_chars,
                    headword,
                    source_lang,
                    source_lang_name,
                    source_confident,
                    target_lang,
                    target_lang_name,
                    model,
                    has_study_notes,
                    truncated,
                    untranslated,
                    created_at,
                });
                if items.len() as i64 >= cap {
                    break;
                }
            }
            return Ok(HistoryListResponse { items, total });
        }

        let mut stmt = conn
            .prepare(
                "SELECT id, kind,
                        SUBSTR(source_text, 1, ?3), LENGTH(source_text),
                        SUBSTR(result_text, 1, ?3), LENGTH(result_text),
                        headword, source_lang, source_lang_name, source_confident,
                        target_lang, target_lang_name, model,
                        (study_notes_json IS NOT NULL AND study_notes_json != ''),
                        truncated, untranslated, created_at
                 FROM history
                 WHERE (?1 IS NULL OR kind = ?1)
                 ORDER BY created_at DESC, id DESC
                 LIMIT ?2",
            )
            .map_err(|err| format!("准备历史列表失败: {err}"))?;

        let rows = stmt
            .query_map(params![kind_filter, cap, HISTORY_SQL_SNIPPET_CHARS], |row| {
                let source_snippet: String = row.get(2)?;
                let source_chars: i64 = row.get(3)?;
                let result_snippet: String = row.get(4)?;
                let result_chars: i64 = row.get(5)?;
                Ok(HistorySummary {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    source_preview: make_preview(
                        &source_snippet,
                        HISTORY_PREVIEW_CHARS,
                        source_chars > HISTORY_SQL_SNIPPET_CHARS,
                    ),
                    source_chars,
                    result_preview: make_preview(
                        &result_snippet,
                        HISTORY_PREVIEW_CHARS,
                        result_chars > HISTORY_SQL_SNIPPET_CHARS,
                    ),
                    result_chars,
                    headword: row.get(6)?,
                    source_lang: row.get(7)?,
                    source_lang_name: row.get(8)?,
                    source_confident: row.get::<_, i64>(9)? != 0,
                    target_lang: row.get(10)?,
                    target_lang_name: row.get(11)?,
                    model: row.get(12)?,
                    has_study_notes: row.get::<_, i64>(13)? != 0,
                    truncated: row.get::<_, i64>(14)? != 0,
                    untranslated: row.get::<_, i64>(15)? != 0,
                    created_at: row.get(16)?,
                })
            })
            .map_err(|err| format!("查询历史列表失败: {err}"))?;

        let mut items = Vec::new();
        for row in rows {
            items.push(row.map_err(|err| format!("读取历史列表失败: {err}"))?);
        }
        Ok(HistoryListResponse { items, total })
    }

    /// 读取单条历史记录的完整内容。
    pub fn get_history_detail(&self, id: i64) -> Result<Option<HistoryDetail>, String> {
        let conn = self.lock();
        let mut stmt = conn
            .prepare(
                "SELECT id, kind, source_text, result_text, headword, payload_json, study_notes_json,
                        source_lang, source_lang_name, source_confident,
                        target_lang, target_lang_name, model, truncated, untranslated, created_at
                 FROM history
                 WHERE id = ?1",
            )
            .map_err(|err| format!("准备历史详情失败: {err}"))?;

        match stmt.query_row(params![id], |row| {
            Ok(HistoryDetail {
                id: row.get(0)?,
                kind: row.get(1)?,
                source_text: row.get(2)?,
                result_text: row.get(3)?,
                headword: row.get(4)?,
                payload_json: row.get(5)?,
                study_notes_json: row.get(6)?,
                source_lang: row.get(7)?,
                source_lang_name: row.get(8)?,
                source_confident: row.get::<_, i64>(9)? != 0,
                target_lang: row.get(10)?,
                target_lang_name: row.get(11)?,
                model: row.get(12)?,
                truncated: row.get::<_, i64>(13)? != 0,
                untranslated: row.get::<_, i64>(14)? != 0,
                created_at: row.get(15)?,
            })
        }) {
            Ok(detail) => Ok(Some(detail)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(err) => Err(format!("查询历史详情失败: {err}")),
        }
    }

    /// 把异步生成的学习笔记挂回对应的历史记录；记录已被删或淘汰时返回 false。
    pub fn update_history_study_notes(&self, id: i64, study_notes_json: &str) -> Result<bool, String> {
        let changed = self
            .lock()
            .execute(
                "UPDATE history SET study_notes_json = ?2 WHERE id = ?1",
                params![id, study_notes_json],
            )
            .map_err(|err| format!("保存历史学习笔记失败: {err}"))?;
        Ok(changed > 0)
    }

    /// 删除单条历史记录。
    pub fn delete_history_item(&self, id: i64) -> Result<bool, String> {
        let changed = self
            .lock()
            .execute("DELETE FROM history WHERE id = ?1", params![id])
            .map_err(|err| format!("删除历史记录失败: {err}"))?;
        Ok(changed > 0)
    }

    /// 清空全部翻译历史；不动词条缓存（entries）和点击表（clicks）。
    pub fn clear_history(&self) -> Result<usize, String> {
        self.lock()
            .execute("DELETE FROM history", [])
            .map_err(|err| format!("清空历史记录失败: {err}"))
    }

    /// 写入一批学习排行事件（按当前本地日期归入滚动 30 天日桶，自动裁剪过期项与 1000 条上限）。
    pub fn record_study_events(&self, events: &[StudyEventInput]) -> Result<bool, String> {
        if events.is_empty() {
            return Ok(false);
        }
        let mut conn = self.lock();
        let today = today_day_key(&conn)?;
        let now_ms = now_millis();
        let tx = conn
            .transaction()
            .map_err(|err| format!("开启排行写入事务失败: {err}"))?;
        let (_, cutoff) = refresh_rankings_in_tx(&tx, &today, now_ms)?;
        let wrote = write_events_in_tx(&tx, events, &today, &cutoff, &today, now_ms)?;
        tx.commit()
            .map_err(|err| format!("提交排行写入失败: {err}"))?;
        Ok(wrote)
    }

    #[cfg(test)]
    pub fn record_study_events_on_day(
        &self,
        events: &[StudyEventInput],
        day_key: &str,
        today: &str,
        now_ms: i64,
    ) -> Result<bool, String> {
        let mut conn = self.lock();
        let tx = conn
            .transaction()
            .map_err(|err| format!("开启排行写入事务失败: {err}"))?;
        let (_, cutoff) = refresh_rankings_in_tx(&tx, today, now_ms)?;
        let wrote = write_events_in_tx(&tx, events, day_key, &cutoff, today, now_ms)?;
        tx.commit()
            .map_err(|err| format!("提交排行写入失败: {err}"))?;
        Ok(wrote)
    }

    /// 每日自动刷新：切入新自然日时清理超出 30 天的日桶并按新窗口刷新 1000 上限。
    /// 返回 `true` 表示本次确实跨天发生了刷新。
    pub fn refresh_rankings_if_needed(&self) -> Result<bool, String> {
        let mut conn = self.lock();
        let today = today_day_key(&conn)?;
        let now_ms = now_millis();
        let tx = conn
            .transaction()
            .map_err(|err| format!("开启每日刷新事务失败: {err}"))?;
        let (rolled, _) = refresh_rankings_in_tx(&tx, &today, now_ms)?;
        tx.commit()
            .map_err(|err| format!("提交每日刷新失败: {err}"))?;
        Ok(rolled)
    }

    #[cfg(test)]
    pub fn refresh_rankings_for_day(&self, today: &str, now_ms: i64) -> Result<bool, String> {
        let mut conn = self.lock();
        let tx = conn
            .transaction()
            .map_err(|err| format!("开启每日刷新事务失败: {err}"))?;
        let (rolled, _) = refresh_rankings_in_tx(&tx, today, now_ms)?;
        tx.commit()
            .map_err(|err| format!("提交每日刷新失败: {err}"))?;
        Ok(rolled)
    }

    /// 查询滚动 30 天排行榜（上限 1000 条）；若已跨天则自动先完成当日滚动刷新。
    pub fn list_rankings(
        &self,
        board: &str,
        sub_kind: Option<&str>,
        query: Option<&str>,
        limit: Option<i64>,
    ) -> Result<RankingListResponse, String> {
        let today = {
            let conn = self.lock();
            today_day_key(&conn)?
        };
        self.list_rankings_on_day(board, sub_kind, query, limit, &today, now_millis())
    }

    pub fn list_rankings_on_day(
        &self,
        board: &str,
        sub_kind: Option<&str>,
        query: Option<&str>,
        limit: Option<i64>,
        today: &str,
        now_ms: i64,
    ) -> Result<RankingListResponse, String> {
        if !valid_ranking_board(board) {
            return Err(format!("不支持的榜单类型: {board}"));
        }
        let sub_filter = sub_kind.filter(|s| !s.is_empty());
        if let Some(sub) = sub_filter {
            if !valid_ranking_sub_kind(sub) {
                return Err(format!("不支持的子分类: {sub}"));
            }
        }
        let cap = limit
            .unwrap_or(RANKING_MAX_ENTRIES)
            .clamp(1, RANKING_MAX_ENTRIES) as usize;
        let needle_norm = query
            .map(normalize_for_search)
            .filter(|value| !value.is_empty());

        let mut conn = self.lock();
        // 如已跨入新自然日，先落地清理过期桶与更新刷新日期
        let cutoff = {
            let last_day: Option<String> = conn
                .query_row(
                    "SELECT value FROM study_ranking_meta WHERE key = 'last_refresh_day'",
                    [],
                    |row| row.get(0),
                )
                .ok();
            if last_day.as_deref() != Some(today) {
                let tx = conn
                    .transaction()
                    .map_err(|err| format!("开启排行刷新事务失败: {err}"))?;
                let (_, cut) = refresh_rankings_in_tx(&tx, today, now_ms)?;
                tx.commit()
                    .map_err(|err| format!("提交排行刷新失败: {err}"))?;
                cut
            } else {
                cutoff_day_key(&conn, today)?
            }
        };

        let last_refresh_day: String = conn
            .query_row(
                "SELECT value FROM study_ranking_meta WHERE key = 'last_refresh_day'",
                [],
                |row| row.get(0),
            )
            .unwrap_or_else(|_| today.to_string());
        let last_refreshed_at: i64 = conn
            .query_row(
                "SELECT value FROM study_ranking_meta WHERE key = 'last_refreshed_at'",
                [],
                |row| row.get::<_, String>(0),
            )
            .ok()
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(now_ms);

        // 1. 取滚动 30 天聚合排序（上限 1000）
        let mut agg_stmt = conn
            .prepare(
                "SELECT item_key,
                        SUM(hit_count) AS total_hits,
                        COUNT(DISTINCT day_key) AS active_days,
                        SUM(sentence_count) AS sentence_count,
                        MAX(last_seen_at) AS last_seen_at
                 FROM study_daily_stats
                 WHERE board = ?1 AND day_key >= ?2 AND day_key <= ?3
                 GROUP BY item_key
                 ORDER BY total_hits DESC, active_days DESC, sentence_count DESC, last_seen_at DESC, item_key ASC
                 LIMIT ?4",
            )
            .map_err(|err| format!("准备排行聚合查询失败: {err}"))?;

        let agg_rows: Vec<(String, i64, i64, i64, i64)> = agg_stmt
            .query_map(params![board, &cutoff, today, RANKING_MAX_ENTRIES], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .map_err(|err| format!("执行排行聚合查询失败: {err}"))?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|err| format!("读取排行聚合行失败: {err}"))?;

        let board_total = agg_rows.len() as i64;
        if agg_rows.is_empty() {
            return Ok(RankingListResponse {
                board: board.to_string(),
                window_start: cutoff,
                window_end: today.to_string(),
                last_refresh_day,
                last_refreshed_at,
                board_total: 0,
                matched_total: 0,
                items: Vec::new(),
            });
        }

        // 2. 合并最新展示文案（优先保留直接查词的 word 标记与非空词性/释义）
        let mut meta_map: std::collections::HashMap<String, (String, String, String, String)> =
            std::collections::HashMap::with_capacity(agg_rows.len());
        {
            let mut meta_stmt = conn
                .prepare(
                    "SELECT item_key, sub_kind, display_label, secondary_label, explanation
                     FROM study_daily_stats
                     WHERE board = ?1 AND day_key >= ?2 AND day_key <= ?3
                     ORDER BY day_key DESC, last_seen_at DESC",
                )
                .map_err(|err| format!("准备排行元信息查询失败: {err}"))?;
            let meta_rows = meta_stmt
                .query_map(params![board, &cutoff, today], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                })
                .map_err(|err| format!("执行排行元信息查询失败: {err}"))?;
            for row in meta_rows {
                let (key, sub, label, sec, expl) =
                    row.map_err(|err| format!("读取排行元信息失败: {err}"))?;
                meta_map
                    .entry(key)
                    .and_modify(|(cur_sub, cur_label, cur_sec, cur_expl)| {
                        let cur_word = cur_sub == "word";
                        let row_word = sub == "word";
                        let cur_rich = has_phonetic_notation(cur_sec);
                        let row_rich = has_phonetic_notation(&sec);
                        let upgrading_to_word = row_word && !cur_word;
                        let demoting_word = cur_word && !row_word;
                        if upgrading_to_word {
                            // 完整词典直查（word）权威高于后来某天的划词/句中简释（sentence_word）：
                            // 无条件升级 sub_kind、非空 display_label 与非空 explanation；仅对已有真实音标的 secondary_label 保留不丢
                            *cur_sub = sub.clone();
                            if !label.is_empty() {
                                *cur_label = label.clone();
                            }
                            if !sec.is_empty() && (cur_sec.is_empty() || row_rich || !cur_rich) {
                                *cur_sec = sec.clone();
                            }
                            if !expl.is_empty() {
                                *cur_expl = expl.clone();
                            }
                        } else if !demoting_word && row_rich && !cur_rich {
                            // 同权威级别下，携带真实音标的词条优先于无音标简释
                            if !label.is_empty() {
                                *cur_label = label.clone();
                            }
                            *cur_sec = sec.clone();
                            if !expl.is_empty() {
                                *cur_expl = expl.clone();
                            }
                        } else {
                            if cur_label.is_empty() && !label.is_empty() {
                                *cur_label = label.clone();
                            }
                            if (cur_sec.is_empty() || (demoting_word && row_rich && !cur_rich))
                                && !sec.is_empty()
                            {
                                *cur_sec = sec.clone();
                            }
                            if cur_expl.is_empty() && !expl.is_empty() {
                                *cur_expl = expl.clone();
                            }
                        }
                    })
                    .or_insert((sub, label, sec, expl));
            }
        }

        // 3. 加载窗口内例句（每项最多 3 条）
        let mut examples_map: std::collections::HashMap<String, Vec<RankingExample>> =
            std::collections::HashMap::new();
        {
            let mut ex_stmt = conn
                .prepare(
                    "SELECT item_key, day_key, wrong_text, right_text, sentence_text, explanation, created_at
                     FROM study_item_examples
                     WHERE board = ?1 AND day_key >= ?2 AND day_key <= ?3
                     ORDER BY created_at DESC, id DESC",
                )
                .map_err(|err| format!("准备排行例句查询失败: {err}"))?;
            let ex_rows = ex_stmt
                .query_map(params![board, &cutoff, today], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        RankingExample {
                            day_key: row.get(1)?,
                            wrong_text: row.get(2)?,
                            right_text: row.get(3)?,
                            sentence_text: row.get(4)?,
                            explanation: row.get(5)?,
                            created_at: row.get(6)?,
                        },
                    ))
                })
                .map_err(|err| format!("执行排行例句查询失败: {err}"))?;
            for row in ex_rows {
                let (key, ex) = row.map_err(|err| format!("读取排行例句失败: {err}"))?;
                let bucket = examples_map.entry(key).or_default();
                if (bucket.len() as i64) < MAX_EXAMPLES_PER_ITEM {
                    bucket.push(ex);
                }
            }
        }

        // 4. 先按子分类定真实排名，再做搜索过滤（搜索后仍显示真实名次）
        let mut ranked = Vec::with_capacity(agg_rows.len());
        for (item_key, total_hits, active_days, sentence_count, last_seen_at) in agg_rows {
            let (sub_kind, display_label, secondary_label, explanation) = meta_map
                .remove(&item_key)
                .unwrap_or_else(|| (String::new(), item_key.clone(), String::new(), String::new()));
            if let Some(want_sub) = sub_filter {
                if sub_kind != want_sub {
                    continue;
                }
            }
            let examples = examples_map.remove(&item_key).unwrap_or_default();
            let rank = ranked.len() + 1;
            ranked.push(RankingItem {
                rank,
                board: board.to_string(),
                sub_kind,
                item_key,
                display_label,
                secondary_label,
                explanation,
                total_hits,
                active_days,
                sentence_count,
                last_seen_at,
                examples,
            });
        }

        let filtered: Vec<RankingItem> = if let Some(needle) = needle_norm {
            ranked
                .into_iter()
                .filter(|item| {
                    normalize_for_search(&item.display_label).contains(&needle)
                        || normalize_for_search(&item.secondary_label).contains(&needle)
                        || normalize_for_search(&item.explanation).contains(&needle)
                        || item.examples.iter().any(|ex| {
                            normalize_for_search(&ex.wrong_text).contains(&needle)
                                || normalize_for_search(&ex.right_text).contains(&needle)
                                || normalize_for_search(&ex.sentence_text).contains(&needle)
                        })
                })
                .collect()
        } else {
            ranked
        };

        let matched_total = filtered.len() as i64;
        let items = filtered.into_iter().take(cap).collect();

        Ok(RankingListResponse {
            board: board.to_string(),
            window_start: cutoff,
            window_end: today.to_string(),
            last_refresh_day,
            last_refreshed_at,
            board_total,
            matched_total,
            items,
        })
    }

    /// 删除排行榜里的单条项目（同时清理它的例句）。
    pub fn delete_ranking_item(&self, board: &str, item_key: &str) -> Result<bool, String> {
        if !valid_ranking_board(board) {
            return Err(format!("不支持的榜单类型: {board}"));
        }
        let mut conn = self.lock();
        let tx = conn
            .transaction()
            .map_err(|err| format!("开启删除排行项事务失败: {err}"))?;
        let changed = tx
            .execute(
                "DELETE FROM study_daily_stats WHERE board = ?1 AND item_key = ?2",
                params![board, item_key],
            )
            .map_err(|err| format!("删除排行项失败: {err}"))?;
        tx.execute(
            "DELETE FROM study_item_examples WHERE board = ?1 AND item_key = ?2",
            params![board, item_key],
        )
        .map_err(|err| format!("删除排行例句失败: {err}"))?;
        tx.commit()
            .map_err(|err| format!("提交删除排行项失败: {err}"))?;
        Ok(changed > 0)
    }

    /// 清空指定榜单（或全部榜单）；不动词条缓存（entries）、历史记录（history）与点击表（clicks）。
    pub fn clear_rankings(&self, board: Option<&str>) -> Result<usize, String> {
        if let Some(b) = board {
            if !valid_ranking_board(b) {
                return Err(format!("不支持的榜单类型: {b}"));
            }
        }
        let mut conn = self.lock();
        let tx = conn
            .transaction()
            .map_err(|err| format!("开启清空排行事务失败: {err}"))?;
        let deleted = match board {
            Some(b) => {
                let n = tx
                    .execute("DELETE FROM study_daily_stats WHERE board = ?1", params![b])
                    .map_err(|err| format!("清空榜单统计失败: {err}"))?;
                tx.execute("DELETE FROM study_item_examples WHERE board = ?1", params![b])
                    .map_err(|err| format!("清空榜单例句失败: {err}"))?;
                n
            }
            None => {
                let n = tx
                    .execute("DELETE FROM study_daily_stats", [])
                    .map_err(|err| format!("清空全部排行统计失败: {err}"))?;
                tx.execute("DELETE FROM study_item_examples", [])
                    .map_err(|err| format!("清空全部排行例句失败: {err}"))?;
                n
            }
        };
        tx.commit()
            .map_err(|err| format!("提交清空排行失败: {err}"))?;
        Ok(deleted)
    }

    /// 首次升级时一次性把最近 30 天内已有的 `history` 记录回填进滚动排行榜（幂等，只跑一次）。
    pub fn backfill_rankings_from_history_once(&self) -> Result<usize, String> {
        let mut conn = self.lock();
        let done: Option<String> = conn
            .query_row(
                "SELECT value FROM study_ranking_meta WHERE key = 'history_backfilled_v1'",
                [],
                |row| row.get(0),
            )
            .ok();
        if done.as_deref() == Some("1") {
            return Ok(0);
        }

        let today = today_day_key(&conn)?;
        let now_ms = now_millis();
        let tx = conn
            .transaction()
            .map_err(|err| format!("开启历史回填事务失败: {err}"))?;
        let (_, cutoff) = refresh_rankings_in_tx(&tx, &today, now_ms)?;

        let rows: Vec<(
            String,
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            bool,
            Option<String>,
            bool,
            String,
            i64,
        )> = {
            let mut stmt = tx
                .prepare(
                    "SELECT kind, source_text, result_text, headword, payload_json, study_notes_json,
                            source_lang, source_confident, target_lang, untranslated,
                            date(created_at / 1000, 'unixepoch', 'localtime') AS day_key, created_at
                     FROM history
                     WHERE date(created_at / 1000, 'unixepoch', 'localtime') >= ?1
                       AND date(created_at / 1000, 'unixepoch', 'localtime') <= ?2
                     ORDER BY created_at ASC, id ASC",
                )
                .map_err(|err| format!("查询待回填历史失败: {err}"))?;
            let mapped = stmt
                .query_map(params![&cutoff, &today], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get::<_, i64>(7)? != 0,
                        row.get(8)?,
                        row.get::<_, i64>(9)? != 0,
                        row.get(10)?,
                        row.get(11)?,
                    ))
                })
                .map_err(|err| format!("读取待回填历史失败: {err}"))?;
            mapped
                .collect::<Result<Vec<_>, _>>()
                .map_err(|err| format!("收集待回填历史失败: {err}"))?
        };

        let mut backfilled = 0usize;
        for (
            kind,
            source_text,
            result_text,
            headword,
            payload_json,
            study_notes_json,
            source_lang,
            source_confident,
            target_lang,
            untranslated,
            day_key,
            created_at,
        ) in rows
        {
            let mut events = Vec::new();
            if kind == "word" {
                let mut corrected: Option<String> = None;
                let mut corr_expl: Option<String> = None;
                if let Some(raw) = payload_json.as_deref() {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) {
                        if let Some(corr) = val.get("correction").and_then(|c| c.as_object()) {
                            corrected = corr
                                .get("corrected")
                                .and_then(|v| v.as_str())
                                .map(str::to_string);
                            corr_expl = corr
                                .get("explanation")
                                .and_then(|v| v.as_str())
                                .map(str::to_string);
                        }
                    }
                }
                let head = headword.as_deref().unwrap_or(&source_text);
                events.extend(crate::study_analyzer::build_word_lookup_events(
                    &source_text,
                    head,
                    "",
                    &result_text,
                    untranslated,
                    corrected.as_deref(),
                    corr_expl.as_deref(),
                ));
            } else {
                events.extend(crate::study_analyzer::analyze_text_translation(
                    &source_text,
                    &result_text,
                    source_lang.as_deref(),
                    source_confident,
                    target_lang.as_deref(),
                ));
                if let Some(raw_notes) = study_notes_json.as_deref() {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(raw_notes) {
                        let check = val.get("check").and_then(|v| v.as_bool()).unwrap_or(false);
                        if let Some(notes) = val.get("notes") {
                            let english = notes.get("english").and_then(|v| v.as_bool()).unwrap_or(false);
                            if english {
                                let issues: Vec<crate::study_analyzer::StudyIssueSignal> = notes
                                    .get("issues")
                                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                                    .unwrap_or_default();
                                let vocab: Vec<crate::study_analyzer::StudyVocabSignal> = notes
                                    .get("vocab")
                                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                                    .unwrap_or_default();
                                // 中译英历史（check == false）的重点词来自英文译文 result_text，回填例句时也取英文译文
                                let vocab_text = if check { &source_text } else { &result_text };
                                events.extend(crate::study_analyzer::analyze_study_notes(
                                    check,
                                    &issues,
                                    &vocab,
                                    vocab_text,
                                ));
                            }
                        }
                    }
                }
            }
            if write_events_in_tx(&tx, &events, &day_key, &cutoff, &today, created_at)? {
                backfilled += 1;
            }
        }

        tx.execute(
            "INSERT INTO study_ranking_meta (key, value) VALUES ('history_backfilled_v1', '1')
             ON CONFLICT(key) DO UPDATE SET value = '1'",
            [],
        )
        .map_err(|err| format!("写入回填标记失败: {err}"))?;
        tx.commit()
            .map_err(|err| format!("提交历史回填失败: {err}"))?;
        Ok(backfilled)
    }

    #[cfg(test)]
    pub fn count(&self) -> Result<i64, String> {
        self.lock()
            .query_row("SELECT COUNT(*) FROM entries", [], |row| row.get(0))
            .map_err(|err| format!("统计缓存失败: {err}"))
    }
}

/// 超过上限时删掉最没价值的条目：先删已标过期的，再删命中次数最少的，同样少就删最旧的。
/// `keep` 是刚写入的那条，**不参与淘汰**：新写入的命中次数是 0，缓存里的旧条目都命中过时，
/// 不排除它的话，新词一写进去就会因为「命中最少」被立刻删掉，缓存满了之后再也存不进新词。
fn evict_over(conn: &Connection, limit: i64, keep: &str) -> rusqlite::Result<usize> {
    conn.execute(
        "DELETE FROM entries WHERE key IN (
             SELECT key FROM entries
             WHERE key != ?2
             ORDER BY stale DESC, hit_count ASC, created_at ASC
             LIMIT MAX(0, (SELECT COUNT(*) FROM entries) - ?1)
         )",
        params![limit, keep],
    )
}

fn migrate(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS entries (
            key            TEXT PRIMARY KEY,
            word           TEXT NOT NULL,
            lang           TEXT NOT NULL,
            model          TEXT NOT NULL,
            schema_ver     INTEGER NOT NULL,
            prompt_ver     INTEGER NOT NULL,
            payload        TEXT NOT NULL,
            created_at     INTEGER NOT NULL,
            hit_count      INTEGER DEFAULT 0,
            stale          INTEGER DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_entries_word ON entries(word, lang);
        -- clicks 目前没有任何读写（预留给义项点击统计）。按「只加不删」的约定保留，不 DROP。
        CREATE TABLE IF NOT EXISTS clicks (
            word TEXT, sense_rank INTEGER, gloss TEXT,
            views INTEGER DEFAULT 0, clicks INTEGER DEFAULT 0,
            PRIMARY KEY (word, gloss)
        );
        -- history 存最近 100 条翻译与查词记录（供学习复习，独立于词条缓存 entries）。
        CREATE TABLE IF NOT EXISTS history (
            id               INTEGER PRIMARY KEY AUTOINCREMENT,
            kind             TEXT NOT NULL,
            source_text      TEXT NOT NULL,
            result_text      TEXT NOT NULL,
            headword         TEXT,
            payload_json     TEXT,
            study_notes_json TEXT,
            source_lang      TEXT,
            source_lang_name TEXT,
            source_confident INTEGER NOT NULL DEFAULT 0,
            target_lang      TEXT,
            target_lang_name TEXT,
            model            TEXT NOT NULL DEFAULT '',
            truncated        INTEGER NOT NULL DEFAULT 0,
            untranslated     INTEGER NOT NULL DEFAULT 0,
            created_at       INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_history_created ON history(created_at DESC, id DESC);
        -- study_daily_stats / study_item_examples / study_ranking_meta 存滚动 30 天学习排行榜（上限 1000 条/榜，每日自动滚动刷新）。
        CREATE TABLE IF NOT EXISTS study_daily_stats (
            day_key         TEXT NOT NULL,
            board           TEXT NOT NULL,
            sub_kind        TEXT NOT NULL,
            item_key        TEXT NOT NULL,
            display_label   TEXT NOT NULL,
            secondary_label TEXT NOT NULL DEFAULT '',
            explanation     TEXT NOT NULL DEFAULT '',
            hit_count       INTEGER NOT NULL DEFAULT 0,
            sentence_count  INTEGER NOT NULL DEFAULT 0,
            last_seen_at    INTEGER NOT NULL,
            PRIMARY KEY (day_key, board, item_key)
        );
        CREATE INDEX IF NOT EXISTS idx_study_daily_window ON study_daily_stats(board, day_key);
        CREATE TABLE IF NOT EXISTS study_item_examples (
            id              INTEGER PRIMARY KEY AUTOINCREMENT,
            board           TEXT NOT NULL,
            item_key        TEXT NOT NULL,
            day_key         TEXT NOT NULL,
            wrong_text      TEXT NOT NULL DEFAULT '',
            right_text      TEXT NOT NULL DEFAULT '',
            sentence_text   TEXT NOT NULL DEFAULT '',
            explanation     TEXT NOT NULL DEFAULT '',
            created_at      INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS idx_study_examples_item ON study_item_examples(board, item_key, created_at DESC, id DESC);
        CREATE INDEX IF NOT EXISTS idx_study_examples_day ON study_item_examples(day_key);
        CREATE TABLE IF NOT EXISTS study_ranking_meta (
            key             TEXT PRIMARY KEY,
            value           TEXT NOT NULL
        );",
    )
}

/// 缓存 key：词 | 语言 | 模型 | 服务地址 | 上下文 | 契约版本 | prompt 指纹。
///
/// prompt 用内容哈希而不是手写版本号：改提示词自动失效，不用记得改常量。
pub fn entry_key(
    word: &str,
    lang: &str,
    model: &str,
    base_url: &str,
    context: Option<&str>,
    prompt_hash: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!(
        "{word}|{lang}|{model}|{base_url}|{}|{SCHEMA_VERSION}|{prompt_hash}",
        context.unwrap_or("")
    ));
    let digest = hasher.finalize();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_changes_with_every_input() {
        let base = entry_key("charge", "en", "m", "https://a/v1", None, "h1");
        assert_ne!(base, entry_key("charge", "zh", "m", "https://a/v1", None, "h1"));
        assert_ne!(base, entry_key("charge", "en", "m2", "https://a/v1", None, "h1"));
        assert_ne!(base, entry_key("charge", "en", "m", "https://b/v1", None, "h1"));
        assert_ne!(base, entry_key("charge", "en", "m", "https://a/v1", Some("ctx"), "h1"));
        assert_ne!(base, entry_key("charge", "en", "m", "https://a/v1", None, "h2"), "prompt 变了必须换 key");
        assert_eq!(base, entry_key("charge", "en", "m", "https://a/v1", None, "h1"));
    }

    #[test]
    fn stale_rows_are_not_served() {
        let cache = Cache::in_memory().expect("内存库");
        let key = entry_key("charge", "en", "m", "u", None, "h");
        cache.put(&key, "charge", "en", "m", "v1").expect("写");
        cache.mark_stale(&key).expect("标记");
        assert!(cache.get(&key).expect("查").is_none(), "过期数据不能再返回");
    }

    #[test]
    fn put_then_get_roundtrip() {
        let cache = Cache::in_memory().expect("内存库");
        let key = entry_key("charge", "en", "m", "u", None, "h");
        assert!(cache.get(&key).expect("查").is_none(), "初始应为空");

        cache
            .put(&key, "charge", "en", "m", "{\"ok\":1}")
            .expect("写");
        assert_eq!(cache.get(&key).expect("查").as_deref(), Some("{\"ok\":1}"));
        assert_eq!(cache.count().expect("计数"), 1);
    }

    #[test]
    fn eviction_drops_stale_then_least_hit_then_oldest() {
        let cache = Cache::in_memory().expect("内存库");
        let conn = cache.lock();
        for (key, hits, stale, created) in [
            ("hot", 9, 0, 1),
            ("cold-old", 0, 0, 1),
            ("cold-new", 0, 0, 5),
            ("stale", 7, 1, 9),
        ] {
            conn.execute(
                "INSERT INTO entries (key, word, lang, model, schema_ver, prompt_ver, payload, created_at, hit_count, stale)
                 VALUES (?1, 'w', 'en', 'm', 1, 1, 'p', ?2, ?3, ?4)",
                params![key, created, hits, stale],
            )
            .expect("插入");
        }

        // 上限 3：只该删一条，且是过期的那条（哪怕它命中最多、最新）
        assert_eq!(evict_over(&conn, 3, "").expect("淘汰"), 1);
        let left: Vec<String> = conn
            .prepare("SELECT key FROM entries ORDER BY key")
            .expect("准备")
            .query_map([], |row| row.get(0))
            .expect("查询")
            .map(|row| row.expect("行"))
            .collect();
        assert_eq!(left, vec!["cold-new", "cold-old", "hot"]);

        // 上限 2：没有过期的了，删命中最少里最旧的
        assert_eq!(evict_over(&conn, 2, "").expect("淘汰"), 1);
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM entries WHERE key = 'cold-old'", [], |row| row.get(0)).expect("计数");
        assert_eq!(count, 0, "命中 0 次且最旧的先走");

        // 没超上限：什么都不删
        assert_eq!(evict_over(&conn, 10, "").expect("淘汰"), 0);
    }

    #[test]
    fn a_new_word_survives_in_a_full_cache_of_hit_entries() {
        let cache = Cache::in_memory().expect("内存库");
        {
            let conn = cache.lock();
            for index in 0..MAX_ENTRIES {
                conn.execute(
                    "INSERT INTO entries (key, word, lang, model, schema_ver, prompt_ver, payload, created_at, hit_count)
                     VALUES (?1, 'w', 'en', 'm', 1, 1, 'p', 1, 5)",
                    params![format!("old{index}")],
                )
                .expect("插入");
            }
        }
        // 缓存满了，而且每条旧的都命中过（hit_count=5）；新写入的 hit_count=0
        cache.put("fresh", "w", "en", "m", "new").expect("写");
        assert_eq!(cache.get("fresh").expect("查").as_deref(), Some("new"), "新词不能被立刻淘汰");
        assert_eq!(cache.count().expect("计数"), MAX_ENTRIES, "总数仍在上限内");
    }

    #[test]
    fn put_stays_under_the_cap() {
        let cache = Cache::in_memory().expect("内存库");
        for index in 0..(MAX_ENTRIES + 25) {
            let key = format!("k{index}");
            cache.put(&key, "w", "en", "m", "p").expect("写");
        }
        assert_eq!(cache.count().expect("计数"), MAX_ENTRIES);
        // 最新写入的永远还在
        let newest = format!("k{}", MAX_ENTRIES + 24);
        assert!(cache.get(&newest).expect("查").is_some());
    }

    #[test]
    fn put_is_idempotent_for_same_key() {
        let cache = Cache::in_memory().expect("内存库");
        let key = entry_key("charge", "en", "m", "u", None, "h");
        cache.put(&key, "charge", "en", "m", "v1").expect("写");
        cache.put(&key, "charge", "en", "m", "v2").expect("覆盖");
        assert_eq!(cache.get(&key).expect("查").as_deref(), Some("v2"));
        assert_eq!(cache.count().expect("计数"), 1, "同一 key 不应产生两行");
    }

    fn sample_history(kind: &str, source: &str, result: &str, target: Option<&str>) -> HistorySaveInput {
        HistorySaveInput {
            kind: kind.to_string(),
            source_text: source.to_string(),
            result_text: result.to_string(),
            headword: if kind == "word" { Some(source.to_string()) } else { None },
            payload_json: Some("{\"v\":1}".to_string()),
            study_notes_json: None,
            source_lang: Some("en".to_string()),
            source_lang_name: Some("英文".to_string()),
            source_confident: true,
            target_lang: target.map(str::to_string),
            target_lang_name: target.map(|_| "中文".to_string()),
            model: "deepseek-chat".to_string(),
            truncated: false,
            untranslated: false,
        }
    }

    #[test]
    fn history_keeps_strictly_latest_100_records_in_reverse_chronological_order() {
        let cache = Cache::in_memory().expect("内存库");
        for i in 1..=125 {
            let input = sample_history("text", &format!("Sentence #{i}"), &format!("译文 #{i}"), Some("zh"));
            cache.save_history_at(&input, 1_000 + i).expect("写历史");
        }

        let listed = cache.list_history(None, None, None).expect("查列表");
        assert_eq!(listed.total, HISTORY_MAX_ENTRIES);
        assert_eq!(listed.items.len(), HISTORY_MAX_ENTRIES as usize);
        assert_eq!(listed.items[0].source_preview, "Sentence #125");
        assert_eq!(listed.items[99].source_preview, "Sentence #26");
        // 最旧的 1..=25 必须被裁剪掉
        let old = cache.list_history(Some("Sentence #25"), None, None).expect("搜旧条");
        assert!(old.items.is_empty());
        assert_eq!(old.total, HISTORY_MAX_ENTRIES);
    }

    #[test]
    fn history_dedupes_same_kind_source_target_and_preserves_study_notes_when_result_unchanged() {
        let cache = Cache::in_memory().expect("内存库");
        let first = sample_history("text", "I goes home.", "我回家了。", Some("zh"));
        let id1 = cache.save_history_at(&first, 1_000).expect("写 1");
        assert!(cache.update_history_study_notes(id1, "{\"version\":1,\"check\":true}").expect("写笔记"));

        let other = sample_history("word", "charge", "充电；收费", Some("zh"));
        cache.save_history_at(&other, 2_000).expect("写 2");

        // 同样原文译成日语：不同目标语言，保留为独立记录
        let to_ja = sample_history("text", "I goes home.", "家に帰ります。", Some("ja"));
        cache.save_history_at(&to_ja, 2_500).expect("写 3");

        // 再译同一段英文到中文（结果不变）：移到顶部，不新增重复行，且保留已保存的学习笔记
        let id_again = cache.save_history_at(&first, 3_000).expect("再写");
        assert_ne!(id_again, id1);

        let listed = cache.list_history(None, None, None).expect("查列表");
        assert_eq!(listed.total, 3);
        assert_eq!(listed.items[0].id, id_again);
        assert!(listed.items[0].has_study_notes, "译文没变时应保留原学习笔记");

        let detail = cache.get_history_detail(id_again).expect("查详情").expect("存在");
        assert_eq!(detail.study_notes_json.as_deref(), Some("{\"version\":1,\"check\":true}"));

        // 同一原文但译文变了：不沿用旧译文对应的笔记
        let mut revised = first.clone();
        revised.result_text = "我回到家了。".to_string();
        let id_revised = cache.save_history_at(&revised, 4_000).expect("改译文");
        let detail_revised = cache.get_history_detail(id_revised).expect("查详情").expect("存在");
        assert!(detail_revised.study_notes_json.is_none());
    }

    #[test]
    fn history_search_matches_full_text_unicode_case_insensitively_and_filters_by_kind() {
        let cache = Cache::in_memory().expect("内存库");
        let long_source = format!("{} needle-at-tail-Café", "前缀内容 ".repeat(120));
        let mut long_item = sample_history("text", &long_source, "这是一篇很长的译文，末尾藏着关键词苹果。", Some("zh"));
        long_item.truncated = true;
        let long_id = cache.save_history_at(&long_item, 1_000).expect("写长文");

        let mut word_item = sample_history("word", "充电", "recharge /ˌriːˈtʃɑːrdʒ/ · 充电；再充电", Some("en"));
        word_item.headword = Some("recharge".to_string());
        cache.save_history_at(&word_item, 2_000).expect("写查词");

        let capture_item = sample_history("capture", "Settings\nCancel", "设置\n取消", Some("zh"));
        cache.save_history_at(&capture_item, 3_000).expect("写截图");

        // 搜索长文末尾（远超预览 200 字截断位）且跨大小写 + 非 ASCII 重音字母
        let hit_tail = cache.list_history(Some("café"), None, None).expect("搜长文尾");
        assert_eq!(hit_tail.items.len(), 1);
        assert_eq!(hit_tail.items[0].id, long_id);
        assert!(hit_tail.items[0].truncated);
        assert!(hit_tail.items[0].source_preview.ends_with('…'));
        assert_eq!(hit_tail.items[0].source_chars, long_source.chars().count() as i64);

        // 搜索译文里的中文词
        let hit_zh = cache.list_history(Some("关键词苹果"), None, None).expect("搜译文");
        assert_eq!(hit_zh.items.len(), 1);
        assert_eq!(hit_zh.items[0].id, long_id);

        // 按 headword 搜索查词
        let hit_word = cache.list_history(Some("RECHARGE"), Some("word"), None).expect("搜查词");
        assert_eq!(hit_word.items.len(), 1);
        assert_eq!(hit_word.items[0].headword.as_deref(), Some("recharge"));

        // 按 kind 筛选
        let only_capture = cache.list_history(None, Some("capture"), None).expect("筛截图");
        assert_eq!(only_capture.items.len(), 1);
        assert_eq!(only_capture.total, 3);

        // 列表把多行折成单空格预览，搜索时用空格搜跨行短语也必须命中
        let multi_line_hit = cache.list_history(Some("settings cancel"), None, None).expect("跨行搜");
        assert_eq!(multi_line_hit.items.len(), 1);
        assert_eq!(multi_line_hit.items[0].kind, "capture");
    }

    #[test]
    fn history_delete_and_clear_do_not_touch_lookup_cache() {
        let cache = Cache::in_memory().expect("内存库");
        let cache_key = entry_key("charge", "en", "m", "u", None, "h");
        cache.put(&cache_key, "charge", "en", "m", "{\"word\":\"charge\"}").expect("写缓存");

        let id1 = cache.save_history_at(&sample_history("word", "charge", "充电", Some("zh")), 1_000).expect("写 1");
        let id2 = cache.save_history_at(&sample_history("text", "Hello", "你好", Some("zh")), 2_000).expect("写 2");

        assert!(cache.delete_history_item(id1).expect("删 1"));
        assert!(!cache.delete_history_item(id1).expect("重删返回 false"));
        assert!(cache.get_history_detail(id1).expect("已删").is_none());
        assert!(cache.get_history_detail(id2).expect("仍在").is_some());

        assert_eq!(cache.clear_history().expect("清空"), 1);
        assert_eq!(cache.list_history(None, None, None).expect("查空").total, 0);
        // 词条缓存纹丝不动
        assert_eq!(cache.get(&cache_key).expect("查缓存").as_deref(), Some("{\"word\":\"charge\"}"));
    }

    #[test]
    fn history_rejects_invalid_kind_and_blank_content() {
        let cache = Cache::in_memory().expect("内存库");
        assert!(cache.save_history(&sample_history("bad", "a", "b", None)).is_err());
        assert!(cache.save_history(&sample_history("word", "   ", "b", None)).is_err());
        assert!(cache.save_history(&sample_history("text", "a", " \n ", None)).is_err());
        assert!(cache.list_history(None, Some("bad"), None).is_err());
    }

    fn make_rank_event(
        board: &str,
        sub_kind: &str,
        key: &str,
        label: &str,
        hits: i64,
        sentences: i64,
        enrich_only: bool,
    ) -> StudyEventInput {
        StudyEventInput {
            board: board.to_string(),
            sub_kind: sub_kind.to_string(),
            item_key: key.to_string(),
            display_label: label.to_string(),
            secondary_label: String::new(),
            explanation: format!("说明-{label}"),
            hit_delta: hits,
            sentence_delta: sentences,
            enrich_only,
            example: Some(StudyEventExample {
                wrong_text: String::new(),
                right_text: label.to_string(),
                sentence_text: format!("Example sentence for {label}."),
                explanation: format!("说明-{label}"),
            }),
        }
    }

    #[test]
    fn rankings_roll_30_day_window_and_reorder_automatically_on_new_day() {
        let cache = Cache::in_memory().expect("内存库");
        // 今天 2026-12-27：30 天窗口是 2026-11-28 .. 2026-12-27
        let a_old = make_rank_event("lookup_word", "word", "alpha", "alpha", 10, 4, false);
        let a_recent = make_rank_event("lookup_word", "sentence_word", "alpha", "alpha", 1, 1, false);
        let b_recent = make_rank_event("lookup_word", "word", "beta", "beta", 5, 3, false);

        cache.record_study_events_on_day(&[a_old], "2026-11-28", "2026-12-27", 1_000).expect("写 A 旧");
        cache.record_study_events_on_day(&[a_recent], "2026-12-20", "2026-12-27", 2_000).expect("写 A 新");
        cache.record_study_events_on_day(&[b_recent], "2026-12-25", "2026-12-27", 3_000).expect("写 B");

        let day1 = cache
            .list_rankings_on_day("lookup_word", None, None, None, "2026-12-27", 4_000)
            .expect("查 D1");
        assert_eq!(day1.window_start, "2026-11-28");
        assert_eq!(day1.window_end, "2026-12-27");
        assert_eq!(day1.items[0].item_key, "alpha");
        assert_eq!(day1.items[0].total_hits, 11);
        assert_eq!(day1.items[0].active_days, 2);
        assert_eq!(day1.items[1].item_key, "beta");
        assert_eq!(day1.items[1].total_hits, 5);

        // 跨入 2026-12-28：窗口滚为 2026-11-29 .. 2026-12-28，alpha 在 11-28 的 10 次过期，beta 自动跃居第 1
        assert!(cache.refresh_rankings_for_day("2026-12-28", 5_000).expect("跨天刷新"));
        assert!(!cache.refresh_rankings_for_day("2026-12-28", 6_000).expect("同天不重复刷新"));

        let day2 = cache
            .list_rankings_on_day("lookup_word", None, None, None, "2026-12-28", 6_000)
            .expect("查 D2");
        assert_eq!(day2.window_start, "2026-11-29");
        assert_eq!(day2.last_refresh_day, "2026-12-28");
        assert_eq!(day2.items[0].item_key, "beta");
        assert_eq!(day2.items[0].rank, 1);
        assert_eq!(day2.items[0].total_hits, 5);
        assert_eq!(day2.items[1].item_key, "alpha");
        assert_eq!(day2.items[1].rank, 2);
        assert_eq!(day2.items[1].total_hits, 1);
    }

    #[test]
    fn rankings_enforce_1000_entry_cap_preserving_high_frequency_items() {
        let cache = Cache::in_memory().expect("内存库");
        let mut batch = Vec::new();
        // 插入 10 个高频项（10 次）+ 1140 个低频项（1 次），总计 1150 项
        for i in 0..10 {
            batch.push(make_rank_event("lookup_word", "word", &format!("hot_{i:02}"), &format!("hot_{i:02}"), 10, 5, false));
        }
        for i in 0..1140 {
            batch.push(make_rank_event("lookup_word", "sentence_word", &format!("cold_{i:04}"), &format!("cold_{i:04}"), 1, 1, false));
        }
        cache
            .record_study_events_on_day(&batch, "2026-12-27", "2026-12-27", 10_000)
            .expect("批量写入");

        let res = cache
            .list_rankings_on_day("lookup_word", None, None, None, "2026-12-27", 10_000)
            .expect("查榜");
        assert_eq!(res.board_total, RANKING_MAX_ENTRIES);
        assert_eq!(res.items.len(), RANKING_MAX_ENTRIES as usize);
        // 所有 10 个高频项必须稳居前 10，绝不被淘汰
        for i in 0..10 {
            assert_eq!(res.items[i].total_hits, 10);
            assert!(res.items[i].item_key.starts_with("hot_"));
        }
    }

    #[test]
    fn rankings_enrich_only_adds_metadata_without_double_counting_and_search_preserves_true_rank() {
        let cache = Cache::in_memory().expect("内存库");
        let mut sentence_word =
            make_rank_event("lookup_word", "sentence_word", "resilient", "resilient", 3, 3, false);
        sentence_word.explanation.clear();
        let base = vec![
            sentence_word,
            make_rank_event("lookup_word", "word", "schedule", "schedule", 5, 2, false),
        ];
        cache.record_study_events_on_day(&base, "2026-12-27", "2026-12-27", 1_000).expect("写");

        // 学习笔记补充词性与释义（enrich_only = true）：不得把 resilient 从 3 变成 4
        let mut enrich = make_rank_event("lookup_word", "sentence_word", "resilient", "resilient", 1, 1, true);
        enrich.secondary_label = "adj".to_string();
        enrich.explanation = "有韧性的".to_string();
        cache.record_study_events_on_day(&[enrich], "2026-12-27", "2026-12-27", 2_000).expect("补充");

        let search = cache
            .list_rankings_on_day("lookup_word", None, Some("有韧性"), None, "2026-12-27", 3_000)
            .expect("搜");
        assert_eq!(search.board_total, 2);
        assert_eq!(search.matched_total, 1);
        assert_eq!(search.items[0].item_key, "resilient");
        assert_eq!(search.items[0].rank, 2, "搜索后仍保留榜单真实排名 #2");
        assert_eq!(search.items[0].total_hits, 3, "enrich_only 不得重复计数");
        assert_eq!(search.items[0].secondary_label, "adj");
        assert_eq!(search.items[0].explanation, "有韧性的");

        // 已有音标/词性的直接查词项，enrich_only 不得把音标覆盖成纯词性
        let mut with_ipa = make_rank_event("lookup_word", "word", "schedule", "schedule", 1, 0, false);
        with_ipa.secondary_label = "/ˈskedʒuːl/ · n. / v.".to_string();
        cache.record_study_events_on_day(&[with_ipa], "2026-12-27", "2026-12-27", 3_500).expect("写音标");
        let mut plain_vocab = make_rank_event("lookup_word", "sentence_word", "schedule", "schedule", 1, 1, true);
        plain_vocab.secondary_label = "n".to_string();
        cache.record_study_events_on_day(&[plain_vocab], "2026-12-27", "2026-12-27", 4_000).expect("补词");
        let check_ipa = cache
            .list_rankings_on_day("lookup_word", None, Some("schedule"), None, "2026-12-27", 4_500)
            .expect("查");
        assert_eq!(check_ipa.items[0].secondary_label, "/ˈskedʒuːl/ · n. / v.");

        // [审计 P2-3] 同天与跨天的划词查义（无音标）均不得覆盖完整词典查词的词头、音标与多义项摘要
        let mut full_dict = make_rank_event("lookup_word", "word", "receive", "receive", 1, 0, false);
        full_dict.secondary_label = "/rɪˈsiːv/ · 动".to_string();
        full_dict.explanation = "收到；接收；接待".to_string();
        cache.record_study_events_on_day(&[full_dict], "2026-12-26", "2026-12-27", 1_000).expect("写词典");
        let mut same_day_gloss = make_rank_event("lookup_word", "word", "receive", "received", 1, 1, false);
        same_day_gloss.secondary_label = "v".to_string();
        same_day_gloss.explanation = "收到了".to_string();
        cache.record_study_events_on_day(&[same_day_gloss.clone()], "2026-12-26", "2026-12-27", 2_000).expect("同天划词");
        cache.record_study_events_on_day(&[same_day_gloss], "2026-12-27", "2026-12-27", 3_000).expect("跨天划词");
        let after_gloss = cache
            .list_rankings_on_day("lookup_word", None, Some("receive"), None, "2026-12-27", 4_000)
            .expect("查 receive");
        assert_eq!(after_gloss.items[0].total_hits, 3);
        assert_eq!(after_gloss.items[0].display_label, "receive");
        assert_eq!(after_gloss.items[0].secondary_label, "/rɪˈsiːv/ · 动");
        assert_eq!(after_gloss.items[0].explanation, "收到；接收；接待");

        // [R1-P1-7] 带 `/` 或 `[` 的非音标词性/中文简释（如 `n./v.`、`利用/借助`、`[正式] 缓解`）绝不得误判为音标并覆盖真实词典音标
        for fake_ipa in ["n./v.", "v/n/adj", "利用/借助", "[正式] 缓解"] {
            let mut fake_gloss = make_rank_event("lookup_word", "word", "receive", "received", 1, 1, false);
            fake_gloss.secondary_label = fake_ipa.to_string();
            fake_gloss.explanation = "临时简释".to_string();
            cache.record_study_events_on_day(&[fake_gloss.clone()], "2026-12-26", "2026-12-27", 5_000).expect("同天假音标");
            cache.record_study_events_on_day(&[fake_gloss], "2026-12-27", "2026-12-27", 6_000).expect("跨天假音标");
        }
        let still_ipa = cache
            .list_rankings_on_day("lookup_word", None, Some("receive"), None, "2026-12-27", 7_000)
            .expect("复查 receive");
        assert_eq!(still_ipa.items[0].display_label, "receive");
        assert_eq!(still_ipa.items[0].secondary_label, "/rɪˈsiːv/ · 动");
        assert_eq!(still_ipa.items[0].explanation, "收到；接收；接待");

        // [R1-P1-8] 跨天无音标时，较早天的直接查词（sub_kind = word）仍应升级较晚天的非 word 展示词头
        let mut day1_word = make_rank_event("lookup_word", "word", "run", "run", 1, 0, false);
        day1_word.secondary_label.clear();
        let mut day2_sent = make_rank_event("lookup_word", "sentence_word", "run", "Running", 1, 1, false);
        day2_sent.secondary_label = "奔跑".to_string();
        cache.record_study_events_on_day(&[day1_word], "2026-12-26", "2026-12-27", 1_000).expect("d1");
        cache.record_study_events_on_day(&[day2_sent], "2026-12-27", "2026-12-27", 2_000).expect("d2");
        let upgraded = cache
            .list_rankings_on_day("lookup_word", None, Some("run"), None, "2026-12-27", 3_000)
            .expect("查 run");
        assert_eq!(upgraded.items[0].sub_kind, "word");
        assert_eq!(upgraded.items[0].display_label, "run");
    }

    #[test]
    fn rankings_sub_kind_filter_delete_clear_and_history_backfill_stay_isolated() {
        let cache = Cache::in_memory().expect("内存库");
        // 先写历史和词条缓存
        let key = entry_key("charge", "en", "m", "u", None, "h");
        cache.put(&key, "charge", "en", "m", "{\"ok\":1}").expect("写缓存");
        let mut h_text = sample_history(
            "text",
            "Although it rained, we have already finished the resilient migration.",
            "虽然下雨了，但我们已经完成了这次高韧性迁移。",
            Some("zh"),
        );
        h_text.study_notes_json = Some(
            serde_json::json!({
                "version": 1,
                "check": true,
                "notes": {
                    "english": true,
                    "issues": [{
                        "fragment": "I very like",
                        "replacement": "I really like",
                        "category": "chinese_english",
                        "explanation": "very 不能直接修饰动词。"
                    }],
                    "vocab": [{
                        "term": "resilient",
                        "pos": "adj",
                        "meaning": "有韧性的",
                        "synonyms": ["tough"]
                    }]
                }
            })
            .to_string(),
        );
        cache.save_history(&h_text).expect("写历史");

        // [审计 P2-4] 中译英历史（check == false）回填短语词条时应挂载英文译文例句，而不是中文原文
        let mut h_zh_en = sample_history(
            "text",
            "不要把团队的支持视为理所当然。",
            "Never take for granted the team's support.",
            Some("en"),
        );
        h_zh_en.source_lang = Some("zh".to_string());
        h_zh_en.source_lang_name = Some("中文".to_string());
        h_zh_en.study_notes_json = Some(
            serde_json::json!({
                "version": 1,
                "check": false,
                "notes": {
                    "english": true,
                    "issues": [],
                    "vocab": [{
                        "term": "take for granted",
                        "pos": "phr",
                        "meaning": "视为理所当然",
                        "synonyms": []
                    }]
                }
            })
            .to_string(),
        );
        cache.save_history(&h_zh_en).expect("写中译英历史");

        assert_eq!(cache.backfill_rankings_from_history_once().expect("首次回填"), 2);
        assert_eq!(cache.backfill_rankings_from_history_once().expect("二次回填应幂等"), 0);

        let phrase_row = cache
            .list_rankings("lookup_word", None, Some("take for granted"), None)
            .expect("查短语");
        assert_eq!(
            phrase_row.items[0].examples[0].sentence_text,
            "Never take for granted the team's support."
        );

        let grammar = cache.list_rankings("lookup_grammar", None, None, None).expect("语法榜");
        assert!(grammar.items.iter().any(|i| i.item_key == "grammar:concession-clause"));
        assert!(grammar.items.iter().any(|i| i.item_key == "grammar:present-perfect"));

        let mistake_pat = cache
            .list_rankings("mistake", Some("mistake_pattern"), None, None)
            .expect("易错句型");
        assert_eq!(mistake_pat.items.len(), 1);
        assert_eq!(mistake_pat.items[0].item_key, "mistake_pattern:very-verb");

        assert!(cache.delete_ranking_item("mistake", "mistake_pattern:very-verb").expect("删单条"));
        assert!(cache.clear_rankings(Some("lookup_grammar")).expect("清语法榜") >= 1);
        assert_eq!(cache.list_rankings("lookup_grammar", None, None, None).expect("语法空").board_total, 0);
        // 历史与查词缓存完全不受影响
        assert_eq!(cache.list_history(None, None, None).expect("历史仍在").total, 2);
        assert_eq!(cache.get(&key).expect("缓存仍在").as_deref(), Some("{\"ok\":1}"));
    }

    #[test]
    fn spaced_pos_and_ascii_bracket_tags_never_overwrite_dictionary_ipa_same_day_or_cross_day() {
        let cache = Cache::in_memory().expect("内存库");

        let dict_ev = StudyEventInput {
            board: "lookup_word".into(),
            sub_kind: "word".into(),
            item_key: "receive".into(),
            display_label: "receive".into(),
            secondary_label: "/rɪˈsiːv/ · 动".into(),
            explanation: "收到；接收；接待".into(),
            hit_delta: 1,
            sentence_delta: 0,
            enrich_only: false,
            example: None,
        };
        cache
            .record_study_events_on_day(&[dict_ev], "2026-12-26", "2026-12-26", 1_000)
            .expect("写词典查词");

        // 同日与跨日分别用带空格多词性与 ASCII 方括号标签作为划词简释写入，绝不得覆盖词典 IPA 与多义项摘要
        for (idx, (day, bad_sec)) in [
            ("2026-12-26", "v / n / adj"),
            ("2026-12-26", "[formal]"),
            ("2026-12-27", "verb / noun / adj"),
            ("2026-12-27", "[v] run"),
            ("2026-12-27", "[US] color"),
        ]
        .into_iter()
        .enumerate()
        {
            let gloss_ev = StudyEventInput {
                board: "lookup_word".into(),
                sub_kind: "sentence_word".into(),
                item_key: "receive".into(),
                display_label: "received".into(),
                secondary_label: bad_sec.into(),
                explanation: format!("单句简释 {idx}"),
                hit_delta: 1,
                sentence_delta: 1,
                enrich_only: false,
                example: None,
            };
            cache
                .record_study_events_on_day(&[gloss_ev], day, "2026-12-27", 2_000 + idx as i64)
                .expect("写划词");
        }

        let board = cache
            .list_rankings_on_day("lookup_word", None, None, None, "2026-12-27", 9_000)
            .expect("查榜");
        assert_eq!(board.items.len(), 1);
        let item = &board.items[0];
        assert_eq!(item.sub_kind, "word");
        assert_eq!(item.display_label, "receive");
        assert_eq!(item.secondary_label, "/rɪˈsiːv/ · 动");
        assert_eq!(item.explanation, "收到；接收；接待");
        assert_eq!(item.total_hits, 6);

        // [R1-CodeReview P1 #1] sentence_word 带音标 + word 不带音标（同日 & 跨日）：
        // 升级为 word 时必须把 display_label 与 explanation 无条件升为词典权威值，同时保留已有真实音标不丢
        let gloss_with_ipa_same_day = StudyEventInput {
            board: "lookup_word".into(),
            sub_kind: "sentence_word".into(),
            item_key: "run".into(),
            display_label: "running".into(),
            secondary_label: "/ˈrʌnɪŋ/".into(),
            explanation: "句中简释".into(),
            hit_delta: 1,
            sentence_delta: 1,
            enrich_only: false,
            example: None,
        };
        let word_no_ipa_same_day = StudyEventInput {
            board: "lookup_word".into(),
            sub_kind: "word".into(),
            item_key: "run".into(),
            display_label: "run".into(),
            secondary_label: "v. / n.".into(),
            explanation: "完整词典多义项释义".into(),
            hit_delta: 1,
            sentence_delta: 0,
            enrich_only: false,
            example: None,
        };
        cache
            .record_study_events_on_day(&[gloss_with_ipa_same_day], "2026-12-27", "2026-12-27", 3_000)
            .expect("同日先写带音标划词");
        cache
            .record_study_events_on_day(&[word_no_ipa_same_day], "2026-12-27", "2026-12-27", 4_000)
            .expect("同日后写无音标词典直查");

        let word_no_ipa_day1 = StudyEventInput {
            board: "lookup_word".into(),
            sub_kind: "word".into(),
            item_key: "walk".into(),
            display_label: "walk".into(),
            secondary_label: "v. / n.".into(),
            explanation: "词典：步行；散步".into(),
            hit_delta: 1,
            sentence_delta: 0,
            enrich_only: false,
            example: None,
        };
        let gloss_with_ipa_day2 = StudyEventInput {
            board: "lookup_word".into(),
            sub_kind: "sentence_word".into(),
            item_key: "walk".into(),
            display_label: "walking".into(),
            secondary_label: "/ˈwɔːkɪŋ/".into(),
            explanation: "句中简释：走着".into(),
            hit_delta: 1,
            sentence_delta: 1,
            enrich_only: false,
            example: None,
        };
        cache
            .record_study_events_on_day(&[word_no_ipa_day1], "2026-12-26", "2026-12-26", 3_100)
            .expect("前一日写无音标词典直查");
        cache
            .record_study_events_on_day(&[gloss_with_ipa_day2], "2026-12-27", "2026-12-27", 4_100)
            .expect("次日写带音标划词");

        let board2 = cache
            .list_rankings_on_day("lookup_word", None, None, None, "2026-12-27", 9_100)
            .expect("查榜2");
        let run_item = board2.items.iter().find(|i| i.item_key == "run").expect("run 存在");
        assert_eq!(run_item.sub_kind, "word");
        assert_eq!(run_item.display_label, "run");
        assert_eq!(run_item.explanation, "完整词典多义项释义");
        assert_eq!(run_item.secondary_label, "/ˈrʌnɪŋ/");

        let walk_item = board2.items.iter().find(|i| i.item_key == "walk").expect("walk 存在");
        assert_eq!(walk_item.sub_kind, "word");
        assert_eq!(walk_item.display_label, "walk");
        assert_eq!(walk_item.explanation, "词典：步行；散步");
        assert_eq!(walk_item.secondary_label, "/ˈwɔːkɪŋ/");
    }
}
