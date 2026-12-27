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
        CREATE INDEX IF NOT EXISTS idx_history_created ON history(created_at DESC, id DESC);",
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
}
