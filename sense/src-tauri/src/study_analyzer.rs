//! 本地学习统计提取器：从查词、划词、句子/长文/截屏翻译及学习笔记中
//! 提取「高频词（含跨句重复词）」「高频语法与句型（含跨句重复语法）」与「高频易错（词/语法/句型）」。
//!
//! 全部在本地确定性运行，不发起额外模型请求、不增加外部 crate 依赖。

use std::collections::{HashMap, HashSet};

use crate::cache::{StudyEventExample, StudyEventInput};
use crate::lang;

/// 单次提交最多分析的句子数，防止整本书粘贴时拖慢本地落库。
const MAX_SENTENCES_PER_TEXT: usize = 200;
/// 例句截断上限（字符数），控制在紧凑且足够看懂上下文的范围内。
const MAX_EXAMPLE_CHARS: usize = 240;

pub const BOARD_LOOKUP_WORD: &str = "lookup_word";
pub const BOARD_LOOKUP_GRAMMAR: &str = "lookup_grammar";
pub const BOARD_MISTAKE: &str = "mistake";

pub const SUB_WORD_DIRECT: &str = "word";
pub const SUB_WORD_SENTENCE: &str = "sentence_word";
pub const SUB_GRAMMAR: &str = "grammar";
pub const SUB_MISTAKE_WORD: &str = "mistake_word";
pub const SUB_MISTAKE_GRAMMAR: &str = "mistake_grammar";
pub const SUB_MISTAKE_PATTERN: &str = "mistake_pattern";

/// 学习笔记里的一条错误（由前端 zod 校验后送来）。
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudyIssueSignal {
    pub fragment: String,
    pub replacement: String,
    pub category: String,
    pub explanation: String,
    #[serde(default)]
    pub times: Option<i64>,
    #[serde(default)]
    pub sentence: String,
}

/// 学习笔记里的一条重点词汇（由前端 zod 校验后送来）。
#[derive(Debug, Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudyVocabSignal {
    pub term: String,
    #[serde(default)]
    pub pos: String,
    #[serde(default)]
    pub meaning: String,
    #[serde(default)]
    pub synonyms: Vec<String>,
}

fn clip_chars(text: &str, max: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    let mut count = 0usize;
    for ch in flat.chars() {
        if count >= max {
            out.push('…');
            return out;
        }
        out.push(ch);
        count += 1;
    }
    out
}

fn normalize_space_lower(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn contains_han(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(
            ch,
            '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}'
        )
    })
}

fn is_ascii_alpha_word(text: &str) -> bool {
    text.chars().any(|c| c.is_ascii_alphabetic())
        && text
            .chars()
            .all(|c| c.is_ascii_alphabetic() || matches!(c, ' ' | '-' | '\'' | '’'))
}

// ───────────────────────── 句子拆分 ─────────────────────────

const ABBREVIATIONS: &[&str] = &[
    "mr.", "mrs.", "ms.", "dr.", "prof.", "sr.", "jr.", "st.", "inc.", "ltd.", "corp.", "co.",
    "vs.", "etc.", "e.g.", "i.e.", "fig.", "no.", "vol.", "pp.", "al.", "u.s.", "u.k.", "a.m.",
    "p.m.", "jan.", "feb.", "mar.", "apr.", "jun.", "jul.", "aug.", "sep.", "sept.", "oct.",
    "nov.", "dec.",
];

fn ends_with_abbreviation(chunk: &str) -> bool {
    let trimmed = chunk.trim_end_matches(['"', '\'', '”', '’', ')', ']']);
    let last_token = trimmed
        .split_whitespace()
        .last()
        .unwrap_or("")
        .trim_start_matches(['"', '\'', '“', '‘', '(', '['])
        .to_lowercase();
    if ABBREVIATIONS.contains(&last_token.as_str()) {
        return true;
    }
    // 单字母缩写（如 J. K. Rowling）
    last_token.len() == 2
        && last_token.as_bytes()[0].is_ascii_alphabetic()
        && last_token.as_bytes()[1] == b'.'
}

/// 按换行与句末标点拆句，保护缩写、小数和 URL。
pub fn split_sentences(text: &str) -> Vec<String> {
    let mut sentences = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let chars: Vec<char> = trimmed.chars().collect();
        let mut start = 0usize;
        let mut i = 0usize;
        while i < chars.len() {
            let ch = chars[i];
            let is_end = matches!(ch, '.' | '!' | '?' | '。' | '！' | '？');
            if is_end {
                let next = chars.get(i + 1).copied();
                let prev = i.checked_sub(1).and_then(|idx| chars.get(idx).copied());
                // 小数点 / 版本号 / 网址（后紧跟字母数字或无空白）不断句
                if ch == '.' {
                    let digit_decimal = prev.is_some_and(|c| c.is_ascii_digit())
                        && next.is_some_and(|c| c.is_ascii_digit());
                    let joined_identifier = next.is_some_and(|c| c.is_alphanumeric() || c == '/' || c == '.');
                    if digit_decimal || joined_identifier {
                        i += 1;
                        continue;
                    }
                }
                let mut end = i + 1;
                while end < chars.len() && matches!(chars[end], '"' | '\'' | '”' | '’' | ')' | ']' | '」' | '』') {
                    end += 1;
                }
                let piece: String = chars[start..end].iter().collect();
                if ch == '.' && ends_with_abbreviation(&piece) {
                    i = end;
                    continue;
                }
                let clean = piece.trim();
                if !clean.is_empty() {
                    sentences.push(clean.to_string());
                    if sentences.len() >= MAX_SENTENCES_PER_TEXT {
                        return sentences;
                    }
                }
                start = end;
                while start < chars.len() && chars[start].is_whitespace() {
                    start += 1;
                }
                i = start;
                continue;
            }
            i += 1;
        }
        if start < chars.len() {
            let tail: String = chars[start..].iter().collect();
            let clean = tail.trim();
            if !clean.is_empty() {
                sentences.push(clean.to_string());
                if sentences.len() >= MAX_SENTENCES_PER_TEXT {
                    return sentences;
                }
            }
        }
    }
    sentences
}

// ───────────────────────── 英文内容词提取与安全词形还原 ─────────────────────────

const STOP_WORDS: &[&str] = &[
    "the", "and", "for", "that", "this", "with", "from", "have", "has", "had", "was", "were",
    "are", "been", "being", "will", "would", "could", "should", "shall", "may", "might", "must",
    "can", "cannot", "not", "but", "you", "your", "yours", "yourself", "our", "ours", "ourselves",
    "they", "them", "their", "theirs", "themselves", "she", "her", "hers", "herself", "him", "his",
    "himself", "its", "itself", "who", "whom", "whose", "which", "what", "when", "where", "why",
    "how", "all", "any", "both", "each", "few", "more", "most", "other", "some", "such", "than",
    "too", "very", "just", "also", "only", "own", "same", "then", "now", "here", "there", "out",
    "off", "over", "under", "again", "further", "once", "into", "onto", "about", "above", "below",
    "between", "through", "during", "before", "after", "while", "until", "since", "because",
    "although", "though", "unless", "whether", "either", "neither", "nor", "yet", "still", "even",
    "ever", "never", "always", "often", "sometimes", "already", "soon", "well", "really", "quite",
    "rather", "almost", "enough", "much", "many", "lot", "lots", "little", "less", "least", "good",
    "better", "best", "bad", "worse", "worst", "big", "small", "new", "old", "long", "short",
    "high", "low", "great", "right", "left", "first", "last", "next", "back", "down", "away",
    "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "hundred",
    "thousand", "million", "day", "days", "time", "times", "year", "years", "way", "ways", "man",
    "men", "woman", "women", "people", "person", "thing", "things", "something", "anything",
    "nothing", "everything", "someone", "anyone", "everyone", "nobody", "everybody", "somebody",
    "make", "made", "take", "took", "taken", "come", "came", "give", "gave", "given", "get", "got",
    "gotten", "know", "knew", "known", "think", "thought", "see", "saw", "seen", "want", "use",
    "used", "find", "found", "tell", "told", "ask", "work", "seem", "feel", "felt", "try", "leave",
    "call", "keep", "kept", "let", "begin", "began", "begun", "help", "talk", "turn", "start",
    "show", "hear", "heard", "play", "run", "ran", "move", "live", "say", "said", "says", "does",
    "did", "done", "doing", "going", "goes", "went", "gone", "look", "like", "need", "put", "set",
    "yes", "yeah", "okay", "please", "thank", "thanks", "hello", "hey", "hi", "bye", "sorry",
    "dont", "doesnt", "didnt", "wont", "wouldnt", "cant", "couldnt", "shouldnt", "isnt", "arent",
    "wasnt", "werent", "havent", "hasnt", "hadnt", "youre", "theyre", "were", "ive", "youve",
    "weve", "theyve", "thats", "theres", "heres", "whats", "whos", "lets", "ill", "youll", "well",
    "theyll", "hed", "shed", "youd", "theyd",
];

/// 不应粗暴去尾缀的常见词（避免 business → busines、series → serie 等破坏）。
const LEMMA_EXCEPTIONS: &[&str] = &[
    "business", "series", "species", "process", "access", "address", "progress", "success",
    "focus", "status", "campus", "bonus", "virus", "plus", "minus", "chaos", "crisis", "basis",
    "analysis", "thesis", "axis", "across", "unless", "perhaps", "always", "towards", "news",
    "lens", "gas", "bus", "bias", "atlas", "canvas", "chorus", "consensus", "apparatus",
    "united", "wicked", "naked", "sacred", "beloved", "aged", "learned", "bed", "red", "fed",
    "led", "wed", "shed", "fled", "bred", "sped", "bled", "need", "feed", "seed", "weed",
    "speed", "bleed", "breed", "proceed", "succeed", "exceed", "indeed", "heed", "deed", "greed",
    "steed", "creed", "hundred", "kindred", "hatred", "morning", "evening", "ceiling", "wedding",
    "building", "meeting", "feeling", "meaning", "setting", "training", "marketing", "pricing",
    "shipping", "clothing", "funding", "ranking", "listing", "warning", "opening", "closing",
    "finding", "briefing", "hearing", "booking", "billing", "pending", "string", "spring",
    "bring", "king", "ring", "sing", "wing", "swing", "cling", "fling", "sting", "sling",
    "boring", "during", "sibling", "darling", "sterling", "offspring", "lightning",
];

fn irregular_lemma(word: &str) -> Option<&'static str> {
    Some(match word {
        "wrote" | "written" => "write",
        "spoke" | "spoken" => "speak",
        "chose" | "chosen" => "choose",
        "broke" | "broken" => "break",
        "forgot" | "forgotten" => "forget",
        "drove" | "driven" => "drive",
        "rose" | "risen" => "rise",
        "fell" | "fallen" => "fall",
        "flew" | "flown" => "fly",
        "grew" | "grown" => "grow",
        "threw" | "thrown" => "throw",
        "drew" | "drawn" => "draw",
        "wore" | "worn" => "wear",
        "bore" | "borne" | "born" => "bear",
        "tore" | "torn" => "tear",
        "stole" | "stolen" => "steal",
        "froze" | "frozen" => "freeze",
        "hid" | "hidden" => "hide",
        "bit" | "bitten" => "bite",
        "ate" | "eaten" => "eat",
        "drank" | "drunk" => "drink",
        "sang" | "sung" => "sing",
        "swam" | "swum" => "swim",
        "shook" | "shaken" => "shake",
        "forgave" | "forgiven" => "forgive",
        "forbade" | "forbidden" => "forbid",
        "built" => "build",
        "sent" => "send",
        "spent" => "spend",
        "lent" => "lend",
        "bent" => "bend",
        "meant" => "mean",
        "dealt" => "deal",
        "slept" => "sleep",
        "swept" => "sweep",
        "wept" => "weep",
        "bought" => "buy",
        "brought" => "bring",
        "caught" => "catch",
        "taught" => "teach",
        "fought" => "fight",
        "sought" => "seek",
        "sold" => "sell",
        "held" => "hold",
        "understood" => "understand",
        "stood" => "stand",
        "paid" => "pay",
        "laid" => "lay",
        "met" => "meet",
        "led" => "lead",
        "fed" => "feed",
        "read" => "read",
        "won" => "win",
        "lost" => "lose",
        "shot" => "shoot",
        "sat" => "sit",
        "stuck" => "stick",
        "struck" => "strike",
        "hung" => "hang",
        "dug" => "dig",
        "putted" => "putt",
        "died" => "die",
        "lied" => "lie",
        "tied" => "tie",
        "vied" => "vie",
        "agreed" => "agree",
        "disagreed" => "disagree",
        "freed" => "free",
        "guaranteed" => "guarantee",
        "decreed" => "decree",
        "refereed" => "referee",
        "overseen" => "oversee",
        "foreseen" => "foresee",
        "buses" => "bus",
        "gases" => "gas",
        "lenses" => "lens",
        "quizzes" => "quiz",
        "pluses" => "plus",
        "biases" => "bias",
        "aliases" => "alias",
        "bonuses" => "bonus",
        "statuses" => "status",
        "campuses" => "campus",
        "viruses" => "virus",
        "focuses" => "focus",
        "choruses" => "chorus",
        "canvases" => "canvas",
        "atlases" => "atlas",
        "children" => "child",
        "feet" => "foot",
        "teeth" => "tooth",
        "mice" => "mouse",
        "criteria" => "criterion",
        "phenomena" => "phenomenon",
        "analyses" => "analysis",
        "crises" => "crisis",
        "theses" => "thesis",
        "hypotheses" => "hypothesis",
        "indices" => "index",
        "matrices" => "matrix",
        _ => return None,
    })
}

fn is_vowel(b: u8) -> bool {
    matches!(b, b'a' | b'e' | b'i' | b'o' | b'u')
}

/// 复数/三单以 `-ches` 结尾但原形以 `-che` 结尾的常见词（不能直接去掉 `es`）。
const CHE_SILENT_E_PLURALS: &[&str] = &[
    "caches", "aches", "headaches", "avalanches", "niches", "psyches", "brioches",
];

