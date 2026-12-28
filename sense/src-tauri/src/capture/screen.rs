//! 截屏译文质检守卫（方案 A1 独立子模块）：
//! 负责确定性/低歧义拦截——原样照抄、半截/零散漏译、目标语错语、引号与冒号必留字面、纯结构化数值与短标签数值校验、
//! 以及长条件/否定句截断成极短泛化标签；不对自然语言完整译文做脆弱的交易语义硬拦。

use super::en_wrap;
use super::numeric::{
    bare_numeric_reply_wrong_script, has_currency_two_to_one_decimal_truncation,
    is_bare_numeric_or_date_reply, parse_latin_word_integer, parse_pure_numeric_or_date_expr,
};
use super::{is_non_prose_whole_line, is_technical_token, trim_token_punct};
use crate::lang;

/// 两段文字只差空白（OCR 的空格与模型的空格不一定一致）也算一样。
pub(super) fn same_text(a: &str, b: &str) -> bool {
    a.split_whitespace().eq(b.split_whitespace())
}

#[derive(Default)]
pub(super) struct ScriptHistogram {
    pub(super) han: usize,
    pub(super) kana: usize,
    pub(super) hangul: usize,
    pub(super) cyrillic: usize,
    pub(super) arabic: usize,
    pub(super) hebrew: usize,
    pub(super) thai: usize,
    pub(super) devanagari: usize,
    pub(super) greek: usize,
    pub(super) latin: usize,
    pub(super) accented_latin: usize,
}

impl ScriptHistogram {
    pub(super) fn non_latin_foreign(&self) -> usize {
        self.kana + self.hangul + self.cyrillic + self.arabic + self.hebrew + self.thai + self.devanagari + self.greek
    }

    fn non_latin_other_than(&self, target_code: &str) -> usize {
        let own = match target_code {
            "ja" => self.kana,
            "ko" => self.hangul,
            "ru" | "uk" => self.cyrillic,
            "ar" => self.arabic,
            "he" => self.hebrew,
            "th" => self.thai,
            "hi" => self.devanagari,
            "el" => self.greek,
            _ => 0,
        };
        self.non_latin_foreign().saturating_sub(own)
    }

    fn count_for_target(&self, target_code: &str) -> usize {
        match target_code {
            "zh" | "zh-Hant" => self.han,
            "ja" => self.kana,
            "ko" => self.hangul,
            "ru" | "uk" => self.cyrillic,
            "ar" => self.arabic,
            "he" => self.hebrew,
            "th" => self.thai,
            "hi" => self.devanagari,
            "el" => self.greek,
            _ => 0,
        }
    }
}

pub(super) fn script_histogram(text: &str) -> ScriptHistogram {
    let mut h = ScriptHistogram::default();
    for ch in text.chars() {
        // 仅统计字母/汉字，排除阿拉伯-印度数字（٠..٩）、泰文/天城文数字与脚本内标点（避免电话号码 `+٩٧١ ٥٠ ١٢٣ ٤٥٦٧` 误计成正文）
        if !ch.is_alphabetic() {
            continue;
        }
        let u = ch as u32;
        match u {
            0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F => h.han += 1,
            // 仅计真假名字母，排除全角中点 U+30FB（・）等标点
            0x3041..=0x3096 | 0x30A1..=0x30FA | 0x31F0..=0x31FF | 0xFF66..=0xFF9F => h.kana += 1,
            0x1100..=0x11FF | 0xAC00..=0xD7AF => h.hangul += 1,
            0x0400..=0x052F => h.cyrillic += 1,
            0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => h.arabic += 1,
            0x0590..=0x05FF | 0xFB1D..=0xFB4F => h.hebrew += 1,
            0x0E00..=0x0E7F => h.thai += 1,
            0x0900..=0x097F => h.devanagari += 1,
            0x0370..=0x03FF | 0x1F00..=0x1FFF => h.greek += 1,
            // 与 lang.rs 保持一致：计 ASCII 与 Latin Extended 字母
            0x0041..=0x005A | 0x0061..=0x007A => h.latin += 1,
            0x00C0..=0x024F | 0x1E00..=0x1EFF => {
                h.latin += 1;
                h.accented_latin += 1;
            }
            _ => {}
        }
    }
    h
}

const URL_OUTER_WRAPPERS: &[char] = &[
    '<', '>', '(', ')', '[', ']', '"', '\'', '`', ',', ';', '!', '?', '“', '”', '‘', '’', '（', '）', '【', '】',
    '「', '」', '『', '』',
];

fn has_cjk_sentence_punct(s: &str) -> bool {
    s.chars()
        .any(|c| matches!(c, '，' | '。' | '？' | '！' | '；' | '：' | '、'))
}

fn strip_outer_url_wrappers(raw: &str) -> &str {
    let mut tok = raw.trim();
    loop {
        let before = tok.len();
        tok = tok.trim_matches(URL_OUTER_WRAPPERS);
        while let Some(last) = tok.chars().last() {
            if matches!(last, '.' | ':' | '。' | '，' | '！' | '？' | '；' | '、')
                && !tok.ends_with(":/")
                && !tok.ends_with(":\\")
            {
                tok = &tok[..tok.len() - last.len_utf8()];
            } else {
                break;
            }
        }
        if tok.len() == before {
            break;
        }
    }
    tok
}

/// 判断单个无空白 token 是否为完整 URL、文件路径或邮箱（兼容含中文/西里尔等非 ASCII 路径段的 URL 与本地路径）。
/// 严格校验 scheme 位于 token 开头且仅含 RFC 3986 ASCII 字符，并拒绝内部含中日文句读标点的黏连正文串。
fn is_url_or_path_token(raw: &str) -> bool {
    let tok = strip_outer_url_wrappers(raw);
    if tok.is_empty() || tok.chars().any(char::is_whitespace) || has_cjk_sentence_punct(tok) {
        return false;
    }
    let lower = tok.to_ascii_lowercase();
    if let Some((scheme, rest)) = tok.split_once("://") {
        let scheme_ok = !scheme.is_empty()
            && scheme.as_bytes()[0].is_ascii_alphabetic()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
        return scheme_ok && !rest.is_empty();
    }
    if lower.starts_with("mailto:") || lower.starts_with("www.") {
        return tok.len() > 4;
    }
    let has_alnum = tok.chars().any(char::is_alphanumeric);
    if has_alnum
        && (tok.starts_with('/')
            || tok.starts_with("~/")
            || tok.starts_with("./")
            || tok.starts_with("../"))
    {
        return true;
    }
    let bytes = tok.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }
    if let Some((local, host)) = tok.split_once('@') {
        if !local.is_empty()
            && local
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))
            && host.contains('.')
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
            && host.chars().any(|c| c.is_ascii_alphabetic())
        {
            return true;
        }
    }
    false
}

/// 识别含空格的整行本地路径（如 `/Users/shared/Application Support/商品图片归档目录/`、`C:\Program Files\资料\`）。
fn looks_like_spaced_local_path(s: &str) -> bool {
    let inner = strip_outer_url_wrappers(s);
    if inner.is_empty() || has_cjk_sentence_punct(inner) || inner.contains('\n') {
        return false;
    }
    let is_unix = inner.starts_with('/')
        || inner.starts_with("~/")
        || inner.starts_with("./")
        || inner.starts_with("../");
    let b = inner.as_bytes();
    let is_win = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/');
    if !is_unix && !is_win {
        return false;
    }
    let sep = if is_win && inner.contains('\\') { '\\' } else { '/' };
    let segs: Vec<&str> = inner.split(sep).filter(|seg| !seg.is_empty()).collect();
    segs.len() >= 2
        && inner.chars().filter(|&c| c == ' ').count() <= 4
        && segs.iter().all(|seg| seg.split_whitespace().count() <= 4)
}

/// 整行仅为单个 URL / 文件路径 / 邮箱（如 `https://example.org/帮助中心常见问题`、`/Users/shared/商品图片归档目录/`、`/Users/shared/Application Support/商品图片归档目录/`、`https://example.org/настройки`），
/// 应允许模型按提示词原样保留，不得进入正文语种漏译告警。
fn is_whole_line_url_or_path(trimmed: &str) -> bool {
    if trimmed.is_empty() {
        return false;
    }
    if !trimmed.chars().any(char::is_whitespace) {
        return is_url_or_path_token(trimmed);
    }
    looks_like_spaced_local_path(trimmed)
}

fn is_cjk_url_delim(ch: char) -> bool {
    matches!(ch, '（' | '）' | '【' | '】' | '「' | '」' | '『' | '』' | '《' | '》' | '：')
}

/// 剥离正文内嵌的 URL / 文件路径（含单空格目录如 `/Users/shared/Application Support/商品/` 与中文括号包裹如 `（https://...）`）/ 邮箱 token，
/// 同时保留外层中文括号、书名号与冒号，避免译文合法保留含中文/西里尔路径的 URL 或路径时污染脚本统计。
fn strip_urls_and_paths(text: &str) -> String {
    let mut parts: Vec<(&str, bool)> = Vec::new();
    let mut start = 0usize;
    let mut in_delim: Option<bool> = None;
    for (idx, ch) in text.char_indices() {
        let d = ch.is_whitespace() || is_cjk_url_delim(ch);
        match in_delim {
            None => {
                start = idx;
                in_delim = Some(d);
            }
            Some(prev) if prev != d => {
                parts.push((&text[start..idx], prev));
                start = idx;
                in_delim = Some(d);
            }
            _ => {}
        }
    }
    if let Some(prev) = in_delim {
        parts.push((&text[start..], prev));
    }

    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < parts.len() {
        let (raw, is_delim) = parts[i];
        if is_delim {
            out.push_str(raw);
            i += 1;
            continue;
        }
        if is_url_or_path_token(raw) {
            let clean = strip_outer_url_wrappers(raw);
            let is_path_start = clean.starts_with('/')
                || clean.starts_with("~/")
                || clean.starts_with("./")
                || clean.starts_with("../")
                || (clean.len() >= 3
                    && clean.as_bytes()[0].is_ascii_alphabetic()
                    && clean.as_bytes()[1] == b':'
                    && (clean.as_bytes()[2] == b'\\' || clean.as_bytes()[2] == b'/'));
            i += 1;
            // 吸收紧随其后、仅隔空白且含路径分隔符的空格路径续段（如 `/Users/shared/Application` + ` ` + `Support/商品图片归档目录/`）
            if is_path_start && !clean.ends_with('/') && !clean.ends_with('\\') {
                while i + 1 < parts.len() {
                    let (sep, sep_is_delim) = parts[i];
                    let (next_raw, next_is_delim) = parts[i + 1];
                    if sep_is_delim && !next_is_delim && sep.chars().all(char::is_whitespace) {
                        let next_clean = strip_outer_url_wrappers(next_raw);
                        if !has_cjk_sentence_punct(next_clean)
                            && (next_clean.contains('/') || next_clean.contains('\\'))
                            && !next_clean.contains("://")
                        {
                            let ends_sep = next_clean.ends_with('/') || next_clean.ends_with('\\');
                            i += 2;
                            if ends_sep {
                                break;
                            }
                            continue;
                        }
                    }
                    break;
                }
            }
            continue;
        }
        out.push_str(raw);
        i += 1;
    }
    out.trim().to_string()
}

/// 剥掉行首列表项目符号或 Markdown 标题/引用前缀（用于漏翻检测，不改动显示文本）。
fn strip_leading_list_or_markdown_prefix(text: &str) -> &str {
    let mut s = text.trim();
    if let Some(rest) = s.strip_prefix(|c: char| "•·●○▪◦*–—-".contains(c)) {
        if rest.starts_with(char::is_whitespace) || rest.is_empty() {
            s = rest.trim_start();
        }
    }
    // Markdown 标题（`# Heading`）或引用（`> Quote`）
    if s.starts_with('#') {
        let trimmed_hashes = s.trim_start_matches('#');
        if trimmed_hashes.starts_with(char::is_whitespace) {
            s = trimmed_hashes.trim_start();
        }
    } else if let Some(rest) = s.strip_prefix('>') {
        if rest.starts_with(char::is_whitespace) {
            s = rest.trim_start();
        }
    }
    s
}

/// 轻量规范化：去项目符号、统一弯直引号与破折号、转小写，用于识别「丢了圆点/改了引号/改了标点/修了一个错字」的实质原文回显。
fn normalize_for_echo(text: &str) -> String {
    let stripped = strip_leading_list_or_markdown_prefix(text);
    let mut out = String::with_capacity(stripped.len());
    for ch in stripped.chars() {
        let mapped = match ch {
            '’' | '‘' => '\'',
            '”' | '“' => '"',
            '–' | '—' => '-',
            _ => ch,
        };
        for lc in mapped.to_lowercase() {
            out.push(lc);
        }
    }
    out
}

fn normalized_word_tokens(norm: &str) -> Vec<String> {
    norm.split(|ch: char| ch.is_whitespace() || ch == '/')
        .map(trim_token_punct)
        .filter(|tok| !tok.is_empty() && tok.chars().any(char::is_alphanumeric))
        .map(str::to_string)
        .collect()
}

/// 判断译文是否实质上是在原样回显原文（含去项目符号、弯直引号转换、末尾标点微调、极少字符 OCR 纠偏）。
fn looks_like_echo(source: &str, translated: &str) -> bool {
    if same_text(source, translated) {
        return true;
    }
    let ns = normalize_for_echo(source);
    let nt = normalize_for_echo(translated);
    if ns.is_empty() || nt.is_empty() {
        return false;
    }
    if ns.split_whitespace().eq(nt.split_whitespace()) {
        return true;
    }
    let sw = normalized_word_tokens(&ns);
    let tw = normalized_word_tokens(&nt);
    if sw.len() >= 4 && tw.len() >= 4 {
        if sw == tw {
            return true;
        }
        // 多词文本按多重集词重合率判定（修 1 个 OCR 错字或增删 1 处标点仍 >= 0.75；正常译文重合率极低）
        let mut counts: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for w in &sw {
            *counts.entry(w.as_str()).or_insert(0) += 1;
        }
        let mut matched = 0usize;
        for w in &tw {
            if let Some(c) = counts.get_mut(w.as_str()) {
                if *c > 0 {
                    *c -= 1;
                    matched += 1;
                }
            }
        }
        let denom = sw.len().max(tw.len());
        return matched * 4 >= denom * 3;
    }
    // 无空格文字（中/日/泰等）：比字母与汉字序列重合率
    let sc: Vec<char> = ns.chars().filter(|c| c.is_alphanumeric()).collect();
    let tc: Vec<char> = nt.chars().filter(|c| c.is_alphanumeric()).collect();
    if sc.len() < 6 || tc.len() < 6 {
        return false;
    }
    if sc == tc {
        return true;
    }
    let mut counts: std::collections::HashMap<char, usize> = std::collections::HashMap::new();
    for &ch in &sc {
        *counts.entry(ch).or_insert(0) += 1;
    }
    let mut matched = 0usize;
    for &ch in &tc {
        if let Some(c) = counts.get_mut(&ch) {
            if *c > 0 {
                *c -= 1;
                matched += 1;
            }
        }
    }
    let denom = sc.len().max(tc.len());
    matched * 5 >= denom * 4
}

/// 判断一个 token 是否形如函数、方法或 Rust 宏调用开头（`console.log(`、`print(`、`println!(`、`assert_eq!(`）。
fn starts_with_call_syntax(tok: &str) -> bool {
    let Some((raw_head, _)) = tok.split_once('(') else {
        return false;
    };
    let head = raw_head.strip_suffix('!').unwrap_or(raw_head);
    !head.is_empty()
        && head.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && head
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == ':')
}

/// 剥离空格包围的短 UI 按钮/键帽方括号标注（如 `Click [Save] to keep...` 中的 `[Save]`），避免短句超 5% 符号阈值，同时保留数组下标 `arr[i]` 与 JSON `[{"i":0}]`。
fn strip_ui_bracket_labels(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.char_indices().peekable();
    let mut prev_space_or_start = true;
    while let Some((idx, ch)) = chars.next() {
        if ch == '[' && prev_space_or_start {
            if let Some(close_rel) = text[idx + 1..].find(']') {
                let inner = &text[idx + 1..idx + 1 + close_rel];
                let after_idx = idx + 1 + close_rel + 1;
                let after_ok = text[after_idx..]
                    .chars()
                    .next()
                    .map_or(true, |c| c.is_whitespace() || matches!(c, '.' | ',' | ';' | ':' | '!' | '?'));
                let inner_ok = !inner.is_empty()
                    && inner.len() <= 20
                    && inner.chars().any(|c| c.is_ascii_alphabetic())
                    && inner.chars().all(|c| c.is_ascii_alphabetic() || c == ' ' || c == '-');
                if inner_ok && after_ok {
                    out.push_str(inner);
                    while let Some(&(next_i, _)) = chars.peek() {
                        if next_i < after_idx {
                            chars.next();
                        } else {
                            break;
                        }
                    }
                    prev_space_or_start = false;
                    continue;
                }
            }
        }
        out.push(ch);
        prev_space_or_start = ch.is_whitespace();
    }
    out
}

fn is_shell_var_token(tok: &str) -> bool {
    let Some(rest) = tok.strip_prefix('$') else {
        return false;
    };
    rest.chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || matches!(c, '_' | '(' | '{'))
}

fn strip_matching_enclosure(mut s: &str) -> &str {
    loop {
        let t = s.trim();
        let next = if let Some(inner) = t.strip_prefix('`').and_then(|x| x.strip_suffix('`')) {
            inner
        } else if let Some(inner) = t.strip_prefix('(').and_then(|x| x.strip_suffix(')')) {
            inner
        } else if let Some(inner) = t.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
            inner
        } else if let Some(inner) = t.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')) {
            inner
        } else {
            return t;
        };
        if next.len() == t.len() {
            return t;
        }
        s = next;
    }
}

/// 区分真正的 shell 管道 / 代码类型联合（如 `cat app.log | grep ERROR`、`string | number | null`）
/// 与用竖线分隔的普通网页正文/页脚（如 `Please read our privacy notice | Terms and conditions apply.`、`Free shipping over $50 | Easy 30-day returns.`、`Privacy policy | more information about your account.`）。
fn is_shell_pipe_or_type_union(trimmed: &str) -> bool {
    if !trimmed.contains(" | ") {
        return false;
    }
    let parts: Vec<&str> = trimmed.split(" | ").map(str::trim).collect();
    if parts.len() < 2 || parts.iter().any(|p| p.is_empty()) {
        return false;
    }
    // TypeScript / Rust / 位运算联合：每段都是无空格的代码/类型标识符
    if parts.iter().all(|p| {
        !p.chars().any(char::is_whitespace)
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || "_:?<>[]()&.*".contains(c))
    }) {
        return true;
    }
    // 无英文词歧义的 shell 命令（不会作为普通英文小写句首）
    const UNAMBIGUOUS_CONSUMERS: &[&str] = &[
        "grep", "egrep", "fgrep", "rg", "awk", "sed", "jq", "xargs", "wc", "uniq", "pbcopy", "pbpaste", "sh", "bash",
        "zsh", "python", "python3", "fzf", "base64", "shasum", "md5", "openssl", "bc", "nl", "fmt", "comm", "gzip",
        "tar",
    ];
    const UNAMBIGUOUS_PRODUCERS: &[&str] = &[
        "ls", "ps", "git", "docker", "kubectl", "cargo", "npm", "pnpm", "yarn", "brew", "printf", "wget", "df", "du",
        "lsof", "netstat", "defaults", "uname", "whoami", "otool", "codesign", "sqlite3", "jq", "awk", "sed", "grep",
        "rg",
    ];
    // 与普通英文词同形的 shell 命令：仅在同段具备 CLI 语法特征（`-flag`/`$VAR`/技术文件参数）且非句末自然句时才计为管道段
    const AMBIGUOUS_CMDS: &[&str] = &[
        "more", "less", "sort", "head", "tail", "cut", "cat", "find", "which", "echo", "fold", "paste", "patch",
        "column", "strings", "diff", "node", "curl", "tr", "tee", "env", "stat", "rev", "nm",
    ];
    let has_cli_flag_or_var = |toks: &[&str]| -> bool {
        toks.iter().any(|t| {
            t.starts_with("--")
                || (t.starts_with('-')
                    && t.len() >= 2
                    && t.len() <= 5
                    && t[1..].chars().all(|c| c.is_ascii_alphabetic()))
                || is_shell_var_token(t)
        })
    };
    let mut strong_cmd_segments = 0usize;
    let mut bare_ambiguous_consumers = 0usize;
    for (idx, part) in parts.iter().enumerate() {
        let toks: Vec<&str> = part.split_whitespace().collect();
        let first = toks.first().copied().unwrap_or("");
        if has_cli_flag_or_var(&toks) {
            return true;
        }
        if (idx > 0 && UNAMBIGUOUS_CONSUMERS.contains(&first))
            || (idx == 0 && UNAMBIGUOUS_PRODUCERS.contains(&first))
        {
            return true;
        }
        if AMBIGUOUS_CMDS.contains(&first) {
            let has_tech_arg = toks.iter().skip(1).any(|t| {
                let st = trim_token_punct(t);
                t.starts_with("./")
                    || t.starts_with("~/")
                    || t.starts_with('/')
                    || t.starts_with('\'')
                    || t.starts_with('"')
                    || is_technical_token(st)
            });
            let looks_like_sentence = part.ends_with('.') || part.ends_with('!') || part.ends_with('?');
            if has_tech_arg && !looks_like_sentence && toks.len() <= 5 {
                strong_cmd_segments += 1;
            } else if idx > 0 && toks.len() == 1 && !looks_like_sentence {
                bare_ambiguous_consumers += 1;
            }
        }
    }
    strong_cmd_segments >= 2 || (strong_cmd_segments >= 1 && bare_ambiguous_consumers >= 1)
}

/// 专用于「未翻译正文检测」的代码/SQL/命令行排除判据（独立于 PDF 折行 `en_wrap::codeish`：
/// 采用句法结构判定而非单一符号一票否决，避免把含 `->`/`max_tokens`/`@support`/`--flag`/`render()`/`>=`/`[1][2]`/`[Save]`/` | `/反引号
/// 或日常英文动词（`Select an image from your library`、`let me know`、`export all your notes`、`node in the graph`、`go get some fresh air`）的句子误杀成代码，
/// 同时精准排除真实代码语句、带访问修饰符声明、函数/宏调用、`await`、赋值语句、抛错、SQL、CLI 命令、shell 管道与高密度代码符号行）。
fn looks_like_code_or_command(trimmed: &str) -> bool {
    let trimmed = trimmed.trim();
    let trimmed = trimmed
        .strip_prefix('`')
        .and_then(|s| s.strip_suffix('`'))
        .map(str::trim)
        .unwrap_or(trimmed);
    if is_non_prose_whole_line(trimmed) {
        return true;
    }
    // 命令行逻辑连接/真 shell 管道与代码注释（不把网页竖线分隔正文 `Please read our privacy notice | Terms and conditions apply.` 判为代码）
    let is_pipe = is_shell_pipe_or_type_union(trimmed);
    if trimmed.contains("&&")
        || trimmed.contains("||")
        || is_pipe
        || trimmed.starts_with("//")
        || trimmed.contains(" //")
        || trimmed.contains("/*")
        || trimmed.contains("*/")
    {
        return true;
    }

    // [P2-2 / R2-P2-6] 先剥离学术引用编号 `[1][2]`、菜单箭头 `->`、空格包围的比较符 ` >= `/` <= `、非管道竖线 ` | ` 与 UI 按钮 `[Save]`；
    // 不把 `_` / `@` / 反引号计入 5% 整行一票否决（交由逐词技术占比判据处理）
    let mut cleaned = strip_ui_bracket_labels(&en_wrap::strip_bracketed_markers(trimmed))
        .replace("->", " ")
        .replace(" >= ", " ")
        .replace(" <= ", " ");
    if !is_pipe {
        cleaned = cleaned.replace(" | ", " ");
    }
    let nonspace = cleaned.chars().filter(|c| !c.is_whitespace()).count();
    if nonspace > 0 {
        let hard_code_syms = cleaned
            .chars()
            .filter(|c| "{}[]<>=|\\^~".contains(*c))
            .count();
        if (hard_code_syms as f64) / (nonspace as f64) > 0.05 {
            return true;
        }
    }

    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    let first_tok = tokens.first().copied().unwrap_or("");
    let second_tok = tokens.get(1).copied().unwrap_or("");

    // 整行函数/方法/Rust 宏调用语句：`console.log("...")`、`print("...")`、`println!("...");`、`console.log("..."),`
    if starts_with_call_syntax(first_tok)
        && (trimmed.ends_with(')')
            || trimmed.ends_with(");")
            || trimmed.ends_with("),")
            || trimmed.ends_with('{')
            || trimmed.contains("->"))
    {
        return true;
    }
    // `await foo(...)` / `await logger.info("...")`
    if first_tok == "await" && (starts_with_call_syntax(second_tok) || trimmed.contains('(')) {
        return true;
    }
    // 无关键字赋值语句：`msg = "failed..."`、`self.status = "waiting...";`
    if second_tok == "="
        && !first_tok.is_empty()
        && first_tok.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && first_tok.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
    {
        return true;
    }

    // 异常抛出语句：`throw new Error("...")`、`raise ValueError("...")`
    if first_tok == "throw"
        && (second_tok == "new"
            || starts_with_call_syntax(second_tok)
            || second_tok.ends_with("Error")
            || second_tok.ends_with("Exception"))
    {
        return true;
    }
    if first_tok == "raise"
        && (starts_with_call_syntax(second_tok)
            || second_tok.ends_with("Error")
            || second_tok.ends_with("Exception")
            || (second_tok.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                && trimmed.contains('(')))
    {
        return true;
    }

    // 无歧义代码起手关键字（非日常英文句子开头）
    if matches!(
        first_tok,
        "fn" | "pub" | "async" | "def" | "struct" | "enum" | "trait" | "impl" | "func" | "namespace" | "#include"
    ) {
        return true;
    }
    // [R2-P2-6] 带访问/存储修饰符的代码声明（如 `private let msg = "..."`、`static const char *msg = "..."`、`public static void ...`）
    if matches!(
        first_tok,
        "private" | "public" | "protected" | "static" | "internal" | "readonly" | "final"
    ) && (matches!(
        second_tok,
        "let"
            | "var"
            | "const"
            | "fn"
            | "func"
            | "def"
            | "class"
            | "struct"
            | "enum"
            | "interface"
            | "type"
            | "async"
            | "static"
            | "readonly"
            | "final"
            | "void"
            | "int"
            | "char"
            | "bool"
            | "string"
            | "float"
            | "double"
    ) || trimmed.contains('=')
        || trimmed.ends_with('{')
        || trimmed.ends_with(';'))
    {
        return true;
    }
    // 有英文歧义的声明/跳转关键字：必须具备代码句法特征，避免误杀折行小写英文续句
    if matches!(first_tok, "const" | "var")
        && (trimmed.contains('=') || trimmed.contains(':') || tokens.len() <= 5)
    {
        return true;
    }
    if first_tok == "let" && trimmed.contains('=') {
        return true;
    }
    if first_tok == "import" {
        let second_lower = trim_token_punct(second_tok).to_ascii_lowercase();
        let prose_obj = matches!(
            second_lower.as_str(),
            "your" | "all" | "the" | "any" | "my" | "our" | "their" | "this" | "these" | "those" | "a" | "an"
        );
        if !prose_obj
            && (tokens.len() <= 6
                || tokens.contains(&"from")
                || trimmed.contains('"')
                || trimmed.contains('\'')
                || trimmed.contains(';')
                || trimmed.contains('{')
                || second_tok.contains('.'))
        {
            return true;
        }
    }
    if first_tok == "export"
        && (matches!(
            second_tok,
            "default" | "const" | "let" | "var" | "function" | "async" | "class" | "type" | "interface" | "enum" | "*"
        ) || second_tok.starts_with('{')
            || second_tok.contains('='))
    {
        return true;
    }
    if first_tok == "return"
        && (trimmed.ends_with(';')
            || tokens.len() <= 3
            || second_tok.starts_with('"')
            || second_tok.starts_with('\'')
            || second_tok.starts_with('`')
            || trimmed.contains('(')
            || trimmed.contains('=')
            || trimmed.contains('{')
            || trimmed.contains('[')
            || trimmed.contains("->")
            || trimmed.contains("::")
            || trimmed.contains("=>"))
    {
        return true;
    }
    if matches!(first_tok, "class" | "package")
        && (trimmed.ends_with('{')
            || trimmed.ends_with(':')
            || trimmed.ends_with(';')
            || tokens.len() <= 3
            || trimmed.contains('(')
            || tokens.contains(&"extends")
            || tokens.contains(&"implements"))
    {
        return true;
    }
    // Python `from <module> import <symbol>`（严格要求第 3 词是 `import` 且模块名不是英文代词/限定词）
    if first_tok == "from"
        && tokens.get(2) == Some(&"import")
        && !matches!(
            second_tok.to_ascii_lowercase().as_str(),
            "this" | "that" | "the" | "your" | "my" | "our" | "their" | "a" | "an"
        )
    {
        return true;
    }
    // 控制流代码块起手：结尾 `{` 必为代码；结尾 `:` 时须带代码语法（避免误杀 `"if you want to change..., follow these steps:"`）
    if matches!(first_tok, "for" | "if" | "elif" | "while" | "with" | "except" | "match" | "switch") {
        if trimmed.ends_with('{') {
            return true;
        }
        if trimmed.ends_with(':') {
            // 含逗号的长自然语言引导句（如 `"if you want to change max_tokens, follow these steps:"`）不是代码块
            let is_prose_leadin = trimmed.contains(',')
                && tokens.len() >= 8
                && !trimmed.contains('(')
                && !trimmed.contains("==")
                && !trimmed.contains("!=");
            let has_code_syntax = (first_tok == "for" && tokens.get(2) == Some(&"in"))
                || trimmed.contains('(')
                || trimmed.contains("==")
                || trimmed.contains("!=")
                || trimmed.contains("<=")
                || trimmed.contains(">=")
                || trimmed.contains('_')
                || trimmed.contains('[')
                || tokens.len() <= 4;
            if has_code_syntax && !is_prose_leadin {
                return true;
            }
        }
    }

    // SQL 语句判定：排除日常英文限定词/代词（如 `Select an image from your library` / `Update your privacy settings and set`）
    let upper_words: Vec<String> = tokens
        .iter()
        .map(|w| trim_token_punct(w).to_ascii_uppercase())
        .collect();
    const PROSE_DET: &[&str] = &[
        "A", "AN", "THE", "YOUR", "MY", "OUR", "THEIR", "HIS", "HER", "THIS", "THAT", "THESE", "THOSE", "ANY",
        "SOME", "EACH", "EVERY",
    ];
    let is_det = |idx: usize| upper_words.get(idx).is_some_and(|w| PROSE_DET.contains(&w.as_str()));
    if let Some(first_upper) = upper_words.first().map(String::as_str) {
        if first_upper == "SELECT" {
            if let Some(from_idx) = upper_words.iter().position(|w| w == "FROM") {
                if from_idx >= 2
                    && !is_det(1)
                    && from_idx + 1 < upper_words.len()
                    && !is_det(from_idx + 1)
                {
                    return true;
                }
            }
        } else if first_upper == "INSERT" && upper_words.get(1).map(String::as_str) == Some("INTO") {
            if upper_words.len() >= 3
                && !is_det(2)
                && (upper_words.iter().any(|w| matches!(w.as_str(), "VALUES" | "SELECT" | "SET"))
                    || trimmed.contains('(')
                    || upper_words.len() <= 5)
            {
                return true;
            }
        } else if first_upper == "UPDATE" {
            if let Some(set_idx) = upper_words.iter().position(|w| w == "SET") {
                if set_idx >= 2
                    && !is_det(1)
                    && set_idx + 1 < upper_words.len()
                    && !is_det(set_idx + 1)
                {
                    return true;
                }
            }
        } else if first_upper == "DELETE" && upper_words.get(1).map(String::as_str) == Some("FROM") {
            if upper_words.len() >= 3 && !is_det(2) {
                return true;
            }
        } else if matches!(first_upper, "CREATE" | "ALTER" | "DROP")
            && upper_words
                .get(1)
                .is_some_and(|w| matches!(w.as_str(), "TABLE" | "INDEX" | "VIEW" | "DATABASE"))
        {
            return true;
        }
    }

    // 明确的小写 CLI 工具命令（不与普通英文起手词冲突）
    if matches!(
        first_tok,
        "git"
            | "npm"
            | "pnpm"
            | "npx"
            | "rustc"
            | "docker"
            | "kubectl"
            | "wget"
            | "ssh"
            | "scp"
            | "rsync"
            | "sudo"
            | "chmod"
            | "chown"
            | "mkdir"
            | "rm"
            | "mv"
            | "cp"
            | "ls"
            | "grep"
            | "rg"
            | "sed"
            | "awk"
            | "python"
            | "python3"
            | "pip"
            | "pip3"
            | "deno"
            | "swiftc"
            | "cmake"
            | "xcodebuild"
            | "codesign"
            | "xattr"
            | "sqlite3"
            | "psql"
            | "mysql"
            | "gh"
            | "osascript"
            | "screencapture"
            | "otool"
            | "vtool"
            | "plutil"
            | "launchctl"
            | "diskutil"
            | "hdiutil"
            | "pkill"
            | "killall"
            | "xargs"
            | "lsof"
    ) {
        return true;
    }

    // 与英文单词同形的 CLI 命令：仅当携带明显命令行参数/子命令/路径或引号字面量时才判为命令
    let has_cli_arg = tokens.iter().skip(1).take(3).any(|t| {
        let stripped = trim_token_punct(t);
        t.starts_with('-') && t.len() >= 2 && t[1..].chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            || is_technical_token(stripped)
    });
    match first_tok {
        "echo" => {
            second_tok.starts_with('"')
                || second_tok.starts_with('\'')
                || second_tok.starts_with('$')
                || has_cli_arg
        }
        "defaults" => matches!(second_tok, "read" | "write" | "delete" | "domains" | "find") || has_cli_arg,
        "go" => match second_tok {
            "mod" | "fmt" | "vet" => true,
            "run" | "build" | "test" => {
                tokens.len() <= 4
                    || has_cli_arg
                    || tokens.get(2).is_some_and(|t| t.starts_with('.') || t.contains('/'))
            }
            "get" => {
                has_cli_arg
                    || tokens
                        .get(2)
                        .is_some_and(|t| t.contains('/') || t.contains('.') || t.contains('@'))
            }
            _ => false,
        },
        "node" | "bun" => {
            has_cli_arg
                || second_tok.ends_with(".js")
                || second_tok.ends_with(".mjs")
                || second_tok.ends_with(".cjs")
                || second_tok.ends_with(".ts")
        }
        "cargo" => {
            matches!(
                second_tok,
                "build"
                    | "test"
                    | "run"
                    | "check"
                    | "clippy"
                    | "fmt"
                    | "add"
                    | "install"
                    | "update"
                    | "publish"
                    | "bench"
                    | "doc"
                    | "clean"
                    | "init"
                    | "new"
                    | "tree"
                    | "metadata"
            ) || has_cli_arg
        }
        "brew" => {
            matches!(
                second_tok,
                "install"
                    | "uninstall"
                    | "upgrade"
                    | "update"
                    | "search"
                    | "info"
                    | "list"
                    | "tap"
                    | "untap"
                    | "doctor"
                    | "cleanup"
                    | "services"
                    | "cask"
                    | "reinstall"
            ) || has_cli_arg
        }
        "yarn" => {
            matches!(
                second_tok,
                "add"
                    | "remove"
                    | "install"
                    | "run"
                    | "build"
                    | "test"
                    | "dev"
                    | "start"
                    | "upgrade"
                    | "dlx"
                    | "workspace"
                    | "workspaces"
                    | "create"
            ) || has_cli_arg
        }
        "curl" => {
            has_cli_arg
                || tokens
                    .iter()
                    .skip(1)
                    .any(|t| t.starts_with("http://") || t.starts_with("https://"))
        }
        "helm" => {
            matches!(
                second_tok,
                "install"
                    | "upgrade"
                    | "uninstall"
                    | "list"
                    | "repo"
                    | "template"
                    | "lint"
                    | "package"
                    | "status"
                    | "rollback"
                    | "search"
                    | "pull"
                    | "push"
            ) || has_cli_arg
        }
        "find" | "tar" | "cat" | "tail" | "head" | "sort" | "diff" | "env" => has_cli_arg,
        "make" => has_cli_arg || tokens.iter().skip(1).any(|t| t.contains('=')),
        _ => false,
    }
}

