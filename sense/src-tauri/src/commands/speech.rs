//! 朗读：把一段文字交给 DeepSeek 的语音接口，边合成边把声音推给前端播放。
//!
//! 只有当前服务是 DeepSeek、填了 Key、而且它会念这种语言时才走这里；其余情况回 [`Engine::System`]，
//! 由前端改用系统自带的语音。Key 只在 Rust 里用，前端拿到的只有声音。
//!
//! 接口：`POST {主机}/v1/tools/tts`，见 <https://api-docs.deepseek.com/guides/tts>。按字数计费
//! （2026-12-24：每 10,000 字符 0.45 美元，限时五折；一个汉字算 2 个字符），所以读过的声音留在内存里，再点不重复花钱。

use std::collections::hash_map::RandomState;
use std::collections::VecDeque;
use std::future::{poll_fn, Future};
use std::hash::BuildHasher;
use std::pin::Pin;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use http_body::Body as _;
use serde::Serialize;
use serde_json::{json, Value};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::AppHandle;
use tokio::sync::watch;
use tokio::time::{timeout, timeout_at, Instant};

use crate::providers::{self as provider_registry, openai_compat, Provider};
use crate::{secrets, settings};

const SETTINGS_KEY: &str = "speech_voice";
/// 用系统自带的语音，不请求 DeepSeek。
const SYSTEM: &str = "system";
/// 能选的声音，第一个是默认。前两个是 DeepSeek 的 `voice_id`（女声、男声）。
const VOICES: &[&str] = &["stella", "tide", SYSTEM];

/// DeepSeek 会念的语言（语言表里的代码）。接口没有语言参数，它按文字自己认；
/// 不在这里的（法语、德语……）发过去会用别的语言的读法硬念，所以留给系统语音。
const SPOKEN: &[&str] = &["zh", "zh-Hant", "en", "ja", "ko", "ar", "th", "vi", "id"];

/// 一次请求最多多少计费字符（接口的上限）。前端会先切成小段，这里只是兜底。
const MAX_BILLED: usize = 10_000;
/// 从发出请求到第一声最多等多久（响应头也算在内）。实测 0.7–1 秒；等不到就让用户先听系统语音，别对着没声音的按钮发呆。
const FIRST_AUDIO_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 8 });
/// 已经开始出声后，多久没有新数据算断了。
const IDLE_TIMEOUT: Duration = Duration::from_secs(10);
/// 请求结束、或被用户停掉时，已经这么久没有收到任何东西：这条连接可能已经死了。
const QUIET_IS_SUSPECT: Duration = Duration::from_millis(if cfg!(test) { 500 } else { 2_000 });
/// 整条请求的上限。
const TOTAL_TIMEOUT: Duration = Duration::from_secs(90);

/// 16 位单声道、每秒 24000 个采样（接口固定这样回，前端按它播放）。
const SAMPLE_RATE: &str = "24000";
/// 攒够 0.2 秒再推一次：接口一片最小只有几十字节，逐片推太碎。必须是偶数（一个采样两个字节）。
const FLUSH_BYTES: usize = 9_600;
/// 内存里最多留多少声音：约 36 分钟，中文约一万字以内。
const CACHE_BYTES: usize = 100 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    /// DeepSeek 的声音，已经从通道推给前端
    Lifelike,
    /// 这段请前端用系统自带的语音读
    System,
}

#[derive(Debug, Serialize)]
pub struct SpeakResult {
    pub engine: Engine,
    /// 一共推了多少字节。通道和返回值走的不是一条路，前端靠它知道声音有没有收齐
    pub bytes: usize,
    /// 选的是 DeepSeek 的声音、却只能用系统语音的原因；本来就该用系统语音时没有
    pub reason: Option<&'static str>,
}

/// 这段用系统语音读。
fn use_system(reason: Option<&'static str>) -> SpeakResult {
    SpeakResult { engine: Engine::System, bytes: 0, reason }
}

const NOT_DEEPSEEK: &str = "当前服务不是 DeepSeek";
const NO_KEY: &str = "还没填 DeepSeek Key";

#[derive(Debug, Clone, PartialEq, Eq)]
enum SpeechError {
    Status(u16),
    Timeout,
    Network,
    NotAudio,
    Interrupted,
}

impl SpeechError {
    /// 前端会在后面接「，这次用的是系统语音」，所以只说原因、不带句号。
    fn message(&self) -> String {
        match self {
            Self::Status(300..=399) => "DeepSeek 朗读地址返回了重定向，为防止转发密钥已中止".into(),
            Self::Status(400) => "DeepSeek 没接受这段文字".into(),
            Self::Status(401 | 403) => "DeepSeek 的 Key 无效或已过期".into(),
            Self::Status(402) => "DeepSeek 余额不足".into(),
            Self::Status(404 | 405) => "现在填的 Base URL 没有朗读接口".into(),
            Self::Status(429 | 503) => "DeepSeek 的朗读服务正忙".into(),
            Self::Status(code) => format!("DeepSeek 的朗读服务出错了（HTTP {code}）"),
            Self::Timeout => "DeepSeek 的朗读服务没有及时响应".into(),
            Self::Network => "连不上 DeepSeek 的朗读服务".into(),
            Self::NotAudio => "DeepSeek 的朗读服务回的不是能播放的声音".into(),
            Self::Interrupted => "声音传到一半断了".into(),
        }
    }
}

