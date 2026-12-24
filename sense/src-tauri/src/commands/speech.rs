//! 朗读：把一段文字交给 DeepSeek 的语音接口，边合成边把声音推给前端播放。
//!
//! 只有当前服务是 DeepSeek、填了 Key、而且它会念这种语言时才走这里；其余情况回 [`Engine::System`]，
//! 由前端改用系统自带的语音。Key 只在 Rust 里用，前端拿到的只有声音。
//!
//! 接口：`POST {主机}/v1/tools/tts`，见 <https://api-docs.deepseek.com/guides/tts>。按字数计费
//! （2026-12-24：每 10,000 字符 0.45 美元，限时五折；一个汉字算 2 个字符），所以读过的声音留在内存里，再点不重复花钱。

use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use serde::Serialize;
use serde_json::{json, Value};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::AppHandle;
use tokio::sync::watch;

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
/// 实测 0.7–1 秒开始出声。等不到就让用户先听系统语音，别对着没声音的按钮发呆。
const HEADERS_TIMEOUT: Duration = Duration::from_secs(8);
/// 已经开始出声后，多久没有新数据算断了。
const IDLE_TIMEOUT: Duration = Duration::from_secs(10);
/// 整条请求的上限。
const TOTAL_TIMEOUT: Duration = Duration::from_secs(90);

/// 16 位单声道、每秒 24000 个采样（接口固定这样回，前端按它播放）。
const SAMPLE_RATE: &str = "24000";
/// 攒够 0.2 秒再推一次：接口一片最小只有几十字节，逐片推太碎。必须是偶数（一个采样两个字节）。
const FLUSH_BYTES: usize = 9_600;
/// 内存里最多留多少声音：约 7 分钟。
const CACHE_BYTES: usize = 20 * 1024 * 1024;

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
}

const USE_SYSTEM: SpeakResult = SpeakResult { engine: Engine::System, bytes: 0 };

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

fn voice_in(doc: &Value) -> &'static str {
    let saved = doc.get(SETTINGS_KEY).and_then(Value::as_str);
    VOICES.iter().find(|voice| Some(**voice) == saved).unwrap_or(&VOICES[0])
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

