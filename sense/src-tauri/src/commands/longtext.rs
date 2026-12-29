//! 长文翻译：边生成边推给前端，不因单次输出上限截断。
//!
//! 两层配合解决长文触及模型单次输出上限（`finish_reason = "length"`）的问题：
//! 1. **按段分块 + 滑动多轮上下文**：短中篇保持整篇一次发（零额外开销、提示词逐字节不变）；
//!    估算译文会逼近安全阈值的长文，按空行 / 换行 / 句末 / 子句 / 字符边界无损切块，
//!    并把前一块末尾的「原文 + 译文」以标准多轮 `user`/`assistant` 对带入下一块，
//!    保持术语、人名、指代和语气前后一致，同时每块仍全程流式拼接。
//! 2. **截断自动续译兜底**：即使单块仍因低上限模型（如本地 Ollama）或极端语种膨胀
//!    返回 `finish_reason = "length"`，自动发起多轮续译、流式去掉接缝重复词句，
//!    并设轮次上限与退化重复检测，真续不完时仍如实上报 `truncated = true`（不假装成功）。

use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::commands::language::{load_pref, Languages};
use crate::lang::{self, Lang};
use crate::providers as provider_registry;
use crate::providers::openai_compat::{self, CancelCheck, ChatMessage};
use crate::providers::Provider;
use crate::secrets;

/// 单次请求的输出上限。与 DeepSeek 非思考模式等主流 API 硬上限（8192）对齐。
const LONG_MAX_TOKENS: u32 = 8192;

/// 估算译文不超过这么多 token 时整篇一次送，不预切块（留足 2 倍以上余量避免触顶）。
const SINGLE_SHOT_EST_LIMIT: usize = 3_600;
/// 超过单次阈值时，每块的目标估算输出 token 数（预留 3 倍以上余量，降低首字延迟与截断概率）。
const CHUNK_TARGET_EST_TOKENS: usize = 2_400;

/// 带给下一块的滑动上下文估算 token 上限（按估算 token 而非对称字符数，适配中英 3.5–4.5× 字符比）。
/// 段落/单行对齐裁剪时，上下文原文 + 译文合计不超过 `CONTEXT_TAIL_MAX_TOKENS`；
/// 退回携带整块时（保证 100% 语义对齐），合计不超过 `CONTEXT_WHOLE_MAX_TOKENS`，超出则宁可不带也不拼错位样本。
const CONTEXT_TAIL_MAX_TOKENS: usize = 1_600;
const CONTEXT_WHOLE_MAX_TOKENS: usize = 5_000;

/// 单块命中 `finish_reason = "length"` 时的最大自动续译轮次，防止失控死循环。
const MAX_CONTINUATIONS_PER_CHUNK: usize = 5;

/// 接缝去重窗口（字符数）：覆盖英文整句从头重说（约 40–50 词），非复读首片即透传、零额外延迟。
const SEAM_DEDUP_WINDOW: usize = 320;
/// 接缝去重最小命中长度：CJK 字符（汉字/假名/谚文）至少 4 字，其余文字与标点至少 8 字符，
/// 避免带弯引号/重音字母的 4 字符西文短词被误删。
const SEAM_MIN_CJK_CHARS: usize = 4;
const SEAM_MIN_NON_CJK_CHARS: usize = 8;

/// 续译指令。`tools/mock-provider.mjs` 靠其中的 `"因为输出长度限制中断了"` 识别续译请求。
const CONTINUE_PROMPT: &str = "上面这段译文因为输出长度限制中断了。请紧接上面已输出的最后一个字继续翻译原文剩余部分，保持一致的术语、风格和段落格式。不要重复已经输出的任何内容，不要加解释、省略号或额外标记，只输出剩余译文。";

/// 每次长文翻译领一个编号；「停止」把当前及更早的编号都标成取消。
///
/// 以前是一个全局布尔：下一次翻译一开始就把它复位，上一条流可能再也停不下来，
/// 而长文的时限现在有十几分钟，孤儿流会一直计费。
static LATEST: AtomicU64 = AtomicU64::new(0);
static CANCELLED_UPTO: AtomicU64 = AtomicU64::new(0);

fn begin() -> u64 {
    LATEST.fetch_add(1, Ordering::SeqCst) + 1
}

fn is_cancelled(id: u64) -> bool {
    CANCELLED_UPTO.load(Ordering::SeqCst) >= id
}

/// 用户点「停止」，或离开阅读视图、开始新的查询。
#[tauri::command]
pub fn cancel_translate() {
    CANCELLED_UPTO.store(LATEST.load(Ordering::SeqCst), Ordering::SeqCst);
}

/// 长文结果：除了译文，还要告诉前端它是不是完整的。
#[derive(Clone, Serialize)]
pub struct LongTextResult {
    pub text: String,
    /// 撞到输出上限（finish_reason = length）且自动续译未能补全。
    pub truncated: bool,
    /// 其它没有正常写完的原因：被停止、被内容策略中止、没收到结束标记……正常结束为 None。
    pub incomplete: Option<String>,
    /// 本次翻译用到的模型名，供历史记录展示。
    pub model: String,
    /// 原文语言与目标语言（开始时已经用事件告诉过前端一次，这里再带一份，结果自成一体）。
    #[serde(flatten)]
    pub languages: Languages,
}

/// 结束方式 → 「译文不完整」的原因。正常结束（stop，或只收到 [DONE]）返回 None；
/// length 由 `truncated` 单独提示，这里不重复。
fn incomplete_reason(finish_reason: Option<&str>, done: bool, cancelled: bool) -> Option<String> {
    if cancelled {
        return Some("你点了停止".to_string());
    }
    match finish_reason {
        Some("stop") | Some("length") => None,
        Some("content_filter") => Some("模型服务以「内容策略」中止了输出".to_string()),
        Some(other) => Some(format!("模型服务以「{other}」结束了输出")),
        None if done => None,
        None => Some("没有收到结束标记，连接可能提前关闭了".to_string()),
    }
}

#[derive(Clone, Serialize)]
struct LongTextDelta {
    request_id: String,
    text: String,
}

/// 翻译开始时告诉前端：原文是什么语言、会译成什么语言（两栏的标题据此标出）。
#[derive(Clone, Serialize)]
struct LongTextLang {
    request_id: String,
    #[serde(flatten)]
    languages: Languages,
}

/// 长文翻译的系统提示词，目标语言按偏好与原文语言取（规则见 `lang.rs`）。
///
/// 头一句是 `tools/mock-provider.mjs` 认「长文翻译」请求的标记（MARKERS.longText），必须原样保留。
/// 目标是中文、英文时与改动前逐字节相同（单测钉着）；模型自己认原文语言，这里不另外告诉它。
fn system_prompt(target: &Lang) -> String {
    format!(
        "你是翻译引擎。把 user 给的整篇文本翻译成{}。\n\
         要求：\n\
         1. 先通读全文再动笔，术语、人名、指代前后保持一致；\n\
         2. 保留原有分段与换行；\n\
         3. 代码、命令、路径、URL、版本号、数字原样保留；\n\
         4. 只输出译文，不要解释、不要加引号或 Markdown 代码块。",
        target.name
    )
}

// ───────────────────────── 估算与无损分块 ─────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetDensity {
    Cjk,
    Latin,
    HighToken,
}

fn target_density(target: &Lang) -> TargetDensity {
    match target.code {
        "zh" | "zh-Hant" | "ja" => TargetDensity::Cjk,
        "ru" | "uk" | "ar" | "he" | "th" | "hi" | "el" | "ko" => TargetDensity::HighToken,
        _ => TargetDensity::Latin,
    }
}

fn target_uses_spaces(target: &Lang) -> bool {
    !matches!(target.code, "zh" | "zh-Hant" | "ja" | "th")
}

fn is_han(ch: char) -> bool {
    matches!(
        ch,
        '\u{3400}'..='\u{4DBF}'
            | '\u{4E00}'..='\u{9FFF}'
            | '\u{F900}'..='\u{FAFF}'
            | '\u{20000}'..='\u{2FA1F}'
    )
}

fn is_kana_or_hangul(ch: char) -> bool {
    matches!(
        ch,
        '\u{3040}'..='\u{30FF}' | '\u{AC00}'..='\u{D7AF}' | '\u{1100}'..='\u{11FF}'
    )
}

/// 单个字符对应的保守输出估算（毫 token，1000 = 1 token）。可加性保证打包阶段 O(1) 增量更新。
fn char_milli_tokens(ch: char, density: TargetDensity) -> u64 {
    if is_han(ch) {
        match density {
            TargetDensity::Cjk => 1_300,
            TargetDensity::Latin => 1_600,
            TargetDensity::HighToken => 2_200,
        }
    } else if is_kana_or_hangul(ch) {
        match density {
            TargetDensity::Cjk => 1_000,
            TargetDensity::Latin => 1_100,
            TargetDensity::HighToken => 1_600,
        }
    } else if matches!(ch, ' ' | '\t' | '\n' | '\r') {
        200
    } else if ch.is_ascii() {
        match density {
            TargetDensity::Cjk => 380,
            TargetDensity::Latin => 450,
            TargetDensity::HighToken => 800,
        }
    } else {
        match density {
            TargetDensity::Cjk => 750,
            TargetDensity::Latin => 900,
            TargetDensity::HighToken => 1_300,
        }
    }
}

fn str_milli_tokens(text: &str, density: TargetDensity) -> u64 {
    text.chars().map(|ch| char_milli_tokens(ch, density)).sum()
}

fn milli_to_tokens(milli: u64) -> usize {
    milli.div_ceil(1_000) as usize
}

/// 保守估算 `text` 翻译成 `target` 后的输出 token 数。
fn estimate_output_tokens(text: &str, target: &Lang) -> usize {
    milli_to_tokens(str_milli_tokens(text, target_density(target)))
}

/// 粗略估算一段文本自身的 token 数（用于控制上下文对体积，与翻译方向无关）。
fn approx_self_tokens(text: &str) -> usize {
    let milli: u64 = text
        .chars()
        .map(|ch| {
            if is_han(ch) {
                1_200
            } else if is_kana_or_hangul(ch) {
                1_000
            } else if matches!(ch, ' ' | '\t' | '\n' | '\r') {
                150
            } else if ch.is_ascii() {
                280
            } else {
                600
            }
        })
        .sum();
    milli_to_tokens(milli)
}

/// 判断一个片段是否是**单个**完整闭合的 Markdown 围栏代码块（首行开围栏、中间未提前闭合、末行闭围栏）。
fn is_complete_fenced_block(text: &str) -> bool {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() < 2 {
        return false;
    }
    let Some((open_char, open_len, _)) = parse_fence_line(lines[0]) else {
        return false;
    };
    for &mid in &lines[1..lines.len() - 1] {
        if let Some((c, n, only_ws)) = parse_fence_line(mid) {
            if c == open_char && n >= open_len && only_ws {
                return false;
            }
        }
    }
    parse_fence_line(lines[lines.len() - 1])
        .is_some_and(|(close_char, close_len, only_ws)| {
            close_char == open_char && close_len >= open_len && only_ws
        })
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Chunk {
    text: String,
    /// 原文里紧跟在本块之后的分隔符（最后一块为空串）。所有块的 `text + sep_after` 拼回原串一字不差。
    sep_after: String,
}

#[derive(Debug, Clone)]
struct Segment<'a> {
    text: &'a str,
    sep_after: &'a str,
}

/// 检查一行是否是 Markdown 代码围栏开/关标记（CommonMark §4.4/§4.5：至多 3 个前导 ASCII 空格 + 至少 3 个 ` 或 ~）。
fn parse_fence_line(line: &str) -> Option<(char, usize, bool)> {
    let leading_spaces = line.bytes().take_while(|&b| b == b' ').count();
    if leading_spaces > 3 {
        return None;
    }
    let trimmed = &line[leading_spaces..];
    let first = trimmed.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == first).count();
    if count < 3 {
        return None;
    }
    let rest = &trimmed[count..];
    let rest_trimmed = rest.trim_matches([' ', '\t', '\r', '\n']);
    // 规范：反引号围栏的 info string 不能含反引号；闭围栏后面只能有空白
    if first == '`' && rest_trimmed.contains('`') {
        return None;
    }
    Some((first, count, rest_trimmed.is_empty()))
}