// ───────────────────────── 选哪个声音 ─────────────────────────

/// 没选过是默认的；写了认不得的值，用不花钱、不上网的那个。
fn voice_in(doc: &Value) -> &'static str {
    let Some(saved) = doc.get(SETTINGS_KEY) else {
        return VOICES[0];
    };
    VOICES.iter().find(|voice| Some(**voice) == saved.as_str()).unwrap_or(&SYSTEM)
}

fn validate_voice(voice: &str) -> Result<&'static str, String> {
    VOICES
        .iter()
        .find(|known| **known == voice)
        .copied()
        .ok_or_else(|| format!("没有这个声音：{voice}"))
}

/// 这段该请求哪个地址；`None` = 用系统语音。
fn endpoint(provider: &Provider, voice: &str, lang: &str) -> Option<String> {
    if voice == SYSTEM || provider.id != "deepseek" || !SPOKEN.contains(&lang) {
        return None;
    }
    // Key 只发给用户自己填的那台主机。Base URL 写没写 /v1 都是合法的（官方两种写法都给过）
    let base = provider.base_url.trim().trim_end_matches('/');
    let base = base.strip_suffix("/v1").unwrap_or(base);
    Some(format!("{base}/v1/tools/tts"))
}

/// 能用 DeepSeek 读的话，给出地址和 Key；不能的话说明为什么。
///
/// 没填 Key 就没有这个声音可用，不是出错。要在查「读过的声音」之前问：Key 删掉以后，存着的声音也不再放。
/// 不需要 Key 的配置、本来就用系统语音的，都不去碰钥匙串。
fn access(
    provider: &Provider,
    voice: &str,
    lang: &str,
    read_key: impl FnOnce(&str) -> Result<Option<String>, String>,
) -> Result<Access, String> {
    let Some(url) = endpoint(provider, voice, lang) else {
        let wrong_provider = voice != SYSTEM && provider.id != "deepseek";
        return Ok(Access::System(wrong_provider.then_some(NOT_DEEPSEEK)));
    };
    if !provider.requires_key {
        return Ok(Access::DeepSeek { url, key: None });
    }
    Ok(match read_key(&provider.id)? {
        Some(key) => Access::DeepSeek { url, key: Some(key) },
        None => Access::System(Some(NO_KEY)),
    })
}

#[derive(Debug, PartialEq, Eq)]
enum Access {
    DeepSeek { url: String, key: Option<String> },
    /// 用系统语音；带着为什么用不了选中的声音
    System(Option<&'static str>),
}

/// 计费字符数：汉字算 2，其它算 1。
fn billed(text: &str) -> usize {
    text.chars()
        .map(|ch| if matches!(ch, '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}') { 2 } else { 1 })
        .sum()
}

// ───────────────────────── 停止 ─────────────────────────

/// 已经停掉的最大编号。编号由前端发、只增不减：停的是「这一条以及更早的」，
/// 「停止」先到、朗读命令后到也停得住，紧接着点的下一条不受影响。
static STOPPED_UPTO: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::channel(0).0);

#[tauri::command]
pub fn stop_speech(id: u64) {
    STOPPED_UPTO.send_modify(|upto| *upto = (*upto).max(id));
}

async fn stopped(id: u64) {
    let mut upto = STOPPED_UPTO.subscribe();
    // 发送端是 static，不会消失，wait_for 不会出错
    let _ = upto.wait_for(|upto| *upto >= id).await;
}

// ───────────────────────── 读过的声音 ─────────────────────────

/// 最近读过的声音，只留完整的。
///
/// 放不下时，从**较早的一半里随便挑一段**丢掉，不是每次都丢最早的：按顺序重听时，最早的那段正是马上要用的，
/// 丢了它，下一段又挤掉再下一段，全部重新花钱。只在较早的一半里挑，刚听完的那篇马上重听就不用再花钱。
#[derive(Default)]
struct AudioCache {
    entries: VecDeque<(String, Arc<Vec<u8>>)>,
    bytes: usize,
}

impl AudioCache {
    fn get(&self, key: &str) -> Option<Arc<Vec<u8>>> {
        self.entries.iter().find(|(saved, _)| saved == key).map(|(_, audio)| audio.clone())
    }

    fn put(&mut self, key: String, audio: Vec<u8>, limit: usize) {
        if audio.len() > limit || self.get(&key).is_some() {
            return;
        }
        while self.bytes + audio.len() > limit {
            let older_half = self.entries.len().div_ceil(2) as u64;
            // 标准库里现成的随机数：每个 RandomState 的种子都不一样
            let Some(at) = RandomState::new().hash_one(0).checked_rem(older_half) else { break };
            let Some((_, dropped)) = self.entries.remove(at as usize) else { break };
            self.bytes -= dropped.len();
        }
        self.bytes += audio.len();
        self.entries.push_back((key, Arc::new(audio)));
    }
}