/// 以 `-ed` / `-ing` 结尾去掉后缀后仍明确**不**补回静音 `e` 的常见词干（兜底保护如 `belonged`/`budgeted`/`targeted`/`interpreted`）。
const NON_SILENT_E_STEMS: &[&str] = &[
    "belong", "prolong", "budget", "target", "market", "interpret", "develop", "envelop",
    "happen", "listen", "open", "offer", "order", "enter", "answer", "cover", "discover",
    "recover", "deliver", "remember", "consider", "wonder", "suffer", "differ", "gather",
    "bother", "follow", "allow", "borrow", "limit", "edit", "audit", "credit", "benefit",
    "exit", "merit", "inherit", "exhibit", "prohibit", "visit", "wait", "fail", "mail",
    "sail", "detail", "prevail", "clean", "learn", "earn", "burn", "turn", "return", "warn",
    "concern", "confirm", "form", "inform", "perform", "transform", "claim", "aim", "seem",
    "stream", "dream", "team", "join", "train", "gain", "rain", "strain", "drain", "explain",
    "maintain", "contain", "obtain", "retain", "sustain", "remain", "complain", "entertain",
    "attain", "detain", "assign", "sign", "design", "resign", "align", "point", "print",
    "paint", "count", "mount", "account", "round", "found", "sound", "land", "hand", "mind",
    "remind", "bond", "respond", "expand", "demand", "command", "recommend", "attend",
    "intend", "extend", "defend", "depend", "append", "suspend", "blend", "tend", "pretend",
    "avoid", "upload", "download", "load", "help", "work", "walk", "talk", "look", "cook",
    "book", "check", "click", "pick", "pack", "back", "track", "block", "lock", "mark",
    "park", "start", "want", "test", "post", "host", "list", "last", "cost", "report",
    "support", "export", "import", "sort", "play", "stay", "enjoy", "employ", "deploy",
    "destroy", "delay", "show", "know", "grow", "throw", "flow", "glow", "slow", "snow",
    "review", "preview", "interview", "renew", "relax", "focus", "cancel", "travel", "label",
    "model", "level", "signal", "equal", "control", "install", "scroll", "roll", "pull",
    "fill", "call", "kill", "spell", "smell", "bring", "ring", "sing", "swing", "hang",
    "treat", "repeat", "defeat", "retreat", "cheat", "heat", "beat", "seat", "greet", "meet",
    "suit", "recruit", "shoot", "shout", "doubt", "float", "coat", "pilot", "pivot",
    "ticket", "pocket", "rocket", "socket", "bucket", "jacket", "packet", "bracket",
    "blanket", "carpet", "tablet", "wallet", "regret", "forget", "reset", "offset", "upset",
    "object", "subject", "project", "reject", "inject", "eject", "detect", "protect",
    "collect", "select", "reflect", "connect", "correct", "direct", "expect", "inspect",
    "respect", "suspect", "affect", "effect", "infect", "perfect", "elect", "neglect",
    "attract", "contract", "extract", "distract", "interact", "react", "subtract", "abstract",
    "contact", "impact", "compact", "enact", "restrict", "predict", "convict", "depict",
    "inflict", "conflict", "construct", "instruct", "destruct", "obstruct", "conduct",
    "deduct", "adopt", "adapt", "accept", "attempt", "prompt", "tempt", "exempt", "interrupt",
    "corrupt", "disrupt", "encrypt", "decrypt", "exist", "insist", "assist", "consist",
    "persist", "resist", "coexist", "adjust", "trust", "entrust", "distrust", "exhaust",
    "roast", "toast", "boast", "coast", "invest", "harvest", "protest", "contest", "detest",
    "digest", "suggest", "request", "arrest", "rest", "twist", "boost", "broadcast",
    "forecast", "contrast", "shift", "drift", "lift", "craft", "draft", "risk", "mask",
    "task", "grasp", "clasp", "camp", "stamp", "jump", "pump", "dump", "bump", "equip",
    "pair", "repair", "impair", "chair", "pour", "tour", "scour", "devour", "haul", "foul",
    "raid", "head", "spread", "tread", "plead", "clear", "appear", "disappear", "fear",
    "near", "hear", "bear", "wear", "tear", "swear", "steer", "cheer", "peer", "engineer",
    "volunteer", "pioneer", "monitor", "factor", "mentor", "sponsor", "mirror", "tailor",
    "anchor", "harbor", "labor", "favor", "honor", "color", "humor", "rumor", "author",
    "censor", "doctor", "tutor", "factor", "vector", "sector", "refactor", "trigger",
    "render", "filter", "master", "foster", "cluster", "register", "deliver", "transfer",
    "prefer", "refer", "defer", "infer", "confer", "occur", "recur", "incur", "concur",
    "deter", "alter", "enter", "center", "scatter", "matter", "shatter", "flatter", "chatter",
    "whisper", "prosper", "temper", "hamper", "tamper", "pamper", "wander", "ponder",
    "render", "tender", "hinder", "linger", "finger", "hunger", "anger", "danger", "trigger",
    "stagger", "swagger", "mirror", "error", "terror",
    "arc", "combat", "murmur", "boycott", "butt", "purr", "readd",
    "bias", "unbias", "alias", "atlas", "canvas", "gas", "harass", "arras",
    "refocus", "bonus", "campus", "status", "virus", "chorus", "consensus",
    "census", "minus", "sinus", "crocus", "fungus", "nimbus", "plus", "bus", "stylus",
    "trellis", "sever", "flat", "unflat", "arid", "myriad", "lens", "salad", "weir", "zinc",
    "abatis", "caddis", "camus", "extrados", "peplos", "coffin", "uncoffin", "muslin",
    "button", "unbutton", "canton", "blazon", "neighbor", "arbor", "unharbor",
];

/// 去掉 `-ed` / `-ing` 后明确需要补回静音 `e` 的精确词干表（覆盖全部常见静音 `e` 动词，与规则层互补，统一服务 `-ed` 与 `-ing`）。
const SILENT_E_EXACT_STEMS: &[&str] = &[
    // -se / -ze / -ce / -ge / -ve（部分短词或非规则覆盖词）
    "us", "abus", "accus", "amus", "confus", "excus", "fus", "refus", "infus", "diffus", "misus", "reus",
    "caus", "paus", "clos", "chos", "expos", "impos", "propos", "suppos", "compos", "dispos", "oppos", "depos",
    "dos", "los", "nos", "pos", "ros", "rais", "prais", "aris", "advis", "revis", "devis", "supervis", "surpris",
    "compromis", "promis", "exercis", "increas", "decreas", "releas", "pleas", "ceas", "eas", "teas", "leas",
    "greas", "chas", "purchas", "bas", "cas", "eras", "phas", "phras", "rephras", "paraphras", "sens", "licens",
    "condens", "dispens", "rins", "pars", "revers", "convers", "immers", "dispers", "endors", "nurs", "curs",
    "purs", "reimburs", "collaps", "elaps", "relaps", "eclips", "glimps", "brows", "drows", "rous", "arous",
    "hous", "espous", "siz", "resiz", "priz", "freez", "squeez", "breez", "sneez", "gaz", "amaz", "blaz",
    "graz", "doz", "seiz",
    // -nge（仅真 -ge 词干，绝不包含 belong / prolong / hang / ring / sing）
    "chang", "exchang", "arrang", "rang", "rearrang", "challeng", "aveng", "reveng", "scaveng",
    "hing", "fring", "cring", "spong", "plung", "loung",
    // -re（-are / -ore / -ire / -ure）
    "shar", "car", "dar", "far", "spar", "star", "glar", "flar", "scar", "snar", "squar", "bar", "par",
    "prepar", "declar", "compar", "ignor", "explor", "restor", "stor", "scor", "bor", "cor", "ador", "implor",
    "deplor", "snor",
    // -te / -de / -ke / -me / -ne / -pe / -be / -le / -ue / -che / -the
    "complet", "delet", "compet", "deplet", "excret", "secret", "creat", "recreat", "relat", "correlat",
    "translat", "dat", "updat", "outdat", "backdat", "rat", "stat", "restat", "overstat", "understat",
    "rotat", "notat", "annotat", "dictat", "mutat", "debat", "skat", "plat", "grat", "hat", "mat", "inflat",
    "deflat", "not", "denot", "promot", "demot", "devot", "quot", "vot", "mut", "commut", "comput", "disput",
    "execut", "persecut", "prosecut", "refut", "salut", "substitut", "constitut", "institut", "distribut",
    "contribut", "attribut", "dilut", "pollut", "reput", "rout", "rerout", "writ", "rewrit", "overwrit",
    "underwrit", "cit", "recit", "excit", "incit", "invit", "ignit", "unit", "reunit", "wast", "tast", "past",
    "cod", "decod", "encod", "erod", "explod", "implod", "corrod", "mod",
    "mak", "tak", "mistak", "overtak", "undertak", "bak", "wak", "awak", "fak", "rak", "shak", "brak", "stak",
    "snak", "lik", "dislik", "hik", "bik", "spik", "strik", "chok", "jok", "pok", "provok", "invok", "revok",
    "evok", "smok", "strok", "rebuk",
    "nam", "renam", "fram", "refram", "blam", "flam", "tam", "tim", "prim", "chim", "rhym", "com", "becom",
    "overcom", "welcom", "hom", "consum", "assum", "presum", "resum", "perfum", "costum",
    "defin", "redefin", "refin", "confin", "combin", "declin", "inclin", "reclin", "outlin", "underlin",
    "streamlin", "lin", "min", "fin", "shin", "ton", "phon", "postpon", "clon", "dron", "zon", "tun", "prun",
    "interven", "conven", "superven", "contraven",
    "typ", "wip", "pip", "escap", "shap", "reshap", "scrap", "drap", "hop", "cop", "elop", "mop", "rop",
    "scop", "slop", "grop",
    "describ", "prescrib", "subscrib", "unsubscrib", "transcrib", "inscrib", "proscrib", "brib", "prob",
    "fil", "profil", "compil", "smil", "pil", "til", "whil", "exil", "reconcil", "styl", "scal", "rescal",
    "upscal", "downscal", "exhal", "inhal", "rul", "overrul", "schedul",
    "continu", "discontinu", "argu", "valu", "revalu", "devalu", "issu", "reissu", "pursu", "rescu", "ensu",
    "queu", "glu",
    "cach", "ach", "breath", "bath", "cloth", "sooth", "loath", "sheath", "unsheath", "seeth", "writh",
    // 5 字母短词干补齐（saved / moved / lived / loved / given / noted / based 等）
    "sav", "mov", "liv", "lov", "hav", "giv", "wav", "pav", "div", "hir", "fir", "wir", "tir", "cur",
    "fac", "rac", "pac", "lac", "pag", "rag", "wag", "cag", "fad", "wad", "hid", "rid",
    // [R2-Report P1 #2] 高频 -ine / -ere / -ede / -ege / -gue / -se / -ue / -eat 静音 e 词干补齐
    "determin", "predetermin", "examin", "reexamin", "imagin", "reimagin", "undermin", "illumin",
    "disciplin", "entwin", "intertwin", "enshrin", "destin", "quarantin", "recombin", "outshin",
    "sidelin", "headlin", "deadlin", "pipelin", "baselin", "guidelin", "timelin", "redlin", "inlin",
    "interfer", "adher", "coher", "inher", "rever", "persever", "supersed", "imped",
    "alleg", "oblig", "privileg", "besieg", "disclos", "enclos", "foreclos", "diagnos", "choos", "loos",
    "transpos", "superimpos", "juxtapos", "decompos", "recompos", "repos",
    "mous", "dous", "grous", "carous", "blous",
    "intrigu", "plagu", "fatigu", "leagu", "catalogu", "dialogu", "enqueu", "dequeu",
    "overvalu", "undervalu", "subdu", "imbu", "accru", "constru", "misconstru", "barbecu",
    "uncreat", "procreat", "miscreat", "permeat", "delineat", "nauseat",
    "expedit", "defam", "bronz", "daz", "flut", "fluk", "asham", "distast",
    "aton", "inton", "condon", "rezon", "enthron", "dethron", "finetun", "attun", "immun", "commun",
    "underscor", "shor", "por", "gor",
];

/// 去掉 `-ed` / `-ing` 后判断是否需要补回静音 `e`（`-ed` 与 `-ing` 共用同一套规则，保证词形完全一致）。
fn needs_silent_e(stem: &str) -> bool {
    if stem.len() < 2 || NON_SILENT_E_STEMS.contains(&stem) {
        return false;
    }
    if SILENT_E_EXACT_STEMS.contains(&stem) {
        return true;
    }
    let b = stem.as_bytes();
    let n = b.len();
    // 1. 以 v 或 c 结尾（英语中规则变形不加 k 的 `-c` 词干与 `-v` 词干几乎 100% 是 `-ce` / `-ve`，排除 `sync`/`resync`/`arc`/`zinc`）
    if b[n - 1] == b'v' || (b[n - 1] == b'c' && !stem.ends_with("sync")) {
        return true;
    }
    // 2. `-dg` / `-rg`（judge/bridge/charge/merge/urge/enlarge）与多音节 `-ag`（manage/damage/engage/encourage/leverage）
    if stem.ends_with("dg") || stem.ends_with("rg") || (n >= 4 && stem.ends_with("ag")) {
        return true;
    }
    // 3. 辅音 + l（音节尾 `-le`：handle/enable/disable/settle/couple/sample/cycle/toggle/puzzle/shuffle）
    if n >= 3
        && b[n - 1] == b'l'
        && matches!(b[n - 2], b'b' | b'c' | b'd' | b'f' | b'g' | b'k' | b'p' | b't' | b'z')
    {
        return true;
    }
    // 4. `-iz` / `-yz`（analyze/recognize/organize/optimize...）与多音节英式 `-is`
    if stem.ends_with("iz") || stem.ends_with("yz") || (n >= 5 && stem.ends_with("is")) {
        return true;
    }
    // 5. `-ate` 动词（>=4 字母，仅排除 `a`/`e`/`o` 构成的双元音 `eat`/`oat`，完整覆盖 `-iate` / `-uate` 如 appreciate/evaluate/initiate/negotiate）
    if n >= 4 && stem.ends_with("at") && !matches!(b[n - 3], b'a' | b'e' | b'o') {
        return true;
    }
    // 6. 非双元音的 `-ir` / `-ur` / `-ul` / `-id` / `-ud` / `-ad`
    if stem.ends_with("ir") && !stem.ends_with("air") && !stem.ends_with("oir") && !stem.ends_with("eir") {
        return true;
    }
    if stem.ends_with("ur") && !stem.ends_with("our") && !stem.ends_with("aur") {
        return true;
    }
    if stem.ends_with("ul") && !stem.ends_with("aul") && !stem.ends_with("oul") {
        return true;
    }
    if stem.ends_with("ud") && !stem.ends_with("aud") && !stem.ends_with("oud") && !stem.ends_with("eud") {
        return true;
    }
    if stem.ends_with("id") && !stem.ends_with("aid") && !stem.ends_with("oid") {
        return true;
    }
    if n >= 4 && stem.ends_with("ad") && !stem.ends_with("oad") && !stem.ends_with("ead") {
        return true;
    }
    // 7. 系统性静音 `e` 尾簇：`-os(e)` / 非 `-ous` 的 `-us(e)` / `-as(e)` / 非 `-ceed` 的 `-ced(e)` / `-ers(e)` / `-urs(e)` / `-ens(e)` / `-aps(e)` / `-u(e)`（排除 `-au`/`-eu`）与 `-queu(e)` / `-az(e)`/`-ez(e)`/`-oz(e)`/`-uz(e)` / 常见复合词根
    if n >= 3 && stem.ends_with("os") {
        return true;
    }
    if n >= 3 && stem.ends_with("us") && !stem.ends_with("ous") {
        return true;
    }
    if n >= 3 && stem.ends_with("as") {
        return true;
    }
    if n >= 5 && stem.ends_with("ced") && !stem.ends_with("ceed") {
        return true;
    }
    if n >= 4
        && (stem.ends_with("ers")
            || stem.ends_with("urs")
            || stem.ends_with("ens")
            || stem.ends_with("aps"))
    {
        return true;
    }
    if (n >= 3 && b[n - 1] == b'u' && !stem.ends_with("au") && !stem.ends_with("eu"))
        || stem.ends_with("queu")
    {
        return true;
    }
    if n >= 4
        && (stem.ends_with("az")
            || stem.ends_with("ez")
            || stem.ends_with("oz")
            || stem.ends_with("uz"))
    {
        return true;
    }
    if n >= 5
        && (stem.ends_with("lut")
            || stem.ends_with("tribut")
            || stem.ends_with("stitut")
            || stem.ends_with("secut")
            || stem.ends_with("comput")
            || stem.ends_with("commut")
            || stem.ends_with("disput")
            || stem.ends_with("refut")
            || stem.ends_with("salut")
            || stem.ends_with("execut")
            || stem.ends_with("scrib"))
    {
        return true;
    }
    false
}