/// 第 1 级：按空行（段落边界）切分，尽量不拆开 Markdown 围栏代码块内部的空行。
fn split_blank_lines(text: &str) -> Vec<Segment<'_>> {
    // 先把文本拆成带原始换行符的行切片
    let mut lines: Vec<(usize, usize, &str)> = Vec::new();
    let mut start = 0usize;
    for (idx, ch) in text.char_indices() {
        if ch == '\n' {
            let end = idx + 1;
            lines.push((start, end, &text[start..end]));
            start = end;
        }
    }
    if start < text.len() {
        lines.push((start, text.len(), &text[start..]));
    }

    let mut segments = Vec::new();
    let mut para_start: Option<usize> = None;
    let mut para_end = 0usize;
    let mut fence: Option<(char, usize)> = None;

    let mut i = 0usize;
    while i < lines.len() {
        let (l_start, l_end, line) = lines[i];
        let is_blank = line.trim_matches([' ', '\t', '\r', '\n']).is_empty();

        if let Some((f_char, f_len)) = fence {
            if let Some((c, n, only_ws)) = parse_fence_line(line) {
                if c == f_char && n >= f_len && only_ws {
                    fence = None;
                }
            }
            if para_start.is_none() {
                para_start = Some(l_start);
            }
            para_end = l_end;
            i += 1;
            continue;
        }

        if is_blank {
            if let Some(p_start) = para_start {
                // 若前面积累的全是开头空行（罕见：非 trim 输入），继续并入首个非空段前，不发出空文本段
                if text[p_start..para_end]
                    .trim_matches([' ', '\t', '\r', '\n'])
                    .is_empty()
                {
                    para_end = l_end;
                    i += 1;
                    continue;
                }
                // 吞掉连续所有空行，以及紧接其前那个非空行末尾的换行符，构成完整的空行分隔符
                let mut sep_start = para_end;
                if text[p_start..para_end].ends_with("\r\n") {
                    sep_start -= 2;
                } else if text[p_start..para_end].ends_with('\n') {
                    sep_start -= 1;
                }
                let mut j = i + 1;
                while j < lines.len()
                    && lines[j].2.trim_matches([' ', '\t', '\r', '\n']).is_empty()
                {
                    j += 1;
                }
                let sep_end = lines[j - 1].1;
                if j == lines.len() {
                    // 末尾拖着空行（未 trim 输入）：连同尾空行一并留在最后一段，保证末尾段 sep_after == ""
                    segments.push(Segment {
                        text: &text[p_start..sep_end],
                        sep_after: "",
                    });
                } else {
                    segments.push(Segment {
                        text: &text[p_start..sep_start],
                        sep_after: &text[sep_start..sep_end],
                    });
                }
                para_start = None;
                i = j;
                continue;
            }
            // 开头若意外有空行，保留在首个非空段前
            para_start = Some(l_start);
            para_end = l_end;
            i += 1;
            continue;
        }

        if let Some((c, n, _)) = parse_fence_line(line) {
            fence = Some((c, n));
        }
        if para_start.is_none() {
            para_start = Some(l_start);
        }
        para_end = l_end;
        i += 1;
    }

    if let Some(p_start) = para_start {
        segments.push(Segment {
            text: &text[p_start..para_end],
            sep_after: "",
        });
    }

    segments
}

/// 第 2 级：按单行换行切分（保留 `\r\n` 或 `\n` 作为分隔符；连续换行合并进前一段的 `sep_after`，不产生空文本段）。
fn split_lines(text: &str) -> Vec<Segment<'_>> {
    let mut out: Vec<Segment<'_>> = Vec::new();
    let mut start = 0usize;
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            let line_end = if i > start && bytes[i - 1] == b'\r' {
                i - 1
            } else {
                i
            };
            let mut sep_end = i + 1;
            // 把紧随其后的连续换行（含 CRLF）一起并进同一个分隔符，保证每段 text 非空
            while sep_end < bytes.len() {
                if bytes[sep_end] == b'\n' {
                    sep_end += 1;
                } else if bytes[sep_end] == b'\r'
                    && sep_end + 1 < bytes.len()
                    && bytes[sep_end + 1] == b'\n'
                {
                    sep_end += 2;
                } else {
                    break;
                }
            }
            if line_end == start {
                // 开头就是换行：并到上一项（若有），否则留到首个非空行前
                if let Some(prev) = out.last_mut() {
                    let prev_start = prev.sep_after.as_ptr() as usize - text.as_ptr() as usize;
                    prev.sep_after = &text[prev_start..sep_end];
                    start = sep_end;
                }
                i = sep_end;
                continue;
            }
            if sep_end == bytes.len() {
                // 末尾拖着换行且后面再无正文：连同换行留在最后一段 text，保证末尾段 sep_after == ""
                out.push(Segment {
                    text: &text[start..sep_end],
                    sep_after: "",
                });
                start = sep_end;
                break;
            }
            out.push(Segment {
                text: &text[start..line_end],
                sep_after: &text[line_end..sep_end],
            });
            start = sep_end;
            i = sep_end;
            continue;
        }
        i += 1;
    }
    if start < text.len() {
        out.push(Segment {
            text: &text[start..],
            sep_after: "",
        });
    }
    out
}

fn is_closing_wrapper(ch: char) -> bool {
    matches!(
        ch,
        '"' | '\'' | '”' | '’' | ')' | ']' | '」' | '』' | '）' | '》' | '】'
    )
}

fn ends_with_common_abbrev(prefix: &str) -> bool {
    let token = prefix
        .rsplit(|c: char| c.is_whitespace() || matches!(c, '(' | '[' | '"' | '\'' | '“'))
        .next()
        .unwrap_or("");
    let lower = token.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "mr." | "mrs." | "ms." | "dr." | "prof." | "sr." | "jr." | "st." | "vs."
            | "etc." | "inc." | "ltd." | "co." | "e.g." | "i.e." | "u.s." | "u.k."
            | "ph.d." | "fig." | "no."
    )
}

/// 第 3 级：按句末标点切分（中文句末标点直接切；西文句末标点要求后接空白，避免拆断小数/网址/版本号）。
fn split_sentences(text: &str) -> Vec<Segment<'_>> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut iter = text.char_indices().peekable();

    while let Some((idx, ch)) = iter.next() {
        if matches!(ch, '。' | '！' | '？' | '；') {
            let mut end = idx + ch.len_utf8();
            while let Some(&(n_idx, n_ch)) = iter.peek() {
                if is_closing_wrapper(n_ch) {
                    end = n_idx + n_ch.len_utf8();
                    iter.next();
                } else {
                    break;
                }
            }
            if end < text.len() {
                out.push(Segment {
                    text: &text[start..end],
                    sep_after: "",
                });
                start = end;
            }
        } else if matches!(ch, '.' | '!' | '?' | ';') {
            let punct_end = idx + ch.len_utf8();
            if ch == '.' && ends_with_common_abbrev(&text[start..punct_end]) {
                continue;
            }
            let mut look = iter.clone();
            let mut end = punct_end;
            while let Some(&(n_idx, n_ch)) = look.peek() {
                if is_closing_wrapper(n_ch) {
                    end = n_idx + n_ch.len_utf8();
                    look.next();
                } else {
                    break;
                }
            }
            let ws_start = end;
            let mut ws_end = ws_start;
            while let Some(&(n_idx, n_ch)) = look.peek() {
                if matches!(n_ch, ' ' | '\t') {
                    ws_end = n_idx + n_ch.len_utf8();
                    look.next();
                } else {
                    break;
                }
            }
            if ws_end > ws_start && ws_end < text.len() {
                out.push(Segment {
                    text: &text[start..ws_start],
                    sep_after: &text[ws_start..ws_end],
                });
                start = ws_end;
                iter = look;
            }
        }
    }

    if start < text.len() {
        out.push(Segment {
            text: &text[start..],
            sep_after: "",
        });
    }
    out
}

/// 第 4 级：按子句标点或空格切分。
fn split_clauses_or_spaces(text: &str, by_space_only: bool) -> Vec<Segment<'_>> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut iter = text.char_indices().peekable();

    while let Some((idx, ch)) = iter.next() {
        if !by_space_only && matches!(ch, '，' | '、' | '：') {
            let end = idx + ch.len_utf8();
            if end < text.len() {
                out.push(Segment {
                    text: &text[start..end],
                    sep_after: "",
                });
                start = end;
            }
        } else if !by_space_only && matches!(ch, ',' | ':') {
            let end = idx + ch.len_utf8();
            let mut look = iter.clone();
            let mut ws_end = end;
            while let Some(&(n_idx, n_ch)) = look.peek() {
                if matches!(n_ch, ' ' | '\t') {
                    ws_end = n_idx + n_ch.len_utf8();
                    look.next();
                } else {
                    break;
                }
            }
            if ws_end > end && ws_end < text.len() {
                out.push(Segment {
                    text: &text[start..end],
                    sep_after: &text[end..ws_end],
                });
                start = ws_end;
                iter = look;
            }
        } else if by_space_only && matches!(ch, ' ' | '\t') {
            let ws_start = idx;
            let mut ws_end = idx + ch.len_utf8();
            while let Some(&(n_idx, n_ch)) = iter.peek() {
                if matches!(n_ch, ' ' | '\t') {
                    ws_end = n_idx + n_ch.len_utf8();
                    iter.next();
                } else {
                    break;
                }
            }
            if ws_start > start && ws_end < text.len() {
                out.push(Segment {
                    text: &text[start..ws_start],
                    sep_after: &text[ws_start..ws_end],
                });
                start = ws_end;
            }
        }
    }

    if start < text.len() {
        out.push(Segment {
            text: &text[start..],
            sep_after: "",
        });
    }
    out
}

/// 第 5 级：完全无标点无空格的超长连续串，按 UTF-8 字符边界安全切分（每段至少推进 1 字符）。
fn split_by_chars(text: &str, density: TargetDensity, target_milli: u64) -> Vec<Segment<'_>> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut acc = 0u64;

    for (idx, ch) in text.char_indices() {
        let cost = char_milli_tokens(ch, density);
        if idx > start && acc + cost > target_milli {
            out.push(Segment {
                text: &text[start..idx],
                sep_after: "",
            });
            start = idx;
            acc = cost;
        } else {
            acc += cost;
        }
    }
    if start < text.len() {
        out.push(Segment {
            text: &text[start..],
            sep_after: "",
        });
    }
    out
}

/// 递归下钻，保证每个原子片段的估算输出都不超过 `target_milli`（完整围栏代码块允许放宽到
/// `single_limit_milli` 避免从中间劈开未闭合的 ```；单字符本身超过除外），且完整保留外层 `trailing_sep`。
fn break_into_atomic<'a>(
    text: &'a str,
    trailing_sep: &'a str,
    level: u8,
    density: TargetDensity,
    target_milli: u64,
    single_limit_milli: u64,
    out: &mut Vec<Segment<'a>>,
) {
    if text.is_empty() {
        if let Some(last) = out.last_mut() {
            // 极端空段不会出现在正常输入，但保留逻辑闭合
            debug_assert!(last.sep_after.is_empty() || !trailing_sep.is_empty());
        }
        return;
    }

    let text_milli = str_milli_tokens(text, density);
    if text_milli <= target_milli
        || (level <= 1 && text_milli <= single_limit_milli && is_complete_fenced_block(text))
    {
        out.push(Segment { text, sep_after: trailing_sep });
        return;
    }

    let parts = match level {
        0 => split_blank_lines(text),
        1 => split_lines(text),
        2 => split_sentences(text),
        3 => split_clauses_or_spaces(text, false),
        4 => split_clauses_or_spaces(text, true),
        _ => {
            let mut pieces = split_by_chars(text, density, target_milli);
            if let Some(last) = pieces.last_mut() {
                last.sep_after = trailing_sep;
            }
            out.extend(pieces);
            return;
        }
    };

    if parts.len() <= 1 {
        break_into_atomic(
            text,
            trailing_sep,
            level + 1,
            density,
            target_milli,
            single_limit_milli,
            out,
        );
        return;
    }

    let last_idx = parts.len() - 1;
    for (idx, seg) in parts.into_iter().enumerate() {
        let sep = if idx == last_idx {
            // 原片段最后一段没有内部 sep_after，承接外层的 trailing_sep
            debug_assert!(seg.sep_after.is_empty());
            trailing_sep
        } else {
            seg.sep_after
        };
        let seg_milli = str_milli_tokens(seg.text, density);
        if seg_milli <= target_milli
            || (level == 0 && seg_milli <= single_limit_milli && is_complete_fenced_block(seg.text))
        {
            out.push(Segment { text: seg.text, sep_after: sep });
        } else {
            break_into_atomic(
                seg.text,
                sep,
                level + 1,
                density,
                target_milli,
                single_limit_milli,
                out,
            );
        }
    }
}