static CACHE: LazyLock<Mutex<AudioCache>> = LazyLock::new(Mutex::default);

fn cache() -> std::sync::MutexGuard<'static, AudioCache> {
    CACHE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ───────────────────────── 请求 ─────────────────────────

/// 回的是不是说好的那种声音。别的内容（网关的登录页、JSON 报错）当成声音放出来是刺耳的噪音。
fn is_expected_audio(content_type: &str) -> bool {
    let mut parts = content_type.split(';').map(str::trim);
    if !parts.next().is_some_and(|kind| kind.eq_ignore_ascii_case("audio/pcm")) {
        return false;
    }
    parts.filter_map(|part| part.split_once('=')).all(|(name, value)| match name.trim() {
        "rate" => value.trim() == SAMPLE_RATE,
        "bits" => value.trim() == "16",
        "channels" => value.trim() == "1",
        _ => true,
    })
}

/// 收完的一段声音。
#[derive(Debug, PartialEq, Eq)]
struct Clip {
    audio: Vec<u8>,
    /// 确认收全了。没收全也看不出来的（HTTP/1 既没写长度、也没分块）不存：存下来，每次重听都是同一段残的
    whole: bool,
}

/// 盯着一条请求多久没收到东西了。请求结束、或者被停掉（整个 future 丢弃）时，安静得太久就记一笔：
/// 连接可能已经死了。不记的话，下一次查词会撞上同一条连接，干等十几秒。
struct Quiet<'a> {
    pool: Option<&'a str>,
    since: Instant,
}

impl Drop for Quiet<'_> {
    fn drop(&mut self) {
        if let Some(base_url) = self.pool.filter(|_| self.since.elapsed() >= QUIET_IS_SUSPECT) {
            openai_compat::mark_pool_suspect(base_url);
        }
    }
}

/// 请求一段声音：每攒够一点就交给 `on_audio`（总是偶数个字节），全部收完返回整段。
/// `pool`：用的是云端共用连接池时，它的 Base URL——连接是死是活要记回去，休眠唤醒后的检查靠它。
async fn fetch(
    client: &reqwest::Client,
    pool: Option<&str>,
    url: &str,
    key: Option<&str>,
    voice: &str,
    text: &str,
    on_audio: &mut (dyn FnMut(&[u8]) + Send),
) -> Result<Clip, SpeechError> {
    let mut quiet = Quiet { pool, since: Instant::now() };
    let deadline = quiet.since + FIRST_AUDIO_TIMEOUT;
    let mut request = client
        .post(url)
        .timeout(TOTAL_TIMEOUT)
        .json(&json!({ "text": text, "voice_id": voice, "format": "pcm" }));
    if let Some(key) = key {
        request = request.bearer_auth(key);
    }
    let response = timeout_at(deadline, request.send())
        .await
        .map_err(|_| SpeechError::Timeout)?
        .map_err(|err| if err.is_timeout() { SpeechError::Timeout } else { SpeechError::Network })?;
    if let Some(base_url) = pool {
        openai_compat::mark_pool_healthy(base_url);
    }
    quiet.since = Instant::now();

    let status = response.status();
    if !status.is_success() {
        return Err(SpeechError::Status(status.as_u16()));
    }
    let content_type = response.headers().get(reqwest::header::CONTENT_TYPE);
    if !content_type.and_then(|value| value.to_str().ok()).is_some_and(is_expected_audio) {
        return Err(SpeechError::NotAudio);
    }

    let http2 = response.version() == reqwest::Version::HTTP_2;
    let framed = [reqwest::header::CONTENT_LENGTH, reqwest::header::TRANSFER_ENCODING]
        .iter()
        .any(|name| response.headers().contains_key(name));

    let mut audio = Vec::new();
    let mut sent = 0;
    let mut body = reqwest::Body::from(response);
    loop {
        let next = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx));
        // 一声都没出之前，和等响应头共用一个时限；出声之后才按「多久没有新数据」算
        let next = if sent == 0 {
            timeout_at(deadline, next).await.map_err(|_| SpeechError::Timeout)?
        } else {
            timeout(IDLE_TIMEOUT, next).await.map_err(|_| SpeechError::Interrupted)?
        };
        // 接口的约定：中途合成失败就直接断开，所以没有正常收尾的一律算断了
        let next = next.transpose().map_err(|_| SpeechError::Interrupted)?;
        quiet.since = Instant::now();
        match next {
            Some(frame) => {
                if let Ok(data) = frame.into_data() {
                    audio.extend_from_slice(&data);
                }
            }
            // HTTP/2 用 NO_ERROR 掐断时，网络库也当成正常结束：再问一次是不是真到了结尾
            None if http2 && !body.is_end_stream() => return Err(SpeechError::Interrupted),
            None => break,
        }
        if audio.len() - sent >= FLUSH_BYTES {
            let end = audio.len() & !1;
            on_audio(&audio[sent..end]);
            sent = end;
        }
    }
    audio.truncate(audio.len() & !1);
    if audio.is_empty() {
        return Err(SpeechError::NotAudio);
    }
    if sent < audio.len() {
        on_audio(&audio[sent..]);
    }
    Ok(Clip { audio, whole: http2 || framed })
}