/// 去掉 `-ed` / `-ing` 后的双写尾辅音判断（至少 4 字母防把 `add`/`err`/`ebb` 削成 2 字母，保护美式 `enroll` 及 `boycott`/`butt`/`purr`/`call`/`install`/`roll`）。
fn strip_doubled_consonant(stem: &str) -> Option<&str> {
    let b = stem.as_bytes();
    if b.len() < 4 || b[b.len() - 1] != b[b.len() - 2] || is_vowel(b[b.len() - 1]) {
        return None;
    }
    if matches!(stem, "boycott" | "butt" | "purr" | "readd") {
        return None;
    }
    let last = b[b.len() - 1];
    if last == b'l' {
        if matches!(
            stem,
            "controll" | "patroll" | "compell" | "expell" | "impell" | "propell" | "repell" | "rebell" | "excell" | "cancell" | "travell" | "labell" | "modell" | "levell" | "signall"
        ) {
            return Some(&stem[..stem.len() - 1]);
        }
        return None;
    }
    if matches!(last, b's' | b'z' | b'f') {
        return None;
    }
    Some(&stem[..stem.len() - 1])
}

/// 轻量安全词形归一：合并常见复数与常规过去式/进行时，保留原义且不破坏静音 `e` 与例外词。
pub fn lemmatize_en(raw: &str) -> String {
    let w = raw.to_ascii_lowercase();
    // 仅对纯 ASCII 字母词做词尾切片，防止多字节 UTF-8 字符上按字节索引切片触发 panic
    if !w.bytes().all(|b| b.is_ascii_alphabetic()) {
        return w;
    }
    if let Some(irr) = irregular_lemma(&w) {
        return irr.to_string();
    }
    if w.len() < 4 {
        return w;
    }
    if LEMMA_EXCEPTIONS.contains(&w.as_str()) {
        return w;
    }
    match w.as_str() {
        "dying" => return "die".to_string(),
        "lying" => return "lie".to_string(),
        "tying" => return "tie".to_string(),
        "vying" => return "vie".to_string(),
        _ => {}
    }

    // 复数 / 三单 -ies -> -y (studies -> study, policies -> policy)
    if w.len() >= 5 && w.ends_with("ies") && !is_vowel(w.as_bytes()[w.len() - 4]) {
        return format!("{}y", &w[..w.len() - 3]);
    }
    // -ches / -shes / -xes / -zzes / -sses -> 去掉 es（保护 caches/aches 等 -che 静音 e 词；单 z 的 -zes 只去 s：analyzes -> analyze, sizes -> size）
    if w.len() >= 5 && w.ends_with("ches") {
        if CHE_SILENT_E_PLURALS.contains(&w.as_str()) {
            return w[..w.len() - 1].to_string();
        }
        return w[..w.len() - 2].to_string();
    }
    if w.len() >= 5
        && (w.ends_with("shes")
            || w.ends_with("xes")
            || w.ends_with("zzes")
            || w.ends_with("sses"))
    {
        return w[..w.len() - 2].to_string();
    }
    // 一般复数 / 三单 -s（含单 z 的 -zes -> -ze，排除 -ss / -us / -is / -os）
    if w.len() >= 4
        && w.ends_with('s')
        && !matches!(
            w.as_bytes()[w.len() - 2],
            b's' | b'u' | b'i' | b'o'
        )
    {
        return w[..w.len() - 1].to_string();
    }
    // -ied -> -y (studied -> study, applied -> apply)
    if w.len() >= 5 && w.ends_with("ied") {
        return format!("{}y", &w[..w.len() - 3]);
    }
    // -ed（支持 5 字母常见静音 e 词如 saved/moved/noted/based 与双写辅音还原）
    if w.len() >= 5 && w.ends_with("ed") {
        let stem = &w[..w.len() - 2];
        if let Some(dedup) = strip_doubled_consonant(stem) {
            return dedup.to_string();
        }
        if needs_silent_e(stem) {
            return format!("{stem}e");
        }
        // 5 字母非静音 e 过去式（如 asked/acted/ended/added）与 >=6 字母常规过去式统一返回 stem
        if w.len() >= 6
            || matches!(
                w.as_str(),
                "asked" | "acted" | "ended" | "added" | "aided" | "aimed" | "armed" | "mixed" | "fixed" | "taxed" | "owned" | "erred" | "ebbed" | "arced"
            )
        {
            return stem.to_string();
        }
        return w;
    }
    // -ing（与 -ed 共享同一套静音 e 与双写还原规则）
    if w.len() >= 6 && w.ends_with("ing") {
        let stem = &w[..w.len() - 3];
        if let Some(dedup) = strip_doubled_consonant(stem) {
            return dedup.to_string();
        }
        if needs_silent_e(stem) {
            return format!("{stem}e");
        }
        return stem.to_string();
    }
    w
}

fn is_stop_word(word: &str) -> bool {
    STOP_WORDS.contains(&word)
}

fn looks_like_code_or_url(token: &str) -> bool {
    token.contains("://")
        || token.contains('@')
        || token.contains('/')
        || token.contains('\\')
        || token.contains('_')
        || token.contains("::")
        || token.contains('(')
        || token.contains(')')
        || token.starts_with("www.")
        || token.chars().any(|c| c.is_ascii_digit())
}

fn has_internal_camel_case(token: &str) -> bool {
    let mut seen_lower = false;
    for ch in token.chars() {
        if ch.is_ascii_lowercase() {
            seen_lower = true;
        } else if ch.is_ascii_uppercase() && seen_lower {
            return true;
        }
    }
    false
}

/// 从单句英文中提取去重后的内容词（已安全词形归一、过滤停用词/网址/代码标识符）。
pub fn extract_sentence_words(sentence: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw_piece in sentence.split_whitespace() {
        if looks_like_code_or_url(raw_piece) {
            continue;
        }
        // 按常见标点再切开（保留词内连字符与撇号）
        for sub in raw_piece.split(|c: char| !c.is_ascii_alphabetic() && c != '-' && c != '\'' && c != '’') {
            let trimmed = sub.trim_matches(|c| matches!(c, '-' | '\'' | '’'));
            if trimmed.len() < 3 || trimmed.len() > 36 {
                continue;
            }
            if has_internal_camel_case(trimmed) {
                continue;
            }
            // 全大写 2–5 字母缩写（API、HTTP、SQL、URL）不当普通学习词汇
            if trimmed.len() <= 5 && trimmed.chars().all(|c| c.is_ascii_uppercase()) {
                continue;
            }
            // 去掉所有格 's，跳过带缩写的词（don't / it's 等由停用词或语法捕获）
            let clean = trimmed
                .strip_suffix("'s")
                .or_else(|| trimmed.strip_suffix("’s"))
                .unwrap_or(trimmed);
            if clean.contains('\'') || clean.contains('’') || clean.len() < 3 {
                continue;
            }
            if !clean.chars().all(|c| c.is_ascii_alphabetic() || c == '-') {
                continue;
            }
            let lower = clean.to_ascii_lowercase();
            if is_stop_word(&lower) {
                continue;
            }
            let lemma = lemmatize_en(&lower);
            if lemma.len() < 3 || is_stop_word(&lemma) {
                continue;
            }
            if seen.insert(lemma.clone()) {
                out.push(lemma);
            }
        }
    }
    out
}

// ───────────────────────── 英文语法与句型识别（24 类高频学习结构） ─────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GrammarMatch {
    pub key: &'static str,
    pub label: &'static str,
    pub formula: &'static str,
    pub explanation: &'static str,
}

/// 常见不规则过去分词（用于精准识别完成时与被动语态，避免误把普通名词/形容词当分词）。
const IRREGULAR_V3: &[&str] = &[
    "been", "done", "gone", "seen", "taken", "given", "known", "shown", "written", "spoken",
    "chosen", "broken", "forgotten", "driven", "risen", "fallen", "flown", "grown", "thrown",
    "drawn", "worn", "borne", "born", "torn", "stolen", "frozen", "hidden", "bitten", "eaten",
    "drunk", "sung", "swum", "shaken", "forgiven", "forbidden", "made", "built", "sent", "spent",
    "lent", "bent", "meant", "dealt", "slept", "swept", "bought", "brought", "caught", "taught",
    "fought", "sought", "sold", "held", "understood", "stood", "paid", "laid", "met", "led",
    "fed", "read", "won", "lost", "shot", "sat", "stuck", "struck", "hung", "dug", "said",
    "told", "found", "thought", "felt", "kept", "left", "heard", "run", "begun", "become",
    "come", "put", "set", "cut", "hit", "hurt", "let", "shut", "spread", "cost", "split",
    "known", "proven", "gotten", "got",
];

/// 常见非动词分词的 -ed 词（名词/副词/典型系表形容词，避免被动语态误报）。
const NOT_PASSIVE_ED: &[&str] = &[
    "bed", "red", "sled", "shed", "seed", "need", "feed", "speed", "indeed", "hundred",
    "interested", "tired", "excited", "bored", "worried", "surprised", "amazed", "confused",
    "disappointed", "satisfied", "pleased", "crowded", "located", "married", "divorced",
    "scared", "frightened", "embarrassed", "exhausted", "relaxed", "ashamed", "qualified",
    "experienced", "educated", "complicated", "sophisticated", "advanced", "limited", "related",
    "connected", "based", "supposed", "used", "accustomed", "addicted", "committed", "dedicated",
    "devoted", "engaged", "involved", "prepared", "ready", "closed", "united", "naked", "sacred",
    "wicked", "beloved", "aged", "fixed", "mixed",
];

const NOT_PROGRESSIVE_ING: &[&str] = &[
    "thing", "something", "anything", "nothing", "everything", "morning", "evening", "spring",
    "string", "king", "ring", "wing", "ceiling", "wedding", "building", "meeting", "feeling",
    "meaning", "during", "boring", "interesting", "amazing", "exciting", "surprising",
    "confusing", "disappointing", "challenging", "promising", "outstanding", "willing",
    "missing", "remaining", "following", "existing", "leading", "growing", "rising", "falling",
    "living", "working", "parking", "swimming", "shopping", "marketing", "training", "pricing",
    "shipping", "clothing", "funding", "sibling", "darling", "lightning", "offspring",
];

const ADVERB_BRIDGE: &[&str] = &[
    "not", "never", "always", "already", "just", "ever", "still", "often", "recently", "finally",
    "nearly", "almost", "completely", "fully", "widely", "usually", "frequently", "commonly",
    "actively", "currently", "constantly", "gradually", "carefully", "quickly", "slowly",
    "easily", "clearly", "strongly", "greatly", "largely", "mostly", "partly", "simply",
    "really", "actually", "probably", "possibly", "certainly", "definitely", "barely", "hardly",
    "rarely", "seldom", "merely", "also", "even", "now", "being", "been",
];

const GERUND_VERBS: &[&str] = &[
    "enjoy", "enjoys", "enjoyed", "avoid", "avoids", "avoided", "suggest", "suggests", "suggested",
    "consider", "considers", "considered", "finish", "finishes", "finished", "mind", "minds",
    "minded", "practice", "practices", "practiced", "risk", "risks", "risked", "admit", "admits",
    "admitted", "deny", "denies", "denied", "delay", "delays", "delayed", "postpone", "postpones",
    "postponed", "recommend", "recommends", "recommended", "keep", "keeps", "kept", "imagine",
    "imagines", "imagined", "appreciate", "appreciates", "appreciated",
];

const INFINITIVE_VERBS: &[&str] = &[
    "decide", "decides", "decided", "manage", "manages", "managed", "afford", "affords",
    "afforded", "tend", "tends", "tended", "refuse", "refuses", "refused", "fail", "fails",
    "failed", "pretend", "pretends", "pretended", "promise", "promises", "promised", "agree",
    "agrees", "agreed", "offer", "offers", "offered", "expect", "expects", "expected", "attempt",
    "attempts", "attempted", "strive", "strives", "strove", "hesitate", "hesitates", "hesitated",
    "struggle", "struggles", "struggled",
];

const FORMAL_SUBJECT_ADJ: &[&str] = &[
    "important", "necessary", "essential", "possible", "impossible", "easy", "hard", "difficult",
    "clear", "obvious", "useful", "helpful", "vital", "crucial", "critical", "better", "best",
    "good", "great", "nice", "safe", "dangerous", "fair", "unfair", "wise", "foolish", "common",
    "rare", "normal", "natural", "worth", "impossible", "convenient", "reasonable", "challenging",
    "effective", "efficient", "meaningful", "valuable", "appropriate", "urgent",
];

fn tokenize_grammar(sentence: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for raw in sentence.split_whitespace() {
        if looks_like_code_or_url(raw) {
            continue;
        }
        let clean = raw
            .trim_matches(|c: char| !c.is_ascii_alphabetic() && c != '\'' && c != '’' && c != '-')
            .replace('’', "'")
            .to_ascii_lowercase();
        if clean.is_empty() {
            continue;
        }
        // 拆开常见缩写以便语法规则统一识别
        match clean.as_str() {
            "i'm" => { tokens.push("i".into()); tokens.push("am".into()); }
            "you're" | "we're" | "they're" => {
                tokens.push(clean.split('\'').next().unwrap_or("").into());
                tokens.push("are".into());
            }
            "he's" | "she's" | "it's" | "that's" | "there's" => {
                tokens.push(clean.split('\'').next().unwrap_or("").into());
                tokens.push("'s".into());
            }
            "i've" | "you've" | "we've" | "they've" => {
                tokens.push(clean.split('\'').next().unwrap_or("").into());
                tokens.push("have".into());
            }
            "haven't" => { tokens.push("have".into()); tokens.push("not".into()); }
            "hasn't" => { tokens.push("has".into()); tokens.push("not".into()); }
            "hadn't" => { tokens.push("had".into()); tokens.push("not".into()); }
            "isn't" => { tokens.push("is".into()); tokens.push("not".into()); }
            "aren't" => { tokens.push("are".into()); tokens.push("not".into()); }
            "wasn't" => { tokens.push("was".into()); tokens.push("not".into()); }
            "weren't" => { tokens.push("were".into()); tokens.push("not".into()); }
            "won't" => { tokens.push("will".into()); tokens.push("not".into()); }
            "wouldn't" => { tokens.push("would".into()); tokens.push("not".into()); }
            "couldn't" => { tokens.push("could".into()); tokens.push("not".into()); }
            "shouldn't" => { tokens.push("should".into()); tokens.push("not".into()); }
            "mustn't" => { tokens.push("must".into()); tokens.push("not".into()); }
            "didn't" => { tokens.push("did".into()); tokens.push("not".into()); }
            "doesn't" => { tokens.push("does".into()); tokens.push("not".into()); }
            "don't" => { tokens.push("do".into()); tokens.push("not".into()); }
            "can't" => { tokens.push("can".into()); tokens.push("not".into()); }
            _ if clean.ends_with("'ll") => {
                tokens.push(clean.trim_end_matches("'ll").into());
                tokens.push("will".into());
            }
            _ => tokens.push(clean),
        }
    }
    tokens
}