/// 把长文按段落 / 换行 / 句末 / 子句 / 字符边界无损切成若干块。
///
/// 不变量：
/// - 短于等于 `single_shot_limit` 的文本原样返回 1 块；
/// - 所有块按 `text + sep_after` 依次拼接，与 `source` 逐字节相等。
fn split_for_translation(
    source: &str,
    target: &Lang,
    single_shot_limit: usize,
    chunk_target: usize,
) -> Vec<Chunk> {
    if source.is_empty() {
        return Vec::new();
    }

    if estimate_output_tokens(source, target) <= single_shot_limit {
        return vec![Chunk {
            text: source.to_string(),
            sep_after: String::new(),
        }];
    }

    let density = target_density(target);
    let target_milli = (chunk_target as u64).max(1) * 1_000;
    let single_limit_milli = (single_shot_limit as u64).max(chunk_target as u64).max(1) * 1_000;
    let mut atomic = Vec::new();
    break_into_atomic(
        source,
        "",
        0,
        density,
        target_milli,
        single_limit_milli,
        &mut atomic,
    );

    // 贪心打包：O(N) 增量累加毫 token
    let mut chunks: Vec<(Chunk, u64)> = Vec::new();
    let mut cur_text = String::new();
    let mut cur_sep = String::new();
    let mut cur_milli = 0u64;
    let mut cur_sep_milli = 0u64;

    for seg in atomic {
        if seg.text.is_empty() {
            // 防御兜底：空段不另起新块，仅把分隔符并到当前分隔符后，保持原字节顺序
            cur_sep.push_str(seg.sep_after);
            cur_sep_milli += str_milli_tokens(seg.sep_after, density);
            continue;
        }
        let seg_milli = str_milli_tokens(seg.text, density);
        let seg_sep_milli = str_milli_tokens(seg.sep_after, density);
        if cur_text.is_empty() {
            cur_text.push_str(seg.text);
            cur_sep.push_str(seg.sep_after);
            cur_milli = seg_milli;
            cur_sep_milli = seg_sep_milli;
        } else if cur_milli + cur_sep_milli + seg_milli <= target_milli {
            cur_text.push_str(&cur_sep);
            cur_text.push_str(seg.text);
            cur_milli += cur_sep_milli + seg_milli;
            cur_sep.clear();
            cur_sep.push_str(seg.sep_after);
            cur_sep_milli = seg_sep_milli;
        } else {
            chunks.push((
                Chunk {
                    text: std::mem::take(&mut cur_text),
                    sep_after: std::mem::take(&mut cur_sep),
                },
                cur_milli,
            ));
            cur_text.push_str(seg.text);
            cur_sep.push_str(seg.sep_after);
            cur_milli = seg_milli;
            cur_sep_milli = seg_sep_milli;
        }
    }

    if !cur_text.is_empty() {
        chunks.push((
            Chunk {
                text: cur_text,
                sep_after: cur_sep,
            },
            cur_milli,
        ));
    }

    // 合并过小的尾巴：避免最后 1–2 行单独发一次请求，只要合并后仍在安全单次阈值内
    let merge_limit_milli = (single_shot_limit as u64) * 1_000;
    let tiny_tail_milli = target_milli / 4;
    if chunks.len() >= 2 {
        let last_milli = chunks[chunks.len() - 1].1;
        let prev_idx = chunks.len() - 2;
        let sep_milli = str_milli_tokens(&chunks[prev_idx].0.sep_after, density);
        if last_milli < tiny_tail_milli
            && chunks[prev_idx].1 + sep_milli + last_milli <= merge_limit_milli
        {
            let (last_chunk, _) = chunks.pop().expect("len >= 2");
            let prev = &mut chunks[prev_idx].0;
            prev.text.push_str(&prev.sep_after);
            prev.text.push_str(&last_chunk.text);
            prev.sep_after = last_chunk.sep_after;
        }
    }

    chunks.into_iter().map(|(chunk, _)| chunk).collect()
}

// ───────────────────────── 滑动多轮上下文 ─────────────────────────

/// 按空行切成非空段落。
fn non_empty_paragraphs(text: &str) -> Vec<&str> {
    split_blank_lines(text)
        .into_iter()
        .map(|s| s.text.trim())
        .filter(|s| !s.is_empty())
        .collect()
}

/// 按单行换行切成非空行（兼容微信/钉钉/PDF 粘贴里常见的单 `\n` 换行）。
fn non_empty_lines(text: &str) -> Vec<&str> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect()
}

/// 从一一对应的等长单元数组末尾截取若干单元，使合计 token 控制在 `tail_max` 内；
/// 若连最后 1 个单元本身都超出 `tail_max` 但仍在 `whole_max` 内，仍完整保留该单元以保持 1:1 语义对齐。
fn take_aligned_tail(
    src_units: &[&str],
    dst_units: &[&str],
    joiner: &str,
    tail_max: usize,
    whole_max: usize,
) -> Option<(String, String)> {
    if src_units.len() < 2 || src_units.len() != dst_units.len() {
        return None;
    }
    let mut take = 0usize;
    let mut combined_tokens = 0usize;
    for idx in (0..src_units.len()).rev() {
        let unit_tokens = approx_self_tokens(src_units[idx]) + approx_self_tokens(dst_units[idx]);
        if take > 0 && combined_tokens + unit_tokens > tail_max {
            break;
        }
        take += 1;
        combined_tokens += unit_tokens;
    }
    if combined_tokens > whole_max {
        return None;
    }
    let start = src_units.len() - take;
    Some((src_units[start..].join(joiner), dst_units[start..].join(joiner)))
}

/// 从上一块的「原文 + 译文」中提取**严格语义对齐**的尾部上下文，传给下一块保持术语与指代连贯。
///
/// 不变量：绝不用独立字符窗口把原文和译文切成不对应的两截（在中英 3.5–4.5× 字符比下，
/// 独立截尾会造出「译文跳过前半段 / 译文凭空多写 4 倍」的坏 1-shot 示范）：
/// 1. 优先按等数空行段落对齐取末尾（单段本身超限时再尝试对最后一段按单行对齐）；
/// 2. 其次按等数单 `\n` 非空行对齐取末尾；
/// 3. 再次若整块原文 + 译文合计仍在 `CONTEXT_WHOLE_MAX_TOKENS` 内，直接带整块（100% 一一对应）；
/// 4. 实在无法干净对齐且体积过大时返回 `None`，宁可不带上下文也不传错位示范。
fn aligned_context_pair(prev_source: &str, prev_translation: &str) -> Option<(String, String)> {
    let src = prev_source.trim();
    let dst = prev_translation.trim();
    if src.is_empty() || dst.is_empty() {
        return None;
    }

    let src_paras = non_empty_paragraphs(src);
    let dst_paras = non_empty_paragraphs(dst);
    if src_paras.len() >= 2 && src_paras.len() == dst_paras.len() {
        if let Some(pair) = take_aligned_tail(
            &src_paras,
            &dst_paras,
            "\n\n",
            CONTEXT_TAIL_MAX_TOKENS,
            CONTEXT_WHOLE_MAX_TOKENS,
        ) {
            return Some(pair);
        }
        // 最后一段本身过大：尝试对最后一段内部按单行对齐取尾
        let last_src = src_paras[src_paras.len() - 1];
        let last_dst = dst_paras[dst_paras.len() - 1];
        if let Some(pair) = take_aligned_tail(
            &non_empty_lines(last_src),
            &non_empty_lines(last_dst),
            "\n",
            CONTEXT_TAIL_MAX_TOKENS,
            CONTEXT_WHOLE_MAX_TOKENS,
        ) {
            return Some(pair);
        }
    }

    let src_lines = non_empty_lines(src);
    let dst_lines = non_empty_lines(dst);
    if let Some(pair) = take_aligned_tail(
        &src_lines,
        &dst_lines,
        "\n",
        CONTEXT_TAIL_MAX_TOKENS,
        CONTEXT_WHOLE_MAX_TOKENS,
    ) {
        return Some(pair);
    }

    // 段落/行数对不上（或只有单段），但整块原文 + 译文仍在预算内：整块传入，严格一一对应
    if approx_self_tokens(src) + approx_self_tokens(dst) <= CONTEXT_WHOLE_MAX_TOKENS {
        return Some((src.to_string(), dst.to_string()));
    }

    None
}

fn build_chunk_messages(
    system: &str,
    chunk_text: &str,
    context: Option<(&str, &str)>,
    prev_reasoning: Option<String>,
) -> Vec<ChatMessage> {
    let mut messages = Vec::with_capacity(if context.is_some() { 4 } else { 2 });
    messages.push(ChatMessage::system(system));
    if let Some((prev_src, prev_dst)) = context {
        if let Some((src_tail, dst_tail)) = aligned_context_pair(prev_src, prev_dst) {
            messages.push(ChatMessage::user(src_tail));
            messages.push(ChatMessage::assistant_with_reasoning(
                dst_tail,
                prev_reasoning,
            ));
        }
    }
    messages.push(ChatMessage::user(chunk_text));
    messages
}

fn build_continuation_messages(
    system: &str,
    chunk_text: &str,
    partial_translation: &str,
    reasoning_content: Option<String>,
) -> Vec<ChatMessage> {
    vec![
        ChatMessage::system(system),
        ChatMessage::user(chunk_text),
        ChatMessage::assistant_with_reasoning(partial_translation, reasoning_content),
        ChatMessage::user(CONTINUE_PROMPT),
    ]
}

// ───────────────────────── 流式块间拼接与接缝去重 ─────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum JoinSep {
    Paragraph,
    Line,
    Space,
    None,
}

impl JoinSep {
    fn from_source_sep(sep: &str, target: &Lang) -> Self {
        let newlines = sep.chars().filter(|&c| c == '\n').count();
        if newlines >= 2 {
            JoinSep::Paragraph
        } else if newlines == 1 {
            JoinSep::Line
        } else if !sep.is_empty() && target_uses_spaces(target) {
            JoinSep::Space
        } else {
            JoinSep::None
        }
    }
}

fn starts_with_closing_punct(text: &str) -> bool {
    text.chars().next().is_some_and(|ch| {
        matches!(
            ch,
            '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '。' | '，' | '；' | '：' | '！'
                | '？' | '、' | '）' | '」' | '』' | '”' | '’'
        )
    })
}

/// 保证「发给前端的所有 delta 拼起来 == 最终 `LongTextResult.text`」，
/// 且块间分隔符只在下一块真正吐出内容前发出，出错或停止时不会留下悬空空行。
struct StreamJoiner<F: FnMut(&str)> {
    accumulated: String,
    pending_sep: Option<JoinSep>,
    trim_leading_newlines: bool,
    emit: F,
}

impl<F: FnMut(&str)> StreamJoiner<F> {
    fn new(emit: F) -> Self {
        Self {
            accumulated: String::new(),
            pending_sep: None,
            trim_leading_newlines: false,
            emit,
        }
    }

    /// 上一块结束后登记分隔符，下一块真正有内容到达时再补齐发出。
    fn prepare_next(&mut self, source_sep: &str, target: &Lang) {
        self.pending_sep = Some(JoinSep::from_source_sep(source_sep, target));
        self.trim_leading_newlines = true;
    }

    /// 推送新一块的首轮流式增量：按需吃掉模型在块首多吐的换行，再补齐精准的块间分隔符。
    fn push_chunk_delta(&mut self, delta: &str) -> String {
        let piece = if self.trim_leading_newlines {
            let trimmed = delta.trim_start_matches(['\r', '\n']);
            if trimmed.is_empty() {
                return String::new();
            }
            self.trim_leading_newlines = false;
            trimmed
        } else {
            delta
        };

        if piece.is_empty() {
            return String::new();
        }

        if let Some(sep) = self.pending_sep.take() {
            let bridge = self.compute_bridge(sep, piece);
            if !bridge.is_empty() {
                self.accumulated.push_str(&bridge);
                (self.emit)(&bridge);
            }
        }

        self.accumulated.push_str(piece);
        (self.emit)(piece);
        piece.to_string()
    }

    /// 推送续译轮次（同一块未完）的流式增量：不吃开头换行，因为续译可能正当新段落开头。
    fn push_continuation_delta(&mut self, delta: &str) {
        if delta.is_empty() {
            return;
        }
        self.accumulated.push_str(delta);
        (self.emit)(delta);
    }

    fn compute_bridge(&self, sep: JoinSep, next_piece: &str) -> String {
        if self.accumulated.is_empty() {
            return String::new();
        }
        let trailing_newlines = self
            .accumulated
            .chars()
            .rev()
            .take_while(|&c| c == '\n')
            .count();
        match sep {
            JoinSep::Paragraph => "\n".repeat(2usize.saturating_sub(trailing_newlines)),
            JoinSep::Line => "\n".repeat(1usize.saturating_sub(trailing_newlines)),
            JoinSep::Space => {
                let ends_ws = self
                    .accumulated
                    .chars()
                    .last()
                    .is_some_and(char::is_whitespace);
                let starts_ws = next_piece
                    .chars()
                    .next()
                    .is_some_and(char::is_whitespace);
                if !ends_ws && !starts_ws && !starts_with_closing_punct(next_piece) {
                    " ".to_string()
                } else {
                    String::new()
                }
            }
            JoinSep::None => String::new(),
        }
    }