/// `work` 做完，或者这一条被停掉（返回 `None`；`work` 随之丢弃，请求跟着断开）。
async fn unless_stopped<T>(id: u64, work: impl Future<Output = T>) -> Option<T> {
    tokio::select! {
        biased;
        () = stopped(id) => None,
        done = work => Some(done),
    }
}

// ───────────────────────── 命令 ─────────────────────────

/// 选中的声音：`stella` / `tide` / `system`。
/// 配置读不出来就报错，不猜：猜成默认的，选了系统语音的人会被悄悄换成要花钱、要上网的那个。
/// 界面上只说一句短的：原始报错是半句英文，还带着文件路径，点一次喇叭就冒一次。
#[tauri::command]
pub fn speech_voice(app: AppHandle) -> Result<&'static str, String> {
    match settings::read_value(&app) {
        Ok(doc) => Ok(voice_in(&doc)),
        Err(err) => {
            eprintln!("[sense] 读不出朗读声音的设置：{err}");
            Err("设置文件坏了".into())
        }
    }
}

#[tauri::command]
pub fn set_speech_voice(app: AppHandle, voice: String) -> Result<&'static str, String> {
    let voice = validate_voice(&voice)?;
    settings::update(&app, |map| {
        map.insert(SETTINGS_KEY.into(), json!(voice));
    })?;
    Ok(voice)
}

