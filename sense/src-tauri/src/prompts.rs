//! 系统提示词：编译期内联，运行时不依赖资源目录。
//!
//! 文件放在 `src-tauri/resources/prompts/`，打包时随 app 分发；
//! `include_str!` 保证 dev 与 release 读到同一份。

use std::sync::OnceLock;

const WORD_PROMPT: &str = include_str!("../resources/prompts/system-word.txt");
/// 中文输入的补充：先译成英文，再解析那个英文词。只追加在查词提示词后面，不改上文。
const WORD_ZH_PROMPT: &str = include_str!("../resources/prompts/system-word-zh.txt");
/// 英文输入的补充：先看是不是一句话、写法对不对，再解析。同样只追加在后面，不改上文。
const WORD_EN_PROMPT: &str = include_str!("../resources/prompts/system-word-en.txt");
/// 学习笔记：一段英文里写错的地方 + 重点词汇和近义词（阅读视图译完之后发）。
const STUDY_PROMPT: &str = include_str!("../resources/prompts/system-study.txt");
#[allow(dead_code)] // D9 校对管线才用
const PROOFREAD_PROMPT: &str = include_str!("../resources/prompts/system-proofread.txt");

/// 原文里唯一带变量的那一行。
const WORD_INPUT_TEMPLATE: &str =
    r#"{"word":"{{WORD}}","lang":"{{LANG}}","level":"{{LEVEL}}","context":{{CONTEXT}}}"#;

const INPUT_NOTE: &str =
    "输入由 user 消息给出：一个 JSON 对象，含 word / lang / level / context 四个字段。";

/// 把变量行换成静态说明。
///
/// 这样系统前缀逐字节稳定（能命中 provider 的 prompt caching），
/// 变量一律由 user 消息承载，也不会因为单词里的引号破坏 JSON。
fn normalize(raw: &str, template: &str) -> String {
    raw.replace(template, INPUT_NOTE).trim_end().to_string()
}

/// 一种输入语言对应的系统提示词，连同它的内容指纹。
struct WordPrompt {
    system: String,
    hash: String,
}

fn word_prompt(system: String) -> WordPrompt {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(system.as_bytes());
    let digest = hasher.finalize();
    WordPrompt {
        hash: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
        system,
    }
}

/// 按输入语言取查词提示词。
///
/// 两种输入都是「原提示词 + 自己的一节」，各有一份稳定的前缀和指纹，改一边不连累另一边的缓存：
/// 英文追加「是不是一句话、写法对不对」，中文追加「先译成英文、再解析英文词」。
fn word_prompt_for(lang: &str) -> &'static WordPrompt {
    static EN: OnceLock<WordPrompt> = OnceLock::new();
    static ZH: OnceLock<WordPrompt> = OnceLock::new();
    let with = |section: &str| {
        let base = normalize(WORD_PROMPT, WORD_INPUT_TEMPLATE);
        word_prompt(format!("{base}\n\n{}", section.trim_end()))
    };
    if lang == "zh" {
        ZH.get_or_init(|| with(WORD_ZH_PROMPT))
    } else {
        EN.get_or_init(|| with(WORD_EN_PROMPT))
    }
}

/// prompt 内容指纹，进缓存 key：改提示词自动失效。中英文各有各的，互不连累。
pub fn word_prompt_hash(lang: &str) -> &'static str {
    &word_prompt_for(lang).hash
}

pub fn word_system(lang: &str) -> &'static str {
    &word_prompt_for(lang).system
}

#[allow(dead_code)] // D9 校对管线才用
pub fn proofread_system() -> &'static str {
    PROOFREAD_PROMPT.trim_end()
}

pub fn study_system() -> &'static str {
    STUDY_PROMPT.trim_end()
}

/// 学习笔记的用户消息，句子从 1 编号。`check` 为 false 时只要词汇：这段英文是模型译出来的，不是用户写的，没有错可挑；
/// `words` 为 false 时只查写法：改好的文字再查一遍，词汇已经有了。
pub fn study_message(sentences: &[String], check: bool, words: bool) -> String {
    let numbered: Vec<_> = sentences
        .iter()
        .enumerate()
        .map(|(index, text)| serde_json::json!({ "id": index + 1, "text": text }))
        .collect();
    serde_json::json!({ "sentences": numbered, "check": check, "words": words }).to_string()
}