/// Title Case 专有名词里常见的次要小写连接词（如 `The Lord of the Rings` 中的 `of`/`the`）。
const TITLE_MINOR_WORDS: &[&str] = &[
    "a", "an", "the", "of", "and", "or", "nor", "but", "for", "in", "on", "at", "to", "by", "as", "per", "via", "vs",
];

fn is_latin_letter(ch: char) -> bool {
    ch.is_ascii_alphabetic()
        || (('\u{00c0}'..='\u{024f}').contains(&ch) || ('\u{1e00}'..='\u{1eff}').contains(&ch)) && ch.is_alphabetic()
}

/// 判断一段拉丁字母文本是否明显属于应翻译的自然语言句子（排除代码、SQL、CLI、URL、路径、快捷键与 Title Case 专有名词）。
/// `require_foreign_lang == true` 用于目标语言本身也是拉丁语系（`en`/`fr`/`de`/`es` 等 11 种）时，要求 `lang::detect`
/// 在剥离技术词与驼峰专词后的普通词上确信检出「异于目标语」的语种。
fn looks_like_untranslated_latin_prose(
    source: &str,
    accented_latin: usize,
    target_code: &str,
    require_foreign_lang: bool,
    allow_ui_breadcrumb: bool,
) -> bool {
    let mut ordinary_tokens: Vec<&str> = Vec::new();
    let mut ordinary_words = 0usize;
    let mut ordinary_letters = 0usize;
    let mut tech_tokens = 0usize;
    let mut lower_words = 0usize;
    let mut non_title_lower_words = 0usize;
    let mut all_caps_words = 0usize;
    let mut has_stop = false;

    for raw in source.split_whitespace() {
        // 兼容 ASCII 双连字符破折号（如 `said--and`、`quote--nothing`）：仅在 `--` 位于字母内部时拆成两词，保留 `--flag`
        let sub_tokens: Vec<&str> = if !raw.starts_with("--") && raw.contains("--") {
            raw.split("--").collect()
        } else {
            vec![raw]
        };
        for sub in sub_tokens {
            let tok = trim_token_punct(sub);
            if tok.is_empty() {
                continue;
            }
            if is_technical_token(tok) {
                tech_tokens += 1;
                continue;
            }
            // 驼峰品牌/技术词（MacBook、GitHub、TypeScript）不当普通正文词
            let has_lower = tok.chars().any(char::is_lowercase);
            let has_internal_upper = tok.chars().skip(1).any(char::is_uppercase);
            if has_lower && has_internal_upper {
                continue;
            }
            // 跳过含非拉丁文字（如行首漏夹的单个汉字 `口`）的词
            if !tok.chars().any(is_latin_letter) {
                continue;
            }
            let letters = tok.chars().filter(|c| c.is_alphabetic()).count();
            if letters == 0 {
                continue;
            }
            ordinary_tokens.push(tok);
            ordinary_words += 1;
            ordinary_letters += letters;

            // [P3-1] 仅按直/弯撇号切分（支持 `she's` / `hasn't`），不在重音字母（`CRÈME`/`NOËL`）或连字符（`CHECK-IN`）处误切出 `ME`/`NO`/`IN`
            for piece in tok.split(|c: char| c == '\'' || c == '’') {
                if en_wrap::is_prose_stop_word(piece) {
                    has_stop = true;
                }
            }

            if tok.chars().all(|c| !c.is_alphabetic() || c.is_lowercase()) {
                lower_words += 1;
                let lower_ascii = tok.to_ascii_lowercase();
                if !TITLE_MINOR_WORDS.contains(&lower_ascii.as_str()) {
                    non_title_lower_words += 1;
                }
            } else if letters >= 2 && tok.chars().all(|c| !c.is_alphabetic() || c.is_uppercase()) {
                all_caps_words += 1;
            }
        }
    }

    if ordinary_words < 4 || ordinary_letters < 16 {
        return false;
    }
    // 含行内技术词（`->`/`max_tokens`/`@support`/`--publish`/`render()`/`>=`）时，要求普通词占比 >= 60%（且已满足 >=4 词 >=16 字母），排除代码行同时放行技术说明短句
    if tech_tokens > 0 && ordinary_words * 10 < (ordinary_words + tech_tokens) * 6 {
        return false;
    }

    let is_sentence_case = lower_words >= 2 && non_title_lower_words > 0;
    let is_all_caps_prose = all_caps_words >= 4 && has_stop;
    // 菜单/设置面包屑导航（如 `"Open Settings -> Privacy -> Screen Recording."`）：各菜单名均首字母大写但含 ` -> ` 路径箭头，非 Title Case 品牌专名
    let is_ui_breadcrumb = allow_ui_breadcrumb && source.contains(" -> ") && ordinary_words >= 4 && ordinary_letters >= 16;
    if !is_sentence_case && !is_all_caps_prose && !is_ui_breadcrumb {
        return false;
    }

    if require_foreign_lang {
        let clean_sample = ordinary_tokens.join(" ");
        let detected = lang::detect(&clean_sample);
        return detected.confident && detected.lang.is_some_and(|l| l.code != target_code);
    }

    if is_all_caps_prose || is_ui_breadcrumb || has_stop || accented_latin >= 2 {
        return true;
    }
    // 无重音字母的德/西/法/意/荷等拉丁语系正文，仅对过滤掉技术词与路径后的普通词调用本地语种检测器，避免路径/URL 里的英文词泄漏
    let clean_sample = ordinary_tokens.join(" ");
    let detected = lang::detect(&clean_sample);
    detected.confident && detected.lang.is_some_and(|l| l.code != target_code)
}

/// 提取文本中的普通拉丁词序列（与 `looks_like_untranslated_latin_prose` 同口径，跳过技术 token 与驼峰品牌），规范化小写后供连续残余英文比对。
fn ordinary_latin_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    for raw in text.split_whitespace() {
        let sub_tokens: Vec<&str> = if !raw.starts_with("--") && raw.contains("--") {
            raw.split("--").collect()
        } else {
            vec![raw]
        };
        for sub in sub_tokens {
            let tok = trim_token_punct(sub);
            if tok.is_empty() || is_technical_token(tok) {
                continue;
            }
            let has_lower = tok.chars().any(char::is_lowercase);
            let has_internal_upper = tok.chars().skip(1).any(char::is_uppercase);
            if has_lower && has_internal_upper {
                continue;
            }
            if !tok.chars().any(is_latin_letter) {
                continue;
            }
            let normalized: String = tok
                .chars()
                .map(|c| match c {
                    '’' | '‘' => '\'',
                    '–' | '—' => '-',
                    _ => c,
                })
                .flat_map(char::to_lowercase)
                .collect();
            if !normalized.is_empty() {
                words.push(normalized);
            }
        }
    }
    words
}

/// 判断括号前的文本是否以实词名词收尾（真实双语括号技术注解如 `机器学习（machine learning）`、`开源软件（open source software）`、`“黑天鹅”（black swans）`），
/// 排除标点（`、`）、虚词/连词/介词（`的`/`或`/`和`/`与`/`了`/`过`）、数词/指示词+量词（`一套`/`一本`/`这个`）及举例/动词引导词（`比如`/`例如`/`喜欢`/`读过`），
/// 防止将 `一套手工材料，比如（bead jewelry）、（sticker-by-number set）或（painting kit）。` 或 `她喜欢（novel series）` 误当作双语注释放行，
/// 同时不误杀以 `件`/`本`/`类`/`款`/`为`/`项`/`条`/`份`/`种`/`套`/`向`/`张` 收尾的复合名词（如 `软件`/`组件`/`脚本`/`品类`/`行为`/`条款`）。
fn before_paren_is_content_noun(before_trim: &str) -> bool {
    let prefix = before_trim
        .trim_end_matches(|c: char| {
            matches!(c, '（' | '(' | ' ' | '\t' | '”' | '」' | '』' | '》' | '"' | '\'')
        })
        .trim_end();
    let Some(last) = prefix.chars().last() else {
        return false;
    };
    if !last.is_alphabetic() || is_latin_letter(last) {
        return false;
    }
    if matches!(
        last,
        '的' | '或' | '和' | '与' | '與' | '及' | '如' | '把' | '被' | '在' | '是' | '对' | '對'
            | '给' | '給' | '从' | '從' | '以' | '像' | '了' | '过' | '過' | '着' | '著'
    ) {
        return false;
    }
    // 仅当量词单字独立出现、或紧跟在数词/指示词（`一`/`两`/`这`/`那`/`每`/`几`/`该`/`各`/`某`/`多`/`数`/`单`/`另`/数字）之后时视为量词而非复合名词（如 `一套` vs `外套`、`一本` vs `脚本`、`一件` vs `软件`）
    if matches!(
        last,
        '个' | '個' | '种' | '種' | '套' | '款' | '本' | '件' | '条' | '條' | '张' | '張'
            | '份' | '项' | '項' | '类' | '類' | '只' | '隻' | '支' | '台' | '部' | '副'
    ) {
        let mut rev = prefix.chars().rev();
        let _ = rev.next();
        match rev.next() {
            None => return false,
            Some(prev) if !prev.is_alphabetic() || prev.is_ascii_digit() => return false,
            Some(prev)
                if matches!(
                    prev,
                    '一' | '二' | '两' | '兩' | '三' | '四' | '五' | '六' | '七' | '八' | '九'
                        | '十' | '百' | '千' | '万' | '几' | '幾' | '这' | '這' | '那' | '每'
                        | '该' | '該' | '各' | '某' | '多' | '数' | '數' | '单' | '單' | '另'
                ) =>
            {
                return false;
            }
            _ => {}
        }
    }
    // 动作/选择单字动词紧跟在停顿/连词/副词/助动词之后时（如 `可以用来做（...）`、`或玩（...）`、`爱看（...）`、`喜欢读（...）`、`还没读（...）`、`自己做（...）`、`动手做（...）`、`一起玩（...）`）属于动词而非名词短语，
    // 不误伤复合名词（`绘画`/`应用`/`阅读`/`读写`/`科学`/`测试`/`名称` 等）。
    if matches!(
        last,
        '做' | '玩' | '看' | '读' | '讀' | '写' | '寫' | '画' | '畫' | '学' | '學'
            | '买' | '買' | '选' | '選' | '挑' | '找' | '试' | '試'
            | '吃' | '喝' | '送' | '带' | '帶' | '拿' | '穿' | '戴'
    ) {
        let mut rev = prefix.chars().rev();
        let _ = rev.next();
        match rev.next() {
            None => return false,
            Some(prev) if !prev.is_alphabetic() => return false,
            Some(prev)
                if matches!(
                    prev,
                    '或' | '来' | '來' | '去' | '爱' | '愛' | '欢' | '歡' | '没' | '沒'
                        | '不' | '可' | '能' | '要' | '会' | '會' | '想' | '只' | '都'
                        | '也' | '再' | '先' | '正' | '刚' | '剛' | '就' | '并' | '並'
                        | '宜' | '多' | '少' | '好' | '常' | '未' | '己' | '手' | '起'
                ) =>
            {
                return false;
            }
            _ => {}
        }
    }
    // 兼类动名词（`建议`/`制作`/`购买`/`推荐`/`尝试`）：仅在句首、标点后或副词/助动词/连词/代词后作动词引导括号时拦截，
    // 保留名词修饰短语后的合法术语括注（如 `安全建议（...）`、`视频制作（...）`、`应用内购买（...）`、`商品推荐（...）`、`登录尝试（...）`）。
    for verb_noun in [
        "制作", "製作", "推荐", "推薦", "建议", "建議", "尝试", "嘗試", "购买", "購買",
    ] {
        if let Some(before_vn) = prefix.strip_suffix(verb_noun) {
            let preceded_by_verb_ctx = match before_vn.chars().next_back() {
                None => true,
                Some(ch) if !ch.is_alphabetic() => true,
                Some(ch)
                    if matches!(
                        ch,
                        '可' | '以' | '能' | '要' | '会' | '會' | '想' | '来' | '來' | '去'
                            | '再' | '先' | '或' | '和' | '并' | '並' | '及' | '也' | '都'
                            | '还' | '還' | '就' | '你' | '我' | '他' | '她' | '们' | '們'
                            | '请' | '請' | '很' | '最' | '更' | '着' | '著' | '不' | '没' | '沒'
                    ) =>
                {
                    true
                }
                _ => false,
            };
            if preceded_by_verb_ctx {
                return false;
            }
        }
    }
    for intro in [
        "比如", "例如", "像是", "包括", "包含", "诸如", "譬如", "以及", "或者", "喜欢", "读过",
        "看过", "买过", "用过", "想要", "需要", "带有", "配有", "附带", "提供", "成为", "作为",
        "称为", "叫做", "首选", "首選", "备选", "備選", "可选", "可選", "考虑", "考慮",
        "挑选", "挑選", "选购", "選購", "入手", "寻找", "尋找", "用来做", "用來做", "爱看", "愛看",
        "没看", "沒看", "未看", "没读", "沒讀", "未读", "未讀", "喜欢读", "喜歡讀", "爱读", "愛讀",
        "爱玩", "愛玩", "来做", "來做", "去玩", "玩玩", "看看", "买买", "自己做", "动手做", "動手做",
        "一起玩",
    ] {
        if prefix.ends_with(intro) {
            return false;
        }
    }
    true
}