/// 跟在 `have / has / had` 后通常作定语形容词的 `-ed` 词（如 `have limited time` / `has advanced skills` / `had mixed feelings`），
/// 避免把普通实义动词 `have + 形容词 + 名词` 误判成完成时。
const HAVE_ADJECTIVAL_ED: &[&str] = &[
    "limited", "advanced", "experienced", "dedicated", "qualified", "mixed", "complicated",
    "sophisticated", "detailed", "skilled", "talented", "balanced", "crowded", "married",
    "divorced", "retired", "tired", "bored", "interested", "excited", "worried", "confused",
    "surprised", "satisfied", "pleased", "disappointed", "frustrated", "embarrassed", "amazed",
    "annoyed", "scared", "frightened", "shocked", "exhausted", "depressed", "stressed", "aged",
    "united", "wicked", "naked", "sacred", "beloved", "related", "educated",
    "closed", "proven", "automated", "structured", "customized", "personalized", "verified",
    "certified", "registered", "licensed", "scheduled", "planned", "proposed", "recommended",
    "preferred", "selected", "featured", "highlighted", "updated", "revised", "improved",
    "enhanced", "combined", "integrated", "standardized", "normalized", "optimized", "committed",
    "targeted", "tailored", "curated", "confirmed", "approved", "signed", "attached", "saved",
    "stored", "cached", "encrypted", "protected", "restricted", "blocked", "banned", "hidden",
    "damaged", "cracked", "scratched", "stained", "faded", "expired", "outdated", "deprecated",
];

/// 主语 + `'s`（如 `He's finished the report.` / `She's gone home.`）中明确属于现在完成时而非被动语态的常见主动/不及物过去分词。
const CONTRACTION_PERFECT_V3: &[&str] = &[
    "been", "gone", "come", "arrived", "left", "finished", "completed", "received", "decided",
    "started", "worked", "lived", "written", "read", "made", "taken", "seen", "heard", "found",
    "lost", "won", "bought", "sold", "built", "sent", "spent", "met", "known", "thought", "tried",
    "learned", "forgotten", "eaten", "drunk", "spoken", "driven", "grown", "chosen", "kept",
    "held", "paid", "run", "sat", "stood", "begun", "become", "already", "passed", "failed",
    "changed", "improved", "solved", "fixed", "helped", "called", "asked", "told", "said",
    "shown", "given", "got", "gotten", "had", "done",
];

fn is_determiner(token: &str) -> bool {
    matches!(
        token,
        "the" | "a" | "an" | "my" | "his" | "her" | "our" | "your" | "their" | "this" | "that" | "these" | "those" | "some" | "many" | "all"
    )
}

fn is_participle_v3(token: &str) -> bool {
    if IRREGULAR_V3.contains(&token) {
        return true;
    }
    token.len() >= 4
        && token.ends_with("ed")
        && !matches!(token, "bed" | "red" | "sled" | "shed" | "seed" | "need" | "feed" | "speed" | "indeed" | "hundred")
}

/// 在 `have / has / had` 后校验是否为真过去分词：排除 `have limited time` / `has advanced skills` / `had mixed feelings` 等定语形容词，
/// 同时完整保留句末不及物（`He has retired.`）、人称/反身代词宾语（`He has fixed it.`、`She has dedicated herself to...`）及短语动词/介词结构（`The car has broken down.`）。
fn is_have_perfect_v3(tokens: &[String], v3_idx: usize, v3: &str) -> bool {
    if !is_participle_v3(v3) {
        return false;
    }
    let next = tokens.get(v3_idx + 1).map(String::as_str);
    if HAVE_ADJECTIVAL_ED.contains(&v3) || matches!(v3, "fixed" | "broken") {
        return match next {
            None => true,
            Some(tok) => {
                is_determiner(tok)
                    || matches!(
                        tok,
                        "it" | "them" | "him" | "her" | "us" | "me" | "you"
                            | "himself" | "herself" | "itself" | "themselves" | "myself" | "ourselves" | "yourself"
                            | "something" | "anything" | "everything" | "nothing" | "someone" | "anyone" | "everyone" | "one"
                            | "down" | "up" | "out" | "in" | "into" | "on" | "off" | "over" | "away" | "back" | "through"
                            | "to" | "for" | "from" | "with" | "by" | "at" | "about" | "of"
                            | "that" | "because" | "since" | "before" | "after" | "when" | "while" | "and" | "but"
                    )
            }
        };
    }
    true
}

/// 判断 `he's / she's / it's + V3` 是否应归类为现在完成时（`has + V3`）而非被动语态（`is + V3`）。
fn is_contraction_present_perfect(tokens: &[String], s_idx: usize, v3_idx: usize, v3: &str) -> bool {
    if v3 == "been" {
        return true;
    }
    if !is_participle_v3(v3) {
        return false;
    }
    let prev = s_idx.checked_sub(1).and_then(|idx| tokens.get(idx)).map(String::as_str);
    let next = tokens.get(v3_idx + 1).map(String::as_str);
    if next == Some("by") {
        return false;
    }
    // 排除经典被动不定式/介词搭配（`He's told to wait.` / `She's asked to leave.` / `He's paid to do this.` / `He's known for his honesty.` / `He's known as...`）
    if next == Some("to")
        && matches!(
            v3,
            "told" | "asked" | "paid" | "required" | "expected" | "supposed" | "forced"
                | "allowed" | "permitted" | "encouraged" | "advised" | "invited" | "ordered"
                | "instructed" | "scheduled" | "designed" | "built" | "made" | "used"
                | "known" | "said" | "thought" | "believed" | "considered" | "reported"
                | "shown" | "given" | "sent" | "taken" | "called" | "chosen" | "elected"
                | "appointed" | "hired" | "trained"
        )
    {
        return false;
    }
    if next == Some("for")
        && matches!(
            v3,
            "known" | "paid" | "blamed" | "praised" | "criticized" | "punished" | "rewarded"
                | "recognized" | "respected" | "admired" | "remembered" | "used" | "designed"
                | "built" | "intended" | "scheduled" | "selected" | "chosen" | "wanted"
                | "needed" | "held" | "arrested" | "charged"
        )
    {
        return false;
    }
    if next == Some("as")
        && matches!(
            v3,
            "known" | "seen" | "regarded" | "considered" | "described" | "treated" | "used"
                | "classified" | "recognized" | "chosen" | "appointed" | "elected"
        )
    {
        return false;
    }
    if matches!(prev, Some("he" | "she")) && (CONTRACTION_PERFECT_V3.contains(&v3) || next.is_some_and(is_determiner)) {
        return true;
    }
    // `it's / that's` 后跟明确不及物完成分词或直接带限定词宾语（如 `It's taken a long time.`）
    if matches!(v3, "gone" | "come" | "arrived" | "happened" | "started" | "stopped" | "changed" | "improved" | "failed" | "passed" | "worked")
        || next.is_some_and(is_determiner)
    {
        return true;
    }
    false
}

fn is_passive_participle(token: &str) -> bool {
    if NOT_PASSIVE_ED.contains(&token) {
        return false;
    }
    is_participle_v3(token) && token != "been"
}

fn is_progressive_ing(token: &str) -> bool {
    token.len() >= 5 && token.ends_with("ing") && !NOT_PROGRESSIVE_ING.contains(&token)
}

/// 跳过最多 2 个桥接副词（如 not / already / never）找到下一个实词。
fn next_content_token(tokens: &[String], start: usize) -> Option<(usize, &str)> {
    let mut i = start;
    let mut skipped = 0usize;
    while i < tokens.len() && skipped < 2 && ADVERB_BRIDGE.contains(&tokens[i].as_str()) {
        if tokens[i] == "been" || tokens[i] == "being" {
            break;
        }
        i += 1;
        skipped += 1;
    }
    tokens.get(i).map(|s| (i, s.as_str()))
}

fn find_seq(tokens: &[String], seq: &[&str]) -> Option<usize> {
    if tokens.len() < seq.len() {
        return None;
    }
    tokens
        .windows(seq.len())
        .position(|win| win.iter().zip(seq).all(|(a, b)| a == b))
}

fn has_seq(tokens: &[String], seq: &[&str]) -> bool {
    find_seq(tokens, seq).is_some()
}

fn find_word(tokens: &[String], word: &str) -> Option<usize> {
    tokens.iter().position(|t| t == word)
}

fn find_word_after(tokens: &[String], start: usize, word: &str) -> Option<usize> {
    tokens
        .get(start..)?
        .iter()
        .position(|t| t == word)
        .map(|off| start + off)
}