/// 用户消息就是一个 JSON 行，用 serde_json 转义。
pub fn user_message(word: &str, lang: &str, context: Option<&str>) -> String {
    serde_json::json!({
        "word": word,
        "lang": lang,
        "level": "B2",
        "context": context,
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_prompt_keeps_examples_and_drops_placeholders() {
        for lang in ["en", "zh"] {
            let system = word_system(lang);
            assert!(system.contains("# 角色"), "{lang}：角色段必须在");
            assert!(system.contains("# 规则"), "{lang}：规则段必须在");
            assert!(system.contains("# 输出结构"), "{lang}：输出结构必须在");
            assert!(system.contains("# 示例"), "{lang}：示例是质量的另一半，必须在");
            assert!(
                !system.contains("{{"),
                "{lang}：系统前缀里不能残留变量占位符，否则逐字节不稳定"
            );
            assert!(system.contains(INPUT_NOTE), "{lang}：应替换成静态输入说明");
        }
    }

    #[test]
    fn word_prompt_is_stable_across_calls() {
        for lang in ["en", "zh"] {
            assert_eq!(word_system(lang), word_system(lang));
            assert_eq!(
                word_system(lang).as_ptr(),
                word_system(lang).as_ptr(),
                "{lang}：应复用同一份字符串，不该每次重建"
            );
            assert_eq!(word_prompt_hash(lang), word_prompt_hash(lang));
        }
    }

    #[test]
    fn both_languages_only_append_to_the_original_prompt() {
        let base = normalize(WORD_PROMPT, WORD_INPUT_TEMPLATE);
        let section = |lang: &str| {
            let system = word_system(lang);
            assert!(system.starts_with(&base), "{lang}：必须以原提示词逐字开头");
            &system[base.len()..]
        };

        // 英文：先判断是不是一句话，再检查写法。答复的写法前端按它认（translated.ts 的 isSentenceReply、correction.ts）
        let english = section("en");
        assert!(english.contains("# 英文输入"), "追加的一节必须在");
        assert!(!english.contains("# 中文输入"), "英文提示词不能带中文输入那一节");
        assert!(english.contains(r#"只输出 {"kind":"sentence"}"#), "整句要交回去走翻译");
        assert!(english.contains(r#"{"corrected":""#), "写错了要给出 correction.corrected");
        assert!(english.contains("拿不准就是 null"), "宁可漏报，不能误报");

        // 中文：先翻译再解析
        let chinese = section("zh");
        assert!(chinese.contains("# 中文输入"), "追加的一节必须在");
        assert!(!chinese.contains("# 英文输入"), "中文提示词不能带英文输入那一节");
        assert!(chinese.contains("先翻译，再解析"), "要说清楚先翻译再解析");
        // 整句不能硬挑一个词出来解析（「她又回复了」→ reply）；答复的写法前端按它认（translated.ts 的 isSentenceReply）
        assert!(chinese.contains(r#"只输出 {"kind":"sentence"}"#), "整句要交回去走翻译");
        assert!(chinese.contains("\"en\""), "要要求词条 lang 填 en");
        assert!(chinese.contains("recharge"), "选词的例子必须在（多义词要换成义项靠前的译词）");
        // 语种要求写成「哪些字段只写英文」的负面清单，没写成「中文只出现在…」的白名单：
        // 白名单漏了 scene / domains，模型会照字面把它们也写成英文，zod 又会把非法 scene 悄悄改成「日常」
        assert!(
            chinese.contains("scene 与 domains 仍然是中文"),
            "必须交代 scene / domains 仍是中文"
        );
    }

    #[test]
    fn study_prompt_covers_mistakes_vocabulary_and_non_english_text() {
        let system = study_system();
        assert!(system.contains(r#"只输出 {"english":false}"#), "不是英文时要能说出来，不许硬挑错");
        assert!(system.contains("check 为 false 时，corrections 一律是 []"), "模型自己的译文不挑错");
        assert!(system.contains("words 为 false 时，vocab 一律是 []"), "改好的文字再查一遍，不用再给词汇");
        assert!(system.contains("只在 check 为 true 时判断") && system.contains("check 为 false 时跳过这一步"), "应用自己译的英文里有拼音，也不能说不是英文");
        assert!(system.contains("逐字连续"), "fragment 要能在原文里原样搜到");
        for kind in ["名词单复数", "代词", "动词形式", "缺词"] {
            assert!(system.matches(kind).count() >= 2, "{kind}：既要算错误，也要说清归到 other");
        }
        assert!(system.contains("先写 corrected") && system.contains("不能只改一半"), "一处两个错只改一个，下一次就会说自己给的改法错了");
        assert!(system.contains("原句就必须正好变成 corrected"), "几条改法合起来要成句");
        assert!(system.contains("误报比漏报更糟"));
        assert!(system.contains("synonyms 给 1–3 个"), "重点词汇要带近义词");
        // 示例必须是合法 JSON，而且自己守规矩：照着几条改法改，正好得到整句
        let line = |prefix: &str| {
            let raw = system.lines().find_map(|line| line.strip_prefix(prefix)).expect("示例必须在");
            serde_json::from_str::<serde_json::Value>(raw).expect("示例必须是合法 JSON")
        };
        let (input, output) = (line("输入："), line("输出："));
        for fix in output["corrections"].as_array().expect("corrections") {
            let sentence = input["sentences"].as_array().expect("sentences").iter().find(|item| item["id"] == fix["id"]).expect("编号要对得上");
            let mut text = sentence["text"].as_str().expect("text").to_string();
            for issue in fix["issues"].as_array().expect("issues") {
                let fragment = issue["fragment"].as_str().expect("fragment");
                assert_eq!(text.matches(fragment).count(), 1, "{issue}");
                text = text.replacen(fragment, issue["replacement"].as_str().expect("replacement"), 1);
            }
            assert_eq!(text, fix["corrected"].as_str().expect("corrected"));
        }
        assert!(output["vocab"].as_array().is_some_and(|items| !items.is_empty()));
    }

    #[test]
    fn study_message_escapes_the_text_and_says_whether_to_check() {
        let message = |sentences: &[&str], check, words| -> serde_json::Value {
            let sentences: Vec<String> = sentences.iter().map(|text| text.to_string()).collect();
            serde_json::from_str(&study_message(&sentences, check, words)).expect("必须是合法 JSON")
        };
        assert_eq!(
            message(&["He said \"hi\".", "Bye.\n"], true, false),
            serde_json::json!({
                "sentences": [{ "id": 1, "text": "He said \"hi\"." }, { "id": 2, "text": "Bye.\n" }],
                "check": true,
                "words": false,
            })
        );
        assert_eq!(message(&["ok"], false, true)["check"], false);
    }

    #[test]
    fn prompts_for_the_two_languages_have_separate_fingerprints() {
        assert_ne!(word_prompt_hash("en"), word_prompt_hash("zh"), "改一边不能连累另一边的缓存");
        assert_eq!(word_prompt_hash("en").len(), 64);
        assert_eq!(word_prompt_hash("zh").len(), 64);
        // 不认识的语言按英文处理，不会各自生出一份新提示词
        assert_eq!(word_prompt_hash("fr"), word_prompt_hash("en"));
        assert_eq!(word_system("fr").as_ptr(), word_system("en").as_ptr());
    }

    #[test]
    fn user_message_is_valid_json_and_escapes_quotes() {
        let message = user_message("he said \"hi\"", "en", None);
        let value: serde_json::Value = serde_json::from_str(&message).expect("必须是合法 JSON");
        assert_eq!(value["word"], "he said \"hi\"");
        assert_eq!(value["lang"], "en");
        assert!(value["context"].is_null());
    }

    #[test]
    fn context_is_passed_through() {
        let message = user_message("charge", "en", Some("He was charged with fraud."));
        let value: serde_json::Value = serde_json::from_str(&message).expect("合法 JSON");
        assert_eq!(value["context"], "He was charged with fraud.");
    }
}