    fn finish(self) -> String {
        self.accumulated
    }
}

/// 续译接缝去重器：当模型续译开头复读了上一轮结尾的一小段（>= 4 个 CJK 字符或 >= 8 个其它字符）
/// 时流式剥除重复部分，其余情况首片即透传、零额外延迟。
struct SeamDeduplicator {
    tail: Vec<char>,
    /// `tail` 在 `prev_text` 中截取前紧邻的字符（用于区分 `tail[0]` 是行首还是被截断的行中）。
    char_before_tail: Option<char>,
    buf: Vec<char>,
    resolved: bool,
}

impl SeamDeduplicator {
    fn new(prev_text: &str) -> Self {
        let chars: Vec<char> = prev_text.chars().collect();
        let start = chars.len().saturating_sub(SEAM_DEDUP_WINDOW);
        let char_before_tail = if start > 0 { Some(chars[start - 1]) } else { None };
        let tail = chars[start..].to_vec();
        let resolved = tail.is_empty();
        Self {
            tail,
            char_before_tail,
            buf: Vec::new(),
            resolved,
        }
    }

    fn meets_threshold(slice: &[char]) -> bool {
        let cjk_count = slice
            .iter()
            .filter(|&&c| is_han(c) || is_kana_or_hangul(c))
            .count();
        cjk_count >= SEAM_MIN_CJK_CHARS || slice.len() >= SEAM_MIN_NON_CJK_CHARS
    }

    fn probe_start(&self) -> usize {
        if self.tail.last().is_some_and(|c| c.is_whitespace()) {
            return 0;
        }
        // 只在单个前导空白后面紧跟非空白字符时才跳过它探测复读；
        // 避免把合法新段落 `\n\n标题` 误剥成 `\n标题` 进而和结尾 `\n标题` 撞上。
        match self.buf.as_slice() {
            ['\r', '\n', c, ..] if !c.is_whitespace() => 2,
            ['\r', '\n'] => 2,
            ['\r'] => 1,
            [' ' | '\n', c, ..] if !c.is_whitespace() => 1,
            [' ' | '\n'] => 1,
            _ => 0,
        }
    }

    fn skipped_newline(&self, start: usize) -> bool {
        start > 0 && matches!(self.buf.first(), Some('\n' | '\r'))
    }

    /// 如果续译开头跳过了单个 `\n`（或 `\r\n`），但命中的后缀恰好占满上一轮的整条末行
    /// （如 `"第一章 概述"` 后接新行 `"\n第一章 概述与背景"`），则它是合法新行共享前缀而非行中复读，绝不吞掉 `\n`。
    fn suffix_allowed(&self, suffix_start: usize, skipped_nl: bool) -> bool {
        if !skipped_nl {
            return true;
        }
        let starts_at_line_start = if suffix_start == 0 {
            self.char_before_tail.is_none() || self.char_before_tail == Some('\n')
        } else {
            self.tail[suffix_start - 1] == '\n'
        };
        !starts_at_line_start
    }

    fn could_extend(&self) -> bool {
        let start = self.probe_start();
        let skipped_nl = self.skipped_newline(start);
        let probe = &self.buf[start..];
        if probe.is_empty() {
            // 只收到单个前导空格或换行，多等一片看后面是不是复读
            return true;
        }
        for i in 0..self.tail.len() {
            if !self.suffix_allowed(i, skipped_nl) {
                continue;
            }
            let suffix = &self.tail[i..];
            if probe.len() < suffix.len() && suffix.starts_with(probe) {
                return true;
            }
        }
        false
    }

    fn resolve_buffer(&mut self) -> String {
        self.resolved = true;
        let start = self.probe_start();
        let skipped_nl = self.skipped_newline(start);
        let probe = &self.buf[start..];
        let mut best_len = 0usize;
        for i in 0..self.tail.len() {
            if !self.suffix_allowed(i, skipped_nl) {
                continue;
            }
            let suffix = &self.tail[i..];
            if suffix.len() > best_len
                && Self::meets_threshold(suffix)
                && probe.starts_with(suffix)
            {
                best_len = suffix.len();
            }
        }
        let emitted: String = if best_len > 0 {
            probe[best_len..].iter().collect()
        } else {
            self.buf.iter().collect()
        };
        self.buf.clear();
        emitted
    }

    fn push<F: FnMut(&str)>(&mut self, delta: &str, mut on_clean: F) {
        if delta.is_empty() {
            return;
        }
        if self.resolved {
            on_clean(delta);
            return;
        }
        self.buf.extend(delta.chars());
        let probe_len = self.buf.len().saturating_sub(self.probe_start());
        if probe_len >= self.tail.len() || !self.could_extend() {
            let clean = self.resolve_buffer();
            if !clean.is_empty() {
                on_clean(&clean);
            }
        }
    }

    fn finish<F: FnMut(&str)>(&mut self, mut on_clean: F) {
        if !self.resolved {
            let clean = self.resolve_buffer();
            if !clean.is_empty() {
                on_clean(&clean);
            }
        }
    }
}

/// 检测异常模型陷入死复读循环（结尾连续重复同一短周期 >= 6 次且总长 >= 80 字）。
fn is_degenerate_repetition(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let tail = if chars.len() > 360 {
        &chars[chars.len() - 360..]
    } else {
        &chars[..]
    };
    let n = tail.len();
    if n < 80 {
        return false;
    }
    for period in 1..=60 {
        let need = (period * 6).max(80);
        if n < need {
            continue;
        }
        let mut matched = 0usize;
        while matched + period < n && tail[n - 1 - matched] == tail[n - 1 - matched - period] {
            matched += 1;
            if matched + period >= need {
                return true;
            }
        }
    }
    false
}

// ───────────────────────── 主执行流程 ─────────────────────────

struct TranslateConfig {
    single_shot_limit: usize,
    chunk_target: usize,
    max_continuations: usize,
}

impl Default for TranslateConfig {
    fn default() -> Self {
        Self {
            single_shot_limit: SINGLE_SHOT_EST_LIMIT,
            chunk_target: CHUNK_TARGET_EST_TOKENS,
            max_continuations: MAX_CONTINUATIONS_PER_CHUNK,
        }
    }
}

/// 面向 provider 的核心执行函数（不依赖 Tauri 窗口，单测可直接对着本地 mock HTTP 跑全链路）。
async fn translate_text_with_provider<F>(
    client: &reqwest::Client,
    provider: &Provider,
    api_key: Option<&str>,
    source: &str,
    target: &Lang,
    languages: Languages,
    reasoning: Option<&serde_json::Value>,
    config: TranslateConfig,
    on_delta: F,
    cancel: Option<CancelCheck<'_>>,
) -> Result<LongTextResult, String>
where
    F: FnMut(&str) + Send,
{
    let is_stopped = || cancel.is_some_and(|stopped| stopped());
    if is_stopped() {
        return Ok(LongTextResult {
            text: String::new(),
            truncated: false,
            incomplete: incomplete_reason(None, false, true),
            model: provider.model.clone(),
            languages,
        });
    }

    let system = system_prompt(target);
    let chunks = split_for_translation(
        source,
        target,
        config.single_shot_limit,
        config.chunk_target,
    );

    let mut joiner = StreamJoiner::new(on_delta);
    let mut prev_source: Option<String> = None;
    let mut prev_translation: Option<String> = None;
    let mut prev_reasoning: Option<String> = None;

    for (idx, chunk) in chunks.iter().enumerate() {
        if is_stopped() {
            return Ok(LongTextResult {
                text: joiner.finish(),
                truncated: false,
                incomplete: incomplete_reason(None, false, true),
                model: provider.model.clone(),
                languages,
            });
        }

        let context = match (&prev_source, &prev_translation) {
            (Some(ps), Some(pt)) if idx > 0 => Some((ps.as_str(), pt.as_str())),
            _ => None,
        };
        let messages = build_chunk_messages(
            &system,
            &chunk.text,
            context,
            if idx > 0 { prev_reasoning.clone() } else { None },
        );
        let temperature =
            provider_registry::supports_custom_temperature(&provider.id, &provider.model)
                .then_some(0.3);
        let preserve_reasoning =
            provider_registry::preserves_reasoning_on_continuation(&provider.id, &provider.model);
        let body = openai_compat::build_body_messages(
            &provider.model,
            &messages,
            temperature,
            reasoning,
            LONG_MAX_TOKENS,
        );

        let mut chunk_translation = String::new();
        let outcome = openai_compat::stream_chat_adaptive(
            client,
            provider,
            api_key,
            &body,
            reasoning,
            &mut |delta: &str| {
                let emitted = joiner.push_chunk_delta(delta);
                chunk_translation.push_str(&emitted);
            },
            cancel,
        )
        .await
        .map_err(|err| err.message())?;

        let mut finish_reason = outcome.finish_reason;
        let mut done = outcome.done;
        let mut cancelled = outcome.cancelled;
        let mut last_reasoning = preserve_reasoning
            .then_some(outcome.reasoning_text)
            .filter(|s| !s.is_empty());

        // 第 2 层兜底：单块若仍撞到 length，自动多轮续译直到正常收尾或触及保护上限
        let mut round = 0usize;
        while finish_reason.as_deref() == Some("length")
            && !cancelled
            && round < config.max_continuations
        {
            if is_stopped() {
                cancelled = true;
                break;
            }
            round += 1;

            let cont_messages = build_continuation_messages(
                &system,
                &chunk.text,
                &chunk_translation,
                last_reasoning.clone(),
            );
            let cont_body = openai_compat::build_body_messages(
                &provider.model,
                &cont_messages,
                temperature,
                reasoning,
                LONG_MAX_TOKENS,
            );

            let mut dedup = SeamDeduplicator::new(&chunk_translation);
            let mut added = String::new();

            let cont_res = openai_compat::stream_chat_adaptive_allow_empty(
                client,
                provider,
                api_key,
                &cont_body,
                reasoning,
                &mut |delta: &str| {
                    dedup.push(delta, |clean| {
                        added.push_str(clean);
                        chunk_translation.push_str(clean);
                        joiner.push_continuation_delta(clean);
                    });
                },
                cancel,
            )
            .await;

            match cont_res {
                Ok(cont_outcome) => {
                    dedup.finish(|clean| {
                        added.push_str(clean);
                        chunk_translation.push_str(clean);
                        joiner.push_continuation_delta(clean);
                    });
                    cancelled = cont_outcome.cancelled;
                    finish_reason = cont_outcome.finish_reason;
                    done = cont_outcome.done;
                    if preserve_reasoning && !cont_outcome.reasoning_text.is_empty() {
                        last_reasoning = Some(cont_outcome.reasoning_text);
                    }

                    if cancelled {
                        break;
                    }
                    // 去重后没有新内容：
                    // - 只有模型明确报 finish_reason == "stop"，才说明上一轮正好在结尾触顶、已完整；
                    // - 未收到 [DONE] 或 content_filter 等异常结束，留给下方 incomplete_reason 如实上报；
                    // - 仅收到 [DONE] 却无 stop（空回复/仅复读且未确认结束），保留 length 如实标 truncated，绝不假装成功。
                    if added.trim().is_empty() {
                        if finish_reason.is_none() && done {
                            finish_reason = Some("length".to_string());
                        }
                        break;
                    }
                    // 退化死复读保护：避免异常模型刷满多轮上限
                    if finish_reason.as_deref() == Some("length")
                        && is_degenerate_repetition(&chunk_translation)
                    {
                        break;
                    }
                }
                Err(err) => {
                    // 续译中途断流前已缓冲在接缝窗口里的非重复字也吐出去，不丢已收到的部分
                    dedup.finish(|clean| {
                        chunk_translation.push_str(clean);
                        joiner.push_continuation_delta(clean);
                    });
                    return Err(err.message());
                }
            }
        }

        if let Some(reason) = incomplete_reason(finish_reason.as_deref(), done, cancelled) {
            return Ok(LongTextResult {
                text: joiner.finish(),
                truncated: false,
                incomplete: Some(reason),
                model: provider.model.clone(),
                languages,
            });
        }

        if finish_reason.as_deref() == Some("length") {
            // 这一块续译上限用完仍未写完：不跳过缺失的中间部分继续翻下一块，如实告知截断
            return Ok(LongTextResult {
                text: joiner.finish(),
                truncated: true,
                incomplete: None,
                model: provider.model.clone(),
                languages,
            });
        }

        prev_source = Some(chunk.text.clone());
        prev_translation = Some(chunk_translation);
        prev_reasoning = last_reasoning;
        if idx + 1 < chunks.len() {
            joiner.prepare_next(&chunk.sep_after, target);
        }
    }

    Ok(LongTextResult {
        text: joiner.finish(),
        truncated: false,
        incomplete: None,
        model: provider.model.clone(),
        languages,
    })
}