/// 从单句英文中识别高频可学习的语法与句型（每句内每种语法至多记 1 次）。
pub fn extract_sentence_grammar(sentence: &str) -> Vec<GrammarMatch> {
    let tokens = tokenize_grammar(sentence);
    if tokens.len() < 3 {
        return Vec::new();
    }

    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |m: GrammarMatch| {
        if seen.insert(m.key) {
            found.push(m);
        }
    };

    let mut has_modal_perfect = false;
    for i in 0..tokens.len() {
        let t = tokens[i].as_str();

        // 1. 情态动词完成式：should/could/would/might/must/may (+ not) + have + V3
        if matches!(t, "should" | "could" | "would" | "might" | "must" | "may") {
            let after_mod = if tokens.get(i + 1).map(String::as_str) == Some("not") {
                i + 2
            } else {
                i + 1
            };
            if tokens.get(after_mod).map(String::as_str) == Some("have") {
                if let Some((_, v3)) = next_content_token(&tokens, after_mod + 1) {
                    if is_participle_v3(v3) {
                        has_modal_perfect = true;
                        push(GrammarMatch {
                            key: "grammar:modal-perfect",
                            label: "情态动词完成式",
                            formula: "should / could / would / must / might + have + 过去分词",
                            explanation: "表示对过去事情的推测、遗憾或本应做到而未做的动作。",
                        });
                    }
                }
            }
        }

        // 2. 现在完成时：have / has (+ adv/not) + V3（排除情态动词完成式中的 have）
        if matches!(t, "have" | "has") {
            let prev_modal = i > 0
                && matches!(
                    tokens[i - 1].as_str(),
                    "should" | "could" | "would" | "might" | "must" | "may" | "will" | "to"
                );
            let prev_not_modal = i > 1
                && tokens[i - 1] == "not"
                && matches!(
                    tokens[i - 2].as_str(),
                    "should" | "could" | "would" | "might" | "must" | "may" | "will"
                );
            if !prev_modal && !prev_not_modal {
                if let Some((v3_idx, v3)) = next_content_token(&tokens, i + 1) {
                    if is_have_perfect_v3(&tokens, v3_idx, v3) {
                        push(GrammarMatch {
                            key: "grammar:present-perfect",
                            label: "现在完成时",
                            formula: "have / has + 过去分词",
                            explanation: "表示过去发生并延续至今或对现在有影响的动作/经历。",
                        });
                    }
                }
            }
        }

        // 3. 过去完成时：had (+ adv/not) + V3
        if t == "had" {
            if let Some((v3_idx, v3)) = next_content_token(&tokens, i + 1) {
                if is_have_perfect_v3(&tokens, v3_idx, v3) {
                    push(GrammarMatch {
                        key: "grammar:past-perfect",
                        label: "过去完成时",
                        formula: "had + 过去分词",
                        explanation: "表示在过去某一时间点或动作之前已经完成的动作（过去的过去）。",
                    });
                }
            }
        }

        // 4. be going to 将来表达 / 进行时 / 被动语态 / 's 缩写完成时
        if matches!(t, "am" | "is" | "are" | "was" | "were" | "'s") {
            if let Some((g_idx, next)) = next_content_token(&tokens, i + 1) {
                if next == "going" && tokens.get(g_idx + 1).map(String::as_str) == Some("to") {
                    if tokens.get(g_idx + 2).is_some() {
                        push(GrammarMatch {
                            key: "grammar:be-going-to",
                            label: "be going to 将来表达",
                            formula: "be going to + 动词原形",
                            explanation: "表示事先打算、计划要做某事，或根据迹象判断即将发生。",
                        });
                    }
                } else if is_progressive_ing(next) {
                    // 5/6. 现在/过去进行时
                    if matches!(t, "am" | "is" | "are" | "'s") {
                        push(GrammarMatch {
                            key: "grammar:present-continuous",
                            label: "现在进行时",
                            formula: "am / is / are + V-ing",
                            explanation: "表示说话时正在进行或现阶段持续进行的动作。",
                        });
                    } else {
                        push(GrammarMatch {
                            key: "grammar:past-continuous",
                            label: "过去进行时",
                            formula: "was / were + V-ing",
                            explanation: "表示过去某一时刻或某段时间正在进行的动作。",
                        });
                    }
                } else if t == "'s" && is_contraction_present_perfect(&tokens, i, g_idx, next) {
                    push(GrammarMatch {
                        key: "grammar:present-perfect",
                        label: "现在完成时",
                        formula: "have / has + 过去分词",
                        explanation: "表示过去发生并延续至今或对现在有影响的动作/经历。",
                    });
                } else if is_passive_participle(next) {
                    // 7. 被动语态
                    push(GrammarMatch {
                        key: "grammar:passive-voice",
                        label: "被动语态",
                        formula: "be + 过去分词",
                        explanation: "强调动作的承受者或结果，常用在客观陈述、流程与正式表达中。",
                    });
                }
            }
        }

        if matches!(t, "be" | "been" | "being") {
            if let Some((_, next)) = next_content_token(&tokens, i + 1) {
                if is_passive_participle(next) {
                    push(GrammarMatch {
                        key: "grammar:passive-voice",
                        label: "被动语态",
                        formula: "be / been / being + 过去分词",
                        explanation: "强调动作的承受者或结果，常用在客观陈述、流程与正式表达中。",
                    });
                }
            }
        }

        // 8. 一般将来时 will + V（排除将来完成/被动重复以外的一般情况仍记将来时）
        if t == "will" {
            if let Some((_, next)) = next_content_token(&tokens, i + 1) {
                if !matches!(next, "the" | "a" | "an" | "to" | "of" | "in" | "for") {
                    push(GrammarMatch {
                        key: "grammar:future-will",
                        label: "一般将来时",
                        formula: "will / won't + 动词原形",
                        explanation: "表示将来的预测、临时决定、承诺或意愿。",
                    });
                }
            }
        }

        // 9/10. used to vs be/get used to
        if t == "used" && tokens.get(i + 1).map(String::as_str) == Some("to") && tokens.get(i + 2).is_some() {
            let prev = i.checked_sub(1).and_then(|idx| tokens.get(idx)).map(String::as_str);
            let prev2 = i.checked_sub(2).and_then(|idx| tokens.get(idx)).map(String::as_str);
            let is_be_get = matches!(
                prev,
                Some("am" | "is" | "are" | "was" | "were" | "be" | "been" | "get" | "gets" | "got" | "getting" | "become" | "became" | "'s")
            ) || (prev == Some("not")
                && matches!(prev2, Some("am" | "is" | "are" | "was" | "were" | "get" | "got")));
            if is_be_get {
                push(GrammarMatch {
                    key: "grammar:be-used-to",
                    label: "be / get used to 习惯于",
                    formula: "be / get used to + V-ing / 名词",
                    explanation: "表示「习惯于某事/做某事」，注意这里的 to 是介词，后接动名词或名词。",
                });
            } else {
                push(GrammarMatch {
                    key: "grammar:used-to",
                    label: "used to 过去习惯",
                    formula: "used to + 动词原形",
                    explanation: "表示过去常常做某事或过去的状态（现在已不再如此）。",
                });
            }
        }

        // 11. 动名词与不定式固定搭配
        if GERUND_VERBS.contains(&t) {
            if let Some((_, next)) = next_content_token(&tokens, i + 1) {
                if is_progressive_ing(next) {
                    push(GrammarMatch {
                        key: "grammar:gerund-infinitive",
                        label: "动名词与不定式搭配",
                        formula: "enjoy / avoid / suggest / consider + V-ing · decide / manage + to do",
                        explanation: "英文不同动词后接 V-ing 还是 to do 有固定搭配，不能互换。",
                    });
                }
            }
        }
        if INFINITIVE_VERBS.contains(&t)
            && tokens.get(i + 1).map(String::as_str) == Some("to")
            && tokens.get(i + 2).is_some()
        {
            push(GrammarMatch {
                key: "grammar:gerund-infinitive",
                label: "动名词与不定式搭配",
                formula: "enjoy / avoid / suggest / consider + V-ing · decide / manage + to do",
                explanation: "英文不同动词后接 V-ing 还是 to do 有固定搭配，不能互换。",
            });
        }
    }

    if has_seq(&tokens, &["look", "forward", "to"])
        || has_seq(&tokens, &["looking", "forward", "to"])
        || has_seq(&tokens, &["looks", "forward", "to"])
    {
        push(GrammarMatch {
            key: "grammar:gerund-infinitive",
            label: "动名词与不定式搭配",
            formula: "look forward to + V-ing / 名词",
            explanation: "look forward to 中的 to 是介词，后面接动名词（V-ing）或名词。",
        });
    }

    // 12. 情态动词（非完成式，且有典型情态词）
    if !has_modal_perfect
        && tokens.iter().any(|t| matches!(t.as_str(), "should" | "must" | "might" | "ought"))
    {
        push(GrammarMatch {
            key: "grammar:modal-verbs",
            label: "情态动词用法",
            formula: "should / must / might / ought to + 动词原形",
            explanation: "表达建议、义务、推测或可能性，情态动词后直接接动词原形（不加 to）。",
        });
    }

    // 13. 虚拟语气（I wish / if I were / suggest that）
    if has_seq(&tokens, &["if", "i", "were"])
        || has_seq(&tokens, &["if", "he", "were"])
        || has_seq(&tokens, &["if", "she", "were"])
        || has_seq(&tokens, &["if", "it", "were"])
        || has_seq(&tokens, &["i", "wish"])
        || has_seq(&tokens, &["as", "if"])
        || has_seq(&tokens, &["suggest", "that"])
        || has_seq(&tokens, &["insist", "that"])
        || has_seq(&tokens, &["recommend", "that"])
    {
        push(GrammarMatch {
            key: "grammar:subjunctive-wish",
            label: "虚拟语气",
            formula: "I wish ... / If I were ... / suggest that ...",
            explanation: "表示与事实相反的假设、愿望或正式建议，注意动词时态后退或使用原形。",
        });
    }

    // 14. if 条件句
    if tokens.len() >= 5 && find_word(&tokens, "if").is_some() {
        let is_even_if = has_seq(&tokens, &["even", "if"]);
        let is_as_if = has_seq(&tokens, &["as", "if"]);
        if !is_even_if && !is_as_if {
            push(GrammarMatch {
                key: "grammar:conditional-if",
                label: "if 条件句",
                formula: "if + 条件从句，主句（主将从现 / 虚拟条件）",
                explanation: "真实条件句常用「主将从现」；非真实条件句主从句时态同步后退。",
            });
        }
    }

    // 15. 让步状语从句
    if find_word(&tokens, "although").is_some()
        || find_word(&tokens, "despite").is_some()
        || has_seq(&tokens, &["even", "though"])
        || has_seq(&tokens, &["even", "if"])
        || has_seq(&tokens, &["in", "spite", "of"])
        || (tokens.len() >= 5 && find_word(&tokens, "though").is_some_and(|idx| idx < tokens.len() - 2))
    {
        push(GrammarMatch {
            key: "grammar:concession-clause",
            label: "让步状语从句",
            formula: "although / even though + 从句 · despite + 名词短语",
            explanation: "表示「尽管……但是……」，英文中 although / though 不能与 but 同时连用。",
        });
    }

    // 16. 原因状语从句
    if find_word(&tokens, "because").is_some()
        || has_seq(&tokens, &["due", "to"])
        || has_seq(&tokens, &["owing", "to"])
        || has_seq(&tokens, &["thanks", "to"])
    {
        push(GrammarMatch {
            key: "grammar:reason-clause",
            label: "原因状语与因果表达",
            formula: "because + 从句 · due to / because of + 名词短语",
            explanation: "because 引导原因从句且不能与 so 连用；because of / due to 后接名词或动名词。",
        });
    }

    // 17. 时间状语从句
    if tokens.len() >= 5
        && (find_word(&tokens, "while").is_some()
            || find_word(&tokens, "until").is_some()
            || has_seq(&tokens, &["as", "soon", "as"])
            || (find_word(&tokens, "when").is_some_and(|idx| idx > 0 || !sentence.trim_end().ends_with('?')))
            || find_word(&tokens, "before").is_some_and(|idx| idx + 2 < tokens.len())
            || find_word(&tokens, "after").is_some_and(|idx| idx + 2 < tokens.len()))
    {
        push(GrammarMatch {
            key: "grammar:time-clause",
            label: "时间状语从句",
            formula: "when / while / until / before / after / as soon as + 从句",
            explanation: "表示动作发生的时间先后或同时关系，将来时间从句通常用一般现在时代替将来时。",
        });
    }

    // 18. 定语从句（排除句首特殊疑问词）
    if tokens.len() >= 5 {
        let has_rel = tokens.iter().enumerate().any(|(idx, tok)| {
            idx >= 2
                && idx + 1 < tokens.len()
                && matches!(tok.as_str(), "which" | "who" | "whom" | "whose")
                && !matches!(
                    tokens[idx - 1].as_str(),
                    "know" | "knows" | "knew" | "ask" | "asked" | "wonder" | "tell" | "see" | "decide"
                )
        });
        if has_rel {
            push(GrammarMatch {
                key: "grammar:relative-clause",
                label: "定语从句",
                formula: "先行词 + who / which / that / whose + 从句",
                explanation: "修饰前面的名词或整句话，注意指人用 who/whom、指物用 which、所属用 whose。",
            });
        }
    }

    // 19. 目的与结果句型
    let has_so_that_split = find_word(&tokens, "so")
        .zip(find_word(&tokens, "that"))
        .is_some_and(|(s, t)| t > s && t - s <= 4);
    let has_such_that = find_word(&tokens, "such")
        .zip(find_word(&tokens, "that"))
        .is_some_and(|(s, t)| t > s && t - s <= 5);
    let has_too_to = find_word(&tokens, "too")
        .zip(find_word(&tokens, "to"))
        .is_some_and(|(s, t)| t > s + 1 && t - s <= 3 && tokens.get(t + 1).is_some());
    if has_seq(&tokens, &["in", "order", "to"])
        || has_seq(&tokens, &["so", "that"])
        || has_so_that_split
        || has_such_that
        || has_too_to
    {
        push(GrammarMatch {
            key: "grammar:purpose-result",
            label: "目的与结果句型",
            formula: "in order to / so that / so ... that / such ... that / too ... to",
            explanation: "清晰表达行为目的或程度导致的结果，注意 so 修饰形容词/副词、such 修饰名词短语。",
        });
    }

    // 20. not only ... but (also)（要求 but 出现在 not only 之后）
    if let Some(not_only_idx) = find_seq(&tokens, &["not", "only"]) {
        if find_word_after(&tokens, not_only_idx + 2, "but").is_some() {
            push(GrammarMatch {
                key: "grammar:not-only-but-also",
                label: "not only ... but also 递进句型",
                formula: "not only A but (also) B",
                explanation: "连接两个平行成分；置于句首时 not only 后的主谓需要部分倒装。",
            });
        }
    }

    // 21. either ... or / neither ... nor（严格要求 or 在 either 之后、nor 在 neither 之后）
    let has_either_or = find_word(&tokens, "either")
        .is_some_and(|idx| find_word_after(&tokens, idx + 1, "or").is_some());
    let has_neither_nor = find_word(&tokens, "neither")
        .is_some_and(|idx| find_word_after(&tokens, idx + 1, "nor").is_some());
    if has_either_or || has_neither_nor {
        push(GrammarMatch {
            key: "grammar:either-neither",
            label: "either ... or / neither ... nor 并列句型",
            formula: "either A or B · neither A nor B",
            explanation: "表达「两者选一」或「两者都不」，连接主语时谓语动词遵循就近原则。",
        });
    }

    // 22. It is/was + adj. + (for/of sb.) to do 形式主语
    let mut has_formal_subject = false;
    for i in 0..tokens.len().saturating_sub(3) {
        if tokens[i] == "it" && matches!(tokens[i + 1].as_str(), "is" | "was" | "'s") {
            let adj_idx = if matches!(tokens[i + 2].as_str(), "very" | "quite" | "really" | "not" | "always" | "often") {
                i + 3
            } else {
                i + 2
            };
            if let Some(adj) = tokens.get(adj_idx) {
                if FORMAL_SUBJECT_ADJ.contains(&adj.as_str()) {
                    let window_end = (adj_idx + 5).min(tokens.len());
                    if tokens[adj_idx + 1..window_end].iter().any(|w| w == "to") {
                        has_formal_subject = true;
                        push(GrammarMatch {
                            key: "grammar:it-formal-subject",
                            label: "It 形式主语句型",
                            formula: "It is / was + adj. + (for / of sb.) to do",
                            explanation: "用 It 作形式主语，把真正的主语不定式放到句尾，避免头重脚轻。",
                        });
                        break;
                    }
                }
            }
        }
    }

    // 23. 强调句 It is/was ... that/who ...
    if !has_formal_subject && tokens.len() >= 6 {
        for i in 0..tokens.len().saturating_sub(4) {
            if tokens[i] == "it" && matches!(tokens[i + 1].as_str(), "is" | "was") {
                let tail_end = (i + 7).min(tokens.len());
                if tokens[i + 2..tail_end]
                    .iter()
                    .enumerate()
                    .any(|(offset, w)| offset >= 1 && matches!(w.as_str(), "that" | "who"))
                    && !FORMAL_SUBJECT_ADJ.contains(&tokens[i + 2].as_str())
                {
                    push(GrammarMatch {
                        key: "grammar:cleft-emphasis",
                        label: "It 强调句",
                        formula: "It is / was + 被强调成分 + that / who + 其余部分",
                        explanation: "用于突出强调句子中的主语、宾语或状语，去掉 It is/was ... that 后句子仍完整。",
                    });
                    break;
                }
            }
        }
    }

    // 24. There be 存在句型
    if has_seq(&tokens, &["there", "is"])
        || has_seq(&tokens, &["there", "are"])
        || has_seq(&tokens, &["there", "was"])
        || has_seq(&tokens, &["there", "were"])
        || has_seq(&tokens, &["there", "'s"])
        || has_seq(&tokens, &["there", "will", "be"])
        || has_seq(&tokens, &["there", "has", "been"])
        || has_seq(&tokens, &["there", "have", "been"])
    {
        push(GrammarMatch {
            key: "grammar:there-be",
            label: "There be 存在句型",
            formula: "There is / are / was / were / will be + 主语",
            explanation: "表示「某处存在某物」，谓语单复数由后面的真实主语决定，不能写成 There have。",
        });
    }

    // 25. 比较级 / 最高级
    let has_comparative = find_word(&tokens, "than").is_some_and(|idx| {
        idx > 0
            && (tokens[idx - 1].ends_with("er")
                || matches!(tokens[idx - 1].as_str(), "more" | "less" | "better" | "worse" | "further" | "farther")
                || (idx >= 2 && matches!(tokens[idx - 2].as_str(), "more" | "less")))
    });
    let has_superlative = has_seq(&tokens, &["the", "most"])
        || has_seq(&tokens, &["the", "least"])
        || has_seq(&tokens, &["the", "best"])
        || has_seq(&tokens, &["the", "worst"]);
    let has_as_as = tokens
        .windows(3)
        .any(|w| w[0] == "as" && w[2] == "as" && !matches!(w[1].as_str(), "well" | "soon" | "far" | "long"));
    if has_comparative || has_superlative || has_as_as {
        push(GrammarMatch {
            key: "grammar:comparative-superlative",
            label: "比较级与最高级",
            formula: "more / -er ... than · as ... as · the most / -est",
            explanation: "用于两者或多者之间的程度对比，注意单音节词加 -er/-est、多音节词用 more/most。",
        });
    }

    found
}

// ───────────────────────── 高层事件构造器 ─────────────────────────

fn should_analyze_as_english(text: &str, lang_code: Option<&str>, confident: bool) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    if let Some(code) = lang_code {
        if code != "en" {
            return false;
        }
        if confident {
            return true;
        }
    }
    let detected = lang::detect(text);
    detected.lang.is_some_and(|l| l.code == "en") && !contains_han(text)
}

/// 从一次完成的文本或截屏翻译中提取英文跨句词汇与语法事件。
pub fn analyze_text_translation(
    source: &str,
    translation: &str,
    source_lang: Option<&str>,
    source_confident: bool,
    target_lang: Option<&str>,
) -> Vec<StudyEventInput> {
    let mut english_passages = Vec::new();
    if should_analyze_as_english(source, source_lang, source_confident) {
        english_passages.push(source);
    } else if target_lang == Some("en") && !translation.trim().is_empty() && !contains_han(translation) {
        english_passages.push(translation);
    }

    let mut word_counts: HashMap<String, (i64, String)> = HashMap::new();
    let mut grammar_counts: HashMap<&'static str, (GrammarMatch, i64, String)> = HashMap::new();

    for passage in english_passages {
        for sentence in split_sentences(passage) {
            let clipped = clip_chars(&sentence, MAX_EXAMPLE_CHARS);
            for word in extract_sentence_words(&sentence) {
                word_counts
                    .entry(word)
                    .and_modify(|(count, _)| *count += 1)
                    .or_insert((1, clipped.clone()));
            }
            for matched in extract_sentence_grammar(&sentence) {
                grammar_counts
                    .entry(matched.key)
                    .and_modify(|(_, count, _)| *count += 1)
                    .or_insert((matched, 1, clipped.clone()));
            }
        }
    }

    let mut events = Vec::with_capacity(word_counts.len() + grammar_counts.len());
    for (word, (count, sample)) in word_counts {
        events.push(StudyEventInput {
            board: BOARD_LOOKUP_WORD.to_string(),
            sub_kind: SUB_WORD_SENTENCE.to_string(),
            item_key: word.clone(),
            display_label: word,
            secondary_label: String::new(),
            explanation: String::new(),
            hit_delta: count,
            sentence_delta: count,
            enrich_only: false,
            example: Some(StudyEventExample {
                wrong_text: String::new(),
                right_text: String::new(),
                sentence_text: sample,
                explanation: String::new(),
            }),
        });
    }
    for (key, (matched, count, sample)) in grammar_counts {
        events.push(StudyEventInput {
            board: BOARD_LOOKUP_GRAMMAR.to_string(),
            sub_kind: SUB_GRAMMAR.to_string(),
            item_key: key.to_string(),
            display_label: matched.label.to_string(),
            secondary_label: matched.formula.to_string(),
            explanation: matched.explanation.to_string(),
            hit_delta: count,
            sentence_delta: count,
            enrich_only: false,
            example: Some(StudyEventExample {
                wrong_text: String::new(),
                right_text: String::new(),
                sentence_text: sample,
                explanation: matched.explanation.to_string(),
            }),
        });
    }
    events
}