/// 能用 DeepSeek 读的话，给出地址和 Key；`None` = 用系统语音。
///
/// 没填 Key 就没有这个声音可用，不是出错。要在查「读过的声音」之前问：Key 删掉以后，存着的声音也不再放。
/// 不需要 Key 的配置、本来就用系统语音的，都不去碰钥匙串。
fn access(
    provider: &Provider,
    voice: &str,
    lang: &str,
    read_key: impl FnOnce(&str) -> Result<Option<String>, String>,
) -> Result<Option<(String, Option<String>)>, String> {
    let Some(url) = endpoint(provider, voice, lang) else {
        return Ok(None);
    };
    if !provider.requires_key {
        return Ok(Some((url, None)));
    }
    Ok(read_key(&provider.id)?.map(|key| (url, Some(key))))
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

/// 最近读过的声音，先进先出，只留完整的。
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
        self.bytes += audio.len();
        self.entries.push_back((key, Arc::new(audio)));
        while self.bytes > limit {
            let Some((_, oldest)) = self.entries.pop_front() else { break };
            self.bytes -= oldest.len();
        }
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

/// 请求一段声音：每攒够一点就交给 `on_audio`（总是偶数个字节），全部收完返回整段。
async fn fetch(
    client: &reqwest::Client,
    url: &str,
    key: Option<&str>,
    voice: &str,
    text: &str,
    on_audio: &mut (dyn FnMut(&[u8]) + Send),
) -> Result<Vec<u8>, SpeechError> {
    let mut request = client
        .post(url)
        .timeout(TOTAL_TIMEOUT)
        .json(&json!({ "text": text, "voice_id": voice, "format": "pcm" }));
    if let Some(key) = key {
        request = request.bearer_auth(key);
    }
    let response = tokio::time::timeout(HEADERS_TIMEOUT, request.send())
        .await
        .map_err(|_| SpeechError::Timeout)?
        .map_err(|err| if err.is_timeout() { SpeechError::Timeout } else { SpeechError::Network })?;

    let status = response.status();
    if !status.is_success() {
        return Err(SpeechError::Status(status.as_u16()));
    }
    let content_type = response.headers().get(reqwest::header::CONTENT_TYPE);
    if !content_type.and_then(|value| value.to_str().ok()).is_some_and(is_expected_audio) {
        return Err(SpeechError::NotAudio);
    }

    let mut audio = Vec::new();
    let mut sent = 0;
    let mut stream = response.bytes_stream();
    loop {
        let next = tokio::time::timeout(IDLE_TIMEOUT, stream.next()).await;
        match next.map_err(|_| SpeechError::Interrupted)? {
            // 接口的约定：中途合成失败就直接断开，所以没有正常收尾的一律算断了
            Some(chunk) => audio.extend_from_slice(&chunk.map_err(|_| SpeechError::Interrupted)?),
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
    Ok(audio)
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

/// 选中的声音：`stella` / `tide` / `system`。配置读不出来就用默认的。
#[tauri::command]
pub fn speech_voice(app: AppHandle) -> &'static str {
    settings::read_value(&app).map_or(VOICES[0], |doc| voice_in(&doc))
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
#[tauri::command]
pub async fn speak_text(
    app: AppHandle,
    id: u64,
    text: String,
    lang: String,
    on_audio: Channel<InvokeResponseBody>,
) -> Result<SpeakResult, String> {
    let voice = speech_voice(app.clone());
    let provider = provider_registry::active(&app)?;
    let Some((url, key)) = access(&provider, voice, &lang, secrets::get_key)? else {
        return Ok(USE_SYSTEM);
    };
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
        return Ok(SpeakResult { engine: Engine::Lifelike, bytes });
    }

    let client = openai_compat::client_after_sleep_check(&provider.base_url);
    let work = fetch(client, &url, key.as_deref(), voice, &text, &mut push);
    match unless_stopped(id, work).await {
        None => {}
        Some(Ok(audio)) => cache().put(cache_key, audio, CACHE_BYTES),
        Some(Err(err)) => {
            // 只记原因，不记读的是什么
            eprintln!("[sense] 朗读失败：{err:?}");
            return Err(err.message());
        }
    }
    Ok(SpeakResult { engine: Engine::Lifelike, bytes })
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
        assert_eq!(access(&deepseek, "stella", "en", |_| Ok(None)), Ok(None), "没填、或刚删掉");
        let with_key = access(&deepseek, "stella", "en", |id| Ok(Some(format!("key of {id}"))));
        assert_eq!(with_key, Ok(Some((URL.into(), Some("key of deepseek".into())))));
        let broken = access(&deepseek, "stella", "en", |_| Err("钥匙串打不开".into()));
        assert_eq!(broken, Err("钥匙串打不开".into()), "读不出来是出错，要说");

        let untouched = |_: &str| -> Result<Option<String>, String> { panic!("不该碰钥匙串") };
        assert_eq!(access(&deepseek, SYSTEM, "en", untouched), Ok(None));
        assert_eq!(access(&deepseek, "stella", "fr", untouched), Ok(None));
        deepseek.requires_key = false;
        assert_eq!(access(&deepseek, "stella", "en", untouched), Ok(Some((URL.into(), None))));

        // 顺序也要守住：先问有没有 Key，再查读过的声音
        let source = include_str!("speech.rs");
        let command = &source[source.find("pub async fn speak_text(").expect("有这个命令")..];
        let (asks, looks) = (command.find("access(&provider"), command.find("cache().get("));
        assert!(asks.is_some() && asks < looks, "Key 删掉以后，存着的声音也不能再放");
    }

    #[test]
    fn voice_setting_falls_back_to_the_default() {
        assert_eq!(voice_in(&json!({})), "stella");
        assert_eq!(voice_in(&json!({ "speech_voice": "tide" })), "tide");
        assert_eq!(voice_in(&json!({ "speech_voice": "system" })), "system");
        assert_eq!(voice_in(&json!({ "speech_voice": "robot" })), "stella");
        assert_eq!(voice_in(&json!({ "speech_voice": 3 })), "stella");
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
    fn cache_drops_the_oldest_and_never_exceeds_its_limit() {
        let mut cache = AudioCache::default();
        cache.put("a".into(), vec![1; 4], 10);
        cache.put("b".into(), vec![2; 4], 10);
        cache.put("a".into(), vec![9; 4], 10);
        assert_eq!((cache.bytes, cache.entries.len()), (8, 2), "同一段不重复存");
        cache.put("c".into(), vec![3; 4], 10);
        assert!(cache.get("a").is_none(), "最早的先走");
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

    async fn fetch_from(url: &str) -> (Result<Vec<u8>, SpeechError>, Vec<Vec<u8>>) {
        let client = reqwest::Client::builder().no_proxy().build().expect("构建客户端");
        let mut pushed = Vec::new();
        let result = fetch(&client, url, Some("k-test"), "tide", "Hello.", &mut |audio: &[u8]| pushed.push(audio.to_vec())).await;
        (result, pushed)
    }

    #[tokio::test]
    async fn audio_is_streamed_in_whole_samples() {
        // 每块都是奇数个字节：推给前端的必须总是整个采样，否则后面全错位成噪音
        let audio: Vec<u8> = (0..30_003u32).map(|n| (n % 251) as u8).collect();
        let (url, server) = serve(PCM, audio.chunks(1_001).map(<[u8]>::to_vec).collect(), true);
        let (result, pushed) = fetch_from(&url).await;

        let whole = result.expect("正常收完");
        assert_eq!(whole, audio[..30_002], "末尾落单的一个字节不要");
        assert_eq!(pushed.concat(), whole, "推出去的拼起来就是整段");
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
}