/// 整篇翻译。增量通过 `sense://longtext-delta` 推给右栏。
#[tauri::command]
pub async fn translate_text(
    app: AppHandle,
    text: String,
    request_id: String,
) -> Result<LongTextResult, String> {
    let source = text.trim().to_string();
    if source.is_empty() {
        return Err("还没有内容".to_string());
    }

    // 编号要在读钥匙串之前领：用户在等钥匙串时点的「停止」，也得算到这一条头上
    let id = begin();
    let stopped = move || is_cancelled(id);

    // 目标语言 = 偏好 + 原文语言。在读钥匙串、发请求之前就告诉前端：
    // 不管后面成功还是失败，两栏的标题都标得出"日语 → 中文"
    let plan = lang::plan_typed(&source, load_pref(&app));
    let languages = Languages::of(&plan);
    let _ = app.emit(
        "sense://longtext-lang",
        LongTextLang {
            request_id: request_id.clone(),
            languages: languages.clone(),
        },
    );

    let provider = provider_registry::active(&app)?;
    let key = secrets::key_for_app(&app, &provider).map_err(|err| err.message())?;
    let reasoning = provider_registry::reasoning_fields_for(&provider.id, &provider.model);

    let emitter = app.clone();
    let rid = request_id.clone();
    translate_text_with_provider(
        crate::client_for(&provider.base_url),
        &provider,
        key.as_deref(),
        &source,
        plan.target,
        languages,
        reasoning.as_ref(),
        TranslateConfig::default(),
        move |delta: &str| {
            let _ = emitter.emit(
                "sense://longtext-delta",
                LongTextDelta {
                    request_id: rid.clone(),
                    text: delta.to_string(),
                },
            );
        },
        Some(&stopped),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn every_abnormal_ending_is_reported() {
        assert_eq!(incomplete_reason(Some("stop"), true, false), None);
        assert_eq!(incomplete_reason(None, true, false), None, "只有 [DONE] 也算正常结束");
        assert_eq!(incomplete_reason(Some("length"), false, false), None, "length 另有 truncated");
        let filtered = incomplete_reason(Some("content_filter"), true, false).expect("要提示");
        assert!(filtered.contains("内容策略"), "{filtered}");
        let other = incomplete_reason(Some("insufficient_system_resource"), true, false).expect("要提示");
        assert!(other.contains("insufficient_system_resource"), "{other}");
        let eof = incomplete_reason(None, false, false).expect("要提示");
        assert!(eof.contains("结束标记"), "{eof}");
        let stopped = incomplete_reason(Some("stop"), true, true).expect("要提示");
        assert!(stopped.contains("停止"), "{stopped}");
    }

    #[test]
    fn stop_only_cancels_requests_already_started() {
        let first = begin();
        cancel_translate();
        let second = begin();
        assert!(is_cancelled(first), "点停止之前开始的那条要停");
        assert!(!is_cancelled(second), "之后开始的新翻译不受影响");
    }

    fn target_of(source: &str, pref: &str) -> &'static str {
        lang::plan_typed(source, pref).target.code
    }

    #[test]
    fn default_direction_is_unchanged() {
        // 改动前就是这样判的：中文 → 英文，其它 → 中文；中英混排偏英文时仍译成中文
        assert_eq!(target_of("这是一段中文", lang::AUTO), "en");
        assert_eq!(target_of("this is english", lang::AUTO), "zh");
        assert_eq!(target_of("Rust 的所有权模型 the ownership model in Rust", lang::AUTO), "zh");
    }

    #[test]
    fn target_follows_the_preference_and_falls_back_when_source_is_already_that_language() {
        assert_eq!(target_of("今日は天気がいいですね", lang::AUTO), "zh", "日语默认译成中文（以前会因为带汉字译成英文）");
        assert_eq!(target_of("这是一段中文", "ja"), "ja");
        assert_eq!(target_of("This is an English sentence about the weather.", "fr"), "fr");
        assert_eq!(target_of("这是一段中文", "zh"), "en", "选的就是原文语言：退回默认");
        assert_eq!(target_of("This is an English sentence about the weather.", "en"), "zh");
    }

    /// 改动前 `translate_text` 里的提示词（目标写成 {T}）。默认方向的提示词一个字节都不能变：
    /// 它在真实模型上核对过，mock 也靠头一句认请求。
    const PROMPT_BEFORE: &str = "你是翻译引擎。把 user 给的整篇文本翻译成{T}。\n要求：\n1. 先通读全文再动笔，术语、人名、指代前后保持一致；\n2. 保留原有分段与换行；\n3. 代码、命令、路径、URL、版本号、数字原样保留；\n4. 只输出译文，不要解释、不要加引号或 Markdown 代码块。";

    #[test]
    fn prompt_is_byte_identical_for_the_default_directions() {
        for code in ["zh", "en"] {
            let target = lang::lang_by_code(code).expect("表里有");
            assert_eq!(system_prompt(target), PROMPT_BEFORE.replace("{T}", target.name), "{code}");
        }
    }

    #[test]
    fn prompt_names_the_chosen_language() {
        for target in lang::LANGS {
            let prompt = system_prompt(target);
            assert!(prompt.starts_with(&format!("你是翻译引擎。把 user 给的整篇文本翻译成{}。", target.name)), "{prompt}");
            // 其余几条要求不随语言变
            assert!(prompt.ends_with("4. 只输出译文，不要解释、不要加引号或 Markdown 代码块。"), "{}", target.code);
        }
        assert!(system_prompt(lang::lang_by_code("ja").unwrap()).contains("翻译成日语。"));
        assert!(system_prompt(lang::lang_by_code("zh-Hant").unwrap()).contains("翻译成繁体中文。"));
    }

    #[test]
    fn result_carries_both_languages_at_the_top_level() {
        let plan = lang::plan("こんにちは", "en");
        let value = serde_json::to_value(LongTextResult {
            text: "Hello".into(),
            truncated: false,
            incomplete: None,
            model: "deepseek-chat".into(),
            languages: Languages::of(&plan),
        })
        .expect("序列化");
        assert_eq!(value["text"], "Hello");
        assert_eq!(value["model"], "deepseek-chat");
        assert_eq!(value["source"]["code"], "ja");
        assert_eq!(value["source_confident"], true);
        assert_eq!(value["target"]["code"], "en");

        let event = serde_json::to_value(LongTextLang { request_id: "r1".into(), languages: Languages::of(&plan) })
            .expect("序列化");
        assert_eq!(event["request_id"], "r1");
        assert_eq!(event["target"]["code"], "en");
    }

    fn reconstruct(chunks: &[Chunk]) -> String {
        chunks
            .iter()
            .map(|c| format!("{}{}", c.text, c.sep_after))
            .collect()
    }

    #[test]
    fn short_and_medium_texts_stay_single_shot() {
        let zh = lang::lang_by_code("zh").unwrap();
        let en = lang::lang_by_code("en").unwrap();
        let english_article = "This is a sample paragraph with normal English words. ".repeat(120); // ~6480 chars
        let chunks = split_for_translation(&english_article, zh, SINGLE_SHOT_EST_LIMIT, CHUNK_TARGET_EST_TOKENS);
        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].text, english_article);
        assert!(chunks[0].sep_after.is_empty());

        let chinese_article = "这是一段正常的中文文章内容，用来测试单次发送阈值。".repeat(60); // ~1440 chars
        let zh_chunks = split_for_translation(&chinese_article, en, SINGLE_SHOT_EST_LIMIT, CHUNK_TARGET_EST_TOKENS);
        assert_eq!(zh_chunks.len(), 1);
        assert_eq!(zh_chunks[0].text, chinese_article);
    }

    #[test]
    fn long_multi_paragraph_text_splits_cleanly_at_paragraphs_and_roundtrips() {
        let en = lang::lang_by_code("en").unwrap();
        let paragraphs: Vec<String> = (1..=12)
            .map(|i| format!("第{i}段：{}", "关于系统架构与长期维护的详细说明文字。".repeat(25)))
            .collect();
        let source = paragraphs.join("\n\n");
        let chunks = split_for_translation(&source, en, SINGLE_SHOT_EST_LIMIT, CHUNK_TARGET_EST_TOKENS);
        assert!(chunks.len() >= 3, "6000+ 汉字译英文应自动拆成多块，实际 {} 块", chunks.len());
        assert_eq!(reconstruct(&chunks), source, "切分必须逐字节无损还原");
        assert!(chunks.last().unwrap().sep_after.is_empty());
        for chunk in &chunks[..chunks.len() - 1] {
            assert_eq!(chunk.sep_after, "\n\n", "应在空行段落边界切分");
            assert!(
                estimate_output_tokens(&chunk.text, en) <= SINGLE_SHOT_EST_LIMIT,
                "每块估算输出必须在安全上限内"
            );
        }
    }

    #[test]
    fn crlf_and_markdown_fenced_code_blocks_are_preserved_losslessly() {
        let zh = lang::lang_by_code("zh").unwrap();
        let source = "Intro paragraph.\r\n\r\n```rust\r\nfn a() {}\r\n\r\nfn b() {}\r\n```\r\n\r\nMiddle paragraph.\r\n\r\nOutro paragraph.";
        let chunks = split_for_translation(source, zh, 10, 22);
        assert_eq!(reconstruct(&chunks), source, "CRLF 与代码块必须无损还原");
        // 确认代码块没被其中的空行拆成两半
        let code_chunk = chunks.iter().find(|c| c.text.contains("```rust")).expect("含代码块");
        assert!(code_chunk.text.contains("fn b() {}"), "围栏代码块内的空行不应成为切分点");

        // 极端情形：围栏代码块本身超出 chunk_target，降级到按行切分且内部含连续空行，仍必须逐字节无损还原
        for tight_target in [4, 5, 6, 8, 12] {
            let tight_chunks = split_for_translation(source, zh, 1, tight_target);
            assert_eq!(
                reconstruct(&tight_chunks),
                source,
                "tight_target={tight_target} 下含空行的超长代码块也必须逐字节无损还原"
            );
            assert!(tight_chunks.iter().all(|c| !c.text.is_empty()));
        }
    }

    #[test]
    fn giant_single_paragraph_without_newlines_or_punctuation_splits_safely_on_utf8() {
        let en = lang::lang_by_code("en").unwrap();
        let cjk_wall = "中文字😀".repeat(1200);
        let chunks = split_for_translation(&cjk_wall, en, SINGLE_SHOT_EST_LIMIT, CHUNK_TARGET_EST_TOKENS);
        assert!(chunks.len() >= 3, "无标点无换行的超长串也必须能切开");
        assert_eq!(reconstruct(&chunks), cjk_wall);
        assert!(chunks.iter().all(|c| !c.text.is_empty()));
    }

    #[test]
    fn sentence_splitter_keeps_decimals_versions_and_abbreviations_intact() {
        let zh = lang::lang_by_code("zh").unwrap();
        let source = "Dr. Smith released v0.1.10 with pi equal to 3.14 today. Next sentence explains the details clearly! Final sentence wraps up cleanly.";
        let chunks = split_for_translation(source, zh, 15, 25);
        assert_eq!(reconstruct(&chunks), source);
        assert!(
            chunks.iter().any(|c| c.text.contains("Dr. Smith") && c.text.contains("3.14")),
            "不应在 Dr. 或 3.14 处硬断：{chunks:?}"
        );
    }

    #[test]
    fn tiny_trailing_chunk_is_merged_when_within_single_shot_limit() {
        let zh = lang::lang_by_code("zh").unwrap();
        // 3 段：每段约 86 token，总计约 177 > single_shot_limit(140) 会先拆成 3 块；
        // 最后一段约 4 token < chunk_target/4(25)，且与第 2 块合并后约 91 <= 140，应并入第 2 块成 2 块
        let p1 = "Word ".repeat(50);
        let p2 = "Word ".repeat(50);
        let p3 = "Short tail.";
        let source = format!("{p1}\n\n{p2}\n\n{p3}");
        let chunks = split_for_translation(&source, zh, 140, 100);
        assert_eq!(reconstruct(&chunks), source);
        assert_eq!(chunks.len(), 2, "极短尾段应并入前一块：{chunks:?}");
        assert!(chunks[1].text.contains("Short tail."));
    }

    #[test]
    fn aligned_context_matches_paragraph_counts_and_bounds_size() {
        let prev_src = "P1.\n\nP2.\n\nP3 with Dr. Chen.";
        let prev_dst = "第一段。\n\n第二段。\n\n第三段提到陈博士。";
        let (s, d) = aligned_context_pair(prev_src, prev_dst).expect("应有上下文");
        assert!(s.contains("P3 with Dr. Chen."));
        assert!(d.contains("第三段提到陈博士。"));

        // 超长 10 段只取末尾对齐的几段
        let big_src: String = (1..=10)
            .map(|i| format!("Paragraph {i}: {}", "alpha ".repeat(80)))
            .collect::<Vec<_>>()
            .join("\n\n");
        let big_dst: String = (1..=10)
            .map(|i| format!("第{i}段：{}", "测试内容文字。".repeat(60)))
            .collect::<Vec<_>>()
            .join("\n\n");
        let (s2, d2) = aligned_context_pair(&big_src, &big_dst).expect("应有上下文");
        assert!(s2.contains("Paragraph 10"), "应包含最后一段");
        assert!(d2.contains("第10段"), "译文应包含最后一段");
        assert_eq!(
            non_empty_paragraphs(&s2).len(),
            non_empty_paragraphs(&d2).len(),
            "上下文原文与译文段落数应对齐"
        );
    }

    #[test]
    fn aligned_context_handles_zh_en_4x_ratio_single_newline_and_mismatched_paragraphs_without_skew() {
        // 1) 中→英单 \n 换行（15 行，~1500 汉字 → ~6000 英文字符，4× 字符比）：必须按行 1:1 对齐，不能把中文留 80%、英文截成 25%
        let src_lines: Vec<String> = (1..=15)
            .map(|i| format!("第{i}条：{}", "在大型分布式系统运维与发布流程中严格记录审计日志并确保可回滚。".repeat(3)))
            .collect();
        let dst_lines: Vec<String> = (1..=15)
            .map(|i| format!("Item {i}: {}", "In large-scale distributed operations and release pipelines, strictly record audit logs and guarantee safe rollback paths. ".repeat(3)))
            .collect();
        let (s_zh_en, d_zh_en) = aligned_context_pair(&src_lines.join("\n"), &dst_lines.join("\n"))
            .expect("等行单换行必须按行对齐");
        let s_out = non_empty_lines(&s_zh_en);
        let d_out = non_empty_lines(&d_zh_en);
        assert_eq!(s_out.len(), d_out.len(), "中→英单换行上下文行数必须严格 1:1 对齐");
        assert!(s_out.len() >= 2 && s_out.len() < 15, "应按 token 预算裁到末尾若干行，实际 {}", s_out.len());
        // 首尾行号必须完全对应
        let first_src_id = s_out[0].split('条').next().unwrap().trim_start_matches('第');
        let first_dst_id = d_out[0].split(':').next().unwrap().trim_start_matches("Item ");
        assert_eq!(first_src_id, first_dst_id, "上下文首行必须语义对齐：src={first_src_id}, dst={first_dst_id}");
        assert!(s_out.last().unwrap().starts_with("第15条："));
        assert!(d_out.last().unwrap().starts_with("Item 15: "));

        // 2) 英→中单 \n 换行（20 行，~6800 英文字符 → ~1900 汉字）：同样 1:1 按行对齐
        let en_src: Vec<String> = (1..=20)
            .map(|i| format!("Line {i}: {}", "Reliable engineering teams validate every deployment path with repeatable automated checks and clear rollback steps. ".repeat(3)))
            .collect();
        let zh_dst: Vec<String> = (1..=20)
            .map(|i| format!("第{i}行：{}", "可靠的工程团队用可重复自动化检查和清晰回滚步骤验证每次发布。".repeat(3)))
            .collect();
        let (s_en_zh, d_en_zh) = aligned_context_pair(&en_src.join("\n"), &zh_dst.join("\n"))
            .expect("英→中单换行必须按行对齐");
        assert_eq!(non_empty_lines(&s_en_zh).len(), non_empty_lines(&d_en_zh).len());
        let first_en = non_empty_lines(&s_en_zh)[0].split(':').next().unwrap().trim_start_matches("Line ");
        let first_zh = non_empty_lines(&d_en_zh)[0].split('行').next().unwrap().trim_start_matches('第');
        assert_eq!(first_en, first_zh, "英→中上下文首行必须语义对齐");

        // 3) 单段 550 汉字 → 2350 英文字符（无换行）：必须整块完整传入，绝不能把英文砍成后 68%
        let one_zh = "这是一段没有换行的连续中文说明文字，用于验证单段中译英上下文不会错位。".repeat(16); // ~576 汉字
        let one_en = "This is a continuous English translation paragraph without line breaks used to verify context alignment. ".repeat(23); // ~2392 字符
        let (s_whole, d_whole) = aligned_context_pair(&one_zh, &one_en).expect("中等单段应整块传入");
        assert_eq!(s_whole, one_zh.trim(), "原文应完整保留");
        assert_eq!(d_whole, one_en.trim(), "译文应完整保留，不能被独立截尾砍掉前半段");

        // 4) 段落数不匹配但整块仍在预算内（模型合并了两段）：整块传入保持 100% 对齐
        let mis_src = format!("{}\n\n{}", "中文第一段内容。".repeat(30), "中文第二段内容。".repeat(30));
        let mis_dst = "Merged English translation covering both Chinese paragraphs completely. ".repeat(25);
        let (s_mis, d_mis) = aligned_context_pair(&mis_src, &mis_dst).expect("整块预算内应整块传入");
        assert_eq!(s_mis, mis_src.trim());
        assert_eq!(d_mis, mis_dst.trim());

        // 5) 极端超大且无法对齐的对（超过 CONTEXT_WHOLE_MAX_TOKENS）：宁可返回 None 也不造错位 1-shot
        let huge_src = "超长无换行段落内容测试。".repeat(3000);
        let huge_dst = "Very long single translated paragraph with no line breaks at all. ".repeat(3000);
        assert_eq!(
            aligned_context_pair(&huge_src, &huge_dst),
            None,
            "无法对齐且超预算时应省略上下文而非传错位切片"
        );
    }

    #[test]
    fn complete_fenced_code_block_between_chunk_target_and_single_shot_limit_stays_intact() {
        let zh = lang::lang_by_code("zh").unwrap();
        let fence = format!("```rust\n{}```", "let value = compute_metric(input);\n".repeat(4));
        let outro = "Outro paragraph with enough words to stay in its own chunk after the code block.";
        let source = format!("Intro text before code.\n\n{fence}\n\n{outro}");
        // chunk_target = 35 < fence(~55 tok) <= single_shot_limit = 70：整篇超过 single_shot_limit 会切块，但代码块整体保留在一块中
        let chunks = split_for_translation(&source, zh, 70, 35);
        assert_eq!(reconstruct(&chunks), source);
        assert!(chunks.len() >= 2);
        let code_chunk = chunks.iter().find(|c| c.text.contains("```rust")).expect("应有含代码块的块");
        assert!(
            code_chunk.text.contains(&fence),
            "安全上限内的完整围栏代码块不应被劈开：{code_chunk:?}"
        );

        // 含 4 空格或 Tab 缩进字面 ``` 的围栏代码块（CommonMark 非围栏）：不能被误判成提前闭合
        let nested = "```markdown\nExample:\n    ```\n\n\t```\nMore code line.\n```";
        assert!(is_complete_fenced_block(nested));
        let nested_src = format!("Intro.\n\n{nested}\n\nOutro paragraph with enough words to stay separate.");
        let nested_chunks = split_for_translation(&nested_src, zh, 80, 28);
        assert_eq!(reconstruct(&nested_chunks), nested_src);
        let nested_chunk = nested_chunks.iter().find(|c| c.text.contains("```markdown")).expect("含嵌套代码块");
        assert!(
            nested_chunk.text.contains(nested),
            "4 空格 / Tab 缩进的字面 ``` 不应截断围栏代码块：{nested_chunk:?}"
        );
    }

    #[test]
    fn stream_joiner_normalizes_boundary_newlines_and_matches_deltas_exactly() {
        let zh = lang::lang_by_code("zh").unwrap();
        let en = lang::lang_by_code("en").unwrap();

        let mut emitted = String::new();
        let mut joiner = StreamJoiner::new(|d: &str| emitted.push_str(d));
        joiner.push_chunk_delta("第一段结束。\n");
        joiner.prepare_next("\n\n", zh);
        // 下一块开头模型多吐了两个换行，不应拼出 4 个换行
        joiner.push_chunk_delta("\n\n第二段");
        joiner.push_chunk_delta("继续。");
        let final_text = joiner.finish();
        assert_eq!(final_text, "第一段结束。\n\n第二段继续。");
        assert_eq!(emitted, final_text, "增量拼接必须与终值完全一致");

        // 英文句间切分：自动补 1 个空格；中文句间切分：不补空格
        let mut emitted_en = String::new();
        let mut j_en = StreamJoiner::new(|d: &str| emitted_en.push_str(d));
        j_en.push_chunk_delta("First sentence.");
        j_en.prepare_next(" ", en);
        j_en.push_chunk_delta("Second sentence.");
        assert_eq!(j_en.finish(), "First sentence. Second sentence.");

        let mut emitted_zh = String::new();
        let mut j_zh = StreamJoiner::new(|d: &str| emitted_zh.push_str(d));
        j_zh.push_chunk_delta("第一句。");
        j_zh.prepare_next(" ", zh);
        j_zh.push_chunk_delta("第二句。");
        assert_eq!(j_zh.finish(), "第一句。第二句。");
    }

    #[test]
    fn stream_joiner_does_not_emit_dangling_separator_if_next_chunk_never_produces_text() {
        let zh = lang::lang_by_code("zh").unwrap();
        let mut emitted = String::new();
        let mut joiner = StreamJoiner::new(|d: &str| emitted.push_str(d));
        joiner.push_chunk_delta("第一段。");
        joiner.prepare_next("\n\n", zh);
        joiner.push_chunk_delta("\n\n"); // 只有换行还没到正文就断了
        let final_text = joiner.finish();
        assert_eq!(final_text, "第一段。");
        assert_eq!(emitted, "第一段。");
    }

    #[test]
    fn seam_deduplicator_strips_cjk_and_ascii_overlaps_even_char_by_char() {
        // CJK 逐字流式 + 精确复读
        let mut dedup = SeamDeduplicator::new("因此我们必须重新评估这个");
        let mut out = String::new();
        for ch in "重新评估这个方案的可行性。".chars() {
            let s = ch.to_string();
            dedup.push(&s, |clean| out.push_str(clean));
        }
        dedup.finish(|clean| out.push_str(clean));
        assert_eq!(out, "方案的可行性。");

        // 带前导换行的复读
        let mut dedup_nl = SeamDeduplicator::new("因此我们必须重新评估这个");
        let mut out_nl = String::new();
        dedup_nl.push("\n", |c| out_nl.push_str(c));
        dedup_nl.push("重新评估这个方案。", |c| out_nl.push_str(c));
        dedup_nl.finish(|c| out_nl.push_str(c));
        assert_eq!(out_nl, "方案。");

        // 真正的新段落（\n\n 开头）不能误吞换行
        let mut dedup_para = SeamDeduplicator::new("第一段结束。");
        let mut out_para = String::new();
        dedup_para.push("\n\n第二段开始。", |c| out_para.push_str(c));
        dedup_para.finish(|c| out_para.push_str(c));
        assert_eq!(out_para, "\n\n第二段开始。");

        // ASCII 复读（>= 8 字符）
        let mut dedup_en = SeamDeduplicator::new("we must re-evaluate this");
        let mut out_en = String::new();
        for part in ["re-eval", "uate this", " proposal soon."] {
            dedup_en.push(part, |c| out_en.push_str(c));
        }
        dedup_en.finish(|c| out_en.push_str(c));
        assert_eq!(out_en, " proposal soon.");

        // 非复读撞头（"重新"在尾串前部而非后缀）不得误删
        let mut dedup_no = SeamDeduplicator::new("因此我们必须重新评估这个");
        let mut out_no = String::new();
        for part in ["重新", "开始新的计划。"] {
            dedup_no.push(part, |c| out_no.push_str(c));
        }
        dedup_no.finish(|c| out_no.push_str(c));
        assert_eq!(out_no, "重新开始新的计划。");

        // 合法短词（< 4 CJK）不得误删
        let mut dedup_short = SeamDeduplicator::new("哈哈");
        let mut out_short = String::new();
        dedup_short.push("哈哈大笑", |c| out_short.push_str(c));
        dedup_short.finish(|c| out_short.push_str(c));
        assert_eq!(out_short, "哈哈大笑");

        // 结尾含 "\n短标题"，续译以合法新段落 "\n\n短标题继续" 开头时，不得把 "\n\n短标题" 吞掉
        let mut dedup_heading = SeamDeduplicator::new("上文结束\n短标题内容");
        let mut out_heading = String::new();
        for ch in "\n\n短标题内容继续展开。".chars() {
            let s = ch.to_string();
            dedup_heading.push(&s, |c| out_heading.push_str(c));
        }
        dedup_heading.finish(|c| out_heading.push_str(c));
        assert_eq!(out_heading, "\n\n短标题内容继续展开。");

        // 1) 长英文句从头重说（> 100 字符）：320 字符窗口能完整剥除复读
        let interrupted_sentence = "When the distributed translation pipeline splits a long document across multiple sequential requests, it carefully preserves";
        let prev_en = format!("Earlier paragraph completed cleanly. {interrupted_sentence}");
        let mut dedup_long = SeamDeduplicator::new(&prev_en);
        let mut out_long = String::new();
        let cont = format!("{interrupted_sentence} terminology and register across chunk boundaries.");
        for chunk in cont.as_bytes().chunks(13) {
            dedup_long.push(std::str::from_utf8(chunk).unwrap(), |c| out_long.push_str(c));
        }
        dedup_long.finish(|c| out_long.push_str(c));
        assert_eq!(out_long, " terminology and register across chunk boundaries.");

        // 2) 新行共享上一整行的标题/前缀（"第一章 概述" + "\n第一章 概述与背景"）：不能吞掉 \n 把两行焊在一起
        for prev_line in ["第一章 概述", "前言介绍。\n第一章 概述"] {
            let mut dedup_line = SeamDeduplicator::new(prev_line);
            let mut out_line = String::new();
            for ch in "\n第一章 概述与背景".chars() {
                let s = ch.to_string();
                dedup_line.push(&s, |c| out_line.push_str(c));
            }
            dedup_line.finish(|c| out_line.push_str(c));
            assert_eq!(out_line, "\n第一章 概述与背景", "整行标题后接新行不得误吞换行：{prev_line:?}");
        }

        // 3) 4 字符西文/带弯引号词（"it’s"、"café"、"прив"）不属于 CJK，不得按 4 字符阈值误删
        for (prev_txt, next_txt) in [
            ("She said it’s", "it’s fine now."),
            ("Un petit café", "café au lait."),
            ("Сказал прив", "привет всем."),
        ] {
            let mut dedup_non_cjk = SeamDeduplicator::new(prev_txt);
            let mut out_non_cjk = String::new();
            dedup_non_cjk.push(next_txt, |c| out_non_cjk.push_str(c));
            dedup_non_cjk.finish(|c| out_non_cjk.push_str(c));
            assert_eq!(out_non_cjk, next_txt, "非 CJK 4 字符不应触发去重：{prev_txt:?}");
        }
    }

    #[test]
    fn split_for_translation_handles_untrimmed_trailing_newlines_without_panicking() {
        let zh = lang::lang_by_code("zh").unwrap();
        for sample in [
            "Line 1.\nLine 2.\n",
            "Para 1.\n\nPara 2.\n\n\n",
            "Para 1.\r\n\r\nPara 2.\r\n\r\n",
            "\n\nLeading and trailing.\n\nSecond.\n\n",
        ] {
            let chunks = split_for_translation(sample, zh, 2, 3);
            assert_eq!(reconstruct(&chunks), sample, "未 trim 输入也必须逐字节无损还原：{sample:?}");
            assert!(chunks.last().unwrap().sep_after.is_empty());
        }
    }

    #[test]
    fn degenerate_repetition_detects_runaway_loops_without_false_positives() {
        assert!(is_degenerate_repetition(&"重复片段。".repeat(25)));
        assert!(is_degenerate_repetition(&"a".repeat(100)));
        assert!(!is_degenerate_repetition("This is normal English prose with varied sentences and ideas. ".repeat(5).as_str()));
        assert!(!is_degenerate_repetition("----------------------------------------"));
    }

    // ─── 本地假 OpenAI SSE 服务器，端到端测试多块翻译 / 自动续译 / 取消 / 报错 ───

    fn read_http_body(stream: &mut std::net::TcpStream) -> serde_json::Value {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let mut header_end = None;
        let mut content_len = 0usize;
        loop {
            let n = stream.read(&mut tmp).unwrap_or(0);
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if header_end.is_none() {
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    header_end = Some(pos + 4);
                    let headers = String::from_utf8_lossy(&buf[..pos]);
                    for line in headers.lines() {
                        if let Some((k, v)) = line.split_once(':') {
                            if k.eq_ignore_ascii_case("content-length") {
                                content_len = v.trim().parse().unwrap_or(0);
                            }
                        }
                    }
                }
            }
            if let Some(he) = header_end {
                if buf.len() >= he + content_len {
                    let body = &buf[he..he + content_len];
                    return serde_json::from_slice(body).expect("合法 JSON 请求体");
                }
            }
        }
        panic!("未能读完 HTTP 请求体");
    }

    struct MockReply {
        chunks: Vec<String>,
        finish_reason: Option<String>,
        send_done: bool,
    }

    fn spawn_sse_server<F>(handler: F) -> (String, Arc<Mutex<Vec<serde_json::Value>>>)
    where
        F: Fn(usize, &serde_json::Value) -> MockReply + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定本地端口");
        let port = listener.local_addr().unwrap().port();
        let recorded = Arc::new(Mutex::new(Vec::new()));
        let rec_clone = Arc::clone(&recorded);
        let handler = Arc::new(handler);

        std::thread::spawn(move || {
            for (idx, incoming) in listener.incoming().enumerate() {
                let Ok(mut stream) = incoming else { break };
                let body = read_http_body(&mut stream);
                rec_clone.lock().unwrap().push(body.clone());
                let reply = handler(idx, &body);
                let mut resp = String::from(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
                );
                for piece in &reply.chunks {
                    let line = serde_json::json!({
                        "choices": [{ "delta": { "content": piece } }]
                    });
                    resp.push_str(&format!("data: {line}\n\n"));
                }
                if let Some(reason) = &reply.finish_reason {
                    let line = serde_json::json!({
                        "choices": [{ "delta": {}, "finish_reason": reason }]
                    });
                    resp.push_str(&format!("data: {line}\n\n"));
                }
                if reply.send_done {
                    resp.push_str("data: [DONE]\n\n");
                }
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        (format!("http://127.0.0.1:{port}/v1"), recorded)
    }

    fn mock_provider(base_url: String) -> Provider {
        Provider {
            id: "ollama".into(),
            label: "mock".into(),
            base_url,
            model: "mock-model".into(),
            requires_key: false,
        }
    }

    #[tokio::test]
    async fn multi_chunk_translation_streams_with_context_and_never_truncates() {
        let (base_url, recorded) = spawn_sse_server(|_idx, body| {
            let msgs = body["messages"].as_array().unwrap();
            let last_user = msgs.last().unwrap()["content"].as_str().unwrap();
            let translated = last_user
                .split("\n\n")
                .map(|p| format!("【译】{p}"))
                .collect::<Vec<_>>()
                .join("\n\n");
            // 故意在块首尾加多余换行，验证 StreamJoiner 规整
            MockReply {
                chunks: vec![format!("\n{translated}\n")],
                finish_reason: Some("stop".into()),
                send_done: true,
            }
        });

        let source = "Para one text here.\n\nPara two text here.\n\nPara three text here.\n\nPara four text here.";
        let plan = lang::plan_typed(source, "zh");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut streamed = String::new();

        let result = translate_text_with_provider(
            &client,
            &mock_provider(base_url),
            None,
            source,
            plan.target,
            Languages::of(&plan),
            None,
            TranslateConfig {
                single_shot_limit: 12,
                chunk_target: 18,
                max_continuations: 3,
            },
            |delta| streamed.push_str(delta),
            None,
        )
        .await
        .expect("应成功");

        assert!(!result.truncated);
        assert!(result.incomplete.is_none());
        assert_eq!(streamed, result.text, "流式推送总和必须等于最终结果");
        assert!(result.text.contains("【译】Para one text here."));
        assert!(result.text.contains("【译】Para four text here."));
        assert!(!result.text.contains("\n\n\n"), "块间不应出现多余空行：{}", result.text);

        let calls = recorded.lock().unwrap();
        assert!(calls.len() >= 2, "长文应自动分块请求，实际 {} 次", calls.len());
        assert_eq!(calls[0]["messages"].as_array().unwrap().len(), 2, "第一块不带前文上下文");
        let second_msgs = calls[1]["messages"].as_array().unwrap();
        assert_eq!(second_msgs.len(), 4, "第二块应携带对齐的 user/assistant 上下文");
        assert_eq!(second_msgs[1]["role"], "user");
        assert_eq!(second_msgs[2]["role"], "assistant");
        assert_eq!(second_msgs[3]["role"], "user");
        assert!(
            second_msgs[2]["content"].as_str().unwrap().contains("【译】"),
            "assistant 上下文应是前一块译文"
        );
    }

    #[tokio::test]
    async fn length_finish_reason_triggers_automatic_continuation_with_seam_dedup() {
        let (base_url, recorded) = spawn_sse_server(|idx, _body| match idx {
            0 => MockReply {
                chunks: vec!["第一段已完成，".into(), "因此我们必须重新评估这个".into()],
                finish_reason: Some("length".into()),
                send_done: true,
            },
            1 => MockReply {
                // 模型续译时故意复读了结尾 6 字，并且再次触顶
                chunks: vec!["重新评估这个".into(), "方案的长期影响，并且".into()],
                finish_reason: Some("length".into()),
                send_done: true,
            },
            _ => MockReply {
                chunks: vec!["确认最终时间表。".into()],
                finish_reason: Some("stop".into()),
                send_done: true,
            },
        });

        let source = "Short source that hits a low-cap model.";
        let plan = lang::plan_typed(source, "zh");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut streamed = String::new();

        let result = translate_text_with_provider(
            &client,
            &mock_provider(base_url),
            None,
            source,
            plan.target,
            Languages::of(&plan),
            None,
            TranslateConfig::default(),
            |delta| streamed.push_str(delta),
            None,
        )
        .await
        .expect("自动续译后应成功");

        assert!(!result.truncated, "续译完成后不应再报截断");
        assert!(result.incomplete.is_none());
        assert_eq!(
            result.text,
            "第一段已完成，因此我们必须重新评估这个方案的长期影响，并且确认最终时间表。"
        );
        assert_eq!(streamed, result.text);

        let calls = recorded.lock().unwrap();
        assert_eq!(calls.len(), 3, "首轮 + 2 轮续译");
        let cont_msgs = calls[1]["messages"].as_array().unwrap();
        assert_eq!(cont_msgs.len(), 4);
        assert_eq!(cont_msgs[2]["role"], "assistant");
        assert_eq!(cont_msgs[2]["content"], "第一段已完成，因此我们必须重新评估这个");
        assert!(cont_msgs[3]["content"].as_str().unwrap().contains("因为输出长度限制中断了"));
    }

    #[tokio::test]
    async fn empty_continuation_after_exact_boundary_length_completes_cleanly() {
        let (base_url, _recorded) = spawn_sse_server(|idx, _body| match idx {
            0 => MockReply {
                chunks: vec!["正好在最后一个句号撞到上限。".into()],
                finish_reason: Some("length".into()),
                send_done: true,
            },
            _ => MockReply {
                chunks: vec![],
                finish_reason: Some("stop".into()),
                send_done: true,
            },
        });

        let source = "Exact boundary sentence.";
        let plan = lang::plan_typed(source, "zh");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut streamed = String::new();

        let result = translate_text_with_provider(
            &client,
            &mock_provider(base_url),
            None,
            source,
            plan.target,
            Languages::of(&plan),
            None,
            TranslateConfig::default(),
            |delta| streamed.push_str(delta),
            None,
        )
        .await
        .expect("续译为空不应误报空内容错误");

        assert!(!result.truncated);
        assert!(result.incomplete.is_none());
        assert_eq!(result.text, "正好在最后一个句号撞到上限。");
        assert_eq!(streamed, result.text);
    }

    #[tokio::test]
    async fn exhausted_continuations_honestly_report_truncated_and_stop_before_next_chunk() {
        let (base_url, recorded) = spawn_sse_server(|idx, _body| MockReply {
            chunks: vec![format!("第{idx}截内容。") ],
            finish_reason: Some("length".into()),
            send_done: true,
        });

        let source = "Para 1 here.\n\nPara 2 here.\n\nPara 3 here.";
        let plan = lang::plan_typed(source, "zh");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut streamed = String::new();

        let result = translate_text_with_provider(
            &client,
            &mock_provider(base_url),
            None,
            source,
            plan.target,
            Languages::of(&plan),
            None,
            TranslateConfig {
                single_shot_limit: 5,
                chunk_target: 8,
                max_continuations: 2,
            },
            |delta| streamed.push_str(delta),
            None,
        )
        .await
        .expect("应返回截断状态而不是吞掉");

        assert!(result.truncated, "续译用尽仍未完必须如实标 truncated");
        assert!(result.incomplete.is_none());
        assert_eq!(streamed, result.text);
        // 第 1 块：首轮 + 2 轮续译 = 3 次请求；绝不能跳过未译完的块去翻第 2 块
        assert_eq!(recorded.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn cancel_after_first_chunk_stops_immediately_without_dangling_newlines() {
        let cancel_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (base_url, recorded) = spawn_sse_server(move |_idx, _body| MockReply {
            chunks: vec!["第一块译文。".into()],
            finish_reason: Some("stop".into()),
            send_done: true,
        });

        let source = "First chunk text.\n\nSecond chunk text.\n\nThird chunk text.";
        let plan = lang::plan_typed(source, "zh");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut streamed = String::new();
        let flag_on_delta = Arc::clone(&cancel_flag);
        let flag_for_check = Arc::clone(&cancel_flag);
        let stopped = move || flag_for_check.load(Ordering::SeqCst);

        let result = translate_text_with_provider(
            &client,
            &mock_provider(base_url),
            None,
            source,
            plan.target,
            Languages::of(&plan),
            None,
            TranslateConfig {
                single_shot_limit: 5,
                chunk_target: 10,
                max_continuations: 2,
            },
            |delta| {
                streamed.push_str(delta);
                // 收到第一块译文后用户点停止
                flag_on_delta.store(true, Ordering::SeqCst);
            },
            Some(&stopped),
        )
        .await
        .expect("取消应返回不完整结果");

        assert!(!result.truncated);
        assert_eq!(result.incomplete.as_deref(), Some("你点了停止"));
        assert_eq!(result.text, "第一块译文。", "不应有悬空空行");
        assert_eq!(streamed, "第一块译文。");
        assert_eq!(recorded.lock().unwrap().len(), 1, "取消后不得继续请求后续块");
    }

    #[tokio::test]
    async fn content_filter_on_second_chunk_stops_and_preserves_first_chunk() {
        let (base_url, recorded) = spawn_sse_server(|idx, _body| match idx {
            0 => MockReply {
                chunks: vec!["第一块译文。".into()],
                finish_reason: Some("stop".into()),
                send_done: true,
            },
            _ => MockReply {
                chunks: vec!["第二块前半".into()],
                finish_reason: Some("content_filter".into()),
                send_done: true,
            },
        });

        let source = "First chunk text.\n\nSecond chunk text.\n\nThird chunk text.";
        let plan = lang::plan_typed(source, "zh");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut streamed = String::new();

        let result = translate_text_with_provider(
            &client,
            &mock_provider(base_url),
            None,
            source,
            plan.target,
            Languages::of(&plan),
            None,
            TranslateConfig {
                single_shot_limit: 5,
                chunk_target: 10,
                max_continuations: 2,
            },
            |delta| streamed.push_str(delta),
            None,
        )
        .await
        .expect("应返回内容策略中止");

        assert!(!result.truncated);
        assert!(result.incomplete.as_deref().unwrap_or("").contains("内容策略"));
        assert_eq!(result.text, "第一块译文。\n\n第二块前半");
        assert_eq!(streamed, result.text);
        assert_eq!(recorded.lock().unwrap().len(), 2, "中止后不再请求第三块");
    }

    #[tokio::test]
    async fn empty_continuation_with_premature_eof_reports_incomplete_and_never_fakes_success() {
        let (base_url, recorded) = spawn_sse_server(|idx, _body| match idx {
            0 => MockReply {
                chunks: vec!["第一块截断前半".into()],
                finish_reason: Some("length".into()),
                send_done: true,
            },
            _ => MockReply {
                chunks: vec![],
                finish_reason: None,
                send_done: false,
            },
        });

        let source = "First chunk text.\n\nSecond chunk text.";
        let plan = lang::plan_typed(source, "zh");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut streamed = String::new();

        let result = translate_text_with_provider(
            &client,
            &mock_provider(base_url),
            None,
            source,
            plan.target,
            Languages::of(&plan),
            None,
            TranslateConfig {
                single_shot_limit: 5,
                chunk_target: 8,
                max_continuations: 3,
            },
            |delta| streamed.push_str(delta),
            None,
        )
        .await
        .expect("空提前断流应返回 incomplete 而非假装完整");

        assert!(!result.truncated);
        assert!(
            result.incomplete.as_deref().unwrap_or("").contains("结束标记"),
            "未收到结束标记必须明说：{:?}",
            result.incomplete
        );
        assert_eq!(result.text, "第一块截断前半");
        assert_eq!(streamed, result.text);
        assert_eq!(recorded.lock().unwrap().len(), 2, "不得吞掉缺失尾巴继续翻下一块");
    }

    #[tokio::test]
    async fn empty_continuation_with_done_but_no_stop_reports_truncated_honestly() {
        let (base_url, recorded) = spawn_sse_server(|idx, _body| match idx {
            0 => MockReply {
                chunks: vec!["第一块截断前半".into()],
                finish_reason: Some("length".into()),
                send_done: true,
            },
            _ => MockReply {
                chunks: vec![],
                finish_reason: None,
                send_done: true,
            },
        });

        let source = "First chunk text.\n\nSecond chunk text.";
        let plan = lang::plan_typed(source, "zh");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let result = translate_text_with_provider(
            &client,
            &mock_provider(base_url),
            None,
            source,
            plan.target,
            Languages::of(&plan),
            None,
            TranslateConfig {
                single_shot_limit: 5,
                chunk_target: 8,
                max_continuations: 3,
            },
            |_| {},
            None,
        )
        .await
        .expect("无 stop 的空续译应如实标 truncated");

        assert!(result.truncated, "没有 finish_reason=stop 确认不能假装译完");
        assert!(result.incomplete.is_none());
        assert_eq!(result.text, "第一块截断前半");
        assert_eq!(recorded.lock().unwrap().len(), 2, "不得跳过缺失尾巴继续翻下一块");
    }

    #[tokio::test]
    async fn degenerate_repetition_aborts_continuation_early_and_reports_truncated() {
        let (base_url, recorded) = spawn_sse_server(|idx, _body| match idx {
            0 => MockReply {
                chunks: vec!["正常开头，然后卡住".into()],
                finish_reason: Some("length".into()),
                send_done: true,
            },
            _ => MockReply {
                chunks: vec!["重复循环。".repeat(25)],
                finish_reason: Some("length".into()),
                send_done: true,
            },
        });

        let source = "Source that triggers model loop.";
        let plan = lang::plan_typed(source, "zh");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let result = translate_text_with_provider(
            &client,
            &mock_provider(base_url),
            None,
            source,
            plan.target,
            Languages::of(&plan),
            None,
            TranslateConfig {
                single_shot_limit: 1000,
                chunk_target: 1000,
                max_continuations: 5,
            },
            |_| {},
            None,
        )
        .await
        .expect("退化复读应提前停止并报截断");

        assert!(result.truncated);
        assert!(result.incomplete.is_none());
        assert_eq!(recorded.lock().unwrap().len(), 2, "首轮 + 1 轮检测到复读立即停，不空耗 5 轮");
    }

    #[tokio::test]
    async fn reasoning_400_fallback_works_across_multi_chunk_and_continuation() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("绑定本地端口");
        let port = listener.local_addr().unwrap().port();
        let recorded = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let rec_clone = Arc::clone(&recorded);

        std::thread::spawn(move || {
            for incoming in listener.incoming().take(5) {
                let Ok(mut stream) = incoming else { break };
                let body = read_http_body(&mut stream);
                let mut calls = rec_clone.lock().unwrap();
                calls.push(body.clone());
                let has_thinking = body.get("thinking").is_some();
                drop(calls);

                if has_thinking {
                    let resp = "HTTP/1.1 400 Bad Request\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{\"error\":{\"message\":\"unknown field: thinking\"}}";
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                    continue;
                }

                let msgs = body["messages"].as_array().unwrap();
                let last_user = msgs.last().unwrap()["content"].as_str().unwrap();
                let (text, reason) = if last_user.contains("因为输出长度限制中断了") {
                    ("完结。", "stop")
                } else if last_user.contains("Para one") {
                    ("第一段前半", "length")
                } else {
                    ("第二段。", "stop")
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
                     data: {}\n\n\
                     data: {}\n\n\
                     data: [DONE]\n\n",
                    serde_json::json!({ "choices": [{ "delta": { "content": text } }] }),
                    serde_json::json!({ "choices": [{ "delta": {}, "finish_reason": reason }] }),
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        let provider = Provider {
            id: "deepseek".into(),
            label: "mock-400".into(),
            base_url: format!("http://127.0.0.1:{port}/v1"),
            model: "mock-no-thinking".into(),
            requires_key: false,
        };
        let reasoning = provider_registry::reasoning_fields("deepseek");
        let source = "Para one text here.\n\nPara two text here.";
        let plan = lang::plan_typed(source, "zh");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut streamed = String::new();

        let result = translate_text_with_provider(
            &client,
            &provider,
            None,
            source,
            plan.target,
            Languages::of(&plan),
            reasoning.as_ref(),
            TranslateConfig {
                single_shot_limit: 5,
                chunk_target: 10,
                max_continuations: 2,
            },
            |d| streamed.push_str(d),
            None,
        )
        .await
        .expect("400 去思考重试后应顺利完成多块与续译");

        assert!(!result.truncated);
        assert!(result.incomplete.is_none());
        assert_eq!(result.text, "第一段前半完结。\n\n第二段。");
        assert_eq!(streamed, result.text);
        let calls = recorded.lock().unwrap();
        // 第 1 次带 thinking 被 400 拒收并记住；后续重发第 1 块、续译、第 2 块均不再带 thinking
        assert_eq!(calls.len(), 4);
        assert!(calls[0].get("thinking").is_some());
        assert!(calls[1..].iter().all(|c| c.get("thinking").is_none()));
    }

    #[tokio::test]
    async fn kimi_k3_omits_temperature_upfront_and_preserves_reasoning_content_on_continuation() {
        use std::io::Write;
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        let recorded = Arc::new(Mutex::new(Vec::<serde_json::Value>::new()));
        let rec_clone = Arc::clone(&recorded);

        std::thread::spawn(move || {
            for incoming in listener.incoming().take(2) {
                let Ok(mut stream) = incoming else { break };
                let body = read_http_body(&mut stream);
                rec_clone.lock().unwrap().push(body.clone());

                let msgs = body["messages"].as_array().unwrap();
                let is_cont = msgs
                    .last()
                    .and_then(|m| m["content"].as_str())
                    .is_some_and(|s| s.contains("因为输出长度限制中断了"));
                let resp = if !is_cont {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
                         data: {}\n\n\
                         data: {}\n\n\
                         data: {}\n\n\
                         data: [DONE]\n\n",
                        serde_json::json!({ "choices": [{ "delta": { "reasoning_content": "step-one-thought" } }] }),
                        serde_json::json!({ "choices": [{ "delta": { "content": "前半段译文" } }] }),
                        serde_json::json!({ "choices": [{ "delta": {}, "finish_reason": "length" }] }),
                    )
                } else {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n\
                         data: {}\n\n\
                         data: {}\n\n\
                         data: [DONE]\n\n",
                        serde_json::json!({ "choices": [{ "delta": { "content": "后半段译文。" } }] }),
                        serde_json::json!({ "choices": [{ "delta": {}, "finish_reason": "stop" }] }),
                    )
                };
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        let provider = Provider {
            id: "kimi".into(),
            label: "Kimi".into(),
            base_url: format!("http://127.0.0.1:{port}/v1"),
            model: "kimi-k3.2-flash".into(),
            requires_key: false,
        };
        let reasoning = provider_registry::reasoning_fields_for(&provider.id, &provider.model);
        let source = "Long English paragraph for Kimi K3 continuation test.";
        let plan = lang::plan_typed(source, "zh");
        let client = reqwest::Client::builder().no_proxy().build().unwrap();

        let result = translate_text_with_provider(
            &client,
            &provider,
            None,
            source,
            plan.target,
            Languages::of(&plan),
            reasoning.as_ref(),
            TranslateConfig {
                single_shot_limit: 500,
                chunk_target: 500,
                max_continuations: 2,
            },
            |_| {},
            None,
        )
        .await
        .expect("Kimi K3 续译应成功");

        assert!(!result.truncated);
        assert_eq!(result.text, "前半段译文后半段译文。");
        let calls = recorded.lock().unwrap();
        assert_eq!(calls.len(), 2);
        // 首请求与续译请求均直接省略 temperature 且保留 reasoning_effort="low"
        assert!(calls[0].get("temperature").is_none());
        assert_eq!(calls[0]["reasoning_effort"], serde_json::json!("low"));
        assert!(calls[1].get("temperature").is_none());
        assert_eq!(calls[1]["reasoning_effort"], serde_json::json!("low"));
        // 续译的 assistant 消息保留上一轮的 reasoning_content
        assert_eq!(
            calls[1]["messages"][2]["reasoning_content"],
            serde_json::json!("step-one-thought")
        );
    }
}