fn is_ipa_unicode_char(c: char) -> bool {
    matches!(
        c,
        '\u{00E6}' // æ
            | '\u{00F0}' // ð
            | '\u{014B}' // ŋ
            | '\u{0250}'..='\u{02AF}' // IPA Extensions
            | '\u{02B0}'..='\u{02FF}' // Spacing Modifier Letters (ˈ ˌ ː ˑ ...)
            | '\u{0300}'..='\u{036F}' // Combining Diacritical Marks
            | '\u{03B8}' // θ
            | '\u{1D00}'..='\u{1DBF}' // Phonetic Extensions
    )
}

/// 精准判断次级标签是否真正携带音标（单一权威实现，供 `study_analyzer` 与 `cache` 共用）：
/// - 边界不被非汉字字母紧贴（排除 `v/n/adj`、`n./v.`；允许中文词典前缀如 `英/ˈtʃɪldrən/`、`美[ˈtʃɪldrən]` 且紧贴汉字时要求含 IPA 字符）
/// - 内侧首尾不含空白（排除 `v / n / adj`、`verb / noun / adj`）
/// - 内部不含汉字或斜杠（排除 `利用/借助`、`[正式] 缓解`）；仅在包含 IPA 字符时允许内部音节分隔点（如 `/ˈtʃɪl.drən/`、`[ˈtʃɪl.drən]`）
/// - 方括号 `[...]` 必须包含至少 1 个 IPA/重音/长音字符（排除 `[formal]`、`[v]`、`[US]`、`[adj]`）
/// - 斜杠 `/.../` 若为纯 ASCII，排除常见词性/语域/地区标签及纯大写缩写
pub(crate) fn has_phonetic_notation(s: &str) -> bool {
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let is_han = |c: char| matches!(c, '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}');
    for idx in 0..chars.len() {
        let (open_byte, open_ch) = chars[idx];
        let close_ch = match open_ch {
            '/' => '/',
            '[' => ']',
            _ => continue,
        };
        let prev_ch = idx.checked_sub(1).map(|i| chars[i].1);
        if prev_ch.is_some_and(|c| c.is_alphabetic() && !is_han(c)) {
            continue;
        }
        let Some(end_idx) = ((idx + 1)..chars.len()).find(|&j| chars[j].1 == close_ch) else {
            continue;
        };
        let next_ch = chars.get(end_idx + 1).map(|&(_, c)| c);
        if next_ch.is_some_and(|c| c.is_alphabetic() && !is_han(c)) {
            continue;
        }
        let raw_inner = &s[open_byte + open_ch.len_utf8()..chars[end_idx].0];
        if raw_inner.is_empty()
            || raw_inner.starts_with(char::is_whitespace)
            || raw_inner.ends_with(char::is_whitespace)
        {
            continue;
        }
        let len = raw_inner.chars().count();
        if len > 48
            || !raw_inner.chars().any(char::is_alphabetic)
            || raw_inner.chars().any(is_han)
            || raw_inner.contains('/')
        {
            continue;
        }
        let has_ipa_char = raw_inner.chars().any(is_ipa_unicode_char);
        let has_invalid_dot = raw_inner.contains('.')
            && (!has_ipa_char
                || raw_inner.split('.').any(|seg| {
                    seg.is_empty()
                        || seg.starts_with(char::is_whitespace)
                        || seg.ends_with(char::is_whitespace)
                }));
        if has_invalid_dot {
            continue;
        }
        let touches_han = prev_ch.is_some_and(is_han) || next_ch.is_some_and(is_han);
        if open_ch == '[' || touches_han {
            if has_ipa_char {
                return true;
            }
            continue;
        }
        if has_ipa_char {
            return true;
        }
        if raw_inner.is_ascii() {
            let low = raw_inner.to_ascii_lowercase();
            let all_upper_multi = raw_inner.len() >= 2
                && raw_inner.bytes().filter(|b| b.is_ascii_alphabetic()).all(|b| b.is_ascii_uppercase());
            if all_upper_multi
                || matches!(
                    low.as_str(),
                    "n" | "v" | "vt" | "vi" | "adj" | "adv" | "prep" | "conj" | "pron"
                        | "aux" | "num" | "art" | "int" | "interj" | "det" | "phr"
                        | "noun" | "verb" | "adjective" | "adverb"
                        | "formal" | "informal" | "slang" | "us" | "uk" | "gb" | "am" | "br"
                )
            {
                continue;
            }
            return true;
        }
    }
    false
}

/// 查词完成事件：记录被查单词；如果用户把英文词/搭配写错了（带 `correction`），同步记入「易错词」。
pub fn build_word_lookup_events(
    query: &str,
    headword: &str,
    phonetic_pos: &str,
    gloss_summary: &str,
    untranslated: bool,
    corrected: Option<&str>,
    correction_explanation: Option<&str>,
) -> Vec<StudyEventInput> {
    let mut events = Vec::new();
    let head = headword.trim();
    if !untranslated && !head.is_empty() && is_ascii_alpha_word(head) {
        // 单词查词同样走词形归一，确保直接查 charges / policies / children 与跨句统计合并到同一词干；
        // 专有名词（如 WeChat）与词干仅大小写不同，保留原大小写；屈折形式则展示规范词干，并剥离屈折词的音标防污染原形音标。
        let key = if head.contains(' ') {
            normalize_space_lower(head)
        } else {
            lemmatize_en(head)
        };
        let was_lemmatized = !head.contains(' ') && !head.eq_ignore_ascii_case(&key);
        let display = if was_lemmatized {
            key.clone()
        } else {
            head.to_string()
        };
        let secondary = if was_lemmatized {
            // 屈折词（如 children 的 `/ˈtʃɪl.drən/ · n.`、`英/ˈtʃɪldrən/ · n.`、`UK /ˈtʃɪldrən/ · US /ˈtʃɪldrən/ · n.`）
            // 绝不能把任何屈折音标段写到原形 child 下，逐段剔除带音标的段、完整保留非音标词性（如 `n. / v.`）。
            let kept: Vec<&str> = phonetic_pos
                .split('·')
                .map(str::trim)
                .filter(|seg| !seg.is_empty() && !has_phonetic_notation(seg))
                .collect();
            kept.join(" · ")
        } else {
            phonetic_pos.trim().to_string()
        };
        let q = query.trim();
        // 仅中译英查词（如 充电 → recharge）附带对照示例；英文拼写纠错归入易错榜，不在词榜重复塞「错词 → 正词」当英文例句
        let example = if !q.is_empty() && contains_han(q) && !q.eq_ignore_ascii_case(head) {
            Some(StudyEventExample {
                wrong_text: String::new(),
                right_text: String::new(),
                sentence_text: format!("{q} → {display}"),
                explanation: clip_chars(gloss_summary, 160),
            })
        } else {
            None
        };
        events.push(StudyEventInput {
            board: BOARD_LOOKUP_WORD.to_string(),
            sub_kind: SUB_WORD_DIRECT.to_string(),
            item_key: key,
            display_label: display,
            secondary_label: secondary,
            explanation: clip_chars(gloss_summary, 180),
            hit_delta: 1,
            sentence_delta: 0,
            enrich_only: false,
            example,
        });
    }

    if let Some(right) = corrected.map(str::trim).filter(|s| !s.is_empty()) {
        let wrong = query.trim();
        if !wrong.is_empty() && !wrong.eq_ignore_ascii_case(right) {
            let expl = correction_explanation.unwrap_or("").trim();
            let norm_right = if right.contains(' ') {
                normalize_space_lower(right)
            } else {
                lemmatize_en(right)
            };
            events.push(StudyEventInput {
                board: BOARD_MISTAKE.to_string(),
                sub_kind: SUB_MISTAKE_WORD.to_string(),
                item_key: format!("mistake_word:{norm_right}"),
                display_label: right.to_string(),
                secondary_label: format!("易错词 · 误写为 {wrong}"),
                explanation: clip_chars(expl, 180),
                hit_delta: 1,
                sentence_delta: 1,
                enrich_only: false,
                // wrong_text / right_text 已直接呈现「错 → 正」对照，不再重复填入 sentence_text 导致双行与误朗读
                example: Some(StudyEventExample {
                    wrong_text: wrong.to_string(),
                    right_text: right.to_string(),
                    sentence_text: String::new(),
                    explanation: clip_chars(expl, 180),
                }),
            });
        }
    }

    events
}

/// 划词查义事件：把用户在阅读视图主动划选查义的英文词/短语记入高频查词。
pub fn build_gloss_lookup_event(
    term: &str,
    pos: &str,
    gloss: &str,
    note: &str,
    context: &str,
) -> Option<StudyEventInput> {
    let clean = term.trim();
    if clean.is_empty() || !is_ascii_alpha_word(clean) || clean.chars().count() > 60 {
        return None;
    }
    let key = if clean.contains(' ') {
        normalize_space_lower(clean)
    } else {
        lemmatize_en(clean)
    };
    if key.len() < 2 {
        return None;
    }
    let display = if clean.contains(' ') || clean.eq_ignore_ascii_case(&key) {
        clean.to_string()
    } else {
        key.clone()
    };
    Some(StudyEventInput {
        board: BOARD_LOOKUP_WORD.to_string(),
        sub_kind: SUB_WORD_DIRECT.to_string(),
        item_key: key,
        display_label: display,
        secondary_label: pos.trim().to_string(),
        explanation: clip_chars(gloss, 180),
        hit_delta: 1,
        sentence_delta: if context.trim().is_empty() { 0 } else { 1 },
        enrich_only: false,
        example: Some(StudyEventExample {
            wrong_text: String::new(),
            right_text: clip_chars(gloss, 140),
            sentence_text: clip_chars(context, MAX_EXAMPLE_CHARS),
            explanation: clip_chars(note, 180),
        }),
    })
}

fn grammar_mistake_meta(category: &str, explanation: &str) -> (&'static str, &'static str, &'static str) {
    match category {
        "spelling" => ("mistake_grammar:spelling", "拼写错误", "拼写 · 易错字母与词形"),
        "tense" => ("mistake_grammar:tense", "时态错误", "时态 · 动词时间与形态"),
        "agreement" => ("mistake_grammar:agreement", "主谓一致错误", "主谓一致 · 单复数与人称"),
        "article" => ("mistake_grammar:article", "冠词误用", "冠词 · a / an / the 与零冠词"),
        "preposition" => ("mistake_grammar:preposition", "介词误用", "介词 · 固定介词与时间/方位"),
        "collocation" => ("mistake_grammar:collocation", "固定搭配错误", "搭配 · 动宾 / 形容词习惯搭配"),
        "word_order" => ("mistake_grammar:word_order", "词序 / 语序错误", "词序 · 修饰语与从句语序"),
        "word_choice" => ("mistake_grammar:word_choice", "用词不当", "用词 · 词义辨析与语境贴合"),
        "chinese_english" => ("mistake_grammar:chinese_english", "中式英语表达", "中式英语 · 直译句型与地道表达"),
        _ => {
            if explanation.contains("单复数") || explanation.contains("复数") || explanation.contains("不可数") {
                ("mistake_grammar:noun_number", "名词单复数错误", "名词 · 可数复数与不可数名词")
            } else if explanation.contains("不定式")
                || explanation.contains("动名词")
                || explanation.contains("动词原形")
                || explanation.contains("动词形式")
                || explanation.contains("分词")
            {
                ("mistake_grammar:verb_form", "动词形式 / 非谓语错误", "动词形式 · 原形 / to do / V-ing / 分词")
            } else if explanation.contains("代词") || explanation.contains("主格") || explanation.contains("宾格") {
                ("mistake_grammar:pronoun", "代词格与指代错误", "代词 · 主格 / 宾格 / 物主代词")
            } else if explanation.contains("缺") || explanation.contains("漏") || explanation.contains("少") {
                ("mistake_grammar:missing_word", "成分缺失 / 漏词", "句子结构 · 必选主语/谓语/系动词")
            } else {
                ("mistake_grammar:other", "其他语法错误", "语法 · 句子结构与规则")
            }
        }
    }
}

/// 识别高频可归类的错句模板，让不同句子里的同类句型错误聚合在一起。
fn match_mistake_pattern_template(
    fragment: &str,
    replacement: &str,
    sentence: &str,
    explanation: &str,
) -> Option<(&'static str, &'static str, &'static str)> {
    let frag = normalize_space_lower(fragment);
    let repl = normalize_space_lower(replacement);
    let sent = normalize_space_lower(sentence);

    if (sent.contains("although") || sent.contains("though"))
        && sent.contains(" but ")
        && (frag.contains("but") || frag.contains("although") || explanation.contains("but"))
    {
        return Some((
            "mistake_pattern:although-but",
            "although / though 与 but 连用",
            "让步句型 · 二选一，不可同时出现",
        ));
    }
    if sent.contains("because")
        && sent.contains(" so ")
        && (frag.contains("so") || frag.contains("because") || explanation.contains("so"))
    {
        return Some((
            "mistake_pattern:because-so",
            "because 与 so 连用",
            "因果句型 · 二选一，不可同时出现",
        ));
    }
    if frag.contains("very like")
        || frag.contains("very love")
        || frag.contains("very enjoy")
        || frag.contains("very want")
        || frag.contains("very hope")
    {
        return Some((
            "mistake_pattern:very-verb",
            "very 直接修饰动词（如 very like）",
            "中式句型 · 改用 really / very much",
        ));
    }
    if frag.contains("there have") || frag.contains("there has") || frag.contains("there had") {
        return Some((
            "mistake_pattern:there-have",
            "There have 误用",
            "存在句型 · 应改用 There be",
        ));
    }
    let frag_words: Vec<&str> = frag.split_whitespace().collect();
    if frag_words.len() >= 3
        && matches!(frag_words[0], "can" | "could" | "will" | "would" | "should" | "must" | "may")
        && frag_words[1] == "to"
    {
        return Some((
            "mistake_pattern:modal-to",
            "情态动词后误加 to（如 can to do）",
            "情态句型 · 情态动词后直接接动词原形",
        ));
    }
    if frag_words.len() >= 3 && GERUND_VERBS.contains(&frag_words[0]) && frag_words[1] == "to" {
        return Some((
            "mistake_pattern:gerund-to",
            "动名词动词后误接 to do",
            "非谓语句型 · enjoy / suggest / avoid 后应接 V-ing",
        ));
    }
    if frag_words.len() >= 2
        && matches!(
            frag_words[0],
            "discuss" | "discussed" | "discussing" | "marry" | "married" | "enter" | "entered" | "approach" | "approached"
        )
        && matches!(frag_words[1], "about" | "with" | "into" | "to")
        && !repl.contains(frag_words[1])
    {
        return Some((
            "mistake_pattern:transitive-extra-prep",
            "及物动词后多加介词（如 discuss about）",
            "动词搭配 · 直接接宾语，无需介词",
        ));
    }
    None
}