/// 按非拉丁字母及全角中文标点切出译文中的连续拉丁文本段，并记录其是否处于独立分句位置（前有句读分界，或位于整块开头且以句读收尾）以及是否属于实词后的双语括号注释，
/// 用于检出「只译开头/结尾」「加『译文：』前缀」「散落多处普通英文短语未译」及「独立未译短句」（同时避免误杀中文句末句号前的句中技术词组）。
fn extract_latin_spans_with_context<'a>(text: &'a str) -> Vec<(&'a str, bool, bool, bool)> {
    let mut spans: Vec<(&'a str, bool, bool, bool)> = Vec::new();
    let mut start: Option<usize> = None;
    let push_span = |spans: &mut Vec<(&'a str, bool, bool, bool)>, s: usize, e: usize| {
        let raw = &text[s..e];
        let seg = raw.trim();
        if seg.is_empty() {
            return;
        }
        let before_trim = text[..s].trim_end();
        let after_trim = text[e..].trim_start();
        let prev_break = before_trim
            .chars()
            .last()
            .is_some_and(|c| matches!(c, '。' | '！' | '？' | '；' | '.' | '!' | '?' | ';' | '\n'))
            || seg.starts_with(|c: char| matches!(c, '.' | '!' | '?' | ';'));
        let next_break = seg
            .chars()
            .last()
            .is_some_and(|c| matches!(c, '.' | '!' | '?' | ';'))
            || after_trim
                .chars()
                .next()
                .is_some_and(|c| matches!(c, '。' | '！' | '？' | '；' | '\n'));
        let independent_sent = (prev_break && (next_break || after_trim.is_empty()))
            || (before_trim.is_empty() && next_break);
        let seg_trimmed_punct = seg.trim_end_matches(|c: char| matches!(c, ',' | '.' | ';' | ':' | '!' | '?'));
        let ascii_paren_enclosed = if seg_trimmed_punct.starts_with('(') && seg_trimmed_punct.ends_with(')') {
            let inner = &seg_trimmed_punct[1..seg_trimmed_punct.len() - 1];
            !inner.is_empty() && !inner.contains(')')
        } else {
            (before_trim.ends_with('(') && (after_trim.starts_with(')') || seg_trimmed_punct.ends_with(')')))
                || (seg_trimmed_punct.starts_with('(') && after_trim.starts_with(')'))
        };
        let in_parens = (before_trim.ends_with('（') && after_trim.starts_with('）')) || ascii_paren_enclosed;
        let is_bilingual_gloss = in_parens && before_paren_is_content_noun(before_trim);
        spans.push((seg, independent_sent, in_parens, is_bilingual_gloss));
    };
    for (idx, ch) in text.char_indices() {
        let is_break = (ch.is_alphabetic() && !is_latin_letter(ch))
            || matches!(
                ch,
                '，' | '。' | '！' | '？' | '；' | '：' | '、' | '（' | '）' | '【' | '】' | '《' | '》' | '「' | '」' | '『' | '』'
            );
        if is_break {
            if let Some(s) = start.take() {
                push_span(&mut spans, s, idx);
            }
        } else if start.is_none() {
            start = Some(idx);
        }
    }
    if let Some(s) = start {
        push_span(&mut spans, s, text.len());
    }
    spans
}

fn normalize_latin_word(tok: &str) -> String {
    tok.chars()
        .map(|c| match c {
            '’' | '‘' => '\'',
            '–' | '—' => '-',
            _ => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// 从单个拉丁片段提取原始大小写的普通词（排除技术 token 与驼峰品牌词），供散落普通短语漏译统计使用。
fn ordinary_latin_raw_tokens(text: &str) -> Vec<&str> {
    let mut toks = Vec::new();
    for raw in text.split_whitespace() {
        let sub_tokens: Vec<&str> = if !raw.starts_with("--") && raw.contains("--") {
            raw.split("--").collect()
        } else {
            vec![raw]
        };
        for sub in sub_tokens {
            let tok = trim_token_punct(sub);
            if tok.is_empty() || is_technical_token(tok) {
                continue;
            }
            let has_lower = tok.chars().any(char::is_lowercase);
            let has_internal_upper = tok.chars().skip(1).any(char::is_uppercase);
            if has_lower && has_internal_upper {
                continue;
            }
            if !tok.chars().any(is_latin_letter) {
                continue;
            }
            toks.push(tok);
        }
    }
    toks
}

/// 从原文提取显式引号包裹的候选字面短语（不含括号从句、不含多句内部分句断句、排除英文缩写直/弯撇号），
/// 是否允许原样保留由调用方 `strip_source_quoted_literals` 严格按原文「原样输入/复制/保留」语境判定，
/// 避免把普通顾客引语/客服发言误当原样字面短语放行。
fn extract_source_quoted_spans(src: &str) -> Vec<(usize, usize, String)> {
    const PAIRS: &[(char, char)] = &[
        ('"', '"'),
        ('“', '”'),
        ('‘', '’'),
        ('`', '`'),
        ('「', '」'),
        ('『', '』'),
        ('《', '》'),
        ('«', '»'),
    ];
    let mut out = Vec::new();
    let mut chars = src.char_indices().peekable();
    let mut prev_ch: Option<char> = None;
    while let Some((idx, ch)) = chars.next() {
        let close_opt = if ch == '\'' {
            let boundary_before = prev_ch.map_or(true, |p| !p.is_alphanumeric());
            if boundary_before { Some('\'') } else { None }
        } else {
            PAIRS.iter().find(|&&(o, _)| o == ch).map(|&(_, c)| c)
        };
        if let Some(close_ch) = close_opt {
            let after_open = idx + ch.len_utf8();
            let mut found_end: Option<usize> = None;
            for (rel_i, c) in src[after_open..].char_indices() {
                if c == close_ch {
                    // [R4-P2-8] 直/弯单引号后紧跟字母数字（如 `don't`/`don’t`）属英文缩写撇号，非闭合引号
                    if close_ch == '\'' || close_ch == '’' {
                        let next_c = src[after_open + rel_i + c.len_utf8()..].chars().next();
                        if next_c.is_some_and(char::is_alphanumeric) {
                            continue;
                        }
                    }
                    found_end = Some(after_open + rel_i);
                    break;
                }
            }
            if let Some(close_idx) = found_end {
                let inner = src[after_open..close_idx].trim();
                let end_byte = close_idx + close_ch.len_utf8();
                let inner_chars = inner.chars().count();
                let has_internal_sent_break = inner.contains(". ")
                    || inner.contains("! ")
                    || inner.contains("? ")
                    || inner.contains("; ")
                    || inner
                        .chars()
                        .any(|c| matches!(c, '。' | '！' | '？' | '；' | '\n'));
                // 仅允许单句/短语级字面确认串（<=160 字符、不含内部多句断句；尾随句点在明确原样输入语境下允许保留）
                if !inner.is_empty() && inner_chars <= 160 && !has_internal_sent_break {
                    let ih = script_histogram(inner);
                    if ih.latin >= 3 || ih.han >= 2 || ih.non_latin_foreign() >= 2 {
                        out.push((idx, end_byte, inner.to_string()));
                        while let Some(&(next_i, next_c)) = chars.peek() {
                            if next_i < end_byte {
                                prev_ch = Some(next_c);
                                chars.next();
                            } else {
                                break;
                            }
                        }
                        continue;
                    }
                }
            }
        }
        prev_ch = Some(ch);
    }
    out
}

#[inline]
fn fold_literal_match_char(c: char, exact_case: bool) -> char {
    match c {
        '’' | '‘' => '\'',
        '–' | '—' => '-',
        _ if exact_case => c,
        _ => c.to_ascii_lowercase(),
    }
}

/// 在清晰词边界处移除译文中原样保留的字面短语（统一弯/直撇号与破折号；当原文要求区分大小写时严格区分大小写，不伤及相邻单词或缩写内部）。
fn remove_verbatim_literal(haystack: &str, needle: &str, exact_case: bool) -> (String, bool) {
    let h_chars: Vec<(usize, char)> = haystack.char_indices().collect();
    let n_chars: Vec<char> = needle.chars().map(|c| fold_literal_match_char(c, exact_case)).collect();
    if n_chars.is_empty() || n_chars.len() > h_chars.len() {
        return (haystack.to_string(), false);
    }
    let needle_starts_word = n_chars.first().is_some_and(|c| c.is_ascii_alphanumeric());
    let needle_ends_word = n_chars.last().is_some_and(|c| c.is_ascii_alphanumeric());
    let is_apostrophe = |c: char| matches!(c, '\'' | '’');

    let mut out = String::with_capacity(haystack.len());
    let mut last_byte = 0usize;
    let mut i = 0usize;
    let mut matched_any = false;
    while i + n_chars.len() <= h_chars.len() {
        let mut ok = true;
        for (k, &nc) in n_chars.iter().enumerate() {
            if fold_literal_match_char(h_chars[i + k].1, exact_case) != nc {
                ok = false;
                break;
            }
        }
        if ok {
            let before_ok = !needle_starts_word
                || i == 0
                || (!h_chars[i - 1].1.is_ascii_alphanumeric()
                    && !(is_apostrophe(h_chars[i - 1].1)
                        && i >= 2
                        && h_chars[i - 2].1.is_ascii_alphanumeric()));
            let after_idx = i + n_chars.len();
            let after_ok = !needle_ends_word
                || after_idx >= h_chars.len()
                || (!h_chars[after_idx].1.is_ascii_alphanumeric()
                    && !(is_apostrophe(h_chars[after_idx].1)
                        && after_idx + 1 < h_chars.len()
                        && h_chars[after_idx + 1].1.is_ascii_alphanumeric()));
            if before_ok && after_ok {
                let start_byte = h_chars[i].0;
                let end_byte = if after_idx < h_chars.len() {
                    h_chars[after_idx].0
                } else {
                    haystack.len()
                };
                out.push_str(&haystack[last_byte..start_byte]);
                out.push(' ');
                last_byte = end_byte;
                i = after_idx;
                matched_any = true;
                continue;
            }
        }
        i += 1;
    }
    if !matched_any {
        return (haystack.to_string(), false);
    }
    out.push_str(&haystack[last_byte..]);
    (out, true)
}

/// 判断英文文本中是否出现带完整词边界的目标词或短语（首尾为 ASCII 字母数字时必须处在词边界，防止 `"as is"` 误匹配 `"was issued"` / `"has issues"`）。
fn contains_ascii_phrase(lower: &str, phrase: &str) -> bool {
    let bytes = lower.as_bytes();
    let pbytes = phrase.as_bytes();
    if pbytes.is_empty() || pbytes.len() > bytes.len() {
        return false;
    }
    let starts_alnum = pbytes[0].is_ascii_alphanumeric();
    let ends_alnum = pbytes[pbytes.len() - 1].is_ascii_alphanumeric();
    let mut start = 0usize;
    while let Some(pos) = lower[start..].find(phrase) {
        let abs = start + pos;
        let before_ok = !starts_alnum || abs == 0 || !bytes[abs - 1].is_ascii_alphanumeric();
        let after_ok = !ends_alnum || abs + pbytes.len() >= bytes.len() || !bytes[abs + pbytes.len()].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        start = abs + lower[abs..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

/// 检查原文外层是否明确要求区分大小写（如 `case-sensitive` / `区分大小写`）。
fn requires_exact_case(src_outer: &str) -> bool {
    let low = src_outer.to_ascii_lowercase();
    contains_ascii_phrase(&low, "case-sensitive")
        || contains_ascii_phrase(&low, "case sensitive")
        || src_outer.contains("区分大小写")
        || src_outer.contains("大文字と小文字を区別")
        || src_outer.contains("대소문자 구분")
}

/// 提取原文中某引号短语所在同句及紧邻分句的前后语境 `(before_clause, after_clause, before_sent, after_sent)`：
/// 既防止同块另一句的指令跨句串扰，也防止同一长句内通过并列连词/逗号/相邻引号相连的两个独立子句互相串扰
///（如 `The seller said "...", but type "ORDER RETURN" verbatim...` 或 `...not to copy the reply verbatim and wrote "..."`）。
fn extract_clause_context<'a>(
    src: &'a str,
    span_idx: usize,
    spans: &[(usize, usize, String)],
) -> (&'a str, &'a str, &'a str, &'a str) {
    let (span_start, span_end, _) = spans[span_idx];
    let is_period_break = |byte_idx: usize| -> bool {
        let after = &src[byte_idx + 1..];
        after.chars().next().map_or(true, |nc| {
            nc.is_whitespace() || (nc.is_alphabetic() && !is_latin_letter(nc))
        })
    };
    let mut sent_start = 0usize;
    for (idx, ch) in src[..span_start].char_indices() {
        if matches!(ch, '。' | '！' | '？' | '；' | '!' | '?' | ';' | '\n')
            || (ch == '.' && is_period_break(idx))
        {
            sent_start = idx + ch.len_utf8();
        }
    }
    let mut sent_end = src.len();
    for (rel_idx, ch) in src[span_end..].char_indices() {
        let abs = span_end + rel_idx;
        if matches!(ch, '。' | '！' | '？' | '；' | '!' | '?' | ';' | '\n')
            || (ch == '.' && is_period_break(abs))
        {
            sent_end = abs;
            break;
        }
    }
    let before_sent = src[sent_start..span_start].trim();
    let after_sent = src[span_end..sent_end].trim();

    let is_list_connector = |between: &str| -> bool {
        let low = between.trim().to_ascii_lowercase();
        matches!(
            low.as_str(),
            "" | "," | "，" | "、" | "/" | "&" | "and" | "or" | ", and" | ", or" | "和" | "或" | "与" | "與" | "及"
        )
    };

    // 1) 不跨越同句内由不同动词/从句支配的相邻引号短语；但若是纯列表并列（如 `"A" and "B"`、`"A", "B", and "C"`），允许跨过同级兄弟引号继承共享的前置/后置指令
    let mut clause_start = sent_start;
    let mut prev_i = span_idx;
    while prev_i > 0 && spans[prev_i - 1].1 > sent_start && spans[prev_i - 1].1 <= spans[prev_i].0 {
        let gap = &src[spans[prev_i - 1].1..spans[prev_i].0];
        if is_list_connector(gap) {
            prev_i -= 1;
        } else {
            clause_start = spans[prev_i - 1].1;
            break;
        }
    }
    let mut clause_end = sent_end;
    let mut next_i = span_idx;
    while next_i + 1 < spans.len() && spans[next_i + 1].0 >= spans[next_i].1 && spans[next_i + 1].0 < sent_end {
        let gap = &src[spans[next_i].1..spans[next_i + 1].0];
        if is_list_connector(gap) {
            next_i += 1;
        } else {
            clause_end = spans[next_i + 1].0;
            break;
        }
    }

    // 2) 在同句内再按并列分句连接词切分（如 `, but ` / `, while ` / ` and wrote ` / ` but type ` / `，但`）
    //    若跨过了纯并列兄弟引号（prev_i < span_idx），取首个兄弟引号之前的前置指令切片，避免把兄弟引号内容误当指令词
    let before_slice_end = spans[prev_i].0;
    let before_slice = &src[clause_start..before_slice_end];
    let before_low = before_slice.to_ascii_lowercase();
    let mut trim_before_offset = 0usize;
    for sep in [
        ", but ", ", while ", ", whereas ", ", however ", ", yet ", ", then ", "，但", "，并", "，並",
        "，而", "，然后", "，然後",
    ] {
        if let Some(pos) = before_low.rfind(sep) {
            let after_sep = pos + sep.len();
            if after_sep > trim_before_offset && before_slice.is_char_boundary(after_sep) {
                trim_before_offset = after_sep;
            }
        }
    }
    // 与 has_reporting_verb_before 全量对齐的分句切分动词列表，防止前一并列分句里的 `verbatim` 等指令泄漏至后一转述分句
    const CLAUSE_SPLIT_VERBS: &[&str] = &[
        "wrote", "said", "replied", "told", "described", "complained", "commented", "stated",
        "noted", "asked", "explained", "mentioned", "claimed", "posted", "reviewed", "messaged",
        "emailed", "texted", "responded", "type", "enter", "copy",
    ];
    for conj in [" and ", " but "] {
        for &verb in CLAUSE_SPLIT_VERBS {
            let pat = format!("{conj}{verb}");
            let mut search_from = 0usize;
            while let Some(rel) = before_low[search_from..].find(&pat) {
                let abs = search_from + rel;
                let verb_start = abs + conj.len();
                let verb_end = verb_start + verb.len();
                let after_ok = verb_end >= before_low.len()
                    || !before_low.as_bytes()[verb_end].is_ascii_alphanumeric();
                if after_ok && verb_start > trim_before_offset && before_slice.is_char_boundary(verb_start) {
                    trim_before_offset = verb_start;
                }
                search_from = abs + 1;
            }
        }
    }
    let before_clause = before_slice[trim_before_offset..].trim();

    let after_slice_start = spans[next_i].1;
    let after_slice = &src[after_slice_start..clause_end];
    let after_low = after_slice.to_ascii_lowercase();
    let mut trim_after_end = after_slice.len();
    for sep in [
        ", but ", ", while ", ", whereas ", ", however ", ", yet ", ", and ", "，但", "，并", "，並", "，而",
    ] {
        if let Some(pos) = after_low.find(sep) {
            if pos < trim_after_end && after_slice.is_char_boundary(pos) {
                trim_after_end = pos;
            }
        }
    }
    for conj in [" and ", " but "] {
        for &verb in CLAUSE_SPLIT_VERBS {
            let pat = format!("{conj}{verb}");
            let mut search_from = 0usize;
            while let Some(rel) = after_low[search_from..].find(&pat) {
                let abs = search_from + rel;
                let verb_end = abs + pat.len();
                let after_ok = verb_end >= after_low.len()
                    || !after_low.as_bytes()[verb_end].is_ascii_alphanumeric();
                if after_ok && abs < trim_after_end && after_slice.is_char_boundary(abs) {
                    trim_after_end = abs;
                    break;
                }
                search_from = abs + 1;
            }
        }
    }
    let after_clause = after_slice[..trim_after_end].trim();
    (before_clause, after_clause, before_sent, after_sent)
}

/// 检查分句内某个原样保留提示词是否被明确否定（如 `not to copy ... verbatim`、`do not ... verbatim`、`never ... as-is`、`不要逐字`）。
/// 绝不跨越逗号/分号边界（防 `If there is no warning, keep "..." unchanged` 或 `Without changing capitalization, preserve "..." verbatim` 被误判为否定），
/// 且枚举所有命中位置：只要存在至少一处未被否定的出现，即视为有效指令。
fn is_directive_negated_in_clause(clause: &str, cue_lower: &str) -> bool {
    if cue_lower.is_empty() {
        return false;
    }
    if ["不要逐字", "不要原样", "勿逐字", "勿原样", "不必逐字", "不必原样", "不用逐字", "不用原样"]
        .iter()
        .any(|n| clause.contains(n))
    {
        return true;
    }
    let low = clause.to_ascii_lowercase();
    let mut found_any = false;
    let mut all_negated = true;
    let mut start = 0usize;
    while let Some(rel) = low[start..].find(cue_lower) {
        let pos = start + rel;
        let end = pos + cue_lower.len();
        let before_ok = !cue_lower.as_bytes()[0].is_ascii_alphanumeric()
            || pos == 0
            || !low.as_bytes()[pos - 1].is_ascii_alphanumeric();
        let after_ok = !cue_lower.as_bytes()[cue_lower.len() - 1].is_ascii_alphanumeric()
            || end == low.len()
            || !low.as_bytes()[end].is_ascii_alphanumeric();
        if before_ok && after_ok {
            found_any = true;
            // 仅看当前逗号/分号/冒号子句内位于该提示词之前的词，绝不跨越逗号条件状语
            let sub_start = low[..pos]
                .char_indices()
                .rev()
                .find(|&(_, c)| matches!(c, ',' | ';' | ':' | '，' | '；' | '：'))
                .map_or(0, |(i, c)| i + c.len_utf8());
            let sub_prefix = &low[sub_start..pos];
            let tail_words: Vec<&str> = sub_prefix
                .split_whitespace()
                .rev()
                .take(9)
                .map(trim_token_punct)
                .collect();
            let has_verb_negator = tail_words.iter().any(|w| {
                matches!(
                    *w,
                    "not" | "never" | "don't" | "don’t" | "avoid" | "instead" | "rather" | "neither" | "nor"
                )
            });
            // `without` 仅在直接修饰原样动作（如 `without copying ... verbatim`）时视为否定，绝不误判 `without changing capitalization, preserve ... verbatim`
            let has_without_action = [
                "without copying",
                "without keeping",
                "without leaving",
                "without typing",
                "without entering",
                "without quoting",
                "without repeating",
                "without preserving",
            ]
            .iter()
            .any(|p| contains_ascii_phrase(sub_prefix, p));
            if !has_verb_negator && !has_without_action {
                all_negated = false;
                break;
            }
        }
        // 按 UTF-8 字符边界推进，杜绝多字节 cue（如 `逐字`/`原样`/`как есть`）落入字节中间引发 panic
        start = pos + low[pos..].chars().next().map_or(1, char::len_utf8);
    }
    found_any && all_negated
}

/// 是否包含显式不可覆写的「不翻译 / 逐字 / 区分大小写」最高优先级指令（排除被否定的 `not to ... verbatim` 与纯形容词状态描写 `the untranslated email`）。
fn has_unconditional_non_translate_directive(outer: &str) -> bool {
    let low = outer.to_ascii_lowercase();
    for cue in [
        "without translating",
        "do not translate",
        "don't translate",
        "don’t translate",
        "leave untranslated",
        "keep untranslated",
        "leave it untranslated",
        "keep it untranslated",
        "leave them untranslated",
        "keep them untranslated",
        "remain untranslated",
        "stay untranslated",
        "case-sensitive",
        "case sensitive",
        "sans traduire",
        "nicht übersetzen",
        "sin traducir",
        "без перевода",
    ] {
        if contains_ascii_phrase(&low, cue) {
            return true;
        }
    }
    if contains_ascii_phrase(&low, "verbatim") && !is_directive_negated_in_clause(outer, "verbatim") {
        return true;
    }
    if (contains_ascii_phrase(&low, "keep")
        || contains_ascii_phrase(&low, "leave")
        || contains_ascii_phrase(&low, "remain")
        || contains_ascii_phrase(&low, "stay"))
        && contains_ascii_phrase(&low, "in english")
        && !is_directive_negated_in_clause(outer, "in english")
    {
        return true;
    }
    for cjk_cue in [
        "不要翻译", "不翻译", "请勿翻译", "勿翻译", "无需翻译", "保留英文", "保留原文", "区分大小写",
        "翻訳せず", "翻訳しない", "大文字と小文字を区別", "번역하지", "대소문자",
    ] {
        if outer.contains(cjk_cue) {
            return true;
        }
    }
    false
}

/// 在排除普通转述/评价引语及否定指令后，检查同分句内是否包含**明确指向引号文本本身的强制原样保留指令**
///（如 `exact phrase/words/text/string/name/term/field/match`、`as-is`、`keep ... unchanged`、`exactly as printed/written/shown`、`逐字`、`原样输入/复制/保留`）；
/// 故意排除泛指其他名词的宽松表述（如 `enter the exact date for "Summer Sale"`、`sells "Vintage Denim" as is`、`海报按原样张贴`，这些改入 Optional）。
fn has_mandatory_literal_directive(outer: &str) -> bool {
    let low = outer.to_ascii_lowercase();
    for cue in [
        "as-is",
        "exact phrase",
        "exact words",
        "exact text",
        "exact string",
        "exact search",
        "exact name",
        "exact term",
        "exact field",
        "exact match",
        "exactly as printed",
        "exactly as written",
        "exactly as shown",
        "exactly as typed",
        "exactly as listed",
        "exactly as it appears",
        "exactly as they appear",
        "original slogan",
        "original name",
        "original text",
        "tel quel",
        "как есть",
    ] {
        if contains_ascii_phrase(&low, cue) && !is_directive_negated_in_clause(outer, cue) {
            return true;
        }
    }
    if (contains_ascii_phrase(&low, "keep")
        || contains_ascii_phrase(&low, "leave")
        || contains_ascii_phrase(&low, "preserve")
        || contains_ascii_phrase(&low, "retain"))
        && contains_ascii_phrase(&low, "unchanged")
        && !is_directive_negated_in_clause(outer, "unchanged")
    {
        return true;
    }
    if (contains_ascii_phrase(&low, "type")
        || contains_ascii_phrase(&low, "enter")
        || contains_ascii_phrase(&low, "copy")
        || contains_ascii_phrase(&low, "paste")
        || contains_ascii_phrase(&low, "input")
        || contains_ascii_phrase(&low, "spell")
        || contains_ascii_phrase(&low, "search"))
        && contains_ascii_phrase(&low, "exactly")
        && !is_directive_negated_in_clause(outer, "exactly")
    {
        return true;
    }
    for cjk_cue in [
        "逐字", "原名", "原名称", "原样输入", "原样键入", "原样复制", "原样保留", "原样写出",
        "原样抄写", "原样粘贴", "原樣輸入", "原樣鍵入", "原樣複製", "原樣保留",
        "そのまま入力", "そのままコピー", "そのまま残", "그대로 입력", "그대로 복사", "그대로 유지",
    ] {
        if outer.contains(cjk_cue) && !is_directive_negated_in_clause(outer, cjk_cue) {
            return true;
        }
    }
    false
}

/// 宽松字面语境提示（允许保留原文，同时也允许合法译成目标语，不因未逐字照抄而误判重试）。
fn has_optional_literal_directive(outer: &str) -> bool {
    let low = outer.to_ascii_lowercase();
    for cue in ["as is", "exactly as"] {
        if contains_ascii_phrase(&low, cue) && !is_directive_negated_in_clause(outer, cue) {
            return true;
        }
    }
    if (contains_ascii_phrase(&low, "match")
        || contains_ascii_phrase(&low, "type")
        || contains_ascii_phrase(&low, "enter")
        || contains_ascii_phrase(&low, "copy")
        || contains_ascii_phrase(&low, "paste")
        || contains_ascii_phrase(&low, "keep")
        || contains_ascii_phrase(&low, "leave")
        || contains_ascii_phrase(&low, "input")
        || contains_ascii_phrase(&low, "search")
        || contains_ascii_phrase(&low, "spell")
        || contains_ascii_phrase(&low, "write"))
        && (contains_ascii_phrase(&low, "exact") && !is_directive_negated_in_clause(outer, "exact"))
    {
        return true;
    }
    for cjk_cue in ["原样", "原樣", "そのまま", "그대로"] {
        if outer.contains(cjk_cue) && !is_directive_negated_in_clause(outer, cjk_cue) {
            return true;
        }
    }
    false
}

/// 引号前紧邻短语是否由普通转述/评价动词直接支配（如 `wrote`/`said`/`replied`/`told`/`described`/`complained`/`asked`）；
/// 若在转述动词与引号之间存在更靠近引号的直接操作/输入/界面动词（如 `The clerk asked me to type "..."` / `told us to click "..."`），则实际支配引号的是动作指令而非转述引语，不予否决。
fn has_reporting_verb_before(before_in_clause: &str) -> bool {
    let tail_words: Vec<String> = before_in_clause
        .split_whitespace()
        .rev()
        .take(6)
        .map(|w| trim_token_punct(w).to_ascii_lowercase())
        .collect();
    for w in &tail_words {
        // 反向扫描：先遇到更贴近引号的输入/复制/界面操作动词时，外层 `asked me to ...` / `told me to ...` 不再视为普通转述
        if matches!(
            w.as_str(),
            "type" | "retype" | "enter" | "re-enter" | "input" | "paste" | "copy"
                | "click" | "tap" | "press" | "select" | "choose"
                | "labeled" | "labelled" | "marked" | "titled" | "named" | "called"
        ) {
            return false;
        }
        if matches!(
            w.as_str(),
            "wrote" | "written" | "said" | "saying" | "says" | "replied" | "replying" | "replies"
                | "told" | "described" | "complained" | "complaining" | "commented" | "noted"
                | "asked" | "stated" | "stating" | "explained" | "mentioned" | "claimed"
                | "posted" | "reviewed" | "messaged" | "emailed" | "texted" | "responded"
        ) {
            return true;
        }
    }
    let cjk_tail: String = before_in_clause
        .chars()
        .rev()
        .take(16)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    if ["输入", "键入", "复制", "点击", "点选", "选择", "标有", "标为"]
        .iter()
        .any(|act| cjk_tail.ends_with(act))
    {
        return false;
    }
    for verb in ["写道", "写着", "说道", "说", "回复", "表示", "抱怨", "投诉", "评论", "描述", "告诉", "问道"] {
        if cjk_tail.contains(verb) {
            return true;
        }
    }
    false
}

/// 引号短语的字面保留语境分级：
/// - `None`：普通顾客评价/客服转述引语，必须翻译，严禁放行原文；
/// - `Optional`：界面控件/菜单名（如 `click the button labeled "..."`、`select "..." from the finance menu`）或一般键入提示，保留原文或译出均可接受；
/// - `Mandatory`：原文含明确强制原样指令（`verbatim`、`exactly as printed/written`、`without translating`、`keep ... unchanged`、`exact phrase/name`、`case-sensitive`、`原样`/`逐字`），译文必须逐字保留该串，若被译掉或漏项则应重试。
#[derive(Clone, Copy, PartialEq, Eq)]
enum LiteralContext {
    None,
    Optional,
    Mandatory,
}

/// `[R5-P1-2 / R6-P2-QUOTE]` 严格基于**原文同分句局部语境**判定该引号短语的字面保留级别。
fn classify_literal_context_for_span(
    before_in_clause: &str,
    after_in_clause: &str,
    sentence_outer: &str,
) -> LiteralContext {
    let combined = format!("{before_in_clause} {after_in_clause}");
    if has_unconditional_non_translate_directive(&combined) {
        return LiteralContext::Mandatory;
    }
    // 普通转述/评价/投诉引语直接否决（`asked me to type` 已在 has_reporting_verb_before 中让位给紧邻的 `type`）
    if has_reporting_verb_before(before_in_clause) {
        return LiteralContext::None;
    }
    if has_mandatory_literal_directive(&combined) {
        return LiteralContext::Mandatory;
    }
    if has_optional_literal_directive(&combined) {
        return LiteralContext::Optional;
    }
    let comb_low = combined.to_ascii_lowercase();
    for box_cue in [
        "search box",
        "confirmation box",
        "confirm deletion",
        "confirm the request",
        "exactement",
        "exactamente",
        "введите",
    ] {
        if contains_ascii_phrase(&comb_low, box_cue) {
            return LiteralContext::Optional;
        }
    }
    for cjk_box in ["搜索框", "确认框", "输入框", "文本框", "请输入", "请键入", "请复制", "入力してください", "입력하세요"] {
        if combined.contains(cjk_box) {
            return LiteralContext::Optional;
        }
    }
    // 仅检查引号**之前**紧邻的祈使/输入/界面操作动词
    let before_low = before_in_clause
        .trim_end_matches(|c: char| matches!(c, ':' | '：' | ',' | '，' | '-' | '—' | '–' | ' '))
        .to_ascii_lowercase();
    if before_low.is_empty() {
        return LiteralContext::None;
    }
    let raw_words: Vec<&str> = before_low.split_whitespace().collect();
    let words: Vec<String> = raw_words
        .iter()
        .map(|w| trim_token_punct(w).to_string())
        .collect();
    if words.is_empty() {
        return LiteralContext::None;
    }
    let is_imperative_prefix = |idx: usize| -> bool {
        if idx == 0 {
            return true;
        }
        if raw_words[idx].starts_with(|c: char| matches!(c, '(' | '（' | '[' | '【' | '—' | '–')) {
            return true;
        }
        if raw_words[idx - 1].ends_with(|c: char| matches!(c, ',' | ':' | '(' | '—' | '–' | '，' | '：')) {
            return true;
        }
        matches!(
            words[idx - 1].as_str(),
            "please" | "to" | "must" | "should" | "just" | "then" | "simply" | "now"
                | "always" | "only" | "can" | "will" | "and" | "or"
        )
    };
    let is_literal_obj_modifier = |w: &str| -> bool {
        matches!(
            w,
            "the" | "this" | "these" | "that" | "exact" | "following" | "same" | "above"
                | "below" | "phrase" | "text" | "words" | "word" | "string" | "message"
                | "code" | "value" | "term" | "terms" | "name" | "names" | "query" | "slogan"
                | "label" | "key" | "field" | "fields" | "header" | "column" | "command"
                | "sentence" | "confirmation" | "line" | "both" | "two" | "three" | "english"
                | "original" | "for" | "in" | "into" | "button" | "menu" | "option" | "tab"
                | "link" | "icon" | "item" | "checkbox" | "switch" | "toggle" | "labeled"
                | "labelled" | "marked" | "titled" | "named" | "called"
        )
    };
    let sent_low = sentence_outer.to_ascii_lowercase();
    let has_ui_noun_in_sent = [
        "button", "menu", "option", "tab", "link", "icon", "item", "interface", "ui",
        "toolbar", "sidebar", "dropdown", "dialog", "window", "screen", "panel", "settings",
        "checkbox", "switch", "toggle", "bar", "heading", "control",
    ]
    .iter()
    .any(|n| contains_ascii_phrase(&sent_low, n))
        || ["按钮", "菜单", "选项", "界面", "窗口", "对话框", "工具栏", "侧边栏", "标签页"]
            .iter()
            .any(|n| sentence_outer.contains(n));

    // 从引号紧前词反向最多看 5 个词，定位直接支配该引号的输入/复制/界面控件操作动词
    let scan_start = words.len().saturating_sub(6);
    for idx in (scan_start..words.len()).rev() {
        let w = words[idx].as_str();
        if w.is_empty() {
            continue;
        }
        let tail_ok = words[idx + 1..]
            .iter()
            .all(|tw| tw.is_empty() || is_literal_obj_modifier(tw.as_str()));
        if !tail_ok {
            break;
        }
        let is_enter = w == "enter" || w == "re-enter" || w == "input" || w == "paste" || w == "retype";
        let is_type_or_copy = (w == "type" || w == "copy") && is_imperative_prefix(idx);
        let is_search = w == "search" && (idx + 1 == words.len() || words[idx + 1] == "for");
        if is_enter || is_type_or_copy || is_search {
            return LiteralContext::Optional;
        }
        let is_ui_label_cue = matches!(w, "labeled" | "labelled" | "marked" | "titled" | "named" | "called")
            && idx + 1 == words.len()
            && has_ui_noun_in_sent;
        let is_ui_action = matches!(
            w,
            "click" | "tap" | "press" | "select" | "choose" | "open" | "check" | "uncheck"
                | "toggle" | "enable" | "disable"
        ) && has_ui_noun_in_sent;
        if is_ui_label_cue || is_ui_action {
            return LiteralContext::Optional;
        }
    }
    LiteralContext::None
}

/// `[R5-P2-2 / R6-P1-5]` 判断冒号前子句是否明确要求原样保留冒号后的无引号字段名/搜索词列表
///（严格词边界 + 否定守卫 + 排除形容词状态描写 `The untranslated email...:`、否定指令 `Do not copy ... verbatim:` 与零售语境 `Items sold as is:`/`请原样退回以下物品：`）。
fn has_explicit_colon_verbatim_cue(clause_prefix: &str) -> bool {
    let low = clause_prefix.to_ascii_lowercase();
    for cue in [
        "without translating",
        "do not translate",
        "don't translate",
        "don’t translate",
        "leave untranslated",
        "keep untranslated",
        "leave it untranslated",
        "keep it untranslated",
        "leave them untranslated",
        "keep them untranslated",
        "remain untranslated",
        "stay untranslated",
    ] {
        if contains_ascii_phrase(&low, cue) {
            return true;
        }
    }
    for cue in [
        "exact search",
        "exact name",
        "exact phrase",
        "exact term",
        "exact field",
        "exact words",
        "verbatim",
    ] {
        if contains_ascii_phrase(&low, cue) && !is_directive_negated_in_clause(clause_prefix, cue) {
            return true;
        }
    }
    let has_directive_verb = [
        "keep", "leave", "preserve", "retain", "copy", "type", "enter", "use", "include", "input",
    ]
    .iter()
    .any(|v| contains_ascii_phrase(&low, v));
    let has_literal_noun = [
        "field", "fields", "name", "names", "search term", "search terms", "keyword",
        "keywords", "key", "keys", "column", "columns", "header", "headers", "label",
        "labels", "code", "codes", "phrase", "phrases", "word", "words", "string",
        "strings", "tag", "tags", "query", "queries", "value", "values", "identifier",
        "identifiers", "parameter", "parameters", "text",
    ]
    .iter()
    .any(|n| contains_ascii_phrase(&low, n));
    // `"unchanged"` / `"as is"` / `"as-is"` 须同时搭配祈使动作与字段/词条名词且未被否定，排除 `The contract terms remain unchanged:` 与 `Items sold as is:`
    if contains_ascii_phrase(&low, "unchanged")
        && !is_directive_negated_in_clause(clause_prefix, "unchanged")
        && has_directive_verb
        && has_literal_noun
    {
        return true;
    }
    for as_is_cue in ["as-is", "as is"] {
        if contains_ascii_phrase(&low, as_is_cue)
            && !is_directive_negated_in_clause(clause_prefix, as_is_cue)
            && has_directive_verb
            && has_literal_noun
        {
            return true;
        }
    }
    for cjk_cue in [
        "逐字", "不要翻译", "不翻译", "请勿翻译", "勿翻译", "保留英文", "保留原文",
        "原样输入", "原样键入", "原样复制", "原样保留", "原样写出", "原样抄写",
        "原樣輸入", "原樣鍵入", "原樣複製", "原樣保留",
        "そのまま入力", "そのままコピー", "そのまま残", "그대로 입력", "그대로 복사", "그대로 유지",
    ] {
        if clause_prefix.contains(cjk_cue) && !is_directive_negated_in_clause(clause_prefix, cjk_cue) {
            return true;
        }
    }
    // 裸 `"原样"`/`"そのまま"`/`"그대로"` 须同句带字段/文本/搜索词或保留/复制/输入动作，排除 `请原样退回以下物品：`
    let has_cjk_text_cue = [
        "字段", "名称", "名稱", "搜索词", "搜索詞", "关键词", "關鍵詞", "词条", "詞條", "标签", "標籤",
        "保留", "复制", "複製", "输入", "輸入", "键入", "鍵入", "フィールド", "キーワード", "필드", "검색어",
    ]
    .iter()
    .any(|k| clause_prefix.contains(k));
    for loose_cjk in ["原样", "原樣", "そのまま", "그대로"] {
        if clause_prefix.contains(loose_cjk)
            && !is_directive_negated_in_clause(clause_prefix, loose_cjk)
            && has_cjk_text_cue
        {
            return true;
        }
    }
    false
}

/// 从冒号后拆出明确要求原样保留的无引号短字段名/搜索词（如 `delivery status and payment method`、`id, delivery status, and payment method`、`订单状态和支付方式`），
/// 反向扫描所有冒号（兼容 `Note: Keep both field names unchanged: ...`），仅接受 1..=6 个短名词项（每项 1..=4 词、无句读），不接受长句。
fn extract_unquoted_colon_literals(src: &str) -> Option<(usize, Vec<String>)> {
    let colons: Vec<(usize, usize)> = src
        .char_indices()
        .filter(|&(_, c)| c == ':' || c == '：')
        .map(|(i, c)| (i, c.len_utf8()))
        .collect();
    for &(colon_idx, colon_len) in colons.iter().rev() {
        // 仅检本冒号之前的最近子句（不跨越更早冒号或句号），避免无关前置说明串扰
        let clause_start = src[..colon_idx]
            .char_indices()
            .rev()
            .find(|&(_, c)| matches!(c, ':' | '：' | '。' | '！' | '？' | '；' | '!' | '?' | ';' | '\n'))
            .map_or(0, |(i, c)| i + c.len_utf8());
        let clause_prefix = src[clause_start..colon_idx].trim();
        let full_prefix = src[..colon_idx].trim();
        if full_prefix.is_empty() || !has_explicit_colon_verbatim_cue(clause_prefix) {
            continue;
        }
        let raw_suffix = src[colon_idx + colon_len..].trim();
        let suffix = raw_suffix.trim_end_matches(|c: char| matches!(c, '.' | '。' | '!' | '！'));
        if suffix.is_empty()
            || suffix
                .chars()
                .any(|c| matches!(c, '.' | '!' | '?' | ';' | ':' | '：' | '。' | '！' | '？' | '；' | '\n'))
        {
            continue;
        }
        // 统一将中英文列表分隔符换成 `\0` 再拆项（含大小写 `AND`/`OR`、`&`、全角逗号 `，`、顿号 `、`、空格/无空格中文 `和`/`或`）
        let norm_sep = suffix
            .replace(" and ", "\0")
            .replace(" AND ", "\0")
            .replace(" or ", "\0")
            .replace(" OR ", "\0")
            .replace(" & ", "\0")
            .replace(", ", "\0")
            .replace('、', "\0")
            .replace('，', "\0")
            .replace(" 和 ", "\0")
            .replace(" 或 ", "\0");
        let mut raw_pieces: Vec<String> = Vec::new();
        for piece in norm_sep.split('\0') {
            let p = piece.trim().trim_matches(|c: char| matches!(c, ',' | '，'));
            if p.is_empty() {
                continue;
            }
            // 无空格纯汉字列表（如 `订单状态和支付方式`）：两侧均有 >=2 汉字时按 `和`/`或` 拆开
            if !p.contains(' ') && p.chars().any(is_han_char) && (p.contains('和') || p.contains('或')) {
                let mut split_done = false;
                for sep_ch in ['和', '或'] {
                    if let Some(pos) = p.find(sep_ch) {
                        let left = p[..pos].trim();
                        let right = p[pos + sep_ch.len_utf8()..].trim();
                        if left.chars().filter(|&c| is_han_char(c)).count() >= 2
                            && right.chars().filter(|&c| is_han_char(c)).count() >= 2
                        {
                            raw_pieces.push(left.to_string());
                            raw_pieces.push(right.to_string());
                            split_done = true;
                            break;
                        }
                    }
                }
                if split_done {
                    continue;
                }
            }
            raw_pieces.push(p.to_string());
        }
        let mut terms = Vec::new();
        let mut ok = true;
        for t in raw_pieces {
            let low_t = t.to_ascii_lowercase();
            if matches!(low_t.as_str(), "and" | "or" | "the" | "a" | "an" | "of" | "to" | "in" | "for" | "和" | "或" | "与" | "與" | "及") {
                continue;
            }
            let wc = t.split_whitespace().count();
            let hist = script_histogram(&t);
            if wc == 0 || wc > 4 || (hist.latin < 2 && hist.han < 2 && hist.non_latin_foreign() < 2) {
                ok = false;
                break;
            }
            terms.push(t);
        }
        if ok && !terms.is_empty() && terms.len() <= 6 {
            return Some((colon_idx, terms));
        }
    }
    None
}

/// 检查跨脚本非拉丁译文外层是否残留未译英文正文或指令词，同时放行合法保留的品牌名/缩写（如 `GitHub`、`SQL`、`API`、`AWS`、`macOS`、`EGGKA`）。
fn outer_dst_has_untranslated_latin(
    src_outer: &str,
    outer_src_hist: &ScriptHistogram,
    dst_outer: &str,
    outer_dst_hist: &ScriptHistogram,
    target_code: &str,
) -> bool {
    if outer_dst_hist.latin == 0 {
        return false;
    }
    if has_untranslated_latin_span(src_outer, outer_src_hist, dst_outer, outer_dst_hist, target_code, false) {
        return true;
    }
    for (span, _, _, _) in extract_latin_spans_with_context(dst_outer) {
        for raw in span.split_whitespace() {
            let tok = trim_token_punct(raw);
            if tok.len() < 2 || !tok.chars().any(is_latin_letter) || is_technical_token(tok) {
                continue;
            }
            let all_lower = tok.chars().all(|c| !c.is_alphabetic() || c.is_lowercase());
            let low = tok.to_ascii_lowercase();
            let is_directive_word = matches!(
                low.as_str(),
                "enter" | "re-enter" | "type" | "retype" | "copy" | "paste" | "please" | "input"
                    | "keep" | "leave" | "confirm" | "exact" | "verbatim" | "unchanged"
                    | "without" | "translating" | "translate"
            );
            if all_lower || is_directive_word {
                return true;
            }
        }
    }
    false
}

/// 校验外层剥离后的原文与译文是否已把外层真实译入目标语种：
/// - 跨脚本允许短指令（如 `Enter "..."` → `请输入"..."` 或 `输入"..."`，放行外层合法品牌/缩写如 `GitHub`/`SQL`，拦截残余英文指令词与 `译文`/`翻译` 标签）；
/// - 同拉丁脚本对短指令（`4..15` 字母，如 `Enter "..."` → `Saisissez "..."` / `Geben Sie "..." ein.`）同样放行，同时拦截原语照抄或全英文改写。
fn outer_literal_shell_translated(src_outer: &str, dst_outer: &str, target_code: &str) -> bool {
    let outer_src_hist = script_histogram(src_outer);
    let outer_dst_hist = script_histogram(dst_outer);
    let target_is_latin = !matches!(
        target_code,
        "zh" | "zh-Hant" | "ja" | "ko" | "ru" | "uk" | "ar" | "he" | "th" | "hi" | "el"
    );
    let src_is_non_latin = outer_src_hist.han >= 2 || outer_src_hist.non_latin_foreign() >= 2;
    let cross_script = (!target_is_latin && outer_src_hist.latin >= 4 && outer_src_hist.count_for_target(target_code) == 0)
        || (target_is_latin && src_is_non_latin);

    let src_outer_substantial = if cross_script || (target_is_latin && !src_is_non_latin) {
        outer_src_hist.latin >= 4 || outer_src_hist.han >= 2 || outer_src_hist.non_latin_foreign() >= 2
    } else {
        outer_src_hist.han >= 4 || outer_src_hist.non_latin_foreign() >= 4
    };
    if !src_outer_substantial {
        return false;
    }

    let dst_outer_translated = if target_is_latin {
        if cross_script {
            outer_dst_hist.latin >= 4
                && outer_dst_hist.han == 0
                && outer_dst_hist.non_latin_foreign() == 0
                && !looks_like_untranslated_latin_prose(dst_outer, outer_dst_hist.accented_latin, target_code, true, false)
        } else if outer_src_hist.latin >= 16 {
            outer_dst_hist.latin >= 16
                && !looks_like_untranslated_latin_prose(dst_outer, outer_dst_hist.accented_latin, target_code, true, false)
        } else {
            // 短拉丁指令（如 `Enter "..."` → `Saisissez "..."` / `Escribe "..."` / `Geben Sie "..." ein.`）：
            // 当目标语不是英文时，防止英文同义改写（如 `Please enter` → `Please type`）绕过
            let dst_words = ordinary_latin_words(dst_outer);
            let only_en_directive_words = target_code != "en"
                && !dst_words.is_empty()
                && dst_words.iter().all(|w| {
                    matches!(
                        w.as_str(),
                        "enter" | "re-enter" | "type" | "retype" | "copy" | "paste" | "please"
                            | "input" | "write" | "keep" | "leave" | "exact" | "exactly"
                            | "phrase" | "text" | "words" | "word" | "string" | "here" | "below"
                            | "this" | "the" | "to" | "confirm" | "unchanged" | "without"
                            | "translating" | "do" | "not" | "don't" | "verbatim" | "in" | "box"
                            | "field" | "name" | "names" | "term" | "terms" | "search"
                    )
                });
            outer_dst_hist.latin >= 4
                && !only_en_directive_words
                && !looks_like_untranslated_latin_prose(dst_outer, outer_dst_hist.accented_latin, target_code, true, false)
        }
    } else if target_code == "ja" {
        if cross_script {
            (outer_dst_hist.kana >= 2 || outer_dst_hist.kana + outer_dst_hist.han >= 2)
                && !outer_dst_has_untranslated_latin(src_outer, &outer_src_hist, dst_outer, &outer_dst_hist, target_code)
        } else {
            outer_dst_hist.kana >= 2 || outer_dst_hist.kana + outer_dst_hist.han >= 4
        }
    } else if cross_script {
        let min_dst = if outer_src_hist.latin <= 12 { 2 } else { 3 };
        let pure_zh: String = dst_outer.chars().filter(|&c| is_han_char(c)).collect();
        let is_meta_label = matches!(target_code, "zh" | "zh-Hant")
            && matches!(pure_zh.as_str(), "译文" | "翻译" | "譯文" | "翻譯" | "原文" | "结果" | "結果" | "备注" | "提示");
        outer_dst_hist.count_for_target(target_code) >= min_dst
            && !outer_dst_has_untranslated_latin(src_outer, &outer_src_hist, dst_outer, &outer_dst_hist, target_code)
            && !is_meta_label
    } else {
        outer_dst_hist.count_for_target(target_code) >= 4
    };
    dst_outer_translated && !looks_like_echo(src_outer, dst_outer)
}

/// 当原文中带引号的字面短语（按同分句局部语境逐项校验）或冒号后明确要求原样保留的无引号字段/搜索词具备明确「原样输入/复制/不翻译/界面标签」语境、
/// 且译文已把外层正文真实译入目标语种时，对称剥离原文与译文中原样保留的该字面短语；
/// 当原文含强制逐字保留指令（`Mandatory` 引号或冒号字段清单）而译文遗漏或把必留项译成目标语时，返回 `missing_mandatory = true` 触发重试。
fn strip_source_quoted_literals(src: &str, dst: &str, target_code: &str) -> (String, String, bool, bool) {
    let mut cur_src = src.to_string();
    let mut cur_dst = dst.to_string();
    let mut stripped_any = false;
    let mut missing_mandatory = false;

    let spans = extract_source_quoted_spans(&cur_src);
    if !spans.is_empty() {
        // 整块外层若声明了 `case-sensitive`/`区分大小写`（即使在前一句如 `The confirmation is case-sensitive. Please type "..."`），对块内字面短语一律严格区分大小写
        let mut full_outer = String::with_capacity(cur_src.len());
        let mut c0 = 0usize;
        for (s, e, _) in &spans {
            if *s >= c0 {
                full_outer.push_str(&cur_src[c0..*s]);
                full_outer.push(' ');
                c0 = *e;
            }
        }
        full_outer.push_str(&cur_src[c0..]);
        let block_exact_case = requires_exact_case(&full_outer);
        // 逐个引号短语仅按其所在同分句的局部前后语境判断是否具原样保留语境（仅信原文，不信模型生成内容）
        let eligible: Vec<(usize, bool, bool)> = spans
            .iter()
            .enumerate()
            .filter_map(|(idx, _)| {
                let (before_clause, after_clause, before_sent, after_sent) =
                    extract_clause_context(&cur_src, idx, &spans);
                let sent_outer = format!("{before_sent} {after_sent}");
                let ctx = classify_literal_context_for_span(before_clause, after_clause, &sent_outer);
                match ctx {
                    LiteralContext::None => None,
                    LiteralContext::Optional | LiteralContext::Mandatory => {
                        let exact_case = block_exact_case
                            || requires_exact_case(before_clause)
                            || requires_exact_case(after_clause);
                        Some((idx, exact_case, ctx == LiteralContext::Mandatory))
                    }
                }
            })
            .collect();
        if !eligible.is_empty() {
            let mut order = eligible;
            order.sort_by(|&(a, _, _), &(b, _, _)| spans[b].2.len().cmp(&spans[a].2.len()));
            let mut dst_work = cur_dst.clone();
            let mut matched_span_indices = Vec::new();
            for (idx, exact_case, is_mandatory) in order {
                let needle = &spans[idx].2;
                let (mut next_dst, mut hit) = remove_verbatim_literal(&dst_work, needle, exact_case);
                // 美式英文习惯把句末 `.` / `,` 放在引号内（如 `Enter "I accept the terms and conditions."`），
                // 译入中文/欧陆语言时常移到引号外（`输入"I accept the terms and conditions"。`），允许去掉尾随 `.`/`,` 匹配
                if !hit && needle.ends_with(|c: char| matches!(c, '.' | ',')) {
                    let trimmed_needle = needle.trim_end_matches(|c: char| matches!(c, '.' | ','));
                    let th = script_histogram(trimmed_needle);
                    if th.latin >= 3 || th.han >= 2 || th.non_latin_foreign() >= 2 {
                        let (retry_dst, retry_hit) = remove_verbatim_literal(&dst_work, trimmed_needle, exact_case);
                        if retry_hit {
                            next_dst = retry_dst;
                            hit = true;
                        }
                    }
                }
                if hit {
                    dst_work = next_dst;
                    matched_span_indices.push(idx);
                } else if is_mandatory {
                    missing_mandatory = true;
                }
            }
            if !matched_span_indices.is_empty() {
                matched_span_indices.sort_unstable();
                let mut src_outer = String::with_capacity(cur_src.len());
                let mut cursor = 0usize;
                for idx in matched_span_indices {
                    let (s, e, _) = &spans[idx];
                    if *s >= cursor {
                        src_outer.push_str(&cur_src[cursor..*s]);
                        src_outer.push(' ');
                        cursor = *e;
                    }
                }
                src_outer.push_str(&cur_src[cursor..]);
                cur_src = src_outer.trim().to_string();
                cur_dst = dst_work.trim().to_string();
                stripped_any = true;
            }
        }
    }

    // [R5-P2-2 / R6-P2-FIELD] 无引号但冒号前明确要求原样保留字段名/搜索词：必须全部必留项均在译文中原样命中；
    // 若缺失任意一项或被全部翻译（如 `Keep both field names unchanged: delivery status and payment method.` 只留一项或全译成中文），直接标记 missing_mandatory 触发重试。
    if let Some((colon_idx, terms)) = extract_unquoted_colon_literals(&cur_src) {
        let prefix = cur_src[..colon_idx].trim();
        let exact_case = requires_exact_case(prefix);
        let mut sorted_terms = terms;
        sorted_terms.sort_by(|a, b| b.len().cmp(&a.len()));
        let mut dst_work = cur_dst.clone();
        let mut matched_all = 0usize;
        for term in &sorted_terms {
            let (next_dst, hit) = remove_verbatim_literal(&dst_work, term, exact_case);
            if hit {
                dst_work = next_dst;
                matched_all += 1;
            }
        }
        if matched_all == sorted_terms.len() {
            cur_src = prefix.to_string();
            cur_dst = dst_work.trim().to_string();
            stripped_any = true;
        } else {
            missing_mandatory = true;
        }
    }

    if missing_mandatory {
        return (src.to_string(), dst.to_string(), false, true);
    }
    if stripped_any && outer_literal_shell_translated(&cur_src, &cur_dst, target_code) {
        return (cur_src, cur_dst, true, false);
    }
    (src.to_string(), dst.to_string(), false, false)
}

/// 按中外文句读边界（含全角 `。！？；`、ASCII `!?;`、换行以及后跟空白/句尾/非拉丁字符的 ASCII `.`，不切 `v2.0`/`example.org`）切分句子，
/// 判断混排文本是否附带整句独立未译的纯拉丁正文（支持英前中后、中前英后、分号及韩/俄/阿/泰句点混排，同时保护句内嵌引文）。
fn has_independent_untranslated_latin_sentence(text: &str, target_code: &str) -> bool {
    let mut parts: Vec<&str> = Vec::new();
    let mut start = 0usize;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (idx, &(byte_i, ch)) in chars.iter().enumerate() {
        let is_hard_break = matches!(ch, '。' | '！' | '？' | '；' | '\n' | '!' | '?' | ';');
        let is_ascii_period_break = ch == '.' && {
            let next_c = chars.get(idx + 1).map(|&(_, c)| c);
            next_c.map_or(true, |nc| nc.is_whitespace() || (nc.is_alphabetic() && !is_latin_letter(nc)))
        };
        if is_hard_break || is_ascii_period_break {
            parts.push(&text[start..byte_i]);
            start = byte_i + ch.len_utf8();
        }
    }
    if start < text.len() {
        parts.push(&text[start..]);
    }

    let has_multiple_parts = parts.iter().filter(|p| !p.trim().is_empty()).count() >= 2;
    for part in parts {
        let seg = strip_leading_list_or_markdown_prefix(part.trim());
        if seg.is_empty() || looks_like_code_or_command(seg) {
            continue;
        }
        let ph = script_histogram(seg);
        if ph.han == 0 && ph.non_latin_foreign() == 0 {
            if ph.latin >= 20
                && looks_like_untranslated_latin_prose(seg, ph.accented_latin, target_code, false, false)
            {
                return true;
            }
            if has_multiple_parts && ph.latin >= 15 {
                let raw_toks = ordinary_latin_raw_tokens(seg);
                let total_ws = seg.split_whitespace().count();
                if raw_toks.len() == 3 && total_ws == 3 {
                    let span_lower = raw_toks
                        .iter()
                        .filter(|t| t.chars().all(|c| !c.is_alphabetic() || c.is_lowercase()))
                        .count();
                    let span_non_title_lower = raw_toks
                        .iter()
                        .filter(|t| {
                            t.chars().all(|c| !c.is_alphabetic() || c.is_lowercase())
                                && !TITLE_MINOR_WORDS.contains(&t.to_ascii_lowercase().as_str())
                        })
                        .count();
                    if span_lower >= 2 && span_non_title_lower >= 1 {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn count_shared_words(span_words: &[String], src_freq: &std::collections::HashMap<&str, usize>) -> (usize, usize) {
    let mut avail = src_freq.clone();
    let mut shared_words = 0usize;
    let mut shared_letters = 0usize;
    for w in span_words {
        if let Some(c) = avail.get_mut(w.as_str()) {
            if *c > 0 {
                *c -= 1;
                shared_words += 1;
                shared_letters += w.chars().filter(|ch| ch.is_alphabetic()).count();
            }
        }
    }
    (shared_words, shared_letters)
}

pub(super) fn is_han_char(ch: char) -> bool {
    let u = ch as u32;
    matches!(u, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x2FA1F)
}

fn is_kana_char(ch: char) -> bool {
    let u = ch as u32;
    matches!(u, 0x3041..=0x3096 | 0x30A1..=0x30FA | 0x31F0..=0x31FF | 0xFF66..=0xFF9F)
}

fn shared_han_count(src: &str, dst: &str) -> usize {
    let mut src_freq: std::collections::HashMap<char, usize> = std::collections::HashMap::new();
    for ch in src.chars().filter(|&c| is_han_char(c)) {
        *src_freq.entry(ch).or_insert(0) += 1;
    }
    let mut shared = 0usize;
    for ch in dst.chars().filter(|&c| is_han_char(c)) {
        if let Some(cnt) = src_freq.get_mut(&ch) {
            if *cnt > 0 {
                *cnt -= 1;
                shared += 1;
            }
        }
    }
    shared
}

/// 当译文外部已存在实质目标语正文时，剥离括号/引号/书名号内的简短原语注释或专名
///（如 `(广州黑田贸易有限公司)`、`“广州黑田贸易有限公司”`、`「東京大学医学部附属病院」`、`(大韓民國憲法)`），
/// 避免把合法保留原文名称的译文误判为未翻译；若内文含句读或超长（>16 非空白字符）则原样保留以便检出漏译。
fn strip_short_gloss_parens(text: &str, allow_strip: bool) -> String {
    if !allow_strip {
        return text.to_string();
    }
    let pairs: &[(char, char)] = &[
        ('(', ')'),
        ('（', '）'),
        ('《', '》'),
        ('「', '」'),
        ('『', '』'),
        ('“', '”'),
        ('"', '"'),
    ];
    let mut out = String::with_capacity(text.len());
    let mut chars = text.char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if let Some(&(open_ch, close_ch)) = pairs.iter().find(|&&(open_ch, _)| open_ch == ch) {
            let after_open = idx + ch.len_utf8();
            if let Some(close_rel) = text[after_open..].find(close_ch) {
                let inner = &text[after_open..after_open + close_rel];
                let inner_nonspace = inner.chars().filter(|c| !c.is_whitespace()).count();
                let has_sentence_punct = inner.chars().any(|c| {
                    matches!(c, '。' | '！' | '？' | '；' | '，' | '.' | '!' | '?' | ';' | ',' | '\n')
                });
                if inner_nonspace > 0 && inner_nonspace <= 16 && !has_sentence_punct {
                    let after_close = after_open + close_rel + close_ch.len_utf8();
                    out.push(' ');
                    while let Some(&(next_i, _)) = chars.peek() {
                        if next_i < after_close {
                            chars.next();
                        } else {
                            break;
                        }
                    }
                    continue;
                } else if open_ch == close_ch {
                    // [R4-P1-2] 对称直引号不满足剥离条件时也必须原样消费至闭引号之后，防止闭引号被误当下一对开引号吃掉未加引号的正文
                    let after_close = after_open + close_rel + close_ch.len_utf8();
                    out.push_str(&text[idx..after_close]);
                    while let Some(&(next_i, _)) = chars.peek() {
                        if next_i < after_close {
                            chars.next();
                        } else {
                            break;
                        }
                    }
                    continue;
                }
            }
        }
        out.push(ch);
    }
    out
}

/// 非拉丁目标语种（中/日/韩/俄/乌/阿/希/泰/印/希）下的拉丁正文未译检测：
/// 1) 混排截图中原本已显著属于目标语、仅含句内嵌引文的块原样保留时直接放行（规则 6），但句读之外附带整句未译拉丁正文仍检出；
/// 2) 译文未新增任何目标文字：覆盖原样回显、「用英文改写英文」整句未译、以及日/韩/非拉丁原文错译成英文的跨脚本错语回复；
/// 3) 译文已含部分目标文字（如加 `译文：`、只译开头/结尾、散落多处普通英文短语、独立 3 词未译尾句）：
///    按连续拉丁片段逐段及聚合核查，同时放行 Title Case 品牌名/书名、驼峰技术词、单词技术名词、反引号/括号内嵌 CLI、URL/路径与原文引号字面短语。
fn has_untranslated_latin_span(
    src_clean: &str,
    src_hist: &ScriptHistogram,
    dst_clean: &str,
    dst_hist: &ScriptHistogram,
    target_code: &str,
    is_echo: bool,
) -> bool {
    let src_t = src_hist.count_for_target(target_code);
    let dst_t = dst_hist.count_for_target(target_code);

    // 混排截图里原本就是目标语主导、仅夹带句内引文的块原样保持不变属合法行为（规则 6）；
    // 若在句读之外附带整句独立未译拉丁正文（如 `...信息。 Returns are accepted within thirty days.`），不得放行。
    if is_echo && src_t >= 8 && src_t * 2 >= src_hist.latin {
        if !has_independent_untranslated_latin_sentence(dst_clean, target_code) {
            return false;
        }
    }

    // 路径 1：译文未新增目标语种文字（原样照抄 / 仅夹 1–4 噪点字 / 整句改写为英文）
    if dst_t <= src_t && (dst_t == 0 || (dst_t <= 4 && dst_hist.latin >= dst_t * 6)) {
        if is_echo {
            return looks_like_untranslated_latin_prose(dst_clean, dst_hist.accented_latin, target_code, false, true);
        }
        if src_hist.latin >= 16
            && looks_like_untranslated_latin_prose(src_clean, src_hist.accented_latin, target_code, false, true)
            && looks_like_untranslated_latin_prose(dst_clean, dst_hist.accented_latin, target_code, false, true)
        {
            return true;
        }
    }
    // [R4-P2-3 / R4-P1-6 / R5-P2-4 / R6-P2-WRONGLANG] 跨脚本错语回复：非拉丁原文（日/韩/泰/阿/俄等，即使夹带英文品牌名如 `Apple Watch Series`）目标设为中文等非拉丁语种，
    // 模型返回整句拉丁正文（含 `译文：Please bring...` / `中文译文如下：The warranty for Apple Watch Series...` 前缀或半句已译 + 长段未译英文正文），
    // 剔除原文自带的品牌拉丁词后核验译文新引入的拉丁正文，既精准拦住带品牌名的英译错语，也绝不误伤只保留 `Apple Watch Series` 的正确中译。
    let src_non_latin = src_hist.han + src_hist.non_latin_foreign();
    if src_non_latin >= 6 && dst_hist.latin >= 16 {
        if dst_t == 0 || (dst_t <= 4 && dst_hist.latin >= dst_t * 6) {
            if looks_like_untranslated_latin_prose(dst_clean, dst_hist.accented_latin, target_code, false, false) {
                return true;
            }
        } else if dst_hist.latin >= 24
            && (src_hist.latin < 15
                || (src_non_latin * 3 >= src_hist.latin
                    && !looks_like_untranslated_latin_prose(src_clean, src_hist.accented_latin, target_code, false, false)))
        {
            for (raw_seg, _, _, is_bilingual_gloss) in extract_latin_spans_with_context(dst_clean) {
                if is_bilingual_gloss {
                    continue;
                }
                let seg = strip_leading_list_or_markdown_prefix(strip_matching_enclosure(
                    raw_seg
                        .trim()
                        .trim_start_matches(|c: char| matches!(c, ':' | '：' | '—' | '–' | '-' | '·' | '•' | '.' | ',' | ';'))
                        .trim(),
                ));
                if seg.is_empty() || looks_like_code_or_command(seg) {
                    continue;
                }
                let seg_new = if src_hist.latin > 0 {
                    strip_shared_source_latin_tokens(src_clean, seg)
                } else {
                    seg.to_string()
                };
                let sh = script_histogram(&seg_new);
                let sw = ordinary_latin_words(&seg_new);
                if sh.latin >= 20
                    && sw.len() >= 5
                    && (sh.latin >= dst_t * 3 || sw.len() >= 6)
                    && looks_like_untranslated_latin_prose(&seg_new, sh.accented_latin, target_code, false, false)
                {
                    return true;
                }
            }
        }
    }

    // 路径 2：译文带前缀、只译了一半、散落多个普通英文短语未译、或句读后残留完整 3 词未译英文句
    if src_hist.latin < 15 || dst_hist.latin < 15 {
        return false;
    }
    let src_words = ordinary_latin_words(src_clean);
    if src_words.len() < 3 {
        return false;
    }
    let mut src_freq: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for w in &src_words {
        *src_freq.entry(w.as_str()).or_insert(0) += 1;
    }
    // [R5-P2-3 / R5-P2-7] 按行统计原文纯小写普通词频与句首/行首大写词（仅排除原文句中首字母大写的品牌/专名如 `React`/`Tailwind`/`Ticket`/`Princess`）：
    // 即使模型在译文中把原文普通小写词改成了标题大写（`Bead Jewelry`）、首词大写（`Bead jewelry`），或原文位于句首/行首（`Bead jewelry is...` / `Painting kit is...`），仍能精准抓回。
    let mut src_proper_words: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut src_sent_start_words: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut src_lower_freq: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    {
        for line in src_clean.lines() {
            let mut at_sentence_start = true;
            for raw in line.split_whitespace() {
                let sub_tokens: Vec<&str> = if !raw.starts_with("--") && raw.contains("--") {
                    raw.split("--").collect()
                } else {
                    vec![raw]
                };
                for sub in sub_tokens {
                    let tok = trim_token_punct(sub);
                    if tok.is_empty() || is_technical_token(tok) {
                        continue;
                    }
                    let has_lower = tok.chars().any(char::is_lowercase);
                    let has_internal_upper = tok.chars().skip(1).any(char::is_uppercase);
                    if has_lower && has_internal_upper {
                        src_proper_words.insert(normalize_latin_word(tok));
                        continue;
                    }
                    if !tok.chars().any(is_latin_letter) {
                        continue;
                    }
                    let norm = normalize_latin_word(tok);
                    let is_all_lower = tok.chars().all(|c| !c.is_alphabetic() || c.is_lowercase());
                    if is_all_lower {
                        *src_lower_freq.entry(norm).or_insert(0) += 1;
                    } else if at_sentence_start {
                        src_sent_start_words.insert(norm);
                    } else {
                        src_proper_words.insert(norm);
                    }
                    at_sentence_start = false;
                }
                if raw.ends_with(|c: char| matches!(c, '.' | '!' | '?' | ':' | '•' | '·' | '—' | '–')) {
                    at_sentence_start = true;
                }
            }
        }
        for p in &src_proper_words {
            src_lower_freq.remove(p);
            src_sent_start_words.remove(p);
        }
    }

    let mut remaining_src_lower_freq = src_lower_freq;
    let mut scattered_spans = 0usize;
    let mut scattered_words = 0usize;
    let mut scattered_letters = 0usize;
    let mut long_gloss_exemptions = 0usize;

    for (raw_seg, independent_sent, in_parens, is_bilingual_gloss) in extract_latin_spans_with_context(dst_clean) {
        let stripped_lead = raw_seg
            .trim()
            .trim_start_matches(|c: char| {
                matches!(c, ':' | '：' | '—' | '–' | '-' | '·' | '•' | '.' | ',' | ';' | '!' | '?')
            })
            .trim();
        let trimmed_for_enclosure = if stripped_lead.starts_with('`')
            || stripped_lead.starts_with('(')
            || stripped_lead.starts_with('"')
            || stripped_lead.starts_with('\'')
        {
            stripped_lead.trim_end_matches(|c: char| matches!(c, '.' | ',' | ';' | '!' | '?'))
        } else {
            stripped_lead
        };
        let unwrapped = strip_matching_enclosure(trimmed_for_enclosure);
        let seg = strip_leading_list_or_markdown_prefix(unwrapped);
        if seg.is_empty() || looks_like_code_or_command(seg) {
            continue;
        }

        // [R4-P2-1 / R4-P2-9 / R5-P2-3 / R6-P2-GLOSS] 聚合多处散落的普通英文短语，同时对「完整目标语正文 + 实词名词后的单个商贸/技术名词术语括注（<=6 词、无从句谓语/代词）」放行；
        // 严禁放行连正文都未译的括号长句、含从句谓语的括号或动词/选择词后的漏译括号。
        let raw_toks = ordinary_latin_raw_tokens(seg);
        let seg_hist = script_histogram(seg);
        let is_valid_long_term_gloss = is_bilingual_gloss
            && long_gloss_exemptions == 0
            && raw_toks.len() >= 4
            && raw_toks.len() <= 6
            && seg_hist.latin <= 45
            && !seg.chars().any(|c| matches!(c, '.' | '!' | '?' | ';'))
            && dst_t >= 14
            && dst_t >= src_words.len()
            && raw_toks.len() * 100 < src_words.len() * 45
            && !raw_toks.iter().any(|t| {
                let low = t.to_ascii_lowercase();
                matches!(
                    low.as_str(),
                    "i" | "we" | "you" | "he" | "she" | "they" | "it" | "please"
                        | "is" | "are" | "was" | "were" | "be" | "been" | "being"
                        | "will" | "would" | "can" | "could" | "should" | "must" | "shall"
                        | "have" | "has" | "had" | "do" | "does" | "did"
                        | "don't" | "doesn't" | "didn't" | "won't" | "can't" | "isn't" | "aren't"
                        | "let" | "if" | "when" | "while" | "because" | "however" | "therefore"
                        | "although" | "unless" | "that" | "which" | "who"
                )
            });
        if is_valid_long_term_gloss {
            long_gloss_exemptions += 1;
            continue;
        }
        if raw_toks.len() >= 2 {
            let mut span_lower = 0usize;
            let mut span_non_title_lower = 0usize;
            for tok in &raw_toks {
                if tok.chars().all(|c| !c.is_alphabetic() || c.is_lowercase()) {
                    span_lower += 1;
                    let low_ascii = tok.to_ascii_lowercase();
                    if !TITLE_MINOR_WORDS.contains(&low_ascii.as_str()) {
                        span_non_title_lower += 1;
                    }
                }
            }
            let norm_words: Vec<String> = raw_toks.iter().map(|t| normalize_latin_word(t)).collect();
            if span_non_title_lower >= 1 && span_lower * 2 >= raw_toks.len() {
                // 独立分句边界上的完整 3 词未译英文句（如 `你明天可以领取订单。 Bring photo identification.` / `Bring photo identification. 你明天可以领取订单。` / `Read the instructions.` / 俄语后无句点）；不误杀句中收尾于 `。` 前的品牌短语（`支持 React server components。`）
                if !in_parens
                    && independent_sent
                    && raw_toks.len() == 3
                    && span_lower >= 2
                    && span_non_title_lower >= 1
                {
                    let (sw, sl) = count_shared_words(&norm_words, &src_freq);
                    if sw == 3 && sl >= 15 && sw * 10 >= src_words.len() * 3 {
                        return true;
                    }
                }
            }
            let exempt_bilingual_gloss = is_bilingual_gloss && raw_toks.len() <= 3;
            let all_tokens_were_lower_in_src = norm_words
                .iter()
                .all(|nw| remaining_src_lower_freq.get(nw.as_str()).copied().unwrap_or(0) > 0);
            let sent_start_tech_phrase = norm_words.len() >= 2
                && norm_words[1..].iter().any(|w| {
                    matches!(
                        w.as_str(),
                        "components" | "component" | "classes" | "class" | "hooks" | "props"
                            | "router" | "routing" | "middleware" | "plugins" | "plugin"
                            | "runtime" | "queries" | "endpoints" | "endpoint" | "schemas"
                            | "schema" | "headers" | "cookies" | "callbacks" | "workers"
                            | "containers" | "pipelines" | "modules" | "packages" | "libraries"
                            | "bindings" | "macros" | "generics" | "traits" | "closures"
                            | "streams" | "sockets" | "threads" | "buffers" | "caches"
                            | "utility" | "server" | "client" | "compiler" | "framework"
                    )
                });
            let sent_start_plus_lower = !all_tokens_were_lower_in_src
                && !sent_start_tech_phrase
                && norm_words.len() >= 2
                && src_sent_start_words.contains(norm_words[0].as_str())
                && norm_words[1..]
                    .iter()
                    .all(|nw| remaining_src_lower_freq.get(nw.as_str()).copied().unwrap_or(0) > 0);
            if !exempt_bilingual_gloss && (all_tokens_were_lower_in_src || sent_start_plus_lower) {
                let mut matched_w = 0usize;
                let mut matched_l = 0usize;
                for (wi, nw) in norm_words.iter().enumerate() {
                    if wi == 0 && sent_start_plus_lower {
                        matched_w += 1;
                        matched_l += nw.chars().filter(|ch| ch.is_alphabetic()).count();
                        continue;
                    }
                    if let Some(c) = remaining_src_lower_freq.get_mut(nw.as_str()) {
                        if *c > 0 {
                            *c -= 1;
                            matched_w += 1;
                            matched_l += nw.chars().filter(|ch| ch.is_alphabetic()).count();
                        }
                    }
                }
                if matched_w >= 2 {
                    scattered_spans += 1;
                    scattered_words += matched_w;
                    scattered_letters += matched_l;
                }
            }
        }

        if seg_hist.latin < 16 {
            continue;
        }
        if !looks_like_untranslated_latin_prose(seg, seg_hist.accented_latin, target_code, false, false) {
            continue;
        }
        let seg_words = ordinary_latin_words(seg);
        let (shared_words, shared_letters) = count_shared_words(&seg_words, &src_freq);
        if shared_words >= 4
            && shared_letters >= 18
            && (shared_words * 10 >= src_words.len() * 3 || (shared_words >= 5 && shared_letters >= 22))
        {
            return true;
        }
        // 带简短目标语前缀的整句英文改写（如 `译文： Our shop opens early tomorrow.` / `译文： Tomorrow our shop opens early. Take the box...`）
        let seg_letters: usize = seg_words
            .iter()
            .map(|w| w.chars().filter(|c| c.is_alphabetic()).count())
            .sum();
        let short_prefix_paraphrase =
            dst_t <= 4 && dst_t * 4 <= seg_letters && seg_words.len() >= 4 && seg_letters >= 16;
        let long_untranslated_paraphrase =
            seg_words.len() >= 8 && seg_letters >= 40 && dst_t * 3 <= seg_letters;
        if (short_prefix_paraphrase || long_untranslated_paraphrase)
            && looks_like_untranslated_latin_prose(src_clean, src_hist.accented_latin, target_code, false, true)
        {
            return true;
        }
    }
    if scattered_spans >= 2
        && scattered_words >= 4
        && scattered_letters >= 20
        && (scattered_words * 10 >= src_words.len() * 3 || scattered_words >= 6)
    {
        return true;
    }
    false
}

/// 检测目标语为日语时，译文是否为整句中文照抄或残留大段未译中文分句
///（保护纯汉字日语标题如 `個人情報保護方針`、`新製品発売記念特別価格実施中！` 及合法保留的日语官方汉字专名如 `東京大学医学部附属病院`）。
fn has_untranslated_chinese_for_ja(
    src_clean: &str,
    src_hist: &ScriptHistogram,
    dst_clean: &str,
    dst_hist: &ScriptHistogram,
    is_echo: bool,
) -> bool {
    if dst_hist.han < 6 {
        return false;
    }
    if dst_hist.kana == 0 {
        if lang::has_simp_chinese_only(dst_clean) {
            return true;
        }
        // 繁体旧字体与汉语独有日常句法（如 `本店今天不會開門`/`下雨就不會開門`/`本週日會休息`/`他在大學附近租了一間房`）仅在原文同样含汉字且存在实质重合时判未译中文，
        // 绝不误杀英→日合法旧字体专名（`慶應義塾大学病院`）、日本机构名（`國學院大學博物館`/`東京大学医学部附属病院`）或纯汉字日语标题（`個人情報保護方針`）
        if src_hist.han >= 2
            && (lang::has_trad_chinese_non_jp(dst_clean) || lang::has_chinese_syntax_for_ja(dst_clean))
            && (is_echo || shared_han_count(src_clean, dst_clean) >= 4)
        {
            return true;
        }
        if dst_hist.han >= 10 {
            // 中文独有全角逗号 `，` 直接表明中文句子
            if dst_clean.contains('，') {
                return true;
            }
            // 日语同样使用 `。！？；`：仅当原文同样含中文且存在高占比汉字重合（或实质回显）时才判漏译，保护正常纯汉字日语横幅/标题
            if dst_clean.chars().any(|c| matches!(c, '。' | '？' | '！' | '；'))
                && src_hist.han >= 6
                && (is_echo || {
                    let shared = shared_han_count(src_clean, dst_clean);
                    shared >= 8 && shared * 4 >= dst_hist.han * 3
                })
            {
                return true;
            }
        }
        return false;
    }
    if src_hist.han < 6 {
        return false;
    }
    // 外层已有充足日语假名（>=6）时，先剥离引号/括号内简短专名（`國學院大學博物館` 本身不再命中 `TRAD_NON_JP_HAN`，无需压低假名门槛，避免 3 假名包裹简体中文句绕过）
    let dst_work = strip_short_gloss_parens(dst_clean, dst_hist.kana >= 6);
    // 含假名时的部分漏译（只译首词、逗号半截漏译、或含简/繁非日语特征字的半截照抄）：
    // 按假名与中日文标点切出连续纯汉字片段逐段检查
    let mut start: Option<usize> = None;
    let mut spans: Vec<&str> = Vec::new();
    for (idx, ch) in dst_work.char_indices() {
        let is_break = is_kana_char(ch)
            || matches!(
                ch,
                '，' | '、' | '。' | '！' | '？' | '；' | '\n' | '（' | '）' | '「' | '」' | '『' | '』' | '《' | '》'
            );
        if is_break {
            if let Some(s) = start.take() {
                let seg = dst_work[s..idx].trim();
                if !seg.is_empty() {
                    spans.push(seg);
                }
            }
        } else if start.is_none() {
            start = Some(idx);
        }
    }
    if let Some(s) = start {
        let seg = dst_work[s..].trim();
        if !seg.is_empty() {
            spans.push(seg);
        }
    }
    for seg in spans {
        let sh = script_histogram(seg);
        if sh.kana != 0 || sh.han < 6 {
            continue;
        }
        let shared = shared_han_count(src_clean, seg);
        if (lang::has_simp_chinese_only(seg)
            || lang::has_trad_chinese_non_jp(seg)
            || lang::has_chinese_syntax_for_ja(seg))
            && shared >= 4
        {
            return true;
        }
        // 不含简/繁非日语特征字的纯通用汉字长段：保护 11–13 字日语官方专名（如 `東京大学医学部附属病院`，外层有充足假名），
        // 仅当超长且汉字段占比压倒外层假名（或外层几乎无假名）时判未译中文
        if (sh.han >= 14 && shared >= 12 && shared * 4 >= sh.han * 3 && (sh.han >= dst_hist.kana || dst_hist.kana < 6))
            || (dst_hist.kana < 4 && sh.han >= 10 && shared >= 9 && shared * 4 >= sh.han * 3)
        {
            return true;
        }
    }
    false
}

/// 在拉丁目标语的单个分句里找出连续命中源词表的原大小写词段，用于检出无句号单句内的半截漏译（如法语前半句 + 9 词英文后半句）。
fn has_contiguous_foreign_src_run(
    sent: &str,
    src_freq: &std::collections::HashMap<&str, usize>,
    target_code: &str,
) -> bool {
    let mut run_raw: Vec<&str> = Vec::new();
    let check_run = |tokens: &[&str]| -> bool {
        if tokens.len() < 5 {
            return false;
        }
        let joined = tokens.join(" ");
        let hist = script_histogram(&joined);
        hist.latin >= 20
            && looks_like_untranslated_latin_prose(&joined, hist.accented_latin, target_code, true, false)
    };
    for raw in sent.split_whitespace() {
        let tok = trim_token_punct(raw);
        let norm: String = tok
            .chars()
            .map(|c| match c {
                '’' | '‘' => '\'',
                '–' | '—' => '-',
                _ => c,
            })
            .flat_map(char::to_lowercase)
            .collect();
        if !tok.is_empty()
            && !is_technical_token(tok)
            && tok.chars().any(is_latin_letter)
            && src_freq.contains_key(norm.as_str())
        {
            run_raw.push(tok);
        } else {
            if check_run(&run_raw) {
                return true;
            }
            run_raw.clear();
        }
    }
    check_run(&run_raw)
}

/// 拉丁目标语（`en`/`fr`/`de`/`es` 等）下的拉丁→拉丁未译检测（覆盖原样回显、整句原语种改写、分句级及无句号单句内半截漏译）。
fn has_untranslated_foreign_latin_for_latin_target(
    src_clean: &str,
    src_hist: &ScriptHistogram,
    dst_clean: &str,
    dst_hist: &ScriptHistogram,
    target_code: &str,
    is_echo: bool,
) -> bool {
    if is_echo {
        return looks_like_untranslated_latin_prose(dst_clean, dst_hist.accented_latin, target_code, true, true);
    }
    if src_hist.latin < 16 || dst_hist.latin < 16 {
        return false;
    }
    // 整句原语种改写（原文与译文均明确检出非目标语种）
    if looks_like_untranslated_latin_prose(src_clean, src_hist.accented_latin, target_code, true, true)
        && looks_like_untranslated_latin_prose(dst_clean, dst_hist.accented_latin, target_code, true, true)
    {
        return true;
    }
    // 分句级与单句内半截漏译（如先译一句法文，后半句无句号原样保留英文）
    let src_words = ordinary_latin_words(src_clean);
    if src_words.len() < 4 {
        return false;
    }
    let mut src_freq: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for w in &src_words {
        *src_freq.entry(w.as_str()).or_insert(0) += 1;
    }
    for sent in dst_clean.split(['.', '!', '?', ';', '\n']) {
        let sent = strip_leading_list_or_markdown_prefix(sent.trim());
        if sent.is_empty() || looks_like_code_or_command(sent) {
            continue;
        }
        let sh = script_histogram(sent);
        if sh.latin < 16 {
            continue;
        }
        let sw = ordinary_latin_words(sent);
        let (shared_words, shared_letters) = count_shared_words(&sw, &src_freq);
        if shared_words >= 4 && shared_letters >= 18 {
            if looks_like_untranslated_latin_prose(sent, sh.accented_latin, target_code, true, false) {
                return true;
            }
            for clause in sent.split([',', ':', '—', '–']) {
                let clause = strip_leading_list_or_markdown_prefix(clause.trim());
                if clause.is_empty() || looks_like_code_or_command(clause) {
                    continue;
                }
                let ch = script_histogram(clause);
                if ch.latin < 16 {
                    continue;
                }
                let cw = ordinary_latin_words(clause);
                let (c_shared, c_letters) = count_shared_words(&cw, &src_freq);
                if c_shared >= 4
                    && c_letters >= 18
                    && looks_like_untranslated_latin_prose(clause, ch.accented_latin, target_code, true, false)
                {
                    return true;
                }
            }
            if has_contiguous_foreign_src_run(sent, &src_freq, target_code) {
                return true;
            }
        }
    }
    false
}

/// 当原文以非拉丁文字为主但夹带拉丁品牌/产品名（如 `支持 New Relic, Make, Find My...` 或无空格 `支持New Relic、Make、Find My和Apple Pay。`）时，
/// 在核查拉丁目标语译文是否错译为另一拉丁语种前，按拉丁片段边界剔除原文已有的拉丁品牌词，
/// 避免 `New`/`Make`/`Find`/`My` 等原样保留的产品名把法语译文 `Cet outil prend en charge New Relic, Make, Find My et Apple Pay.` 误判成英文。
fn strip_shared_source_latin_tokens(src: &str, dst: &str) -> String {
    let mut src_freq: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (span, _, _, _) in extract_latin_spans_with_context(src) {
        for w in ordinary_latin_words(span) {
            *src_freq.entry(w).or_insert(0) += 1;
        }
    }
    if src_freq.is_empty() {
        return dst.to_string();
    }
    let mut kept = Vec::new();
    for raw in dst.split_whitespace() {
        let tok = trim_token_punct(raw);
        let norm = normalize_latin_word(tok);
        if let Some(c) = src_freq.get_mut(norm.as_str()) {
            if *c > 0 {
                *c -= 1;
                continue;
            }
        }
        kept.push(raw);
    }
    kept.join(" ")
}

/// 判定非目标语种（汉字/他语非拉丁文字）在译文中是否存在显著未消解残留（兼容括号保留简短专名/引文与单个人名）。
fn has_untranslated_non_latin_residual(
    src_hist: &ScriptHistogram,
    dst_clean: &str,
    dst_target_count: usize,
    target_code: &str,
    target_is_latin: bool,
) -> bool {
    let allow_gloss_strip = if target_is_latin { dst_target_count >= 16 } else { dst_target_count >= 6 };
    let dst_no_gloss = strip_short_gloss_parens(dst_clean, allow_gloss_strip);
    let dst_ch = script_histogram(&dst_no_gloss);
    let dst_t = if target_is_latin {
        dst_ch.latin
    } else {
        dst_ch.count_for_target(target_code)
    };
    let han_residual = if matches!(target_code, "zh" | "zh-Hant" | "ja") {
        false
    } else {
        dst_ch.han >= 6
            && (if target_is_latin { dst_ch.han * 2 >= dst_t } else { dst_ch.han >= dst_t }
                || (src_hist.han >= 8 && dst_ch.han >= 8 && dst_ch.han * 10 >= src_hist.han * 3))
    };
    if han_residual {
        return true;
    }
    let dst_other = if target_is_latin {
        dst_ch.non_latin_foreign()
    } else {
        dst_ch.non_latin_other_than(target_code)
    };
    let src_other = if target_is_latin {
        src_hist.non_latin_foreign()
    } else {
        src_hist.non_latin_other_than(target_code)
    };
    let min_other = if matches!(target_code, "zh" | "zh-Hant") { 6 } else { 8 };
    let src_other_significant = src_other >= 12 && src_other * 2 >= src_hist.latin;
    dst_other >= min_other
        && (dst_other >= dst_t
            || (dst_other >= 8 && src_other_significant && dst_other * 10 >= src_other * 3))
}

/// `[R6-P2-LABEL / R6-P3-2 / R7-P2-2 / R8-A1]` 仅在译文已被压成「极短标签（<=2 词）+ 冒号 + 裸数值/日期」时使用的轻量主题标签识别。
#[derive(Debug, Default, Clone, Copy)]
struct ShortLabelTopics {
    refund: bool,
    shipping: bool,
    discount: bool,
    baggage: bool,
    meal: bool,
}

fn detect_short_label_topics(text: &str) -> ShortLabelTopics {
    let low = text.to_ascii_lowercase();
    let shipping = [
        "运费", "運費", "邮费", "郵費", "邮寄费", "郵寄費", "邮寄", "郵寄", "快递费", "快遞費",
        "配送费", "配送費", "物流费", "物流費",
    ]
    .iter()
    .any(|m| text.contains(m))
        || ["shipping", "postage", "freight", "delivery fee", "mail", "mailing"]
            .iter()
            .any(|m| contains_ascii_phrase(&low, m));
    let refund = [
        "退款", "退还", "退還", "退费", "退費", "可退", "必退", "应退", "應退",
    ]
    .iter()
    .any(|m| text.contains(m))
        || ["refund", "refunds", "refunded", "refundable"]
            .iter()
            .any(|m| contains_ascii_phrase(&low, m))
        || (!shipping && ["reimburse", "reimbursement"].iter().any(|m| contains_ascii_phrase(&low, m)));
    let discount = [
        "立减", "立減", "减免", "減免", "优惠", "優惠", "折扣", "打折", "立省", "节省", "節省",
    ]
    .iter()
    .any(|m| text.contains(m))
        || ["save", "saves", "saving", "discount", "discounts", "rebate"]
            .iter()
            .any(|m| contains_ascii_phrase(&low, m));
    let baggage = ["行李", "托运", "託運"].iter().any(|m| text.contains(m))
        || ["baggage", "luggage"].iter().any(|m| contains_ascii_phrase(&low, m));
    let meal = ["餐费", "餐費", "餐饮", "餐飲", "伙食", "用餐"].iter().any(|m| text.contains(m))
        || ["meal", "meals", "food", "dining"].iter().any(|m| contains_ascii_phrase(&low, m));
    ShortLabelTopics { refund, shipping, discount, baggage, meal }
}

/// `[R8-A1]` 仅在译文为「极短标签 + 冒号 + 裸数值」时识别原文是否含上下界约束（不对完整自然句做语义硬拦）。
fn detect_short_label_bounds(text: &str, low: &str) -> (bool, bool) {
    let upper = [
        "不得超过", "不得超過", "不超过", "不超過", "不高于", "不高於", "不大于", "不大於",
        "最多", "至多", "上限", "封顶", "封頂", "最高", "限购", "限購",
    ]
    .iter()
    .any(|m| text.contains(m))
        || [
            "must not exceed", "not exceed", "no more than", "no greater than",
            "at most", "up to", "maximum", "max", "cap", "capped", "limit",
        ]
        .iter()
        .any(|m| contains_ascii_phrase(low, m));
    let lower = [
        "不得低于", "不得低於", "不低于", "不低於", "不少于", "不少於", "不小于", "不小於",
        "至少", "最少", "下限", "最低",
    ]
    .iter()
    .any(|m| text.contains(m))
        || [
            "at least", "no less than", "not less than", "minimum", "min",
        ]
        .iter()
        .any(|m| contains_ascii_phrase(low, m));
    (upper, lower)
}

/// `[R8-QC-P1-2]` 查找标签分隔冒号（`'：'` 无条件匹配；ASCII `':'` 跳过两侧均为数字的时钟/比例如 `15:00`、`16:9`）。
fn find_label_colon(s: &str) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    for (idx, ch) in s.char_indices() {
        if ch == '：' {
            return Some((idx, ch.len_utf8()));
        }
        if ch == ':' {
            let between_digits = idx > 0
                && bytes[idx - 1].is_ascii_digit()
                && idx + 1 < bytes.len()
                && bytes[idx + 1].is_ascii_digit();
            if !between_digits {
                return Some((idx, 1));
            }
        }
    }
    None
}

/// `[R6-P2-LABEL / R6-P3-2 / R7-P2-2 / R8-A1]` 检测长条件/操作句或带否定/上下界约束短条款被模型删减成「极短正向/泛化标签 + 冒号 + 裸数值/日期」的极端截断回复
///（如 `只有在收到完整退货，并确认商品完好后，我们才会退还二十五美元五十美分。 → Refund: $25.50`、
/// `不可退还二十五美元五十美分。 → Refund: $25.50`、
/// `退款不得超过五十美元。 → Note: $50.`、`单笔退款上限为五十美元。 → Refund: $50.`、
/// `请在二〇二六年十一月二十八日以前将带签名的退款申请发送到服务台。 → Date: 11/28/2026`），
/// 同时放行短标签原文直译（`退款金额：五十美元。 → Refund amount: $50.`、`Order total: NT$1,000. → 订单总额：1,000 新台币。`）并精确核对其中的数值、币种与两位小数精度，
/// 以及无前置条件且主题准确的高信息密度费用标签（`退回商品所需支付的邮寄费用为十二美元。 → Return postage: $12.`、`旅客办理行李托运手续所需缴纳的费用为三十美元。 → Baggage fee: $30.`）。
fn is_long_prose_truncated_to_label_number(src: &str, src_hist: &ScriptHistogram, dst: &str) -> bool {
    let Some((colon_pos, sep_len)) = find_label_colon(dst) else {
        return false;
    };
    let label = dst[..colon_pos].trim();
    let val = dst[colon_pos + sep_len..].trim();
    if label.is_empty() || val.is_empty() || !is_bare_numeric_or_date_reply(val) {
        return false;
    }
    if label.chars().any(|c| matches!(c, '.' | '!' | '?' | ';' | ',' | '。' | '！' | '？' | '；' | '，')) {
        return false;
    }
    let lh = script_histogram(label);
    let l_words = label.split_whitespace().count();
    let label_is_tiny = l_words <= 2 && lh.latin <= 16 && lh.han <= 5 && lh.non_latin_foreign() <= 6;
    if !label_is_tiny {
        return false;
    }
    let lbl_low = label.to_ascii_lowercase();
    let is_generic_label = matches!(
        lbl_low.as_str(),
        "note" | "memo" | "remark" | "remarks" | "info" | "information" | "notice"
            | "date" | "time" | "amount" | "price" | "value" | "number" | "item" | "fee" | "cost"
    ) || matches!(label, "备注" | "備註" | "说明" | "說明" | "信息" | "日期" | "时间" | "数值" | "金额" | "费用");

    // 原文自身若也是「短标签：纯数值/日期」（如 `退款金额：五十美元。`、`Order total: NT$1,000.`）则不属于长句截断；
    // 但需确定性核对：① 具名标签不得退化为泛化占位词（`Note: $50.`）；② 冒号后的结构化数值、币种与两位小数精度必须一致（拦 `$500`/`€50`/`NT$1,000 → 1,000 美元`）。
    if let Some((src_colon, sc_len)) = find_label_colon(src) {
        let src_head_txt = src[..src_colon].trim();
        let src_head = script_histogram(src_head_txt);
        let src_tail = src[src_colon + sc_len..].trim();
        if src_head.han <= 6
            && src_head.latin <= 24
            && src_head.non_latin_foreign() <= 8
        {
            if let Some(src_expr) = parse_pure_numeric_or_date_expr(src_tail) {
                if let Some(dst_expr) = parse_pure_numeric_or_date_expr(val) {
                    if !src_expr.matches(&dst_expr)
                        || has_currency_two_to_one_decimal_truncation(src_tail, val)
                    {
                        return true;
                    }
                }
                let src_head_low = src_head_txt.to_ascii_lowercase();
                let src_head_is_generic = matches!(
                    src_head_low.as_str(),
                    "note" | "memo" | "remark" | "remarks" | "info" | "information" | "notice"
                        | "date" | "time" | "amount" | "price" | "value" | "number" | "item" | "fee" | "cost"
                ) || matches!(src_head_txt, "备注" | "備註" | "说明" | "說明" | "信息" | "日期" | "时间" | "数值" | "金额" | "费用");
                return is_generic_label && !src_head_is_generic;
            }
        }
    }

    let src_low = src.to_ascii_lowercase();
    let (src_upper, src_lower) = detect_short_label_bounds(src, &src_low);
    let src_has_neg_or_bound = src_upper
        || src_lower
        || [
            "不可", "不得", "不能", "请勿", "請勿", "不予", "严禁", "嚴禁",
            "必须", "必須", "须在", "須在",
        ]
        .iter()
        .any(|m| src.contains(m))
        || [
            "do not", "don't", "must not", "cannot", "can't", "non-refundable",
        ]
        .iter()
        .any(|m| contains_ascii_phrase(&src_low, m));

    let src_has_condition_or_action = [
        "只有", "如果", "若", "除非", "在", "以前", "之前", "之后", "以後", "之後",
        "才", "请", "請", "发送", "發送", "提交", "确认", "確認", "收到", "检查", "檢查",
    ]
    .iter()
    .any(|m| src.contains(m))
        || [
            "only after", "only if", "only when", "after we", "before", "unless", "if ",
            "please", "send", "submit", "receive", "check",
        ]
        .iter()
        .any(|m| contains_ascii_phrase(&src_low, m));

    let src_non_num_han = src
        .chars()
        .filter(|&c| {
            is_han_char(c)
                && !"零〇一二两兩三四五六七八九十百千万萬亿億兆负負正点點百分之年月日号號时時分秒元圆圓块塊角毛美元美分欧元歐英镑鎊日元韩韓港币幣人民币新台臺坡澳加拿利亚亞大西蘭兰纽紐瑞士法郎卢盧布比雷尔爾".contains(c)
        })
        .count();
    let src_non_num_latin_words = ordinary_latin_words(src)
        .into_iter()
        .filter(|w| parse_latin_word_integer(&[w.as_str()]).is_none() && !matches!(w.as_str(), "dollar" | "dollars" | "cent" | "cents" | "euro" | "euros" | "pound" | "pounds" | "percent" | "and" | "of"))
        .count();
    let src_non_num_foreign = src_hist.non_latin_foreign();

    // 1) 任何含否定或上下界约束的条款，若短标签为泛化词（如 `Note: $50.`）、未保留约束词、或把上限写成下限标签（如 `上限 → Minimum refund: $50.`），立即判定截断
    if src_has_neg_or_bound && (src_non_num_han >= 3 || src_non_num_latin_words >= 3) {
        if is_generic_label {
            return true;
        }
        let (lbl_upper, lbl_lower) = detect_short_label_bounds(label, &lbl_low);
        let lbl_keeps_neg_or_bound = lbl_upper
            || lbl_lower
            || [
                "不", "勿", "限", "少", "超", "至", "禁", "须", "須", "必", "前", "最",
            ]
            .iter()
            .any(|m| label.contains(m))
            || [
                "not", "no", "non", "non-refundable", "limit", "max", "maximum", "min", "minimum",
                "cap", "capped", "before", "until", "must",
            ]
            .iter()
            .any(|m| contains_ascii_phrase(&lbl_low, m));
        if !lbl_keeps_neg_or_bound {
            return true;
        }
        if (src_upper && !src_lower && lbl_lower && !lbl_upper)
            || (src_lower && !src_upper && lbl_upper && !lbl_lower)
        {
            return true;
        }
    }

    // 1b) `[QC-P2-4]` 具名交易主题句（含退款/运费/折扣/行李/餐费，如 `每笔订单退款金额为五十美元。`）被压成泛化占位标签（`Note: $50.` / `Memo: $50.`），一律拦截
    if is_generic_label && (src_non_num_han >= 4 || src_non_num_latin_words >= 4) {
        let st = detect_short_label_topics(src);
        if st.refund || st.shipping || st.discount || st.baggage || st.meal {
            return true;
        }
    }

    // 2) 长正文被压缩为极短标签时：若原文含前提条件/动作，或标签为泛化占位词，或源文与标签主题无重合，则判定丢正文截断；
    //    若原文仅为无条件/无界限的单一费用陈述且标签精准保留主题与金额（如 `退回商品所需支付的邮寄费用为十二美元。 → Return postage: $12.`、`旅客办理行李托运手续所需缴纳的费用为三十美元。 → Baggage fee: $30.`），则放行。
    if src_non_num_han >= 12 || (src_non_num_latin_words >= 10 && src_hist.latin >= 45) || src_non_num_foreign >= 14 {
        if src_has_condition_or_action || is_generic_label {
            return true;
        }
        let st = detect_short_label_topics(src);
        let lt = detect_short_label_topics(label);
        let topic_matched = (st.shipping && lt.shipping)
            || (st.baggage && lt.baggage)
            || (st.meal && lt.meal);
        if !topic_matched {
            return true;
        }
    }
    false
}

/// 保守判定：模型返回的一块文字是否明显属于「本应翻译却未译出」的正文（覆盖原样照抄、加前缀、只译首尾、整句原语种改写）。
/// 宁可放过短标签、代码、SQL、CLI、URL、文件路径、数字电话与 Title Case 品牌专名，绝不把合法原样保留或合理夹带品牌/代码/网址的译文误判为失败。
/// 识别小选区里常见的极短「数字 + 单位/标签」准确直译（如 `2 years → 2年`、`3 months → 3月`、
/// `100 points / Score: 95 / Rating 4.8 → 100分 / 95分 / 4.8分`、`No. 5 / Size 38 → 5号 / 38号`、`No. 1 → #1`、`3 pieces → 3块`），
/// 防止 `dst_is_bare_num` 把合法短译误拒为 `Why::Untranslated`；严格要求：
/// 1) 源文为 ≤3 词原子表达且不含任何商业条款/限定/否定词、货币符号、百分号、斜杠费率、负号或比较符；
/// 2) 原译两端唯一数值按严格千分位/小数精确字符串相等（不经 f64 丢精度），且单位语义组一一对应。
fn is_valid_short_numeric_unit_translation(src: &str, dst: &str, target_code: &str) -> bool {
    let src_t = src.trim();
    let dst_t = dst.trim();
    if src_t.is_empty() || dst_t.is_empty() || src_t.chars().count() > 32 || dst_t.chars().count() > 24 {
        return false;
    }
    let has_forbidden_sym = |s: &str| {
        s.chars().any(|c| {
            matches!(
                c,
                '$' | '€' | '£' | '¥' | '￥' | '₩' | '₽' | '₹' | '%' | '/' | '<' | '>' | '≤' | '≥' | '±' | '≠' | '~'
            )
        })
    };
    if has_forbidden_sym(src_t) || has_forbidden_sym(dst_t) {
        return false;
    }

    // 严格提取单个数值（支持可选负号、前导 `.5`、严格三位逗号千分位 `1,000`），并归一化为精确十进制串（杜绝 f64 精度丢失与 `1,5`/`38,40` 误合并）
    let extract_strict_numbers = |s: &str| -> Option<Vec<(bool, String, String)>> {
        let chars: Vec<char> = s.chars().collect();
        let mut out = Vec::new();
        let mut i = 0usize;
        while i < chars.len() {
            let c = chars[i];
            let starts_signed = matches!(c, '-' | '−')
                && chars
                    .get(i + 1)
                    .is_some_and(|n| n.is_ascii_digit() || (*n == '.' && chars.get(i + 2).is_some_and(|d| d.is_ascii_digit())));
            let starts_dot = c == '.'
                && (i == 0 || !chars[i - 1].is_ascii_alphabetic())
                && chars.get(i + 1).is_some_and(|n| n.is_ascii_digit());
            if starts_signed || starts_dot || c.is_ascii_digit() {
                let mut neg = false;
                if starts_signed {
                    neg = true;
                    i += 1;
                }
                let start = i;
                while i < chars.len() && (chars[i].is_ascii_digit() || matches!(chars[i], '.' | ',')) {
                    i += 1;
                }
                let raw: String = chars[start..i].iter().collect();
                let raw = raw.trim_end_matches(['.', ',']);
                if raw.is_empty() || raw.matches('.').count() > 1 {
                    return None;
                }
                let (int_part, frac_part) = match raw.split_once('.') {
                    Some((ip, fp)) => (ip, fp),
                    None => (raw, ""),
                };
                if frac_part.contains(',') {
                    return None;
                }
                let clean_int = if int_part.contains(',') {
                    let groups: Vec<&str> = int_part.split(',').collect();
                    if groups.len() < 2
                        || groups[0].is_empty()
                        || groups[0].len() > 3
                        || !groups[0].chars().all(|ch| ch.is_ascii_digit())
                        || !groups[1..].iter().all(|g| g.len() == 3 && g.chars().all(|ch| ch.is_ascii_digit()))
                    {
                        return None;
                    }
                    groups.concat()
                } else {
                    if !int_part.chars().all(|ch| ch.is_ascii_digit()) {
                        return None;
                    }
                    int_part.to_string()
                };
                if !frac_part.chars().all(|ch| ch.is_ascii_digit()) {
                    return None;
                }
                if clean_int.is_empty() && frac_part.is_empty() {
                    return None;
                }
                let norm_int = clean_int.trim_start_matches('0');
                let norm_int = if norm_int.is_empty() { "0".to_string() } else { norm_int.to_string() };
                let norm_frac = frac_part.trim_end_matches('0').to_string();
                let is_zero = norm_int == "0" && norm_frac.is_empty();
                out.push((neg && !is_zero, norm_int, norm_frac));
                continue;
            }
            // 孤立负号（如 `Score: - 5`）直接拒收，避免吞掉负号
            if matches!(c, '-' | '−') {
                return None;
            }
            i += 1;
        }
        Some(out)
    };

    let (Some(src_nums), Some(dst_nums)) = (extract_strict_numbers(src_t), extract_strict_numbers(dst_t)) else {
        return false;
    };
    if src_nums.len() != 1 || dst_nums.len() != 1 || src_nums[0] != dst_nums[0] {
        return false;
    }

    let is_num_tok = |tok: &str| {
        tok.chars().any(|c| c.is_ascii_digit())
            && tok
                .chars()
                .all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '#' | '-' | '−'))
    };

    let src_lower = src_t.to_ascii_lowercase();
    let mut tokens: Vec<&str> = Vec::new();
    for raw_tok in src_lower
        .split(|c: char| c.is_whitespace() || matches!(c, ':' | '：'))
        .map(|t| t.trim_matches(|c: char| matches!(c, ',' | ';' | '!' | '?' | '(' | ')' | '[' | ']' | '"')))
        .filter(|t| !t.is_empty())
    {
        if is_num_tok(raw_tok) || !raw_tok.chars().any(|c| c.is_ascii_digit()) {
            tokens.push(raw_tok);
            continue;
        }
        // 支持无空格紧贴的短数字+单位徽章（如 `No.5` / `No.1` / `No5` / `size38` / `2yr` / `3mo` / `5pts` / `3pcs`）
        let bytes = raw_tok.as_bytes();
        let split_attached = if bytes[0].is_ascii_alphabetic() {
            let mut idx = 0usize;
            while idx < bytes.len() && bytes[idx].is_ascii_alphabetic() {
                idx += 1;
            }
            if idx < bytes.len() && bytes[idx] == b'.' {
                idx += 1;
            }
            if idx < bytes.len()
                && (bytes[idx].is_ascii_digit() || matches!(bytes[idx], b'#' | b'-'))
                && is_num_tok(&raw_tok[idx..])
            {
                Some((&raw_tok[..idx], &raw_tok[idx..]))
            } else {
                None
            }
        } else {
            let mut idx = 0usize;
            while idx < bytes.len()
                && (bytes[idx].is_ascii_digit() || matches!(bytes[idx], b'.' | b',' | b'#' | b'-'))
            {
                idx += 1;
            }
            if idx > 0
                && idx < bytes.len()
                && !matches!(bytes[idx - 1], b'.' | b',')
                && is_num_tok(&raw_tok[..idx])
            {
                let suffix = &raw_tok[idx..];
                let suffix_body = suffix.strip_suffix('.').unwrap_or(suffix);
                if !suffix_body.is_empty() && suffix_body.bytes().all(|b| b.is_ascii_alphabetic()) {
                    Some((&raw_tok[..idx], suffix))
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some((a, b)) = split_attached {
            tokens.push(a);
            tokens.push(b);
        } else {
            tokens.push(raw_tok);
        }
    }
    if tokens.is_empty() || tokens.len() > 3 {
        return false;
    }

    for &tok in &tokens {
        let bare = tok.trim_end_matches('.');
        if matches!(
            bare,
            "not"
                | "non"
                | "never"
                | "without"
                | "free"
                | "off"
                | "discount"
                | "refund"
                | "limit"
                | "max"
                | "min"
                | "up"
                | "within"
                | "under"
                | "over"
                | "above"
                | "below"
                | "least"
                | "most"
                | "more"
                | "less"
                | "only"
                | "each"
                | "per"
                | "buy"
                | "save"
                | "spend"
                | "order"
                | "shipping"
                | "note"
                | "total"
        ) {
            return false;
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ShortUnitGroup {
        Year,
        Month,
        Point,
        Score,
        NumberOrSize,
        Piece,
        People,
        Star,
        Device,
    }

    // 裸词 `no`（不带句点）只允许紧挨在数字前且无其它单位词（如 `No 5` / `No5`）；`No size 38` / `No item 5` / `No people 2` 属于否定，必须拦截
    let mut non_num_tokens = Vec::new();
    for (idx, &tok) in tokens.iter().enumerate() {
        if is_num_tok(tok) {
            continue;
        }
        non_num_tokens.push((idx, tok));
    }
    if non_num_tokens.is_empty() {
        return false;
    }
    if non_num_tokens.iter().any(|&(_, tok)| tok == "no") {
        if non_num_tokens.len() != 1 {
            return false;
        }
        let no_idx = non_num_tokens[0].0;
        if !tokens.get(no_idx + 1).is_some_and(|next| is_num_tok(next)) {
            return false;
        }
    }

    let mut src_group: Option<ShortUnitGroup> = None;
    for &(_, tok) in &non_num_tokens {
        let g = match tok {
            "year" | "years" | "yr" | "yrs" | "yr." | "yrs." => Some(ShortUnitGroup::Year),
            "month" | "months" | "mo" | "mos" | "mo." | "mos." => Some(ShortUnitGroup::Month),
            "point" | "points" | "pt" | "pts" | "pt." | "pts." => Some(ShortUnitGroup::Point),
            "score" | "rating" => Some(ShortUnitGroup::Score),
            "no." | "no" | "number" | "size" | "item" | "rank" => Some(ShortUnitGroup::NumberOrSize),
            "piece" | "pieces" | "pc" | "pcs" | "pc." | "pcs." | "block" | "blocks" | "slice" | "slices" => {
                Some(ShortUnitGroup::Piece)
            }
            "person" | "people" | "user" | "users" | "member" | "members" | "guest" | "guests" => {
                Some(ShortUnitGroup::People)
            }
            "star" | "stars" => Some(ShortUnitGroup::Star),
            "device" | "devices" | "machine" | "machines" | "unit" | "units" => Some(ShortUnitGroup::Device),
            _ => None,
        };
        let g = match g {
            Some(g) => g,
            None => return false,
        };
        if let Some(prev) = src_group {
            if prev != g {
                return false;
            }
        } else {
            src_group = Some(g);
        }
    }
    let Some(group) = src_group else {
        return false;
    };

    let dst_rest: String = dst_t
        .chars()
        .filter(|c| !c.is_ascii_digit() && !matches!(c, '.' | ',' | ' ' | '\t' | '-' | '−'))
        .collect();
    match (target_code, group) {
        ("zh" | "zh-Hant", ShortUnitGroup::Year) => matches!(dst_rest.as_str(), "年" | "周年" | "週年"),
        ("zh" | "zh-Hant", ShortUnitGroup::Month) => matches!(dst_rest.as_str(), "月" | "个月" | "個月"),
        ("zh" | "zh-Hant", ShortUnitGroup::Point) => matches!(dst_rest.as_str(), "分" | "点" | "點" | "积分" | "積分"),
        ("zh" | "zh-Hant", ShortUnitGroup::Score) => matches!(dst_rest.as_str(), "分" | "积分" | "積分" | "评分" | "評分"),
        ("zh" | "zh-Hant", ShortUnitGroup::NumberOrSize) => {
            matches!(dst_rest.as_str(), "号" | "號" | "第号" | "第號" | "码" | "碼" | "#")
        }
        ("zh" | "zh-Hant", ShortUnitGroup::Piece) => matches!(dst_rest.as_str(), "块" | "塊" | "件" | "片" | "个" | "個"),
        ("zh" | "zh-Hant", ShortUnitGroup::People) => matches!(dst_rest.as_str(), "人" | "位" | "名"),
        ("zh" | "zh-Hant", ShortUnitGroup::Star) => matches!(dst_rest.as_str(), "星" | "颗星" | "顆星"),
        ("zh" | "zh-Hant", ShortUnitGroup::Device) => matches!(dst_rest.as_str(), "台" | "臺" | "部" | "件"),
        (_, ShortUnitGroup::NumberOrSize) => dst_rest == "#",
        _ => false,
    }
}

pub(super) fn is_untranslated_prose(source: &str, translated: &str, target_code: &str) -> bool {
    let raw_trimmed = source.trim();
    if raw_trimmed.is_empty() || is_whole_line_url_or_path(raw_trimmed) {
        return false;
    }
    let trimmed = strip_leading_list_or_markdown_prefix(raw_trimmed);
    if trimmed.is_empty() || is_whole_line_url_or_path(trimmed) {
        return false;
    }
    // 纯结构化数值/比较符单元格（如 `<30 days`、`<=12.5%`、`> $50`）即使含 ASCII `<`/`>`/`=` 也不得被 `looks_like_code_or_command` 提前豁免
    if parse_pure_numeric_or_date_expr(trimmed).is_none()
        && (looks_like_code_or_command(raw_trimmed) || looks_like_code_or_command(trimmed))
    {
        return false;
    }
    let dst_trimmed = strip_leading_list_or_markdown_prefix(translated.trim());
    if dst_trimmed.is_empty() {
        return false;
    }
    let is_echo = looks_like_echo(source, translated);
    // 剥离正文内嵌 URL / 文件路径 / 邮箱后再计脚本直方图，确保含中文或西里尔路径的合法 URL 不污染语种判断
    let src_no_url = strip_urls_and_paths(trimmed);
    let dst_no_url = strip_urls_and_paths(dst_trimmed);
    if src_no_url.is_empty() {
        return false;
    }
    let src_no_url_hist = script_histogram(&src_no_url);
    let dst_no_url_hist = script_histogram(&dst_no_url);
    // [R5-P2-1 / R6-P1-2 / R7-P1-2 / R7-P2-1 / R8-A1] 严格按结构化语法校验纯数值/比较符/公差/日期/时间/币种/复合报价表达：
    // 1) 若原译两端均解析为纯结构化表达（含 `≤12.5%` ↔ `不超过 12.5%`、`不得超过百分之二十三点五` ↔ `≤23.5%` ↔ `Must not exceed 23.5%`、
    //    `一千五百克` ↔ `1.5 kg`、`九十分钟` ↔ `1.5 hours`、`十四天` ↔ `2 weeks`、`人民币壹佰贰拾叁元肆角伍分` ↔ `CNY 123.45`、`$12.13 -10%`），
    //    则必须精确匹配比较符、符号、值（含合法量纲换算）与币种；
    // 2) 原文不含任何字母（纯数字/符号/复合报价格如 `≤12.5%`、`±0.5%`、`$12.13 -10%`）时，绝不盲目放行被篡改方向、数量级或丢折扣的回复；
    // 3) 任何含商业条款/限定词的原文若被删成孤立数字/金额/日期，或被截成极短错误/泛化标签，触发重试；不对完整自然句做脆弱的交易语义硬拦。
    let src_no_url_letters = src_no_url_hist.han + src_no_url_hist.latin + src_no_url_hist.non_latin_foreign();
    let dst_no_url_letters = dst_no_url_hist.han + dst_no_url_hist.latin + dst_no_url_hist.non_latin_foreign();
    let src_expr_opt = parse_pure_numeric_or_date_expr(&src_no_url);
    let dst_expr_opt = parse_pure_numeric_or_date_expr(&dst_no_url);
    let dst_is_bare_num = dst_no_url_letters == 0 || is_bare_numeric_or_date_reply(&dst_no_url);
    if let (Some(src_expr), Some(dst_expr)) = (src_expr_opt.as_ref(), dst_expr_opt.as_ref()) {
        if dst_no_url_letters > 0 && bare_numeric_reply_wrong_script(&dst_no_url, &dst_no_url_hist, target_code, is_echo) {
            return true;
        }
        if !src_expr.matches(dst_expr) {
            return true;
        }
        // `[QC-P1-2]` 按独立数值片段逐段校验币值 2→1 小数位截断（拦 `$12.50 → $12.5`、`A$12.50 → A$12.5`、`$12.50-10% → $12.5-10%`，不误杀 `$12.50 -10.5%` 原样回显及 `$50.00 → $50`）
        if has_currency_two_to_one_decimal_truncation(&src_no_url, &dst_no_url) {
            return true;
        }
        // 数值与比较符完全匹配：若译文是裸数字/符号，或确为目标语种脚本（防止 `Must not exceed 23.5%` 译中文原样回显），直接放行
        let dst_matches_target_script = match target_code {
            "zh" | "zh-Hant" => dst_no_url_hist.han > 0 && dst_no_url_hist.latin == 0,
            "ja" => (dst_no_url_hist.kana > 0 || dst_no_url_hist.han > 0) && dst_no_url_hist.latin == 0,
            "en" => dst_no_url_hist.latin > 0 && dst_no_url_hist.han == 0 && dst_no_url_hist.non_latin_foreign() == 0,
            _ => dst_is_bare_num,
        };
        if dst_is_bare_num || dst_matches_target_script {
            return false;
        }
    }
    if dst_is_bare_num {
        if dst_no_url_letters > 0 && bare_numeric_reply_wrong_script(&dst_no_url, &dst_no_url_hist, target_code, is_echo) {
            return true;
        }
        if src_no_url_letters == 0 {
            // 原文为无字母纯数值/符号/复合报价：若原文能结构化解析但译文不能解析（如删折扣或乱码），或关键符号/数字被改写，一律拒收
            if src_expr_opt.is_some() {
                return true;
            }
            let norm_sym = |s: &str| -> String {
                s.chars()
                    .filter(|c| !c.is_whitespace())
                    .map(|c| if c == '−' { '-' } else { c })
                    .collect()
            };
            return norm_sym(&src_no_url) != norm_sym(&dst_no_url);
        }
        if src_expr_opt.is_some() {
            return true;
        }
        if is_echo && is_bare_numeric_or_date_reply(&src_no_url) {
            return false;
        }
        if is_valid_short_numeric_unit_translation(&src_no_url, &dst_no_url, target_code) {
            return false;
        }
        return true;
    }
    if is_long_prose_truncated_to_label_number(&src_no_url, &src_no_url_hist, &dst_no_url) {
        return true;
    }
    // [R4-P1-2 / R4-P2-3 / R6-P2-QUOTE / R6-P2-FIELD] 原文中明确加引号的字面短语或冒号必留字段按同分句局部语境校验；
    // 若必留字面短语/字段被漏掉或译成目标语则直接触发重试。
    let (src_clean, dst_clean, stripped_literals, missing_mandatory_literal) =
        strip_source_quoted_literals(&src_no_url, &dst_no_url, target_code);
    if missing_mandatory_literal {
        return true;
    }
    let is_echo = if stripped_literals { false } else { is_echo };
    let src_hist = script_histogram(&src_clean);
    let dst_hist = script_histogram(&dst_clean);
    match target_code {
        "zh" | "zh-Hant" => {
            // 混排截图中原本就是中文主导（仅引用少量外文词）且原样保持的块，直接放行
            let src_already_zh = is_echo
                && src_hist.han >= 8
                && {
                    let d = lang::detect(&src_clean);
                    d.confident && d.lang.is_some_and(|l| l.code == "zh")
                };
            if !src_already_zh
                && has_untranslated_non_latin_residual(&src_hist, &dst_clean, dst_hist.han, target_code, false)
            {
                return true;
            }
            has_untranslated_latin_span(&src_clean, &src_hist, &dst_clean, &dst_hist, target_code, is_echo)
        }
        "en" => {
            if has_untranslated_non_latin_residual(&src_hist, &dst_clean, dst_hist.latin, target_code, true) {
                return true;
            }
            // [P2-3 / R4-P1-6 / R4-R2-P2] 已通过上方的非拉丁残余检查（允许保留简短引号专名或 5–7 字地名如 `Москва`/`上海市浦东`）：
            // 剔除简短引号专名与原文自带拉丁品牌名后，检查剩余译文是否被高置信识别为另一拉丁语种
            if src_hist.han >= 2 || src_hist.non_latin_foreign() >= 2 {
                let dst_no_gloss = strip_short_gloss_parens(&dst_clean, dst_hist.latin >= 16);
                let dst_only_new = strip_shared_source_latin_tokens(&src_clean, &dst_no_gloss);
                let nh = script_histogram(&dst_only_new);
                if nh.latin >= 16
                    && looks_like_untranslated_latin_prose(&dst_only_new, nh.accented_latin, target_code, true, false)
                {
                    return true;
                }
                if src_hist.latin < 16
                    || !looks_like_untranslated_latin_prose(&src_clean, src_hist.accented_latin, target_code, false, false)
                {
                    return false;
                }
            }
            has_untranslated_foreign_latin_for_latin_target(
                &src_clean,
                &src_hist,
                &dst_clean,
                &dst_hist,
                target_code,
                is_echo,
            )
        }
        "ja" => {
            if has_untranslated_chinese_for_ja(&src_clean, &src_hist, &dst_clean, &dst_hist, is_echo) {
                return true;
            }
            if has_untranslated_non_latin_residual(&src_hist, &dst_clean, dst_hist.kana + dst_hist.han, target_code, false)
            {
                return true;
            }
            has_untranslated_latin_span(&src_clean, &src_hist, &dst_clean, &dst_hist, target_code, is_echo)
        }
        "ru" | "uk" => {
            // [R2-P3-2 / R3-P1-1] 仅当原文确为实质西里尔正文（>=8 且不劣于拉丁字母数，且确属另一西里尔语或原样回显）时，
            // 检查译文整句及分句是否仍为另一西里尔语，绝不误杀英文译俄语时保留的 2 词乌克兰语标语或含西里尔路径 URL
            let other_cyrillic = if target_code == "ru" { "uk" } else { "ru" };
            let src_is_other_cyrillic = src_hist.cyrillic >= 8
                && src_hist.cyrillic >= src_hist.latin
                && {
                    let sd = lang::detect(&src_clean);
                    sd.confident && sd.lang.is_some_and(|l| l.code == other_cyrillic)
                };
            if dst_hist.cyrillic >= 8 && (src_is_other_cyrillic || (is_echo && src_hist.cyrillic >= src_hist.latin)) {
                let detected = lang::detect(&dst_clean);
                if detected.confident && detected.lang.is_some_and(|l| l.code == other_cyrillic) {
                    return true;
                }
                // 分句级俄↔乌半截漏译（如前半句译成目标西里尔语，后半句原样照抄源西里尔语）
                if src_is_other_cyrillic {
                    let src_cyr_words = normalized_word_tokens(&normalize_for_echo(&src_clean));
                    let mut src_freq: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
                    for w in &src_cyr_words {
                        *src_freq.entry(w.as_str()).or_insert(0) += 1;
                    }
                    for clause in dst_clean.split(['.', '!', '?', ';', '\n']) {
                        let clause = clause.trim();
                        if script_histogram(clause).cyrillic < 8 {
                            continue;
                        }
                        let cw = normalized_word_tokens(&normalize_for_echo(clause));
                        let (shared, _) = count_shared_words(&cw, &src_freq);
                        if shared >= 3 {
                            let cd = lang::detect(clause);
                            if cd.confident && cd.lang.is_some_and(|l| l.code == other_cyrillic) {
                                return true;
                            }
                        }
                    }
                }
            }
            if has_untranslated_non_latin_residual(&src_hist, &dst_clean, dst_hist.cyrillic, target_code, false) {
                return true;
            }
            has_untranslated_latin_span(&src_clean, &src_hist, &dst_clean, &dst_hist, target_code, is_echo)
        }
        "ko" | "ar" | "he" | "th" | "hi" | "el" => {
            if has_untranslated_non_latin_residual(
                &src_hist,
                &dst_clean,
                dst_hist.count_for_target(target_code),
                target_code,
                false,
            ) {
                return true;
            }
            has_untranslated_latin_span(&src_clean, &src_hist, &dst_clean, &dst_hist, target_code, is_echo)
        }
        // 其余 10 种拉丁语系目标语（fr/de/es/pt/it/nl/pl/tr/vi/id）
        _ => {
            if has_untranslated_non_latin_residual(&src_hist, &dst_clean, dst_hist.latin, target_code, true) {
                return true;
            }
            // [P2-3 / R4-P1-6 / R4-R2-P2] 已通过上方的非拉丁残余检查（允许保留简短引号专名或 5–7 字地名如 `Москва`/`上海市浦东`）：
            // 剔除简短引号专名与原文自带拉丁品牌名后，检查剩余译文是否被高置信识别为另一拉丁语种
            if src_hist.han >= 2 || src_hist.non_latin_foreign() >= 2 {
                let dst_no_gloss = strip_short_gloss_parens(&dst_clean, dst_hist.latin >= 16);
                let dst_only_new = strip_shared_source_latin_tokens(&src_clean, &dst_no_gloss);
                let nh = script_histogram(&dst_only_new);
                if nh.latin >= 16
                    && looks_like_untranslated_latin_prose(&dst_only_new, nh.accented_latin, target_code, true, false)
                {
                    return true;
                }
                if src_hist.latin < 16
                    || !looks_like_untranslated_latin_prose(&src_clean, src_hist.accented_latin, target_code, false, false)
                {
                    return false;
                }
            }
            has_untranslated_foreign_latin_for_latin_target(
                &src_clean,
                &src_hist,
                &dst_clean,
                &dst_hist,
                target_code,
                is_echo,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::{apply_previews, protocol, Block};

    fn plain_block(text: &str) -> Block {
        Block { text: text.into(), ..Default::default() }
    }

    #[test]
    fn is_untranslated_prose_catches_verbatim_prose_echoes_without_flagging_code_or_brands() {
        // 1) 真实英文/多语正文原样返回给中文目标：必须检出（含货币 $、分号、Markdown 标题/引用及无重音欧语）
        for prose in [
            "Thanks, that helps. Here are ideas tailored to two girls, 6 and 14.",
            "A LEGO Friends set, or a building set with a story like a bakery, vet clinic, or treehouse",
            "A unicorn, dinosaur, or animal plush she can pick out herself",
            "A craft kit like bead jewelry, a sticker-by-number set, or a painting kit",
            "A play kitchen accessory set or a toy doctor kit, if she likes pretend play",
            "A novel series she's into, or a popular book she hasn't read yet",
            "A girls' night or spa-style gift set, with bath bombs, face masks, and cozy socks,",
            "characters, I can narrow these down further. A rough budget would help too.",
            "A rough budget of $20–$30 would help.",
            "Thanks; it helps a lot",
            "# Gift ideas for two girls, 6 and 14",
            "> A craft kit like bead jewelry, a sticker-by-number set",
            "Please visit https://example.com to finish setting up your account.",
            "PLEASE RESTART YOUR COMPUTER TO APPLY UPDATES",
            "UPDATE YOUR COMPUTER TO APPLY SECURITY PATCHES",
            "SELECT THE ITEMS YOU WANT TO KEEP",
            "CREATE A NEW ACCOUNT TO GET STARTED",
            "DELETE ALL FILES BEFORE YOU CONTINUE",
            "Les paramètres de notification seront enregistrés automatiquement.",
            "Nous allons enregistrer vos choix automatiquement.",
            "Bitte starten Sie Ihren Computer neu, um die Aktualisierungen anzuwenden.",
            "Por favor reinicia tu computadora para aplicar todos los cambios ahora.",
            "設定とプライバシーの項目を確認してください",
            "Настройки уведомлений обновлены успешно",
        ] {
            assert!(
                is_untranslated_prose(prose, prose, "zh"),
                "译成中文时原样照抄的正文必须检出：{prose}"
            );
        }

        // 1b) [P1-5] 去掉行首项目符号、直引号变弯引号、增删末尾标点、修 1 个 OCR 错字的实质回显必须照样拦截
        for (src, dst) in [
            (
                "• A craft kit like bead jewelry, a sticker-by-number set, or a painting kit",
                "A craft kit like bead jewelry, a sticker-by-number set, or a painting kit",
            ),
            (
                "A novel series she's into, or a popular book she hasn't read yet",
                "A novel series she’s into, or a popular book she hasn’t read yet",
            ),
            (
                "A girls' night or spa-style gift set, with bath bombs, face masks, and cozy socks,",
                "A girls' night or spa-style gift set, with bath bombs, face masks, and cozy socks.",
            ),
            (
                "A popuIar book she hasn't read yet",
                "A popular book she hasn't read yet",
            ),
        ] {
            assert!(
                is_untranslated_prose(src, dst, "zh"),
                "[P1-5] 实质原文回显必须检出：src={src:?} dst={dst:?}"
            );
        }

        // 2) [P1-6] 合法保留原文的内容（常见代码、SQL、无 $ 的 CLI、含 .me/.in URL 日志、Title Case 专有名词、短标签、已含中文）：绝不误报
        for keep in [
            "Visual Studio Code Enterprise Edition",
            "League of Legends World Championship",
            "The Lord of the Rings",
            "Pirates of the Caribbean",
            "Microsoft Office for the Web",
            "Beauty and the Beast",
            "Apple MacBook Pro M4 Max",
            "Open Settings",
            "import React from \"react\"",
            "from pathlib import Path",
            "from collections import defaultdict",
            "for item in collection:",
            "if not isinstance(value, str):",
            "impl Display for Error",
            "SELECT name FROM users WHERE active IS TRUE",
            "SELECT id, name FROM users WHERE active IS NOT NULL ORDER BY created",
            "git commit -m \"update docs for the release\"",
            "INFO worker pool started http://api.me/v1/health",
            "INFO worker pool started /Users/the/with/for/report.log",
            "INFO worker pool started www.example.com/the/with/for",
            "cargo test --locked",
            "npm run build && cargo test",
            "git push origin main",
            "$ curl -X POST https://api.example.com/v1/chat",
            "⌘+Shift+P",
            "foo_bar_baz(x) -> Result<i32, Error>",
            "https://github.com/cpcboy/TranslateApp/releases/latest",
            "/Users/eggkaclaw/Desktop/company/report.html",
            "她 already 喜欢的品牌",
            "2026-11-27 12:30:00",
        ] {
            assert!(
                !is_untranslated_prose(keep, keep, "zh"),
                "合法保留原文的项绝不能误判为漏译：{keep}"
            );
        }

        // 3) 真实译文（哪怕漏翻 1 个英文词）不误判为整块原样回显
        assert!(!is_untranslated_prose(
            "A unicorn, dinosaur, or animal plush she can pick out herself",
            "她可以自己挑选的独角兽、恐龙或动物毛绒玩具",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Hair, skincare, or makeup items from a brand she already likes",
            "她 already 喜欢的品牌的发饰、护肤品或化妆品",
            "zh"
        ));

        // 4) 译成英文时：原样返回中文长句必须检出，英文原句不检出
        assert!(is_untranslated_prose(
            "请在系统设置里打开屏幕录制权限并重启应用",
            "请在系统设置里打开屏幕录制权限并重启应用",
            "en"
        ));
        assert!(!is_untranslated_prose("设置", "设置", "en"));
        assert!(!is_untranslated_prose(
            "Here are ideas tailored to two girls.",
            "Here are ideas tailored to two girls.",
            "en"
        ));

        // 5) [P3-3] 译成日文：英文长句（即便含全角中点 ・）原样返回检出，真日文不误判
        assert!(is_untranslated_prose(
            "Here are ideas ・ tailored to two girls, 6 and 14.",
            "Here are ideas ・ tailored to two girls, 6 and 14.",
            "ja"
        ));
        assert!(!is_untranslated_prose("設定とプライバシーを確認", "設定とプライバシーを確認", "ja"));

        // 5b) [R2-P1-1] 含大量英文专词且已完整译完的句子（词重合率 >= 75%，但译文本身已无未译原文）：绝不误报
        assert!(!is_untranslated_prose(
            "支持 React, Vue, Svelte, Angular, Next, Nuxt, Vite, Astro, Remix, Solid 等前端框架",
            "Supports React, Vue, Svelte, Angular, Next, Nuxt, Vite, Astro, Remix, Solid frontend frameworks",
            "en"
        ));
        assert!(!is_untranslated_prose(
            "Поддержка React, Vue, Svelte, Angular, Next, Nuxt, Vite, Astro, Remix, Solid",
            "Supports React, Vue, Svelte, Angular, Next, Nuxt, Vite, Astro, Remix, Solid",
            "en"
        ));
        assert!(!is_untranslated_prose(
            "Поддержка React, Vue, Svelte, Angular, Next, Nuxt, Vite, Astro, Remix, Solid",
            "React, Vue, Svelte, Angular, Next, Nuxt, Vite, Astro, Remix, Solid 対応",
            "ja"
        ));
        assert!(!is_untranslated_prose(
            "支持 React, Vue, Svelte, Angular, Next, Nuxt, Vite, Astro, Remix, Solid 等前端框架",
            "Prend en charge React, Vue, Svelte, Angular, Next, Nuxt, Vite, Astro, Remix, Solid",
            "fr"
        ));

        // 6) 流式预览过滤验证：原文回显条目在预览阶段即被过滤，不提前标成 translated
        let mut preview_blocks = vec![
            plain_block("A unicorn, dinosaur, or animal plush she can pick out herself"),
            plain_block("cargo test --locked"),
        ];
        let stream = r#"[{"i":0,"t":"A unicorn, dinosaur, or animal plush she can pick out herself"},{"i":1,"t":"cargo test --locked"}]"#;
        let filtered: std::collections::HashMap<usize, String> = protocol::preview_entries(stream, &[0, 1])
            .into_iter()
            .filter(|(uid, text)| {
                preview_blocks
                    .get(*uid)
                    .is_none_or(|b| !is_untranslated_prose(&b.text, text, "zh"))
            })
            .collect();
        let table: Vec<Option<String>> = (0..preview_blocks.len()).map(|i| filtered.get(&i).cloned()).collect();
        apply_previews(&mut preview_blocks, &table);
        assert!(!preview_blocks[0].translated, "未译正文回显在流式预览阶段不得提前标 translated");
        assert!(preview_blocks[1].translated && preview_blocks[1].unchanged, "合法命令原样保留仍可正常放行");

        // 7) [P1-4] 拉丁语系互译原样回显（11 种拉丁目标语）+ 含 1–4 汉字前缀/方框的英文长句绕过修复
        assert!(is_untranslated_prose(
            "Les paramètres de notification seront enregistrés automatiquement.",
            "Les paramètres de notification seront enregistrés automatiquement.",
            "en"
        ));
        for target in ["fr", "de", "es", "pt", "it", "nl", "pl", "tr", "vi", "id"] {
            assert!(
                is_untranslated_prose(
                    "Thanks, that helps. Here are ideas tailored to two girls, 6 and 14.",
                    "Thanks, that helps. Here are ideas tailored to two girls, 6 and 14.",
                    target
                ),
                "[P1-4] 英译 {target} 原样回显必须检出"
            );
        }
        assert!(is_untranslated_prose(
            "口 A craft kit like bead jewelry, a sticker-by-number set, or a painting kit",
            "口 A craft kit like bead jewelry, a sticker-by-number set, or a painting kit",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "EGGKA 团队: A LEGO Friends set, or a building set with a story like a bakery",
            "EGGKA 团队: A LEGO Friends set, or a building set with a story like a bakery",
            "zh"
        ));

        // 8) [P1-5] Part A：18 条含技术词/SQL 英文动词/小写续句/引用编号/反引号/货币的真实英文正文，不得误当代码吞掉
        for prose_must_catch in [
            "Go to Settings -> Privacy & Security and enable Screen Recording for this app.",
            "You can increase the max_tokens setting if long articles are being cut off.",
            "Pass the --publish flag only after you have verified the release notes.",
            "She said--and I quote--nothing happened during the meeting.",
            "The new render() method makes the page load much faster.",
            "Only users with version >= 2.0 can enable automatic backup.",
            "Select an image from your library to use as your profile picture.",
            "Update your privacy settings and set a stronger password today.",
            "Insert into the slot until you hear a soft click sound.",
            "Delete from your list any items you no longer need.",
            "let me know what each of them is into, and I can narrow these down further.",
            "return to the previous page and try submitting your order again.",
            "export all your notes as a PDF file before switching devices.",
            "from this menu you can import your contacts or sync your calendar.",
            "if you want to change your password, follow these steps:",
            "if you want to change max_tokens, follow these steps:",
            "Press `Esc` to close the overlay window.",
            "This method improves accuracy significantly [1][2].",
            "US$ 30 is a reasonable budget for two young girls.",
            "make sure you save your work before closing the window.",
            "find the best option for your team before Friday.",
            "echo what she told me earlier in the meeting.",
            "defaults to the previous setting if you cancel now.",
            "Open Settings -> Privacy -> Screen Recording.",
            "Please set max_output_tokens in settings.",
            "Change max_tokens and top_p in settings.",
            "Contact @support or @billing if you need help.",
        ] {
            assert!(
                is_untranslated_prose(prose_must_catch, prose_must_catch, "zh"),
                "[P1-5 Part A / R2-P2-2] 真实自然语言正文不得被误判为代码：{prose_must_catch}"
            );
        }

        // 9) [P1-5] Part B + [R2-P2-2] + [P3-1]：常见代码/宏/赋值/await/CLI 命令与重音/连字符全大写标牌，绝不误判为未翻译
        for code_or_sign_keep in [
            "console.log(\"connected to the server\")",
            "console.log(\"failed to connect to the remote server\"),",
            "throw new Error(\"cannot open the file\")",
            "print(\"failed to connect to the server\")",
            "raise ValueError(\"cannot find the key\")",
            "println!(\"failed to connect to the server\");",
            "assert_eq!(result, \"expected value for the test\");",
            "msg = \"failed to connect to the server\"",
            "self.status = \"waiting for the server to respond\";",
            "await logger.info(\"failed to connect to the server\")",
            "echo \"hello from the build script\"",
            "rm -rf build dist and old cache",
            "defaults write com.sense.app hotkey to default",
            "CRÈME BRÛLÉE NOËL CAFÉ",
            "CHECK-IN SIGN-UP PLUG-IN ADD-ON",
        ] {
            assert!(
                !is_untranslated_prose(code_or_sign_keep, code_or_sign_keep, "zh"),
                "[P1-5 Part B / R2-P2-2 / P3-1] 代码/CLI/全大写标牌不得误判为未翻译：{code_or_sign_keep}"
            );
        }

        // 10) [R2-P2-3] 中文夹带英文常见词产品名并完整译成法文时，绝不误报为未翻译
        assert!(!is_untranslated_prose(
            "支持 New Relic, Make, Find My, Next, Vite, Solid, Astro, Remix, Svelte, Angular 等前端工具",
            "Prend en charge New Relic, Make, Find My, Next, Vite, Solid, Astro, Remix, Svelte, Angular",
            "fr"
        ));
    }


    #[test]
    fn r2_qc_code_command_and_cyrillic_echo_boundaries() {
        // [R2-P2-6] 英文普通词起手自然句不得误判为 CLI 命令；含 `>=` / `[Save]` 短句不得超 5% 符号阈值
        for prose in [
            "node in the graph has three outgoing edges.",
            "cargo ship arrived at the harbor this morning.",
            "brew coffee slowly for a cleaner flavor.",
            "yarn colors match the autumn collection nicely.",
            "curl your fingers gently around the handle.",
            "go get some fresh air after work.",
            "Requires version >= 2.0 to continue.",
            "Click [Save] to keep your changes.",
            "Public beta testing starts in the next week.",
            "Private messages are encrypted from end to end.",
            "return the item within thirty days of purchase.",
        ] {
            assert!(
                !looks_like_code_or_command(prose),
                "[R2-P2-6] 自然语言正文不得误判为代码/命令：{prose}"
            );
            assert!(
                is_untranslated_prose(prose, prose, "zh"),
                "[R2-P2-6] 原样回显的自然语言正文必须判为未翻译：{prose}"
            );
        }

        // [R2-P2-6] 真代码与真 CLI 仍须精确排除，绝不误报未翻译
        for code in [
            "private let msg = \"failed to connect to the remote server\"",
            "static const char *msg = \"failed to connect\"",
            "public static void main(String[] args) {",
            "return \"failed to connect to the remote server\"",
            "return 'not found'",
            "node tools/mock-provider.mjs",
            "cargo test --locked",
            "brew install jq",
            "yarn build --production",
            "curl -s https://api.example.com/v1/health",
            "go get github.com/pkg/errors",
            "go test ./...",
            "helm upgrade sense ./chart",
        ] {
            assert!(
                looks_like_code_or_command(code),
                "[R2-P2-6] 真实代码/命令必须判为代码：{code}"
            );
            assert!(
                !is_untranslated_prose(code, code, "zh"),
                "[R2-P2-6] 真实代码/命令原样保留不得误报未翻译：{code}"
            );
        }

        // [R2-P3-2] 同西里尔书写系统的俄↔乌原样回显必须检出
        let uk_prose = "Налаштування конфіденційності дозволяють керувати доступом до екрана.";
        assert!(
            is_untranslated_prose(uk_prose, uk_prose, "ru"),
            "[R2-P3-2] 乌克兰语译成俄语时原样回显必须判为未翻译"
        );
        let ru_prose = "Настройки конфиденциальности позволяют управлять доступом к экрану.";
        assert!(
            is_untranslated_prose(ru_prose, ru_prose, "uk"),
            "[R2-P3-2] 俄语译成乌克兰语时原样回显必须判为未翻译"
        );
        assert!(
            !is_untranslated_prose(uk_prose, ru_prose, "ru"),
            "[R2-P3-2] 乌克兰语已正确译成俄语时不得误报未翻译"
        );
        // [R3-P1-1] ru/uk 分支不得把 URL、路径、Title Case 专名、单符号、短汉字或短西里尔专名误判为未翻译
        for safe in [
            "https://the.new.example.com/about/this",
            "/Users/the/new/first/file.txt",
            "The Lord of the Rings",
            "The New York Times",
            "About This Mac",
            "Sign in with Apple",
            "Ω",
            "2026年",
            "Bonjour",
            "Київ",
        ] {
            for target in ["ru", "uk"] {
                assert!(
                    !is_untranslated_prose(safe, safe, target),
                    "[R3-P1-1] 目标语={target} 时不得把「{safe}」误判为未翻译"
                );
            }
        }
    }


    #[test]
    fn r3_partial_prefix_paraphrase_urls_pipe_and_zh_ja_echo_boundaries() {
        // 1) [HTML-P1-1] 只翻开头、只翻结尾、加「译文：」前缀、整句英文改写均须判未译出
        let src_craft = "• A craft kit like bead jewelry, a sticker-by-number set, or a painting kit";
        assert!(is_untranslated_prose(
            src_craft,
            "一套手工材料 like bead jewelry, a sticker-by-number set, or a painting kit",
            "zh"
        ));
        assert!(is_untranslated_prose(
            src_craft,
            "一个 craft kit like bead jewelry, a sticker-by-number set, or a painting kit",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "• A novel series she's into, or a popular book she hasn't read yet",
            "译文： • A novel series she's into, or a popular book she hasn't read yet",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "• A novel series she's into, or a popular book she hasn't read yet",
            "译文: A novel series she's into, or a popular book she hasn't read yet",
            "zh"
        ));
        let src_store = "The store will open earlier tomorrow. Please bring your receipt and the original packaging to the service counter before you request a refund.";
        assert!(is_untranslated_prose(
            src_store,
            "商店明天会提早营业。 Please bring your receipt and the original packaging to the service counter before you request a refund.",
            "zh"
        ));
        assert!(is_untranslated_prose(
            src_store,
            "The store will open earlier tomorrow. Please bring your receipt and the original packaging to the service counter 以便申请退款。",
            "zh"
        ));
        assert!(is_untranslated_prose(
            src_store,
            "Tomorrow our shop opens early. Take the box and proof of purchase to customer service for your refund.",
            "zh"
        ));
        // 原用户截图里真实出现的半截漏译行
        assert!(is_untranslated_prose(
            "• A LEGO Friends set, or a building set with a story like a bakery, vet clinic, or treehouse",
            "• A LEGO Friends set, or a building set with a story like a bakery, vet clinic, or 树屋",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "• A girls' night or spa-style gift set, with bath bombs, face masks, and cozy socks, which can work for both ages with the right items",
            "• A girls' night or spa-style gift set, with bath bombs, face masks, and cozy socks, 选对物品的话，两个年龄段都适用",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "If you let me know what each of them is into right now, like favorite shows, hobbies, or characters, I can narrow these down further. A rough budget would help too.",
            "如果你告诉我她们现在各自喜欢什么，比如最喜欢的节目、爱好，或者 characters, I can narrow these down further. A rough budget would help too.",
            "zh"
        ));

        // 2) 对照组：正常中文译文、合理保留品牌/书名/代码/网址与零星单词必须照常放行
        assert!(!is_untranslated_prose(
            src_craft,
            "手工套装，例如串珠饰品、数字贴画或绘画套件",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "A picture book series or an early chapter book, such as the Princess in Black or Pinkalicious",
            "一套绘本系列或初级章节书，比如 Princess in Black 或 Pinkalicious",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "A board game you can all play together, like Ticket to Ride, Sushi Go, or Codenames",
            "一款全家能一起玩的桌游，例如 Ticket to Ride, Sushi Go, or Codenames",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Run cargo test --locked in sense/src-tauri or visit https://example.org/docs/guide to check the build.",
            "在 sense/src-tauri 运行 cargo test --locked 或访问 https://example.org/docs/guide 检查构建。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Hair, skincare, or makeup items from a brand she already likes, if you're comfortable with that",
            "她 already 喜欢的品牌的发饰、护肤品或化妆品，如果你不介意的话",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Open Settings -> Privacy -> Screen Recording to grant permission.",
            "打开 Settings -> Privacy -> Screen Recording 以授予权限。",
            "zh"
        ));

        // 3) [HTML-P2-2 / R3-P3-3] 含中文/西里尔的完整 URL、本地路径与阿拉伯-印度数字电话号必须原样放行
        assert!(!is_untranslated_prose("https://example.org/настройки", "https://example.org/настройки", "zh"));
        assert!(!is_untranslated_prose("/Users/shared/商品图片归档目录/", "/Users/shared/商品图片归档目录/", "en"));
        assert!(!is_untranslated_prose("https://example.org/帮助中心常见问题", "https://example.org/帮助中心常见问题", "en"));
        assert!(!is_untranslated_prose(
            "https://uk.wikipedia.org/wiki/Налаштування_конфіденційності",
            "https://uk.wikipedia.org/wiki/Налаштування_конфіденційності",
            "ru"
        ));
        assert!(!is_untranslated_prose("+٩٧١ ٥٠ ١٢٣ ٤٥٦٧", "+٩٧١ ٥٠ ١٢٣ ٤٥٦٧", "en"));
        // 含非 ASCII URL 的正常译文也不受 URL 路径文字污染
        assert!(!is_untranslated_prose(
            "请访问 https://example.org/帮助中心常见问题 查看详情。",
            "Please visit https://example.org/帮助中心常见问题 for details.",
            "en"
        ));

        // 4) [HTML-P2-3] 中文完整句子译日语原样照抄/半截漏译须检出，纯汉字日文短标题与正常日语译文须放行
        let zh_sent = "这份文件记录了客户退货的原因，请在发货前检查每一件商品。";
        assert!(is_untranslated_prose(zh_sent, zh_sent, "ja"));
        assert!(is_untranslated_prose(
            zh_sent,
            "この資料には返品の理由が記載されています。请在发货前检查每一件商品。",
            "ja"
        ));
        assert!(!is_untranslated_prose(
            zh_sent,
            "この資料には返品の理由が記載されています。発送前に商品を一つずつ確認してください。",
            "ja"
        ));
        assert!(!is_untranslated_prose("個人情報保護方針", "個人情報保護方針", "ja"));

        // 5) [HTML-P2-3] 竖线分隔的普通英文正文不再误判为代码，真 shell 管道与类型联合仍判为代码
        let pipe_prose = "Please read our privacy notice | Terms and conditions apply.";
        assert!(!looks_like_code_or_command(pipe_prose));
        assert!(is_untranslated_prose(pipe_prose, pipe_prose, "zh"));
        for web_pipe in [
            "Free shipping over $50 | Easy 30-day returns for all orders.",
            "Starting at $29 per month | Cancel your subscription anytime.",
            "Privacy policy | more information about your account and data.",
            "Browse all items | sort by price or customer ratings.",
            "head office address | contact our customer support team.",
            "find a store near you | contact customer support anytime.",
            "Save time with automated billing | cut costs on your plan.",
            "Free shipping on orders | less waste with recycled packaging.",
            "which size fits best | view our complete sizing guide.",
            "Read the privacy policy | Check /docs/returns for refund details.",
        ] {
            assert!(!looks_like_code_or_command(web_pipe), "网页竖线正文不得误判为代码：{web_pipe}");
            assert!(is_untranslated_prose(web_pipe, web_pipe, "zh"), "网页竖线正文回显须检出：{web_pipe}");
        }
        for real_pipe in [
            "cat app.log | grep ERROR",
            "ls -la | head -n 5",
            "string | number | null",
            "find . -name '*.rs' | sort | uniq",
            "cat app.log | less",
            "echo $PATH | tr ':' '\\n'",
        ] {
            assert!(looks_like_code_or_command(real_pipe), "真管道/类型联合须判为代码：{real_pipe}");
        }

        // 6) [P2-1..P2-6 / P3-5] 独立对抗复核回归：URL 黏连/反引号包裹/空格路径、内嵌命令、zh→ja 全场景、混排规则 6、括号专名、短前缀改写、拉丁单句半截漏译、ru↔uk
        let glued_zh_url = "这份文件记录了客户退货的原因，请访问https://example.org/帮助中心常见问题查看详情。";
        assert!(is_untranslated_prose(glued_zh_url, glued_zh_url, "en"));
        assert!(is_untranslated_prose(glued_zh_url, glued_zh_url, "ja"));
        let trailing_zh_url = "https://example.org/help，请在发货前检查每一件商品。";
        assert!(is_untranslated_prose(trailing_zh_url, trailing_zh_url, "en"));
        assert!(!is_untranslated_prose(
            "请打开 `/Users/shared/商品图片归档目录/` 查看文件。",
            "Please open `/Users/shared/商品图片归档目录/` to view the files.",
            "en"
        ));
        assert!(!is_untranslated_prose(
            "请打开 “/Users/shared/商品图片归档目录/” 查看文件。",
            "Please open “/Users/shared/商品图片归档目录/” to view the files.",
            "en"
        ));
        assert!(!is_untranslated_prose(
            "/Users/shared/Application Support/商品图片归档目录/",
            "/Users/shared/Application Support/商品图片归档目录/",
            "en"
        ));
        assert!(!is_untranslated_prose(
            "请打开 /Users/shared/Application Support/商品图片归档目录/ 查看文件。",
            "Please open /Users/shared/Application Support/商品图片归档目录/ to view the files.",
            "en"
        ));
        // 反引号/括号/俄语句点后合法保留 CLI 命令
        assert!(!is_untranslated_prose(
            "Before pushing, run `git commit -m \"update the privacy policy and terms of service\"` in your terminal.",
            "推送前请在终端运行 `git commit -m \"update the privacy policy and terms of service\"`。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Inspect changes (git commit -m \"update the privacy policy and terms of service\")",
            "查看变更 (git commit -m \"update the privacy policy and terms of service\")",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Check logs. git commit -m \"update the privacy policy and terms of service\".",
            "Проверьте логи. git commit -m \"update the privacy policy and terms of service\".",
            "ru"
        ));
        assert!(!is_untranslated_prose(
            "Run `git commit -m \"update the privacy policy and terms of service\"`.",
            "Выполните `git commit -m \"update the privacy policy and terms of service\"`.",
            "ru"
        ));
        assert!(!is_untranslated_prose(
            "Run \"git commit -m 'update the privacy policy and terms of service'\".",
            "Запустите \"git commit -m 'update the privacy policy and terms of service'\".",
            "ru"
        ));
        // [R2-P2-1] 句末紧贴中文句号的 URL / 括号 URL 正常剥离，不误报；URL 后黏连中文正文仍检出
        assert!(!is_untranslated_prose(
            "Посмотрите настройки на https://example.org/настройки.",
            "请查看 https://example.org/настройки。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Read the documentation at https://ru.wikipedia.org/wiki/Настройки_конфиденциальности.",
            "请参阅文档（https://ru.wikipedia.org/wiki/Настройки_конфиденциальности）。",
            "zh"
        ));
        // [R2-P2-2] 中/繁正常译出的纯汉字日语通告/横幅不得误杀
        assert!(!is_untranslated_prose(
            "公司个人信息保护方针全面修订实施完成。",
            "会社個人情報保護方針全面改定実施完了。",
            "ja"
        ));
        assert!(!is_untranslated_prose(
            "新產品上市紀念特別價格實施中！",
            "新製品発売記念特別価格実施中！",
            "ja"
        ));
        assert!(is_untranslated_prose(
            "這份文件記錄了客戶退貨的原因。",
            "這份文件記錄了客戶退貨的原因。",
            "ja"
        ));
        // zh→ja：保护纯汉字日语标题，检出首词翻译/逗号半截/无 CHINESE_ONLY 简繁漏译
        assert!(!is_untranslated_prose(
            "Special commemorative sale for new product launch now underway!",
            "新製品発売記念特別価格実施中！",
            "ja"
        ));
        assert!(!is_untranslated_prose(
            "新产品上市纪念特价活动进行中！",
            "新製品発売記念特別価格実施中！",
            "ja"
        ));
        assert!(is_untranslated_prose(
            zh_sent,
            "この資料记录了客户退货的原因，请在发货前检查每一件商品。",
            "ja"
        ));
        assert!(is_untranslated_prose(
            zh_sent,
            "この資料には返品の理由が記載されており、请在发货前检查每一件商品。",
            "ja"
        ));
        assert!(is_untranslated_prose(
            "这份文件记录了客户退货的原因。公司在出库前必须核查每一件库存商品。",
            "この資料には返品の理由が記載されています。公司在出库前必须核查每一件库存商品。",
            "ja"
        ));
        assert!(is_untranslated_prose(
            "這份文件記錄了客戶退貨的原因。請在發貨前檢查每一件商品。",
            "この資料には返品の理由が記載されています。請在發貨前檢查每一件商品。",
            "ja"
        ));
        // 混排截图已是目标语的块原样保持不误杀；括号专名/单个人名不误杀；en→ru 标语不误杀；ru↔uk 分句漏译可检出
        let mixed_already_zh = "刚才看到一条用户反馈说 please check your inbox for updates，我们已经安排客服在今天下午之前处理完毕。";
        assert!(!is_untranslated_prose(mixed_already_zh, mixed_already_zh, "zh"));
        assert!(!is_untranslated_prose(
            "日语里的“ありがとう”和“お疲れ様です”都很常见",
            "日语里的“ありがとう”和“お疲れ様です”都很常见",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "公司全称是广州黑田贸易有限公司，总部位于中国广州。",
            "The full company name is Guangzhou Heitian Trading Co., Ltd. (广州黑田贸易有限公司), headquartered in Guangzhou, China.",
            "en"
        ));
        assert!(!is_untranslated_prose(
            "The Kyiv motto Слава Україні is famous.",
            "Киевский девиз Слава Україні известен.",
            "ru"
        ));
        assert!(!is_untranslated_prose(
            "대한민국 헌법(大韓民國憲法)",
            "대한민국 헌법(大韓民國憲法)",
            "ko"
        ));
        assert!(!is_untranslated_prose(
            "The novel by Достоевский is famous.",
            "Le roman de Достоевский est célèbre.",
            "fr"
        ));
        // 短句前缀改写 + 单句内拉丁→拉丁半截漏译
        assert!(is_untranslated_prose(
            "The store opens early tomorrow.",
            "译文： Our shop opens early tomorrow.",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "Thank you for shopping at our store today, and please bring your receipt to the service counter before you request a refund.",
            "Merci beaucoup d'avoir fait vos achats dans notre magasin aujourd'hui, et veuillez apporter to the service counter before you request a refund.",
            "fr"
        ));
        assert!(is_untranslated_prose(
            "Магазин відкриється раніше завтра. Будь ласка, принесіть чек до служби підтримки клієнтів.",
            "Магазин откроется раньше завтра. Будь ласка, принесіть чек до служби підтримки клієнтів.",
            "ru"
        ));
    }


    #[test]
    fn r4_quoted_literals_scattered_leaks_proper_nouns_and_wrong_lang_guards() {
        // 1) [R4-P1-2] 原文带引号的英文确认短语，无论译文使用何种引号/括号/空格形式均须首轮放行（6 句 × 7 标点 = 42/42）
        let phrases = [
            "I accept the terms and conditions",
            "I understand this action cannot be undone",
            "delete this project and its data",
            "because you are worth it",
            "Press any key to continue",
            "The Boy, the Mole, the Fox and the Horse",
        ];
        let delims = [
            ("“", "”"),
            ("\"", "\""),
            ("`", "`"),
            ("「", "」"),
            ("《", "》"),
            ("(", ")"),
            (" ", " "),
        ];
        for phrase in phrases {
            let src = format!("To confirm the request, type the exact words \"{phrase}\" in the box below.");
            for (l, r) in delims {
                let dst = format!("要确认此次操作，请在下方文本框原样键入{l}{phrase}{r}。");
                assert!(
                    !is_untranslated_prose(&src, &dst, "zh"),
                    "[R4-P1-2] 合法原样确认短语不得误拒：{dst}"
                );
            }
        }
        // 反例守卫：整句都在引号内、外层仅极短标签、或外层英文也被照抄仍必须拦截
        assert!(is_untranslated_prose(
            "\"Please bring your receipt and the original packaging to the service counter.\"",
            "\"Please bring your receipt and the original packaging to the service counter.\"",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "Note: \"Please bring your receipt and the original packaging to the service counter.\"",
            "注意：\"Please bring your receipt and the original packaging to the service counter.\"",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "To confirm the request, type the exact words \"I accept the terms and conditions\" in the box below.",
            "要确认此次操作，type the exact words \"I accept the terms and conditions\" in the box below.",
            "zh"
        ));

        // 2) [R4-P2-1] 散落多处普通英文短语未译与句读边界完整 3 词未译短句必须检出，同时不误杀单词技术名词与 Title Case 品牌
        assert!(is_untranslated_prose(
            "• A craft kit like bead jewelry, a sticker-by-number set, or a painting kit",
            "一套手工材料，比如 bead jewelry、sticker-by-number set 或 painting kit。",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "• A novel series she's into, or a popular book she hasn't read yet",
            "她喜欢的 novel series，或她还没读过的 popular book。",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "You can collect your order tomorrow. Bring photo identification.",
            "你明天可以领取订单。 Bring photo identification.",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Clear browser cache, cookie, and session data before signing in again.",
            "重新登录前请清除浏览器中的 cache、cookie 和 session 数据。",
            "zh"
        ));

        // 3) [R4-P2-3] 专名保留（中文公司名直/弯引号与括号、日语 11 字医院名）放行，繁体无句号照抄与中英混排附独立英文政策句拦截
        let src_company = "请按登记原样输入公司名称“广州黑田贸易有限公司”，不要翻译。";
        assert!(!is_untranslated_prose(
            src_company,
            "Enter the company name exactly as “广州黑田贸易有限公司” without translating it.",
            "en"
        ));
        assert!(!is_untranslated_prose(
            src_company,
            "Enter the company name exactly as \"广州黑田贸易有限公司\" without translating it.",
            "en"
        ));
        assert!(!is_untranslated_prose(
            src_company,
            "Enter the registered company name (广州黑田贸易有限公司) without translating it.",
            "en"
        ));
        let src_hosp = "如需预约，请联系東京大学医学部附属病院并说明您要就诊的日期。";
        assert!(!is_untranslated_prose(
            src_hosp,
            "予約の際は東京大学医学部附属病院に連絡して受診希望日を伝えてください。",
            "ja"
        ));
        assert!(!is_untranslated_prose(
            src_hosp,
            "予約の際は「東京大学医学部附属病院」に連絡して受診希望日を伝えてください。",
            "ja"
        ));
        assert!(is_untranslated_prose(
            "請在出貨之前仔細檢查每一件商品",
            "請在出貨之前仔細檢查每一件商品",
            "ja"
        ));
        assert!(is_untranslated_prose(
            "为了确保订单能够正确送达，请在提交之前仔细检查并核对收货地址信息。 Returns are accepted within thirty days.",
            "为了确保订单能够正确送达，请在提交之前仔细检查并核对收货地址信息。 Returns are accepted within thirty days.",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "为了确保订单能够正确送达，请在提交之前仔细检查并核对收货地址信息。 Returns are accepted within thirty days.",
            "为了确保订单能够正确送达，请在提交之前仔细检查并核对收货地址信息。退货期限为三十天。",
            "zh"
        ));

        // 4) [R4-P2-3] 跨脚本与拉丁目标错语回复、删光正文仅留 URL 或纯数字必须拦截
        assert!(is_untranslated_prose(
            "返品を申請する前に購入時のレシートを持ってサービスカウンターにお越しください。",
            "Please bring your receipt and the original packaging to the service counter before requesting a refund.",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "환불을 신청하기 전에 영수증과 원래 포장을 가지고 서비스 창구로 오십시오.",
            "Please bring your receipt and the original packaging to the service counter before requesting a refund.",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "办理退款之前请携带购买时的收据和商品原包装前往服务柜台。",
            "Veuillez apporter votre reçu et l'emballage d'origine au comptoir avant de demander le remboursement.",
            "en"
        ));
        assert!(is_untranslated_prose(
            "办理退款之前请携带购买时的收据和商品原包装前往服务柜台。",
            "Please bring your receipt and the original packaging to the service counter before requesting a refund.",
            "fr"
        ));
        assert!(!is_untranslated_prose(
            "办理退款之前请携带购买时的收据和商品原包装前往服务柜台。",
            "Veuillez apporter votre reçu et l'emballage d'origine au comptoir avant de demander le remboursement.",
            "fr"
        ));
        assert!(!is_untranslated_prose(
            "请使用 Apple Pay 完成支付。",
            "Utilisez Apple Pay pour finaliser votre paiement.",
            "fr"
        ));
        assert!(is_untranslated_prose(
            "Please check the official instructions at https://example.org/returns before shipping your return.",
            "https://example.org/returns",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Please check the official instructions at https://example.org/returns before shipping your return.",
            "寄回商品前请到 https://example.org/returns 查看官方说明。",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "The warehouse now accepts returns from all stores. Please bring the original receipt and packaging to the service counter before requesting your refund.",
            "2026",
            "zh"
        ));

        // 5) [R4 对抗复核回归 P1-1..P2-9] 日语常用汉字据/慶應、引号配对、长对话引号/括号绕过、英前中后/分号/韩俄句点、无空格混排拉丁、留少量汉字错语、弯撇号与双语括号技术注解
        // P1-1: 日语常用汉字「据」「慶應」不得误杀；无 JIS 外常用简体（退换/办理/免费/服务）zh→ja 须拦截
        assert!(!is_untranslated_prose(
            "利率据置期间延长通知",
            "金利据置期間延長通知",
            "ja"
        ));
        assert!(!is_untranslated_prose(
            "台式洗碗机安装方法说明",
            "据置型食洗機設置方法のご案内",
            "ja"
        ));
        assert!(!is_untranslated_prose(
            "Please visit Keio University Hospital for your checkup.",
            "診察のため慶應義塾大学病院へお越しください。",
            "ja"
        ));
        assert!(is_untranslated_prose(
            "请保持原始包装完整以便办理退换服务。",
            "保持原始包装完整以便办理退换服务。",
            "ja"
        ));
        assert!(is_untranslated_prose(
            "所有商品均享有七日免费退换服务",
            "所有商品均享有七日免费退换服务",
            "ja"
        ));
        // P1-2: 超长直引号之间夹着未翻译中文不得因引号奇偶错位被剥掉
        assert!(is_untranslated_prose(
            "\"Submit the entire application form\" 未翻译的中文残留句子 \"OK\".",
            "\"Submit the entire application form\" 未翻译的中文残留句子 \"OK\".",
            "en"
        ));
        // P1-3: 括号内长英文/中文漏译、长对话引号漏译、en→fr/zh 边界短外框绕过均须拦截
        assert!(is_untranslated_prose(
            "Returns are accepted within thirty days (please bring your receipt and the original packaging to the service counter).",
            "三十天内接受退货（please bring your receipt and the original packaging to the service counter）。",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "请在三十天内办理退货（请携带原始收据以及完好的商品原包装前往门店服务台）。",
            "Returns are accepted within thirty days (请携带原始收据以及完好的商品原包装前往门店服务台).",
            "en"
        ));
        assert!(is_untranslated_prose(
            "She said \"Please bring your receipt and the original packaging to the service counter before you request a refund.\" and left.",
            "她说 \"Please bring your receipt and the original packaging to the service counter before you request a refund.\" 然后离开了。",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "Please type \"confirm this order and its refund\" below.",
            "Please type \"confirm this order and its refund\" below.",
            "fr"
        ));
        assert!(is_untranslated_prose(
            "Please type \"confirm this order and its refund\" below.",
            "Please enter \"confirm this order and its refund\" here.",
            "fr"
        ));
        assert!(is_untranslated_prose(
            "Please type \"delete this project\" below.",
            "Please enter \"delete this project\" here.",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "Please type \"delete this project\" below.",
            "Please type \"delete this project\" below.",
            "zh"
        ));
        // P1-4: 英文在前中文在后、分号分隔、韩文/俄文附独立英文句须拦截
        assert!(is_untranslated_prose(
            "Returns are accepted within thirty days. 为了确保订单能够正确送达，请在提交之前仔细检查并核对收货地址信息。",
            "Returns are accepted within thirty days. 为了确保订单能够正确送达，请在提交之前仔细检查并核对收货地址信息。",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "为了确保订单能够正确送达，请在提交之前仔细检查并核对收货地址信息；Returns are accepted within thirty days.",
            "为了确保订单能够正确送达，请在提交之前仔细检查并核对收货地址信息；Returns are accepted within thirty days.",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "주문이 정상적으로 배송되도록 제출 전에 배송지 주소를 다시 한번 확인해 주세요. Returns are accepted within thirty days.",
            "주문이 정상적으로 배송되도록 제출 전에 배송지 주소를 다시 한번 확인해 주세요. Returns are accepted within thirty days.",
            "ko"
        ));
        // P1-5: 无空格中英混排品牌列表译法语不得误杀
        assert!(!is_untranslated_prose(
            "该工具支持New Relic、Make、Find My和Apple Pay。",
            "Cet outil prend en charge New Relic, Make, Find My et Apple Pay.",
            "fr"
        ));
        // P1-6: 保留少量汉字（金额单位/城市名/引号公司名）但整句译错语种须拦截
        assert!(is_untranslated_prose(
            "满200元免运费，请提交订单前仔细核对收货地址。",
            "Livraison gratuite dès 200元, veuillez vérifier votre adresse de livraison avant de commander.",
            "en"
        ));
        assert!(is_untranslated_prose(
            "东京门店支持七天无理由退货，请携带购买凭证。",
            "Please bring your purchase receipt for returns at our 東京 store within seven days.",
            "fr"
        ));
        assert!(is_untranslated_prose(
            "广州黑田贸易有限公司成立于广州，专注女装品牌与电商运营。",
            "\"广州黑田贸易有限公司\" a été fondée à Guangzhou et se concentre sur la mode féminine.",
            "en"
        ));
        assert!(is_untranslated_prose(
            "東京から大阪まで新幹線で移動する前に切符と座席番号を確認してください。",
            "Please check your ticket and seat number before traveling from 東京 to Osaka by Shinkansen.",
            "zh"
        ));
        // P2-8: 单弯引号/单直引号内含撇号、源直撇号/译弯撇号、括号内嵌套确认引号须放行
        assert!(!is_untranslated_prose(
            "To confirm, type ‘don’t delete this project’ below.",
            "为确认操作，请在下方输入‘don’t delete this project’。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "To confirm, type 'don't delete this project' below.",
            "为确认操作，请在下方输入'don't delete this project'。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "To confirm, type \"don't delete this project\" below.",
            "为确认操作，请在下方输入“don’t delete this project”。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Please confirm (type \"delete this project\" below) to continue.",
            "请确认（在下方输入 \"delete this project\"）以继续。",
            "zh"
        ));
        // P2-9: 合法双语技术括号注解与品牌前缀技术短语须放行；含冠词 3 词完整英文从句与俄语无尾句号英文从句须拦截
        assert!(!is_untranslated_prose(
            "This course covers machine learning and open source development.",
            "本课程涵盖机器学习（machine learning）和开源（open source）开发。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Next.js supports React server components and Tailwind utility classes out of the box.",
            "Next.js 开箱即用支持 React server components 和 Tailwind utility classes。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Next.js supports React server components and Tailwind utility classes.",
            "Next.js 支持 React server components 和 Tailwind utility classes。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Next.js supports React server components.",
            "Next.js 支持 React server components。",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "Bring photo identification. You can pick up your order tomorrow.",
            "Bring photo identification. 你明天可以领取订单。",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "Пожалуйста, обратитесь в наш офис в городе Москва перед возвратом товара.",
            "Veuillez contacter notre bureau à Москва avant de retourner l'article.",
            "en"
        ));
        assert!(is_untranslated_prose(
            "请前往上海市浦东服务网点办理退换货手续。",
            "Veuillez vous rendre au point de service 上海市浦东 pour effectuer un retour.",
            "en"
        ));
        assert!(is_untranslated_prose(
            "Please review every detail carefully before signing. Read the instructions.",
            "签署前请仔细检查每个细节。 Read the instructions.",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "请仔细阅读说明。 Read the instructions.",
            "请仔细阅读说明。 Read the instructions.",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "为了确保操作安全，请提交前仔细阅读说明。 Read the instructions.",
            "为了确保操作安全，请提交前仔细阅读说明。 Read the instructions.",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "我们采用开源引擎构建服务。 Powered by Rust.",
            "我们采用开源引擎构建服务。 Powered by Rust.",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "Проверьте адрес доставки. Returns are accepted within thirty days",
            "Проверьте адрес доставки. Returns are accepted within thirty days",
            "ru"
        ));
    }


    #[test]
    fn r5_quoted_speech_numeric_unquoted_fields_scattered_variants_and_jp_names() {
        // 1) [R5-P1-2] 普通顾客引语/客服回复漏译（无论句点在引号内外）必须拦截；明确原样输入/搜索指令照常放行
        assert!(is_untranslated_prose(
            "The customer described the jacket as \"too tight around the shoulders\" on the return form.",
            "顾客在退货单上形容这件夹克 \"too tight around the shoulders\"。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "The customer described the jacket as \"too tight around the shoulders\" on the return form.",
            "顾客在退货单上形容这件夹克“肩部太紧”。",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "The buyer wrote \"the zipper broke after the first wash\" in the comments section.",
            "买家在评论栏里写道：\"the zipper broke after the first wash\"。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "In the search box, enter the exact phrase \"the zipper broke after the first wash\" to find this review.",
            "要查找这条评论，请在搜索框中原样输入 \"the zipper broke after the first wash\"。",
            "zh"
        ));
        for (src, dst) in [
            (
                "The seller wrote \"We will resend the missing item at no extra charge\" in the message to the customer.",
                "卖家在给顾客的消息中写道：\"We will resend the missing item at no extra charge\"。",
            ),
            (
                "The customer told our support team \"Please cancel the duplicate order and refund my payment\" after receiving the order.",
                "收到订单后，顾客告诉我们的客服：\"Please cancel the duplicate order and refund my payment\"。",
            ),
            (
                "The doctor told the patient \"Keep the dressing dry until your next appointment\" during the visit.",
                "就诊时医生告诉病人：\"Keep the dressing dry until your next appointment\"。",
            ),
            (
                "When the buyer asked what would happen next, the seller replied, \"We will replace the damaged item at no extra cost\".",
                "买家询问接下来会怎样处理，卖家回复说：\"We will replace the damaged item at no extra cost\"。",
            ),
            (
                "When the buyer asked what would happen next, the seller replied, \"The buyer will receive a full refund within seven days\".",
                "买家询问接下来会怎样处理，卖家回复说：\"The buyer will receive a full refund within seven days\"。",
            ),
        ] {
            assert!(is_untranslated_prose(src, dst, "zh"), "普通引语漏译必须拦截：{src}");
        }
        // 明确要求原样输入的短外框、带尾句点、超 64 字、法文书名号及区分大小写对照
        assert!(!is_untranslated_prose(
            "Enter \"I accept the terms and conditions\".",
            "请输入\"I accept the terms and conditions\"。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Type the exact phrase \"I accept the terms and conditions\" verbatim.",
            "请原样输入\"I accept the terms and conditions\"。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Please enter the exact phrase \"I accept the terms and conditions.\" in the field below.",
            "请在下方框中原样输入\"I accept the terms and conditions.\"。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Please enter the exact phrase «I accept the terms and conditions» in the field below.",
            "请在下方框中原样输入\"I accept the terms and conditions\"。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Enter the exact phrase \"I understand that all my saved records will be permanently removed from this device\" in the box below.",
            "请在下方框中原样输入\"I understand that all my saved records will be permanently removed from this device\"。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "The confirmation is case-sensitive. Please type the exact phrase \"Delete This Project and All Associated Files\" into the box.",
            "确认文字区分大小写。请在框中原样输入\"Delete This Project and All Associated Files\"。",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "The confirmation is case-sensitive. Please type the exact phrase \"Delete This Project and All Associated Files\" into the box.",
            "确认文字区分大小写。请在框中原样输入\"delete this project and all associated files\"。",
            "zh"
        ));

        // 2) [R5-P2-1] 纯数值/日期/百分比/金额/时间译为数字必须一次放行；整句正文被删到只剩日期或币值（含月份/币种词）必须拦截
        for (src, dst, tgt) in [
            ("百分之二十三点五", "23.5%", "en"),
            ("负百分之十二点五", "−12.5%", "en"),
            ("二〇二六年十一月二十八日", "11/28/2026", "en"),
            ("二〇二六年二月十四日", "02/14/2026", "en"),
            ("一百二十三万四千五百六十七", "1,234,567", "en"),
            ("百分之九十九点九", "99.9%", "en"),
            ("二十五美元五十美分", "$25.50", "en"),
            ("上午十一点四十五分", "11:45", "en"),
            ("two hundred and thirty five thousand", "235,000", "zh"),
            ("交货日期是二〇二六年十一月二十八日。", "The delivery date is November 28, 2026.", "en"),
        ] {
            assert!(!is_untranslated_prose(src, dst, tgt), "合法数值译文不得误拒：{src} -> {dst}");
        }
        for (src, dst, tgt) in [
            ("办理退款之前请携带收据前往服务台。", "2026", "en"),
            ("客户要求在二〇二六年十一月二十八日之前退款。", "11/28/2026", "en"),
            ("如有损坏，请在二〇二六年十一月二十八日前寄回原包装，并保留物流凭证。", "11/28/2026", "en"),
            ("如有损坏，请在二〇二六年十一月二十八日前寄回原包装，并保留物流凭证。", "Nov 28, 2026", "en"),
            ("退还二十五美元五十美分之前，请先确认买家已经寄回了商品。", "$25.50", "en"),
            ("退还二十五美元五十美分之前，请先确认买家已经寄回了商品。", "USD 25.50", "en"),
            ("退还二十五美元五十美分之前，请先确认买家已经寄回了商品。", "25.50 美元", "en"),
        ] {
            assert!(is_untranslated_prose(src, dst, tgt), "删正文只剩数值/日期/币值必须拦截：{src} -> {dst}");
        }

        // 3) [R5-P2-2] 原文冒号前明确要求原样保留无引号字段名/搜索词必须放行；整句照抄仍须拦截
        for (src, dst) in [
            (
                "Keep both field names unchanged: delivery status and payment method.",
                "请原样保留两个字段名称：delivery status 和 payment method。",
            ),
            (
                "Copy these exact search terms: order status and refund requested.",
                "请原样复制这两个搜索词：order status 和 refund requested。",
            ),
            (
                "Type these two names without translating them: machine learning and cloud computing.",
                "请原样键入以下两个名称：machine learning 和 cloud computing。",
            ),
        ] {
            assert!(!is_untranslated_prose(src, dst, "zh"), "明确原样保留字段名不得误拒：{src}");
            assert!(is_untranslated_prose(src, src, "zh"), "原样照抄整句字段说明必须拦截：{src}");
        }

        // 4) [R5-P2-3] 原图两块散落英文品类词改成首词大写、标题大写或无前置实词括号包裹均须拦截；真双语注解与原句品牌短语仍放行
        let src5 = "• A craft kit like bead jewelry, a sticker-by-number set, or a painting kit";
        for dst in [
            "一套手工材料，比如 Bead jewelry、Sticker-by-number set 或 Painting kit。",
            "一套手工材料，比如 Bead Jewelry、Sticker-by-Number Set 或 Painting Kit。",
            "一套手工材料，比如（bead jewelry）、（sticker-by-number set）或（painting kit）。",
        ] {
            assert!(is_untranslated_prose(src5, dst, "zh"), "Block 5 散落漏译变体必须拦截：{dst}");
        }
        let src15 = "• A novel series she's into, or a popular book she hasn't read yet";
        for dst in [
            "她喜欢的 Novel series，或她还没读过的 Popular book。",
            "她喜欢的 Novel Series，或她还没读过的 Popular Book。",
            "她喜欢的（novel series），或她还没读过的（popular book）。",
        ] {
            assert!(is_untranslated_prose(src15, dst, "zh"), "Block 15 散落漏译变体必须拦截：{dst}");
        }

        // 5) [R5-P2-4] 四种非拉丁原文译中时，全英文错语回复加「译文：」前缀必须拦截
        for src in [
            "환불을 신청하기 전에 영수증과 원래 포장을 가지고 서비스 창구로 오십시오.",
            "ก่อนขอคืนเงิน กรุณานำใบเสร็จและบรรจุภัณฑ์เดิมไปที่เคาน์เตอร์บริการ",
            "قبل طلب استرداد المبلغ يرجى إحضار الإيصال والعبوة الأصلية إلى مكتب الخدمة.",
            "Перед возвратом денег принесите чек и оригинальную упаковку на стойку обслуживания.",
        ] {
            assert!(
                is_untranslated_prose(
                    src,
                    "译文：Please bring your receipt and the original packaging to the service counter before requesting a refund.",
                    "zh"
                ),
                "非拉丁译中加「译文：」的英文错语回复必须拦截：{src}"
            );
        }

        // 6) [R5-P2-5] 日本官方旧字体机构名（裸写/引号、短/长句）与含现代常用汉字「請」的日语译文中→日不得误杀；纯繁体照抄与 3 假名包裹简体句须拦截
        let src_museum = "请按原名列出此次参观的地点：國學院大學博物館。";
        for dst in [
            "今回の見学先は國學院大學博物館です。",
            "今回の見学先は「國學院大學博物館」です。",
            "今回の見学先として國學院大學博物館をそのまま記載してください。",
            "今回の見学先として「國學院大學博物館」をそのまま記載してください。",
        ] {
            assert!(!is_untranslated_prose(src_museum, dst, "ja"), "日本机构正式旧字体名不得误杀：{dst}");
        }
        // [R5-QC P1-1] 日本现代常用汉字 `請`（申請/請求）不得误拒
        for (src, dst) in [
            (
                "请在截止日期前提交年度预算追加申请报告。",
                "締切日までに年度予算追加申請報告書を提出してください。",
            ),
            (
                "关于本次活动参加申请方法，请查看以下说明。",
                "今回のイベント参加申請方法については、以下の説明をご確認ください。",
            ),
            ("发票请求书发行通知", "請求書発行通知"),
        ] {
            assert!(!is_untranslated_prose(src, dst, "ja"), "[P1-1] 合法日语「請」不得误杀：{dst}");
        }
        // [R5-QC P2-4] 纯繁体照抄与 3 假名包裹简体中文句必须拦截
        for (src, dst) in [
            ("醫院藥局與圖書館開放時間", "醫院藥局與圖書館開放時間"),
            ("關於系統實際功能與數量統計", "關於系統實際功能與數量統計"),
            (
                "注意：“请在三十天内携带原始收据办理退货”以及“确认商品原始包装保持完好无损状态”",
                "注意：「请在三十天内携带原始收据办理退货」と「确认商品原始包装保持完好无损状态」です",
            ),
        ] {
            assert!(is_untranslated_prose(src, dst, "ja"), "[P2-4] 繁体照抄或 3 假名包裹简体句必须拦截：{dst}");
        }

        // 7) [R5-QC P1-3 / P1-6 / P2-6 / P3-4] 词边界与同句局部语境：阻断 `was issued`/`has issues`/`color type`/`enter the return portal`/`in the box`/`contract terms remain unchanged` 与跨句串扰，放行短拉丁/简短中文指令、多冒号/无空格中文和/短字段名 `id`/共存引号
        for (src, dst, tgt) in [
            (
                "The customer wrote \"the zipper broke after the first wash\" before a refund was issued.",
                "在发放退款前，顾客写道：\"the zipper broke after the first wash\"。",
                "zh",
            ),
            (
                "This jacket has issues: loose buttons and broken zipper.",
                "这件夹克有问题：loose buttons 和 broken zipper。",
                "zh",
            ),
            (
                "The contract terms remain unchanged: the buyer pays shipping, and the seller provides warranty.",
                "合同条款保持不变：the buyer pays shipping, and the seller provides warranty。",
                "zh",
            ),
            (
                "The customer checked the color type and wrote \"too tight around the shoulders\".",
                "顾客检查了颜色款式并写道：\"too tight around the shoulders\"。",
                "zh",
            ),
            (
                "The customer complained \"the zipper broke after the first wash\" before they could even enter the return portal.",
                "顾客甚至还没进入退货页面就抱怨 \"the zipper broke after the first wash\"。",
                "zh",
            ),
            (
                "There was a note in the box saying \"please wash in cold water only and hang dry\".",
                "盒子里有一张纸条写着 \"please wash in cold water only and hang dry\"。",
                "zh",
            ),
            (
                "Enter \"DELETE\". The customer wrote \"too tight around the shoulders\".",
                "请输入\"DELETE\"。顾客写道：\"too tight around the shoulders\"。",
                "zh",
            ),
            (
                "Enter \"I accept the terms and conditions.\"",
                "译文：\"I accept the terms and conditions.\"",
                "zh",
            ),
            (
                "Please enter \"I accept the terms and conditions.\"",
                "Please type \"I accept the terms and conditions.\"",
                "fr",
            ),
        ] {
            assert!(is_untranslated_prose(src, dst, tgt), "[P1-3/P3-4] 词边界/转述/跨句绕过必须拦截：{dst}");
        }
        for (src, dst, tgt) in [
            (
                "Enter \"I accept the terms and conditions.\"",
                "Saisissez \"I accept the terms and conditions.\"",
                "fr",
            ),
            (
                "Enter \"I accept the terms and conditions.\"",
                "输入\"I accept the terms and conditions\"。",
                "zh",
            ),
            (
                "请原样保留以下两个字段：订单状态和支付方式。",
                "Please keep the following two fields unchanged: 订单状态 and 支付方式.",
                "en",
            ),
            (
                "Note: Keep both field names unchanged: delivery status and payment method.",
                "注意：请原样保留两个字段名称：delivery status 和 payment method。",
                "zh",
            ),
            (
                "For the \"Orders\" table, keep both field names unchanged: delivery status and payment method.",
                "对于 \"Orders\" 表，请原样保留两个字段名称：delivery status 和 payment method。",
                "zh",
            ),
            (
                "Keep these field names unchanged: id, delivery status, and payment method.",
                "请原样保留这些字段名称：id、delivery status 和 payment method。",
                "zh",
            ),
            (
                "Please keep \"I accept the terms and conditions\" in English.",
                "请保留英文“I accept the terms and conditions”。",
                "zh",
            ),
            (
                "Leave \"I accept the terms and conditions\" untranslated.",
                "请不要翻译“I accept the terms and conditions”。",
                "zh",
            ),
            (
                "Please match \"ORDER-2026\" exactly.",
                "请精确匹配“ORDER-2026”。",
                "zh",
            ),
        ] {
            assert!(!is_untranslated_prose(src, dst, tgt), "[P1-6/P2-6] 合法短指令/无引号字段必须放行：{src} -> {dst}");
        }

        // 8) [R5-QC P1-4 / P2-7] 复合名词双语括号注解与 ASCII 括号+标点放行；动词+括号与句首/行首散落漏译拦截
        for (src, dst) in [
            (
                "This architecture covers open source software, edge computing components, and automated backup scripts.",
                "该架构涵盖开源软件（open source software）、边缘计算组件（edge computing components）以及自动化备份脚本（automated backup scripts）。",
            ),
            (
                "The system supports product category classification, user behavior analysis, and instant refund terms.",
                "系统支持商品品类（product category）、用户行为（user behavior）分析和即时退款条款（refund terms）。",
            ),
            (
                "This paper introduces black swans and dark matter models.",
                "本文介绍了“黑天鹅”（black swans）和“暗物质”（dark matter）模型。",
            ),
            (
                "This guide introduces machine learning and open source software.",
                "本指南介绍机器学习 (machine learning), 和开源 (open source).",
            ),
        ] {
            assert!(!is_untranslated_prose(src, dst, "zh"), "[P1-4/P2-7] 合法双语括号注解不得误杀：{dst}");
        }
        for (src, dst) in [
            (
                "• A novel series she's into, or a popular book she hasn't read yet",
                "她喜欢（novel series），或她还没读过（popular book）。",
            ),
            (
                "Bead jewelry is a great gift. Painting kit is another fun option.",
                "Bead jewelry 是很棒的礼物。Painting kit 是另一个有趣的选择。",
            ),
        ] {
            assert!(is_untranslated_prose(src, dst, "zh"), "[P1-4/P2-7] 动词括号/句首散落漏译必须拦截：{dst}");
        }

        // 9) [R5-QC P1-5] 数值/日期双向边界：删正文留日期/美元/序数或错脚本必须拦截；连字符/繁体金融/韩/西语纯数值必须放行
        for (src, dst, tgt) in [
            (
                "If the item is damaged, please return the original package before November 28, 2026 and keep the shipping receipt.",
                "2026年11月28日",
                "zh",
            ),
            (
                "退还二十五美元五十美分之前，请先确认买家已经寄回了商品。",
                "25.50 dollars",
                "en",
            ),
            (
                "如有损坏，请在二〇二六年十一月二十八日前寄回原包装，并保留物流凭证。",
                "Nov 28th, 2026",
                "en",
            ),
            ("二十五美元五十美分", "25.50 美元", "en"),
        ] {
            assert!(is_untranslated_prose(src, dst, tgt), "[P1-5] 删正文或错脚本裸数值必须拦截：{src} -> {dst}");
        }
        for (src, dst, tgt) in [
            ("twenty-five dollars and seventy-five cents", "$25.75", "zh"),
            ("two hundred and thirty-five thousand eight hundred and forty-two", "235,842", "zh"),
            ("壹佰貳拾參萬肆仟伍佰陸拾柒元", "¥1,234,567", "en"),
            ("이천이십육년 십일월 이십팔일", "11/28/2026", "en"),
            ("el veintiocho de noviembre de dos mil veintiséis", "11/28/2026", "en"),
        ] {
            assert!(!is_untranslated_prose(src, dst, tgt), "[P1-5] 合法连字符/金融/多语种纯数值译文不得误杀：{src} -> {dst}");
        }

        // 10) [R5-QC P2-5] 非拉丁→中文长前缀错语英文回复或半截英文正文必须拦截；合理英文品牌名放行
        for (src, dst) in [
            (
                "환불을 신청하기 전에 영수증과 원래 포장을 가지고 서비스 창구로 오십시오.",
                "中文译文如下：Please bring your receipt and the original packaging to the service counter before requesting a refund.",
            ),
            (
                "返品を申請する前に購入時のレシートを持ってサービスカウンターにお越しください。",
                "申请退货之前，please bring your purchase receipt and the original packaging to the service counter.",
            ),
        ] {
            assert!(is_untranslated_prose(src, dst, "zh"), "[P2-5] 非拉丁译中长前缀/半截英文错语回复必须拦截：{dst}");
        }
        assert!(
            !is_untranslated_prose(
                "애플은 새로운 아이폰과 맥북을 발표했습니다.",
                "苹果公司发布了 iPhone 16 Pro Max 和 MacBook Air。",
                "zh"
            ),
            "[P2-5] 非拉丁译中合理英文品牌名不得误杀"
        );

        // 11) [R5-QC Round 2] 外层带品牌/缩写（GitHub/SQL）、括号内 `(type "...")`、句首品牌技术短语放行；非汉字目标残留汉字、5 单位中文时间戳与 `"not an exact match and wrote"` 拦截
        for (src, dst, tgt) in [
            (
                "In the GitHub confirmation box, enter \"I accept the terms and conditions\".",
                "在 GitHub 确认框中，请输入\"I accept the terms and conditions\"。",
                "zh",
            ),
            (
                "In the GitHub confirmation box, enter \"I accept the terms and conditions\".",
                "GitHubの確認ボックスに「I accept the terms and conditions」と入力してください。",
                "ja",
            ),
            (
                "Keep these SQL field names unchanged: delivery status and payment method.",
                "请原样保留这些 SQL 字段名称：delivery status 和 payment method。",
                "zh",
            ),
            (
                "Please confirm (type \"I accept the terms and conditions\" below) to continue.",
                "请确认（在下方输入 \"I accept the terms and conditions\"）以继续。",
                "zh",
            ),
            (
                "React server components are fast. Tailwind utility classes are flexible.",
                "React server components 很快。Tailwind utility classes 很灵活。",
                "zh",
            ),
        ] {
            assert!(!is_untranslated_prose(src, dst, tgt), "[R2-P1/P2] 合法外层品牌/括号指令/句首技术品牌短语不得误杀：{dst}");
        }
        for (src, dst, tgt) in [
            ("二十五美元五十美分", "25.50 美元", "ko"),
            ("二〇二六年十一月二十八日", "2026年11月28日", "ru"),
            (
                "If the item is damaged, please return the original package before November 28, 2026 at 11:45 and keep the shipping receipt.",
                "2026年11月28日 11时45分",
                "zh",
            ),
            (
                "The customer said the coat was not an exact match and wrote \"too tight around the shoulders\".",
                "顾客说这件外套不是完全匹配，并写道：\"too tight around the shoulders\"。",
                "zh",
            ),
            (
                "In the GitHub confirmation box, enter \"I accept the terms and conditions\".",
                "在 GitHub 确认框中，enter \"I accept the terms and conditions\"。",
                "zh",
            ),
        ] {
            assert!(is_untranslated_prose(src, dst, tgt), "[R2-P2/P3] 错脚本数值/5 单位删正文/exact match 转述/外层未译指令必须拦截：{dst}");
        }
    }


    #[test]
    fn r6_numeric_qualifiers_value_check_quote_scope_fields_gloss_and_trad_ja() {
        // 1) [R6-P1-2] 短商业条款/否定/上下界/项目名删成孤立数字必须拦截，完整译文放行
        for (src, bad, good, tgt) in [
            ("满一百元减二十元", "¥20", "Spend ¥100 and save ¥20.", "en"),
            ("退款不超过五十美元", "$50", "The refund must not exceed $50.", "en"),
            ("每人限购三件", "3", "Limit of 3 items per customer.", "en"),
            ("不得超过百分之二十三点五。", "23.5%", "Must not exceed 23.5%.", "en"),
            ("不可退还二十五美元五十美分。", "$25.50", "The $25.50 cannot be refunded.", "en"),
            ("至少二十五美元五十美分。", "$25.50", "At least $25.50.", "en"),
            ("须在二〇二六年十一月二十八日前。", "11/28/2026", "Must be before November 28, 2026.", "en"),
            ("Do not refund twenty-five dollars and fifty cents.", "$25.50", "请勿退还25.50美元。", "zh"),
            ("退款金额：二十五美元五十美分。", "$25.50", "Refund amount: $25.50.", "en"),
        ] {
            assert!(is_untranslated_prose(src, bad, tgt), "[R6-P1-2] 删条款留裸数字必须拦截：{src} -> {bad}");
            assert!(!is_untranslated_prose(src, good, tgt), "[R6-P1-2] 完整条款译文必须放行：{src} -> {good}");
        }

        // 2) [R6-P2-LABEL] 长条件/操作句被截断成短标签+冒号+数字必须拦截
        for (src, bad, good, tgt) in [
            (
                "只有在收到完整退货，并确认商品完好后，我们才会退还二十五美元五十美分。",
                "Refund: $25.50",
                "We will refund $25.50 only after receiving the complete return and confirming that the item is undamaged.",
                "en",
            ),
            (
                "请在二〇二六年十一月二十八日以前将带签名的退款申请发送到服务台。",
                "Date: 11/28/2026",
                "Send the signed refund request to the service desk before November 28, 2026.",
                "en",
            ),
            (
                "We will issue a refund of twenty-five dollars and fifty cents only after we receive the parcel and check the seal.",
                "退款金额：25.50美元",
                "我们收到包裹并检查封条后，才会退还25.50美元。",
                "zh",
            ),
            (
                "Note: We will issue a refund of twenty-five dollars and fifty cents only after we receive the parcel and check the seal.",
                "退款金额：25.50美元",
                "注意：我们在收到包裹并检查封条后才会退还25.50美元。",
                "zh",
            ),
        ] {
            assert!(is_untranslated_prose(src, bad, tgt), "[R6-P2-LABEL] 长句截断为短标签+数值必须拦截：{src} -> {bad}");
            assert!(!is_untranslated_prose(src, good, tgt), "[R6-P2-LABEL] 完整译文必须放行：{src} -> {good}");
        }

        // 3) [R6-P2-NUM] 纯数值小数/正负号/币种/日期/SI 单位严格验值，俄/阿纯数值放行且行动句删成裸数拦截
        for (src, bad, good, tgt) in [
            ("百分之二十三点五", "235%", "23.5%", "en"),
            ("百分之九十九点九", "9.99%", "99.9%", "en"),
            ("二十五美元五十美分", "$25.05", "$25.50", "en"),
            ("二十五美元五十美分", "€25.50", "USD 25.50", "en"),
            ("负百分之二十三点五", "23.5%", "−23.5%", "en"),
            ("负百分之十二点五", "12.5%", "−12.5%", "en"),
            ("二〇二六年十一月二十八日", "11/18/2026", "11/28/2026", "en"),
            ("二〇二六年十一月二十八日", "11/28/2062", "11/28/2026", "en"),
            ("250克", "250 kg", "250 g", "en"),
            ("vingt-cinq pour cent", "250%", "25%", "zh"),
            ("двадцать пять долларов", "€25", "$25", "en"),
            ("خمسة وعشرون دولارًا", "€25", "$25", "en"),
        ] {
            assert!(is_untranslated_prose(src, bad, tgt), "[R6-P2-NUM] 错值/错符号/错币种/错日期必须拦截：{src} -> {bad}");
            assert!(!is_untranslated_prose(src, good, tgt), "[R6-P2-NUM] 准确纯数值直译必须放行：{src} -> {good}");
        }
        assert!(is_untranslated_prose("Не возвращайте двадцать пять долларов без проверки товара.", "$25", "en"));
        assert!(is_untranslated_prose("لا ترد خمسة وعشرين دولارًا قبل فحص البضاعة.", "$25", "en"));

        // 4) [R6-P2-QUOTE / R6-P2-FIELD] 英文界面标签、asked me to type、同句双引号分句隔离、否定 verbatim、非指令 untranslated 与缺字段拦截
        for (src, dst) in [
            (
                "In the English interface, click the button labeled \"Download the monthly sales report\" to export the file.",
                "在英文界面中，点击标有 \"Download the monthly sales report\" 的按钮即可导出文件。",
            ),
            (
                "In the English interface, select \"Show all outstanding invoices\" from the finance menu.",
                "在英文界面中，从财务菜单选择 \"Show all outstanding invoices\"。",
            ),
            (
                "The clerk asked me to type \"I authorize the return of this order\" exactly as printed on the confirmation screen.",
                "店员让我照确认屏幕上的文字原样输入“I authorize the return of this order”。",
            ),
            (
                "The seller said \"Please refund the damaged item before tomorrow\", but type \"ORDER RETURN\" verbatim in the confirmation box.",
                "卖家说“请在明天之前给这件受损商品退款”，但请在确认框中逐字输入“ORDER RETURN”。",
            ),
            (
                "Keep the following field names unchanged: delivery status and payment method.",
                "请原样保留以下字段名：delivery status 和 payment method。",
            ),
        ] {
            assert!(!is_untranslated_prose(src, dst, "zh"), "[R6-P2-QUOTE] 合法界面名/原样输入/双字段保留必须放行：{dst}");
        }
        for (src, dst) in [
            (
                "The clerk asked me to type \"I authorize the return of this order\" exactly as printed on the confirmation screen.",
                "店员让我输入“我同意退回这份订单”。",
            ),
            (
                "The seller said \"Please refund the damaged item before tomorrow\", but type \"ORDER RETURN\" verbatim in the confirmation box.",
                "卖家说“Please refund the damaged item before tomorrow”，但请在确认框中逐字输入“ORDER RETURN”。",
            ),
            (
                "The seller asked us not to copy the reply verbatim and wrote \"Please refund the damaged item before tomorrow\" in the order notes.",
                "卖家要求我们不要逐字照抄回复，并在订单备注里写道：“Please refund the damaged item before tomorrow”。",
            ),
            (
                "The untranslated email from the customer said \"Please refund the damaged item before tomorrow\" in the first line.",
                "顾客这封还没翻译的邮件在第一行写道：“Please refund the damaged item before tomorrow”。",
            ),
            (
                "Keep the following field names unchanged: delivery status and payment method.",
                "请原样保留以下字段名：delivery status。",
            ),
            (
                "Keep the following field names unchanged: delivery status and payment method.",
                "请原样保留以下字段名：配送状态和支付方式。",
            ),
        ] {
            assert!(is_untranslated_prose(src, dst, "zh"), "[R6-P2-QUOTE/FIELD] 转述漏译/缺字段/必留被译必须拦截：{dst}");
        }

        // 5) [R6-P2-JA / R6-P2-GLOSS / R6-P2-WRONGLANG] 繁中→日回显、动词括号 vs 完整商贸术语括注、俄/韩带品牌错译英文
        for echo in ["本店今天不會開門", "下雨就不會開門", "本週日會休息", "他在大學附近租了一間房", "本店今天不會營業"] {
            assert!(is_untranslated_prose(echo, echo, "ja"), "[R6-P2-JA] 繁中日常句原样回显译日必须拦截：{echo}");
        }
        assert!(!is_untranslated_prose("展品来自國學院大學博物館。", "展示品は國學院大學博物館から来ました。", "ja"));
        assert!(!is_untranslated_prose("申请材料请提交到大学事务处。", "申請書類は大学の事務局に提出してください。", "ja"));
        assert!(!is_untranslated_prose("個人情報保護方針", "個人情報保護方針", "ja"));

        assert!(!is_untranslated_prose(
            "The report tracks the cost of acquiring new customers across three sales channels and groups all marketing expenses by region so finance can compare the monthly results.",
            "报告追踪三个销售渠道的新客获取成本（cost of acquiring new customers），按地区汇总所有营销支出，方便财务部门比较每月结果。",
            "zh",
        ));
        assert!(is_untranslated_prose(
            "• A craft kit like bead jewelry, a sticker-by-number set, or a painting kit",
            "一套手工材料，可以用来做（bead jewelry）、制作（sticker-by-number set），或玩（painting kit）。",
            "zh",
        ));
        assert!(is_untranslated_prose(
            "• A craft kit like bead jewelry, a sticker-by-number set, or a painting kit",
            "一套手工材料包，首选（bead jewelry），备选（sticker-by-number set），也可考虑（painting kit）。",
            "zh",
        ));
        assert!(is_untranslated_prose(
            "• A novel series she's into, or a popular book she hasn't read yet",
            "她爱看（novel series），或者还没看（popular book）。",
            "zh",
        ));
        assert!(is_untranslated_prose(
            "Гарантия на Apple Watch Series действует два года с даты покупки.",
            "中文译文如下：The warranty for Apple Watch Series lasts for two years from the date of purchase.",
            "zh",
        ));
        assert!(!is_untranslated_prose(
            "Гарантия на Apple Watch Series действует два года с даты покупки.",
            "Apple Watch Series 自购买之日起保修两年。",
            "zh",
        ));
    }


    #[test]
    fn r6_adversarial_qc_counterexamples_regression() {
        // [P0-1] Unicode 变长大小写折叠字符（如 Kelvin sign 'K' U+212A）绝不可 panic
        assert!(!is_untranslated_prose("5Kg", "5 kg", "en"));
        assert!(!is_untranslated_prose("5Km", "5 km", "en"));
        assert!(!is_untranslated_prose("Weight: 5Kg", "重量：5 kg", "zh"));

        // [P1-1] 阿拉伯数字 + 中/日/韩位值乘数（10万 / 25万円 / 2.5万元 / 10만원 / 25.50달러）精确验值
        assert!(!is_untranslated_prose("25万円", "¥250,000", "en"));
        assert!(is_untranslated_prose("25万円", "¥50,000", "en"));
        assert!(!is_untranslated_prose("10万", "100,000", "en"));
        assert!(is_untranslated_prose("10万", "10,000", "en"));
        assert!(!is_untranslated_prose("2.5万元", "¥25,000", "en"));
        assert!(is_untranslated_prose("2.5万元", "¥2,500", "en"));
        assert!(!is_untranslated_prose("10만원", "₩100,000", "en"));
        assert!(!is_untranslated_prose("25.50달러", "$25.50", "en"));
        assert!(!is_untranslated_prose("23.5퍼센트", "23.5%", "en"));

        // [P1-2] 复式货币解析不得吞掉 日元/韩元/澳元/加元/人民币前缀/港币前缀
        assert!(!is_untranslated_prose("一百日元", "¥100", "en"));
        assert!(!is_untranslated_prose("五百韩元", "₩500", "en"));
        assert!(!is_untranslated_prose("八十澳元", "A$80", "en"));
        assert!(!is_untranslated_prose("六十加元", "C$60", "en"));
        assert!(!is_untranslated_prose("人民币一百元", "¥100", "en"));
        assert!(!is_untranslated_prose("人民币100元", "¥100", "en"));
        assert!(!is_untranslated_prose("港币五十元", "HK$50", "en"));
        assert!(is_untranslated_prose("一百日元", "¥200", "en"));

        // [P1-3] 日语常用汉字（給/誰）与高频复合词（有給休暇/電力供給/非常用電源/事前予約不要/東西線/起動不能/不用品）绝不误杀，同时拦截繁中照抄
        assert!(!is_untranslated_prose("請提交有給休假申請書。", "有給休暇申請書を提出してください。", "ja"));
        assert!(!is_untranslated_prose("電力供給停止通知", "電力供給停止案内", "ja"));
        assert!(!is_untranslated_prose("本活動事前予約不要。", "本イベントは事前予約不要です。", "ja"));
        assert!(!is_untranslated_prose("請確認非常用電源設備的点検結果。", "非常用電源設備の点検結果を確認してください。", "ja"));
        assert!(!is_untranslated_prose("非常用電源設備点検実施中", "非常用電源設備点検実施中", "ja"));
        assert!(!is_untranslated_prose("請搭乘東西線快速列車前往車站。", "東西線快速列車に乗って駅へ行ってください。", "ja"));
        assert!(!is_untranslated_prose("系統起動不能障害報告書", "システム起動不能障害報告書", "ja"));
        assert!(!is_untranslated_prose("不用品回収申込書", "不用品回収申込書", "ja"));
        assert!(is_untranslated_prose("我不想去看電影", "我不想去看電影", "ja"));

        // [P1-5(a)] 年月、月/日、整点时间、区间、时长、欧陆格式、法/西数词、独立辅币、俄/阿混写数字
        assert!(!is_untranslated_prose("2026年11月", "Nov 2026", "en"));
        assert!(!is_untranslated_prose("November 2026", "2026年11月", "zh"));
        assert!(!is_untranslated_prose("2026年11月", "2026-11", "en"));
        assert!(is_untranslated_prose("2026年11月", "2026-12", "en"));
        assert!(!is_untranslated_prose("11月28日", "11/28", "en"));
        assert!(!is_untranslated_prose("下午三点", "3:00 PM", "en"));
        assert!(!is_untranslated_prose("午後3時", "3:00 PM", "en"));
        assert!(!is_untranslated_prose("3 PM", "下午3点", "zh"));
        assert!(!is_untranslated_prose("二十到三十美元", "$20–$30", "en"));
        assert!(!is_untranslated_prose("百分之五十到六十", "50–60%", "en"));
        assert!(!is_untranslated_prose("10% to 20%", "10%–20%", "zh"));
        assert!(!is_untranslated_prose("上午9点至下午5点", "9:00 AM - 5:00 PM", "en"));
        assert!(!is_untranslated_prose("2小时", "2 hours", "en"));
        assert!(!is_untranslated_prose("30分钟", "30 mins", "en"));
        assert!(!is_untranslated_prose("30 minutes", "30分", "zh"));
        assert!(!is_untranslated_prose("一千", "1\u{00A0}000", "fr"));
        assert!(!is_untranslated_prose("一千", "1\u{202F}000", "fr"));
        assert!(!is_untranslated_prose("one million", "1.000.000", "de"));
        assert!(!is_untranslated_prose("零点一二五", "0,125", "de"));
        assert!(is_untranslated_prose("一百二十五", "0,125", "de"));
        assert!(!is_untranslated_prose("二十五美元五十美分", "25,50 $", "fr"));
        assert!(!is_untranslated_prose("A$50", "50 AUD", "en"));
        assert!(!is_untranslated_prose("quatre-vingt-cinq pour cent", "85%", "en"));
        assert!(is_untranslated_prose("quatre-vingt-cinq pour cent", "29%", "en"));
        assert!(!is_untranslated_prose("deux cents euros", "€200", "en"));
        assert!(!is_untranslated_prose("mille cent", "1,100", "en"));
        assert!(is_untranslated_prose("mille cent", "1,000", "en"));
        assert!(!is_untranslated_prose("mil cien", "1,100", "en"));
        assert!(!is_untranslated_prose("25 долларов", "$25", "en"));
        assert!(!is_untranslated_prose("25 دولارًا", "$25", "en"));
        assert!(!is_untranslated_prose("五十美分", "$0.50", "en"));
        assert!(!is_untranslated_prose("fifty cents", "$0.50", "zh"));

        // [P1-5(b)] 收窄 Mandatory 字面指令与冒号必留条件，放行合法翻译
        assert!(!is_untranslated_prose(
            "Please enter the exact date for \"Summer Sale\" in the schedule.",
            "请在日程中输入“夏季大促”的确切日期。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Our store sells \"Vintage Denim\" as is with no returns.",
            "本店按现状出售“复古牛仔”，概不退换。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "请把“夏季促销”海报按原样张贴在门口。",
            "Please post the \"Summer Sale\" poster at the door as is.",
            "en"
        ));
        assert!(!is_untranslated_prose(
            "The untranslated email contained two topics: shipping delay and billing error.",
            "这封未翻译的邮件包含两个主题：物流延迟和账单错误。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Do not copy these items verbatim: shipping delay and billing error.",
            "不要逐字抄写这些项目：物流延迟和账单错误。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Items sold as is: clearance coats and sample bags.",
            "按现状出售的商品：清仓大衣和样品包。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "请原样退回以下物品：外包装盒和防尘袋。",
            "Please return the following items as is: outer box and dust bag.",
            "en"
        ));

        // [P2-1] 分句切分补全 explained 等转述动词 + 否定守卫不跨逗号误伤 no/without
        assert!(!is_untranslated_prose(
            "The seller forwarded the verbatim transcript and explained \"Please refund the damaged item before tomorrow\" in the email.",
            "卖家转发了逐字记录，并在邮件中解释说：“请在明天前退还受损商品”。",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "The seller forwarded the verbatim transcript and explained \"Please refund the damaged item before tomorrow\" in the email.",
            "卖家转发了逐字记录，并在邮件中解释说：“Please refund the damaged item before tomorrow”。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "If there is no warning, keep \"I accept the terms and conditions\" unchanged.",
            "如果没有警告，请原样保留“I accept the terms and conditions”。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Without changing capitalization, preserve \"I accept the terms and conditions\" verbatim.",
            "在不改变大小写的情况下，逐字保留“I accept the terms and conditions”。",
            "zh"
        ));

        // [P2-2] 裸数值单字错脚本拦截 + 上下午时间严格 24 小时比对
        assert!(is_untranslated_prose("一百元", "100元", "en"));
        assert!(is_untranslated_prose("二〇二六年", "2026年", "en"));
        assert!(is_untranslated_prose("500円", "500円", "en"));
        assert!(is_untranslated_prose("500원", "500원", "en"));
        assert!(is_untranslated_prose("100元", "100元", "ko"));
        assert!(is_untranslated_prose("下午三点十五分", "03:15", "en"));
        assert!(is_untranslated_prose("12:00", "12:00 AM", "en"));
        assert!(!is_untranslated_prose("上午十一点四十五分", "11:45", "en"));
        assert!(!is_untranslated_prose("下午三点十五分", "15:15", "en"));

        // [P2-4] 简短非拉丁句夹带多词英文品牌名译成英文错语拦截
        assert!(is_untranslated_prose(
            "Apple Watch Ultra의 보증은 2년입니다.",
            "中文译文如下：The warranty for Apple Watch Ultra lasts two years.",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Apple Watch Ultra의 보증은 2년입니다.",
            "Apple Watch Ultra 的保修期为两年。",
            "zh"
        ));

        // [P2-5] 动作引导括号（喜欢读/自己做/动手做/一起玩）拦截、动名词（安全建议/视频制作/应用内购买）与 12-14 词长术语括注放行
        assert!(is_untranslated_prose(
            "• A novel series she's into, or a popular book she hasn't read yet",
            "她喜欢读（novel series），或者还没读（popular book）。",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "• A craft kit like bead jewelry, a sticker-by-number set, or a painting kit",
            "一套手工材料，可以自己做（bead jewelry）、动手做（sticker-by-number set），或一起玩（painting kit）。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "This report tracks the cost of acquiring new customers across sales channels.",
            "本报告追踪各销售渠道的新客获取成本（cost of acquiring new customers）。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "Review the security recommendations and video production guide for in-app purchases.",
            "请查看安全建议（security recommendations）及应用内购买的视频制作（video production）指南。",
            "zh"
        ));

        // [P3-1] 阿拉伯语百位乘数（ثلاثة مئة = 300）
        assert!(!is_untranslated_prose("ثلاثة مئة دولار", "$300", "en"));
        assert!(is_untranslated_prose("ثلاثة مئة دولار", "$103", "en"));
        assert!(!is_untranslated_prose("ثلاثمائة دولار", "$300", "en"));

        // [P3-2] 短否定条款截成正向短标签拦截
        assert!(is_untranslated_prose("不可退还二十五美元五十美分。", "Refund: $25.50", "en"));
        assert!(!is_untranslated_prose("不可退还二十五美元五十美分。", "Non-refundable: $25.50", "en"));

        // [P3-4] 冒号字段列表大小写 AND / & 拆分
        assert!(!is_untranslated_prose(
            "Keep both field names unchanged: delivery status AND payment method.",
            "请原样保留两个字段名称：delivery status 和 payment method。",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "Keep both field names unchanged: delivery status & payment method.",
            "请原样保留字段名称：delivery status。",
            "zh"
        ));

        // [R2-P0-1] is_directive_negated_in_clause 对多字节 UTF-8 cue（逐字 / как есть / 原样）在英文否定词后绝不可 panic
        assert!(!is_untranslated_prose("Do not 逐字 copy \"Hello world\" here.", "不要逐字复制“你好世界”。", "zh"));
        assert!(!is_untranslated_prose("Do not copy \"Hello world\" как есть.", "不要原样复制“你好世界”。", "zh"));
        assert!(!is_untranslated_prose("Avoid 原样输出: foo and bar.", "避免原样输出：甲和乙。", "zh"));

        // [R2-P1-1] 日语常用复合词 不可 / 開門 / 時候（返品不可/配送不可/不可抗力/開門時間表）绝不误杀
        assert!(!is_untranslated_prose("請確認海外配送不可地域一覽。", "海外配送不可地域一覧をご確認ください。", "ja"));
        assert!(!is_untranslated_prose("特價商品返品不可規定。", "セール商品の返品不可規定です。", "ja"));
        assert!(!is_untranslated_prose("本契約不可抗力免責條項。", "本契約の不可抗力免責条項をご確認ください。", "ja"));
        assert!(!is_untranslated_prose("領収書再発行不可規定", "領収書再発行不可規定", "ja"));
        assert!(!is_untranslated_prose("請確認正門開門時間表。", "正門開門時間表をご確認ください。", "ja"));
        assert!(!is_untranslated_prose("駐車場開門時間変更", "駐車場開門時間変更", "ja"));

        // [R2-P2-1] 韩语时钟时间（15시 / 15시 15분 / 오후 3시 15분）与中文小数时长（三点五分钟）
        assert!(!is_untranslated_prose("3:00 PM", "15시", "ko"));
        assert!(!is_untranslated_prose("3:15 PM", "15시 15분", "ko"));
        assert!(!is_untranslated_prose("3:15 PM", "오후 3시 15분", "ko"));
        assert!(is_untranslated_prose("3:15 PM", "03시 15분", "ko"));
        assert!(!is_untranslated_prose("三点五分钟", "3.5 mins", "en"));
        assert!(!is_untranslated_prose("三点五分钟", "3.5 minutes", "en"));
        assert!(is_untranslated_prose("三点五分钟", "5.3 mins", "en"));
    }


    #[test]
    fn r7_comparators_units_receipts_precision_compound_and_short_label_checks() {
        // [R7-P1-2] 比较符、双向公差 ±、复式价+折扣与两位币值截断一位拦截
        assert!(!is_untranslated_prose("≤12.5%", "≤12.5%", "zh"));
        assert!(is_untranslated_prose("≤12.5%", "≥12.5%", "zh"));
        assert!(is_untranslated_prose("≤12.5%", "≤125%", "zh"));
        assert!(is_untranslated_prose("≤12.5%", "12.5%", "zh"));
        assert!(!is_untranslated_prose("±0.5%", "±0.5%", "zh"));
        assert!(is_untranslated_prose("±0.5%", "+0.5%", "zh"));
        assert!(is_untranslated_prose("±0.5%", "±5%", "zh"));
        assert!(!is_untranslated_prose("$12.13 -10%", "$12.13 -10%", "zh"));
        assert!(is_untranslated_prose("$12.13 -10%", "$12.13", "zh"));
        assert!(is_untranslated_prose("$30.24 -20%", "$30.24 -2%", "zh"));
        assert!(is_untranslated_prose("$48.35 -25%", "$84.35 -25%", "zh"));
        assert!(is_untranslated_prose("$12.50", "$12.5", "zh"));
        assert!(!is_untranslated_prose("1 245,13 €", "1 245,13 €", "zh"));
        assert!(is_untranslated_prose("1 245,13 €", "1 245,31 €", "zh"));

        // [R7-P2-1] 合法好译文零误杀：纯文字边界转符号、量纲单位换算、财务大写、高精 5 位小数、忠实费用短标签
        assert!(!is_untranslated_prose("不得超过百分之二十三点五。", "≤23.5%", "en"));
        assert!(is_untranslated_prose("不得超过百分之二十三点五。", "≥23.5%", "en"));
        assert!(!is_untranslated_prose("至少五十美元。", "≥ $50", "en"));
        assert!(is_untranslated_prose("至少五十美元。", "≤ $50", "en"));
        assert!(!is_untranslated_prose("一千五百克", "1.5 kg", "en"));
        assert!(is_untranslated_prose("一千五百克", "15 kg", "en"));
        assert!(!is_untranslated_prose("九十分钟", "1.5 hours", "en"));
        assert!(!is_untranslated_prose("两小时", "120 min", "en"));
        assert!(!is_untranslated_prose("One litre", "1,000 ml", "zh"));
        assert!(!is_untranslated_prose("One litre", "1 L", "zh"));
        assert!(!is_untranslated_prose("十四天", "2 weeks", "en"));
        assert!(is_untranslated_prose("十四天", "3 weeks", "en"));
        assert!(!is_untranslated_prose("人民币壹佰元整", "CNY 100.00", "en"));
        assert!(!is_untranslated_prose("人民币壹佰贰拾叁元肆角伍分", "CNY 123.45", "en"));
        assert!(is_untranslated_prose("人民币壹佰贰拾叁元肆角伍分", "CNY 123.54", "en"));
        assert!(!is_untranslated_prose("零点零零三一五美元", "$0.00315", "en"));
        assert!(is_untranslated_prose("零点零零三一五美元", "$0.00316", "en"));
        assert!(!is_untranslated_prose("百分之零点零一二三四", "0.01234%", "en"));
        assert!(is_untranslated_prose("百分之零点零一二三四", "0.01235%", "en"));
        assert!(!is_untranslated_prose("退回商品所需支付的邮寄费用为十二美元。", "Return postage: $12.", "en"));
        assert!(is_untranslated_prose("退回商品所需支付的邮寄费用为十二美元。", "Refund: $12.", "en"));
        assert!(!is_untranslated_prose("旅客办理行李托运手续所需缴纳的费用为三十美元。", "Baggage fee: $30.", "en"));

        // [R8-A1] 短标签极端截断与短标签数值/币种/上下界错译精确拦截；完整自然句零误杀
        assert!(is_untranslated_prose("每笔订单退款上限为五十美元。", "Minimum refund: $50.", "en"));
        assert!(is_untranslated_prose("单笔退款上限为五十美元。", "Refund: $50.", "en"));
        assert!(is_untranslated_prose("每笔订单退款上限为五十美元。", "Note: $50.", "en"));
        assert!(is_untranslated_prose("每笔订单退款上限为五十美元。", "Shipping fee: $50.", "en"));
        assert!(!is_untranslated_prose("退款金额：五十美元。", "Refund amount: $50.", "en"));
        assert!(is_untranslated_prose("退款金额：五十美元。", "Refund amount: $500.", "en"));
        assert!(is_untranslated_prose("退款金额：五十美元。", "Refund amount: €50.", "en"));
        assert!(!is_untranslated_prose("满一百元减二十元", "Spend ¥100 and save ¥20.", "en"));
        assert!(!is_untranslated_prose("满一百元减二十元", "Spend CNY 100 or more and save CNY 20.", "en"));
        assert!(!is_untranslated_prose("Maximum refund is $50 per order.", "每笔订单退款上限为50美元。", "zh"));
        assert!(!is_untranslated_prose("Limit 3 items per customer.", "每位顾客限购3件。", "zh"));
        assert!(!is_untranslated_prose("质量问题退货运费由卖家承担。", "Merchant pays return shipping for defective items.", "en"));
        assert!(!is_untranslated_prose("每笔订单退款上限为五十澳元。", "Maximum refund is A$50 per order.", "en"));
    }


    #[test]
    fn r7_adversarial_qc_counterexamples_regression() {
        // [QC-P0-1] 超长中/英文数词在结构化解析中绝不可触发 i128 乘法溢出 panic
        let _ = is_untranslated_prose("一千万亿亿亿件", "One decillion items.", "en");
        let _ = is_untranslated_prose("one billion billion billion billion dollars", "一千万亿美元。", "zh");

        // [QC-P1-2] 复合报价含一位小数百分比原样回显零误杀 + 带字母币种前缀/紧连折扣 2→1 截断精准拦截
        assert!(!is_untranslated_prose("$12.50 -10.5%", "$12.50 -10.5%", "zh"));
        assert!(!is_untranslated_prose("€45.00 +12.5%", "€45.00 +12.5%", "zh"));
        assert!(!is_untranslated_prose("1 245,13 € -7.5%", "1 245,13 € -7.5%", "zh"));
        assert!(!is_untranslated_prose("$50.00", "$50", "zh"));
        assert!(!is_untranslated_prose("CNY 100.00", "¥100", "zh"));
        assert!(is_untranslated_prose("A$12.50", "A$12.5", "zh"));
        assert!(is_untranslated_prose("HK$45.50", "HK$45.5", "zh"));
        assert!(is_untranslated_prose("$12.50-10%", "$12.5-10%", "zh"));
        assert!(is_untranslated_prose("A$12.50 -10%", "A$12.5 -10%", "zh"));

        // [QC-P1-8 / P2-3] A$/HK$ 裸回复、长条件截断与复合折扣校验 + 显式非美元前缀不得退化为裸 $
        assert!(is_untranslated_prose("只有在收到完整退货并确认商品完好后，我们才会退还五十澳元。", "A$50", "en"));
        assert!(is_untranslated_prose("只有在收到完整退货并确认商品完好后，我们才会退还五十澳元。", "Refund: A$50", "en"));
        assert!(is_untranslated_prose("A$1 245.13 -10%", "A$1 245.13 -1%", "zh"));
        assert!(is_untranslated_prose("A$1 245.13 -10%", "A$1 245.13", "zh"));
        assert!(!is_untranslated_prose("A$1 245.13 -10%", "A$1 245.13 -10%", "zh"));
        assert!(is_untranslated_prose("A$12.13 -10%", "$12.13 -10%", "zh"));
        assert!(is_untranslated_prose("A$50.00", "$50.00", "zh"));

        // [QC-P2-4 / P2-6 / P3-3] 短标签泛化拦截、纯比较符严格区隔、财务大写币种精确校验
        assert!(is_untranslated_prose("退款金额：五十美元。", "Note: $50.", "en"));
        assert!(is_untranslated_prose("每笔订单退款金额为五十美元。", "Note: $50.", "en"));
        assert!(!is_untranslated_prose("五十美元以下", "Under $50", "en"));
        assert!(!is_untranslated_prose("五十美元以上", "Over $50", "en"));
        assert!(!is_untranslated_prose("Under 30 days", "30天以内", "zh"));
        assert!(is_untranslated_prose("≤12.5%", "<12.5%", "zh"));
        assert!(is_untranslated_prose("<30 days", "≤30 days", "zh"));
        assert!(is_untranslated_prose("壹佰贰拾叁元肆角伍分", "JPY 123.45", "en"));
        assert!(!is_untranslated_prose("壹佰贰拾叁元肆角伍分", "CNY 123.45", "en"));

        // [R3-P0-1] 阿拉伯数字 + 空格 + 多字节中文词绝不可触发 UTF-8 字节边界 panic
        assert!(!is_untranslated_prose("请在 10 天内付款。", "Please pay within 10 days.", "en"));
        assert!(!is_untranslated_prose("共 50 名员工。", "50 employees in total.", "en"));
        assert!(!is_untranslated_prose("10 天后退款。", "Refund after 10 days.", "en"));
    }

    #[test]
    fn r8_scheme_a1_oos_zero_fp_and_currency_ja_regression() {
        // 1) [R8-P1-1 / 方案 A1] 30 条真实电商/独立站/UI/多币种自然句好译文全量 0 误杀（旧版 R7 误杀 26/30）
        let oos_good_cases = [
            // A1. 中文折数 ↔ 英文 % off
            ("zh", "Up to 50% off sitewide!", "全场低至五折！"),
            ("zh", "Up to 50% off sitewide!", "全场五折起！"),
            ("zh", "Up to 30% off selected styles.", "精选款式最低七折。"),
            ("en", "全场低至五折！", "Up to 50% off sitewide!"),
            ("en", "秋冬新款七折起", "Fall/Winter new arrivals up to 30% off."),
            ("en", "会员专享最低八折优惠", "Members enjoy up to 20% off."),
            // A2. 满额免邮 / 满件打折 / 满赠 / 立减
            ("en", "满99元免运费", "Spend ¥99 for free shipping."),
            ("en", "订单满100美元包邮", "Free shipping when you spend $100."),
            ("en", "满2件享八折优惠", "Buy 2 items, get 20% off."),
            ("en", "满3件免邮", "Buy 3 items for free shipping."),
            ("en", "消费满200元赠精美礼品", "Spend ¥200 to receive a free gift."),
            ("en", "满100元立减20元", "Get ¥20 off on ¥100+."),
            // A3. within N days/hours -> N天内 / N小时内
            ("zh", "Request a $50 refund within 30 days.", "请在 30 天内申请 50 美元退款。"),
            ("zh", "Use your 20% discount code within 7 days.", "请在 7 天内使用您的八折优惠码。"),
            ("zh", "Pay $100 within 24 hours to lock your order.", "请在 24 小时内支付 100 美元以锁定订单。"),
            ("zh", "Return 2 items within 14 days for a full refund.", "14 天内退回 2 件商品可享全额退款。"),
            // A4. 多币种中文译名（S$/₽/₹/R$/NT$/口语块）
            ("zh", "Standard shipping fee is S$15.", "标准运费为 15 新加坡元。"),
            ("zh", "Orders over S$80 qualify for free shipping.", "订单满 80 新币享免运费。"),
            ("zh", "Service fee: ₽500.", "服务费：500 卢布。"),
            ("zh", "Save ₹200 on your first booking.", "首次预订立减 200 卢比。"),
            ("zh", "Coupon value: R$50.", "优惠券面额：50 雷亚尔。"),
            ("zh", "Free delivery on orders over NT$1,000.", "订单满 1,000 新台币免运费。"),
            ("zh", "Save $20 on orders over $100.", "订单满 100 块立减 20 块。"),
            // A5. 半价与 50% off 等价
            ("zh", "All clearance items are 50% off.", "所有清仓商品一律半价。"),
            ("en", "第二件半价，满100元包邮", "Second item 50% off, free shipping over ¥100."),
            // A6. UI 面包屑与箭头符号
            ("zh", "Settings > Billing: $20 per month", "设置 → 账单：每月 20 美元"),
            ("zh", "Click Next > to claim your 20% discount.", "点击“下一步”领取您的八折优惠。"),
            ("zh", "< Back to Cart (3 items)", "返回购物车（3 件商品）"),
            // A7. 买卖双方自然改写
            ("en", "退货运费由卖家承担，买家无需垫付。", "Return shipping is on the seller, with no upfront cost to you."),
            ("zh", "Customers must not share their $10 coupon code with others.", "请勿将您的 10 美元优惠码分享给他人。"),
        ];
        for (tgt, src, dst) in oos_good_cases {
            assert!(
                !is_untranslated_prose(src, dst, tgt),
                "[R8-A1-OOS] 真实好译文绝不可误杀：({tgt}) {src} -> {dst}"
            );
        }

        // 2) [R8-P1-1] 单一权威币种表：NT$/TWD、NZ$/NZD、S$/SGD、₽/RUB、₹/INR、R$/BRL、CHF 在纯数值与短标签字段中严格验值与币种
        assert!(!is_untranslated_prose("NT$1,000", "1,000 新台币", "zh"));
        assert!(!is_untranslated_prose("TWD 1,000", "1,000 台币", "zh"));
        assert!(is_untranslated_prose("NT$1,000", "1,000 美元", "zh"));
        assert!(is_untranslated_prose("NT$1,000", "$1,000", "zh"));
        assert!(!is_untranslated_prose("Order total: NT$1,000.", "订单总额：1,000 新台币。", "zh"));
        assert!(is_untranslated_prose("Order total: NT$1,000.", "订单总额：1,000 美元。", "zh"));
        assert!(!is_untranslated_prose("NZ$50", "50 新西兰元", "zh"));
        assert!(!is_untranslated_prose("NZ$50", "50 纽币", "zh"));
        assert!(is_untranslated_prose("NZ$50", "50 美元", "zh"));
        assert!(!is_untranslated_prose("S$15", "15 新加坡元", "zh"));
        assert!(!is_untranslated_prose("S$80", "80 新币", "zh"));
        assert!(is_untranslated_prose("S$15", "15 美元", "zh"));
        assert!(!is_untranslated_prose("₽500", "500 卢布", "zh"));
        assert!(is_untranslated_prose("Service fee: ₽500.", "服务费：500 美元。", "zh"));
        assert!(!is_untranslated_prose("₹200", "200 卢比", "zh"));
        assert!(!is_untranslated_prose("R$50", "50 雷亚尔", "zh"));
        assert!(is_untranslated_prose("Coupon value: R$50.", "优惠券面额：50 美元。", "zh"));
        assert!(!is_untranslated_prose("CHF 120", "120 瑞士法郎", "zh"));
        assert!(!is_untranslated_prose("CHF 120", "120 瑞郎", "zh"));
        assert!(is_untranslated_prose("CHF 120", "120 欧元", "zh"));

        // 3) [R8-P2-3 / R8-QC-P2-1] 日语纯汉字同形词/子串碰撞零误杀（一套/適正在庫/事務所移転/許可以外/高知道路/毎週日曜定休日/週一回/東京都不動産協会），繁中整句照抄仍严拦
        for (src, dst) in [
            ("传统工艺茶器一套展示发表", "伝統工芸茶器一套展示発表"),
            ("适当库存管理表", "適正在庫管理表"),
            ("总公司办公室搬迁通知", "本社事務所移転案内"),
            ("许可范围外项目清单", "許可以外項目一覧"),
            ("高知道路整修计划", "高知道路整備計画"),
            ("每週日定期公休", "毎週日曜定休日"),
            ("每週一次定期配送通知", "週一回定期配送案内"),
            ("東京都不動產協會", "東京都不動産協会"),
        ] {
            assert!(
                !is_untranslated_prose(src, dst, "ja"),
                "[R8-P2-3] 合法日语纯汉字标题绝不可误杀：{src} -> {dst}"
            );
        }
        for echo in ["本店今天不會開門", "下雨就不會開門", "本週日會休息", "他在大學附近租了一間房", "本店今天不會營業"] {
            assert!(is_untranslated_prose(echo, echo, "ja"), "[R8-P2-3] 繁中照抄译日仍须拦截：{echo}");
        }

        // 4) [R8-QC-P1-2 / R8-QC-P1-3 / R8-QC-P2-2 / R8-QC-P2-3] 时钟/比例冒号零误杀、多词英文币种与美金裸截断/短标签核验、reais/real 错脚本、短标签封顶/Up to 同步
        assert!(!is_untranslated_prose("入住时间为 15:00。", "Check-in: 15:00.", "en"));
        assert!(!is_untranslated_prose("Opening time is 09:00.", "营业时间：09:00。", "zh"));
        assert!(!is_untranslated_prose("Store closes at 21:00.", "打烊时间：21:00。", "zh"));
        assert!(!is_untranslated_prose("Aspect ratio is 16:9.", "宽高比：16:9。", "zh"));
        assert!(!is_untranslated_prose("Delivery window: 09:00 - 17:00", "配送时间：09:00 - 17:00", "zh"));
        assert!(is_untranslated_prose("订单总额：100 新台币", "Order total: 500 New Taiwan dollars", "en"));
        assert!(!is_untranslated_prose("订单总额：100 新台币", "Order total: 100 New Taiwan dollars", "en"));
        assert!(is_untranslated_prose("订单总额：100 新西兰元", "Order total: 100 US dollars", "en"));
        assert!(is_untranslated_prose("退款不可超过 50 新西兰元。", "50 New Zealand dollars", "en"));
        assert!(is_untranslated_prose("退款不得超过 50 美元。", "Refund: 50 US dollars", "en"));
        assert!(is_untranslated_prose("Order total: $100", "订单总额：500 美金", "zh"));
        assert!(is_untranslated_prose("退款不可超过 50 美元。", "50 美金", "zh"));
        assert!(!is_untranslated_prose("Order total: $100", "订单总额：100 美金", "zh"));
        assert!(is_untranslated_prose("R$50", "50 reais", "zh"));
        assert!(is_untranslated_prose("R$1", "1 real", "zh"));
        assert!(!is_untranslated_prose("Maximum refund is $50.", "退款封顶：50美元。", "zh"));
        assert!(!is_untranslated_prose("单笔退款封顶五十美元。", "退款封顶：50美元。", "zh"));
        assert!(!is_untranslated_prose("单笔退款上限五十美元。", "Up to: $50.", "en"));
    }

    #[test]
    fn small_crop_short_numeric_unit_translations_are_accepted_while_commercial_truncation_stays_blocked() {
        // 小选区常见原子「数字 + 单位/标签」直译绝不误杀
        for (src, dst, target) in [
            ("2 years", "2年", "zh"),
            ("3 months", "3月", "zh"),
            ("3 months", "3个月", "zh"),
            ("100 points", "100分", "zh"),
            ("Score: 95", "95分", "zh"),
            ("Rating 4.8", "4.8分", "zh"),
            ("No. 5", "5号", "zh"),
            ("Size 38", "38号", "zh"),
            ("No. 1", "#1", "zh"),
            ("3 pieces", "3块", "zh"),
            // [R2-Report P1 #1] 无空格紧贴数字+单位徽章 & 与 flush_han 撞字的常见中文 UI 量词
            ("No.5", "5号", "zh"),
            ("No.1", "#1", "zh"),
            ("No5", "5号", "zh"),
            ("Size38", "38号", "zh"),
            ("2yr", "2年", "zh"),
            ("3mo", "3月", "zh"),
            ("5pts", "5分", "zh"),
            ("3pcs", "3块", "zh"),
            ("2 people", "2人", "zh"),
            ("10 users", "10人", "zh"),
            ("5 stars", "5星", "zh"),
            ("2 devices", "2台", "zh"),
            ("3 machines", "3台", "zh"),
            ("3 points", "3点", "zh"),
            ("5pts", "5点", "zh"),
        ] {
            assert!(
                !is_untranslated_prose(src, dst, target),
                "小选区短数字单位译文不应误判未译：{src} -> {dst}"
            );
        }
        // 数值篡改、跨单位错译与商业条款截断仍必须严格拦截
        assert!(is_untranslated_prose("2 years", "3年", "zh"));
        assert!(is_untranslated_prose("2 years", "2元", "zh"));
        assert!(is_untranslated_prose("100 points", "100年", "zh"));
        assert!(is_untranslated_prose("Score: 95", "95点", "zh"));
        assert!(is_untranslated_prose("No.5", "0.5号", "zh"));
        assert!(is_untranslated_prose("No.5", "4号", "zh"));
        assert!(is_untranslated_prose("-2yr", "2年", "zh"));
        assert!(is_untranslated_prose("100/mo", "100月", "zh"));
        assert!(is_untranslated_prose("No size38", "38号", "zh"));
        assert!(is_untranslated_prose("No people 2", "2人", "zh"));
        assert!(is_untranslated_prose("Max 5 stars", "5星", "zh"));
        assert!(is_untranslated_prose("At least 2 people", "2人", "zh"));
        assert!(is_untranslated_prose("Refund up to $50", "$50", "zh"));
        assert!(is_untranslated_prose("满一百元减二十元", "¥20", "en"));
        assert!(is_untranslated_prose("每人限购三件", "3", "en"));
        // [R1-P1-3..6] 前导小数点、非三位逗号分组、超 2^53 整数精度、斜杠费率、负号翻转与否定 `No` 均须严拦截
        assert!(is_untranslated_prose(".5 years", "5年", "zh"));
        assert!(!is_untranslated_prose(".5 years", "0.5年", "zh"));
        assert!(is_untranslated_prose("1,5 years", "15年", "zh"));
        assert!(is_untranslated_prose("Size 38,40", "3840号", "zh"));
        assert!(is_untranslated_prose("No. 10000000000000001", "10000000000000000号", "zh"));
        assert!(is_untranslated_prose("100 / month", "100月", "zh"));
        assert!(!is_valid_short_numeric_unit_translation("100 / month", "100个月", "zh"));
        assert!(is_untranslated_prose("50 / year", "50年", "zh"));
        assert!(is_untranslated_prose("Score: -5", "5分", "zh"));
        assert!(is_untranslated_prose("-5 points", "5分", "zh"));
        assert!(!is_untranslated_prose("-5 points", "-5分", "zh"));
        assert!(is_untranslated_prose("No size 38", "38号", "zh"));
        assert!(!is_valid_short_numeric_unit_translation("No size 38", "38码", "zh"));
        assert!(is_untranslated_prose("No item 5", "5号", "zh"));
        assert!(is_untranslated_prose("No rank 1", "#1", "zh"));
        assert!(!is_untranslated_prose("No 5", "5号", "zh"));
    }

}