/// 读一段文字。声音从 `on_audio` 一片片推过去；返回 `System` 时什么都没推，请前端用系统语音读。
/// `misread`：前端看出来 DeepSeek 念不好这段的原因（规则在 `speechText.ts`）。本来就轮不到 DeepSeek 念时不用提它。
#[tauri::command]
pub async fn speak_text(
    app: AppHandle,
    id: u64,
    text: String,
    lang: String,
    misread: Option<String>,
    on_audio: Channel<InvokeResponseBody>,
) -> Result<SpeakResult, String> {
    let voice = speech_voice(app.clone())?;
    let provider = provider_registry::active(&app)?;
    let (url, key) = match access(&provider, voice, &lang, |_| {
        match secrets::key_for_app(&app, &provider) {
            Ok(key) => Ok(key),
            Err(
                secrets::BoundKeyError::Missing
                | secrets::BoundKeyError::DestinationMismatch { .. }
                | secrets::BoundKeyError::UnconfirmedLegacy
                | secrets::BoundKeyError::AccountConflict,
            ) => Ok(None),
            Err(secrets::BoundKeyError::Keychain(err)) => Err(err),
        }
    })? {
        Access::DeepSeek { url, key } => (url, key),
        Access::System(reason) => return Ok(use_system(reason)),
    };
    if let Some(reason) = misread {
        return Err(reason);
    }
    if billed(&text) > MAX_BILLED {
        return Err("这一段太长了".into());
    }

    let mut bytes = 0;
    let mut push = |audio: &[u8]| {
        // 窗口没了就推不过去，没有别的可做
        let _ = on_audio.send(InvokeResponseBody::Raw(audio.to_vec()));
        bytes += audio.len();
    };

    let cache_key = format!("{voice}|{text}");
    let saved = cache().get(&cache_key);
    if let Some(audio) = saved {
        push(&audio);
        return Ok(SpeakResult { engine: Engine::Lifelike, bytes, reason: None });
    }

    let (client, pooled) = openai_compat::client_after_sleep_check(&provider.base_url);
    let pool = pooled.then_some(provider.base_url.as_str());
    let work = fetch(client, pool, &url, key.as_deref(), voice, &text, &mut push);
    match unless_stopped(id, work).await {
        None => {}
        Some(Ok(clip)) if clip.whole => cache().put(cache_key, clip.audio, CACHE_BYTES),
        Some(Ok(_)) => {}
        Some(Err(err)) => {
            // 只记原因，不记读的是什么
            eprintln!("[sense] 朗读失败：{err:?}");
            return Err(err.message());
        }
    }
    Ok(SpeakResult { engine: Engine::Lifelike, bytes, reason: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(id: &str, base_url: &str) -> Provider {
        Provider {
            id: id.into(),
            label: id.into(),
            base_url: base_url.into(),
            model: "m".into(),
            requires_key: true,
        }
    }

    #[test]
    fn deepseek_speaks_only_the_languages_it_knows() {
        let deepseek = provider("deepseek", "https://api.deepseek.com/v1");
        for lang in SPOKEN {
            assert!(crate::lang::lang_by_code(lang).is_some(), "{lang} 不在语言表里，永远用不上");
            assert!(endpoint(&deepseek, "stella", lang).is_some(), "{lang}");
        }
        for lang in ["fr", "de", "es", "ru", "", "EN"] {
            assert_eq!(endpoint(&deepseek, "stella", lang), None, "{lang} 要留给系统语音");
        }
        assert_eq!(endpoint(&deepseek, SYSTEM, "en"), None, "选了系统语音就不请求");
        for other in ["qwen", "openrouter", "ollama"] {
            assert_eq!(endpoint(&provider(other, "https://api.deepseek.com/v1"), "stella", "en"), None, "{other}");
        }
    }

    #[test]
    fn the_key_only_goes_to_the_host_the_user_configured() {
        let url = |base: &str| endpoint(&provider("deepseek", base), "stella", "en").expect("有地址");
        for base in ["https://api.deepseek.com/v1", "https://api.deepseek.com/v1/", "https://api.deepseek.com", " https://api.deepseek.com/ "] {
            assert_eq!(url(base), "https://api.deepseek.com/v1/tools/tts", "{base}");
        }
        assert_eq!(url("https://gateway.example/ds/v1"), "https://gateway.example/ds/v1/tools/tts");
    }

    #[test]
    fn without_a_key_the_system_voice_is_used() {
        const URL: &str = "https://api.deepseek.com/v1/tools/tts";
        let mut deepseek = provider("deepseek", "https://api.deepseek.com/v1");
        assert_eq!(access(&deepseek, "stella", "en", |_| Ok(None)), Ok(Access::System(Some(NO_KEY))), "没填、或刚删掉");
        let with_key = access(&deepseek, "stella", "en", |id| Ok(Some(format!("key of {id}"))));
        assert_eq!(with_key, Ok(Access::DeepSeek { url: URL.into(), key: Some("key of deepseek".into()) }));
        let broken = access(&deepseek, "stella", "en", |_| Err("钥匙串打不开".into()));
        assert_eq!(broken, Err("钥匙串打不开".into()), "读不出来是出错，要说");

        let untouched = |_: &str| -> Result<Option<String>, String> { panic!("不该碰钥匙串") };
        // 本来就该用系统语音的不用解释；选了 Stella 却用不了的要说为什么
        assert_eq!(access(&deepseek, SYSTEM, "en", untouched), Ok(Access::System(None)));
        assert_eq!(access(&deepseek, "stella", "fr", untouched), Ok(Access::System(None)));
        let qwen = provider("qwen", "https://dashscope.aliyuncs.com/compatible-mode/v1");
        assert_eq!(access(&qwen, "stella", "en", untouched), Ok(Access::System(Some(NOT_DEEPSEEK))));
        assert_eq!(access(&qwen, SYSTEM, "en", untouched), Ok(Access::System(None)));
        deepseek.requires_key = false;
        assert_eq!(access(&deepseek, "stella", "en", untouched), Ok(Access::DeepSeek { url: URL.into(), key: None }));

        // 顺序也要守住：先问有没有 Key，再查读过的声音
        let source = include_str!("speech.rs");
        let command = &source[source.find("pub async fn speak_text(").expect("有这个命令")..];
        let (asks, looks) = (command.find("access(&provider"), command.find("cache().get("));
        assert!(asks.is_some() && asks < looks, "Key 删掉以后，存着的声音也不能再放");
    }

    #[test]
    fn only_a_missing_voice_setting_means_the_default() {
        assert_eq!(voice_in(&json!({})), "stella");
        assert_eq!(voice_in(&json!({ "speech_voice": "tide" })), "tide");
        assert_eq!(voice_in(&json!({ "speech_voice": "system" })), "system");
        // 认不得的值不能猜成要花钱的那个
        for odd in [json!("System"), json!("robot"), json!(3), json!(null)] {
            assert_eq!(voice_in(&json!({ "speech_voice": odd })), "system", "{odd}");
        }
        assert_eq!(validate_voice("tide"), Ok("tide"));
        assert!(validate_voice("robot").is_err());
    }

    #[test]
    fn chinese_characters_are_billed_twice() {
        assert_eq!(billed("She replied."), 12);
        assert_eq!(billed("她又回复了。"), 11, "标点算 1");
        assert_eq!(billed(""), 0);
    }

    #[test]
    fn only_the_promised_audio_is_played() {
        assert!(is_expected_audio("audio/pcm; rate=24000; encoding=signed-integer; bits=16; channels=1"));
        assert!(is_expected_audio("audio/pcm"));
        for other in ["text/html", "application/json", "audio/wav", "audio/pcm; rate=48000", "audio/pcm; bits=8", "audio/pcm; channels=2", ""] {
            assert!(!is_expected_audio(other), "{other}");
        }
    }

    #[test]
    fn cache_never_exceeds_its_limit_and_drops_from_the_older_half() {
        let mut cache = AudioCache::default();
        cache.put("a".into(), vec![1; 4], 10);
        cache.put("b".into(), vec![2; 4], 10);
        cache.put("a".into(), vec![9; 4], 10);
        assert_eq!((cache.bytes, cache.entries.len()), (8, 2), "同一段不重复存");
        cache.put("c".into(), vec![3; 4], 10);
        assert!(cache.get("a").is_none(), "一共两段，较早的一半只有它");
        assert_eq!(cache.get("c").as_deref(), Some(&vec![3; 4]));
        assert_eq!(cache.bytes, 8);
        cache.put("big".into(), vec![0; 11], 10);
        assert_eq!(cache.entries.len(), 2, "比上限还大的不存，也不把别的挤掉");
    }

    #[tokio::test]
    async fn stopping_hits_this_and_earlier_requests_only() {
        // 编号取得很大：STOPPED_UPTO 是全局的，别和别的用例撞
        stop_speech(1_000);
        stop_speech(900); // 迟到的旧「停止」不能把记录往回拨
        assert_eq!(unless_stopped(1_000, std::future::pending::<()>()).await, None);
        assert_eq!(unless_stopped(1_001, async { 7 }).await, Some(7));

        let waiting = tokio::spawn(unless_stopped(1_001, std::future::pending::<()>()));
        tokio::task::yield_now().await;
        stop_speech(1_001);
        let ended = tokio::time::timeout(Duration::from_secs(2), waiting).await;
        assert_eq!(ended.expect("停止之后要马上结束").expect("任务没崩"), None);
    }

    /// 只服务一次的本地语音服务：先写响应头，再逐块写声音；`finish` 为 false 时中途断开。
    /// 返回地址和收到的请求全文。
    fn serve(head: &'static str, chunks: Vec<Vec<u8>>, finish: bool) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("绑定端口");
        let port = listener.local_addr().expect("取端口").port();
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().expect("接受连接");
            let mut data = Vec::new();
            let mut buf = [0u8; 4096];
            // 请求体是一个 JSON 对象：读到头和收尾的 } 就算完整（测试里的文字不含 }）
            while !(data.ends_with(b"}") && data.windows(4).any(|window| window == b"\r\n\r\n")) {
                match socket.read(&mut buf) {
                    Ok(read) if read > 0 => data.extend_from_slice(&buf[..read]),
                    _ => break,
                }
            }
            let _ = socket.write_all(format!("HTTP/1.1 {head}\r\nTransfer-Encoding: chunked\r\n\r\n").as_bytes());
            for chunk in chunks {
                let _ = socket.write_all(format!("{:x}\r\n", chunk.len()).as_bytes());
                let _ = socket.write_all(&chunk);
                let _ = socket.write_all(b"\r\n");
                let _ = socket.flush();
                std::thread::sleep(Duration::from_millis(5));
            }
            if finish {
                let _ = socket.write_all(b"0\r\n\r\n");
            }
            String::from_utf8_lossy(&data).into_owned()
        });
        (format!("http://127.0.0.1:{port}/v1/tools/tts"), server)
    }

    const PCM: &str = "200 OK\r\nContent-Type: audio/pcm; rate=24000; encoding=signed-integer; bits=16; channels=1";

    async fn fetch_from(url: &str) -> (Result<Clip, SpeechError>, Vec<Vec<u8>>) {
        fetch_with(reqwest::Client::builder().no_proxy(), None, url).await
    }

    async fn fetch_with(client: reqwest::ClientBuilder, pool: Option<&str>, url: &str) -> (Result<Clip, SpeechError>, Vec<Vec<u8>>) {
        let client = client.build().expect("构建客户端");
        let mut pushed = Vec::new();
        let mut keep = |audio: &[u8]| pushed.push(audio.to_vec());
        let result = fetch(&client, pool, url, Some("k-test"), "tide", "Hello.", &mut keep).await;
        (result, pushed)
    }

    #[tokio::test]
    async fn audio_is_streamed_in_whole_samples() {
        // 每块都是奇数个字节：推给前端的必须总是整个采样，否则后面全错位成噪音
        let audio: Vec<u8> = (0..30_003u32).map(|n| (n % 251) as u8).collect();
        let (url, server) = serve(PCM, audio.chunks(1_001).map(<[u8]>::to_vec).collect(), true);
        let (result, pushed) = fetch_from(&url).await;

        let clip = result.expect("正常收完");
        assert!(clip.whole, "分块发的，收没收全看得出来");
        assert_eq!(clip.audio, audio[..30_002], "末尾落单的一个字节不要");
        assert_eq!(pushed.concat(), clip.audio, "推出去的拼起来就是整段");
        assert!(pushed.iter().all(|part| part.len() % 2 == 0));
        assert!(pushed.len() >= 3, "边收边推，不是攒到最后：{}", pushed.len());

        let request = server.join().expect("服务端没崩");
        assert!(request.starts_with("POST /v1/tools/tts "), "{request}");
        assert!(request.to_ascii_lowercase().contains("authorization: bearer k-test"), "{request}");
        let body: Value = serde_json::from_str(request.split("\r\n\r\n").nth(1).expect("有请求体")).expect("是 JSON");
        assert_eq!(body, json!({ "text": "Hello.", "voice_id": "tide", "format": "pcm" }));
    }

    #[tokio::test]
    async fn a_cut_off_reply_is_a_failure() {
        let (url, _server) = serve(PCM, vec![vec![0; 20_000]], false);
        let (result, pushed) = fetch_from(&url).await;
        assert_eq!(result, Err(SpeechError::Interrupted));
        assert_eq!(pushed.concat().len(), 20_000, "断之前收到的已经推出去了");
    }

    #[tokio::test]
    async fn anything_that_is_not_audio_is_refused() {
        let (url, _server) = serve("200 OK\r\nContent-Type: text/html", vec![b"<html>login</html>".to_vec()], true);
        let (result, pushed) = fetch_from(&url).await;
        assert_eq!((result, pushed.len()), (Err(SpeechError::NotAudio), 0));

        let (url, _server) = serve(PCM, vec![], true);
        assert_eq!(fetch_from(&url).await.0, Err(SpeechError::NotAudio), "空的也不算读过了");
    }

    #[tokio::test]
    async fn refusals_say_why() {
        for (head, reason) in [
            ("401 Unauthorized", "Key"),
            ("402 Payment Required", "余额"),
            ("404 Not Found", "Base URL"),
            ("503 Service Unavailable", "正忙"),
            ("500 Internal Server Error", "500"),
        ] {
            let (url, _server) = serve(head, vec![b"{}".to_vec()], true);
            let message = fetch_from(&url).await.0.expect_err("要报错").message();
            assert!(message.contains(reason), "{head} → {message}");
        }
        // 没有服务在听
        let (result, _) = fetch_from("http://127.0.0.1:9/v1/tools/tts").await;
        assert_eq!(result, Err(SpeechError::Network));
    }

    /// 照给定的字节原样回一次；`hold` 之后才断开。
    fn serve_raw(reply: Vec<u8>, hold: Duration) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("绑定端口");
        let port = listener.local_addr().expect("取端口").port();
        std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().expect("接受连接");
            // 等请求发完再回：读到一小会儿没有新数据为止
            let _ = socket.set_read_timeout(Some(Duration::from_millis(150)));
            let mut buf = [0u8; 4096];
            while matches!(socket.read(&mut buf), Ok(read) if read > 0) {}
            let _ = socket.write_all(&reply);
            let _ = socket.flush();
            std::thread::sleep(hold);
        });
        format!("http://127.0.0.1:{port}/v1/tools/tts")
    }

    /// 一帧 HTTP/2。
    fn frame(kind: u8, flags: u8, stream: u32, payload: &[u8]) -> Vec<u8> {
        let mut out = (payload.len() as u32).to_be_bytes()[1..].to_vec();
        out.extend([kind, flags]);
        out.extend(stream.to_be_bytes());
        out.extend(payload);
        out
    }

    /// 200 + `content-type: audio/pcm` + 20,000 字节声音，再加上 `ending`。
    fn http2_reply(ending: Vec<u8>) -> Vec<u8> {
        let mut head = vec![0x88, 0x0f, 0x10, 9]; // :status 200；content-type（静态表第 31 项）
        head.extend(b"audio/pcm");
        let mut reply = [frame(4, 0, 0, &[]), frame(4, 1, 0, &[]), frame(1, 4, 1, &head)].concat();
        reply.extend(frame(0, 0, 1, &[1; 10_000]));
        reply.extend(frame(0, 0, 1, &[1; 10_000]));
        reply.extend(ending);
        reply
    }

    #[tokio::test]
    async fn an_http2_reply_cut_off_politely_is_still_a_failure() {
        let http2 = || reqwest::Client::builder().no_proxy().http2_prior_knowledge();
        let hold = Duration::from_millis(500);

        // 正常收尾：最后一帧带 END_STREAM
        let url = serve_raw(http2_reply(frame(0, 1, 1, &[])), hold);
        let clip = fetch_with(http2(), None, &url).await.0.expect("收完了");
        assert_eq!((clip.audio.len(), clip.whole), (20_000, true));

        // RST_STREAM(NO_ERROR)：网络库不报错，以前会当成收完、还存下来
        let url = serve_raw(http2_reply(frame(3, 0, 1, &[0; 4])), hold);
        assert_eq!(fetch_with(http2(), None, &url).await.0, Err(SpeechError::Interrupted));
    }

    #[tokio::test]
    async fn a_reply_that_cannot_prove_it_is_whole_is_not_kept() {
        let mut reply = b"HTTP/1.1 200 OK\r\nContent-Type: audio/pcm\r\nConnection: close\r\n\r\n".to_vec();
        reply.extend([1; 20_000]);
        let clip = fetch_from(&serve_raw(reply, Duration::ZERO)).await.0.expect("照样放出来");
        assert_eq!((clip.audio.len(), clip.whole), (20_000, false));
    }

    #[tokio::test]
    async fn silence_after_the_headers_counts_towards_the_same_limit() {
        // 响应头马上就到，然后一声不出
        let mut reply = format!("HTTP/1.1 {PCM}\r\nTransfer-Encoding: chunked\r\n\r\n").into_bytes();
        reply.extend(b"4\r\n\0\0\0\0\r\n"); // 只来了两个采样，还不够推一次
        let started = Instant::now();
        let (result, pushed) = fetch_from(&serve_raw(reply, Duration::from_secs(3))).await;
        assert_eq!((result, pushed.len()), (Err(SpeechError::Timeout), 0), "没出过声，就不能说「传到一半断了」");
        assert!(started.elapsed() <= FIRST_AUDIO_TIMEOUT * 2, "{:?}", started.elapsed());
    }

    /// 出过声、然后一直没有新数据的请求。
    async fn fetch_silent(pool: &str) -> Result<Clip, SpeechError> {
        let mut reply = format!("HTTP/1.1 {PCM}\r\nTransfer-Encoding: chunked\r\n\r\n2710\r\n").into_bytes();
        reply.extend([0; 10_000]);
        reply.extend(b"\r\n");
        fetch_with(reqwest::Client::builder().no_proxy(), Some(pool), &serve_raw(reply, Duration::from_secs(3))).await.0
    }

    #[tokio::test]
    async fn speech_reports_whether_the_shared_connection_is_alive() {
        // 不记的话，朗读续着的那条连接休眠后死了也没人知道，下一次查词会撞上去干等
        const BASE: &str = "https://speech-pool.test/v1";
        let uses_pool = || openai_compat::client_after_sleep_check(BASE).1;
        let plain = || reqwest::Client::builder().no_proxy();
        assert!(uses_pool());

        let mut silent = format!("HTTP/1.1 {PCM}\r\nTransfer-Encoding: chunked\r\n\r\n").into_bytes();
        silent.extend(b"4\r\n\0\0\0\0\r\n");
        let url = serve_raw(silent, Duration::from_secs(3));
        assert_eq!(fetch_with(plain(), Some(BASE), &url).await.0, Err(SpeechError::Timeout));
        assert!(!uses_pool(), "没声音超时了：下一次要新建连接");

        let (url, _server) = serve(PCM, vec![vec![0; 100]], true);
        fetch_with(plain(), Some(BASE), &url).await.0.expect("收完了");
        assert!(uses_pool(), "有回应就是活的，记回来");

        // 用户按了「停止」：请求丢掉时安静了多久，决定下一次还用不用这条连接
        let stop_after = |millis| timeout(Duration::from_millis(millis), fetch_silent(BASE));
        assert!(stop_after(200).await.is_err());
        assert!(uses_pool(), "刚点就停，说明不了什么");
        let (url, _server) = serve(PCM, vec![vec![0; 2_000]; 300], true); // 一直有数据来，至少 1.5 秒
        assert!(timeout(Duration::from_millis(1_000), fetch_with(plain(), Some(BASE), &url)).await.is_err());
        assert!(uses_pool(), "数据一直在来的时候停掉，连接是好的");
        assert!(stop_after(1_100).await.is_err());
        assert!(!uses_pool(), "已经出过声、然后一直没有新数据，这时停掉：下一次要新建连接");
        openai_compat::mark_pool_healthy(BASE);
        assert!(!openai_compat::client_after_sleep_check("http://127.0.0.1:1/v1").1, "本机的不归这张表管");
    }

    /// 按顺序读一篇：存着的不花钱，没存的要请求。返回请求了几段。一段 500 计费字符，约 2.4 MB。
    fn read_through(cache: &mut AudioCache, name: &str, pieces: usize) -> usize {
        let missing = |n: &usize| {
            let key = format!("{name}{n}");
            let miss = cache.get(&key).is_none();
            if miss {
                cache.put(key, vec![0; 2_400_000], CACHE_BYTES);
            }
            miss
        };
        (0..pieces).filter(missing).count()
    }

    #[test]
    fn replaying_costs_nothing_when_it_fits_and_little_when_it_does_not() {
        // 中文约一万字 = 40 段
        let mut cache = AudioCache::default();
        assert_eq!(read_through(&mut cache, "长文", 40), 40);
        assert_eq!(read_through(&mut cache, "长文", 40), 0, "放得下：按顺序重听，一段都不该再花钱");

        // 放满了别的，再读一篇 5000 字的，马上重听
        assert_eq!(read_through(&mut cache, "新的", 20), 20);
        assert_eq!(read_through(&mut cache, "新的", 20), 0, "刚读完的不在较早的一半里，不会被自己挤掉");

        // 两篇各 6000 字，读完第二篇再回头听第一篇。丢最早的话，24 段全要重来
        let again: Vec<usize> = (0..20)
            .map(|_| {
                let mut cache = AudioCache::default();
                read_through(&mut cache, "甲", 24);
                read_through(&mut cache, "乙", 24);
                read_through(&mut cache, "甲", 24)
            })
            .collect();
        assert!(again.iter().sum::<usize>() < 20 * 14, "平均应该在 8 段左右：{again:?}");
    }
}