/// 在小写规范化后的句子里按 ASCII 整词边界查找词/短语，防止 `rate` 误中 `strategy`、`cover` 误中 `discovered`、`act` 误中 `React`。
fn contains_ascii_word_phrase(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let bytes = haystack.as_bytes();
    for (start, _) in haystack.match_indices(needle) {
        let end = start + needle.len();
        let left_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        let right_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if left_ok && right_ok {
            return true;
        }
    }
    false
}

/// 在拆分后的英文原句中为重点词/短语匹配真正出现它的那一句，避免长文里所有词条都套用开头第一段。
fn find_sentence_for_vocab(sentences: &[String], term: &str, lemma_key: &str) -> Option<String> {
    let needle = normalize_space_lower(term);
    if !needle.is_empty() {
        for s in sentences {
            if contains_ascii_word_phrase(&normalize_space_lower(s), &needle) {
                return Some(clip_chars(s, MAX_EXAMPLE_CHARS));
            }
        }
    }
    if !lemma_key.contains(' ') {
        for s in sentences {
            if extract_sentence_words(s).iter().any(|w| w == lemma_key) {
                return Some(clip_chars(s, MAX_EXAMPLE_CHARS));
            }
        }
    }
    None
}

/// 从学习笔记（重点词汇 + 语法纠错）生成排行事件：
/// - 重点词汇里的单词：若已由句子分析记过数，仅补充释义/词性不重复计数；多词短语按新词条计入。
/// - 语法纠错：归类写入「高频易错」（易错语法 + 易错词 + 易错句型）。
pub fn analyze_study_notes(
    check: bool,
    issues: &[StudyIssueSignal],
    vocab: &[StudyVocabSignal],
    source_text: &str,
) -> Vec<StudyEventInput> {
    let mut events = Vec::new();
    let sample_source = clip_chars(source_text, MAX_EXAMPLE_CHARS);
    let sentences = split_sentences(source_text);

    // 1. 重点词汇：短语（含空格）新计 1 次；单词仅补全词性/中文释义（或尚未存在时新建 1 次），杜绝与句子分词重复计数
    for word in vocab {
        let term = word.term.trim();
        if term.is_empty() || !is_ascii_alpha_word(term) {
            continue;
        }
        let is_phrase = term.contains(' ');
        let key = if is_phrase {
            normalize_space_lower(term)
        } else {
            lemmatize_en(term)
        };
        if key.len() < 2 || (!is_phrase && is_stop_word(&key)) {
            continue;
        }
        let display = if is_phrase || term.eq_ignore_ascii_case(&key) {
            term.to_string()
        } else {
            key.clone()
        };
        let expl = if word.synonyms.is_empty() {
            clip_chars(&word.meaning, 160)
        } else {
            clip_chars(&format!("{}（近义：{}）", word.meaning.trim(), word.synonyms.join(" / ")), 180)
        };
        let vocab_sentence = find_sentence_for_vocab(&sentences, term, &key).unwrap_or_else(|| {
            if contains_han(&sample_source) {
                String::new()
            } else {
                sample_source.clone()
            }
        });
        events.push(StudyEventInput {
            board: BOARD_LOOKUP_WORD.to_string(),
            sub_kind: SUB_WORD_SENTENCE.to_string(),
            item_key: key,
            display_label: display,
            secondary_label: word.pos.trim().to_string(),
            explanation: expl,
            hit_delta: 1,
            sentence_delta: 1,
            enrich_only: !is_phrase,
            example: Some(StudyEventExample {
                wrong_text: String::new(),
                right_text: clip_chars(&word.meaning, 120),
                sentence_text: vocab_sentence,
                explanation: String::new(),
            }),
        });
    }

    if !check {
        return events;
    }

    // 2. 易错记录（语法类别 + 具体易错词 + 易错句型）
    for issue in issues {
        let frag = issue.fragment.trim();
        if frag.is_empty() {
            continue;
        }
        let repl = issue.replacement.trim();
        let right_display = if repl.is_empty() { "(删掉)".to_string() } else { repl.to_string() };
        let expl = clip_chars(&issue.explanation, 180);
        let sent = if issue.sentence.trim().is_empty() {
            sample_source.clone()
        } else {
            clip_chars(&issue.sentence, MAX_EXAMPLE_CHARS)
        };
        let count = issue.times.unwrap_or(1).clamp(1, 20);

        let example = StudyEventExample {
            wrong_text: frag.to_string(),
            right_text: right_display.clone(),
            sentence_text: sent.clone(),
            explanation: expl.clone(),
        };

        // 2a. 易错语法类别（跨不同句子聚合同类语法弱项）
        let (gram_key, gram_label, gram_sub) = grammar_mistake_meta(&issue.category, &issue.explanation);
        events.push(StudyEventInput {
            board: BOARD_MISTAKE.to_string(),
            sub_kind: SUB_MISTAKE_GRAMMAR.to_string(),
            item_key: gram_key.to_string(),
            display_label: gram_label.to_string(),
            secondary_label: gram_sub.to_string(),
            explanation: expl.clone(),
            hit_delta: count,
            sentence_delta: 1,
            enrich_only: false,
            example: Some(example.clone()),
        });

        // 2b. 易错词 / 拼写 / 用词 / 短搭配
        let frag_words = frag.split_whitespace().count();
        let repl_words = repl.split_whitespace().count();
        if matches!(issue.category.as_str(), "spelling" | "word_choice" | "collocation")
            && frag_words <= 4
            && repl_words <= 4
        {
            let target_base = if !repl.is_empty() { repl } else { frag };
            let word_key = if target_base.contains(' ') {
                normalize_space_lower(target_base)
            } else {
                lemmatize_en(target_base)
            };
            if !word_key.is_empty() {
                events.push(StudyEventInput {
                    board: BOARD_MISTAKE.to_string(),
                    sub_kind: SUB_MISTAKE_WORD.to_string(),
                    item_key: format!("mistake_word:{word_key}"),
                    display_label: if target_base.contains(' ') {
                        target_base.to_string()
                    } else {
                        word_key.clone()
                    },
                    secondary_label: format!("易错词 · 误写为 {frag}"),
                    explanation: expl.clone(),
                    hit_delta: count,
                    sentence_delta: 1,
                    enrich_only: false,
                    example: Some(example.clone()),
                });
            }
        }

        // 2c. 易错句型 / 表达（优先匹配通用错句模板；否则归并多词中式英语/语序/句型片段）
        if let Some((pat_key, pat_label, pat_sub)) =
            match_mistake_pattern_template(frag, repl, &sent, &issue.explanation)
        {
            events.push(StudyEventInput {
                board: BOARD_MISTAKE.to_string(),
                sub_kind: SUB_MISTAKE_PATTERN.to_string(),
                item_key: pat_key.to_string(),
                display_label: pat_label.to_string(),
                secondary_label: pat_sub.to_string(),
                explanation: expl.clone(),
                hit_delta: count,
                sentence_delta: 1,
                enrich_only: false,
                example: Some(example.clone()),
            });
        } else if (matches!(issue.category.as_str(), "chinese_english" | "word_order")
            || (frag_words >= 2 && issue.category != "spelling"))
            && frag.chars().count() <= 80
        {
            let norm_f = normalize_space_lower(frag);
            let norm_r = normalize_space_lower(&right_display);
            events.push(StudyEventInput {
                board: BOARD_MISTAKE.to_string(),
                sub_kind: SUB_MISTAKE_PATTERN.to_string(),
                item_key: format!("mistake_pattern:{norm_f}=>{norm_r}"),
                display_label: format!("{frag} → {right_display}"),
                secondary_label: format!("易错句型 · {gram_label}"),
                explanation: expl,
                hit_delta: count,
                sentence_delta: 1,
                enrich_only: false,
                example: Some(example),
            });
        }
    }

    events
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentence_splitter_preserves_abbreviations_decimals_and_urls() {
        let text = "Dr. Smith paid $3.14 at https://example.com/v1.0. Then he left! Did you see him?";
        let parts = split_sentences(text);
        assert_eq!(
            parts,
            vec![
                "Dr. Smith paid $3.14 at https://example.com/v1.0.",
                "Then he left!",
                "Did you see him?",
            ]
        );
    }

    #[test]
    fn lemmatizer_normalizes_inflections_without_mangling_exceptions() {
        assert_eq!(lemmatize_en("schedules"), "schedule");
        assert_eq!(lemmatize_en("scheduled"), "schedule");
        assert_eq!(lemmatize_en("scheduling"), "schedule");
        assert_eq!(lemmatize_en("policies"), "policy");
        assert_eq!(lemmatize_en("studied"), "study");
        assert_eq!(lemmatize_en("submitted"), "submit");
        assert_eq!(lemmatize_en("written"), "write");
        assert_eq!(lemmatize_en("children"), "child");
        // 3 字母不规则动词必须命中词形还原（不得被 len < 4 短路）
        assert_eq!(lemmatize_en("met"), "meet");
        assert_eq!(lemmatize_en("ate"), "eat");
        assert_eq!(lemmatize_en("won"), "win");
        assert_eq!(lemmatize_en("hid"), "hide");
        assert_eq!(lemmatize_en("sat"), "sit");
        // 非 ASCII / 含多字节 UTF-8 字符绝不按字节切片触发 panic（如 '人' 尾两字节同为 0xBA）
        assert_eq!(lemmatize_en("人ing"), "人ing");
        assert_eq!(lemmatize_en("a人ed"), "a人ed");
        assert_eq!(lemmatize_en("😘ed"), "😘ed");
        assert_eq!(lemmatize_en("well-known"), "well-known");
        // 例外词绝不能被削坏
        for keep in ["business", "series", "process", "status", "meeting", "building", "united", "morning"] {
            assert_eq!(lemmatize_en(keep), keep, "{keep} 不应被截断");
        }
        // [审计 P1-1] 常见静音 -e 动词（-ed / -ing 一致还原）、5 字母 -ed、-zes / -ches 与非静音 -ng/-et 动词精确还原
        for (input, expected) in [
            ("charged", "charge"), ("charging", "charge"), ("charges", "charge"),
            ("changed", "change"), ("changing", "change"),
            ("forced", "force"), ("forcing", "force"),
            ("handled", "handle"), ("handling", "handle"),
            ("shared", "share"), ("sharing", "share"),
            ("compared", "compare"), ("comparing", "compare"),
            ("caused", "cause"), ("causing", "cause"),
            ("solved", "solve"), ("solving", "solve"),
            ("increased", "increase"), ("increasing", "increase"),
            ("released", "release"), ("releasing", "release"),
            ("achieved", "achieve"), ("achieving", "achieve"),
            ("served", "serve"), ("serving", "serve"),
            ("placed", "place"), ("placing", "place"),
            ("noticed", "notice"), ("noticing", "notice"),
            ("saved", "save"), ("moved", "move"), ("noted", "note"), ("based", "base"),
            ("analyzes", "analyze"), ("recognizes", "recognize"), ("sizes", "size"), ("caches", "cache"),
            ("watches", "watch"), ("matches", "match"), ("buzzes", "buzz"),
            ("belonged", "belong"), ("prolonged", "prolong"),
            ("budgeted", "budget"), ("targeted", "target"), ("marketed", "market"), ("interpreted", "interpret"),
            ("controlled", "control"), ("installed", "install"),
            ("dying", "die"), ("lying", "lie"), ("tying", "tie"),
            // [R1-P1-9..11] 3 字母双辅音、固有双辅音、-oud/-sync/arc/combat/murmur/brooches 回归
            ("added", "add"), ("adding", "add"), ("erred", "err"), ("ebbed", "ebb"),
            ("boycotted", "boycott"), ("butted", "butt"), ("purred", "purr"),
            ("putting", "put"), ("putted", "putt"),
            ("clouded", "cloud"), ("synced", "sync"), ("resynced", "resync"), ("arced", "arc"),
            ("combated", "combat"), ("murmured", "murmur"), ("brooches", "brooch"),
        ] {
            assert_eq!(lemmatize_en(input), expected, "lemmatize_en({input}) 应为 {expected}");
        }
    }

    #[test]
    fn extracts_cross_sentence_content_words_excluding_stopwords_and_code() {
        let text = "We scheduled a resilient migration at https://api.test.com/v1_beta. The resilient team will schedule another review tomorrow.";
        let events = analyze_text_translation(text, "译文", Some("en"), true, Some("zh"));
        let words: HashMap<&str, (i64, i64)> = events
            .iter()
            .filter(|e| e.board == BOARD_LOOKUP_WORD)
            .map(|e| (e.item_key.as_str(), (e.hit_delta, e.sentence_delta)))
            .collect();

        assert_eq!(words.get("resilient"), Some(&(2, 2)), "跨两句出现的 resilient 应记 2 次 2 句");
        assert_eq!(words.get("schedule"), Some(&(2, 2)), "scheduled 与 schedule 应归一合并为 2 次 2 句");
        assert!(!words.contains_key("the"));
        assert!(!words.contains_key("will"));
        assert!(!words.contains_key("https"));
        assert!(!words.contains_key("v1_beta"));
    }

    #[test]
    fn grammar_detector_recognizes_core_structures_with_anti_false_positives() {
        let keys = |s: &str| -> HashSet<&'static str> {
            extract_sentence_grammar(s).into_iter().map(|m| m.key).collect()
        };

        assert!(keys("I have already finished the quarterly report.").contains("grammar:present-perfect"));
        assert!(!keys("I have a big red book on the desk.").contains("grammar:present-perfect"), "have + 名词不是完成时");

        assert!(keys("She had never visited Tokyo before 2024.").contains("grammar:past-perfect"));
        assert!(!keys("She had dinner with her team yesterday.").contains("grammar:past-perfect"));

        assert!(keys("The bridge was built in 1998 and has been maintained well.").contains("grammar:passive-voice"));
        assert!(!keys("I am very interested in this topic.").contains("grammar:passive-voice"), "interested 是表语形容词");

        assert!(keys("You should have told me earlier.").contains("grammar:modal-perfect"));
        assert!(keys("Although it rained heavily, we finished on time.").contains("grammar:concession-clause"));
        assert!(keys("It is essential for engineers to write clear tests.").contains("grammar:it-formal-subject"));
        assert!(keys("Not only did she finish early, but she also helped others.").contains("grammar:not-only-but-also"));
        assert!(keys("I used to live in Shanghai, and now I am used to working remotely.").contains("grammar:used-to"));
        assert!(keys("I used to live in Shanghai, and now I am used to working remotely.").contains("grammar:be-used-to"));
        assert!(keys("There are three critical bugs in the queue.").contains("grammar:there-be"));
        assert!(keys("She enjoys reading books and decided to learn Rust.").contains("grammar:gerund-infinitive"));
        assert!(keys("I wish I were taller.").contains("grammar:subjunctive-wish"));

        // [审计 P2-5] have/has/had + 定语形容词 -ed 不误报完成时；'s + V3 区分完成时与被动语态；并列连词核对词序
        assert!(!keys("We have limited time.").contains("grammar:present-perfect"));
        assert!(!keys("She has advanced skills.").contains("grammar:present-perfect"));
        assert!(!keys("He had mixed feelings.").contains("grammar:past-perfect"));
        assert!(keys("They have limited the scope.").contains("grammar:present-perfect"));
        assert!(keys("They have fixed the bug.").contains("grammar:present-perfect"));
        // [R1-P1-12] 句末不及物 / 人称与反身代词宾语 / 短语动词必须正常命中完成时
        assert!(keys("He has fixed it.").contains("grammar:present-perfect"));
        assert!(keys("The car has broken down.").contains("grammar:present-perfect"));
        assert!(keys("He has retired.").contains("grammar:present-perfect"));
        assert!(keys("She has dedicated herself to teaching.").contains("grammar:present-perfect"));

        let he_finished = keys("He's finished the report.");
        assert!(he_finished.contains("grammar:present-perfect"), "He's finished 应判现在完成时");
        assert!(!he_finished.contains("grammar:passive-voice"), "He's finished 不得误判被动语态");
        let she_gone = keys("She's gone home.");
        assert!(she_gone.contains("grammar:present-perfect"));
        assert!(!she_gone.contains("grammar:passive-voice"));
        assert!(keys("It's designed by Apple.").contains("grammar:passive-voice"));

        assert!(!keys("We didn't have coffee or tea either.").contains("grammar:either-neither"));
        assert!(keys("You can choose either coffee or tea.").contains("grammar:either-neither"));
        assert!(!keys("I tried but it is not only difficult.").contains("grammar:not-only-but-also"));
    }

    #[test]
    fn aggregates_same_grammar_across_different_sentences() {
        let text = "I have finished the draft. She has already sent the email. They haven't replied yet.";
        let events = analyze_text_translation(text, "译文", Some("en"), true, Some("zh"));
        let pp = events
            .iter()
            .find(|e| e.board == BOARD_LOOKUP_GRAMMAR && e.item_key == "grammar:present-perfect")
            .expect("应识别出跨 3 句的现在完成时");
        assert_eq!(pp.hit_delta, 3);
        assert_eq!(pp.sentence_delta, 3);
    }

    #[test]
    fn analyzes_zh_to_en_translation_output_for_english_words_and_grammar() {
        let events = analyze_text_translation(
            "尽管下雨了，我们还是按时完成了报告。",
            "Although it rained, we have already completed the report on time.",
            Some("zh"),
            true,
            Some("en"),
        );
        assert!(events.iter().any(|e| e.board == BOARD_LOOKUP_GRAMMAR && e.item_key == "grammar:concession-clause"));
        assert!(events.iter().any(|e| e.board == BOARD_LOOKUP_GRAMMAR && e.item_key == "grammar:present-perfect"));
        assert!(events.iter().any(|e| e.board == BOARD_LOOKUP_WORD && e.item_key == "complete"));
    }

    #[test]
    fn classifies_word_lookup_correction_and_study_notes_mistakes_consistently() {
        let lookup_ev = build_word_lookup_events(
            "recieve",
            "receive",
            "/rɪˈsiːv/ · v.",
            "收到；接收",
            false,
            Some("receive"),
            Some("c 后面写 ei。"),
        );
        let word_ev = lookup_ev.iter().find(|e| e.board == BOARD_LOOKUP_WORD && e.item_key == "receive").unwrap();
        assert!(word_ev.example.is_none(), "英文拼写纠错不在高频词榜重复塞入「错 → 正」例句");
        let mistake_ev = lookup_ev.iter().find(|e| e.board == BOARD_MISTAKE && e.item_key == "mistake_word:receive").unwrap();
        assert_eq!(mistake_ev.example.as_ref().unwrap().sentence_text, "", "错词卡已有 wrong/right 对照，不重复填 sentence_text");

        // [审计 P1-2 / R1-P1-13] 直接查屈折形式（charges / children）归并到词干，且绝不把屈折音标污染到原形下
        let inflected_ev = build_word_lookup_events("children", "children", "/ˈtʃɪldrən/ · n.", "孩子", false, None, None);
        assert_eq!(inflected_ev[0].item_key, "child");
        assert_eq!(inflected_ev[0].display_label, "child");
        assert_eq!(inflected_ev[0].secondary_label, "n.", "屈折词的音标不得写到原形下");
        let charges_ev = build_word_lookup_events("charges", "charges", "/tʃɑːdʒɪz/", "收费", false, None, None);
        assert_eq!(charges_ev[0].item_key, "charge");
        assert_eq!(charges_ev[0].secondary_label, "");
        let proper_ev = build_word_lookup_events("微信", "WeChat", "", "微信", false, None, None);
        assert_eq!(proper_ev[0].item_key, "wechat");
        assert_eq!(proper_ev[0].display_label, "WeChat");
        assert_eq!(proper_ev[0].example.as_ref().unwrap().sentence_text, "微信 → WeChat");

        // [审计 P2-3] 划选屈折词（received）不以屈折形式作为展示标签
        let gloss_ev = build_gloss_lookup_event("received", "v", "收到", "", "They received the package.").unwrap();
        assert_eq!(gloss_ev.item_key, "receive");
        assert_eq!(gloss_ev.display_label, "receive");

        let notes_ev = analyze_study_notes(
            true,
            &[
                StudyIssueSignal {
                    fragment: "recieve".into(),
                    replacement: "receive".into(),
                    category: "spelling".into(),
                    explanation: "c 后面写 ei。".into(),
                    times: Some(1),
                    sentence: "I recieve your letter.".into(),
                },
                StudyIssueSignal {
                    fragment: "discuss about".into(),
                    replacement: "discuss".into(),
                    category: "collocation".into(),
                    explanation: "discuss 是及物动词，不加 about。".into(),
                    times: Some(1),
                    sentence: "Let us discuss about the plan.".into(),
                },
                StudyIssueSignal {
                    fragment: "I very like".into(),
                    replacement: "I really like".into(),
                    category: "chinese_english".into(),
                    explanation: "very 不能直接修饰动词 like。".into(),
                    times: Some(1),
                    sentence: "I very like this song.".into(),
                },
            ],
            &[
                StudyVocabSignal {
                    term: "receive".into(),
                    pos: "v".into(),
                    meaning: "收到".into(),
                    synonyms: vec!["get".into()],
                },
                StudyVocabSignal {
                    term: "take for granted".into(),
                    pos: "phr".into(),
                    meaning: "视为理所当然".into(),
                    synonyms: vec![],
                },
            ],
            "I recieve your letter. Later we should never take for granted such a resilient design.",
        );

        // 拼写错误与查词纠错必须落到同一个 mistake_word:receive 键上
        assert!(notes_ev.iter().any(|e| e.board == BOARD_MISTAKE && e.item_key == "mistake_word:receive"));
        // 识别出通用错句模板
        assert!(notes_ev.iter().any(|e| e.board == BOARD_MISTAKE && e.item_key == "mistake_pattern:transitive-extra-prep"));
        assert!(notes_ev.iter().any(|e| e.board == BOARD_MISTAKE && e.item_key == "mistake_pattern:very-verb"));
        // 单词 vocab 只补元信息（enrich_only=true，防重复计数），多词短语按新词条计入（enrich_only=false）且匹配所在句子
        let single = notes_ev.iter().find(|e| e.board == BOARD_LOOKUP_WORD && e.item_key == "receive").unwrap();
        assert!(single.enrich_only);
        let phrase = notes_ev.iter().find(|e| e.board == BOARD_LOOKUP_WORD && e.item_key == "take for granted").unwrap();
        assert!(!phrase.enrich_only);
        assert_eq!(
            phrase.example.as_ref().unwrap().sentence_text,
            "Later we should never take for granted such a resilient design."
        );

        // [R1-P1-14] find_sentence_for_vocab 严格按整词边界匹配，不被 strategy/discovered/React 子串误命中
        let boundary_ev = analyze_study_notes(
            false,
            &[],
            &[
                StudyVocabSignal { term: "cover".into(), pos: "v".into(), meaning: "覆盖".into(), synonyms: vec![] },
                StudyVocabSignal { term: "act".into(), pos: "v".into(), meaning: "行动".into(), synonyms: vec![] },
            ],
            "We discovered a new strategy. The policy covered all cases. 用 React 重构前端页面。",
        );
        let cover_ev = boundary_ev.iter().find(|e| e.item_key == "cover").unwrap();
        assert_eq!(cover_ev.example.as_ref().unwrap().sentence_text, "The policy covered all cases.");
        let act_ev = boundary_ev.iter().find(|e| e.item_key == "act").unwrap();
        assert_eq!(act_ev.example.as_ref().unwrap().sentence_text, "");
    }

    #[test]
    fn round2_audit_lemmatizer_phonetic_and_grammar_regressions() {
        // 1) [R2-Report P1 #2] -iate/-uate 动词族、常见静音 e 词干、美式 enroll、复数与 4 字母 -ied/-eed 统一还原
        for (input, expected) in [
            ("appreciated", "appreciate"),
            ("appreciating", "appreciate"),
            ("evaluated", "evaluate"),
            ("evaluating", "evaluate"),
            ("initiated", "initiate"),
            ("initiating", "initiate"),
            ("negotiated", "negotiate"),
            ("negotiating", "negotiate"),
            ("associated", "associate"),
            ("graduated", "graduate"),
            ("determined", "determine"),
            ("determining", "determine"),
            ("examined", "examine"),
            ("examining", "examine"),
            ("imagined", "imagine"),
            ("undermined", "undermine"),
            ("preceded", "precede"),
            ("conceded", "concede"),
            ("interfered", "interfere"),
            ("adhered", "adhere"),
            ("disclosed", "disclose"),
            ("enclosed", "enclose"),
            ("diagnosed", "diagnose"),
            ("choosing", "choose"),
            ("alleged", "allege"),
            ("obliged", "oblige"),
            ("intrigued", "intrigue"),
            ("plagued", "plague"),
            ("enqueued", "enqueue"),
            ("overvalued", "overvalue"),
            ("enrolled", "enroll"),
            ("enrolling", "enroll"),
            ("enrolls", "enroll"),
            ("buses", "bus"),
            ("gases", "gas"),
            ("lenses", "lens"),
            ("quizzes", "quiz"),
            ("died", "die"),
            ("lied", "lie"),
            ("tied", "tie"),
            ("agreed", "agree"),
            ("disagreed", "disagree"),
            ("guaranteed", "guarantee"),
            // 防误补 e 的反例守卫
            ("repeated", "repeat"),
            ("defeated", "defeat"),
            ("treated", "treat"),
            ("heated", "heat"),
            ("seated", "seat"),
            ("floated", "float"),
            ("coated", "coat"),
            ("focused", "focus"),
            ("biased", "bias"),
            ("unbiased", "unbias"),
            ("severed", "sever"),
            ("buttoned", "button"),
            ("neighbored", "neighbor"),
            ("succeeded", "succeed"),
            ("proceeded", "proceed"),
            ("exceeded", "exceed"),
            ("agreeing", "agree"),
        ] {
            assert_eq!(lemmatize_en(input), expected, "lemmatize_en({input:?})");
        }

        // 2) [R2-Report P1 #3 & P2 #6 + R1-CodeReview P1 #2/#3] has_phonetic_notation 支持音节分隔点与中文前缀音标，同时拒绝带空格多词性与 ASCII 方括号标签；屈折查词剔除全部音标段并保留无音标多词性
        assert!(has_phonetic_notation("/rɪˈsiːv/ · 动"));
        assert!(has_phonetic_notation("[rɪˈsiːv]"));
        assert!(has_phonetic_notation("/tʃɑːdʒ/"));
        assert!(has_phonetic_notation("/ˈtʃɪl.drən/ · n."));
        assert!(has_phonetic_notation("[ˈtʃɪl.drən] · n."));
        assert!(has_phonetic_notation("/ˈpɒl.ə.siz/"));
        assert!(has_phonetic_notation("英/ˈtʃɪldrən/ · n."));
        assert!(has_phonetic_notation("美[ˈtʃɪldrən] · n."));
        assert!(!has_phonetic_notation("v / n / adj"));
        assert!(!has_phonetic_notation("verb / noun / adj"));
        assert!(!has_phonetic_notation("n. / v."));
        assert!(!has_phonetic_notation("v/n/adj"));
        assert!(!has_phonetic_notation("/v.t./"));
        assert!(!has_phonetic_notation("/e.g./"));
        assert!(!has_phonetic_notation("操作/run/停止"));
        assert!(!has_phonetic_notation("[formal]"));
        assert!(!has_phonetic_notation("[formal] mitigate"));
        assert!(!has_phonetic_notation("[v] run"));
        assert!(!has_phonetic_notation("[US] color"));
        assert!(!has_phonetic_notation("/US/"));
        assert!(!has_phonetic_notation("/formal/"));
        assert!(!has_phonetic_notation("/v/"));

        for (raw_sec, expected_sec) in [
            ("n. / v.", "n. / v."),
            ("/ˈtʃɪl.drən/ · n.", "n."),
            ("[ˈtʃɪl.drən] · n.", "n."),
            ("英/ˈtʃɪldrən/ · n.", "n."),
            ("美[ˈtʃɪldrən] · n.", "n."),
            ("UK /ˈtʃɪldrən/ · US /ˈtʃɪldrən/ · n.", "n."),
            ("n. · /ˈtʃɪldrən/", "n."),
        ] {
            let ev = build_word_lookup_events("children", "children", raw_sec, "孩子", false, None, None);
            assert_eq!(ev[0].item_key, "child");
            assert_eq!(
                ev[0].secondary_label, expected_sec,
                "屈折查词 secondary_label 处理异常：raw={raw_sec:?}"
            );
        }

        // 3) [R2-Report P2 #6] 缩写被动不定式/介词搭配与 have + 形容词化 V3 防误报
        for passive_sent in [
            "He's told to wait.",
            "She's asked to leave.",
            "He's paid to do this.",
            "He's known for his honesty.",
            "She's known as a great mentor.",
        ] {
            let keys: Vec<&str> = extract_sentence_grammar(passive_sent).into_iter().map(|g| g.key).collect();
            assert!(
                !keys.contains(&"grammar:present-perfect"),
                "被动缩写不应误判现在完成时：{passive_sent} -> {keys:?}"
            );
            assert!(
                keys.contains(&"grammar:passive-voice"),
                "被动缩写应归入被动语态：{passive_sent} -> {keys:?}"
            );
        }
        // 真完成时缩写仍正常命中
        for perfect_sent in [
            "He's gone to school.",
            "She's decided to stay.",
            "He's worked for ten years.",
            "He's finished the report.",
        ] {
            let keys: Vec<&str> = extract_sentence_grammar(perfect_sent).into_iter().map(|g| g.key).collect();
            assert!(
                keys.contains(&"grammar:present-perfect"),
                "真完成时缩写应命中：{perfect_sent} -> {keys:?}"
            );
        }
        // have + 形容词化过去分词 + 裸名词不误判完成时；带限定词/代词/句末不及物照常命中
        for adj_sent in [
            "They have closed doors.",
            "She has proven results.",
            "We have automated tests.",
        ] {
            let keys: Vec<&str> = extract_sentence_grammar(adj_sent).into_iter().map(|g| g.key).collect();
            assert!(
                !keys.contains(&"grammar:present-perfect"),
                "have + 形容词化 V3 不应误判完成时：{adj_sent} -> {keys:?}"
            );
        }
        for true_perf in [
            "They have closed the doors.",
            "The store has closed.",
            "She has proven it.",
            "We have automated the tests.",
        ] {
            let keys: Vec<&str> = extract_sentence_grammar(true_perf).into_iter().map(|g| g.key).collect();
            assert!(
                keys.contains(&"grammar:present-perfect"),
                "真完成时应命中：{true_perf} -> {keys:?}"
            );
        }
    }
}
