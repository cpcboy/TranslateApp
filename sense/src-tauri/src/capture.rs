//! 截屏翻译：冻结选区 → 离线 OCR → 流式翻译 → 原位覆盖。
//!
//! 分工：
//! - 选区与 OCR 都交给自带 sidecar `tools/ocr.swift`（`--capture`）：
//!   热键按下即整屏冻结快照，选完松手先吐 `selected`（立刻开覆盖层并解除热键锁），紧接着并发 Vision OCR 吐 `ocr`
//! - 翻译走和查词同一个 provider / Key，边流式返回边按已闭合条目逐块原位上屏
//! - 不新增任何服务端

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State, WebviewUrl, WebviewWindowBuilder};

// CoreGraphics 的两个 TCC 接口：
// - Preflight 只查询，不弹框；返回当前进程有没有屏幕录制权限
// - Request 会弹一次系统授权框
//
// 用它们比「截一张图看是不是黑的」可靠得多。
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

/// 当前进程有没有屏幕录制权限。
pub fn has_screen_permission() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

/// 请求权限：会弹系统框，并返回**当前**是否已经拿到（刚点允许时通常还是 false）。
pub fn request_screen_permission() -> bool {
    unsafe { CGRequestScreenCaptureAccess() }
}

use crate::commands::language::load_pref;
use crate::lang::{self, Lang};
use crate::providers::openai_compat;
use crate::providers as provider_registry;
use crate::secrets;
use crate::settings;

// 中文折行段落的判定（纯函数，不碰 OCR / 窗口）：一句话被折成多行时合回一块再翻译
mod zh_wrap;
// 英文硬折行段落的判定（同上）：PDF 论文、等宽字体的 README、网页里的多行段落按行折断时合回一块再翻译
mod en_wrap;
// 与模型之间的协议（纯函数 + `translate_all_streaming`）：分块、带编号的消息、流式预览、按编号对齐、重试、对齐粗检
mod protocol;

/// 结果窗口的 label。
pub const OVERLAY_WINDOW: &str = "overlay";

/// 覆盖层带失败提示时的最小尺寸（逻辑像素）：12.5px 的提示两三行刚好放下。
#[cfg(test)]
const ALERT_MIN_WIDTH: f64 = 300.0;
#[cfg(test)]
const ALERT_MIN_HEIGHT: f64 = 84.0;
/// 覆盖层在 `Ocr` / `Translating` 阶段承载状态胶囊（「识别中… · Esc 取消」「翻译中… · Esc 取消」）的最小尺寸。
#[cfg(test)]
const STATUS_MIN_WIDTH: f64 = 164.0;
#[cfg(test)]
const STATUS_MIN_HEIGHT: f64 = 40.0;
/// 截屏后悬浮工具条（语种选择 / 原文结果切换 / 标注 / 保存 / 关闭）所需最小宽度与外边距预留。
/// 四字语种（如「译为 繁体中文 ▾」）+「保存中…」单行实测约 601px，取 640px 留足两侧呼吸边距；
/// 纵向预留 96pt（窄屏双行预留 128pt）确保贴近屏幕底部框选矮截图并展开二级颜色/粗细属性条时绝不被窗口底边裁切。
const TOOLBAR_MIN_WIDTH: f64 = 640.0;
const TOOLBAR_RESERVE: f64 = 96.0;
const TOOLBAR_EXTRA_SMALL: f64 = 268.0;
const TOOLBAR_EXTRA_NORMAL: f64 = 104.0;
/// 工具条下拉弹层（「存为图片 ▾」3 项 /「译为 … ▾」多语种网格）舒适展开所需的最小净空；
/// 当 Dock 正上方矮选区下方空间虽够放工具条（`>= TOOLBAR_RESERVE`）但不足以向下展开弹层时，
/// 向上借用桌面透明区使 `image_y + image_h >= POPOVER_ABOVE_TARGET`，让弹层自动上翻且保持原图桌面坐标零偏移、借用区鼠标穿透。
const POPOVER_COMFORT_SPACE: f64 = 196.0;
const POPOVER_ABOVE_TARGET: f64 = 202.0;

/// 选区阶段最久等这么久（sidecar 内部在 115 秒会自动取消，这里留 5 秒余量兜底）。
const SELECT_TIMEOUT: Duration = Duration::from_secs(120);
/// 原生保存面板最久等待用户操作的时间。
const SAVE_TIMEOUT: Duration = Duration::from_secs(180);

/// OCR 出来的一行（图片像素坐标，原点左上）。
///
/// `words` / `bg` / `fg` / `ink` / `room` 是辅助程序后加的，全部可缺省：
/// 缺了（旧版辅助程序、像素分析失败）就退回「只有文字和位置」的旧做法。
#[derive(Debug, Clone, Default, Deserialize)]
struct OcrLine {
    text: String,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    /// 逐词框。行首的图标被读成的单个字符自己成一个词，反推字号时靠它把图标的宽度排除掉
    #[serde(default)]
    words: Vec<OcrWord>,
    /// 这一行底下的底色与文字颜色（sRGB，三个 0–255）
    #[serde(default)]
    bg: Option<Vec<f64>>,
    #[serde(default)]
    fg: Option<Vec<f64>>,
    /// 原文笔画的紧包围盒（含越出 Vision 框的部分）
    #[serde(default)]
    ink: Option<OcrInk>,
    /// 笔画右边到下一个非底色像素的空白宽度
    #[serde(default)]
    room: Option<f64>,
    /// 笔画左边的空白宽度：从右往左的文字（阿拉伯文、希伯来文）的译文往这边延伸
    #[serde(default)]
    room_left: Option<f64>,
    /// 允许遮盖的范围：笔画外扩一点，每一侧只扩到下一个非底色像素为止（不会盖到隔壁的色块、分隔线上）
    #[serde(default)]
    cover: Option<OcrInk>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct OcrWord {
    t: String,
    #[serde(default)]
    w: f64,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
struct OcrInk {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

/// 矩形（逻辑像素，相对选区左上）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    fn union(self, other: Rect) -> Rect {
        let left = self.x.min(other.x);
        let top = self.y.min(other.y);
        let right = (self.x + self.w).max(other.x + other.w);
        let bottom = (self.y + self.h).max(other.y + other.h);
        Rect { x: left, y: top, w: right - left, h: bottom - top }
    }
}

/// 原文里的一个词：只要宽度，前端用 `measureText` 量出「这个词在多大的字号下有这么宽」来反推原文字号。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Word {
    pub t: String,
    /// 逻辑像素
    pub w: f64,
}

/// 合并成段之后、经翻译的块（逻辑像素坐标，相对选区左上）。
#[derive(Debug, Clone, Default, Serialize)]
pub struct Block {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// 这一块里**单行**的高度。合并了多行时 h 会是两倍三倍，
    /// 字号必须按 line_h 算，否则一段会突然变成巨字。
    pub line_h: f64,
    /// 没有译文时为 false，前端只画原文
    pub translated: bool,
    /// 译成功了，但译文和原文一样（命令、版本号、专有名词原样保留）：覆盖层不画这一块，留着原来的像素
    pub unchanged: bool,
    /// 合并了几行 OCR 文字（≥ 1）
    pub lines: u32,
    /// 原文底下的底色 / 文字颜色，`#rrggbb`。读不出来是 None，覆盖层退回固定的深色样式
    pub bg: Option<String>,
    pub fg: Option<String>,
    /// 原文笔画的紧包围盒：译文从它的左边起笔，竖直方向按它的中心对齐
    pub ink: Option<Rect>,
    /// 允许遮盖的范围：覆盖层只往这个范围里填底色。没有它就退回「笔画包围盒外扩一圈」
    pub cover: Option<Rect>,
    /// 笔画右边的空白宽度；None = 没量到（0 是「量到了，紧贴着别的东西」）。
    /// 译文比原文长时可以往这片空白里延伸，不必缩小字号
    pub room: Option<f64>,
    /// 笔画左边的空白宽度，含义同 `room`，方向相反；没量到是 None
    pub room_left: Option<f64>,
    /// 原文是从右往左的文字（阿拉伯文、希伯来文）：译文要顶着笔画的右边起笔、往左边的空白里延伸
    pub rtl: bool,
    /// 目标语言是从右往左的（阿拉伯语、希伯来语）：译文每一行按从右往左排版。
    /// 由目标语言定，不让浏览器按首个强字符去猜——阿拉伯文译文以 `Wi-Fi`、`iCloud` 这样的品牌名开头很常见，猜成从左往右，括号、句点就跑到错的一边。
    /// 没译成（画的是识别出的原文）时覆盖层不看它，看 `rtl`
    pub target_rtl: bool,
    /// 原文的逐词宽度，前端靠它反推原文的字号
    pub words: Vec<Word>,
}

impl Block {
    /// 整块平移（覆盖层窗口为了不伸出屏幕往回挪时，块要同步补偿，仍对准原文）。
    #[cfg(test)]
    fn shift(&mut self, dx: f64, dy: f64) {
        self.x += dx;
        self.y += dy;
        for rect in [self.ink.as_mut(), self.cover.as_mut()].into_iter().flatten() {
            rect.x += dx;
            rect.y += dy;
        }
    }
}

/// 把目标语言的书写方向记到每一块上（译文要按这个方向排版，见 `Block::target_rtl`）。
fn set_target_direction(blocks: &mut [Block], target: &Lang) {
    let rtl = lang::is_rtl(target.code);
    for block in blocks {
        block.target_rtl = rtl;
    }
}

/// 辅助程序给的三个通道值 → `#rrggbb`。长度不对、有非有限数就当没有。
fn rgb_hex(color: Option<&Vec<f64>>) -> Option<String> {
    let channels = color?;
    if channels.len() != 3 || channels.iter().any(|value| !value.is_finite()) {
        return None;
    }
    let byte = |value: f64| value.round().clamp(0.0, 255.0) as u8;
    Some(format!("#{:02x}{:02x}{:02x}", byte(channels[0]), byte(channels[1]), byte(channels[2])))
}

/// 辅助程序给的三个通道值 → 三个数。长度不对、有非有限数就当没有（和 `rgb_hex` 同一个口径，只是不转成字符串）。
fn rgb_triple(color: Option<&Vec<f64>>) -> Option<[f64; 3]> {
    let channels = color?;
    if channels.len() != 3 || channels.iter().any(|value| !value.is_finite()) {
        return None;
    }
    Some([channels[0], channels[1], channels[2]])
}

/// 辅助程序给的矩形（图片像素）→ 逻辑像素。有非有限数、宽或高不大于 0 就当没有。
fn scaled_rect(rect: Option<OcrInk>, scale: f64) -> Option<Rect> {
    let rect = rect?;
    if ![rect.x, rect.y, rect.w, rect.h].iter().all(|value| value.is_finite()) || rect.w <= 0.0 || rect.h <= 0.0 {
        return None;
    }
    Some(Rect { x: rect.x / scale, y: rect.y / scale, w: rect.w / scale, h: rect.h / scale })
}

/// 两个可能缺失的矩形取并集：**任何一个缺了结果就缺**。
/// 合并多行时用：只剩部分行的框比没有更糟——前端会按它定位，错一行、漏盖另一行。
fn union_all(a: Option<Rect>, b: Option<Rect>) -> Option<Rect> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.union(b)),
        _ => None,
    }
}

/// 两个可能没量到的数取较小的：没量到的不参与（0 是量到了的值，会被保留）。
fn min_known(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// 截屏流程当前处于哪一阶段，供覆盖层显示「识别中… / 翻译中…」并决定失焦行为与未译块样式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureStage {
    Ocr,
    Translating,
    #[default]
    Done,
}

/// 覆盖层与这一批 `blocks` 坐标系严格对齐的目标逻辑尺寸。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OverlayBounds {
    pub w: f64,
    pub h: f64,
}

/// 冻结原图在覆盖层窗口内部的逻辑矩形（`blocks` 与标注 SVG/Canvas 皆以它为原点）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ImageRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct OverlayFrame {
    win_x: f64,
    win_y: f64,
    win_w: f64,
    win_h: f64,
    shift_x: f64,
    shift_y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct CaptureWindowFrame {
    win: OverlayFrame,
    image: ImageRect,
}

/// 覆盖层前端真实占据交互面积的窗口内局部矩形（CSS 逻辑像素）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct HitRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone)]
struct CaptureSnapshot {
    blocks: Vec<Block>,
    /// 选中区域合并后的原始 OCR 块（选区局部坐标、未替换译文），供工具条切换语言重译。
    raw_blocks: Vec<Block>,
    /// 翻译这一步失败的原因。覆盖层必须把它说出来：只画原文，用户会以为「翻译过了」
    error: Option<String>,
    /// 提示：翻译成功了，但有话要告诉用户（比如译文没能对准原文的位置）
    notice: Option<String>,
    stage: CaptureStage,
    bounds: Option<OverlayBounds>,
    image_rect: Option<ImageRect>,
    original_png: Option<Arc<Vec<u8>>>,
    scale: f64,
    target_lang: Option<String>,
    revision: u64,
    mixed: bool,
    hit_rects: Vec<HitRect>,
    hit_rects_from_dom: bool,
    pointer_lock: bool,
    win_origin: Option<(f64, f64)>,
}

impl Default for CaptureSnapshot {
    fn default() -> Self {
        Self {
            blocks: Vec::new(),
            raw_blocks: Vec::new(),
            error: None,
            notice: None,
            stage: CaptureStage::default(),
            bounds: None,
            image_rect: None,
            original_png: None,
            scale: 1.0,
            target_lang: None,
            revision: 0,
            mixed: false,
            hit_rects: Vec::new(),
            hit_rects_from_dom: false,
            pointer_lock: false,
            win_origin: None,
        }
    }
}

#[derive(Default)]
pub struct CaptureState {
    snapshot: Mutex<CaptureSnapshot>,
    /// 选框正开着。这段时间再按快捷键不能开第二个 sidecar；选完之后的 OCR / 翻译不挡快捷键
    selecting: AtomicBool,
    /// 第几次截屏。后来者胜：新的一次开始后，还在识别 / 翻译的旧一次做完也不再更新或弹窗，
    /// 否则旧译文会盖在新的上面、旧覆盖层的失焦事件也会误关新窗
    generation: Arc<AtomicU64>,
    /// 同一代截屏里重译的序号：在工具条连续切换语言时取消在途旧请求并丢弃过期事件
    translate_seq: Arc<AtomicU64>,
    /// 透明区鼠标穿透轮询任务序号：每次重开覆盖层递增，旧任务自动退出
    watcher_seq: Arc<AtomicU64>,
    /// 覆盖层当前穿透模式 cache：0=未知，1=接收鼠标，2=穿透鼠标，避免每 25ms 重复 dispatch AppKit
    passthrough_mode: Arc<AtomicU8>,
}

/// 离开作用域就把「选框开着」标志放掉，早退和 panic 都不会卡死之后的截屏。
struct BusyGuard<'a>(&'a AtomicBool);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// 离开作用域删除临时图片文件，防止泄露。
struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// 弹出原生 NSSavePanel 期间临时取消覆盖层置顶，离开作用域自动恢复。
struct OverlayTopGuard<'a>(&'a AppHandle);

impl Drop for OverlayTopGuard<'_> {
    fn drop(&mut self) {
        if let Some(overlay) = self.0.get_webview_window(OVERLAY_WINDOW) {
            let _ = overlay.set_always_on_top(true);
            let _ = overlay.set_focus();
        }
    }
}

/// 覆盖层拿到的全部内容：识别块、失败原因、补充提示、当前阶段、代数、重译序号与图像区域。
#[derive(Debug, Clone, Serialize)]
pub struct CaptureView {
    pub blocks: Vec<Block>,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub stage: CaptureStage,
    pub generation: u64,
    pub revision: u64,
    pub bounds: Option<OverlayBounds>,
    pub image_rect: Option<ImageRect>,
    pub has_image: bool,
    pub target_lang: Option<String>,
    pub scale: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SaveImageResult {
    pub saved: bool,
    pub path: Option<String>,
}

/// 覆盖层最终放在屏幕哪里（全局逻辑坐标），以及要不要附带一句提示。
#[derive(Debug, Clone, PartialEq)]
pub struct Placement {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub notice: Option<String>,
}

/// 选区所在那块屏幕：截图的缩放（OCR 像素 → 逻辑点）与逻辑范围（覆盖层不能伸出去）。
///
/// 在**选完框的那一刻**取，随选区一起带着走。后面的识别 / 翻译要花几秒，期间用户可能把鼠标挪到别的屏，
/// 到时候再按「光标现在在哪块屏」去量，量到的就是错的屏。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Screen {
    pub scale: f64,
    pub bounds: Option<(f64, f64, f64, f64)>,
}

impl Screen {
    /// 光标此刻所在的那块屏。
    fn under_cursor(app: &AppHandle) -> Self {
        match monitor_under_cursor(app) {
            Some((monitor, rect)) => Self {
                scale: monitor.scale_factor(),
                bounds: Some(rect),
            },
            None => Self {
                scale: primary_scale(app),
                bounds: None,
            },
        }
    }
}

/// 临时 PNG 的路径：进程号 + 递增序号，同一进程里也不会重名互相覆盖。
fn temp_png(kind: &str) -> PathBuf {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "sense-{kind}-{}-{}.png",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ))
}

/// 记一行到 `~/Library/Application Support/com.sense.app/capture.log`。
///
/// 从访达启动时 stdout 是看不到的，出问题只能靠这个文件复盘。
fn trace(app: &AppHandle, line: impl AsRef<str>) {
    use std::io::Write;
    let Ok(dir) = app.path().app_data_dir() else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("capture.log"))
    {
        let _ = writeln!(file, "{}", line.as_ref());
    }
}

fn close(app: &AppHandle, label: &str) {
    if let Some(window) = app.get_webview_window(label) {
        let _ = window.close();
    }
}

/// 只有在调用方传来的 `generation` 与当前最新代匹配（或明确无条件取消 `None`）时才推进代数并允许关窗，
/// 防止上一次关闭的覆盖层迟到的失焦回调误关新开启的覆盖层。
fn try_cancel_generation(current: &AtomicU64, target: Option<u64>) -> bool {
    match target {
        Some(g) => current.compare_exchange(g, g + 1, Ordering::SeqCst, Ordering::SeqCst).is_ok(),
        None => {
            current.fetch_add(1, Ordering::SeqCst);
            true
        }
    }
}

fn default_hit_rects(
    stage: CaptureStage,
    image_rect: Option<ImageRect>,
    bounds: Option<OverlayBounds>,
    has_alert: bool,
) -> Vec<HitRect> {
    let mut rects = Vec::new();
    if let Some(img) = image_rect {
        rects.push(HitRect {
            x: img.x,
            y: img.y,
            w: img.w,
            h: img.h,
        });
        if has_alert {
            let view_w = bounds.map(|b| b.w).unwrap_or(img.w);
            let alert_w = img.w.max(300.0).min(view_w.max(img.w));
            let alert_x = img.x.min((view_w - alert_w).max(0.0));
            rects.push(HitRect {
                x: alert_x,
                y: img.y,
                w: alert_w,
                h: img.h.max(84.0),
            });
        }
        if stage == CaptureStage::Done {
            let view_w = bounds.map(|b| b.w).unwrap_or(img.w);
            let view_h = bounds.map(|b| b.h).unwrap_or(img.y + img.h);
            let bar_w = TOOLBAR_MIN_WIDTH.min(view_w.max(img.w));
            let bar_x = ((img.x + img.w / 2.0) - bar_w / 2.0).clamp(0.0, (view_w - bar_w).max(0.0));
            let bar_h = if view_w < 616.0 { 76.0 } else { 44.0 };
            let need_space = bar_h + 8.0;
            let space_below = (view_h - (img.y + img.h)).max(0.0);
            let bar_y = if space_below >= need_space {
                img.y + img.h + 6.0
            } else if img.y >= need_space {
                (img.y - (bar_h + 2.0)).max(4.0)
            } else {
                (view_h - need_space).max(4.0)
            };
            rects.push(HitRect {
                x: bar_x,
                y: bar_y,
                w: bar_w,
                h: bar_h,
            });
        }
    } else if let Some(b) = bounds {
        rects.push(HitRect {
            x: 0.0,
            y: 0.0,
            w: b.w,
            h: b.h,
        });
    }
    rects
}

fn should_ignore_cursor_events(
    hit_rects: &[HitRect],
    pointer_lock: bool,
    win_origin: Option<(f64, f64)>,
    cursor: Option<(f64, f64)>,
) -> bool {
    if pointer_lock || hit_rects.is_empty() {
        return false;
    }
    let (Some((wx, wy)), Some((cx, cy))) = (win_origin, cursor) else {
        return false;
    };
    let lx = cx - wx;
    let ly = cy - wy;
    const MARGIN: f64 = 6.0;
    let inside_any = hit_rects.iter().any(|r| {
        r.w.is_finite()
            && r.h.is_finite()
            && r.w > 0.0
            && r.h > 0.0
            && lx >= r.x - MARGIN
            && lx <= r.x + r.w + MARGIN
            && ly >= r.y - MARGIN
            && ly <= r.y + r.h + MARGIN
    });
    !inside_any
}

/// 只有在轮询代次仍匹配且坐标均为有限值时才把 AppKit 实际窗口左上角写回 `slot.win_origin`。
fn apply_actual_win_origin(
    slot: &mut CaptureSnapshot,
    active_watcher_seq: u64,
    expected_seq: u64,
    actual: (f64, f64),
) -> bool {
    if active_watcher_seq != expected_seq || !actual.0.is_finite() || !actual.1.is_finite() {
        return false;
    }
    slot.win_origin = Some(actual);
    true
}

fn sync_overlay_passthrough(app: &AppHandle, state: &CaptureState) {
    let Some(overlay) = app.get_webview_window(OVERLAY_WINDOW) else {
        return;
    };
    let (hit_rects, pointer_lock, win_origin) = match state.snapshot.lock() {
        Ok(slot) => (slot.hit_rects.clone(), slot.pointer_lock, slot.win_origin),
        Err(_) => return,
    };
    let cursor = cursor_logical(app);
    let ignored = should_ignore_cursor_events(&hit_rects, pointer_lock, win_origin, cursor);
    let next_mode: u8 = if ignored { 2 } else { 1 };
    if state.passthrough_mode.swap(next_mode, Ordering::SeqCst) != next_mode {
        let _ = overlay.set_ignore_cursor_events(ignored);
    }
}

fn sync_actual_win_origin_value(
    app: &AppHandle,
    state: &CaptureState,
    expected_seq: u64,
    generation: Option<u64>,
    actual: Option<(f64, f64, f64, f64)>,
) {
    let Some((ax, ay, _, _)) = actual else {
        return;
    };
    if generation.is_some_and(|g| !is_current(&state.generation, g)) {
        return;
    }
    let updated = if let Ok(mut slot) = state.snapshot.lock() {
        let cur_seq = state.watcher_seq.load(Ordering::SeqCst);
        apply_actual_win_origin(&mut slot, cur_seq, expected_seq, (ax, ay))
    } else {
        false
    };
    if updated {
        sync_overlay_passthrough(app, state);
    }
}

async fn read_and_sync_overlay_frame(
    app: &AppHandle,
    state: &CaptureState,
    overlay: &tauri::WebviewWindow,
    generation: Option<u64>,
) -> Option<(f64, f64, f64, f64)> {
    let expected_seq = state.watcher_seq.load(Ordering::SeqCst);
    let actual = read_overlay_logical_frame(overlay).await;
    sync_actual_win_origin_value(app, state, expected_seq, generation, actual);
    actual
}

fn start_passthrough_watcher(app: AppHandle, state: &CaptureState) -> u64 {
    let seq = state.watcher_seq.fetch_add(1, Ordering::SeqCst) + 1;
    let watcher_seq = Arc::clone(&state.watcher_seq);
    tauri::async_runtime::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_millis(25));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            if watcher_seq.load(Ordering::SeqCst) != seq {
                break;
            }
            if app.get_webview_window(OVERLAY_WINDOW).is_none() {
                break;
            }
            let cap_state = app.state::<CaptureState>();
            sync_overlay_passthrough(&app, &cap_state);
        }
    });
    seq
}

fn reset_capture_snapshot(state: &CaptureState) {
    state.watcher_seq.fetch_add(1, Ordering::SeqCst);
    state.passthrough_mode.store(0, Ordering::SeqCst);
    if let Ok(mut slot) = state.snapshot.lock() {
        *slot = CaptureSnapshot {
            stage: CaptureStage::Done,
            ..Default::default()
        };
    }
}

fn publish_view(app: &AppHandle, state: &CaptureState, view: CaptureView) {
    if let Ok(mut slot) = state.snapshot.lock() {
        slot.blocks = view.blocks.clone();
        slot.error = view.error.clone();
        slot.notice = view.notice.clone();
        slot.stage = view.stage;
        slot.bounds = view.bounds;
        slot.image_rect = view.image_rect;
        slot.target_lang = view.target_lang.clone();
        slot.revision = view.revision;
        slot.scale = if view.scale.is_finite() && view.scale > 0.0 { view.scale } else { 1.0 };
        if !slot.hit_rects_from_dom {
            let has_alert = slot.error.is_some()
                || slot.notice.is_some()
                || (!slot.blocks.is_empty() && slot.blocks.iter().all(|b| b.unchanged));
            slot.hit_rects = default_hit_rects(slot.stage, slot.image_rect, slot.bounds, has_alert);
        }
    }
    let _ = app.emit("sense://capture-update", &view);
}

#[tauri::command]
pub fn set_capture_hit_rects(
    app: AppHandle,
    state: State<'_, CaptureState>,
    generation: Option<u64>,
    rects: Vec<HitRect>,
    pointer_lock: bool,
) {
    if let Some(g) = generation {
        if state.generation.load(Ordering::SeqCst) != g {
            return;
        }
    }
    let valid: Vec<HitRect> = rects
        .into_iter()
        .filter(|r| {
            r.x.is_finite()
                && r.y.is_finite()
                && r.w.is_finite()
                && r.h.is_finite()
                && r.w > 0.0
                && r.h > 0.0
        })
        .take(64)
        .collect();
    if let Ok(mut slot) = state.snapshot.lock() {
        slot.pointer_lock = pointer_lock;
        if !valid.is_empty() {
            slot.hit_rects = valid;
            slot.hit_rects_from_dom = true;
        }
    }
    sync_overlay_passthrough(&app, &state);
}

#[tauri::command]
pub fn close_overlay(app: AppHandle, state: State<'_, CaptureState>, generation: Option<u64>) {
    if try_cancel_generation(&state.generation, generation) {
        state.translate_seq.fetch_add(1, Ordering::SeqCst);
        reset_capture_snapshot(&state);
        close(&app, OVERLAY_WINDOW);
    }
}

#[tauri::command]
pub fn focus_overlay(app: AppHandle, state: State<'_, CaptureState>, generation: Option<u64>) {
    if let Some(g) = generation {
        if !is_current(&state.generation, g) {
            return;
        }
    }
    if let Some(overlay) = app.get_webview_window(OVERLAY_WINDOW) {
        if overlay.is_visible().unwrap_or(false) {
            let _ = overlay.set_focus();
        }
    }
}

#[tauri::command]
pub fn capture_blocks(app: AppHandle, state: State<'_, CaptureState>) -> CaptureView {
    let snap = state
        .snapshot
        .lock()
        .map(|slot| slot.clone())
        .unwrap_or_default();
    let view = CaptureView {
        blocks: snap.blocks,
        error: snap.error,
        notice: snap.notice,
        stage: snap.stage,
        generation: state.generation.load(Ordering::SeqCst),
        revision: snap.revision,
        bounds: snap.bounds,
        image_rect: snap.image_rect,
        has_image: snap.original_png.is_some(),
        target_lang: snap.target_lang,
        scale: if snap.scale.is_finite() && snap.scale > 0.0 { snap.scale } else { 1.0 },
    };
    // 覆盖层真的取到了什么，留一行日志：从访达启动时只能靠它复盘
    trace(
        &app,
        format!(
            "overlay fetched gen={} rev={} stage={:?} bounds={:?} image_rect={:?} target={:?} blocks={} has_image={} error={:?} notice={:?}",
            view.generation,
            view.revision,
            view.stage,
            view.bounds,
            view.image_rect,
            view.target_lang,
            view.blocks.len(),
            view.has_image,
            view.error,
            view.notice
        ),
    );
    view
}

#[tauri::command]
pub fn capture_original_image(state: State<'_, CaptureState>) -> Option<String> {
    let png = state
        .snapshot
        .lock()
        .ok()
        .and_then(|slot| slot.original_png.clone())?;
    Some(format!("data:image/png;base64,{}", base64_encode(&png)))
}

#[tauri::command]
pub async fn retranslate_capture(
    app: AppHandle,
    state: State<'_, CaptureState>,
    target_lang: String,
) -> Result<(), String> {
    let generation = state.generation.load(Ordering::SeqCst);
    let my_seq = state.translate_seq.fetch_add(1, Ordering::SeqCst) + 1;
    let (snap, next_rev) = {
        let mut slot = state
            .snapshot
            .lock()
            .map_err(|_| "截屏状态锁不可用".to_string())?;
        if slot.raw_blocks.is_empty() {
            return Err("没有可重新翻译的文本".to_string());
        }
        slot.revision = slot.revision.saturating_add(1).max(2);
        (slot.clone(), slot.revision)
    };
    let has_image = snap.original_png.is_some();
    let scale = if snap.scale.is_finite() && snap.scale > 0.0 { snap.scale } else { 1.0 };

    let mut blocks = snap.raw_blocks.clone();
    let (target, direction, mixed) = if target_lang == lang::AUTO {
        capture_plan_with_mode(&blocks, lang::AUTO)
            .ok_or_else(|| "选区里没有可翻译的文字".to_string())?
    } else if let Some(chosen) = lang::lang_by_code(&target_lang) {
        capture_plan_with_mode(&blocks, &target_lang).unwrap_or((
            chosen,
            protocol::Direction::Other,
            snap.mixed || has_mixed_languages(&blocks),
        ))
    } else {
        return Err(format!("不支持的目标语言：{target_lang}"));
    };
    set_target_direction(&mut blocks, target);

    let is_cancelled = || {
        state.generation.load(Ordering::SeqCst) != generation
            || state.translate_seq.load(Ordering::SeqCst) != my_seq
    };
    if is_cancelled() {
        return Ok(());
    }

    let preview_bounds = snap
        .bounds
        .or_else(|| snap.image_rect.map(|r| OverlayBounds { w: r.w, h: r.h }))
        .unwrap_or(OverlayBounds { w: 164.0, h: 40.0 });
    publish_view(
        &app,
        &state,
        CaptureView {
            blocks: blocks.clone(),
            error: None,
            notice: None,
            stage: CaptureStage::Translating,
            generation,
            revision: next_rev,
            bounds: Some(preview_bounds),
            image_rect: snap.image_rect,
            has_image,
            target_lang: Some(target.code.to_string()),
            scale,
        },
    );

    let tr_started = std::time::Instant::now();
    let preview_ctx = Some((blocks.clone(), preview_bounds));
    let translated = translate_blocks(
        &app,
        &state,
        preview_ctx.as_ref().map(|(b, bounds)| (b.as_slice(), *bounds)),
        snap.image_rect,
        has_image,
        scale,
        &mut blocks,
        target,
        direction,
        mixed,
        Some(generation),
        Some((my_seq, next_rev)),
    )
    .await;
    if is_cancelled() {
        return Ok(());
    }
    let translate_ms = tr_started.elapsed().as_millis();
    let (failure, notice) = settle(translated.map(|s| s.notice), None);
    trace(
        &app,
        format!(
            "retranslate gen={generation} rev={next_rev} target={} mixed={mixed} translate_ms={translate_ms} blocks={} translated={} unchanged={} error={failure:?} notice={notice:?}",
            target.code,
            blocks.len(),
            blocks.iter().filter(|block| block.translated).count(),
            blocks.iter().filter(|block| block.unchanged).count(),
        ),
    );
    publish_view(
        &app,
        &state,
        CaptureView {
            blocks,
            error: failure,
            notice,
            stage: CaptureStage::Done,
            generation,
            revision: next_rev,
            bounds: Some(preview_bounds),
            image_rect: snap.image_rect,
            has_image,
            target_lang: Some(target.code.to_string()),
            scale,
        },
    );
    Ok(())
}

#[tauri::command]
pub async fn save_capture_image(
    app: AppHandle,
    state: State<'_, CaptureState>,
    kind: String,
    png_base64: Option<String>,
) -> Result<SaveImageResult, String> {
    let png_bytes: Vec<u8> = match kind.as_str() {
        "original" if png_base64.is_none() => state
            .snapshot
            .lock()
            .ok()
            .and_then(|slot| slot.original_png.clone())
            .map(|arc| (*arc).clone())
            .ok_or_else(|| "当前截屏没有可保存的原图".to_string())?,
        "original" | "original_annotated" | "translated" => {
            let encoded = png_base64.ok_or_else(|| "缺少要保存的图片数据".to_string())?;
            base64_decode(&encoded)?
        }
        other => return Err(format!("未知的保存类型：{other}")),
    };
    const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if !png_bytes.starts_with(PNG_MAGIC) {
        return Err("图片格式不是有效的 PNG".to_string());
    }

    let default_name = match kind.as_str() {
        "original" => "sense-original.png",
        "original_annotated" => "sense-original-annotated.png",
        _ => "sense-translated.png",
    }
    .to_string();

    if let Some(dest) = crate::window::dev_value("SENSE_DEV_SAVE_PNG_TO") {
        std::fs::write(&dest, &png_bytes).map_err(|err| format!("写入测试图片失败：{err}"))?;
        trace(&app, format!("dev save_png kind={kind} bytes={} path={dest}", png_bytes.len()));
        return Ok(SaveImageResult {
            saved: true,
            path: Some(dest),
        });
    }

    let src_tmp = temp_png("save-src");
    std::fs::write(&src_tmp, &png_bytes).map_err(|err| format!("准备待保存图片失败：{err}"))?;
    let _src_guard = TempFileGuard(src_tmp.clone());

    if let Some(overlay) = app.get_webview_window(OVERLAY_WINDOW) {
        let _ = overlay.set_always_on_top(false);
    }
    let _top_guard = OverlayTopGuard(&app);

    let binary = ocr_binary()?;
    let (ok, stdout, stderr) = tauri::async_runtime::spawn_blocking(move || {
        let mut command = Command::new(&binary);
        command.arg("--save-png").arg(&src_tmp).arg(&default_name);
        run_with_timeout(command, SAVE_TIMEOUT)
    })
    .await
    .map_err(|err| format!("保存图片线程失败：{err}"))??;

    if !ok {
        let msg = String::from_utf8_lossy(&stderr).trim().to_string();
        return Err(if msg.is_empty() {
            "保存图片失败".to_string()
        } else {
            msg
        });
    }
    let res: SaveImageResult =
        serde_json::from_slice(&stdout).map_err(|err| format!("解析保存结果失败：{err}"))?;
    trace(&app, format!("save_png kind={kind} saved={} path={:?}", res.saved, res.path));
    Ok(res)
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = *chunk.get(1).unwrap_or(&0) as usize;
        let b2 = *chunk.get(2).unwrap_or(&0) as usize;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(triple >> 18) & 0x3f] as char);
        out.push(TABLE[(triple >> 12) & 0x3f] as char);
        out.push(if chunk.len() > 1 { TABLE[(triple >> 6) & 0x3f] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[triple & 0x3f] as char } else { '=' });
    }
    out
}

fn base64_decode(raw: &str) -> Result<Vec<u8>, String> {
    let trimmed = raw.trim();
    let payload = trimmed
        .strip_prefix("data:image/png;base64,")
        .or_else(|| trimmed.split_once(";base64,").map(|(_, after)| after))
        .unwrap_or(trimmed);
    let mut vals = Vec::with_capacity(payload.len());
    let mut pad = 0usize;
    for b in payload.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            pad += 1;
            vals.push(0u8);
            continue;
        }
        if pad > 0 {
            return Err("无效的 base64 图片编码".to_string());
        }
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("无效的 base64 图片编码".to_string()),
        };
        vals.push(v);
    }
    if vals.len() % 4 != 0 || pad > 2 {
        return Err("无效的 base64 图片编码".to_string());
    }
    let mut out = Vec::with_capacity((vals.len() / 4) * 3);
    for (idx, chunk) in vals.chunks_exact(4).enumerate() {
        let is_last = (idx + 1) * 4 == vals.len();
        let triple = ((chunk[0] as u32) << 18)
            | ((chunk[1] as u32) << 12)
            | ((chunk[2] as u32) << 6)
            | (chunk[3] as u32);
        out.push(((triple >> 16) & 0xff) as u8);
        if !is_last || pad < 2 {
            out.push(((triple >> 8) & 0xff) as u8);
        }
        if !is_last || pad == 0 {
            out.push((triple & 0xff) as u8);
        }
    }
    Ok(out)
}

#[derive(Debug, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum CaptureEvent {
    Cancelled,
    Selected {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
        scale: f64,
        bounds: [f64; 4],
    },
    Ocr {
        lines: Vec<OcrLine>,
    },
}

struct PendingOcr {
    child: std::process::Child,
    lines_rx: std::sync::mpsc::Receiver<Option<String>>,
    out_reader: Option<std::thread::JoinHandle<()>>,
    err_reader: Option<std::thread::JoinHandle<Vec<u8>>>,
}

impl PendingOcr {
    fn kill_and_reap(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // 丢弃而不 join：子进程若派生了继承 stdout/stderr 管道的孙进程，join 会一直阻塞到孙进程退出
        drop(self.out_reader.take());
        drop(self.err_reader.take());
    }

    fn wait_ocr(mut self, timeout: Duration, is_cancelled: impl Fn() -> bool) -> Result<Vec<OcrLine>, String> {
        let deadline = std::time::Instant::now() + timeout;
        let line = match recv_line_until(&self.lines_rx, deadline, &is_cancelled) {
            Ok(Some(line)) => line,
            Ok(None) => {
                let status = self.child.wait().map_err(|err| format!("OCR 等待失败：{err}"))?;
                let stderr = self.err_reader.take().and_then(|h| h.join().ok()).unwrap_or_default();
                if let Some(handle) = self.out_reader.take() {
                    let _ = handle.join();
                }
                let msg = String::from_utf8_lossy(&stderr).trim().to_string();
                return Err(if !msg.is_empty() {
                    format!("识别失败：{msg}")
                } else if !status.success() {
                    "识别失败：OCR 组件异常退出，没有留下错误信息".to_string()
                } else {
                    "识别失败：OCR 组件未返回识别结果".to_string()
                });
            }
            Err(reason) => {
                self.kill_and_reap();
                return Err(if reason == "已取消" { reason } else { format!("OCR {reason}") });
            }
        };

        let status = match wait_child_until(&mut self.child, deadline, &is_cancelled) {
            Ok(status) => status,
            Err(err) => {
                self.kill_and_reap();
                return Err(err);
            }
        };
        let stderr = self.err_reader.take().and_then(|h| h.join().ok()).unwrap_or_default();
        if let Some(handle) = self.out_reader.take() {
            let _ = handle.join();
        }
        if !status.success() {
            let msg = String::from_utf8_lossy(&stderr).trim().to_string();
            return Err(format!(
                "识别失败：{}",
                if msg.is_empty() { "OCR 组件异常退出，没有留下错误信息" } else { &msg }
            ));
        }
        match serde_json::from_str::<CaptureEvent>(&line) {
            Ok(CaptureEvent::Ocr { lines }) => Ok(lines),
            Ok(_) => Err("识别失败：OCR 输出事件顺序异常".to_string()),
            Err(err) => Err(format!("识别失败：OCR 输出解析失败：{err}")),
        }
    }
}

fn recv_line_until(
    rx: &std::sync::mpsc::Receiver<Option<String>>,
    deadline: std::time::Instant,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<Option<String>, String> {
    loop {
        if is_cancelled() {
            return Err("已取消".to_string());
        }
        let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) else {
            return Err("超过时限没有结果，已中止".to_string());
        };
        match rx.recv_timeout(remaining.min(Duration::from_millis(120))) {
            Ok(line) => return Ok(line),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
        }
    }
}

fn wait_child_until(
    child: &mut std::process::Child,
    deadline: std::time::Instant,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<std::process::ExitStatus, String> {
    loop {
        if is_cancelled() {
            return Err("已取消".to_string());
        }
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status),
            Ok(None) if std::time::Instant::now() >= deadline => {
                return Err("OCR 超过时限没有结束，已中止".to_string());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(err) => return Err(format!("OCR 等待失败：{err}")),
        }
    }
}

fn run_capture_select_with(
    mut command: Command,
    select_timeout: Duration,
) -> Result<Option<(Placement, Screen, PendingOcr)>, String> {
    use std::io::{BufRead, BufReader, Read};
    use std::process::Stdio;

    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("启动选区组件失败：{err}"))?;

    let stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let (tx, rx) = std::sync::mpsc::channel::<Option<String>>();

    let out_reader = std::thread::spawn(move || {
        if let Some(pipe) = stdout {
            for line in BufReader::new(pipe).lines() {
                match line {
                    Ok(line) => {
                        if !line.trim().is_empty() && tx.send(Some(line)).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        }
    });
    let err_reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(pipe) = stderr.as_mut() {
            let _ = pipe.read_to_end(&mut buffer);
        }
        buffer
    });

    let mut pending = PendingOcr {
        child,
        lines_rx: rx,
        out_reader: Some(out_reader),
        err_reader: Some(err_reader),
    };

    let deadline = std::time::Instant::now() + select_timeout;
    let never = || false;
    let first_line = match recv_line_until(&pending.lines_rx, deadline, &never) {
        Ok(Some(line)) => line,
        Ok(None) => {
            let status = pending.child.wait().ok();
            let stderr = pending.err_reader.take().and_then(|h| h.join().ok()).unwrap_or_default();
            if let Some(handle) = pending.out_reader.take() {
                let _ = handle.join();
            }
            let msg = String::from_utf8_lossy(&stderr).trim().to_string();
            return if msg.is_empty() && status.is_some_and(|s| s.success()) {
                Ok(None)
            } else if !msg.is_empty() {
                Err(format!("选区失败：{msg}"))
            } else {
                Err("选区未完成就退出了".to_string())
            };
        }
        Err(timed_out) => {
            pending.kill_and_reap();
            return Err(format!("选区{timed_out}"));
        }
    };

    match serde_json::from_str::<CaptureEvent>(&first_line) {
        Ok(CaptureEvent::Cancelled) => {
            let _ = pending.child.wait();
            if let Some(handle) = pending.out_reader.take() {
                let _ = handle.join();
            }
            if let Some(handle) = pending.err_reader.take() {
                let _ = handle.join();
            }
            Ok(None)
        }
        Ok(CaptureEvent::Selected { x, y, w, h, scale, bounds }) => {
            let placement = Placement { x, y, w, h, notice: None };
            let screen = Screen {
                scale: if scale.is_finite() && scale > 0.0 { scale } else { 1.0 },
                bounds: bounds.iter().all(|v| v.is_finite()).then_some((bounds[0], bounds[1], bounds[2], bounds[3])),
            };
            Ok(Some((placement, screen, pending)))
        }
        Ok(_) => {
            pending.kill_and_reap();
            Err("选区输出事件顺序异常".to_string())
        }
        Err(err) => {
            pending.kill_and_reap();
            Err(format!("选区输出解析失败：{err}"))
        }
    }
}

fn spawn_capture_sidecar(capture_out: &Path) -> Result<Option<(Placement, Screen, PendingOcr)>, String> {
    let binary = ocr_binary()?;
    let mut command = Command::new(&binary);
    command.arg("--capture");
    command.env("SENSE_OCR_CAPTURE_OUT", capture_out);
    run_capture_select_with(command, SELECT_TIMEOUT)
}

fn open_overlay_window(app: &AppHandle, x: f64, y: f64, w: f64, h: f64) -> Result<tauri::WebviewWindow, String> {
    let overlay = WebviewWindowBuilder::new(app, OVERLAY_WINDOW, WebviewUrl::App("index.html".into()))
        .title("SENSE 译文")
        .position(x, y)
        .inner_size(w, h)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .resizable(false)
        .shadow(false)
        .visible_on_all_workspaces(true)
        .accept_first_mouse(true)
        .focused(true)
        .build()
        .map_err(|err| format!("打不开译文窗口：{err}"))?;
    let _ = overlay.set_focus();
    Ok(overlay)
}

fn open_overlay_window_tracked(
    app: &AppHandle,
    state: &CaptureState,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
) -> Result<tauri::WebviewWindow, String> {
    let overlay = open_overlay_window(app, x, y, w, h)?;
    if let Ok(mut slot) = state.snapshot.lock() {
        slot.win_origin = Some((x, y));
        slot.hit_rects_from_dom = false;
        slot.pointer_lock = false;
        let has_alert = slot.error.is_some()
            || slot.notice.is_some()
            || (!slot.blocks.is_empty() && slot.blocks.iter().all(|b| b.unchanged));
        slot.hit_rects = default_hit_rects(slot.stage, slot.image_rect, slot.bounds, has_alert);
    }
    state.passthrough_mode.store(1, Ordering::SeqCst);
    sync_overlay_passthrough(app, state);
    let seq = start_passthrough_watcher(app.clone(), state);
    let app_for_origin = app.clone();
    let overlay_for_origin = overlay.clone();
    tauri::async_runtime::spawn(async move {
        let actual = read_overlay_logical_frame(&overlay_for_origin).await;
        let cap_state = app_for_origin.state::<CaptureState>();
        sync_actual_win_origin_value(&app_for_origin, &cap_state, seq, None, actual);
    });
    Ok(overlay)
}

/// 按最小尺寸扩窗并夹进当前屏幕，算出最终窗口外框与需要同步平移给 `blocks` 的补偿量。
#[cfg(test)]
fn fitted_overlay_frame(
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    min_w: f64,
    min_h: f64,
    screen_bounds: Option<(f64, f64, f64, f64)>,
) -> OverlayFrame {
    let win_w = w.max(min_w);
    let win_h = h.max(min_h);
    let (shift_x, shift_y) = screen_bounds
        .map(|bounds| shift_into(x, y, win_w, win_h, bounds))
        .unwrap_or((0.0, 0.0));
    OverlayFrame {
        win_x: x - shift_x,
        win_y: y - shift_y,
        win_w,
        win_h,
        shift_x,
        shift_y,
    }
}

/// 算带工具条与原生下拉浮层的覆盖层尺寸及原图在窗内的局部坐标；
/// 从 Ocr 起即采用这一确定几何（零二次调窗竞态），`blocks` 与冻结图皆以 `image` 为原点对齐。
fn compute_capture_window_frame(
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    screen_bounds: Option<(f64, f64, f64, f64)>,
) -> CaptureWindowFrame {
    let (left, top, right, bottom) = screen_bounds.unwrap_or((
        x - 500.0,
        y - 500.0,
        x + w.max(1.0) + 500.0,
        y + h.max(1.0) + 500.0,
    ));
    let sx = left;
    let sy = top;
    let sw = (right - left).max(1.0);
    let sh = (bottom - top).max(1.0);
    let image_w = w.max(1.0).min(sw.max(1.0));
    let image_h = h.max(1.0).min(sh.max(1.0));
    let sel_x = x.clamp(sx, (sx + sw - image_w).max(sx));
    let sel_y = y.clamp(sy, (sy + sh - image_h).max(sy));

    let win_w = image_w.max(TOOLBAR_MIN_WIDTH.min(sw.max(image_w)));
    let max_x = (sx + sw - win_w).max(sx);
    let centered_x = sel_x + (image_w - win_w) / 2.0;
    let win_x = centered_x.round().clamp(sx, max_x);
    let image_x = (sel_x - win_x).clamp(0.0, (win_w - image_w).max(0.0));

    let toolbar_reserve = if win_w < 616.0 {
        128.0
    } else {
        TOOLBAR_RESERVE
    };
    let bar_h_est = if win_w < 616.0 { 76.0 } else { 44.0 };
    let extra_small = if win_w < 616.0 {
        300.0
    } else {
        TOOLBAR_EXTRA_SMALL
    };
    let extra_needed = if image_h < 220.0 {
        extra_small
    } else {
        TOOLBAR_EXTRA_NORMAL
    };
    let space_below = ((sy + sh) - (sel_y + image_h)).max(0.0);
    let space_above = (sel_y - sy).max(0.0);

    let (win_y, win_h, image_y) = if space_below >= toolbar_reserve {
        let bottom_pad = space_below.min(extra_needed).max(toolbar_reserve);
        let top_borrow = if bottom_pad < bar_h_est + 8.0 + POPOVER_COMFORT_SPACE {
            let need_above = (POPOVER_ABOVE_TARGET - image_h).max(0.0);
            let menu_bar_guard = if sh >= 400.0 && sel_y >= sy + 38.0 {
                sy + 38.0
            } else {
                sy
            };
            need_above.min((sel_y - menu_bar_guard).max(0.0))
        } else {
            0.0
        };
        (
            sel_y - top_borrow,
            top_borrow + image_h + bottom_pad,
            top_borrow,
        )
    } else if space_above >= toolbar_reserve {
        let top_pad = space_above.min(extra_needed).max(toolbar_reserve);
        let wy = (sel_y - top_pad).max(sy);
        (wy, (sel_y - wy) + image_h, sel_y - wy)
    } else {
        let wy = sel_y;
        let wh = image_h.max(toolbar_reserve).min(sh.max(image_h));
        (wy, wh, 0.0)
    };

    CaptureWindowFrame {
        win: OverlayFrame {
            win_x,
            win_y,
            win_w,
            win_h,
            shift_x: 0.0,
            shift_y: 0.0,
        },
        image: ImageRect {
            x: image_x,
            y: image_y,
            w: image_w,
            h: image_h,
        },
    }
}

#[cfg(test)]
fn shifted_blocks(blocks: &[Block], dx: f64, dy: f64) -> Vec<Block> {
    let mut out = blocks.to_vec();
    if dx.abs() > 0.0 || dy.abs() > 0.0 {
        for block in &mut out {
            block.shift(dx, dy);
        }
    }
    out
}

#[cfg(test)]
fn same_overlay_frame(a: OverlayFrame, b: OverlayFrame) -> bool {
    (a.win_x - b.win_x).abs() <= 0.5
        && (a.win_y - b.win_y).abs() <= 0.5
        && (a.win_w - b.win_w).abs() <= 0.5
        && (a.win_h - b.win_h).abs() <= 0.5
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq)]
enum OverlayGeometryOp {
    SetSize(f64, f64),
    SetPosition(f64, f64),
}

#[cfg(test)]
fn plan_overlay_geometry_ops(cur: OverlayFrame, next: OverlayFrame) -> Vec<OverlayGeometryOp> {
    if same_overlay_frame(next, cur) {
        return Vec::new();
    }
    // 顺序不可颠倒：macOS AppKit setContentSize 锚定左下角，必须先设 size 再设 position
    vec![
        OverlayGeometryOp::SetSize(next.win_w, next.win_h),
        OverlayGeometryOp::SetPosition(next.win_x, next.win_y),
    ]
}

async fn read_overlay_logical_frame(overlay: &tauri::WebviewWindow) -> Option<(f64, f64, f64, f64)> {
    // tao 0.37 的 set_size / set_position 在主线程通过 DispatchQueue::main().exec_async 排队修改 NSWindow.frame，
    // 而紧随其后的 set_focus() 在主线程内联执行并不会排空 exec_async 队列；
    // 这里让出约一个渲染周期，等主队列把 setContentSize 与 setFrameTopLeftPoint 实际落到 NSWindow 后再回读。
    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    let scale = overlay
        .scale_factor()
        .ok()
        .filter(|s| s.is_finite() && *s > 0.0)?;
    let pos = overlay.outer_position().ok()?.to_logical::<f64>(scale);
    let size = overlay.outer_size().ok()?.to_logical::<f64>(scale);
    Some((pos.x, pos.y, size.width, size.height))
}

/// 开始一次截屏翻译：冻结整屏选区 → 并发 Vision OCR → 流式翻译 → 原位覆盖。
#[tauri::command]
pub async fn start_capture(app: AppHandle, state: State<'_, CaptureState>) -> Result<(), String> {
    let mock_capture = crate::window::dev_value("SENSE_OCR_TEST_CAPTURE_PNG").is_some();
    if !mock_capture && !has_screen_permission() {
        let granted = request_screen_permission();
        return Err(if granted {
            "权限已拿到，再按一次快捷键试试".to_string()
        } else {
            "SENSE 还没有「屏幕录制」权限。系统已经弹出授权框（没看到就去 系统设置 → 隐私与安全性 → 屏幕录制 里勾选 SENSE），\
             勾选后**退出并重新打开 SENSE** 才会生效——这是 macOS 的规定，不是应用的问题。"
                .to_string()
        });
    }

    // 选框已经开着：这次按键忽略（选框就在屏幕上，用户看得见）。
    // 只挡选框这一段；选完之后的识别 / 翻译不挡，新的一次照常开始，旧的一次做完发现自己过期就作废
    if state.selecting.swap(true, Ordering::SeqCst) {
        trace(&app, "capture ignored: 选框还开着");
        return Ok(());
    }
    let selecting = BusyGuard(&state.selecting);
    let generation = state.generation.fetch_add(1, Ordering::SeqCst) + 1;
    state.translate_seq.fetch_add(1, Ordering::SeqCst);
    reset_capture_snapshot(&state);

    // 上一次的译文窗口还在：先收掉并等它真的消失，否则会被冻结快照拍进去。
    if close_overlay_and_wait(&app).await {
        tokio::time::sleep(Duration::from_millis(80)).await;
    }

    // 再收起主窗口，别让它挡住要截的内容
    if let Some(main) = app.get_webview_window(crate::window::MAIN_WINDOW) {
        let _ = main.hide();
    }

    // 趁用户拖框的几百毫秒预热激活的云端 provider，省掉首次 TLS/H2 建连
    let warmup_app = app.clone();
    tauri::async_runtime::spawn(async move {
        if settings::read_value(&warmup_app).is_err() {
            return;
        }
        if let Ok(provider) = provider_registry::active(&warmup_app) {
            if provider.requires_key {
                openai_compat::warmup(crate::client_for(&provider.base_url), &provider).await;
            }
        }
    });

    let capture_out = temp_png("capture-orig");
    let _orig_guard = TempFileGuard(capture_out.clone());
    let select_started = std::time::Instant::now();
    let capture_out_env = capture_out.clone();
    let picked = tauri::async_runtime::spawn_blocking(move || spawn_capture_sidecar(&capture_out_env))
        .await
        .map_err(|err| format!("选区线程失败：{err}"))??;
    let select_ms = select_started.elapsed().as_millis();

    drop(selecting); // 选框阶段结束；之后的识别 / 翻译不再挡快捷键

    let Some((placement, screen, pending)) = picked else {
        return Ok(());
    };
    if !is_current(&state.generation, generation) {
        std::thread::spawn(move || pending.kill_and_reap());
        return Ok(());
    }

    trace(
        &app,
        format!(
            "capture #{generation} rect={},{},{},{} scale={} select_ms={select_ms}",
            placement.x, placement.y, placement.w, placement.h, screen.scale
        ),
    );

    // 选框刚一松手就按最终工具条布局一次开齐覆盖层并显示「识别中…」，全程零窗口二次缩放竞态
    let capture_frame = compute_capture_window_frame(
        placement.x,
        placement.y,
        placement.w,
        placement.h,
        screen.bounds,
    );
    publish_view(
        &app,
        &state,
        CaptureView {
            blocks: Vec::new(),
            error: None,
            notice: None,
            stage: CaptureStage::Ocr,
            generation,
            revision: 1,
            bounds: Some(OverlayBounds {
                w: capture_frame.win.win_w,
                h: capture_frame.win.win_h,
            }),
            image_rect: Some(capture_frame.image),
            has_image: false,
            target_lang: None,
            scale: screen.scale,
        },
    );
    if let Err(err) = open_overlay_window_tracked(
        &app,
        &state,
        capture_frame.win.win_x,
        capture_frame.win.win_y,
        capture_frame.win.win_w,
        capture_frame.win.win_h,
    ) {
        reset_capture_snapshot(&state);
        std::thread::spawn(move || pending.kill_and_reap());
        return Err(err);
    }

    let ocr_started = std::time::Instant::now();
    let gen_watch = Arc::clone(&state.generation);
    let ocr_res = tauri::async_runtime::spawn_blocking(move || {
        pending.wait_ocr(OCR_TIMEOUT, || !is_current(&gen_watch, generation))
    })
    .await
    .map_err(|err| format!("识别线程失败：{err}"))?;
    let ocr_ms = ocr_started.elapsed().as_millis();

    if !is_current(&state.generation, generation) {
        trace(&app, format!("capture #{generation} 已被取代，丢弃 OCR 结果"));
        return Ok(());
    }

    let lines = match ocr_res {
        Ok(lines) => lines,
        Err(err) => {
            if is_current(&state.generation, generation) {
                reset_capture_snapshot(&state);
                close_overlay_and_wait(&app).await;
            }
            if !is_current(&state.generation, generation) {
                trace(&app, format!("capture #{generation} 已被取代，丢弃错误：{err}"));
                return Ok(());
            }
            return Err(err);
        }
    };

    let original_png = std::fs::read(&capture_out)
        .ok()
        .filter(|bytes| bytes.starts_with(b"\x89PNG\r\n\x1a\n"))
        .map(Arc::new);
    if is_current(&state.generation, generation) {
        if let Ok(mut slot) = state.snapshot.lock() {
            slot.original_png = original_png.clone();
        }
    }

    // sidecar 已退出并释放激活态，把焦点拉回覆盖层
    if let Some(overlay) = app.get_webview_window(OVERLAY_WINDOW) {
        let _ = overlay.set_focus();
    }

    let result = finish_capture_blocks(
        &app,
        &state,
        placement,
        screen,
        lines,
        original_png,
        Some(generation),
        Some(capture_frame),
        select_ms,
        ocr_ms,
    )
    .await;
    match result {
        Err(err) if !is_current(&state.generation, generation) => {
            trace(&app, format!("capture #{generation} 已被取代，丢弃它的错误：{err}"));
            Ok(())
        }
        other => other.map(|_| ()),
    }
}

/// 覆盖层要不要放大到能放下一条提示：翻译失败、位置不准，或所有块的译文都和原文一样
/// （前端这时不画任何块，只给一条说明——选区再小也得让人读完）。
#[cfg(test)]
fn needs_alert_room(failure: &Option<String>, notice: &Option<String>, blocks: &[Block]) -> bool {
    failure.is_some() || notice.is_some() || (!blocks.is_empty() && blocks.iter().all(|block| block.unchanged))
}

/// 关掉已有的译文窗口，并等它真的从窗口表里消失（最多 1 秒）。返回之前有没有这个窗口。
async fn close_overlay_and_wait(app: &AppHandle) -> bool {
    if app.get_webview_window(OVERLAY_WINDOW).is_none() {
        return false;
    }
    close(app, OVERLAY_WINDOW);
    for _ in 0..40 {
        if app.get_webview_window(OVERLAY_WINDOW).is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    true
}

/// 选区确定：截图 → OCR → 翻译 → 原位覆盖。
///
/// `placement` 是**全局逻辑坐标**（屏幕点）：覆盖层窗口放哪、多大，以及要不要附一句提示。
/// 命令的实体：抽出来是为了自动化验证（跳过选区直接给一个矩形）。
pub async fn run_with_image(
    app: &AppHandle,
    state: &CaptureState,
    placement: Placement,
    screen: Screen,
    png: &Path,
    generation: Option<u64>,
) -> Result<usize, String> {
    if placement.w < 12.0 || placement.h < 12.0 {
        return Err("选区太小了".to_string());
    }

    let original_png = std::fs::read(png)
        .ok()
        .filter(|bytes| bytes.starts_with(b"\x89PNG\r\n\x1a\n"))
        .map(Arc::new);

    // OCR 最多会占 60 秒，放到阻塞线程里跑，别霸占异步运行时的工作线程
    let ocr_png = png.to_path_buf();
    let ocr_started = std::time::Instant::now();
    let lines = tauri::async_runtime::spawn_blocking(move || run_ocr(&ocr_png))
        .await
        .map_err(|err| format!("识别线程失败：{err}"))?
        .map_err(|err| format!("识别失败：{err}"))?;
    let ocr_ms = ocr_started.elapsed().as_millis();
    let _ = std::fs::remove_file(png);

    finish_capture_blocks(app, state, placement, screen, lines, original_png, generation, None, 0, ocr_ms).await
}

#[allow(clippy::too_many_arguments)]
async fn finish_capture_blocks(
    app: &AppHandle,
    state: &CaptureState,
    placement: Placement,
    screen: Screen,
    lines: Vec<OcrLine>,
    original_png: Option<Arc<Vec<u8>>>,
    generation: Option<u64>,
    open_capture: Option<CaptureWindowFrame>,
    select_ms: u128,
    ocr_ms: u128,
) -> Result<usize, String> {
    let Placement { x, y, w, h, notice } = placement;
    let superseded = |mine: u64| {
        let stale = !is_current(&state.generation, mine);
        if stale {
            trace(app, format!("capture #{mine} 已被新的一次取代，结果作废"));
        }
        stale
    };

    let view_gen = generation.unwrap_or_else(|| state.generation.load(Ordering::SeqCst));
    let has_image = original_png.is_some();
    trace(app, format!("ocr lines={} ocr_ms={ocr_ms} has_image={has_image}", lines.len()));
    let capture_frame = open_capture.unwrap_or_else(|| compute_capture_window_frame(x, y, w, h, screen.bounds));

    if lines.is_empty() {
        if generation.is_some_and(superseded) {
            return Ok(0);
        }
        if open_capture.is_some() {
            if let Some(overlay) = app.get_webview_window(OVERLAY_WINDOW) {
                if let Ok(mut slot) = state.snapshot.lock() {
                    slot.raw_blocks = Vec::new();
                    slot.original_png = original_png;
                    slot.mixed = false;
                }
                publish_view(
                    app,
                    state,
                    CaptureView {
                        blocks: Vec::new(),
                        error: None,
                        notice: None,
                        stage: CaptureStage::Done,
                        generation: view_gen,
                        revision: 1,
                        bounds: Some(OverlayBounds {
                            w: capture_frame.win.win_w,
                            h: capture_frame.win.win_h,
                        }),
                        image_rect: Some(capture_frame.image),
                        has_image,
                        target_lang: None,
                        scale: screen.scale,
                    },
                );
                let _ = overlay.set_focus();
                let actual = read_and_sync_overlay_frame(app, state, &overlay, generation).await;
                trace(
                    app,
                    format!(
                        "done gen={view_gen} select_ms={select_ms} ocr_ms={ocr_ms} blocks=0 translated=0 empty=true target_win=({:.1},{:.1},{:.1}x{:.1}) actual_win={actual:?}",
                        capture_frame.win.win_x,
                        capture_frame.win.win_y,
                        capture_frame.win.win_w,
                        capture_frame.win.win_h,
                    ),
                );
                return Ok(0);
            }
        }
        reset_capture_snapshot(state);
        return Err("选中的区域里没识别到文字。也可能是屏幕录制权限没给：系统设置 → 隐私与安全性 → 屏幕录制。".to_string());
    }

    let raw_blocks = merge_lines(&lines, screen.scale);
    let mut blocks = raw_blocks.clone();
    let mut telemetry_line = String::new();
    let mut chosen_code: Option<String> = None;
    let mut is_mixed = false;

    if !generation.is_some_and(superseded) {
        if let Ok(mut slot) = state.snapshot.lock() {
            slot.original_png = original_png.clone();
        }
    }

    let initial_seq = state.translate_seq.load(Ordering::SeqCst);

    // 翻译失败也把原文盖上去，至少让用户看到识别结果；
    // 但失败原因必须一起交给覆盖层，不能让原文冒充译文。
    let (failure, notice) = match choose_target_with_mode(&mut blocks, load_pref(app)) {
        Some((target, direction, mixed)) => {
            is_mixed = mixed;
            chosen_code = Some(target.code.to_string());
            if generation.is_some_and(superseded) {
                return Ok(0);
            }
            if let Ok(mut slot) = state.snapshot.lock() {
                slot.raw_blocks = raw_blocks.clone();
                slot.original_png = original_png.clone();
                slot.mixed = mixed;
            }
            let preview_ctx = open_capture.map(|cf| {
                let bounds = OverlayBounds {
                    w: cf.win.win_w,
                    h: cf.win.win_h,
                };
                (blocks.clone(), bounds)
            });
            if let Some((ref preview_base, preview_bounds)) = preview_ctx {
                publish_view(
                    app,
                    state,
                    CaptureView {
                        blocks: preview_base.clone(),
                        error: None,
                        notice: notice.clone(),
                        stage: CaptureStage::Translating,
                        generation: view_gen,
                        revision: 1,
                        bounds: Some(preview_bounds),
                        image_rect: Some(capture_frame.image),
                        has_image,
                        target_lang: chosen_code.clone(),
                        scale: screen.scale,
                    },
                );
            }
            let tr_started = std::time::Instant::now();
            let translated = translate_blocks(
                app,
                state,
                preview_ctx.as_ref().map(|(base, bounds)| (base.as_slice(), *bounds)),
                Some(capture_frame.image),
                has_image,
                screen.scale,
                &mut blocks,
                target,
                direction,
                mixed,
                generation,
                Some((initial_seq, 1)),
            )
            .await;
            let translate_ms = tr_started.elapsed().as_millis();
            match &translated {
                Ok(stats) => {
                    telemetry_line = format!(
                        "translate_ms={translate_ms} ttft_ms={:?} reasoning_chunks={} requests={} retries={} failed={}",
                        stats.ttft_ms, stats.reasoning_chunks, stats.requests, stats.retries, stats.failed
                    );
                }
                Err(err) => {
                    eprintln!("[sense] 截图翻译失败：{err}");
                    telemetry_line = format!("translate_ms={translate_ms} err=true");
                }
            }
            settle(translated.map(|stats| stats.notice), notice)
        }
        // 识别出来的全是数字、符号：没什么可译的，也要说一声
        None => (Some("选区里没有可翻译的文字（只识别出数字或符号）".to_string()), notice),
    };

    if generation.is_some_and(superseded) || state.translate_seq.load(Ordering::SeqCst) != initial_seq {
        return Ok(0);
    }

    if let Ok(mut slot) = state.snapshot.lock() {
        slot.raw_blocks = raw_blocks;
        slot.original_png = original_png;
        slot.mixed = is_mixed;
    }

    let done_summary = format!(
        "done gen={view_gen} select_ms={select_ms} ocr_ms={ocr_ms} mixed={is_mixed} target={chosen_code:?} {telemetry_line} blocks={} translated={} unchanged={} error={:?} notice={:?} target_win=({:.1},{:.1},{:.1}x{:.1}) image_rect=({:.1},{:.1},{:.1}x{:.1})",
        blocks.len(),
        blocks.iter().filter(|block| block.translated).count(),
        blocks.iter().filter(|block| block.unchanged).count(),
        failure,
        notice,
        capture_frame.win.win_x,
        capture_frame.win.win_y,
        capture_frame.win.win_w,
        capture_frame.win.win_h,
        capture_frame.image.x,
        capture_frame.image.y,
        capture_frame.image.w,
        capture_frame.image.h,
    );

    let final_view = CaptureView {
        blocks: blocks.clone(),
        error: failure,
        notice,
        stage: CaptureStage::Done,
        generation: view_gen,
        revision: 1,
        bounds: Some(OverlayBounds {
            w: capture_frame.win.win_w,
            h: capture_frame.win.win_h,
        }),
        image_rect: Some(capture_frame.image),
        has_image,
        target_lang: chosen_code,
        scale: screen.scale,
    };

    if open_capture.is_some() {
        if let Some(overlay) = app.get_webview_window(OVERLAY_WINDOW) {
            publish_view(app, state, final_view);
            let _ = overlay.set_focus();
            let actual = read_and_sync_overlay_frame(app, state, &overlay, generation).await;
            trace(app, format!("{done_summary} actual_win={actual:?}"));
            return Ok(blocks.len());
        }
    }

    // 旧的译文窗口还没关干净时 label 会撞车（开发钩子和并发都可能走到这里）；关窗要 await，
    // 所以回来之后再检查一次，检查之后到建窗之间没有 await
    close_overlay_and_wait(app).await;
    if generation.is_some_and(superseded) {
        return Ok(0);
    }

    publish_view(app, state, final_view);
    let overlay = open_overlay_window_tracked(
        app,
        state,
        capture_frame.win.win_x,
        capture_frame.win.win_y,
        capture_frame.win.win_w,
        capture_frame.win.win_h,
    )?;
    let actual = read_and_sync_overlay_frame(app, state, &overlay, generation).await;
    trace(app, format!("{done_summary} actual_win={actual:?}"));

    Ok(blocks.len())
}

/// 仅供自动化验证（`SENSE_DEV_CAPTURE_PNG`）：把一张现成的 PNG 当作选区截图，
/// 跳过屏幕录制权限与手工拖框，走同一条 OCR → 翻译 → 覆盖层链路。
pub async fn dev_capture_png(app: &AppHandle, state: &CaptureState, source: &str) -> Result<usize, String> {
    // run_with_image 用完会删掉图片，先复制一份，别动调用方的文件
    let png = temp_png("dev-capture");
    std::fs::copy(source, &png).map_err(|err| format!("复制测试图片失败：{err}"))?;
    let (width, height) = png_size(&png)?;
    let screen = Screen::under_cursor(app);
    let placement = Placement {
        x: 120.0,
        y: 120.0,
        w: f64::from(width) / screen.scale,
        h: f64::from(height) / screen.scale,
        notice: None,
    };
    run_with_image(app, state, placement, screen, &png, None).await
}

/// 读 PNG 的宽高（IHDR 固定在第 16–24 字节，大端）。
fn png_size(path: &Path) -> Result<(u32, u32), String> {
    let bytes = std::fs::read(path).map_err(|err| format!("读取图片失败：{err}"))?;
    if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
        return Err("不是 PNG 图片".to_string());
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    Ok((width, height))
}

/// 这一次截屏是不是还是最新的一次。
fn is_current(generation: &AtomicU64, mine: u64) -> bool {
    generation.load(Ordering::SeqCst) == mine
}

/// 主屏的缩放。tao 在 macOS 上的 `cursor_position()` 返回的是「逻辑点 × 主屏缩放」，
/// 不管光标在哪块屏，换回逻辑点都要除以**主屏**的缩放。
fn primary_scale(app: &AppHandle) -> f64 {
    app.primary_monitor()
        .ok()
        .flatten()
        .map(|monitor| monitor.scale_factor())
        .unwrap_or(1.0)
}

/// 光标的逻辑坐标（屏幕点，原点在主屏左上）。`primary` 是主屏缩放，轮询时由调用方取一次传进来。
fn cursor_logical_with(app: &AppHandle, primary: f64) -> Option<(f64, f64)> {
    let position = app.cursor_position().ok()?;
    Some((position.x / primary, position.y / primary))
}

fn cursor_logical(app: &AppHandle) -> Option<(f64, f64)> {
    cursor_logical_with(app, primary_scale(app))
}

/// 点 (x, y) 在不在矩形 (左, 上, 右, 下) 里。
fn rect_contains(rect: (f64, f64, f64, f64), x: f64, y: f64) -> bool {
    let (left, top, right, bottom) = rect;
    x >= left && x < right && y >= top && y < bottom
}

/// 光标所在的那块屏幕，以及它的逻辑坐标范围：(左, 上, 右, 下)。
///
/// 不能用 `monitor_from_point(cursor_position())`：它拿 CoreGraphics 的逻辑范围去比较，
/// 而 `cursor_position()` 已经乘过主屏缩放。Retina 主屏上光标稍微往右下走一点就「不在任何屏幕里」，
/// 缩放退回 1.0，覆盖层的位置和大小都翻倍。这里先把光标换回逻辑点，再按各屏的逻辑范围找。
fn monitor_under_cursor(app: &AppHandle) -> Option<(tauri::Monitor, (f64, f64, f64, f64))> {
    let (x, y) = cursor_logical(app)?;
    for monitor in app.available_monitors().ok()? {
        let scale = monitor.scale_factor();
        let origin = monitor.position().to_logical::<f64>(scale);
        let size = monitor.size().to_logical::<f64>(scale);
        let rect = (origin.x, origin.y, origin.x + size.width, origin.y + size.height);
        if rect_contains(rect, x, y) {
            return Some((monitor, rect));
        }
    }
    None
}

/// 窗口 (x, y, w, h) 要挪多少才能完全落在屏幕里：正数往左/往上挪，负数往右/往下挪。
/// 比屏幕还大放不下时，优先贴住左上边。
#[cfg(test)]
fn shift_into(x: f64, y: f64, w: f64, h: f64, bounds: (f64, f64, f64, f64)) -> (f64, f64) {
    let (left, top, right, bottom) = bounds;
    let fitted_x = x.min(right - w).max(left);
    let fitted_y = y.min(bottom - h).max(top);
    (x - fitted_x, y - fitted_y)
}

/// 找到 OCR sidecar：打包后在主程序旁边，dev 时在 src-tauri/binaries/。
fn ocr_binary() -> Result<PathBuf, String> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("sense-ocr");
            if sibling.exists() {
                return Ok(sibling);
            }
        }
    }

    let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("binaries");
    pick_dev_sidecar(&manifest, std::env::consts::ARCH)
        .ok_or_else(|| "找不到 OCR 组件（sense-ocr），重新构建一次应用".to_string())
}

/// 在开发目录（src-tauri/binaries/）里挑辅助程序。
///
/// 发布时两种芯片的产物都会编出来放在这里：先认和当前进程同芯片的那份（`sense-ocr-<arch>-apple-darwin`）。
/// 否则 `read_dir` 的顺序决定跑哪一份——在 Apple 芯片上挑到 Intel 的那份要靠 Rosetta，
/// 识别结果还和原生的不完全一样，开发和测试都会变得时好时坏。
/// 没有同芯片的那份时退回老办法：名字以 `sense-ocr` 开头的第一个（按名字排序，结果固定；占位脚本也算）。
fn pick_dev_sidecar(dir: &Path, arch: &str) -> Option<PathBuf> {
    let own = dir.join(format!("sense-ocr-{arch}-apple-darwin"));
    if own.exists() {
        return Some(own);
    }
    let mut candidates: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("sense-ocr"))
        })
        .collect();
    candidates.sort();
    candidates.into_iter().next()
}

/// OCR 子进程最多跑这么久，超时就杀掉并如实报错：一直卡着的话，这次截屏会悄无声息地没有下文。
///
/// 辅助程序对每张图做两遍识别，中文的大图更慢：5120×2880 的密集中文页在 M4 上要 12 秒左右，慢两倍多的机器就逼近 30 秒了，
/// 所以放宽到 60 秒——这个上限防的是卡死，不是慢。前两遍没读明白的图（日文、韩文、阿拉伯文、泰文……）还要补第三遍，
/// 但前两遍已经花了 20 秒以上时辅助程序自己就不补了（`canAffordAutomaticPass`）；第三遍与前两遍里较慢的那遍差不多贵，所以最坏约 20 + 20 秒，仍在这个上限之内。
const OCR_TIMEOUT: Duration = Duration::from_secs(60);

/// 跑一个子进程，带超时；返回 (是否成功退出, stdout, stderr)。
///
/// 管道放到线程里读：子进程输出多了会把管道写满，不读它就永远退不出来；
/// 超时就杀掉并回收，不留僵尸进程。
fn run_with_timeout(mut command: Command, timeout: Duration) -> Result<(bool, Vec<u8>, Vec<u8>), String> {
    use std::io::Read;
    use std::process::Stdio;

    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("启动失败：{err}"))?;

    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();
    let out_reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(pipe) = stdout.as_mut() {
            let _ = pipe.read_to_end(&mut buffer);
        }
        buffer
    });
    let err_reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        if let Some(pipe) = stderr.as_mut() {
            let _ = pipe.read_to_end(&mut buffer);
        }
        buffer
    });

    let started = std::time::Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("超过 {} 秒没有结果，已中止", timeout.as_secs_f32()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("等待失败：{err}"));
            }
        }
    };

    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    Ok((status.success(), stdout, stderr))
}

fn run_ocr(png: &Path) -> Result<Vec<OcrLine>, String> {
    let binary = ocr_binary()?;
    let mut command = Command::new(&binary);
    command.arg(png);
    let (ok, stdout, stderr) = run_with_timeout(command, OCR_TIMEOUT).map_err(|err| format!("OCR {err}"))?;
    if !ok {
        let message = String::from_utf8_lossy(&stderr).trim().to_string();
        // 崩溃时往往一个字都没有：别让界面显示一个空的「识别失败：」
        return Err(if message.is_empty() { "OCR 组件异常退出，没有留下错误信息".to_string() } else { message });
    }
    serde_json::from_slice::<Vec<OcrLine>>(&stdout).map_err(|err| format!("OCR 输出解析失败：{err}"))
}

/// 这个字符属于从右往左的文字（希伯来文、阿拉伯文，含它们的扩展与表现形式）。
fn is_rtl_char(ch: char) -> bool {
    matches!(ch as u32, 0x0590..=0x05FF | 0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF)
}

/// 文字是不是从右往左的：这两种文字的字母过半。数字、标点、夹在中间的拉丁字母（`Wi-Fi`、`iCloud`）不影响——
/// 阿拉伯文、希伯来文的界面里夹英文品牌名是常态，整行仍然是从右往左排的。
fn is_rtl_text(text: &str) -> bool {
    let (mut rtl, mut letters) = (0usize, 0usize);
    for ch in text.chars().filter(|ch| ch.is_alphabetic()) {
        letters += 1;
        if is_rtl_char(ch) {
            rtl += 1;
        }
    }
    letters > 0 && rtl * 2 > letters
}

/// 一行已经把话说完了的末尾字符：英文那套「明显被折断」的判据靠它认出独立的两句话（终端输出、代码、列表），
/// 中文折行（`zh_wrap`）判「上一行说完了」时也先看它。
const SENTENCE_END: &str = ".!?。！？:：;；$>|/\\）)】]」』";

/// 同一段的多行合回一块。三条路，前面两条沿用以前的判据，第三条是英文硬折行：
/// - 英文那套：行高接近、竖直间隙小、同列，并且上一行以逗号 / 连字符结尾或这一行以小写字母开头（明显被折断的一句话）；
///   只和**上一块**比（顺序里挨着的）
/// - 中文折行：按版面找「同列里紧挨在上面的那一行」，上一行写满、话没说完、这一对像正文才合（见 `zh_wrap`）；
///   并进的可能是更早的一块（夹在中间的是别栏的内容）
/// - 英文硬折行：同样按版面找「同列里紧挨在上面的那一行」（见 `en_wrap`），一整段连着合；Vision 把一行拆成两段的，右半截跟着左半截走。
///   前两条没认领的行才轮到它；不含 CJK 字符（汉字、假名、谚文、全角形式）的行只会被第一条和第三条认领，含 CJK 字符的行只会被前两条认领。
///   阿拉伯文、泰文、西里尔字母的行也不含 CJK 字符，所以可能被第三条认领；英文硬折行判据本身要求行里至少有 3 个 ASCII 字母（见 `en_wrap`），纯阿拉伯文 / 泰文的行通常不满足，夹着拉丁词的才有可能。
///   第一条只看「上一块」的几何：上一块被第三条并成了更高的一块以后，它认不出这一行了（HEAD 合并过的行对里有 1.7% 因此不再同块，见 CHANGELOG）
fn merge_lines(lines: &[OcrLine], scale: f64) -> Vec<Block> {
    let mut sorted: Vec<&OcrLine> = lines.iter().filter(|line| !line.text.trim().is_empty()).collect();
    // `total_cmp`：y 是 NaN 时 `partial_cmp(..).unwrap_or(Equal)` 不是全序，标准库的排序会 panic；有限数上两者排出来一样
    sorted.sort_by(|a, b| a.y.total_cmp(&b.y));

    // 中文折行：每一行应当并进哪一行（下标对的是 `sorted`）
    let zh_links = {
        let geometry: Vec<zh_wrap::LineGeo> = sorted
            .iter()
            .map(|line| zh_wrap::LineGeo { x: line.x / scale, y: line.y / scale, w: line.w / scale, h: line.h / scale, text: line.text.trim(), fg: rgb_triple(line.fg.as_ref()) })
            .collect();
        zh_wrap::wrap_links(&geometry)
    };

    // 英文硬折行：每一行应当并进哪一行、哪些行只是同一视觉行的右半截（下标同样对的是 `sorted`）
    let en = {
        let geometry: Vec<en_wrap::EnGeo> = sorted
            .iter()
            .map(|line| {
                let words = line.words.iter().filter(|word| word.w.is_finite() && word.w > 0.0);
                en_wrap::EnGeo {
                    x: line.x / scale,
                    y: line.y / scale,
                    w: line.w / scale,
                    h: line.h / scale,
                    text: line.text.trim(),
                    fg: rgb_triple(line.fg.as_ref()),
                    first_word: line.words.first().filter(|word| word.w.is_finite() && word.w > 0.0).map(|word| word.w / scale),
                    word_chars: words.clone().map(|word| word.t.chars().count()).sum(),
                    word_width: words.map(|word| word.w / scale).sum(),
                }
            })
            .collect();
        en_wrap::wrap_links(&geometry)
    };

    // 处理顺序：按 y 从小到大；同一视觉行的右半截紧跟在左半截后面（它的 y 可能比左半截还小，不能先处理）
    let order = {
        let mut rest: Vec<Vec<usize>> = vec![Vec::new(); sorted.len()];
        for (k, head) in en.fragment_of.iter().enumerate() {
            if let Some(head) = head {
                rest[*head].push(k);
            }
        }
        let mut order = Vec::with_capacity(sorted.len());
        for k in 0..sorted.len() {
            if en.fragment_of[k].is_some() {
                continue;
            }
            order.push(k);
            let mut tail = std::mem::take(&mut rest[k]);
            tail.sort_by(|a, b| sorted[*a].x.total_cmp(&sorted[*b].x));
            order.extend(tail);
        }
        order
    };

    let mut blocks: Vec<Block> = Vec::new();
    // `sorted` 里每一行落进了哪一块：折行并进的是「同列上一行」所在的块，不一定是最后一块
    let mut block_of: Vec<usize> = vec![usize::MAX; sorted.len()];
    for index in order {
        let line = sorted[index];
        let (x, y, w, h) = (line.x / scale, line.y / scale, line.w / scale, line.h / scale);
        let text = line.text.trim().to_string();
        let ink = scaled_rect(line.ink, scale);
        let cover = scaled_rect(line.cover, scale);
        let room = line.room.filter(|value| value.is_finite() && *value >= 0.0).map(|value| value / scale);
        let room_left = line.room_left.filter(|value| value.is_finite() && *value >= 0.0).map(|value| value / scale);
        let words = || {
            line.words
                .iter()
                .filter(|word| word.w.is_finite() && word.w > 0.0)
                .map(|word| Word { t: word.t.clone(), w: word.w / scale })
                .collect::<Vec<_>>()
        };

        // 英文那套：和上一块比（同一视觉行的右半截不走这一条：它跟着左半截）
        let joins_last = en.fragment_of[index].is_none()
            && blocks.last().is_some_and(|last| {
            let same_column = x >= last.x - last.w * 0.35 && x <= last.x + last.w * 0.35;
            let gap = y - (last.y + last.h);
            let close_enough = gap >= -2.0 && gap < last.h * 0.55;
            let similar_height = (h - last.h).abs() < last.h.max(h) * 0.4;
            // 关键：只合并「明显是被折断的一句话」。
            // 终端输出、代码、列表里相邻两行是两句独立的话，合起来反而翻错。
            let previous = last.text.trim_end();
            let ends_open = previous.ends_with(',')
                || previous.ends_with('，')
                || previous.ends_with('-')
                || previous.ends_with('—');
            let ends_sentence = previous.chars().last().map(|ch| SENTENCE_END.contains(ch)).unwrap_or(true);
            let starts_lower = text
                .chars()
                .next()
                .map(|ch| ch.is_lowercase())
                .unwrap_or(false);
            let wraps = !ends_sentence && (ends_open || starts_lower);

            same_column && close_enough && similar_height && wraps
        });
        // 并进的块：右半截跟着左半截；其次英文老路（上一块）；其次中文折行、英文硬折行（「同列上一行」所在的块）。
        // 「同列上一行」通常排在前面、已经有块了；但一条视觉行被拆成高度逐段变大的几段、紧接着又有一行比它们都高时，
        // 「上一行」的行头可能排在这一行后面——还没处理就当没连上（这一行自己起一块），不能越界（评审 A 构造出过）
        let assigned = |line: usize| Some(block_of[line]).filter(|block| *block != usize::MAX);
        let target = if let Some(head) = en.fragment_of[index] {
            assigned(head)
        } else if joins_last {
            Some(blocks.len() - 1)
        } else {
            zh_links[index].or(en.wraps[index]).and_then(assigned)
        };

        if let Some(position) = target {
            let last = &mut blocks[position];
            let right = (last.x + last.w).max(x + w);
            let bottom = (last.y + last.h).max(y + h);
            last.x = last.x.min(x);
            last.y = last.y.min(y);
            last.w = right - last.x;
            last.h = bottom - last.y;
            last.line_h = last.line_h.max(h);
            last.text = zh_wrap::join_lines(&last.text, &text);
            last.lines += 1;
            last.words.extend(words());
            // 一段里各行的底色、字色是同一套：沿用第一行的，第一行没采到就用后面行的。
            // 笔画包围盒 / 遮盖范围取并集——但任何一行缺了就整块不给：只剩部分行的框，前端会按它错位一行、漏盖另一行；
            // 不给的话前端退回按 Vision 的框盖。右边的空白取各行里最窄的（没量到的行不参与）
            if last.bg.is_none() {
                last.bg = rgb_hex(line.bg.as_ref());
            }
            if last.fg.is_none() {
                last.fg = rgb_hex(line.fg.as_ref());
            }
            last.ink = union_all(last.ink, ink);
            last.cover = union_all(last.cover, cover);
            last.room = min_known(last.room, room);
            last.room_left = min_known(last.room_left, room_left);
            block_of[index] = position;
            continue;
        }

        block_of[index] = blocks.len();
        blocks.push(Block {
            rtl: is_rtl_text(&text),
            target_rtl: false,
            text,
            x,
            y,
            w,
            h,
            line_h: h,
            translated: false,
            unchanged: false,
            lines: 1,
            bg: rgb_hex(line.bg.as_ref()),
            fg: rgb_hex(line.fg.as_ref()),
            ink,
            cover,
            room,
            room_left,
            words: words(),
        });
    }

    blocks
}

/// 目标语言：整页识别出的文字合起来判原文语言，再按偏好取舍（规则见 `lang.rs`）。
///
/// 偏好是 `auto` 时，中文、英文页面的方向与以前完全一致：中文为主译成英文，否则译成中文
/// （以前直接拒绝的日文、韩文、俄文页面，现在也默认译成中文）；
/// 手选了别的语言就译成它（原文本身就是那种语言时退回默认）。
/// 一个字母都没有（只有数字、符号）返回 None，没什么可译的。
///
/// 能不能把图里的字读出来是 OCR 的事（`tools/ocr.swift`），不是翻译这边的：拉丁字母、西里尔字母的页面（法、德、西、葡、意、荷、波、土、印尼、越南、俄、乌克兰）
/// 前两遍就读得出来，日文假名、韩文、阿拉伯文、泰文靠补的第三遍（自动识别语言）；希伯来文、印地文、希腊文 Vision 不支持，读出来是乱码。
#[cfg(test)]
fn capture_target(blocks: &[Block], pref: &str) -> Option<&'static Lang> {
    capture_plan(blocks, pref).map(|(target, _)| target)
}

/// 定目标语言和对齐粗检的方向（`capture_plan`），并把目标语言的书写方向记到每一块上（`set_target_direction`）：覆盖层靠它给译文定方向。
/// 正式流程（`run_with_image`）和测试都走这一个入口，两步不会被拆开。
#[cfg(test)]
fn choose_target(blocks: &mut [Block], pref: &str) -> Option<(&'static Lang, protocol::Direction)> {
    choose_target_with_mode(blocks, pref).map(|(target, direction, _)| (target, direction))
}

fn choose_target_with_mode(
    blocks: &mut [Block],
    pref: &str,
) -> Option<(&'static Lang, protocol::Direction, bool)> {
    let (target, direction, mixed) = capture_plan_with_mode(blocks, pref)?;
    set_target_direction(blocks, target);
    Some((target, direction, mixed))
}

fn contains_han(text: &str) -> bool {
    text.chars().any(|ch| {
        matches!(
            ch as u32,
            0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF | 0x20000..=0x2A6DF
        )
    })
}

fn is_cjk_or_fullwidth(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3000..=0x303F
            | 0x3040..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFFEF
    ) || matches!(ch, '“' | '”' | '‘' | '’' | '—' | '…' | '·')
}

fn split_cjk_boundary_tokens(text: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start: Option<usize> = None;
    let mut prev_cjk = false;
    for (idx, ch) in text.char_indices() {
        if ch.is_whitespace() {
            if let Some(s) = start.take() {
                tokens.push(&text[s..idx]);
            }
            continue;
        }
        let cjk = is_cjk_or_fullwidth(ch);
        match start {
            Some(s) if prev_cjk != cjk => {
                tokens.push(&text[s..idx]);
                start = Some(idx);
                prev_cjk = cjk;
            }
            None => {
                start = Some(idx);
                prev_cjk = cjk;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        tokens.push(&text[s..]);
    }
    tokens
}

fn is_modifier_or_key_part(part: &str) -> bool {
    let lower = part.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "ctrl"
            | "control"
            | "cmd"
            | "command"
            | "alt"
            | "opt"
            | "option"
            | "shift"
            | "meta"
            | "super"
            | "win"
            | "fn"
            | "tab"
            | "esc"
            | "escape"
            | "enter"
            | "return"
            | "space"
            | "backspace"
            | "del"
            | "delete"
            | "up"
            | "down"
            | "left"
            | "right"
            | "pgup"
            | "pgdn"
            | "home"
            | "end"
    ) {
        return true;
    }
    if let Some(rest) = lower.strip_prefix('f') {
        if let Ok(n) = rest.parse::<u8>() {
            return (1..=12).contains(&n);
        }
    }
    false
}

fn is_shortcut_line(trimmed: &str) -> bool {
    let has_plus = trimmed.contains('+');
    let has_mac_glyph = trimmed
        .chars()
        .any(|c| matches!(c, '⌘' | '⌥' | '⌃' | '⇧' | '⌫' | '⏎' | '⇥' | '⎋'));
    if !has_plus && !has_mac_glyph {
        return false;
    }
    let mut parts: Vec<&str> = Vec::new();
    for raw in trimmed.split_whitespace() {
        for seg in raw.split('+') {
            if !seg.is_empty() {
                parts.push(seg);
            }
        }
    }
    if parts.is_empty() {
        return false;
    }
    let has_modifier = has_mac_glyph || parts.iter().any(|p| is_modifier_or_key_part(p));
    has_modifier
        && parts.iter().all(|p| {
            is_modifier_or_key_part(p)
                || p.chars().count() == 1
                || p.chars()
                    .all(|c| matches!(c, '⌘' | '⌥' | '⌃' | '⇧' | '⌫' | '⏎' | '⇥' | '⎋'))
        })
}

fn is_non_prose_whole_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() || contains_han(trimmed) {
        return trimmed.is_empty();
    }
    if let Some(rest) = trimmed.strip_prefix("$ ") {
        if !rest.trim_start().chars().next().is_some_and(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    if trimmed.starts_with("% ") || trimmed.starts_with("❯ ") {
        return true;
    }
    // 带前缀的 shell 提示符（如 `user@host:~/app$ cargo test`），排除货币代码前缀（`US$ 30`、`HK$ 50`、`A$ 10`）与紧跟数字的金额
    if let Some((lhs, rhs)) = trimmed.split_once("$ ") {
        let is_currency_prefix =
            !lhs.is_empty() && lhs.len() <= 3 && lhs.chars().all(|c| c.is_ascii_uppercase());
        let rhs_starts_digit = rhs.trim_start().chars().next().is_some_and(|c| c.is_ascii_digit());
        if !lhs.is_empty()
            && !lhs.chars().any(char::is_whitespace)
            && !is_currency_prefix
            && !rhs_starts_digit
            && !rhs.trim().is_empty()
        {
            return true;
        }
    }
    is_shortcut_line(trimmed)
}

fn trim_token_punct(mut tok: &str) -> &str {
    const START_STRIP: &[char] = &[
        ',', ';', '!', '?', '"', '\'', '(', '[', '{', '<', '`',
        '“', '‘', '（', '【', '「', '『', '《', '〈',
    ];
    const END_STRIP: &[char] = &[
        ',', ';', '!', '?', '"', '\'', ')', ']', '}', '>', '.', ':', '`',
        '”', '’', '）', '】', '」', '』', '》', '〉', '。', '，', '！', '？', '；', '：', '、',
    ];
    tok = tok.trim_start_matches(START_STRIP);
    while let Some(last) = tok.chars().last() {
        if END_STRIP.contains(&last) {
            tok = &tok[..tok.len() - last.len_utf8()];
        } else {
            break;
        }
    }
    tok
}

fn is_technical_token(tok: &str) -> bool {
    if tok.is_empty() {
        return true;
    }
    if tok
        .chars()
        .any(|c| matches!(c, '⌘' | '⌥' | '⌃' | '⇧' | '⌫' | '⏎' | '⇥' | '⎋'))
    {
        return true;
    }
    let lower = tok.to_ascii_lowercase();
    if lower == "c++"
        || lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("ftp://")
        || lower.starts_with("file://")
        || lower.starts_with("ws://")
        || lower.starts_with("wss://")
        || lower.starts_with("mailto:")
        || lower.contains("://")
        || lower.starts_with("www.")
    {
        return true;
    }
    if let Some((_, host)) = tok.split_once('@') {
        if host.contains('.') && host.chars().any(|c| c.is_ascii_alphabetic()) {
            return true;
        }
    }
    if tok.starts_with('@')
        && tok.len() >= 2
        && tok[1..]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && tok[1..].chars().any(|c| c.is_ascii_alphabetic())
    {
        return true;
    }
    let has_alnum = tok.chars().any(|c| c.is_ascii_alphanumeric());
    if has_alnum
        && (tok.starts_with('/')
            || tok.starts_with("~/")
            || tok.starts_with("./")
            || tok.starts_with("../")
            || tok.matches('/').count() >= 2
            || (tok.contains('/') && tok.contains('.'))
            || tok.contains('\\'))
    {
        return true;
    }
    if tok.starts_with("--")
        && tok.len() >= 3
        && tok[2..]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return true;
    }
    if tok.starts_with('-')
        && (2..=5).contains(&tok.len())
        && tok[1..].chars().all(|c| c.is_ascii_alphabetic())
    {
        return true;
    }
    if matches!(tok, "->" | "=>" | ">=" | "<=" | "==" | "!=" | ":=" | "+=" | "::") {
        return true;
    }
    if let Some((head, _)) = tok.split_once('(') {
        if !head.is_empty()
            && head
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == ':')
            && head.chars().any(|c| c.is_ascii_alphabetic())
        {
            return true;
        }
    }
    if (tok.contains('_') || tok.contains("::")) && tok.chars().any(|c| c.is_ascii_alphabetic()) {
        return true;
    }
    if tok.contains('.') {
        let parts: Vec<&str> = tok.split('.').collect();
        if parts.len() >= 2
            && parts.iter().all(|p| {
                !p.is_empty()
                    && p.chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ':')
            })
            && parts.iter().any(|p| p.chars().any(|c| c.is_ascii_alphabetic()))
        {
            return true;
        }
    }
    if tok.contains('+') {
        let parts: Vec<&str> = tok.split('+').collect();
        if parts.len() >= 2
            && parts
                .iter()
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
            && parts.iter().any(|p| is_modifier_or_key_part(p))
        {
            return true;
        }
    }
    tok.chars().any(|c| c.is_ascii_alphabetic()) && tok.chars().any(|c| c.is_ascii_digit())
}

fn is_all_caps_word(tok: &str) -> bool {
    tok.len() >= 2 && tok.bytes().all(|b| b.is_ascii_uppercase())
}

fn is_brand_or_acronym_word(tok: &str, adjacent_all_caps: bool) -> bool {
    if tok.len() < 2 || !tok.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    let has_lower = tok.bytes().any(|b| b.is_ascii_lowercase());
    let has_internal_upper = tok.bytes().skip(1).any(|b| b.is_ascii_uppercase());
    if has_lower && has_internal_upper {
        return true;
    }
    is_all_caps_word(tok) && !adjacent_all_caps
}

fn analyze_mixed_and_sample(blocks: &[Block]) -> (bool, String, String) {
    let raw_sample: String = blocks.iter().map(|b| b.text.as_str()).collect::<Vec<_>>().join(" ");
    let mut has_any_han = false;
    let mut block_non_tech_lines: Vec<Vec<Vec<&str>>> = Vec::with_capacity(blocks.len());
    for block in blocks {
        let mut lines_tokens = Vec::new();
        for line in block.text.lines() {
            if is_non_prose_whole_line(line) {
                continue;
            }
            let kept: Vec<&str> = split_cjk_boundary_tokens(line)
                .into_iter()
                .map(trim_token_punct)
                .filter(|t| !t.is_empty() && !is_technical_token(t))
                .collect();
            for tok in &kept {
                if contains_han(tok) {
                    has_any_han = true;
                }
            }
            if !kept.is_empty() {
                lines_tokens.push(kept);
            }
        }
        block_non_tech_lines.push(lines_tokens);
    }

    let mut clean_parts: Vec<&str> = Vec::new();
    let mut total_han = 0usize;
    let mut total_latin = 0usize;
    let mut total_other = 0usize;
    let mut foreign_blocks: Vec<(usize, usize, usize)> = Vec::new();

    for lines in &block_non_tech_lines {
        let mut block_han = 0usize;
        let mut block_latin = 0usize;
        let mut block_other = 0usize;
        let mut block_latin_words = 0usize;
        for line_toks in lines {
            for (idx, &tok) in line_toks.iter().enumerate() {
                let adj_caps = (idx > 0 && is_all_caps_word(line_toks[idx - 1]))
                    || (idx + 1 < line_toks.len() && is_all_caps_word(line_toks[idx + 1]));
                if has_any_han && is_brand_or_acronym_word(tok, adj_caps) {
                    continue;
                }
                clean_parts.push(tok);
                let c = lang::script_counts(tok);
                block_han += c.han;
                block_latin += c.latin;
                block_other += c.other;
                if c.latin >= 2 && c.han == 0 {
                    block_latin_words += 1;
                }
            }
        }
        total_han += block_han;
        total_latin += block_latin;
        total_other += block_other;
        if block_han == 0 && (block_latin > 0 || block_other > 0) {
            foreign_blocks.push((block_latin, block_other, block_latin_words));
        }
    }

    let clean_sample = clean_parts.join(" ");
    let mixed = if total_han >= 1 {
        let ratio_mixed = total_latin >= 4 && total_latin * 2 >= total_han;
        let separate_foreign = foreign_blocks.iter().any(|&(latin, other, words)| {
            other >= 2
                || (words >= 2 && latin >= 8)
                || latin >= 12
                || (latin >= 4 && total_latin * 2 >= total_han)
        });
        separate_foreign || total_other >= 4 || ratio_mixed
    } else {
        total_latin >= 4 && total_other >= 4
    };

    (mixed, clean_sample, raw_sample)
}

/// 识别截图里是否包含多种语言（尤其是中英混排、中文+日韩俄等，以及拉丁+非拉丁多语种）。
/// 注意排除纯中文界面/技术截图中独立出现的品牌名、首字母缩写、快捷键、URL、路径、命令行与单字母图标，
/// 避免把中文页面误判成混排从而在 `auto` 下倒置译回中文导致 100% 原样空转。
fn has_mixed_languages(blocks: &[Block]) -> bool {
    analyze_mixed_and_sample(blocks).0
}

#[cfg(test)]
fn capture_plan(blocks: &[Block], pref: &str) -> Option<(&'static Lang, protocol::Direction)> {
    capture_plan_with_mode(blocks, pref).map(|(target, direction, _)| (target, direction))
}

/// 目标语言、对齐粗检方向，以及是否为混排多语截图：
/// 混排截图在 `auto` 模式下结合上下文语义默认统一译成中文；手选具体语种时直接尊重用户选择；
/// 混排时不走纯中↔纯英长度比粗检，避免保留的中文块被当成错位。
fn capture_plan_with_mode(
    blocks: &[Block],
    pref: &str,
) -> Option<(&'static Lang, protocol::Direction, bool)> {
    let (mixed, clean_sample, raw_sample) = analyze_mixed_and_sample(blocks);
    if !lang::detect(&raw_sample).letters {
        return None;
    }
    let detect_sample = if lang::detect(&clean_sample).letters {
        clean_sample.as_str()
    } else {
        raw_sample.as_str()
    };
    let plan = lang::plan(detect_sample, pref);
    if !plan.source.letters {
        return None;
    }
    if mixed {
        let target = lang::lang_by_code(pref).unwrap_or_else(|| lang::lang_by_code("zh").expect("zh 语言存在"));
        return Some((target, protocol::Direction::Other, true));
    }
    let source = plan.source.lang.map(|lang| lang.code);
    let direction = match (source, plan.target.name) {
        (Some("zh"), "英文") => protocol::Direction::ToEnglish,
        (Some("en"), "中文") => protocol::Direction::ToChinese,
        _ => protocol::Direction::Other,
    };
    Some((plan.target, direction, false))
}

/// 截屏翻译的系统提示词。
///
/// 这段措辞 2026-10-31 用真实模型核对过（`deepseek-flash`，样本外页面，按页口径；预设里的 `deepseek-chat` 是它的别名，2026-11-01 又补测了 `deepseek-v4-pro`），数据在 CHANGELOG
/// 「截屏翻译：整页『译文条数对不上』改成带编号的协议」：每条带编号、模型照抄编号译回，应用按编号对齐，取代了「等长字符串数组、条数是唯一校验」的老协议。
/// 第 5 条（半句话、单个符号 / 单词也用自己的编号单独译）是在 PDF 两栏页上量出来的：没有它，模型会顺着句意把译文重新分配到
/// 各个断行上（编号对、位置错一格）；加上之后第一轮的部分失败与对齐粗检触发都明显少了，别的页面上没有变差。
/// 第 4 条「每条尽量简短」对整段验证过，没有让模型删正文（CHANGELOG「验证 · 2026-10-31 — 截屏翻译提示词」）。
/// 逐字钉在 `tests/fixtures/capture-prompt.to-{en,zh}.txt`（评测用的就是这份原文）；改措辞之前先看 CHANGELOG：
/// 完整优先、写明条数、「必须恰好 N 条」这几类改法在老协议下试过，都有代价，没采用；这里也别加「不要删减信息」之类的完整性措辞。
/// 开头那句是 tools/mock-provider.mjs 认「截屏翻译」请求的标记（MARKERS.capture），必须原样保留。
fn capture_system_prompt(target: &str) -> String {
    format!(
        "你是一位翻译，正在翻译屏幕上一段连续的文字。input 是按阅读顺序排好的 JSON 数组，\
         每个元素形如 {{\"i\":编号,\"t\":原文}}，相邻两条通常属于同一段内容。\n\n要求：\n\
         1. 先通读全部条目，理解整体在讲什么，再逐条翻译成{target}；指代、术语、语气前后保持一致。\n\
         2. 输出 JSON 数组，每个元素形如 {{\"i\":编号,\"t\":译文}}，编号照抄输入，一个编号一个元素。\
         只输出数组本身，不要解释、不要代码块。\n\
         3. 命令行、代码、变量名、路径、URL、版本号、错误码、日志级别原样保留，不要翻译。\n\
         4. 每条尽量简短，以适配原来的版面宽度。\n\
         5. 有的条目只是被折行或分栏拆开的半句话，或者只是一个符号、一个词：照样用它自己的编号单独翻译，\
         哪怕读起来不通顺，不要并进相邻的条目。"
    )
}

fn capture_system_prompt_for(target: &str, mixed: bool) -> String {
    let base = capture_system_prompt(target);
    if !mixed {
        return base;
    }
    format!(
        "{base}\n\
         6. 截图中可能同时包含多种语言：先结合整张截图的上下文语义自动识别所有语言，\
         统一准确翻译成{target}；已经自然是{target}且无需改写的完整片段可保持原样。"
    )
}

struct TranslateStats {
    notice: Option<String>,
    requests: usize,
    retries: usize,
    failed: usize,
    ttft_ms: Option<u128>,
    reasoning_chunks: usize,
}

/// 向模型问一次（支持流式渐进预览与代数取消）：返回完整的回复文本，以及是否被 max_tokens 截断。
#[allow(clippy::too_many_arguments)]
async fn ask_model(
    client: &reqwest::Client,
    provider: &provider_registry::Provider,
    key: Option<&str>,
    system: &str,
    reasoning: Option<&serde_json::Value>,
    user: String,
    cancel: Option<openai_compat::CancelCheck<'_>>,
    on_text: &mut (dyn FnMut(&str) + Send),
) -> Result<(protocol::Reply, u128, usize, usize), String> {
    let body = openai_compat::build_body(&provider.model, system, &user, 0.2, reasoning, openai_compat::MAX_TOKENS);
    let mut acc = String::new();
    let outcome = openai_compat::stream_chat_adaptive(
        client,
        provider,
        key,
        &body,
        reasoning,
        &mut |delta: &str| {
            acc.push_str(delta);
            on_text(&acc);
        },
        cancel,
    )
    .await
    .map_err(|err| err.message())?;
    if outcome.cancelled {
        return Err("已取消".to_string());
    }
    Ok((
        reply_from(outcome.text, outcome.finish_reason.as_deref()),
        outcome.first_delta_ms,
        outcome.chunks,
        outcome.reasoning_chunks,
    ))
}

/// 模型的一次回复：文本，和有没有被 max_tokens 截断（`finish_reason` 是 `length`）。
fn reply_from(text: String, finish_reason: Option<&str>) -> protocol::Reply {
    protocol::Reply { truncated: finish_reason == Some("length"), text }
}

/// 问模型的方式。
struct Delivery {
    /// 各块同时发（云端 provider）。本地模型（不要 Key 的）一次只处理一个请求：同时发只会排队超时，一块一块来
    parallel: bool,
    /// 译成什么方向：对齐粗检按它取长度比；方向传反了，会把对齐的译文当成错位；中英以外的目标不检
    to_english: protocol::Direction,
}

fn delivery(direction: protocol::Direction, requires_key: bool) -> Delivery {
    Delivery { parallel: requires_key, to_english: direction }
}

/// 翻译这一步的结果怎么落到覆盖层的两个槽：整次失败的原因，和要附的提示。
/// 一部分没译成时，那句话排在位置提示（`notice`，如果有）前面，一起说。
fn settle(translated: Result<Option<String>, String>, notice: Option<String>) -> (Option<String>, Option<String>) {
    match translated {
        Ok(None) => (None, notice),
        Ok(Some(partial)) => (
            None,
            Some(match notice {
                Some(existing) => format!("{partial}{existing}"),
                None => partial,
            }),
        ),
        Err(err) => (Some(err), notice),
    }
}

/// 一块都没译成（至少有一块、而且全失败了）才是整次失败；没有块时没东西可译，不算失败。
fn all_failed(outcome: &protocol::Outcome) -> bool {
    let total = outcome.translations.len();
    total > 0 && outcome.failed() == total
}

/// 把预览表里已译完的条目暂套到基础块副本上，供翻译尚未全部完成时先画出已完成的那几块。
fn apply_previews(blocks: &mut [Block], previews: &[Option<String>]) {
    for (block, item) in blocks.iter_mut().zip(previews) {
        let Some(text) = item else { continue };
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            block.unchanged = same_text(&block.text, trimmed);
            block.text = trimmed.to_string();
            block.translated = true;
        }
    }
}

/// 翻译整屏的块。分块并行发、流式渐进预览、按编号对齐，没译成的块保留原文：
/// - `Ok(TranslateStats { notice: None, .. })`：全部译成；
/// - `Ok(TranslateStats { notice: Some(话), .. })`：有的块没译成（原文原样留着，`translated` 仍为 false）；
/// - `Err`：一块都没译成。
#[allow(clippy::too_many_arguments)]
async fn translate_blocks(
    app: &AppHandle,
    state: &CaptureState,
    preview: Option<(&[Block], OverlayBounds)>,
    image_rect: Option<ImageRect>,
    has_image: bool,
    scale: f64,
    blocks: &mut [Block],
    target: &Lang,
    direction: protocol::Direction,
    mixed: bool,
    generation: Option<u64>,
    retranslate: Option<(u64, u64)>,
) -> Result<TranslateStats, String> {
    let provider = provider_registry::active(app)?;
    let key = if provider.requires_key {
        match secrets::get_key(&provider.id)? {
            Some(key) => Some(key),
            // 没 Key 就别发请求：发出去只会拿到 401，提示会变成误导人的「Key 无效」
            None => return Err("还没填 API Key，去「设置」里填一个".to_string()),
        }
    } else {
        None
    };

    let system = capture_system_prompt_for(target.name, mixed);
    // 上下文由「整屏一起送 + 先通读再翻」的提示词保证，不靠思维链。
    // 实测开思考要多等 2–5 秒，换来的是翻译任务里几乎看不出的提升。
    let reasoning = provider_registry::reasoning_fields(&provider.id);
    let client = crate::client_for(&provider.base_url);
    let (provider_ref, key_ref, reasoning_ref) = (&provider, key.as_deref(), reasoning.as_ref());

    let previews: Mutex<Vec<Option<String>>> = Mutex::new(vec![None; blocks.len()]);
    let last_emit: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let ttft_min: Mutex<Option<u128>> = Mutex::new(None);
    let reasoning_total = AtomicUsize::new(0);
    let view_gen = generation.unwrap_or_else(|| state.generation.load(Ordering::SeqCst));
    let view_rev = retranslate.map_or(1, |(_, rev)| rev);

    let ask = |user: String, want: Vec<usize>, allow_preview: bool| {
        let pre_ref = &previews;
        let emit_ref = &last_emit;
        let ttft_ref = &ttft_min;
        let reasoning_ref_count = &reasoning_total;
        let system_ref = &system;
        async move {
            let cancel_fn = || {
                generation.is_some_and(|g| !is_current(&state.generation, g))
                    || retranslate.is_some_and(|(seq, _)| state.translate_seq.load(Ordering::SeqCst) != seq)
            };
            if cancel_fn() {
                return Err("已取消".to_string());
            }
            let cancel: Option<openai_compat::CancelCheck<'_>> =
                generation.or(retranslate.map(|(seq, _)| seq)).map(|_| &cancel_fn as openai_compat::CancelCheck<'_>);

            let mut on_text = |acc: &str| {
                let Some((base_blocks, preview_bounds)) = preview else { return };
                if !allow_preview || cancel_fn() {
                    return;
                }
                let now = std::time::Instant::now();
                let due = emit_ref
                    .lock()
                    .map(|guard| guard.is_none_or(|prev| now.duration_since(prev) >= Duration::from_millis(60)))
                    .unwrap_or(false);
                if !due {
                    return;
                }
                let extracted = protocol::preview_entries(acc, &want);
                let map: std::collections::HashMap<usize, String> = extracted
                    .into_iter()
                    .filter(|(uid, text)| {
                        base_blocks
                            .get(*uid)
                            .is_none_or(|b| !is_untranslated_prose(&b.text, text, target.code))
                    })
                    .collect();
                let snapshot = {
                    let Ok(mut table) = pre_ref.lock() else { return };
                    let mut changed = false;
                    for &uid in &want {
                        let next = map.get(&uid).cloned();
                        if let Some(slot) = table.get_mut(uid) {
                            if *slot != next {
                                *slot = next;
                                changed = true;
                            }
                        }
                    }
                    changed.then(|| table.clone())
                };
                if let Some(table) = snapshot {
                    if cancel_fn() {
                        return;
                    }
                    if let Ok(mut guard) = emit_ref.lock() {
                        *guard = Some(now);
                    }
                    let mut partial = base_blocks.to_vec();
                    apply_previews(&mut partial, &table);
                    publish_view(
                        app,
                        state,
                        CaptureView {
                            blocks: partial,
                            error: None,
                            notice: None,
                            stage: CaptureStage::Translating,
                            generation: view_gen,
                            revision: view_rev,
                            bounds: Some(preview_bounds),
                            image_rect,
                            has_image,
                            target_lang: Some(target.code.to_string()),
                            scale,
                        },
                    );
                }
            };

            let (reply, first_delta_ms, chunks, r_chunks) =
                ask_model(client, provider_ref, key_ref, system_ref, reasoning_ref, user, cancel, &mut on_text).await?;
            reasoning_ref_count.fetch_add(r_chunks, Ordering::Relaxed);
            if chunks > 0 {
                if let Ok(mut guard) = ttft_ref.lock() {
                    *guard = Some(guard.map_or(first_delta_ms, |m| m.min(first_delta_ms)));
                }
            }
            Ok(reply)
        }
    };

    let Delivery { parallel, to_english } = delivery(direction, provider.requires_key);
    let target_code = target.code;
    let outcome = {
        let texts: Vec<&str> = blocks.iter().map(|block| block.text.as_str()).collect();
        protocol::translate_all_streaming_checked(
            &texts,
            parallel,
            to_english,
            |source, translated| is_untranslated_prose(source, translated, target_code),
            ask,
        )
        .await
    };

    let (total, failed) = (outcome.translations.len(), outcome.failed());
    let ttft_ms = ttft_min.into_inner().ok().flatten();
    let reasoning_chunks = reasoning_total.load(Ordering::Relaxed);
    trace(
        app,
        format!(
            "translate blocks={total} requests={} retries={} failed={failed} ttft_ms={ttft_ms:?} reasoning_chunks={reasoning_chunks}",
            outcome.requests, outcome.retries
        ),
    );
    let notice = failure_notice(&outcome);
    if all_failed(&outcome) {
        return Err(outcome.main_reason().map(protocol::Why::describe).unwrap_or_default());
    }
    apply_translations(blocks, outcome.translations);
    Ok(TranslateStats {
        notice,
        requests: outcome.requests,
        retries: outcome.retries,
        failed,
        ttft_ms,
        reasoning_chunks,
    })
}

/// 有的块没译成时，给覆盖层的一句话：几块、为什么、这几块是什么样（保留原文，用虚线标出）。
fn failure_notice(outcome: &protocol::Outcome) -> Option<String> {
    let failed = outcome.failed();
    if failed == 0 {
        return None;
    }
    let reason = outcome.main_reason().map(protocol::Why::describe).unwrap_or_default();
    Some(format!("有 {failed} 块没能译出：{}。那几块仍是原文，用虚线下划线标出。", reason.trim_end_matches(['。', '.'])))
}

/// 把译文套回各块。没译成的块（`Err`）和空译文保留原文（`translated` 仍为 false）；
/// 译文和原文一样（模型按提示词把命令、版本号、专有名词原样保留了）的标 `unchanged`：
/// 覆盖层不去动这样的块，原来的像素一点不改，比用另一种字体照着再画一遍更像原文。
fn apply_translations(blocks: &mut [Block], translations: Vec<Result<String, protocol::Why>>) {
    for (block, item) in blocks.iter_mut().zip(translations) {
        let Ok(text) = item else { continue };
        let text = text.trim().to_string();
        if !text.is_empty() {
            block.unchanged = same_text(&block.text, &text);
            block.text = text;
            block.translated = true;
        }
    }
}

/// 两段文字只差空白（OCR 的空格与模型的空格不一定一致）也算一样。
fn same_text(a: &str, b: &str) -> bool {
    a.split_whitespace().eq(b.split_whitespace())
}

#[derive(Default)]
struct ScriptHistogram {
    han: usize,
    kana: usize,
    hangul: usize,
    cyrillic: usize,
    arabic: usize,
    hebrew: usize,
    thai: usize,
    devanagari: usize,
    greek: usize,
    latin: usize,
    accented_latin: usize,
}

impl ScriptHistogram {
    fn non_latin_foreign(&self) -> usize {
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

fn script_histogram(text: &str) -> ScriptHistogram {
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

fn is_han_char(ch: char) -> bool {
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

/// `[R6-P1-2 / R6-P2-NUM]` 结构化纯数值/日期/时间/币种表达式，用 ×10_000 精确整数刻度比较数值、正负号、币种与年月日，
/// 彻底解决短交易条款被删成裸数字（`满一百元减二十元 → ¥20`、`不可退还二十五美元五十美分 → $25.50`、`Do not refund twenty-five dollars and fifty cents. → $25.50`）
/// 以及纯数值被改错小数点/正负号/币种/日期（`9.99%`/`$25.05`/`23.5%`/`€25.50`/`11/18/2026`/`11/28/2062`/`235%`）的问题，同时支持中/日/韩/英/法/德/西/俄/阿纯数值直译。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CurrencyUnit {
    Usd,
    Eur,
    Gbp,
    Cny,
    Jpy,
    CnyOrJpy,
    Krw,
    Hkd,
    Aud,
    Cad,
    Sgd,
    Chf,
    Rub,
    Inr,
    Brl,
    GenericDollar,
}

impl CurrencyUnit {
    /// 有向币种兼容校验（`self` 为源端币种，`target` 为译文币种）：
    /// 允许源端模糊 `$` 细化为目标端具体美元/澳元/加元/港币/新币，也允许源端明确美元 `Usd` 写成 `$`，
    /// 但严禁源端明确的非美元前缀（`A$`/`C$`/`HK$`/`S$`/澳元/加元/港币/新币）静默退化为裸 `$`。
    fn matches(self, target: Self) -> bool {
        if self == target {
            return true;
        }
        use CurrencyUnit::*;
        match (self, target) {
            (GenericDollar, Usd | Aud | Cad | Hkd | Sgd) | (Usd, GenericDollar) => true,
            (CnyOrJpy, Cny | Jpy) | (Cny | Jpy, CnyOrJpy) => true,
            _ => false,
        }
    }

    fn symmetric_compatible(self, other: Self) -> bool {
        self.matches(other) || other.matches(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SiUnit {
    Gram,
    Kilogram,
    Milligram,
    Meter,
    Centimeter,
    Millimeter,
    Kilometer,
    Liter,
    Milliliter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DurationUnit {
    Week,
    Day,
    Hour,
    Minute,
    Second,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NumericComparator {
    Exact,
    Lt,
    Le,
    Gt,
    Ge,
    /// 自然语言柔性上界（如中文 `以下`/`以内`、英文 `under`/`below`/`within`），与同向自然语言或单侧上界兼容，但严禁把数学符号 `≤` 改坏为 `<`。
    SoftLe,
    /// 自然语言柔性下界（如中文 `以上`、英文 `over`/`above`），与同向自然语言或单侧下界兼容，但严禁把数学符号 `≥` 改坏为 `>`。
    SoftGe,
    PlusMinus,
}

impl NumericComparator {
    fn matches(self, other: Self) -> bool {
        if self == other {
            return true;
        }
        use NumericComparator::*;
        matches!(
            (self, other),
            (SoftLe, Le | Lt) | (Le | Lt, SoftLe) | (SoftGe, Ge | Gt) | (Ge | Gt, SoftGe)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuantityKind {
    Plain,
    Percent,
    Currency(CurrencyUnit),
    Si(SiUnit),
    Duration(DurationUnit),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UnitDimension {
    Mass,
    Length,
    Volume,
    Duration,
}

const NUM_SCALE: i128 = 1_000_000_000;

impl QuantityKind {
    fn dimensional_factor(self) -> Option<(UnitDimension, i128)> {
        match self {
            QuantityKind::Si(SiUnit::Milligram) => Some((UnitDimension::Mass, 1)),
            QuantityKind::Si(SiUnit::Gram) => Some((UnitDimension::Mass, 1_000)),
            QuantityKind::Si(SiUnit::Kilogram) => Some((UnitDimension::Mass, 1_000_000)),
            QuantityKind::Si(SiUnit::Millimeter) => Some((UnitDimension::Length, 1)),
            QuantityKind::Si(SiUnit::Centimeter) => Some((UnitDimension::Length, 10)),
            QuantityKind::Si(SiUnit::Meter) => Some((UnitDimension::Length, 1_000)),
            QuantityKind::Si(SiUnit::Kilometer) => Some((UnitDimension::Length, 1_000_000)),
            QuantityKind::Si(SiUnit::Milliliter) => Some((UnitDimension::Volume, 1)),
            QuantityKind::Si(SiUnit::Liter) => Some((UnitDimension::Volume, 1_000)),
            QuantityKind::Duration(DurationUnit::Second) => Some((UnitDimension::Duration, 1)),
            QuantityKind::Duration(DurationUnit::Minute) => Some((UnitDimension::Duration, 60)),
            QuantityKind::Duration(DurationUnit::Hour) => Some((UnitDimension::Duration, 3_600)),
            QuantityKind::Duration(DurationUnit::Day) => Some((UnitDimension::Duration, 86_400)),
            QuantityKind::Duration(DurationUnit::Week) => Some((UnitDimension::Duration, 604_800)),
            _ => None,
        }
    }

    fn matches(self, other: Self) -> bool {
        match (self, other) {
            (QuantityKind::Plain, QuantityKind::Plain) => true,
            (QuantityKind::Percent, QuantityKind::Percent) => true,
            (QuantityKind::Currency(a), QuantityKind::Currency(b)) => a.matches(b),
            _ => match (self.dimensional_factor(), other.dimensional_factor()) {
                (Some((d1, _)), Some((d2, _))) => d1 == d2,
                _ => false,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScalarNumericExpr {
    Quantity {
        comp: NumericComparator,
        negative: bool,
        value_e9: i128,
        kind: QuantityKind,
    },
    Date {
        year: Option<u32>,
        month: u32,
        day: u32,
        ambiguous_md: bool,
    },
    YearMonth {
        year: u32,
        month: u32,
    },
    YearOnly(u32),
    Time {
        hour: u8,
        minute: u8,
        second: Option<u8>,
        pm: Option<bool>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ParsedNumericExpr {
    Single(ScalarNumericExpr),
    Range(ScalarNumericExpr, ScalarNumericExpr),
    Compound(Vec<ScalarNumericExpr>),
}

impl ScalarNumericExpr {
    fn quantity_matches(
        c1: NumericComparator,
        n1: bool,
        v1: i128,
        k1: QuantityKind,
        c2: NumericComparator,
        n2: bool,
        v2: i128,
        k2: QuantityKind,
    ) -> bool {
        if !c1.matches(c2) {
            return false;
        }
        // `±0.5%` 为双向对称容差，不区分内部负号标记
        if c1 != NumericComparator::PlusMinus && n1 != n2 {
            return false;
        }
        if !k1.matches(k2) {
            return false;
        }
        match (k1.dimensional_factor(), k2.dimensional_factor()) {
            (Some((d1, f1)), Some((d2, f2))) if d1 == d2 => {
                match (v1.checked_mul(f1), v2.checked_mul(f2)) {
                    (Some(a), Some(b)) => a == b,
                    _ => false,
                }
            }
            _ => v1 == v2,
        }
    }

    fn matches(&self, other: &Self) -> bool {
        match (*self, *other) {
            (
                ScalarNumericExpr::Quantity { comp: c1, negative: n1, value_e9: v1, kind: k1 },
                ScalarNumericExpr::Quantity { comp: c2, negative: n2, value_e9: v2, kind: k2 },
            ) => Self::quantity_matches(c1, n1, v1, k1, c2, n2, v2, k2),
            (
                ScalarNumericExpr::Date { year: y1, month: m1, day: d1, ambiguous_md: a1 },
                ScalarNumericExpr::Date { year: y2, month: m2, day: d2, ambiguous_md: a2 },
            ) => {
                let year_ok = match (y1, y2) {
                    (Some(a), Some(b)) => a == b,
                    (None, None) => true,
                    _ => false,
                };
                if !year_ok {
                    return false;
                }
                if m1 == m2 && d1 == d2 {
                    return true;
                }
                (a1 || a2) && m1 == d2 && d1 == m2
            }
            (
                ScalarNumericExpr::YearMonth { year: y1, month: m1 },
                ScalarNumericExpr::YearMonth { year: y2, month: m2 },
            ) => y1 == y2 && m1 == m2,
            (ScalarNumericExpr::YearOnly(y1), ScalarNumericExpr::YearOnly(y2)) => y1 == y2,
            (
                ScalarNumericExpr::YearOnly(y),
                ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative: false, value_e9, kind: QuantityKind::Plain },
            )
            | (
                ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative: false, value_e9, kind: QuantityKind::Plain },
                ScalarNumericExpr::YearOnly(y),
            ) => value_e9 == (y as i128) * NUM_SCALE,
            (
                ScalarNumericExpr::Time { hour: h1, minute: m1, second: s1, pm: p1 },
                ScalarNumericExpr::Time { hour: h2, minute: m2, second: s2, pm: p2 },
            ) => {
                if m1 != m2 {
                    return false;
                }
                let sec_ok = match (s1, s2) {
                    (Some(a), Some(b)) => a == b,
                    (None, None) | (Some(0), None) | (None, Some(0)) => true,
                    _ => false,
                };
                if !sec_ok {
                    return false;
                }
                let to_24 = |h: u8, pm: Option<bool>| -> Option<u8> {
                    match pm {
                        Some(true) => Some(if h == 12 { 12 } else if h < 12 { h + 12 } else { h }),
                        Some(false) => Some(if h == 12 { 0 } else { h }),
                        None => None,
                    }
                };
                // 严格按 24 小时制比对（`上午十一点四十五分` 11 == 11 匹配 `11:45`；`下午三点十五分` 15 != 3 拦截 `03:15`；`12:00` 12 != 0 拦截 `12:00 AM`）
                match (to_24(h1, p1), to_24(h2, p2)) {
                    (Some(a), Some(b)) => a == b,
                    (Some(a), None) => a == h2,
                    (None, Some(b)) => h1 == b,
                    (None, None) => h1 == h2,
                }
            }
            _ => false,
        }
    }
}

impl ParsedNumericExpr {
    fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (ParsedNumericExpr::Single(a), ParsedNumericExpr::Single(b)) => a.matches(b),
            (ParsedNumericExpr::Range(a1, b1), ParsedNumericExpr::Range(a2, b2)) => {
                a1.matches(a2) && b1.matches(b2)
            }
            (ParsedNumericExpr::Compound(a), ParsedNumericExpr::Compound(b)) => {
                a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.matches(y))
            }
            _ => false,
        }
    }
}

fn parse_ascii_decimal_e9(s: &str) -> Option<i128> {
    // 兼容所有 Unicode 空白千分位（如法语 NBSP `\u{00A0}`、NNBSP `\u{202F}`）
    let compact: String = s.chars().filter(|&c| !c.is_whitespace() && c != '_').collect();
    if compact.is_empty() {
        return None;
    }
    // 兼容欧陆逗号小数（`23,5` / `25,50` / `0,125` / `0,00315` / `1.234,56`）、欧陆多点千分位（`1.000.000`）与美式千分位逗号（`1,234.56` / `1,234,567`）
    let comma_count = compact.chars().filter(|&c| c == ',').count();
    let dot_count = compact.chars().filter(|&c| c == '.').count();
    let clean = if comma_count == 1 && dot_count == 0 {
        let pos = compact.find(',')?;
        let before = &compact[..pos];
        let after = &compact[pos + 1..];
        if before.is_empty() || after.is_empty() || !before.chars().all(|c| c.is_ascii_digit()) || !after.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        if (1..=2).contains(&after.len()) || (4..=9).contains(&after.len()) || (after.len() == 3 && before == "0") {
            format!("{before}.{after}")
        } else if after.len() == 3 && (1..=3).contains(&before.len()) {
            format!("{before}{after}")
        } else {
            return None;
        }
    } else if comma_count == 0 && dot_count >= 2 {
        let segs: Vec<&str> = compact.split('.').collect();
        if segs.len() >= 3
            && (1..=3).contains(&segs[0].len())
            && segs[0].chars().all(|c| c.is_ascii_digit())
            && segs[1..].iter().all(|p| p.len() == 3 && p.chars().all(|c| c.is_ascii_digit()))
        {
            compact.replace('.', "")
        } else {
            return None;
        }
    } else if comma_count == 1 && dot_count >= 1 && compact.rfind(',') > compact.rfind('.') {
        let pos = compact.rfind(',')?;
        let int_s = &compact[..pos];
        let frac_s = &compact[pos + 1..];
        let segs: Vec<&str> = int_s.split('.').collect();
        if segs.len() >= 2
            && (1..=3).contains(&segs[0].len())
            && segs[0].chars().all(|c| c.is_ascii_digit())
            && segs[1..].iter().all(|p| p.len() == 3 && p.chars().all(|c| c.is_ascii_digit()))
            && !frac_s.is_empty()
            && frac_s.chars().all(|c| c.is_ascii_digit())
        {
            format!("{}.{frac_s}", int_s.replace('.', ""))
        } else {
            return None;
        }
    } else if comma_count >= 1 {
        let (int_s, frac_opt) = match compact.split_once('.') {
            Some((l, r)) => (l, Some(r)),
            None => (compact.as_str(), None),
        };
        let segs: Vec<&str> = int_s.split(',').collect();
        if segs.len() >= 2
            && (1..=3).contains(&segs[0].len())
            && segs[0].chars().all(|c| c.is_ascii_digit())
            && segs[1..].iter().all(|p| p.len() == 3 && p.chars().all(|c| c.is_ascii_digit()))
        {
            match frac_opt {
                Some(f) => format!("{}.{f}", int_s.replace(',', "")),
                None => int_s.replace(',', ""),
            }
        } else {
            return None;
        }
    } else {
        compact
    };
    let mut parts = clean.split('.');
    let int_part = parts.next()?;
    let frac_part = parts.next();
    if parts.next().is_some() {
        return None;
    }
    if int_part.is_empty() || !int_part.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let int_val: i128 = int_part.parse().ok()?;
    let mut frac_e9: i128 = 0;
    if let Some(fp) = frac_part {
        if fp.is_empty() || fp.len() > 9 || !fp.chars().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let mut mult = NUM_SCALE / 10;
        for ch in fp.chars() {
            let d = (ch as u8 - b'0') as i128;
            frac_e9 += d * mult;
            mult /= 10;
        }
    }
    int_val.checked_mul(NUM_SCALE)?.checked_add(frac_e9)
}

fn cjk_digit_value(ch: char) -> Option<i128> {
    match ch {
        '0' | '零' | '〇' | '０' => Some(0),
        '1' | '一' | '壹' | '１' => Some(1),
        '2' | '二' | '两' | '兩' | '貳' | '贰' | '２' => Some(2),
        '3' | '三' | '參' | '参' | '叁' | '３' => Some(3),
        '4' | '四' | '肆' | '４' => Some(4),
        '5' | '五' | '伍' | '５' => Some(5),
        '6' | '六' | '陸' | '陆' | '６' => Some(6),
        '7' | '七' | '柒' | '７' => Some(7),
        '8' | '八' | '捌' | '８' => Some(8),
        '9' | '九' | '玖' | '９' => Some(9),
        _ => None,
    }
}

fn ascii_or_fullwidth_digit(ch: char) -> Option<i128> {
    match ch {
        '0'..='9' => Some((ch as u8 - b'0') as i128),
        '０'..='９' => Some((ch as u32 - '０' as u32) as i128),
        _ => None,
    }
}

/// 解析中文/日文汉字整数（支持逐位年份如 `二〇二六`、常规位值如 `一百二十三万四千五百六十七`、阿拉伯数字混写如 `2026` / `10万` / `25万` / `10万5000`）。
fn parse_cjk_integer(s: &str) -> Option<i128> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if s.chars().all(|c| ascii_or_fullwidth_digit(c).is_some() || c == ',') {
        let mut acc: i128 = 0;
        let mut saw = false;
        for ch in s.chars() {
            if let Some(d) = ascii_or_fullwidth_digit(ch) {
                acc = acc.checked_mul(10)?.checked_add(d)?;
                saw = true;
            }
        }
        return if saw { Some(acc) } else { None };
    }
    // 纯逐位数字（如 `二〇二六`、`二零二六`）
    if s.chars().all(|c| cjk_digit_value(c).is_some()) {
        let mut acc: i128 = 0;
        for ch in s.chars() {
            acc = acc.checked_mul(10)?.checked_add(cjk_digit_value(ch)?)?;
        }
        return Some(acc);
    }
    let chars: Vec<char> = s.chars().collect();
    let mut total: i128 = 0;
    let mut section: i128 = 0;
    let mut current: Option<i128> = None;
    let mut saw_any = false;
    let mut idx = 0usize;
    while idx < chars.len() {
        let ch = chars[idx];
        if ascii_or_fullwidth_digit(ch).is_some() {
            if current.is_some() {
                return None;
            }
            let mut run_val: i128 = 0;
            while idx < chars.len() {
                if let Some(d) = ascii_or_fullwidth_digit(chars[idx]) {
                    run_val = run_val.checked_mul(10)?.checked_add(d)?;
                    idx += 1;
                } else if chars[idx] == ',' {
                    idx += 1;
                } else {
                    break;
                }
            }
            current = Some(run_val);
            saw_any = true;
            continue;
        }
        if let Some(d) = cjk_digit_value(ch) {
            if d == 0 {
                if let Some(c) = current.take() {
                    section = section.checked_add(c)?;
                }
            } else {
                if current.is_some() {
                    return None;
                }
                current = Some(d);
            }
            saw_any = true;
            idx += 1;
        } else {
            let unit = match ch {
                '十' | '拾' => 10i128,
                '百' | '佰' => 100,
                '千' | '仟' => 1000,
                '万' | '萬' => {
                    let s_val = section.checked_add(current.take().unwrap_or(0))?;
                    let mult_val = if s_val == 0 && !saw_any { 1 } else { s_val };
                    total = total.checked_add(mult_val.checked_mul(10_000)?)?;
                    section = 0;
                    saw_any = true;
                    idx += 1;
                    continue;
                }
                '亿' | '億' => {
                    let s_val = section.checked_add(current.take().unwrap_or(0))?;
                    let mult_val = if s_val == 0 && !saw_any { 1 } else { s_val };
                    total = total.checked_add(mult_val.checked_mul(100_000_000)?)?;
                    section = 0;
                    saw_any = true;
                    idx += 1;
                    continue;
                }
                _ => return None,
            };
            let val = current.take().unwrap_or(1);
            section = section.checked_add(val.checked_mul(unit)?)?;
            saw_any = true;
            idx += 1;
        }
    }
    if !saw_any {
        return None;
    }
    total.checked_add(section)?.checked_add(current.unwrap_or(0))
}

fn parse_cjk_decimal_e9(s: &str) -> Option<i128> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(v) = parse_ascii_decimal_e9(s) {
        return Some(v);
    }
    // 支持 `<小数/阿拉伯数>(万|萬|亿|億)`（如 `2.5万`、`25万`、`10万`、`二点五万`、`1.2亿`）
    for (scale_ch, mult) in [('万', 10_000i128), ('萬', 10_000), ('亿', 100_000_000), ('億', 100_000_000)] {
        if let Some(head) = s.strip_suffix(scale_ch) {
            let head = head.trim();
            if !head.is_empty() && (parse_ascii_decimal_e9(head).is_some() || head.contains('点') || head.contains('點') || head.contains('.')) {
                if let Some(v) = parse_cjk_decimal_e9(head) {
                    return v.checked_mul(mult);
                }
            }
        }
    }
    let dot_pos = s.find('点').or_else(|| s.find('點')).or_else(|| s.find('.'));
    if let Some(pos) = dot_pos {
        let dot_len = s[pos..].chars().next()?.len_utf8();
        let int_str = &s[..pos];
        let frac_str = &s[pos + dot_len..];
        let int_val = parse_cjk_integer(int_str)?;
        if frac_str.is_empty() || frac_str.chars().count() > 9 {
            return None;
        }
        let mut frac_e9: i128 = 0;
        let mut mult = NUM_SCALE / 10;
        for ch in frac_str.chars() {
            let d = cjk_digit_value(ch)?;
            frac_e9 += d * mult;
            mult /= 10;
        }
        int_val.checked_mul(NUM_SCALE)?.checked_add(frac_e9)
    } else {
        parse_cjk_integer(s)?.checked_mul(NUM_SCALE)
    }
}

/// `[R7-P2-1]` 解析标准中文/票据大写人民币金额（如 `壹佰元整`、`壹佰贰拾叁元肆角伍分`、`二十五元五角`、`伍拾元零伍分`、`一百元正`）。
fn parse_cjk_rmb_parts_e9(s: &str) -> Option<i128> {
    let mut r = s.trim();
    if r.is_empty() {
        return None;
    }
    // 剥离尾随票据校验字 `整` / `正`（仅当紧跟在 `元`/`圆`/`圓`/`角`/`分` 之后）
    if let Some(before) = r.strip_suffix('整').or_else(|| r.strip_suffix('正')) {
        if before.ends_with(|c: char| matches!(c, '元' | '圆' | '圓' | '角' | '分')) {
            r = before;
        } else {
            return None;
        }
    }
    let mp = r.find(|c: char| matches!(c, '元' | '圆' | '圓' | '块' | '塊'))?;
    let sep_len = r[mp..].chars().next()?.len_utf8();
    let major_s = &r[..mp];
    let mut tail = r[mp + sep_len..].trim();
    let major_e9 = parse_cjk_decimal_e9(major_s)?;
    if tail.is_empty() {
        return Some(major_e9);
    }
    // 允许 `元` 与辅币之间的可选 `零` / `〇`（如 `伍拾元零伍分`）
    tail = tail.trim_start_matches(|c: char| matches!(c, '零' | '〇')).trim();
    if tail.is_empty() {
        return None;
    }
    let mut extra_e9: i128 = 0;
    let mut consumed = false;
    if let Some(jp) = tail.find('角').or_else(|| tail.find('毛')) {
        let j_len = tail[jp..].chars().next()?.len_utf8();
        let j_val = parse_cjk_integer(&tail[..jp])?;
        if !(0..10).contains(&j_val) {
            return None;
        }
        extra_e9 = extra_e9.checked_add(j_val.checked_mul(NUM_SCALE / 10)?)?;
        tail = tail[jp + j_len..].trim().trim_start_matches(|c: char| matches!(c, '零' | '〇')).trim();
        consumed = true;
    }
    if !tail.is_empty() {
        let fp = tail.find('分')?;
        let f_len = '分'.len_utf8();
        let rem_after_f = tail[fp + f_len..].trim();
        if !rem_after_f.is_empty() {
            return None;
        }
        let f_val = parse_cjk_integer(&tail[..fp])?;
        if !(0..10).contains(&f_val) {
            return None;
        }
        extra_e9 = extra_e9.checked_add(f_val.checked_mul(NUM_SCALE / 100)?)?;
        consumed = true;
    }
    if !consumed {
        return None;
    }
    major_e9.checked_add(extra_e9)
}

fn strip_symbolic_comparator(s: &str) -> (NumericComparator, &str) {
    let t = s.trim();
    for (p, c) in [
        ("<=", NumericComparator::Le),
        (">=", NumericComparator::Ge),
        ("+/-", NumericComparator::PlusMinus),
        ("+-", NumericComparator::PlusMinus),
        ("＋/－", NumericComparator::PlusMinus),
        ("≤", NumericComparator::Le),
        ("≦", NumericComparator::Le),
        ("≥", NumericComparator::Ge),
        ("≧", NumericComparator::Ge),
        ("±", NumericComparator::PlusMinus),
        ("<", NumericComparator::Lt),
        (">", NumericComparator::Gt),
    ] {
        if let Some(rest) = t.strip_prefix(p) {
            return (c, rest.trim());
        }
    }
    (NumericComparator::Exact, t)
}

fn parse_cjk_pure_expr(trimmed: &str) -> Option<ScalarNumericExpr> {
    // 1) 纯年份：`2026年` / `二〇二六年`
    if let Some(yr_s) = trimmed.strip_suffix('年') {
        if !yr_s.contains('月') && !yr_s.contains('日') {
            if let Some(y) = parse_cjk_integer(yr_s) {
                if (1900..=2200).contains(&y) {
                    return Some(ScalarNumericExpr::YearOnly(y as u32));
                }
            }
        }
    }
    // 1b) 年月：`2026年11月` / `二〇二六年十一月`
    if trimmed.contains('年') && trimmed.ends_with('月') && !trimmed.contains('日') {
        if let Some(yp) = trimmed.find('年') {
            let y = parse_cjk_integer(&trimmed[..yp])?;
            let m_str = trimmed[yp + '年'.len_utf8()..].trim_end_matches('月');
            let m = parse_cjk_integer(m_str)?;
            if (1900..=2200).contains(&y) && (1..=12).contains(&m) {
                return Some(ScalarNumericExpr::YearMonth {
                    year: y as u32,
                    month: m as u32,
                });
            }
        }
    }
    // 2) 中日文日期：`二〇二六年十一月二十八日` / `2026年11月28日` / `十一月二十八日` / `11月28日`
    if trimmed.contains('月') && (trimmed.ends_with('日') || trimmed.ends_with('号') || trimmed.ends_with('號')) {
        let body = trimmed.trim_end_matches(|c: char| matches!(c, '日' | '号' | '號'));
        let (year_opt, rest) = if let Some(yp) = body.find('年') {
            let y = parse_cjk_integer(&body[..yp])?;
            if !(1900..=2200).contains(&y) {
                return None;
            }
            (Some(y as u32), &body[yp + '年'.len_utf8()..])
        } else {
            (None, body)
        };
        let mp = rest.find('月')?;
        let m = parse_cjk_integer(&rest[..mp])?;
        let d = parse_cjk_integer(&rest[mp + '月'.len_utf8()..])?;
        if (1..=12).contains(&m) && (1..=31).contains(&d) {
            return Some(ScalarNumericExpr::Date {
                year: year_opt,
                month: m as u32,
                day: d as u32,
                ambiguous_md: false,
            });
        }
    }
    // 3) 中日文时间：`上午十一点四十五分` / `下午三点十五分` / `下午三点` / `午後3時` / `午前十時三十分`
    if trimmed.contains('点') || trimmed.contains('點') || trimmed.contains('时') || trimmed.contains('時') {
        let mut work = trimmed;
        let mut pm: Option<bool> = None;
        for (pref, is_pm) in [
            ("上午", false),
            ("早上", false),
            ("清晨", false),
            ("凌晨", false),
            ("午前", false),
            ("下午", true),
            ("晚上", true),
            ("傍晚", true),
            ("午後", true),
        ] {
            if let Some(rest) = work.strip_prefix(pref) {
                pm = Some(is_pm);
                work = rest.trim();
                break;
            }
        }
        if let Some(hp) = work.find(|c: char| matches!(c, '点' | '點' | '时' | '時')) {
            let h_sep_len = work[hp..].chars().next()?.len_utf8();
            let h_str = &work[..hp];
            let after_h = &work[hp + h_sep_len..];
            if !trimmed.contains("百分之")
                && !trimmed.contains("パーセント")
                && !trimmed.ends_with("小时")
                && !trimmed.ends_with("小時")
                && !trimmed.ends_with("時間")
                && !trimmed.ends_with("分钟")
                && !trimmed.ends_with("分鐘")
                && !trimmed.ends_with("秒钟")
                && !trimmed.ends_with("秒鐘")
            {
                if let Some(h) = parse_cjk_integer(h_str) {
                    if (0..=23).contains(&h) {
                        let min_opt: Option<(u8, Option<u8>)> = if after_h.is_empty() || after_h == "整" || after_h == "钟" || after_h == "鐘" {
                            Some((0, None))
                        } else if after_h == "半" {
                            Some((30, None))
                        } else if let Some(fp) = after_h.find('分') {
                            parse_cjk_integer(&after_h[..fp]).and_then(|m_val| {
                                if !(0..=59).contains(&m_val) {
                                    return None;
                                }
                                let rem = &after_h[fp + '分'.len_utf8()..];
                                let s_opt = if rem.is_empty() {
                                    Some(None)
                                } else if let Some(sec_s) = rem.strip_suffix('秒') {
                                    parse_cjk_integer(sec_s).and_then(|sv| {
                                        if (0..=59).contains(&sv) { Some(Some(sv as u8)) } else { None }
                                    })
                                } else {
                                    None
                                }?;
                                Some((m_val as u8, s_opt))
                            })
                        } else {
                            None
                        };
                        if let Some((minute, second)) = min_opt {
                            return Some(ScalarNumericExpr::Time {
                                hour: h as u8,
                                minute,
                                second,
                                pm,
                            });
                        }
                    }
                }
            }
        }
    }

    // 4) 比较符 + 符号 + 百分比 / 货币 / 计量 / 时长 / 纯数
    let (comp, after_comp) = strip_symbolic_comparator(trimmed);
    let mut work = after_comp;
    let mut negative = false;
    if comp != NumericComparator::PlusMinus {
        for neg in ["负", "負", "マイナス", "-", "−"] {
            if let Some(r) = work.strip_prefix(neg) {
                negative = true;
                work = r.trim();
                break;
            }
        }
        if !negative {
            for pos in ["正", "プラス", "+"] {
                if let Some(r) = work.strip_prefix(pos) {
                    work = r.trim();
                    break;
                }
            }
        }
    }
    if let Some(pct_s) = work.strip_prefix("百分之") {
        let v = parse_cjk_decimal_e9(pct_s)?;
        return Some(ScalarNumericExpr::Quantity {
            comp,
            negative,
            value_e9: v,
            kind: QuantityKind::Percent,
        });
    }
    for pct_suf in ["パーセント", "%", "％"] {
        if let Some(pct_s) = work.strip_suffix(pct_suf) {
            let v = parse_cjk_decimal_e9(pct_s)?;
            return Some(ScalarNumericExpr::Quantity {
                comp,
                negative,
                value_e9: v,
                kind: QuantityKind::Percent,
            });
        }
    }
    // 4a) 中文前缀币种优先（如 `人民币一百元` / `人民币壹佰元整` / `人民币壹佰贰拾叁元肆角伍分` / `人民币二十五元五角` / `港币五十元`）
    for (pref, unit) in [
        ("人民币", CurrencyUnit::Cny),
        ("人民幣", CurrencyUnit::Cny),
        ("港币", CurrencyUnit::Hkd),
        ("港幣", CurrencyUnit::Hkd),
    ] {
        if let Some(rest) = work.strip_prefix(pref) {
            let r = rest.trim();
            if let Some(v) = parse_cjk_rmb_parts_e9(r) {
                return Some(ScalarNumericExpr::Quantity {
                    comp,
                    negative,
                    value_e9: v,
                    kind: QuantityKind::Currency(unit),
                });
            }
            let num_s = r.trim_end_matches(|c: char| matches!(c, '元' | '圆' | '圓' | '块' | '塊' | '整' | '正'));
            if let Some(v) = parse_cjk_decimal_e9(num_s) {
                return Some(ScalarNumericExpr::Quantity {
                    comp,
                    negative,
                    value_e9: v,
                    kind: QuantityKind::Currency(unit),
                });
            }
        }
    }
    // 4b) 复式货币（含标准中文票据 `壹佰贰拾叁元肆角伍分` / `壹佰元整` 及美元/欧元/英镑辅币；不误抢 `一百日元`/`五百韩元`/`八十澳元`/`六十加元`）
    for (major, minor, unit, minor_scale) in [
        ("美元", "美分", CurrencyUnit::Usd, 100i128),
        ("美金", "美分", CurrencyUnit::Usd, 100),
        ("欧元", "欧分", CurrencyUnit::Eur, 100),
        ("歐元", "歐分", CurrencyUnit::Eur, 100),
        ("英镑", "便士", CurrencyUnit::Gbp, 100),
        ("英鎊", "便士", CurrencyUnit::Gbp, 100),
    ] {
        if let Some(mp) = work.find(major) {
            let tail = work[mp + major.len()..].trim();
            if !tail.is_empty() {
                if let Some(minor_s) = tail.strip_suffix(minor) {
                    if let (Some(major_e9), Some(minor_val)) = (
                        parse_cjk_decimal_e9(&work[..mp]),
                        parse_cjk_integer(minor_s),
                    ) {
                        if minor_val >= 0 && minor_val < minor_scale {
                            let add_e9 = minor_val.checked_mul(NUM_SCALE / minor_scale)?;
                            return Some(ScalarNumericExpr::Quantity {
                                comp,
                                negative,
                                value_e9: major_e9.checked_add(add_e9)?,
                                kind: QuantityKind::Currency(unit),
                            });
                        }
                    }
                }
            }
        }
    }
    if (work.contains('角') || work.contains('分') || work.ends_with("元整") || work.ends_with("元正") || work.ends_with("圆整") || work.ends_with("圓整"))
        && !work.contains("美元") && !work.contains("欧元") && !work.contains("歐元") && !work.contains("日元") && !work.contains("韩元") && !work.contains("澳元") && !work.contains("加元")
    {
        if let Some(v) = parse_cjk_rmb_parts_e9(work) {
            return Some(ScalarNumericExpr::Quantity {
                comp,
                negative,
                value_e9: v,
                kind: QuantityKind::Currency(CurrencyUnit::Cny),
            });
        }
    }
    // 4c) 独立辅币（如 `五十美分` → `$0.50`、`五十欧分` → `€0.50`）
    for (minor_suf, unit, scale) in [
        ("美分", CurrencyUnit::Usd, 100i128),
        ("欧分", CurrencyUnit::Eur, 100),
        ("歐分", CurrencyUnit::Eur, 100),
        ("便士", CurrencyUnit::Gbp, 100),
    ] {
        if let Some(num_s) = work.strip_suffix(minor_suf) {
            if let Some(v) = parse_cjk_decimal_e9(num_s) {
                return Some(ScalarNumericExpr::Quantity {
                    comp,
                    negative,
                    value_e9: v / scale,
                    kind: QuantityKind::Currency(unit),
                });
            }
        }
    }
    // 4d) 后缀币种（多字币种优先于单字 `元`）
    for (suf, unit) in [
        ("美元", CurrencyUnit::Usd),
        ("美金", CurrencyUnit::Usd),
        ("ドル", CurrencyUnit::Usd),
        ("欧元", CurrencyUnit::Eur),
        ("歐元", CurrencyUnit::Eur),
        ("ユーロ", CurrencyUnit::Eur),
        ("英镑", CurrencyUnit::Gbp),
        ("英鎊", CurrencyUnit::Gbp),
        ("ポンド", CurrencyUnit::Gbp),
        ("日元", CurrencyUnit::Jpy),
        ("日圓", CurrencyUnit::Jpy),
        ("円", CurrencyUnit::Jpy),
        ("人民币", CurrencyUnit::Cny),
        ("人民幣", CurrencyUnit::Cny),
        ("韩元", CurrencyUnit::Krw),
        ("韓元", CurrencyUnit::Krw),
        ("港币", CurrencyUnit::Hkd),
        ("港幣", CurrencyUnit::Hkd),
        ("澳元", CurrencyUnit::Aud),
        ("加元", CurrencyUnit::Cad),
        ("元", CurrencyUnit::CnyOrJpy),
        ("圆", CurrencyUnit::CnyOrJpy),
        ("圓", CurrencyUnit::CnyOrJpy),
        ("块", CurrencyUnit::Cny),
        ("塊", CurrencyUnit::Cny),
    ] {
        if let Some(num_s) = work.strip_suffix(suf) {
            if let Some(v) = parse_cjk_decimal_e9(num_s) {
                return Some(ScalarNumericExpr::Quantity {
                    comp,
                    negative,
                    value_e9: v,
                    kind: QuantityKind::Currency(unit),
                });
            }
        }
    }
    // 4e) 中文/日文时长单位（如 `十四天`/`两周`/`2小时`/`两小时`/`2時間`/`30分钟`/`30分`/`45秒`）
    for (suf, dur) in [
        ("个星期", DurationUnit::Week),
        ("個星期", DurationUnit::Week),
        ("个礼拜", DurationUnit::Week),
        ("個禮拜", DurationUnit::Week),
        ("星期", DurationUnit::Week),
        ("礼拜", DurationUnit::Week),
        ("禮拜", DurationUnit::Week),
        ("週間", DurationUnit::Week),
        ("周", DurationUnit::Week),
        ("週", DurationUnit::Week),
        ("天", DurationUnit::Day),
        ("日", DurationUnit::Day),
        ("小时", DurationUnit::Hour),
        ("小時", DurationUnit::Hour),
        ("時間", DurationUnit::Hour),
        ("分钟", DurationUnit::Minute),
        ("分鐘", DurationUnit::Minute),
        ("分", DurationUnit::Minute),
        ("秒钟", DurationUnit::Second),
        ("秒鐘", DurationUnit::Second),
        ("秒", DurationUnit::Second),
    ] {
        if let Some(num_s) = work.strip_suffix(suf) {
            if let Some(v) = parse_cjk_decimal_e9(num_s) {
                return Some(ScalarNumericExpr::Quantity {
                    comp,
                    negative,
                    value_e9: v,
                    kind: QuantityKind::Duration(dur),
                });
            }
        }
    }
    // 4f) 中文 SI 计量单位：`250克` / `一千五百克` / `五公斤` / `二点五升`
    for (suf, si) in [
        ("毫克", SiUnit::Milligram),
        ("千克", SiUnit::Kilogram),
        ("公斤", SiUnit::Kilogram),
        ("克", SiUnit::Gram),
        ("毫米", SiUnit::Millimeter),
        ("厘米", SiUnit::Centimeter),
        ("公里", SiUnit::Kilometer),
        ("千米", SiUnit::Kilometer),
        ("米", SiUnit::Meter),
        ("毫升", SiUnit::Milliliter),
        ("升", SiUnit::Liter),
    ] {
        if let Some(num_s) = work.strip_suffix(suf) {
            if let Some(v) = parse_cjk_decimal_e9(num_s) {
                return Some(ScalarNumericExpr::Quantity {
                    comp,
                    negative,
                    value_e9: v,
                    kind: QuantityKind::Si(si),
                });
            }
        }
    }
    if let Some(v) = parse_cjk_decimal_e9(work) {
        return Some(ScalarNumericExpr::Quantity {
            comp,
            negative,
            value_e9: v,
            kind: QuantityKind::Plain,
        });
    }
    None
}

fn parse_korean_integer(s: &str) -> Option<i128> {
    let clean: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    if clean.is_empty() {
        return None;
    }
    if clean.chars().all(|c| c.is_ascii_digit() || c == ',') {
        let d: String = clean.chars().filter(|&c| c != ',').collect();
        return d.parse::<i128>().ok();
    }
    let chars: Vec<char> = clean.chars().collect();
    let mut total: i128 = 0;
    let mut section: i128 = 0;
    let mut current: Option<i128> = None;
    let mut saw_any = false;
    let mut idx = 0usize;
    while idx < chars.len() {
        let ch = chars[idx];
        if ch.is_ascii_digit() {
            if current.is_some() {
                return None;
            }
            let mut run_val: i128 = 0;
            while idx < chars.len() {
                if chars[idx].is_ascii_digit() {
                    run_val = run_val.checked_mul(10)?.checked_add((chars[idx] as u8 - b'0') as i128)?;
                    idx += 1;
                } else if chars[idx] == ',' {
                    idx += 1;
                } else {
                    break;
                }
            }
            current = Some(run_val);
            saw_any = true;
            continue;
        }
        let d_opt = match ch {
            '영' | '공' => Some(0i128),
            '일' => Some(1),
            '이' => Some(2),
            '삼' => Some(3),
            '사' => Some(4),
            '오' => Some(5),
            '육' | '륙' => Some(6),
            '칠' => Some(7),
            '팔' => Some(8),
            '구' => Some(9),
            _ => None,
        };
        if let Some(d) = d_opt {
            if current.is_some() {
                return None;
            }
            current = Some(d);
            saw_any = true;
            idx += 1;
            continue;
        }
        match ch {
            '십' => {
                section = section.checked_add(current.take().unwrap_or(1).checked_mul(10)?)?;
                saw_any = true;
            }
            '백' => {
                section = section.checked_add(current.take().unwrap_or(1).checked_mul(100)?)?;
                saw_any = true;
            }
            '천' => {
                section = section.checked_add(current.take().unwrap_or(1).checked_mul(1000)?)?;
                saw_any = true;
            }
            '만' => {
                let sv = section.checked_add(current.take().unwrap_or(0))?;
                let mv = if sv == 0 && !saw_any { 1 } else { sv };
                total = total.checked_add(mv.checked_mul(10_000)?)?;
                section = 0;
                saw_any = true;
            }
            '억' => {
                let sv = section.checked_add(current.take().unwrap_or(0))?;
                let mv = if sv == 0 && !saw_any { 1 } else { sv };
                total = total.checked_add(mv.checked_mul(100_000_000)?)?;
                section = 0;
                saw_any = true;
            }
            _ => return None,
        }
        idx += 1;
    }
    if !saw_any {
        return None;
    }
    total.checked_add(section)?.checked_add(current.unwrap_or(0))
}

fn parse_korean_pure_expr(trimmed: &str) -> Option<ScalarNumericExpr> {
    let mut work = trimmed.trim();
    // 1) 韩语年份/年月/日期：`이천이십육년 십일월 이십팔일` / `2026년 11월 28일` / `2026년 11월` / `2026년`
    if let Some(yr_s) = work.strip_suffix('년') {
        if !yr_s.contains('월') && !yr_s.contains('일') {
            if let Some(y) = parse_korean_integer(yr_s) {
                if (1900..=2200).contains(&y) {
                    return Some(ScalarNumericExpr::YearOnly(y as u32));
                }
            }
        }
    }
    if work.contains('년') && work.ends_with('월') && !work.contains('일') {
        if let Some(yp) = work.find('년') {
            let y = parse_korean_integer(&work[..yp])?;
            let m_s = work[yp + '년'.len_utf8()..].trim_end_matches('월');
            let m = parse_korean_integer(m_s)?;
            if (1900..=2200).contains(&y) && (1..=12).contains(&m) {
                return Some(ScalarNumericExpr::YearMonth {
                    year: y as u32,
                    month: m as u32,
                });
            }
        }
    }
    if work.contains('월') && work.ends_with('일') {
        let body = work.trim_end_matches('일');
        let (year_opt, rest) = if let Some(yp) = body.find('년') {
            let y = parse_korean_integer(&body[..yp])?;
            if !(1900..=2200).contains(&y) {
                return None;
            }
            (Some(y as u32), body[yp + '년'.len_utf8()..].trim())
        } else {
            (None, body)
        };
        let mp = rest.find('월')?;
        let m = parse_korean_integer(&rest[..mp])?;
        let d = parse_korean_integer(&rest[mp + '월'.len_utf8()..])?;
        if (1..=12).contains(&m) && (1..=31).contains(&d) {
            return Some(ScalarNumericExpr::Date {
                year: year_opt,
                month: m as u32,
                day: d as u32,
                ambiguous_md: false,
            });
        }
    }
    // 1b) 韩语时钟时间：`15시` / `15시 15분` / `오후 3시 15분` / `오전 11시 45분 30초`（不误吞时长 `2시간`）
    if work.contains('시') && !work.contains("시간") {
        let mut tw = work;
        let mut pm: Option<bool> = None;
        if let Some(r) = tw.strip_prefix("오전") {
            pm = Some(false);
            tw = r.trim();
        } else if let Some(r) = tw.strip_prefix("오후") {
            pm = Some(true);
            tw = r.trim();
        }
        if let Some(sp) = tw.find('시') {
            if let Some(h) = parse_korean_integer(&tw[..sp]) {
                if (0..=23).contains(&h) {
                    let after_h = tw[sp + '시'.len_utf8()..].trim();
                    let min_opt: Option<(u8, Option<u8>)> = if after_h.is_empty() {
                        Some((0, None))
                    } else if after_h == "반" {
                        Some((30, None))
                    } else if let Some(fp) = after_h.find('분') {
                        parse_korean_integer(&after_h[..fp]).and_then(|mv| {
                            if !(0..=59).contains(&mv) {
                                return None;
                            }
                            let rem = after_h[fp + '분'.len_utf8()..].trim();
                            let s_opt = if rem.is_empty() {
                                Some(None)
                            } else if let Some(ss) = rem.strip_suffix('초') {
                                parse_korean_integer(ss).and_then(|sv| {
                                    if (0..=59).contains(&sv) { Some(Some(sv as u8)) } else { None }
                                })
                            } else {
                                None
                            }?;
                            Some((mv as u8, s_opt))
                        })
                    } else {
                        None
                    };
                    if let Some((minute, second)) = min_opt {
                        return Some(ScalarNumericExpr::Time {
                            hour: h as u8,
                            minute,
                            second,
                            pm,
                        });
                    }
                }
            }
        }
    }
    let (comp, after_comp) = strip_symbolic_comparator(work);
    work = after_comp;
    let mut negative = false;
    if comp != NumericComparator::PlusMinus {
        if let Some(r) = work.strip_prefix("마이너스").or_else(|| work.strip_prefix('-')).or_else(|| work.strip_prefix('−')) {
            negative = true;
            work = r.trim();
        } else if let Some(r) = work.strip_prefix("플러스").or_else(|| work.strip_prefix('+')) {
            work = r.trim();
        }
    }
    let parse_ko_dec = |s: &str| -> Option<i128> {
        let s = s.trim();
        if let Some(v) = parse_ascii_decimal_e9(s) {
            return Some(v);
        }
        for (sc, mult) in [('만', 10_000i128), ('억', 100_000_000)] {
            if let Some(head) = s.strip_suffix(sc) {
                if let Some(v) = parse_ascii_decimal_e9(head.trim()) {
                    return v.checked_mul(mult);
                }
            }
        }
        if let Some(p) = s.find('점') {
            let iv = parse_korean_integer(&s[..p])?;
            let fp = s[p + '점'.len_utf8()..].trim();
            if fp.is_empty() || fp.chars().count() > 9 {
                return None;
            }
            let mut fe9 = 0i128;
            let mut mult = NUM_SCALE / 10;
            for ch in fp.chars() {
                let d = parse_korean_integer(&ch.to_string())?;
                if !(0..=9).contains(&d) {
                    return None;
                }
                fe9 += d * mult;
                mult /= 10;
            }
            iv.checked_mul(NUM_SCALE)?.checked_add(fe9)
        } else {
            parse_korean_integer(s)?.checked_mul(NUM_SCALE)
        }
    };
    for (suf, kind) in [
        ("퍼센트", QuantityKind::Percent),
        ("%", QuantityKind::Percent),
        ("달러", QuantityKind::Currency(CurrencyUnit::Usd)),
        ("유로", QuantityKind::Currency(CurrencyUnit::Eur)),
        ("파운드", QuantityKind::Currency(CurrencyUnit::Gbp)),
        ("원", QuantityKind::Currency(CurrencyUnit::Krw)),
        ("엔", QuantityKind::Currency(CurrencyUnit::Jpy)),
        ("위안", QuantityKind::Currency(CurrencyUnit::Cny)),
        ("주", QuantityKind::Duration(DurationUnit::Week)),
        ("일", QuantityKind::Duration(DurationUnit::Day)),
        ("시간", QuantityKind::Duration(DurationUnit::Hour)),
        ("분", QuantityKind::Duration(DurationUnit::Minute)),
        ("초", QuantityKind::Duration(DurationUnit::Second)),
    ] {
        if let Some(num_s) = work.strip_suffix(suf) {
            if let Some(v) = parse_ko_dec(num_s) {
                return Some(ScalarNumericExpr::Quantity { comp, negative, value_e9: v, kind });
            }
        }
    }
    if let Some(v) = parse_ko_dec(work) {
        return Some(ScalarNumericExpr::Quantity { comp, negative, value_e9: v, kind: QuantityKind::Plain });
    }
    None
}

fn parse_month_name(tok: &str) -> Option<u32> {
    match tok {
        "jan" | "january" | "janvier" | "januar" | "enero" => Some(1),
        "feb" | "february" | "février" | "fevrier" | "februar" | "febrero" => Some(2),
        "mar" | "march" | "mars" | "märz" | "marz" | "marzo" => Some(3),
        "apr" | "april" | "avril" | "abril" => Some(4),
        "may" | "mai" | "mayo" => Some(5),
        "jun" | "june" | "juin" | "juni" | "junio" => Some(6),
        "jul" | "july" | "juillet" | "juli" | "julio" => Some(7),
        "aug" | "august" | "août" | "aout" | "agosto" => Some(8),
        "sep" | "sept" | "september" | "septembre" | "septiembre" => Some(9),
        "oct" | "october" | "octobre" | "oktober" | "octubre" => Some(10),
        "nov" | "november" | "novembre" | "noviembre" => Some(11),
        "dec" | "december" | "décembre" | "decembre" | "dezember" | "diciembre" => Some(12),
        _ => None,
    }
}

fn parse_ordinal_day(tok: &str) -> Option<u32> {
    if let Some(ord) = match tok {
        "first" | "1st" => Some(1),
        "second" | "2nd" => Some(2),
        "third" | "3rd" => Some(3),
        "fourth" => Some(4),
        "fifth" => Some(5),
        "sixth" => Some(6),
        "seventh" => Some(7),
        "eighth" => Some(8),
        "ninth" => Some(9),
        "tenth" => Some(10),
        "eleventh" => Some(11),
        "twelfth" => Some(12),
        "thirteenth" => Some(13),
        "fourteenth" => Some(14),
        "fifteenth" => Some(15),
        "sixteenth" => Some(16),
        "seventeenth" => Some(17),
        "eighteenth" => Some(18),
        "nineteenth" => Some(19),
        "twentieth" => Some(20),
        "twenty-first" => Some(21),
        "twenty-second" => Some(22),
        "twenty-third" => Some(23),
        "twenty-fourth" => Some(24),
        "twenty-fifth" => Some(25),
        "twenty-sixth" => Some(26),
        "twenty-seventh" => Some(27),
        "twenty-eighth" => Some(28),
        "twenty-ninth" => Some(29),
        "thirtieth" => Some(30),
        "thirty-first" => Some(31),
        _ => None,
    } {
        return Some(ord);
    }
    let clean = tok
        .trim_end_matches("st")
        .trim_end_matches("nd")
        .trim_end_matches("rd")
        .trim_end_matches("th")
        .trim_end_matches('.');
    if clean.is_empty() || !clean.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let d: u32 = clean.parse().ok()?;
    if (1..=31).contains(&d) { Some(d) } else { None }
}

/// 解析德语合写数词（如 `fünfundzwanzig` = 25、`einunddreißig` = 31、`zweihundert` = 200）。
fn parse_german_compound_number(w: &str) -> Option<i128> {
    let basic = |s: &str| -> Option<i128> {
        match s {
            "null" => Some(0),
            "ein" | "eins" | "eine" => Some(1),
            "zwei" => Some(2),
            "drei" => Some(3),
            "vier" => Some(4),
            "fünf" | "funf" => Some(5),
            "sechs" => Some(6),
            "sieben" => Some(7),
            "acht" => Some(8),
            "neun" => Some(9),
            "zehn" => Some(10),
            "elf" => Some(11),
            "zwölf" | "zwolf" => Some(12),
            "dreizehn" => Some(13),
            "vierzehn" => Some(14),
            "fünfzehn" | "funfzehn" => Some(15),
            "sechzehn" => Some(16),
            "siebzehn" => Some(17),
            "achtzehn" => Some(18),
            "neunzehn" => Some(19),
            "zwanzig" => Some(20),
            "dreißig" | "dreissig" => Some(30),
            "vierzig" => Some(40),
            "fünfzig" | "funfzig" => Some(50),
            "sechzig" => Some(60),
            "siebzig" => Some(70),
            "achtzig" => Some(80),
            "neunzig" => Some(90),
            _ => None,
        }
    };
    if let Some(v) = basic(w) {
        return Some(v);
    }
    if let Some(pos) = w.find("hundert") {
        let left = &w[..pos];
        let right = &w[pos + "hundert".len()..];
        let h_mult = if left.is_empty() { 1 } else { basic(left)? };
        if !(1..=9).contains(&h_mult) {
            return None;
        }
        let rem = if right.is_empty() { 0 } else { parse_german_compound_number(right)? };
        return Some(h_mult * 100 + rem);
    }
    if let Some(pos) = w.find("und") {
        let left = &w[..pos];
        let right = &w[pos + "und".len()..];
        let ones = basic(left)?;
        let tens = basic(right)?;
        if (1..=9).contains(&ones) && tens >= 20 && tens <= 90 && tens % 10 == 0 {
            return Some(tens + ones);
        }
    }
    None
}

/// 解析英/法/德/西拼写数词序列为整数。
fn parse_latin_word_integer(tokens: &[&str]) -> Option<i128> {
    if tokens.is_empty() {
        return None;
    }
    let mut expanded: Vec<String> = Vec::new();
    for &t in tokens {
        if t.contains('-') {
            for part in t.split('-') {
                if !part.is_empty() {
                    expanded.push(part.to_string());
                }
            }
        } else {
            expanded.push(t.to_string());
        }
    }
    let mut total: i128 = 0;
    let mut current: i128 = 0;
    let mut saw_num = false;
    let mut prev_was_zero = false;
    let mut idx = 0usize;
    while idx < expanded.len() {
        let w = expanded[idx].as_str();
        // 法语 `quatre-vingt` / `quatre-vingts`（80）
        if w == "quatre" && expanded.get(idx + 1).is_some_and(|n| n == "vingt" || n == "vingts") {
            current = current.checked_add(80)?;
            saw_num = true;
            prev_was_zero = false;
            idx += 2;
            continue;
        }
        if matches!(w, "and" | "et" | "y" | "und") {
            if !saw_num {
                return None;
            }
            idx += 1;
            continue;
        }
        if let Some(val) = match w {
            "zero" | "zéro" | "cero" | "null" => Some(0i128),
            "one" | "a" | "un" | "une" | "uno" | "una" | "ein" | "eins" => Some(1),
            "two" | "deux" | "dos" | "zwei" => Some(2),
            "three" | "trois" | "tres" | "drei" => Some(3),
            "four" | "quatre" | "cuatro" | "vier" => Some(4),
            "five" | "cinq" | "cinco" | "fünf" => Some(5),
            "six" | "seis" | "sechs" => Some(6),
            "seven" | "sept" | "siete" | "sieben" => Some(7),
            "eight" | "huit" | "ocho" | "acht" => Some(8),
            "nine" | "neuf" | "nueve" | "neun" => Some(9),
            "ten" | "dix" | "diez" | "zehn" => Some(10),
            "eleven" | "onze" | "once" | "elf" => Some(11),
            "twelve" | "douze" | "doce" | "zwölf" => Some(12),
            "thirteen" | "treize" | "trece" => Some(13),
            "fourteen" | "quatorze" | "catorce" => Some(14),
            "fifteen" | "quinze" | "quince" => Some(15),
            "sixteen" | "seize" | "dieciséis" => Some(16),
            "seventeen" | "diecisiete" => Some(17),
            "eighteen" | "dieciocho" => Some(18),
            "nineteen" | "diecinueve" => Some(19),
            "twenty" | "vingt" | "veinte" | "zwanzig" => Some(20),
            "veintiuno" => Some(21),
            "veintidós" | "veintidos" => Some(22),
            "veintitrés" | "veintitres" => Some(23),
            "veinticuatro" => Some(24),
            "veinticinco" => Some(25),
            "veintiséis" | "veintiseis" => Some(26),
            "veintisiete" => Some(27),
            "veintiocho" => Some(28),
            "veintinueve" => Some(29),
            "thirty" | "trente" | "treinta" | "dreißig" => Some(30),
            "forty" | "quarante" | "cuarenta" | "vierzig" => Some(40),
            "fifty" | "cinquante" | "cincuenta" | "fünfzig" => Some(50),
            "sixty" | "soixante" | "sesenta" | "sechzig" => Some(60),
            "seventy" | "setenta" | "siebzig" => Some(70),
            "eighty" | "ochenta" | "achtzig" => Some(80),
            "ninety" | "noventa" | "neunzig" => Some(90),
            "doscientos" => Some(200),
            "trescientos" => Some(300),
            "cuatrocientos" => Some(400),
            "quinientos" => Some(500),
            "seiscientos" => Some(600),
            "setecientos" => Some(700),
            "ochocientos" => Some(800),
            "novecientos" => Some(900),
            _ => parse_german_compound_number(w),
        } {
            current = current.checked_add(val)?;
            saw_num = true;
            prev_was_zero = val == 0;
            idx += 1;
            continue;
        }
        match w {
            "hundred" | "cent" | "cents" | "cien" | "ciento" | "hundert" => {
                let mult = if current == 0 && !prev_was_zero { 1 } else { current };
                current = mult.checked_mul(100)?;
                saw_num = true;
                prev_was_zero = false;
            }
            "thousand" | "mille" | "mil" | "tausend" => {
                let mult = if current == 0 && !prev_was_zero { 1 } else { current };
                total = total.checked_add(mult.checked_mul(1_000)?)?;
                current = 0;
                saw_num = true;
                prev_was_zero = false;
            }
            "million" | "millions" | "millón" | "millones" | "millionen" => {
                let mult = if current == 0 && !prev_was_zero { 1 } else { current };
                total = total.checked_add(mult.checked_mul(1_000_000)?)?;
                current = 0;
                saw_num = true;
                prev_was_zero = false;
            }
            "billion" | "billions" => {
                let mult = if current == 0 && !prev_was_zero { 1 } else { current };
                total = total.checked_add(mult.checked_mul(1_000_000_000)?)?;
                current = 0;
                saw_num = true;
                prev_was_zero = false;
            }
            _ => return None,
        }
        idx += 1;
    }
    if !saw_num {
        return None;
    }
    total.checked_add(current)
}

/// 解析俄语纯数值/币种/百分比表达（支持纯拼写如 `двадцать пять долларов` 与数字混写如 `25 долларов` / `23,5 процента`）。
fn parse_russian_pure_expr(trimmed: &str) -> Option<ScalarNumericExpr> {
    let low = trimmed.to_lowercase();
    let mut tokens: Vec<&str> = low
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| matches!(c, '.' | ',' | '!' | '?' | ';' | ':')))
        .filter(|w| !w.is_empty())
        .collect();
    if tokens.is_empty() {
        return None;
    }
    let mut negative = false;
    if matches!(tokens[0], "минус" | "-" | "−") {
        negative = true;
        tokens.remove(0);
    } else if matches!(tokens[0], "плюс" | "+") {
        tokens.remove(0);
    }
    if tokens.is_empty() {
        return None;
    }
    let mut kind = QuantityKind::Plain;
    if let Some(&last) = tokens.last() {
        let detected = match last {
            "процент" | "процента" | "процентов" | "%" => Some(QuantityKind::Percent),
            "доллар" | "доллара" | "долларов" => Some(QuantityKind::Currency(CurrencyUnit::Usd)),
            "евро" => Some(QuantityKind::Currency(CurrencyUnit::Eur)),
            "рубль" | "рубля" | "рублей" => Some(QuantityKind::Currency(CurrencyUnit::Rub)),
            "фунт" | "фунта" | "фунтов" => Some(QuantityKind::Currency(CurrencyUnit::Gbp)),
            "иена" | "иены" | "иен" => Some(QuantityKind::Currency(CurrencyUnit::Jpy)),
            "юань" | "юаня" | "юаней" => Some(QuantityKind::Currency(CurrencyUnit::Cny)),
            "час" | "часа" | "часов" => Some(QuantityKind::Duration(DurationUnit::Hour)),
            "минута" | "минуты" | "минут" => Some(QuantityKind::Duration(DurationUnit::Minute)),
            "секунда" | "секунды" | "секунд" => Some(QuantityKind::Duration(DurationUnit::Second)),
            _ => None,
        };
        if let Some(k) = detected {
            kind = k;
            tokens.pop();
        }
    }
    if tokens.is_empty() {
        return None;
    }
    let joined_num = tokens.join(" ");
    if let Some(v) = parse_ascii_decimal_e9(&joined_num) {
        return Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9: v, kind });
    }
    let mut total: i128 = 0;
    let mut current: i128 = 0;
    let mut saw_num = false;
    for &w in &tokens {
        let v_opt = match w {
            "ноль" | "нуль" => Some(0i128),
            "один" | "одна" | "одно" => Some(1),
            "два" | "две" => Some(2),
            "три" => Some(3),
            "четыре" => Some(4),
            "пять" => Some(5),
            "шесть" => Some(6),
            "семь" => Some(7),
            "восемь" => Some(8),
            "девять" => Some(9),
            "десять" => Some(10),
            "одиннадцать" => Some(11),
            "двенадцать" => Some(12),
            "тринадцать" => Some(13),
            "четырнадцать" => Some(14),
            "пятнадцать" => Some(15),
            "шестнадцать" => Some(16),
            "семнадцать" => Some(17),
            "восемнадцать" => Some(18),
            "девятнадцать" => Some(19),
            "двадцать" => Some(20),
            "тридцать" => Some(30),
            "сорок" => Some(40),
            "пятьдесят" => Some(50),
            "шестьдесят" => Some(60),
            "семьдесят" => Some(70),
            "восемьдесят" => Some(80),
            "девяносто" => Some(90),
            "сто" => Some(100),
            "двести" => Some(200),
            "триста" => Some(300),
            "четыреста" => Some(400),
            "пятьсот" => Some(500),
            "шестьсот" => Some(600),
            "семьсот" => Some(700),
            "восемьсот" => Some(800),
            "девятьсот" => Some(900),
            _ => None,
        };
        if let Some(v) = v_opt {
            current = current.checked_add(v)?;
            saw_num = true;
        } else if matches!(w, "тысяча" | "тысячи" | "тысяч") {
            let mult = if current == 0 { 1 } else { current };
            total = total.checked_add(mult.checked_mul(1_000)?)?;
            current = 0;
            saw_num = true;
        } else if matches!(w, "миллион" | "миллиона" | "миллионов") {
            let mult = if current == 0 { 1 } else { current };
            total = total.checked_add(mult.checked_mul(1_000_000)?)?;
            current = 0;
            saw_num = true;
        } else {
            return None;
        }
    }
    if !saw_num {
        return None;
    }
    let val = total.checked_add(current)?.checked_mul(NUM_SCALE)?;
    Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9: val, kind })
}

/// 规范化阿拉伯语字符（去除音符/叠音/鼻音符、归一艾利夫并转换东阿拉伯数字 `٠..٩`），用于纯数值词法解析。
fn normalize_arabic_word(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let u = ch as u32;
        if matches!(u, 0x064B..=0x065F | 0x0670 | 0x0640) {
            continue;
        }
        match ch {
            'أ' | 'إ' | 'آ' => out.push('ا'),
            'ى' => out.push('ي'),
            '٠'..='٩' => out.push((b'0' + (ch as u32 - '٠' as u32) as u8) as char),
            '٫' => out.push('.'),
            '٬' => out.push(','),
            _ => out.push(ch),
        }
    }
    out
}

fn parse_arabic_pure_expr(trimmed: &str) -> Option<ScalarNumericExpr> {
    let norm = normalize_arabic_word(trimmed);
    let mut tokens: Vec<String> = norm
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| matches!(c, '.' | ',' | '،' | '!' | '?' | ';' | ':')).to_string())
        .filter(|w| !w.is_empty())
        .collect();
    if tokens.is_empty() {
        return None;
    }
    let mut negative = false;
    if matches!(tokens[0].as_str(), "سالب" | "ناقص" | "-" | "−") {
        negative = true;
        tokens.remove(0);
    }
    if tokens.is_empty() {
        return None;
    }
    let mut kind = QuantityKind::Plain;
    if tokens.len() >= 2 && tokens[tokens.len() - 2] == "في" && matches!(tokens[tokens.len() - 1].as_str(), "المئة" | "المائة") {
        kind = QuantityKind::Percent;
        tokens.pop();
        tokens.pop();
    } else if let Some(last) = tokens.last().map(String::as_str) {
        let detected = match last {
            "بالمئة" | "بالمائة" | "%" | "٪" => Some(QuantityKind::Percent),
            "دولار" | "دولارا" | "دولارات" => Some(QuantityKind::Currency(CurrencyUnit::Usd)),
            "يورو" => Some(QuantityKind::Currency(CurrencyUnit::Eur)),
            "جنيه" | "جنيها" | "جنيهات" => Some(QuantityKind::Currency(CurrencyUnit::Gbp)),
            "ين" | "ينا" => Some(QuantityKind::Currency(CurrencyUnit::Jpy)),
            "يوان" | "يوانا" => Some(QuantityKind::Currency(CurrencyUnit::Cny)),
            _ => None,
        };
        if let Some(k) = detected {
            kind = k;
            tokens.pop();
        }
    }
    if tokens.is_empty() {
        return None;
    }
    let joined_num = tokens.join(" ");
    if let Some(v) = parse_ascii_decimal_e9(&joined_num) {
        return Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9: v, kind });
    }
    let mut total: i128 = 0;
    let mut current: i128 = 0;
    let mut saw_num = false;
    for raw in &tokens {
        let w = if saw_num && raw.starts_with('و') && raw.chars().count() >= 3 {
            &raw['و'.len_utf8()..]
        } else {
            raw.as_str()
        };
        if w == "و" {
            if !saw_num {
                return None;
            }
            continue;
        }
        if matches!(w, "مائة" | "مئة") {
            let mult = if current == 0 { 1 } else { current };
            current = mult.checked_mul(100)?;
            saw_num = true;
            continue;
        }
        let v_opt = match w {
            "صفر" => Some(0i128),
            "واحد" | "واحدة" | "احد" | "احدي" => Some(1),
            "اثنان" | "اثنين" | "اثنتان" | "اثنتين" | "اثنا" | "اثنتا" => Some(2),
            "ثلاث" | "ثلاثة" => Some(3),
            "اربع" | "اربعة" => Some(4),
            "خمس" | "خمسة" => Some(5),
            "ست" | "ستة" => Some(6),
            "سبع" | "سبعة" => Some(7),
            "ثمان" | "ثماني" | "ثمانية" => Some(8),
            "تسع" | "تسعة" => Some(9),
            "عشر" | "عشرة" => Some(10),
            "عشرون" | "عشرين" => Some(20),
            "ثلاثون" | "ثلاثين" => Some(30),
            "اربعون" | "اربعين" => Some(40),
            "خمسون" | "خمسين" => Some(50),
            "ستون" | "ستين" => Some(60),
            "سبعون" | "سبعين" => Some(70),
            "ثمانون" | "ثمانين" => Some(80),
            "تسعون" | "تسعين" => Some(90),
            "مئتان" | "مائتان" | "مئتين" | "مائتين" => Some(200),
            "ثلاثمائة" | "ثلاثمئة" => Some(300),
            "اربعمائة" | "اربعمئة" => Some(400),
            "خمسمائة" | "خمسمئة" => Some(500),
            "ستمائة" | "ستمئة" => Some(600),
            "سبعمائة" | "سبعمئة" => Some(700),
            "ثمانمائة" | "ثمانمئة" => Some(800),
            "تسعمائة" | "تسعمئة" => Some(900),
            _ => None,
        };
        if let Some(v) = v_opt {
            current = current.checked_add(v)?;
            saw_num = true;
        } else if matches!(w, "الف" | "الاف" | "الفين") {
            let mult = if w == "الفين" { 2 } else if current == 0 { 1 } else { current };
            total = total.checked_add(mult.checked_mul(1_000)?)?;
            current = 0;
            saw_num = true;
        } else if matches!(w, "مليون" | "ملايين") {
            let mult = if current == 0 { 1 } else { current };
            total = total.checked_add(mult.checked_mul(1_000_000)?)?;
            current = 0;
            saw_num = true;
        } else {
            return None;
        }
    }
    if !saw_num {
        return None;
    }
    let val = total.checked_add(current)?.checked_mul(NUM_SCALE)?;
    Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9: val, kind })
}

/// 解析格式化阿拉伯数字/日期/年月/时间/币种/百分比/时长，以及英/法/德/西拼写数值表达。
fn parse_formatted_or_latin_pure_expr(trimmed: &str) -> Option<ScalarNumericExpr> {
    // 1) 斜杠/短横/点号日期及年月：`2026-11-28` / `11/28/2026` / `28/11/2026` / `2026-11` / `11/2026` / `11/28`
    for sep in ['/', '-', '.'] {
        let parts: Vec<&str> = trimmed.split(sep).collect();
        if parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
            let a: u32 = parts[0].parse().ok()?;
            let b: u32 = parts[1].parse().ok()?;
            let c: u32 = parts[2].parse().ok()?;
            if parts[0].len() == 4 && (1900..=2200).contains(&a) && (1..=12).contains(&b) && (1..=31).contains(&c) {
                return Some(ScalarNumericExpr::Date { year: Some(a), month: b, day: c, ambiguous_md: false });
            }
            if parts[2].len() == 4 && (1900..=2200).contains(&c) {
                if (1..=12).contains(&a) && (1..=31).contains(&b) {
                    return Some(ScalarNumericExpr::Date { year: Some(c), month: a, day: b, ambiguous_md: b <= 12 });
                }
                if (1..=31).contains(&a) && (1..=12).contains(&b) {
                    return Some(ScalarNumericExpr::Date { year: Some(c), month: b, day: a, ambiguous_md: false });
                }
            }
        } else if parts.len() == 2 && sep != '.' && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
            let a: u32 = parts[0].parse().ok()?;
            let b: u32 = parts[1].parse().ok()?;
            if parts[0].len() == 4 && (1900..=2200).contains(&a) && (1..=12).contains(&b) {
                return Some(ScalarNumericExpr::YearMonth { year: a, month: b });
            }
            if parts[1].len() == 4 && (1900..=2200).contains(&b) && (1..=12).contains(&a) {
                return Some(ScalarNumericExpr::YearMonth { year: b, month: a });
            }
            if sep == '/' {
                if (1..=12).contains(&a) && (1..=31).contains(&b) {
                    return Some(ScalarNumericExpr::Date { year: None, month: a, day: b, ambiguous_md: b <= 12 });
                }
                if (1..=31).contains(&a) && (1..=12).contains(&b) {
                    return Some(ScalarNumericExpr::Date { year: None, month: b, day: a, ambiguous_md: false });
                }
            }
        }
    }
    // 2) 英文/欧语月份日期及年月（如 `November 28, 2026`、`Nov 28th, 2026`、`Nov 2026`、`November 2026`、`el veintiocho de noviembre de dos mil veintiséis`）
    {
        let low = trimmed.to_lowercase();
        let toks: Vec<&str> = low
            .split(|c: char| c.is_whitespace() || c == ',')
            .map(|w| w.trim_matches('.'))
            .filter(|w| !w.is_empty() && !matches!(*w, "de" | "del" | "the" | "of" | "el" | "la" | "le" | "den" | "am"))
            .collect();
        let parse_day_slice = |slice: &[&str]| -> Option<u32> {
            if slice.len() == 1 {
                if let Some(d) = parse_ordinal_day(slice[0]) {
                    return Some(d);
                }
            }
            let v = parse_latin_word_integer(slice)?;
            if (1..=31).contains(&v) { Some(v as u32) } else { None }
        };
        let parse_year_slice = |slice: &[&str]| -> Option<u32> {
            if slice.len() == 1 && slice[0].len() == 4 {
                if let Ok(y) = slice[0].parse::<u32>() {
                    if (1900..=2200).contains(&y) {
                        return Some(y);
                    }
                }
            }
            let v = parse_latin_word_integer(slice)?;
            if (1900..=2200).contains(&v) { Some(v as u32) } else { None }
        };
        if let Some(mi) = toks.iter().position(|t| parse_month_name(t).is_some()) {
            let m = parse_month_name(toks[mi])?;
            let before_m = &toks[..mi];
            let after_m = &toks[mi + 1..];
            // Case A: `Month Year` / `Month Day [Year]`
            if before_m.is_empty() && !after_m.is_empty() {
                if let Some(y) = parse_year_slice(after_m) {
                    return Some(ScalarNumericExpr::YearMonth { year: y, month: m });
                }
                if let Some(d) = parse_day_slice(after_m) {
                    return Some(ScalarNumericExpr::Date { year: None, month: m, day: d, ambiguous_md: false });
                }
                for split in 1..after_m.len() {
                    if let (Some(d), Some(y)) = (parse_day_slice(&after_m[..split]), parse_year_slice(&after_m[split..])) {
                        return Some(ScalarNumericExpr::Date { year: Some(y), month: m, day: d, ambiguous_md: false });
                    }
                }
            }
            // Case B: `Day Month [Year]`
            if !before_m.is_empty() {
                if let Some(d) = parse_day_slice(before_m) {
                    if after_m.is_empty() {
                        return Some(ScalarNumericExpr::Date { year: None, month: m, day: d, ambiguous_md: false });
                    }
                    if let Some(y) = parse_year_slice(after_m) {
                        return Some(ScalarNumericExpr::Date { year: Some(y), month: m, day: d, ambiguous_md: false });
                    }
                }
            }
        }
    }
    // 3) 时钟时间：`11:45` / `11:45 AM` / `3:15 PM` / `15:15:30` / `3 PM` / `9 AM` / `3 o'clock` / `three o'clock`
    {
        let low = trimmed.to_ascii_lowercase();
        let (time_part, pm) = if let Some(r) = low.strip_suffix("am").or_else(|| low.strip_suffix("a.m.")) {
            (r.trim(), Some(false))
        } else if let Some(r) = low.strip_suffix("pm").or_else(|| low.strip_suffix("p.m.")) {
            (r.trim(), Some(true))
        } else {
            (low.as_str(), None)
        };
        if let Some(oc_head) = time_part.strip_suffix("o'clock").or_else(|| time_part.strip_suffix("o’clock")) {
            let oc_head = oc_head.trim();
            let h_opt = if oc_head.chars().all(|c| c.is_ascii_digit()) {
                oc_head.parse::<u8>().ok()
            } else {
                let toks: Vec<&str> = oc_head.split_whitespace().collect();
                parse_latin_word_integer(&toks).and_then(|v| u8::try_from(v).ok())
            };
            if let Some(h) = h_opt {
                if (1..=12).contains(&h) {
                    return Some(ScalarNumericExpr::Time { hour: h, minute: 0, second: None, pm });
                }
            }
        }
        let parts: Vec<&str> = time_part.split(':').collect();
        if (parts.len() == 2 || parts.len() == 3) && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
            let h: u8 = parts[0].parse().ok()?;
            let m: u8 = parts[1].parse().ok()?;
            let s: Option<u8> = if parts.len() == 3 { Some(parts[2].parse().ok()?) } else { None };
            if h <= 23 && m <= 59 && s.map_or(true, |sv| sv <= 59) {
                return Some(ScalarNumericExpr::Time { hour: h, minute: m, second: s, pm });
            }
        } else if pm.is_some() && !time_part.is_empty() && time_part.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(h) = time_part.parse::<u8>() {
                if (1..=12).contains(&h) {
                    return Some(ScalarNumericExpr::Time { hour: h, minute: 0, second: None, pm });
                }
            }
        }
    }

    // 4) 阿拉伯数字 + 比较符/符号/币种/百分比/计量/时长（仅在 work_buf 自身上用 strip_prefix/strip_suffix 切片，既兼容 `'K' → 'k'` 等 Unicode 折叠，又数学上杜绝字节边界 panic）
    {
        let work_buf = trimmed.to_lowercase();
        let mut work = work_buf.as_str();
        let mut negative = false;
        let mut parens_neg = false;
        if work.starts_with('(') && work.ends_with(')') && work.len() >= 3 {
            work = work[1..work.len() - 1].trim();
            if let Some(r) = work.strip_prefix('+') {
                work = r.trim();
            } else {
                negative = true;
                parens_neg = true;
                if let Some(r) = work.strip_prefix('-').or_else(|| work.strip_prefix('−')) {
                    work = r.trim();
                }
            }
        }
        let (comp, after_comp) = strip_symbolic_comparator(work);
        work = after_comp;
        if comp == NumericComparator::PlusMinus {
            negative = false;
        } else if !parens_neg && !negative {
            if let Some(r) = work.strip_prefix('-').or_else(|| work.strip_prefix('−')) {
                negative = true;
                work = r.trim();
            } else if let Some(r) = work.strip_prefix('+') {
                work = r.trim();
            }
        }
        let mut kind = QuantityKind::Plain;
        let mut minor_div: i128 = 1;
        let pref_currencies: &[(&str, CurrencyUnit)] = &[
            ("us$", CurrencyUnit::Usd),
            ("usd", CurrencyUnit::Usd),
            ("au$", CurrencyUnit::Aud),
            ("aud", CurrencyUnit::Aud),
            ("a$", CurrencyUnit::Aud),
            ("ca$", CurrencyUnit::Cad),
            ("cad", CurrencyUnit::Cad),
            ("c$", CurrencyUnit::Cad),
            ("hk$", CurrencyUnit::Hkd),
            ("hkd", CurrencyUnit::Hkd),
            ("s$", CurrencyUnit::Sgd),
            ("sgd", CurrencyUnit::Sgd),
            ("r$", CurrencyUnit::Brl),
            ("brl", CurrencyUnit::Brl),
            ("eur", CurrencyUnit::Eur),
            ("gbp", CurrencyUnit::Gbp),
            ("cny", CurrencyUnit::Cny),
            ("rmb", CurrencyUnit::Cny),
            ("jpy", CurrencyUnit::Jpy),
            ("krw", CurrencyUnit::Krw),
            ("chf", CurrencyUnit::Chf),
            ("rub", CurrencyUnit::Rub),
            ("inr", CurrencyUnit::Inr),
            ("$", CurrencyUnit::GenericDollar),
            ("€", CurrencyUnit::Eur),
            ("£", CurrencyUnit::Gbp),
            ("¥", CurrencyUnit::CnyOrJpy),
            ("￥", CurrencyUnit::CnyOrJpy),
            ("₩", CurrencyUnit::Krw),
            ("₽", CurrencyUnit::Rub),
            ("₹", CurrencyUnit::Inr),
        ];
        for &(pref, unit) in pref_currencies {
            if let Some(rest) = work.strip_prefix(pref) {
                let rem = rest.trim();
                let sep_ok = pref.chars().any(|c| !c.is_ascii_alphabetic())
                    || rem.is_empty()
                    || !rem.chars().next().is_some_and(|c| c.is_ascii_alphabetic());
                if sep_ok && !rem.is_empty() {
                    kind = QuantityKind::Currency(unit);
                    work = rem;
                    break;
                }
            }
        }
        if !negative && comp != NumericComparator::PlusMinus {
            if let Some(r) = work.strip_prefix('-').or_else(|| work.strip_prefix('−')) {
                negative = true;
                work = r.trim();
            }
        }
        if matches!(kind, QuantityKind::Plain) {
            let suf_kinds: &[(&str, QuantityKind, i128)] = &[
                ("%", QuantityKind::Percent, 1),
                ("％", QuantityKind::Percent, 1),
                ("percent", QuantityKind::Percent, 1),
                ("pct", QuantityKind::Percent, 1),
                ("prozent", QuantityKind::Percent, 1),
                ("pour cent", QuantityKind::Percent, 1),
                ("por ciento", QuantityKind::Percent, 1),
                ("usd", QuantityKind::Currency(CurrencyUnit::Usd), 1),
                ("us dollars", QuantityKind::Currency(CurrencyUnit::Usd), 1),
                ("us dollar", QuantityKind::Currency(CurrencyUnit::Usd), 1),
                ("dollars", QuantityKind::Currency(CurrencyUnit::Usd), 1),
                ("dollar", QuantityKind::Currency(CurrencyUnit::Usd), 1),
                ("cents", QuantityKind::Currency(CurrencyUnit::Usd), 100),
                ("cent", QuantityKind::Currency(CurrencyUnit::Usd), 100),
                ("¢", QuantityKind::Currency(CurrencyUnit::Usd), 100),
                ("eur", QuantityKind::Currency(CurrencyUnit::Eur), 1),
                ("euros", QuantityKind::Currency(CurrencyUnit::Eur), 1),
                ("euro", QuantityKind::Currency(CurrencyUnit::Eur), 1),
                ("gbp", QuantityKind::Currency(CurrencyUnit::Gbp), 1),
                ("pounds", QuantityKind::Currency(CurrencyUnit::Gbp), 1),
                ("pound", QuantityKind::Currency(CurrencyUnit::Gbp), 1),
                ("jpy", QuantityKind::Currency(CurrencyUnit::Jpy), 1),
                ("yen", QuantityKind::Currency(CurrencyUnit::Jpy), 1),
                ("cny", QuantityKind::Currency(CurrencyUnit::Cny), 1),
                ("rmb", QuantityKind::Currency(CurrencyUnit::Cny), 1),
                ("yuan", QuantityKind::Currency(CurrencyUnit::Cny), 1),
                ("krw", QuantityKind::Currency(CurrencyUnit::Krw), 1),
                ("won", QuantityKind::Currency(CurrencyUnit::Krw), 1),
                ("aud", QuantityKind::Currency(CurrencyUnit::Aud), 1),
                ("cad", QuantityKind::Currency(CurrencyUnit::Cad), 1),
                ("hkd", QuantityKind::Currency(CurrencyUnit::Hkd), 1),
                ("sgd", QuantityKind::Currency(CurrencyUnit::Sgd), 1),
                ("chf", QuantityKind::Currency(CurrencyUnit::Chf), 1),
                ("inr", QuantityKind::Currency(CurrencyUnit::Inr), 1),
                ("brl", QuantityKind::Currency(CurrencyUnit::Brl), 1),
                ("rub", QuantityKind::Currency(CurrencyUnit::Rub), 1),
                ("$", QuantityKind::Currency(CurrencyUnit::GenericDollar), 1),
                ("€", QuantityKind::Currency(CurrencyUnit::Eur), 1),
                ("£", QuantityKind::Currency(CurrencyUnit::Gbp), 1),
                ("¥", QuantityKind::Currency(CurrencyUnit::CnyOrJpy), 1),
                ("₽", QuantityKind::Currency(CurrencyUnit::Rub), 1),
                ("₹", QuantityKind::Currency(CurrencyUnit::Inr), 1),
                ("₩", QuantityKind::Currency(CurrencyUnit::Krw), 1),
                ("美元", QuantityKind::Currency(CurrencyUnit::Usd), 1),
                ("美分", QuantityKind::Currency(CurrencyUnit::Usd), 100),
                ("欧元", QuantityKind::Currency(CurrencyUnit::Eur), 1),
                ("英镑", QuantityKind::Currency(CurrencyUnit::Gbp), 1),
                ("日元", QuantityKind::Currency(CurrencyUnit::Jpy), 1),
                ("韩元", QuantityKind::Currency(CurrencyUnit::Krw), 1),
                ("澳元", QuantityKind::Currency(CurrencyUnit::Aud), 1),
                ("加元", QuantityKind::Currency(CurrencyUnit::Cad), 1),
                ("港币", QuantityKind::Currency(CurrencyUnit::Hkd), 1),
                ("人民币", QuantityKind::Currency(CurrencyUnit::Cny), 1),
                ("元", QuantityKind::Currency(CurrencyUnit::CnyOrJpy), 1),
                ("円", QuantityKind::Currency(CurrencyUnit::Jpy), 1),
                ("원", QuantityKind::Currency(CurrencyUnit::Krw), 1),
                ("weeks", QuantityKind::Duration(DurationUnit::Week), 1),
                ("week", QuantityKind::Duration(DurationUnit::Week), 1),
                ("wks", QuantityKind::Duration(DurationUnit::Week), 1),
                ("wk", QuantityKind::Duration(DurationUnit::Week), 1),
                ("days", QuantityKind::Duration(DurationUnit::Day), 1),
                ("day", QuantityKind::Duration(DurationUnit::Day), 1),
                ("hours", QuantityKind::Duration(DurationUnit::Hour), 1),
                ("hour", QuantityKind::Duration(DurationUnit::Hour), 1),
                ("hrs", QuantityKind::Duration(DurationUnit::Hour), 1),
                ("hr", QuantityKind::Duration(DurationUnit::Hour), 1),
                ("minutes", QuantityKind::Duration(DurationUnit::Minute), 1),
                ("minute", QuantityKind::Duration(DurationUnit::Minute), 1),
                ("mins", QuantityKind::Duration(DurationUnit::Minute), 1),
                ("min", QuantityKind::Duration(DurationUnit::Minute), 1),
                ("seconds", QuantityKind::Duration(DurationUnit::Second), 1),
                ("second", QuantityKind::Duration(DurationUnit::Second), 1),
                ("secs", QuantityKind::Duration(DurationUnit::Second), 1),
                ("sec", QuantityKind::Duration(DurationUnit::Second), 1),
                ("个星期", QuantityKind::Duration(DurationUnit::Week), 1),
                ("星期", QuantityKind::Duration(DurationUnit::Week), 1),
                ("周", QuantityKind::Duration(DurationUnit::Week), 1),
                ("週", QuantityKind::Duration(DurationUnit::Week), 1),
                ("天", QuantityKind::Duration(DurationUnit::Day), 1),
                ("小时", QuantityKind::Duration(DurationUnit::Hour), 1),
                ("小時", QuantityKind::Duration(DurationUnit::Hour), 1),
                ("時間", QuantityKind::Duration(DurationUnit::Hour), 1),
                ("分钟", QuantityKind::Duration(DurationUnit::Minute), 1),
                ("分鐘", QuantityKind::Duration(DurationUnit::Minute), 1),
                ("分", QuantityKind::Duration(DurationUnit::Minute), 1),
                ("秒", QuantityKind::Duration(DurationUnit::Second), 1),
                ("kilograms", QuantityKind::Si(SiUnit::Kilogram), 1),
                ("kilogram", QuantityKind::Si(SiUnit::Kilogram), 1),
                ("milligrams", QuantityKind::Si(SiUnit::Milligram), 1),
                ("milligram", QuantityKind::Si(SiUnit::Milligram), 1),
                ("grams", QuantityKind::Si(SiUnit::Gram), 1),
                ("gram", QuantityKind::Si(SiUnit::Gram), 1),
                ("kilometers", QuantityKind::Si(SiUnit::Kilometer), 1),
                ("kilometer", QuantityKind::Si(SiUnit::Kilometer), 1),
                ("kilometres", QuantityKind::Si(SiUnit::Kilometer), 1),
                ("kilometre", QuantityKind::Si(SiUnit::Kilometer), 1),
                ("centimeters", QuantityKind::Si(SiUnit::Centimeter), 1),
                ("centimeter", QuantityKind::Si(SiUnit::Centimeter), 1),
                ("centimetres", QuantityKind::Si(SiUnit::Centimeter), 1),
                ("centimetre", QuantityKind::Si(SiUnit::Centimeter), 1),
                ("millimeters", QuantityKind::Si(SiUnit::Millimeter), 1),
                ("millimeter", QuantityKind::Si(SiUnit::Millimeter), 1),
                ("millimetres", QuantityKind::Si(SiUnit::Millimeter), 1),
                ("millimetre", QuantityKind::Si(SiUnit::Millimeter), 1),
                ("meters", QuantityKind::Si(SiUnit::Meter), 1),
                ("meter", QuantityKind::Si(SiUnit::Meter), 1),
                ("metres", QuantityKind::Si(SiUnit::Meter), 1),
                ("metre", QuantityKind::Si(SiUnit::Meter), 1),
                ("milliliters", QuantityKind::Si(SiUnit::Milliliter), 1),
                ("milliliter", QuantityKind::Si(SiUnit::Milliliter), 1),
                ("millilitres", QuantityKind::Si(SiUnit::Milliliter), 1),
                ("millilitre", QuantityKind::Si(SiUnit::Milliliter), 1),
                ("liters", QuantityKind::Si(SiUnit::Liter), 1),
                ("liter", QuantityKind::Si(SiUnit::Liter), 1),
                ("litres", QuantityKind::Si(SiUnit::Liter), 1),
                ("litre", QuantityKind::Si(SiUnit::Liter), 1),
                ("毫克", QuantityKind::Si(SiUnit::Milligram), 1),
                ("千克", QuantityKind::Si(SiUnit::Kilogram), 1),
                ("公斤", QuantityKind::Si(SiUnit::Kilogram), 1),
                ("克", QuantityKind::Si(SiUnit::Gram), 1),
                ("毫米", QuantityKind::Si(SiUnit::Millimeter), 1),
                ("厘米", QuantityKind::Si(SiUnit::Centimeter), 1),
                ("千米", QuantityKind::Si(SiUnit::Kilometer), 1),
                ("公里", QuantityKind::Si(SiUnit::Kilometer), 1),
                ("米", QuantityKind::Si(SiUnit::Meter), 1),
                ("毫升", QuantityKind::Si(SiUnit::Milliliter), 1),
                ("升", QuantityKind::Si(SiUnit::Liter), 1),
                ("kg", QuantityKind::Si(SiUnit::Kilogram), 1),
                ("mg", QuantityKind::Si(SiUnit::Milligram), 1),
                ("g", QuantityKind::Si(SiUnit::Gram), 1),
                ("km", QuantityKind::Si(SiUnit::Kilometer), 1),
                ("cm", QuantityKind::Si(SiUnit::Centimeter), 1),
                ("mm", QuantityKind::Si(SiUnit::Millimeter), 1),
                ("m", QuantityKind::Si(SiUnit::Meter), 1),
                ("ml", QuantityKind::Si(SiUnit::Milliliter), 1),
                ("l", QuantityKind::Si(SiUnit::Liter), 1),
            ];
            for &(suf, sk, div) in suf_kinds {
                if let Some(rest) = work.strip_suffix(suf) {
                    let prefix_part = rest.trim();
                    if !prefix_part.is_empty() && prefix_part.chars().last().is_some_and(|c| c.is_ascii_digit()) {
                        kind = sk;
                        minor_div = div;
                        work = prefix_part;
                        break;
                    }
                }
            }
        }
        if let Some(v) = parse_ascii_decimal_e9(work) {
            return Some(ScalarNumericExpr::Quantity { comp, negative, value_e9: v / minor_div, kind });
        }
    }

    // 5) 拼写拉丁语数值/币种/百分比/计量/时长（如 `two hundred and thirty five thousand`、`twenty-five dollars and fifty cents`、`fifty US dollars`、`One litre`、`quatre-vingt-cinq pour cent`、`two hours`）
    {
        let low = trimmed.to_lowercase();
        let mut toks: Vec<&str> = low
            .split_whitespace()
            .map(|w| w.trim_matches(|c: char| matches!(c, '.' | ',' | '!' | '?' | ';' | ':')))
            .filter(|w| !w.is_empty())
            .collect();
        if toks.is_empty() {
            return None;
        }
        let mut negative = false;
        if matches!(toks[0], "negative" | "minus" | "menos" | "moins") {
            negative = true;
            toks.remove(0);
        } else if toks[0] == "plus" {
            toks.remove(0);
        }
        if toks.is_empty() {
            return None;
        }
        for (major_set, minor_set, unit) in [
            (&["dollar", "dollars", "dólares"][..], &["cent", "cents", "centavos"][..], CurrencyUnit::Usd),
            (&["euro", "euros"][..], &["cent", "cents", "centimes"][..], CurrencyUnit::Eur),
            (&["pound", "pounds"][..], &["pence", "penny"][..], CurrencyUnit::Gbp),
        ] {
            if let Some(mp) = toks.iter().position(|w| major_set.contains(w)) {
                let mut num_head = &toks[..mp];
                if unit == CurrencyUnit::Usd && num_head.last().is_some_and(|w| matches!(*w, "us" | "u.s")) {
                    num_head = &num_head[..num_head.len() - 1];
                }
                let major_v = parse_latin_word_integer(num_head)?;
                let mut rest = &toks[mp + 1..];
                if rest.is_empty() {
                    return Some(ScalarNumericExpr::Quantity {
                        comp: NumericComparator::Exact,
                        negative,
                        value_e9: major_v.checked_mul(NUM_SCALE)?,
                        kind: QuantityKind::Currency(unit),
                    });
                }
                if matches!(rest[0], "and" | "et" | "y" | "und") {
                    rest = &rest[1..];
                }
                if rest.len() >= 2 && minor_set.contains(rest.last()?) {
                    let minor_v = parse_latin_word_integer(&rest[..rest.len() - 1])?;
                    if (0..100).contains(&minor_v) {
                        let e9 = major_v.checked_mul(NUM_SCALE)?.checked_add(minor_v * (NUM_SCALE / 100))?;
                        return Some(ScalarNumericExpr::Quantity {
                            comp: NumericComparator::Exact,
                            negative,
                            value_e9: e9,
                            kind: QuantityKind::Currency(unit),
                        });
                    }
                }
                return None;
            }
        }
        // 独立辅币（如 `fifty cents` → `$0.50`、`one cent` → `$0.01`、`fifty pence` → `£0.50`；排除法语百位如 `mille cent`、`deux cents`）
        if toks.len() >= 2 {
            let last_tok = *toks.last()?;
            let head = &toks[..toks.len() - 1];
            let has_french_num = head.iter().any(|w| {
                matches!(
                    *w,
                    "un" | "une" | "deux" | "trois" | "quatre" | "cinq" | "sept" | "huit" | "neuf"
                        | "dix" | "onze" | "douze" | "vingt" | "trente" | "quarante" | "cinquante"
                        | "soixante" | "mille" | "et"
                )
            });
            let minor_unit = match last_tok {
                "cent" | "cents" if !has_french_num => Some(CurrencyUnit::Usd),
                "centime" | "centimes" => Some(CurrencyUnit::Eur),
                "penny" | "pence" => Some(CurrencyUnit::Gbp),
                _ => None,
            };
            if let Some(unit) = minor_unit {
                if let Some(mv) = parse_latin_word_integer(head) {
                    let valid_range = if last_tok == "cent" || last_tok == "penny" || last_tok == "centime" {
                        mv == 1
                    } else {
                        (1..=99).contains(&mv)
                    };
                    if valid_range {
                        return Some(ScalarNumericExpr::Quantity {
                            comp: NumericComparator::Exact,
                            negative,
                            value_e9: mv.checked_mul(NUM_SCALE / 100)?,
                            kind: QuantityKind::Currency(unit),
                        });
                    }
                }
            }
        }
        let mut kind = QuantityKind::Plain;
        if toks.len() >= 3 && matches!(
            (toks[toks.len() - 2], toks[toks.len() - 1]),
            ("pour", "cent") | ("por", "ciento") | ("per", "cent")
        ) {
            kind = QuantityKind::Percent;
            toks.pop();
            toks.pop();
        } else if toks.len() >= 2 {
            let k_opt = match *toks.last()? {
                "percent" | "prozent" | "percentage" => Some(QuantityKind::Percent),
                "dollar" | "dollars" => Some(QuantityKind::Currency(CurrencyUnit::Usd)),
                "euro" | "euros" => Some(QuantityKind::Currency(CurrencyUnit::Eur)),
                "pound" | "pounds" => Some(QuantityKind::Currency(CurrencyUnit::Gbp)),
                "yen" => Some(QuantityKind::Currency(CurrencyUnit::Jpy)),
                "yuan" => Some(QuantityKind::Currency(CurrencyUnit::Cny)),
                "won" => Some(QuantityKind::Currency(CurrencyUnit::Krw)),
                "week" | "weeks" | "wk" | "wks" => Some(QuantityKind::Duration(DurationUnit::Week)),
                "day" | "days" => Some(QuantityKind::Duration(DurationUnit::Day)),
                "hour" | "hours" | "hr" | "hrs" => Some(QuantityKind::Duration(DurationUnit::Hour)),
                "minute" | "minutes" | "min" | "mins" => Some(QuantityKind::Duration(DurationUnit::Minute)),
                "second" | "seconds" | "sec" | "secs" => Some(QuantityKind::Duration(DurationUnit::Second)),
                "gram" | "grams" | "g" => Some(QuantityKind::Si(SiUnit::Gram)),
                "kilogram" | "kilograms" | "kilo" | "kilos" | "kg" => Some(QuantityKind::Si(SiUnit::Kilogram)),
                "milligram" | "milligrams" | "mg" => Some(QuantityKind::Si(SiUnit::Milligram)),
                "meter" | "meters" | "metre" | "metres" | "m" => Some(QuantityKind::Si(SiUnit::Meter)),
                "centimeter" | "centimeters" | "centimetre" | "centimetres" | "cm" => Some(QuantityKind::Si(SiUnit::Centimeter)),
                "millimeter" | "millimeters" | "millimetre" | "millimetres" | "mm" => Some(QuantityKind::Si(SiUnit::Millimeter)),
                "kilometer" | "kilometers" | "kilometre" | "kilometres" | "km" => Some(QuantityKind::Si(SiUnit::Kilometer)),
                "liter" | "liters" | "litre" | "litres" | "l" => Some(QuantityKind::Si(SiUnit::Liter)),
                "milliliter" | "milliliters" | "millilitre" | "millilitres" | "ml" => Some(QuantityKind::Si(SiUnit::Milliliter)),
                _ => None,
            };
            if let Some(k) = k_opt {
                kind = k;
                toks.pop();
            }
        }
        if let Some(dp) = toks.iter().position(|w| matches!(*w, "point" | "dot" | "virgule" | "komma" | "coma")) {
            let iv = parse_latin_word_integer(&toks[..dp])?;
            let f_toks = &toks[dp + 1..];
            if f_toks.is_empty() || f_toks.len() > 9 {
                return None;
            }
            let mut fe9 = 0i128;
            let mut mult = NUM_SCALE / 10;
            for &ft in f_toks {
                let d = parse_latin_word_integer(&[ft])?;
                if !(0..=9).contains(&d) {
                    return None;
                }
                fe9 += d * mult;
                mult /= 10;
            }
            let e9 = iv.checked_mul(NUM_SCALE)?.checked_add(fe9)?;
            return Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9: e9, kind });
        }
        if let Some(v) = parse_latin_word_integer(&toks) {
            return Some(ScalarNumericExpr::Quantity {
                comp: NumericComparator::Exact,
                negative,
                value_e9: v.checked_mul(NUM_SCALE)?,
                kind,
            });
        }
    }
    None
}

fn parse_single_numeric_or_date_core(trimmed: &str) -> Option<ScalarNumericExpr> {
    if trimmed.is_empty() {
        return None;
    }
    if let Some(expr) = parse_formatted_or_latin_pure_expr(trimmed) {
        return Some(expr);
    }
    let h = script_histogram(trimmed);
    if h.han > 0 || h.kana > 0 {
        if let Some(expr) = parse_cjk_pure_expr(trimmed) {
            return Some(expr);
        }
    }
    if h.hangul > 0 {
        if let Some(expr) = parse_korean_pure_expr(trimmed) {
            return Some(expr);
        }
    }
    if h.cyrillic > 0 {
        if let Some(expr) = parse_russian_pure_expr(trimmed) {
            return Some(expr);
        }
    }
    if h.arabic > 0 {
        if let Some(expr) = parse_arabic_pure_expr(trimmed) {
            return Some(expr);
        }
    }
    None
}

/// `[R7-P1-2 / R7-P2-1]` 解析单个纯数值/日期/时间表达式，并支持纯口语/书面上下界短语与数学符号等价映射
///（如 `不得超过百分之二十三点五` ↔ `≤23.5%` ↔ `Must not exceed 23.5%`、`至少五十美元` ↔ `≥ $50` ↔ `At least $50`、`≤12.5%` ↔ `不超过 12.5%`）；
/// 若含任何额外主体词或条件词（如 `退款不超过五十美元`、`每人限购三件`），剩余文本无法解析为纯数，严格返回 `None`。
fn parse_single_numeric_or_date_expr(trimmed: &str) -> Option<ScalarNumericExpr> {
    if let Some(expr) = parse_single_numeric_or_date_core(trimmed) {
        return Some(expr);
    }
    let t = trimmed.trim();
    // 1) 中文纯界限前缀 / 后缀（严禁消耗任何业务主体词）
    for (pref, c) in [
        ("不得超过", NumericComparator::Le),
        ("不得超過", NumericComparator::Le),
        ("不超过", NumericComparator::Le),
        ("不超過", NumericComparator::Le),
        ("不高于", NumericComparator::Le),
        ("不高於", NumericComparator::Le),
        ("至多", NumericComparator::Le),
        ("最多", NumericComparator::Le),
        ("不得低于", NumericComparator::Ge),
        ("不得低於", NumericComparator::Ge),
        ("不低于", NumericComparator::Ge),
        ("不低於", NumericComparator::Ge),
        ("不少于", NumericComparator::Ge),
        ("不少於", NumericComparator::Ge),
        ("至少", NumericComparator::Ge),
        ("低于", NumericComparator::Lt),
        ("低於", NumericComparator::Lt),
        ("少于", NumericComparator::Lt),
        ("少於", NumericComparator::Lt),
        ("小于", NumericComparator::Lt),
        ("小於", NumericComparator::Lt),
        ("超过", NumericComparator::Gt),
        ("超過", NumericComparator::Gt),
        ("大于", NumericComparator::Gt),
        ("大於", NumericComparator::Gt),
        ("高于", NumericComparator::Gt),
        ("高於", NumericComparator::Gt),
        ("正负", NumericComparator::PlusMinus),
        ("正負", NumericComparator::PlusMinus),
    ] {
        if let Some(rest) = t.strip_prefix(pref) {
            let rest = rest.trim();
            if let Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9, kind }) =
                parse_single_numeric_or_date_core(rest)
            {
                return Some(ScalarNumericExpr::Quantity {
                    comp: c,
                    negative: if c == NumericComparator::PlusMinus { false } else { negative },
                    value_e9,
                    kind,
                });
            }
        }
    }
    for (suf, c) in [
        ("以下", NumericComparator::SoftLe),
        ("以内", NumericComparator::SoftLe),
        ("以內", NumericComparator::SoftLe),
        ("以上", NumericComparator::SoftGe),
    ] {
        if let Some(rest) = t.strip_suffix(suf) {
            let rest = rest.trim();
            if let Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9, kind }) =
                parse_single_numeric_or_date_core(rest)
            {
                return Some(ScalarNumericExpr::Quantity { comp: c, negative, value_e9, kind });
            }
        }
    }
    // 2) 英文纯界限前缀 / 后缀（如 `Must not exceed 23.5%` / `At least $50` / `No more than 23.5%` / `Plus or minus 0.5%` / `Under $50` / `Over $50` / `Within 7 days`）
    let low = t.to_lowercase();
    for (pref, c) in [
        ("must not exceed ", NumericComparator::Le),
        ("should not exceed ", NumericComparator::Le),
        ("may not exceed ", NumericComparator::Le),
        ("not to exceed ", NumericComparator::Le),
        ("not exceed ", NumericComparator::Le),
        ("no more than ", NumericComparator::Le),
        ("at most ", NumericComparator::Le),
        ("up to ", NumericComparator::Le),
        ("maximum of ", NumericComparator::Le),
        ("maximum ", NumericComparator::Le),
        ("max ", NumericComparator::Le),
        ("must be at least ", NumericComparator::Ge),
        ("at least ", NumericComparator::Ge),
        ("no less than ", NumericComparator::Ge),
        ("not less than ", NumericComparator::Ge),
        ("minimum of ", NumericComparator::Ge),
        ("minimum ", NumericComparator::Ge),
        ("min ", NumericComparator::Ge),
        ("less than ", NumericComparator::Lt),
        ("fewer than ", NumericComparator::Lt),
        ("under ", NumericComparator::SoftLe),
        ("below ", NumericComparator::SoftLe),
        ("within ", NumericComparator::SoftLe),
        ("more than ", NumericComparator::Gt),
        ("greater than ", NumericComparator::Gt),
        ("above ", NumericComparator::SoftGe),
        ("over ", NumericComparator::SoftGe),
        ("plus or minus ", NumericComparator::PlusMinus),
        ("plus/minus ", NumericComparator::PlusMinus),
    ] {
        if let Some(rest) = low.strip_prefix(pref) {
            let rest = rest.trim();
            if let Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9, kind }) =
                parse_single_numeric_or_date_core(rest)
            {
                return Some(ScalarNumericExpr::Quantity {
                    comp: c,
                    negative: if c == NumericComparator::PlusMinus { false } else { negative },
                    value_e9,
                    kind,
                });
            }
        }
    }
    for (suf, c) in [
        (" or less", NumericComparator::Le),
        (" or fewer", NumericComparator::Le),
        (" or under", NumericComparator::Le),
        (" or more", NumericComparator::Ge),
        (" or above", NumericComparator::Ge),
        (" or over", NumericComparator::Ge),
    ] {
        if let Some(rest) = low.strip_suffix(suf) {
            let rest = rest.trim();
            if let Some(ScalarNumericExpr::Quantity { comp: NumericComparator::Exact, negative, value_e9, kind }) =
                parse_single_numeric_or_date_core(rest)
            {
                return Some(ScalarNumericExpr::Quantity { comp: c, negative, value_e9, kind });
            }
        }
    }
    None
}

/// `[R7-P1-2 / QC-P1-2 / P1-8 / P3-1]` 将同格单值或复合报价+折扣拆分为规范独立片段列表
///（支持 `A$1 245.13 -10%`、`1 245,13€-10%`、`$1 245.13-10%`、`$12.50 -10.5%`、`$12.13 (-10%)`、`$12.13 / $1.00`）。
fn split_compound_numeric_tokens(trimmed: &str) -> Vec<String> {
    let raw_toks: Vec<&str> = trimmed
        .split(|c: char| c.is_whitespace() || c == '|')
        .filter(|s| !s.is_empty() && *s != "/")
        .collect();
    if raw_toks.is_empty() {
        return Vec::new();
    }
    fn is_curr_sym(ch: char) -> bool {
        "$€£¥₹₩₽฿₫₴₺₪₱₦¢".contains(ch)
    }
    let is_curr_tok = |s: &str| {
        let mut cs = s.chars();
        match (cs.next(), cs.next(), cs.next(), cs.next()) {
            (Some(c), None, None, None) => is_curr_sym(c),
            (Some(a), Some('$'), None, None) => a.is_ascii_uppercase(),
            (Some(a), Some(b), Some('$'), None) => a.is_ascii_uppercase() && b.is_ascii_uppercase(),
            _ => matches!(s.to_ascii_lowercase().as_str(), "usd" | "eur" | "gbp" | "cny" | "rmb" | "jpy" | "aud" | "cad" | "hkd" | "sgd"),
        }
    };
    fn strip_leading_curr_prefix(s: &str) -> &str {
        let mut t = s.trim_start_matches(|c: char| "+-−≤≥±<>".contains(c)).trim_start();
        let bytes = t.as_bytes();
        if bytes.len() >= 3 && bytes[0].is_ascii_uppercase() && bytes[1].is_ascii_uppercase() && bytes[2] == b'$' {
            t = &t[3..];
        } else if bytes.len() >= 2 && bytes[0].is_ascii_uppercase() && bytes[1] == b'$' {
            t = &t[2..];
        } else if let Some(first) = t.chars().next() {
            if is_curr_sym(first) {
                t = &t[first.len_utf8()..];
            }
        }
        t.trim_start_matches(|c: char| "+-−".contains(c) || c.is_whitespace())
    }
    fn strip_tight_discount_tail(s: &str) -> &str {
        if s.ends_with(')') {
            if let Some(op) = s.find('(') {
                if op >= 3 && (s[op..].contains('%') || s[op..].chars().any(is_curr_sym)) {
                    return &s[..op];
                }
            }
        }
        if let Some(sp) = s.find('/') {
            if sp >= 3 && (s[sp + 1..].ends_with('%') || s[sp + 1..].chars().any(is_curr_sym)) {
                return &s[..sp];
            }
        }
        for (idx, ch) in s.char_indices() {
            if idx >= 3 && matches!(ch, '-' | '+' | '−' | '±') {
                let tail = &s[idx..];
                if tail.ends_with('%') || tail.chars().any(is_curr_sym) {
                    return &s[..idx];
                }
            }
        }
        s
    }
    let is_sign_tok = |s: &str| matches!(s, "+" | "-" | "−" | "±" | "≤" | "≥" | "<" | ">" | "<=" | ">=");
    // 合并千位空格分组与游离币号/符号
    let mut merged: Vec<String> = Vec::new();
    let mut i = 0usize;
    while i < raw_toks.len() {
        let tok = raw_toks[i];
        // 千位空格合并（如 `1` + `245,13`、`A$1` + `245.13`、`$1` + `245.13-10%`、`1` + `245,13€-10%`）
        if let Some(last) = merged.last_mut() {
            let last_digits = strip_leading_curr_prefix(last);
            let mut last_groups = last_digits.split_whitespace();
            let first_g = last_groups.next().unwrap_or("");
            let last_ok = !first_g.is_empty()
                && first_g.len() <= 3
                && !first_g.starts_with('0')
                && first_g.chars().all(|c| c.is_ascii_digit())
                && !last_digits.contains('.')
                && !last_digits.contains(',')
                && !last_digits.contains('%')
                && last_groups.all(|g| g.len() == 3 && g.chars().all(|c| c.is_ascii_digit()));
            let tok_core = strip_tight_discount_tail(tok).trim_end_matches(is_curr_sym);
            let tok_ok = if let Some(sp) = tok_core.find(|c: char| c == '.' || c == ',') {
                let head = &tok_core[..sp];
                let tail = &tok_core[sp + 1..];
                head.len() == 3
                    && head.chars().all(|c| c.is_ascii_digit())
                    && !tail.is_empty()
                    && tail.chars().all(|c| c.is_ascii_digit())
            } else {
                tok_core.len() == 3 && tok_core.chars().all(|c| c.is_ascii_digit())
            };
            if last_ok && tok_ok {
                last.push(' ');
                last.push_str(tok);
                i += 1;
                continue;
            }
        }
        // 后置币号或 `%`
        if (is_curr_tok(tok) || tok == "%") && merged.last().is_some_and(|l| l.chars().last().is_some_and(|c| c.is_ascii_digit())) {
            let last = merged.last_mut().unwrap();
            if tok != "%" {
                last.push(' ');
            }
            last.push_str(tok);
            i += 1;
            continue;
        }
        // 前导游离符号/币号
        if (is_sign_tok(tok) || is_curr_tok(tok)) && i + 1 < raw_toks.len() {
            let mut combined = tok.to_string();
            let mut j = i + 1;
            while j < raw_toks.len() && (is_sign_tok(raw_toks[j]) || is_curr_tok(raw_toks[j])) {
                combined.push_str(raw_toks[j]);
                j += 1;
            }
            if j < raw_toks.len() {
                if is_curr_tok(raw_toks[j - 1]) && raw_toks[j - 1].chars().all(|c| c.is_ascii_alphabetic()) {
                    combined.push(' ');
                }
                combined.push_str(raw_toks[j]);
                merged.push(combined);
                i = j + 1;
                continue;
            }
        }
        merged.push(tok.to_string());
        i += 1;
    }
    // 拆分无空格紧连的 `$12.13-10%` / `12.13€-10%` / `1 245,13€-10%` / `$12.13(-10%)` / `$12.13/-10%`
    let mut parts: Vec<String> = Vec::new();
    for tok in merged {
        if tok.ends_with(')') {
            if let Some(op) = tok.find('(') {
                if op >= 2 {
                    let left = tok[..op].trim();
                    let right = tok[op..].trim();
                    if !left.is_empty() && right.contains('%') {
                        parts.push(left.to_string());
                        parts.push(right.to_string());
                        continue;
                    }
                }
            }
        }
        if let Some(sp) = tok.find('/') {
            if sp >= 2 && sp + 2 < tok.len() {
                let left = tok[..sp].trim();
                let right = tok[sp + 1..].trim();
                if (left.chars().any(is_curr_sym) || left.contains('%')) && (right.chars().any(is_curr_sym) || right.contains('%')) {
                    parts.push(left.to_string());
                    parts.push(right.to_string());
                    continue;
                }
            }
        }
        let mut split_at: Option<usize> = None;
        let char_pos: Vec<(usize, char)> = tok.char_indices().collect();
        if char_pos.len() >= 4 {
            for k in 2..(char_pos.len() - 1) {
                let (byte_i, ch) = char_pos[k];
                if !matches!(ch, '-' | '+' | '−' | '±') {
                    continue;
                }
                let prev_ch = char_pos[k - 1].1;
                let next_ch = char_pos[k + 1].1;
                if (prev_ch.is_ascii_digit() || is_curr_sym(prev_ch)) && (next_ch.is_ascii_digit() || is_curr_sym(next_ch)) {
                    let left = &tok[..byte_i];
                    let right = &tok[byte_i..];
                    if (left.chars().any(is_curr_sym) || left.ends_with('%')) && (right.chars().any(is_curr_sym) || right.ends_with('%')) {
                        split_at = Some(byte_i);
                        break;
                    }
                }
            }
        }
        if let Some(bp) = split_at {
            parts.push(tok[..bp].to_string());
            parts.push(tok[bp..].to_string());
        } else {
            parts.push(tok);
        }
    }
    parts
}

/// `[R7-P1-2]` 拆分同格复合报价+折扣/双币值单元格（如 `$12.13 -10%`、`A$1 245.13 -10%`、`$12.13-10%`、`$12.13 (-10%)`、`$12.13 / -10%`、`1 245,13 € -10%`、`$12.13 / $1.00`）。
fn parse_compound_numeric_expr(trimmed: &str) -> Option<ParsedNumericExpr> {
    let parts = split_compound_numeric_tokens(trimmed);
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let mut parsed = Vec::with_capacity(parts.len());
    for p in &parts {
        let sc = parse_single_numeric_or_date_core(p)?;
        match sc {
            ScalarNumericExpr::Quantity { kind, .. } if !matches!(kind, QuantityKind::Plain) => parsed.push(sc),
            _ => return None,
        }
    }
    Some(ParsedNumericExpr::Compound(parsed))
}

/// `[QC-P1-2]` 按独立数值片段逐段检查币值小数位截断（`2 位小数 → 1 位小数`，如 `$12.50 → $12.5`、`A$12.50 → A$12.5`、`$12.50-10% → $12.5-10%`、`1 245,20 € → 1 245,2 €`），
/// 严防把同格百分比（如 `$12.50 -10.5%` 中的 `-10.5%`）误判为币值截断，并放行整元简写（`$50.00 → $50`）与书面语译文（`$12.50 → 12.5美元`）。
fn has_currency_two_to_one_decimal_truncation(src: &str, dst: &str) -> bool {
    let extract_symbol_currency_frac_digits = |part: &str| -> Option<usize> {
        let sc = parse_single_numeric_or_date_core(part)?;
        if !matches!(sc, ScalarNumericExpr::Quantity { kind: QuantityKind::Currency(_), .. }) {
            return None;
        }
        // 仅对带货币符号（含 `A$`/`HK$`/`$`/`€`/`£`/`¥`/`₽` 等）的数值片段检查 2→1 小数位截断，放行中文/英文书面货币词
        if !part.chars().any(|c| "$€£¥￥₽₹₩".contains(c)) {
            return None;
        }
        let num_only = part.trim_matches(|c: char| !c.is_ascii_digit() && c != '.' && c != ',');
        let pos = num_only.rfind(|c: char| c == '.' || c == ',')?;
        let frac = &num_only[pos + 1..];
        if !frac.is_empty() && frac.chars().all(|c| c.is_ascii_digit()) {
            Some(frac.len())
        } else {
            None
        }
    };
    let s_parts = split_compound_numeric_tokens(src);
    let d_parts = split_compound_numeric_tokens(dst);
    if s_parts.is_empty() || s_parts.len() != d_parts.len() {
        return false;
    }
    for (sp, dp) in s_parts.iter().zip(d_parts.iter()) {
        if extract_symbol_currency_frac_digits(sp) == Some(2)
            && extract_symbol_currency_frac_digits(dp) == Some(1)
        {
            return true;
        }
    }
    false
}

/// 严格按语法解析整段纯数值/日期/年月/时间/币种/百分比/时长及其区间与复合报价表达
///（如 `≤12.5%`、`±0.5%`、`不得超过百分之二十三点五`、`二十到三十美元`、`$20–$30`、`$12.13 -10%`、`1 245,13 € -15%`）；
/// 只要原文含任何未识别限定词或动作（如 `退款不超过五十美元`、`满一百元减二十元`、`每人限购三件`、`Do not refund`、`退款金额：`），一律返回 `None`。
fn parse_pure_numeric_or_date_expr(text: &str) -> Option<ParsedNumericExpr> {
    let trimmed = text
        .trim()
        .trim_end_matches(|c: char| matches!(c, '.' | '。' | '!' | '！' | ',' | '，' | ';' | '；'))
        .trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(single) = parse_single_numeric_or_date_expr(trimmed) {
        return Some(ParsedNumericExpr::Single(single));
    }
    // 尝试解析纯数值/时间/日期区间（支持 `–`/`—`/`~`/`～`/` - `/` to `/`至`/`到`/内部 `-`）
    let mut splits: Vec<(&str, &str)> = Vec::new();
    for sep in ["–", "—", "~", "～", " - ", " to ", " TO ", "至", "到"] {
        if let Some(pos) = trimmed.find(sep) {
            let lhs = trimmed[..pos].trim();
            let rhs = trimmed[pos + sep.len()..].trim();
            if !lhs.is_empty() && !rhs.is_empty() {
                splits.push((lhs, rhs));
            }
        }
    }
    if splits.is_empty() {
        for (pos, ch) in trimmed.char_indices() {
            if ch == '-' && pos > 0 && pos + 1 < trimmed.len() {
                let lhs = trimmed[..pos].trim();
                let rhs = trimmed[pos + 1..].trim();
                if !lhs.is_empty() && !rhs.is_empty() {
                    splits.push((lhs, rhs));
                }
            }
        }
    }
    for (lhs_s, rhs_s) in splits {
        let (Some(mut a), Some(mut b)) = (
            parse_single_numeric_or_date_core(lhs_s),
            parse_single_numeric_or_date_core(rhs_s),
        ) else {
            continue;
        };
        // 区间一侧省略单位时继承另一侧的币种/百分比/计量/时长单位（如 `二十到三十美元`、`百分之五十到六十`、`50–60%`、`$20–30`）
        if let (
            ScalarNumericExpr::Quantity { kind: ka, .. },
            ScalarNumericExpr::Quantity { kind: kb, .. },
        ) = (&mut a, &mut b)
        {
            if matches!(*ka, QuantityKind::Plain) && !matches!(*kb, QuantityKind::Plain) {
                *ka = *kb;
            } else if matches!(*kb, QuantityKind::Plain) && !matches!(*ka, QuantityKind::Plain) {
                *kb = *ka;
            }
        }
        let kinds_compatible = match (a, b) {
            (
                ScalarNumericExpr::Quantity { kind: QuantityKind::Currency(c1), .. },
                ScalarNumericExpr::Quantity { kind: QuantityKind::Currency(c2), .. },
            ) => c1.symmetric_compatible(c2),
            (
                ScalarNumericExpr::Quantity { kind: k1, .. },
                ScalarNumericExpr::Quantity { kind: k2, .. },
            ) => k1.matches(k2),
            (ScalarNumericExpr::Time { .. }, ScalarNumericExpr::Time { .. })
            | (ScalarNumericExpr::Date { .. }, ScalarNumericExpr::Date { .. })
            | (ScalarNumericExpr::YearMonth { .. }, ScalarNumericExpr::YearMonth { .. })
            | (ScalarNumericExpr::YearOnly(_), ScalarNumericExpr::YearOnly(_)) => true,
            _ => false,
        };
        if kinds_compatible {
            return Some(ParsedNumericExpr::Range(a, b));
        }
    }
    if let Some(compound) = parse_compound_numeric_expr(trimmed) {
        return Some(compound);
    }
    None
}

/// `[R7-P1-3]` 双语（中/英）交易语义核查辅助结构：在普通自然语言译文中按通用结构核对内嵌金额/百分比/限购数量、
/// 上下限方向与每人范围、主题/双金额角色绑定、禁令否定极性与买卖双方付款义务，防止模型在流畅译文中丢失门槛、改错金额或反转条件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SentenceQuantityRole {
    Money(CurrencyUnit),
    Percent,
    CountedLimit,
}

#[derive(Debug, Clone, Copy)]
struct SentenceQuantity {
    value_e9: i128,
    role: SentenceQuantityRole,
    start: usize,
    end: usize,
}

#[derive(Debug, Default, Clone, Copy)]
struct SemanticTopics {
    refund: bool,
    shipping: bool,
    discount: bool,
    spend: bool,
    baggage: bool,
    meal: bool,
}

fn is_cjk_num_char(c: char) -> bool {
    cjk_digit_value(c).is_some()
        || matches!(c, '十' | '拾' | '百' | '佰' | '千' | '仟' | '万' | '萬' | '亿' | '億' | '点' | '點')
}

/// 吸收紧跟数值后的中/英文数量级乘数（如 `万`/`亿`/`thousand`/`million`/`billion`），返回 `(multiplier, consumed_bytes)`。
fn consume_quantity_scale_multiplier(tail: &str) -> (i128, usize) {
    let trimmed = tail.trim_start();
    let ws = tail.len() - trimmed.len();
    // 中文数量级乘数（无须空格，如 `50万元`、`1.5亿元`、`20万美元`）
    for &(m, factor) in &[
        ("千万", 10_000_000i128),
        ("千萬", 10_000_000),
        ("百万", 1_000_000),
        ("百萬", 1_000_000),
        ("亿", 100_000_000),
        ("億", 100_000_000),
        ("万", 10_000),
        ("萬", 10_000),
    ] {
        if trimmed.starts_with(m) {
            return (factor, ws + m.len());
        }
    }
    // 英文数量级乘数（须词边界，如 `$10 million`、`1.5 billion dollars`、`50 thousand`）
    let low = trimmed.to_ascii_lowercase();
    for &(w, factor) in &[
        ("billion", 1_000_000_000i128),
        ("million", 1_000_000),
        ("thousand", 1_000),
    ] {
        if low.starts_with(w) {
            let after = &low[w.len()..];
            if after.is_empty() || !after.chars().next().unwrap().is_ascii_alphanumeric() {
                return (factor, ws + w.len());
            }
        }
    }
    (1, 0)
}

/// 校验中文 `元`/`圆` 后的字符，排除非货币构词（`一元二次方程`/`二元一次方程`/`二元分类`/`三元运算符`/`四元数`/`三元锂电池`/`公元`）。
fn is_non_money_yuan_context(text: &str, num_start: usize, after_yuan: &str) -> bool {
    if text[..num_start].ends_with("公元") {
        return true;
    }
    if ["一次", "二次", "三次", "四次", "高次", "多阶", "线性", "線性"]
        .iter()
        .any(|p| after_yuan.starts_with(p))
    {
        return true;
    }
    after_yuan.chars().next().is_some_and(|c| {
        "次素论論数數旦宵化运運锂鋰方分组組电電件器首帅帥老勋勳朝代年月日气氣音".contains(c)
    })
}

/// 将中文折扣率（如 `八`/`8`/`8.5`/`七五`）换算为对应的优惠百分比 `value_e9`（如 `八折 → 20%`、`七五折 → 25%`、`8.5折 → 15%`）。
fn cjk_or_ascii_zhe_to_discount_pct_e9(raw_rate: &str) -> Option<i128> {
    let rate_e9: i128 = if raw_rate.chars().all(|c| c.is_ascii_digit() || c == '.') {
        let v = parse_ascii_decimal_e9(raw_rate)?;
        if v >= 10 * NUM_SCALE && v < 100 * NUM_SCALE && !raw_rate.contains('.') {
            v / 10
        } else {
            v
        }
    } else {
        // 两位纯汉字如 `七五折` = 7.5 折、`九五折` = 9.5 折、`八八折` = 8.8 折
        let chars: Vec<char> = raw_rate.chars().collect();
        if chars.len() == 2 && !raw_rate.contains('十') && !raw_rate.contains('点') && !raw_rate.contains('點') {
            let d1 = parse_cjk_integer(&chars[0].to_string())?;
            let d2 = parse_cjk_integer(&chars[1].to_string())?;
            if (1..=9).contains(&d1) && (0..=9).contains(&d2) {
                d1.checked_mul(NUM_SCALE)?.checked_add(d2.checked_mul(NUM_SCALE / 10)?)?
            } else {
                return None;
            }
        } else {
            parse_cjk_decimal_e9(raw_rate)?
        }
    };
    if rate_e9 <= 0 || rate_e9 >= 10 * NUM_SCALE {
        return None;
    }
    let off_e9 = (10 * NUM_SCALE).checked_sub(rate_e9)?;
    off_e9.checked_mul(10)
}

/// 排除中文非折扣折叠物/成语构词中的 `折`（如 `三折页`、`三折手机`、`三折伞`、`三折叠`、`二折钱包`、`一折为二`）。
fn is_non_discount_zhe_context(after_zhe: &str) -> bool {
    after_zhe.chars().next().is_some_and(|c| {
        "叠疊屏伞傘页頁手钱錢扇梯床凳桌椅门門尺痕线線角射损損旧舊腾騰磨断斷为為不回臂"
            .contains(c)
    })
}

/// 从句子中提取所有独立无单位整数（供 `CountedLimit` 跨语种匹配如 `3台服务器 ↔ 3 servers`、`2件行李 ↔ 2 bags`、`two hundred items`，跳过日期/时间片段）。
fn extract_sentence_plain_integers(text: &str) -> Vec<i128> {
    let mut out = Vec::new();
    let len = text.len();
    let mut i = 0usize;
    while i < len {
        let ch = text[i..].chars().next().unwrap();
        let ch_len = ch.len_utf8();
        if ch.is_ascii_digit() {
            let prev = text[..i].chars().next_back();
            if !prev.is_some_and(|p| p.is_ascii_alphanumeric() || matches!(p, '/' | ':' | '-' | '.' | '$' | '€' | '£' | '¥' | '￥')) {
                let mut j = i;
                while j < len && text.as_bytes()[j].is_ascii_digit() {
                    j += 1;
                }
                let next = text[j..].chars().next();
                let is_date_or_dec = next.is_some_and(|n| {
                    matches!(n, '/' | ':' | '%' | '％')
                        || (n == '.' && text[j + 1..].chars().next().is_some_and(|c| c.is_ascii_digit()))
                        || (n == '-' && text[j + 1..].chars().next().is_some_and(|c| c.is_ascii_digit()))
                });
                if !is_date_or_dec {
                    if let Ok(iv) = text[i..j].parse::<i128>() {
                        if let Some(v) = iv.checked_mul(NUM_SCALE) {
                            out.push(v);
                        }
                    }
                }
                i = j;
                continue;
            }
        } else if is_cjk_num_char(ch) && !ch.is_ascii_digit() {
            let prev_is_ascii_num = i > 0 && text[..i].chars().next_back().is_some_and(|p| p.is_ascii_digit() || p == '.');
            if !prev_is_ascii_num {
                let mut j = i;
                while j < len {
                    let c2 = text[j..].chars().next().unwrap();
                    if is_cjk_num_char(c2) && !c2.is_ascii_digit() {
                        j += c2.len_utf8();
                    } else {
                        break;
                    }
                }
                if let Some(iv) = parse_cjk_integer(&text[i..j]) {
                    if let Some(v) = iv.checked_mul(NUM_SCALE) {
                        out.push(v);
                    }
                }
                i = j;
                continue;
            }
        }
        i += ch_len;
    }
    // 英文拼写整数词（支持多词复合如 `two hundred`、`twenty five`、`two hundred and fifty`）
    let toks: Vec<&str> = text
        .split(|c: char| !c.is_ascii_alphabetic() && c != '-')
        .filter(|s| !s.is_empty())
        .collect();
    let mut k = 0usize;
    while k < toks.len() {
        let low = toks[k].to_ascii_lowercase();
        let first_seg = low.split('-').next().unwrap_or("").to_string();
        if !matches!(low.as_str(), "a" | "an" | "and" | "cent" | "cents")
            && parse_latin_word_integer(&[first_seg.as_str()]).is_some()
        {
            let mut group: Vec<String> = vec![low];
            let mut m = k + 1;
            while m < toks.len() {
                let nxt = toks[m].to_ascii_lowercase();
                let nxt_first = nxt.split('-').next().unwrap_or("");
                if nxt == "and" {
                    if m + 1 < toks.len()
                        && matches!(
                            group.last().map(|s| s.as_str()),
                            Some("hundred" | "thousand" | "million" | "billion")
                        )
                        && parse_latin_word_integer(&[
                            toks[m + 1].to_ascii_lowercase().split('-').next().unwrap_or(""),
                        ])
                        .is_some()
                    {
                        group.push(nxt);
                        m += 1;
                        continue;
                    }
                    break;
                }
                if !matches!(nxt.as_str(), "a" | "an" | "cent" | "cents")
                    && parse_latin_word_integer(&[nxt_first]).is_some()
                {
                    group.push(nxt);
                    m += 1;
                } else {
                    break;
                }
            }
            let refs: Vec<&str> = group.iter().map(|s| s.as_str()).collect();
            if let Some(iv) = parse_latin_word_integer(&refs) {
                if let Some(v) = iv.checked_mul(NUM_SCALE) {
                    out.push(v);
                }
                k = m;
                continue;
            } else if let Some(iv) = parse_latin_word_integer(&[first_seg.as_str()]) {
                if let Some(v) = iv.checked_mul(NUM_SCALE) {
                    out.push(v);
                }
            }
        }
        k += 1;
    }
    out
}

fn extract_sentence_quantities(text: &str) -> Vec<SentenceQuantity> {
    let mut raw: Vec<SentenceQuantity> = Vec::new();
    let bytes = text.as_bytes();
    let len = text.len();

    // 1) 扫描阿拉伯数字金额/百分比/计数（支持 `A$`/`C$`/`US$`/`HK$`、千位空格分组 `1 245,13 €`、数量级 `万`/`亿`/`million`、后置 ISO `50 USD`/`100 RMB`、连字符 `3-item`/`50-dollar`、负百分比 `-10%` 与区间左端 `10至20美元`）
    let mut i = 0usize;
    while i < len {
        let ch = text[i..].chars().next().unwrap();
        let ch_len = ch.len_utf8();
        let consume_num_span = |start: usize| -> (usize, &str) {
            let mut j = start;
            let mut has_sep = false;
            let mut first_group_len = 0usize;
            let mut first_group_starts_zero = false;
            let mut in_first_group = true;
            while j < len {
                let c2 = text[j..].chars().next().unwrap();
                if c2.is_ascii_digit() {
                    if in_first_group {
                        if first_group_len == 0 && c2 == '0' {
                            first_group_starts_zero = true;
                        }
                        first_group_len += 1;
                    }
                    j += 1;
                } else if matches!(c2, '.' | ',') {
                    has_sep = true;
                    in_first_group = false;
                    j += 1;
                } else if c2.is_whitespace()
                    && j > start
                    && !has_sep
                    && first_group_len >= 1
                    && first_group_len <= 3
                    && !first_group_starts_zero
                {
                    // 仅当尚无小数分隔符、首组 1..=3 位且非 0 开头、且后接精确 3 位千位组并紧跟小数/另组千位/币号/标点（绝非 `%` 或 `365 days`）时才吸收
                    let after_ws = &text[j + c2.len_utf8()..];
                    let d4: Vec<char> = after_ws.chars().take(4).collect();
                    let three_digits = d4.len() >= 3
                        && d4[0].is_ascii_digit()
                        && d4[1].is_ascii_digit()
                        && d4[2].is_ascii_digit()
                        && !d4.get(3).is_some_and(|c| c.is_ascii_digit());
                    if three_digits {
                        let after3 = &after_ws[3..];
                        let after3_trim = after3.trim_start();
                        let next_ch = after3.chars().next();
                        let valid_follow = match next_ch {
                            None => true,
                            Some('%' | '％') => false,
                            Some('.' | ',' | ';' | ':' | ')' | '。' | '，' | '；') => true,
                            Some(c) if "$€£¥￥₽₹₩".contains(c) => true,
                            Some(c) if c.is_whitespace() => {
                                // 后接另一 3 位千位组，或币号/ISO 币种/中文币词
                                let next3: Vec<char> = after3_trim.chars().take(4).collect();
                                let more_thou = next3.len() >= 3
                                    && next3[0].is_ascii_digit()
                                    && next3[1].is_ascii_digit()
                                    && next3[2].is_ascii_digit()
                                    && !next3.get(3).is_some_and(|x| x.is_ascii_digit());
                                let curr_follow = after3_trim.chars().next().is_some_and(|x| "$€£¥￥₽₹₩元".contains(x))
                                    || ["usd", "eur", "gbp", "cny", "rmb", "jpy", "aud", "cad", "hkd", "sgd"]
                                        .iter()
                                        .any(|code| {
                                            after3_trim.to_ascii_lowercase().starts_with(code)
                                                && !after3_trim[code.len()..].chars().next().is_some_and(|x| x.is_ascii_alphanumeric())
                                        });
                                more_thou || curr_follow
                            }
                            _ => false,
                        };
                        if valid_follow {
                            in_first_group = false;
                            j += c2.len_utf8();
                        } else {
                            break;
                        }
                    } else {
                        break;
                    }
                } else {
                    break;
                }
            }
            let s = text[start..j].trim_end_matches(|c: char| matches!(c, '.' | ',') || c.is_whitespace());
            (start + s.len(), s)
        };
        // 1a) 1..=2 字母美元/比索前缀（如 `A$84.57`、`C$50`、`US$12.13`、`HK$45.00`、`R$20`）及单符号前缀（含 `$10 million`、`¥50万`）
        let mut pref_curr: Option<(CurrencyUnit, usize)> = None;
        if ch.is_ascii_uppercase() {
            let prev_ok = i == 0
                || !text[..i]
                    .chars()
                    .next_back()
                    .is_some_and(|p| p.is_ascii_alphanumeric());
            if prev_ok {
                for &(p, u) in &[
                    ("US$", CurrencyUnit::Usd),
                    ("AU$", CurrencyUnit::Aud),
                    ("CA$", CurrencyUnit::Cad),
                    ("HK$", CurrencyUnit::Hkd),
                    ("A$", CurrencyUnit::Aud),
                    ("C$", CurrencyUnit::Cad),
                    ("S$", CurrencyUnit::Sgd),
                    ("R$", CurrencyUnit::Brl),
                ] {
                    if text[i..].starts_with(p) {
                        pref_curr = Some((u, i + p.len()));
                        break;
                    }
                }
            }
        }
        if pref_curr.is_none() && matches!(ch, '$' | '€' | '£' | '¥' | '￥' | '₩' | '₽' | '₹') {
            let u = match ch {
                '$' => CurrencyUnit::GenericDollar,
                '€' => CurrencyUnit::Eur,
                '£' => CurrencyUnit::Gbp,
                '¥' | '￥' => CurrencyUnit::CnyOrJpy,
                '₩' => CurrencyUnit::Krw,
                '₽' => CurrencyUnit::Rub,
                '₹' => CurrencyUnit::Inr,
                _ => CurrencyUnit::GenericDollar,
            };
            pref_curr = Some((u, i + ch_len));
        }
        // 辅助：前置币号/ISO 币种区间省略右端币号（如 `$10-20`、`$10–20`、`$10 to 20`、`A$10-20`、`USD 10-20`）时，同步继承左端币种提取右端数值；
        // 严格排除 `$12.50 -10%`（右端紧跟 `%`）、三段日期（右端紧跟 `-数字`）及右端自带其他币种/量纲/时长单位（如 `$10 - 20 days`）
        let try_consume_inherited_money_range_rhs =
            |actual_end: usize, unit: CurrencyUnit, raw_out: &mut Vec<SentenceQuantity>| -> usize {
                let rem_raw = &text[actual_end..];
                let rem_trim = rem_raw.trim_start();
                let rem_ws = rem_raw.len() - rem_trim.len();
                let after_sep: Option<&str> = ["–", "—", "~", "～", "至", "到"]
                    .iter()
                    .find_map(|&sep| rem_trim.strip_prefix(sep))
                    .or_else(|| {
                        if let Some(rest) = rem_trim.strip_prefix('-') {
                            Some(rest)
                        } else {
                            let rb = rem_trim.as_bytes();
                            if rem_ws > 0
                                && rb.len() >= 3
                                && rb[..2].eq_ignore_ascii_case(b"to")
                                && rb[2].is_ascii_whitespace()
                            {
                                Some(&rem_trim[2..])
                            } else {
                                None
                            }
                        }
                    });
                let Some(after_s) = after_sep else {
                    return actual_end;
                };
                let rhs_trim = after_s.trim_start();
                if !rhs_trim.as_bytes().first().is_some_and(|b| b.is_ascii_digit()) {
                    return actual_end;
                }
                let rhs_start = actual_end + rem_ws + (rem_trim.len() - rhs_trim.len());
                let (mut rhs_end, rhs_num_str) = consume_num_span(rhs_start);
                if rhs_num_str.is_empty() {
                    return actual_end;
                }
                let rhs_after_raw = &text[rhs_end..];
                let is_three_part_date = rhs_after_raw.as_bytes().first() == Some(&b'-')
                    && rhs_after_raw.as_bytes().get(1).is_some_and(|b| b.is_ascii_digit());
                if is_three_part_date || rhs_after_raw.starts_with('/') || rhs_after_raw.starts_with(':') {
                    return actual_end;
                }
                let Some(mut v2) = parse_ascii_decimal_e9(rhs_num_str) else {
                    return actual_end;
                };
                let (mult2, m_len2) = consume_quantity_scale_multiplier(rhs_after_raw);
                if mult2 > 1 {
                    if let Some(sv2) = v2.checked_mul(mult2) {
                        v2 = sv2;
                        rhs_end += m_len2;
                    } else {
                        return actual_end;
                    }
                }
                let rhs_after_trim = text[rhs_end..].trim_start();
                if rhs_after_trim
                    .chars()
                    .next()
                    .is_some_and(|c| matches!(c, '%' | '％' | '€' | '£' | '₽' | '=' | '$' | '¥' | '￥'))
                {
                    return actual_end;
                }
                if [
                    "美元", "美金", "欧元", "歐元", "英镑", "英鎊", "日元", "韩元", "港币", "澳元", "加元",
                    "人民币", "块钱", "塊錢", "元", "圆", "圓", "折", "天", "日", "周", "週", "月", "年",
                    "小时", "小時", "分钟", "分鐘", "件", "份", "盒", "箱", "台", "个", "個",
                ]
                .iter()
                .any(|p| rhs_after_trim.starts_with(p))
                {
                    return actual_end;
                }
                let first_word = rhs_after_trim
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .next()
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(
                    first_word.as_str(),
                    "percent" | "dollars" | "dollar" | "euros" | "euro" | "pounds" | "pound"
                        | "yuan" | "yen" | "usd" | "eur" | "gbp" | "cny" | "rmb" | "jpy" | "krw"
                        | "aud" | "cad" | "hkd" | "sgd"
                        | "days" | "day" | "weeks" | "week" | "months" | "month" | "years" | "year"
                        | "hours" | "hour" | "minutes" | "minute" | "min"
                        | "items" | "item" | "pieces" | "piece" | "units" | "unit"
                        | "kg" | "g" | "lb" | "lbs" | "oz" | "ml" | "l"
                ) {
                    return actual_end;
                }
                raw_out.push(SentenceQuantity {
                    value_e9: v2,
                    role: SentenceQuantityRole::Money(unit),
                    start: rhs_start,
                    end: rhs_end,
                });
                rhs_end
            };

        if let Some((unit, mut j)) = pref_curr {
            while j < len && text[j..].starts_with(' ') {
                j += 1;
            }
            let (mut actual_end, num_str) = consume_num_span(j);
            if !num_str.is_empty() {
                if let Some(mut v) = parse_ascii_decimal_e9(num_str) {
                    let (mult, m_len) = consume_quantity_scale_multiplier(&text[actual_end..]);
                    if mult > 1 {
                        if let Some(scaled) = v.checked_mul(mult) {
                            v = scaled;
                            actual_end += m_len;
                        }
                    }
                    raw.push(SentenceQuantity {
                        value_e9: v,
                        role: SentenceQuantityRole::Money(unit),
                        start: i,
                        end: actual_end,
                    });
                    i = try_consume_inherited_money_range_rhs(actual_end, unit, &mut raw);
                    continue;
                }
            }
        }
        // 1b) 前缀 ISO 币种（如 `CNY 100`、`USD 50`、`EUR 25.50`、`USD 10 million`、`USD 10-20`）
        if ch.is_ascii_alphabetic() {
            let prev_ok = i == 0
                || !text[..i]
                    .chars()
                    .next_back()
                    .is_some_and(|p| p.is_ascii_alphanumeric());
            if prev_ok {
                let mut w_end = i;
                while w_end < len && bytes[w_end].is_ascii_alphabetic() {
                    w_end += 1;
                }
                let word = &text[i..w_end];
                let iso_unit = match word.to_ascii_lowercase().as_str() {
                    "usd" => Some(CurrencyUnit::Usd),
                    "eur" => Some(CurrencyUnit::Eur),
                    "gbp" => Some(CurrencyUnit::Gbp),
                    "cny" | "rmb" => Some(CurrencyUnit::Cny),
                    "jpy" => Some(CurrencyUnit::Jpy),
                    "krw" => Some(CurrencyUnit::Krw),
                    "aud" => Some(CurrencyUnit::Aud),
                    "cad" => Some(CurrencyUnit::Cad),
                    "hkd" => Some(CurrencyUnit::Hkd),
                    "sgd" => Some(CurrencyUnit::Sgd),
                    _ => None,
                };
                if let Some(unit) = iso_unit {
                    let mut j = w_end;
                    while j < len && text[j..].starts_with(' ') {
                        j += 1;
                    }
                    let (mut actual_end, num_str) = consume_num_span(j);
                    if !num_str.is_empty() {
                        if let Some(mut v) = parse_ascii_decimal_e9(num_str) {
                            let (mult, m_len) = consume_quantity_scale_multiplier(&text[actual_end..]);
                            if mult > 1 {
                                if let Some(scaled) = v.checked_mul(mult) {
                                    v = scaled;
                                    actual_end += m_len;
                                }
                            }
                            raw.push(SentenceQuantity {
                                value_e9: v,
                                role: SentenceQuantityRole::Money(unit),
                                start: i,
                                end: actual_end,
                            });
                            i = try_consume_inherited_money_range_rhs(actual_end, unit, &mut raw);
                            continue;
                        }
                    }
                }
            }
        }
        // 1c) 数字 + 可选数量级乘数 + 后缀币种 / ISO 币种 / `%` / `折` / 计数量词 / 区间左端
        if ch.is_ascii_digit() {
            let prev_char = text[..i].chars().next_back();
            let mut is_neg_pct_or_num = false;
            let mut span_start = i;
            let attached_prefix = if let Some(p) = prev_char {
                if matches!(p, '-' | '−') {
                    // 仅当 `-` 前紧邻字母或数字时视为日期/编码连字符；紧邻 `%`/`％` 为区间连字符（如 `10%-20%`）；其余视为负号（如 `-10%`）
                    let before_sign = &text[..i - p.len_utf8()];
                    match before_sign.chars().next_back() {
                        Some(b) if b.is_ascii_alphanumeric() => true,
                        Some('%' | '％') => false,
                        _ => {
                            is_neg_pct_or_num = true;
                            span_start = i - p.len_utf8();
                            false
                        }
                    }
                } else {
                    p.is_ascii_alphanumeric() || matches!(p, '/' | ':' | '$' | '€' | '£' | '¥' | '￥')
                }
            } else {
                false
            };
            let match_rhs_range_role = |rhs_tail: &str, rhs_num_start: usize| -> Option<(SentenceQuantityRole, usize)> {
                if rhs_tail.starts_with('%') || rhs_tail.starts_with('％') {
                    return Some((SentenceQuantityRole::Percent, rhs_tail.chars().next().unwrap().len_utf8()));
                }
                for &(suf, unit) in &[
                    ("美元", CurrencyUnit::Usd), ("美金", CurrencyUnit::Usd),
                    ("欧元", CurrencyUnit::Eur), ("歐元", CurrencyUnit::Eur),
                    ("英镑", CurrencyUnit::Gbp), ("英鎊", CurrencyUnit::Gbp),
                    ("日元", CurrencyUnit::Jpy), ("韩元", CurrencyUnit::Krw),
                    ("港币", CurrencyUnit::Hkd), ("澳元", CurrencyUnit::Aud),
                    ("加元", CurrencyUnit::Cad), ("人民币", CurrencyUnit::Cny),
                    ("块钱", CurrencyUnit::Cny), ("塊錢", CurrencyUnit::Cny),
                    ("元", CurrencyUnit::CnyOrJpy), ("圆", CurrencyUnit::CnyOrJpy), ("圓", CurrencyUnit::CnyOrJpy),
                    ("€", CurrencyUnit::Eur), ("£", CurrencyUnit::Gbp), ("₽", CurrencyUnit::Rub),
                ] {
                    if rhs_tail.starts_with(suf) {
                        if matches!(suf, "元" | "圆" | "圓")
                            && is_non_money_yuan_context(text, rhs_num_start, &rhs_tail[suf.len()..])
                        {
                            continue;
                        }
                        return Some((SentenceQuantityRole::Money(unit), suf.len()));
                    }
                }
                let low_r = rhs_tail.to_ascii_lowercase();
                for &(word, role) in &[
                    ("us dollars", SentenceQuantityRole::Money(CurrencyUnit::Usd)),
                    ("us dollar", SentenceQuantityRole::Money(CurrencyUnit::Usd)),
                    ("dollars", SentenceQuantityRole::Money(CurrencyUnit::Usd)),
                    ("dollar", SentenceQuantityRole::Money(CurrencyUnit::Usd)),
                    ("euros", SentenceQuantityRole::Money(CurrencyUnit::Eur)),
                    ("euro", SentenceQuantityRole::Money(CurrencyUnit::Eur)),
                    ("pounds", SentenceQuantityRole::Money(CurrencyUnit::Gbp)),
                    ("pound", SentenceQuantityRole::Money(CurrencyUnit::Gbp)),
                    ("yuan", SentenceQuantityRole::Money(CurrencyUnit::Cny)),
                    ("yen", SentenceQuantityRole::Money(CurrencyUnit::Jpy)),
                    ("usd", SentenceQuantityRole::Money(CurrencyUnit::Usd)),
                    ("eur", SentenceQuantityRole::Money(CurrencyUnit::Eur)),
                    ("gbp", SentenceQuantityRole::Money(CurrencyUnit::Gbp)),
                    ("cny", SentenceQuantityRole::Money(CurrencyUnit::Cny)),
                    ("rmb", SentenceQuantityRole::Money(CurrencyUnit::Cny)),
                    ("jpy", SentenceQuantityRole::Money(CurrencyUnit::Jpy)),
                    ("krw", SentenceQuantityRole::Money(CurrencyUnit::Krw)),
                    ("aud", SentenceQuantityRole::Money(CurrencyUnit::Aud)),
                    ("cad", SentenceQuantityRole::Money(CurrencyUnit::Cad)),
                    ("hkd", SentenceQuantityRole::Money(CurrencyUnit::Hkd)),
                    ("sgd", SentenceQuantityRole::Money(CurrencyUnit::Sgd)),
                    ("percent", SentenceQuantityRole::Percent),
                    ("per cent", SentenceQuantityRole::Percent),
                    ("items", SentenceQuantityRole::CountedLimit),
                    ("item", SentenceQuantityRole::CountedLimit),
                    ("pieces", SentenceQuantityRole::CountedLimit),
                    ("piece", SentenceQuantityRole::CountedLimit),
                    ("units", SentenceQuantityRole::CountedLimit),
                    ("unit", SentenceQuantityRole::CountedLimit),
                ] {
                    if low_r.starts_with(word)
                        && !low_r[word.len()..].chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
                    {
                        return Some((role, word.len()));
                    }
                }
                for suf in ["件", "份", "盒", "箱", "台", "个", "個"] {
                    if rhs_tail.starts_with(suf) {
                        return Some((SentenceQuantityRole::CountedLimit, suf.len()));
                    }
                }
                None
            };
            if !attached_prefix {
                let (mut num_end, num_str) = consume_num_span(i);
                let tail0 = &text[num_end..];
                let is_hyphen_digit = tail0.starts_with('-')
                    && tail0[1..].chars().next().is_some_and(|c| c.is_ascii_digit());
                // 非三段日期的连字符数值区间（如 `10-20%`、`10-20美元`、`10-20 dollars`、`10-20 USD`）：同步提取左右两端
                if is_hyphen_digit && !is_neg_pct_or_num && !num_str.is_empty() {
                    let rhs_start = num_end + 1;
                    let (rhs_end, rhs_num_str) = consume_num_span(rhs_start);
                    let rhs_after = &text[rhs_end..];
                    let is_three_part_date = rhs_after.starts_with('-')
                        && rhs_after[1..].chars().next().is_some_and(|c| c.is_ascii_digit());
                    if !is_three_part_date
                        && !rhs_after.starts_with('/')
                        && !rhs_after.starts_with(':')
                        && !rhs_num_str.is_empty()
                    {
                        let rhs_trim = rhs_after.trim_start();
                        let rhs_ws = rhs_after.len() - rhs_trim.len();
                        if let Some((role, role_len)) = match_rhs_range_role(rhs_trim, rhs_start) {
                            if let (Some(v1), Some(v2)) = (
                                parse_ascii_decimal_e9(num_str),
                                parse_ascii_decimal_e9(rhs_num_str),
                            ) {
                                let rhs_full_end = rhs_end + rhs_ws + role_len;
                                raw.push(SentenceQuantity { value_e9: v1, role, start: span_start, end: num_end });
                                raw.push(SentenceQuantity { value_e9: v2, role, start: rhs_start, end: rhs_full_end });
                                i = rhs_full_end;
                                continue;
                            }
                        }
                    }
                }
                let skip_date_time = tail0.starts_with('/') || tail0.starts_with(':') || is_hyphen_digit;
                if !skip_date_time && !num_str.is_empty() {
                    if let Some(mut v) = parse_ascii_decimal_e9(num_str) {
                        // 吸收数量级乘数（如 `50万元`、`20万美元`、`1.5亿元`、`10 million dollars`）
                        let (mult, m_len) = consume_quantity_scale_multiplier(&text[num_end..]);
                        let mut scaled_ok = true;
                        if mult > 1 {
                            if let Some(sv) = v.checked_mul(mult) {
                                v = sv;
                                num_end += m_len;
                            } else {
                                scaled_ok = false;
                            }
                        }
                        if scaled_ok {
                            let tail = &text[num_end..];
                            let mut tail_trim = tail.trim_start();
                            let mut ws_len = tail.len() - tail_trim.len();
                            // 兼容连字符复合修饰（如 `3-item`、`50-dollar`、`20-percent`）
                            if let Some(after_dash) = tail_trim.strip_prefix('-') {
                                if after_dash.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
                                    ws_len += 1;
                                    tail_trim = after_dash;
                                }
                            }
                            // 兼容中文概数词 `50多美元` / `100余元`
                            if let Some(after_approx) = tail_trim.strip_prefix('多').or_else(|| tail_trim.strip_prefix('余')).or_else(|| tail_trim.strip_prefix('餘')) {
                                ws_len += tail_trim.len() - after_approx.len();
                                tail_trim = after_approx;
                            }
                            let mut matched_role: Option<(SentenceQuantityRole, usize)> = None;
                            if tail_trim.starts_with('%') || tail_trim.starts_with('％') {
                                let sl = tail_trim.chars().next().unwrap().len_utf8();
                                if is_neg_pct_or_num {
                                    v = -v;
                                }
                                matched_role = Some((SentenceQuantityRole::Percent, num_end + ws_len + sl));
                            } else if tail_trim.starts_with('折')
                                && mult == 1
                                && !is_neg_pct_or_num
                                && !is_non_discount_zhe_context(&tail_trim['折'.len_utf8()..])
                            {
                                if let Some(off_pct) = cjk_or_ascii_zhe_to_discount_pct_e9(num_str) {
                                    v = off_pct;
                                    matched_role = Some((SentenceQuantityRole::Percent, num_end + ws_len + '折'.len_utf8()));
                                }
                            } else {
                                for &(suf, unit) in &[
                                    ("美元", CurrencyUnit::Usd),
                                    ("美金", CurrencyUnit::Usd),
                                    ("欧元", CurrencyUnit::Eur),
                                    ("歐元", CurrencyUnit::Eur),
                                    ("英镑", CurrencyUnit::Gbp),
                                    ("英鎊", CurrencyUnit::Gbp),
                                    ("日元", CurrencyUnit::Jpy),
                                    ("韩元", CurrencyUnit::Krw),
                                    ("港币", CurrencyUnit::Hkd),
                                    ("澳元", CurrencyUnit::Aud),
                                    ("加元", CurrencyUnit::Cad),
                                    ("人民币", CurrencyUnit::Cny),
                                    ("块钱", CurrencyUnit::Cny),
                                    ("塊錢", CurrencyUnit::Cny),
                                    ("元", CurrencyUnit::CnyOrJpy),
                                    ("圆", CurrencyUnit::CnyOrJpy),
                                    ("圓", CurrencyUnit::CnyOrJpy),
                                    ("€", CurrencyUnit::Eur),
                                    ("£", CurrencyUnit::Gbp),
                                    ("₽", CurrencyUnit::Rub),
                                ] {
                                    if tail_trim.starts_with(suf) {
                                        let after_suf = &tail_trim[suf.len()..];
                                        if matches!(suf, "元" | "圆" | "圓")
                                            && is_non_money_yuan_context(text, i, after_suf)
                                        {
                                            continue;
                                        }
                                        let mut end_pos = num_end + ws_len + suf.len();
                                        // 兼容阿拉伯数字复式辅币（如 `25美元50美分`、`25欧元50欧分`、`25英镑50便士`）
                                        let minor_opt = match unit {
                                            CurrencyUnit::Usd => Some("美分"),
                                            CurrencyUnit::Eur => Some("欧分"),
                                            CurrencyUnit::Gbp => Some("便士"),
                                            _ => None,
                                        };
                                        if let Some(minor_suf) = minor_opt {
                                            let rem = &text[end_pos..];
                                            let mut dk = 0usize;
                                            while dk < rem.len() && rem.as_bytes()[dk].is_ascii_digit() {
                                                dk += 1;
                                            }
                                            if dk > 0 && rem[dk..].starts_with(minor_suf) {
                                                if let Ok(cv) = rem[..dk].parse::<i128>() {
                                                    if (0..100).contains(&cv) {
                                                        if let Some(total) = v.checked_add(cv * (NUM_SCALE / 100)) {
                                                            v = total;
                                                            end_pos += dk + minor_suf.len();
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        matched_role = Some((SentenceQuantityRole::Money(unit), end_pos));
                                        break;
                                    }
                                }
                                if matched_role.is_none() {
                                    let low_t = tail_trim.to_ascii_lowercase();
                                    for &(word, role) in &[
                                        ("us dollars", SentenceQuantityRole::Money(CurrencyUnit::Usd)),
                                        ("us dollar", SentenceQuantityRole::Money(CurrencyUnit::Usd)),
                                        ("dollars", SentenceQuantityRole::Money(CurrencyUnit::Usd)),
                                        ("dollar", SentenceQuantityRole::Money(CurrencyUnit::Usd)),
                                        ("euros", SentenceQuantityRole::Money(CurrencyUnit::Eur)),
                                        ("euro", SentenceQuantityRole::Money(CurrencyUnit::Eur)),
                                        ("pounds", SentenceQuantityRole::Money(CurrencyUnit::Gbp)),
                                        ("pound", SentenceQuantityRole::Money(CurrencyUnit::Gbp)),
                                        ("yuan", SentenceQuantityRole::Money(CurrencyUnit::Cny)),
                                        ("yen", SentenceQuantityRole::Money(CurrencyUnit::Jpy)),
                                        ("usd", SentenceQuantityRole::Money(CurrencyUnit::Usd)),
                                        ("eur", SentenceQuantityRole::Money(CurrencyUnit::Eur)),
                                        ("gbp", SentenceQuantityRole::Money(CurrencyUnit::Gbp)),
                                        ("cny", SentenceQuantityRole::Money(CurrencyUnit::Cny)),
                                        ("rmb", SentenceQuantityRole::Money(CurrencyUnit::Cny)),
                                        ("jpy", SentenceQuantityRole::Money(CurrencyUnit::Jpy)),
                                        ("krw", SentenceQuantityRole::Money(CurrencyUnit::Krw)),
                                        ("aud", SentenceQuantityRole::Money(CurrencyUnit::Aud)),
                                        ("cad", SentenceQuantityRole::Money(CurrencyUnit::Cad)),
                                        ("hkd", SentenceQuantityRole::Money(CurrencyUnit::Hkd)),
                                        ("sgd", SentenceQuantityRole::Money(CurrencyUnit::Sgd)),
                                        ("percent", SentenceQuantityRole::Percent),
                                        ("per cent", SentenceQuantityRole::Percent),
                                        ("items", SentenceQuantityRole::CountedLimit),
                                        ("item", SentenceQuantityRole::CountedLimit),
                                        ("pieces", SentenceQuantityRole::CountedLimit),
                                        ("piece", SentenceQuantityRole::CountedLimit),
                                        ("units", SentenceQuantityRole::CountedLimit),
                                        ("unit", SentenceQuantityRole::CountedLimit),
                                    ] {
                                        if low_t.starts_with(word) {
                                            let after = &low_t[word.len()..];
                                            if after.is_empty() || !after.chars().next().unwrap().is_ascii_alphanumeric() {
                                                let mut end_pos = num_end + ws_len + word.len();
                                                // 兼容 `25 dollars and 50 cents`
                                                if matches!(role, SentenceQuantityRole::Money(CurrencyUnit::Usd | CurrencyUnit::Eur | CurrencyUnit::Gbp)) {
                                                    let after_orig = &text[end_pos..];
                                                    let at = after_orig.trim_start();
                                                    let a_ws = after_orig.len() - at.len();
                                                    let after_and = if at.to_ascii_lowercase().starts_with("and ") {
                                                        &at[4..]
                                                    } else {
                                                        at
                                                    };
                                                    let a2 = after_and.trim_start();
                                                    let mut dk = 0usize;
                                                    while dk < a2.len() && a2.as_bytes()[dk].is_ascii_digit() {
                                                        dk += 1;
                                                    }
                                                    if dk > 0 {
                                                        let after_c = a2[dk..].trim_start();
                                                        let after_c_low = after_c.to_ascii_lowercase();
                                                        for cw in ["cents", "cent", "pence", "penny"] {
                                                            if after_c_low.starts_with(cw)
                                                                && !after_c_low[cw.len()..].chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
                                                            {
                                                                if let Ok(cv) = a2[..dk].parse::<i128>() {
                                                                    if (0..100).contains(&cv) {
                                                                        if let Some(total) = v.checked_add(cv * (NUM_SCALE / 100)) {
                                                                            v = total;
                                                                            let consumed = (after_orig.len() - after_c.len()) + cw.len();
                                                                            end_pos += consumed.max(a_ws);
                                                                        }
                                                                    }
                                                                }
                                                                break;
                                                            }
                                                        }
                                                    }
                                                }
                                                matched_role = Some((role, end_pos));
                                                break;
                                            }
                                        }
                                    }
                                }
                                if matched_role.is_none() {
                                    for suf in ["件", "份", "盒", "箱", "台", "个", "個"] {
                                        if tail_trim.starts_with(suf) {
                                            matched_role = Some((SentenceQuantityRole::CountedLimit, num_end + ws_len + suf.len()));
                                            break;
                                        }
                                    }
                                }
                                // 区间省略左侧单位（如 `10至20美元`、`10到20元`、`10~20%`、`10 to 20 dollars`、`10 to 20%`、`10 - 20%`）：向后窥视右端单位并同步标定左端
                                if matched_role.is_none() && !is_neg_pct_or_num {
                                    let after_range_sep: Option<&str> = ["至", "到", "~", "～", "–", "—"]
                                        .iter()
                                        .find_map(|&sep| tail_trim.strip_prefix(sep))
                                        .or_else(|| {
                                            let tb = tail_trim.as_bytes();
                                            if ws_len > 0
                                                && tb.len() >= 3
                                                && tb[..2].eq_ignore_ascii_case(b"to")
                                                && tb[2].is_ascii_whitespace()
                                            {
                                                Some(&tail_trim[2..])
                                            } else if ws_len > 0 && tail_trim.starts_with("- ") {
                                                Some(&tail_trim[1..])
                                            } else {
                                                None
                                            }
                                        });
                                    if let Some(after_sep) = after_range_sep {
                                        let rhs_trim = after_sep.trim_start();
                                        let rhs_offset = num_end + ws_len + (tail_trim.len() - rhs_trim.len());
                                        if rhs_trim.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                                            let (rhs_end, _) = consume_num_span(rhs_offset);
                                            let rhs_after = &text[rhs_end..];
                                            let is_three_part_date = rhs_after.starts_with('-')
                                                && rhs_after[1..].chars().next().is_some_and(|c| c.is_ascii_digit());
                                            if !is_three_part_date {
                                                let rhs_tail = rhs_after.trim_start();
                                                if let Some((role, _)) = match_rhs_range_role(rhs_tail, rhs_offset) {
                                                    matched_role = Some((role, num_end));
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            if let Some((role, end_pos)) = matched_role {
                                raw.push(SentenceQuantity { value_e9: v, role, start: span_start, end: end_pos });
                                i = end_pos.max(num_end);
                                continue;
                            }
                        }
                    }
                }
            }
        }
        i += ch_len;
    }

    // 2) 扫描中文拼写金额 / 财务大写收据 / 百分比 / 折数 / 计数量词
    let mut ci = 0usize;
    while ci < len {
        let ch = text[ci..].chars().next().unwrap();
        let ch_len = ch.len_utf8();
        if text[ci..].starts_with("百分之") {
            let nstart = ci + "百分之".len();
            let mut nj = nstart;
            while nj < len {
                let c2 = text[nj..].chars().next().unwrap();
                if is_cjk_num_char(c2) || c2.is_ascii_digit() || c2 == '.' {
                    nj += c2.len_utf8();
                } else {
                    break;
                }
            }
            if nj > nstart {
                if let Some(v) = parse_cjk_decimal_e9(&text[nstart..nj]) {
                    raw.push(SentenceQuantity {
                        value_e9: v,
                        role: SentenceQuantityRole::Percent,
                        start: ci,
                        end: nj,
                    });
                    ci = nj;
                    continue;
                }
            }
        }
        // 严禁在 ASCII 数字/小数点后以孤立 `万`/`亿` 切入分支 2（如 `50万元` 已由分支 1c 完整吸收）
        let prev_is_ascii_num = ci > 0 && text[..ci].chars().next_back().is_some_and(|p| p.is_ascii_digit() || p == '.');
        if is_cjk_num_char(ch) && !ch.is_ascii_digit() && !prev_is_ascii_num {
            let mut nj = ci;
            while nj < len {
                let c2 = text[nj..].chars().next().unwrap();
                if is_cjk_num_char(c2) && !c2.is_ascii_digit() {
                    nj += c2.len_utf8();
                } else {
                    break;
                }
            }
            let num_slice = &text[ci..nj];
            let tail = &text[nj..];
            let mut matched = false;
            // 2a) 优先匹配人民币票据大写（如 `壹佰贰拾叁元肆角伍分`、`壹佰元整`、`五十元零五分`）
            if tail.starts_with('元') || tail.starts_with('圆') || tail.starts_with('圓') {
                let yuan_len = tail.chars().next().unwrap().len_utf8();
                let mut r_end = nj + yuan_len;
                let mut has_rmb_tail = false;
                loop {
                    let rem = &text[r_end..];
                    if let Some(first_c) = rem.chars().next() {
                        if is_cjk_num_char(first_c) || matches!(first_c, '角' | '毛' | '分' | '整' | '正') {
                            if matches!(first_c, '角' | '毛' | '分' | '整' | '正') {
                                has_rmb_tail = true;
                            }
                            r_end += first_c.len_utf8();
                            if matches!(first_c, '整' | '正' | '分') {
                                break;
                            }
                            continue;
                        }
                    }
                    break;
                }
                if has_rmb_tail {
                    if let Some(v) = parse_cjk_rmb_parts_e9(&text[ci..r_end]) {
                        raw.push(SentenceQuantity {
                            value_e9: v,
                            role: SentenceQuantityRole::Money(CurrencyUnit::Cny),
                            start: ci,
                            end: r_end,
                        });
                        ci = r_end;
                        matched = true;
                    }
                }
            }
            if matched {
                continue;
            }
            // 2b) 复式美元/欧元/英镑辅币（如 `二十五美元五十美分`）
            for &(major, minor, unit) in &[
                ("美元", "美分", CurrencyUnit::Usd),
                ("美金", "美分", CurrencyUnit::Usd),
                ("欧元", "欧分", CurrencyUnit::Eur),
                ("歐元", "歐分", CurrencyUnit::Eur),
                ("英镑", "便士", CurrencyUnit::Gbp),
            ] {
                if let Some(after_m) = tail.strip_prefix(major) {
                    let mut mj = 0usize;
                    while mj < after_m.len() {
                        let c2 = after_m[mj..].chars().next().unwrap();
                        if is_cjk_num_char(c2) && !c2.is_ascii_digit() {
                            mj += c2.len_utf8();
                        } else {
                            break;
                        }
                    }
                    if mj > 0 && after_m[mj..].starts_with(minor) {
                        if let (Some(mv), Some(cv)) = (parse_cjk_decimal_e9(num_slice), parse_cjk_integer(&after_m[..mj])) {
                            if (0..100).contains(&cv) {
                                if let Some(total) = mv.checked_add(cv * (NUM_SCALE / 100)) {
                                    let end_pos = nj + major.len() + mj + minor.len();
                                    raw.push(SentenceQuantity {
                                        value_e9: total,
                                        role: SentenceQuantityRole::Money(unit),
                                        start: ci,
                                        end: end_pos,
                                    });
                                    ci = end_pos;
                                    matched = true;
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            if matched {
                continue;
            }
            // 2c) 中文折数（如 `八折` → `20%`、`七五折` → `25%`，排除 `一波三折` 与 `三折页`/`三折手机`/`三折伞` 等非折扣词）
            if tail.starts_with('折')
                && !text[..ci].ends_with("一波")
                && !is_non_discount_zhe_context(&tail['折'.len_utf8()..])
            {
                if let Some(off_pct) = cjk_or_ascii_zhe_to_discount_pct_e9(num_slice) {
                    let end_pos = nj + '折'.len_utf8();
                    raw.push(SentenceQuantity {
                        value_e9: off_pct,
                        role: SentenceQuantityRole::Percent,
                        start: ci,
                        end: end_pos,
                    });
                    ci = end_pos;
                    continue;
                }
            }
            // 2d) 中文货币后缀（移除裸 `块` 防误杀 `两块蛋糕`，排除 `一元二次方程` 等非货币 `元` 构词）
            for &(suf, unit) in &[
                ("美元", CurrencyUnit::Usd),
                ("美金", CurrencyUnit::Usd),
                ("欧元", CurrencyUnit::Eur),
                ("歐元", CurrencyUnit::Eur),
                ("英镑", CurrencyUnit::Gbp),
                ("英鎊", CurrencyUnit::Gbp),
                ("日元", CurrencyUnit::Jpy),
                ("韩元", CurrencyUnit::Krw),
                ("港币", CurrencyUnit::Hkd),
                ("澳元", CurrencyUnit::Aud),
                ("加元", CurrencyUnit::Cad),
                ("人民币", CurrencyUnit::Cny),
                ("块钱", CurrencyUnit::Cny),
                ("塊錢", CurrencyUnit::Cny),
                ("元", CurrencyUnit::CnyOrJpy),
                ("圆", CurrencyUnit::CnyOrJpy),
                ("圓", CurrencyUnit::CnyOrJpy),
            ] {
                if tail.starts_with(suf) {
                    let after_suf = &tail[suf.len()..];
                    if matches!(suf, "元" | "圆" | "圓") && is_non_money_yuan_context(text, ci, after_suf) {
                        continue;
                    }
                    if let Some(v) = parse_cjk_decimal_e9(num_slice) {
                        let end_pos = nj + suf.len();
                        raw.push(SentenceQuantity {
                            value_e9: v,
                            role: SentenceQuantityRole::Money(unit),
                            start: ci,
                            end: end_pos,
                        });
                        ci = end_pos;
                        matched = true;
                        break;
                    }
                }
            }
            if matched {
                continue;
            }
            // 2e) 中文计数量词（如 `三件`、`两份`；使用 checked_mul 防超长数词溢出 panic）
            for suf in ["件", "份", "盒", "箱", "台", "个", "個"] {
                if tail.starts_with(suf) {
                    let prev_char = text[..ci].chars().next_back();
                    if let Some(iv) = parse_cjk_integer(num_slice) {
                        let is_per_one = iv == 1 && prev_char == Some('每');
                        let one_without_limit = iv == 1
                            && !["限购", "限購", "最多", "至少", "至多"]
                                .iter()
                                .any(|k| text[..ci].ends_with(k));
                        if iv >= 1 && !is_per_one && !one_without_limit {
                            if let Some(val_e9) = iv.checked_mul(NUM_SCALE) {
                                let end_pos = nj + suf.len();
                                raw.push(SentenceQuantity {
                                    value_e9: val_e9,
                                    role: SentenceQuantityRole::CountedLimit,
                                    start: ci,
                                    end: end_pos,
                                });
                                ci = end_pos;
                                matched = true;
                                break;
                            }
                        }
                    }
                }
            }
            if matched {
                continue;
            }
        }
        ci += ch_len;
    }

    // 3) 扫描英文拼写金额 / 百分比 / 计数（支持 `point` 小数词如 `twenty-three point five percent`、连字符复合词如 `three-item`/`fifty-dollar`/`twenty-percent` 及 `checked_mul` 防溢出）
    let mut words: Vec<(usize, usize, String)> = Vec::new();
    let mut wi = 0usize;
    while wi < len {
        let ch = text[wi..].chars().next().unwrap();
        if ch.is_ascii_alphabetic() {
            let start = wi;
            while wi < len {
                let c2 = text[wi..].chars().next().unwrap();
                if c2.is_ascii_alphabetic() || c2 == '-' || c2 == '.' {
                    wi += c2.len_utf8();
                } else {
                    break;
                }
            }
            let raw_w = text[start..wi].trim_end_matches(|c: char| matches!(c, '.' | '-'));
            let end = start + raw_w.len();
            if !raw_w.is_empty() {
                let low_w = raw_w.to_ascii_lowercase();
                // 拆分末尾带单位的连字符词（如 `three-item`、`fifty-dollar`、`twenty-percent`，保留 `twenty-five` 完整数词）
                let mut split_hyphen_unit = false;
                if let Some(last_dash) = low_w.rfind('-') {
                    let tail_u = &low_w[last_dash + 1..];
                    let head_u = &low_w[..last_dash];
                    if matches!(
                        tail_u,
                        "dollar" | "dollars" | "euro" | "euros" | "pound" | "pounds" | "yuan" | "yen"
                            | "percent" | "item" | "items" | "piece" | "pieces" | "unit" | "units"
                    ) && !head_u.is_empty()
                    {
                        words.push((start, start + last_dash, head_u.to_string()));
                        words.push((start + last_dash + 1, end, tail_u.to_string()));
                        split_hyphen_unit = true;
                    }
                }
                if !split_hyphen_unit {
                    words.push((start, end, low_w));
                }
            }
        } else {
            wi += ch.len_utf8();
        }
    }
    let is_en_num_word = |w: &str| {
        !matches!(w, "a" | "an" | "and" | "cent" | "cents")
            && parse_latin_word_integer(&[w]).is_some()
    };
    let parse_en_words_decimal_e9 = |slice: &[&str]| -> Option<i128> {
        if let Some(pt_pos) = slice.iter().position(|w| *w == "point") {
            let int_slice = &slice[..pt_pos];
            let frac_slice = &slice[pt_pos + 1..];
            if int_slice.is_empty() || frac_slice.is_empty() {
                return None;
            }
            let iv = parse_latin_word_integer(int_slice)?;
            let mut total = iv.checked_mul(NUM_SCALE)?;
            let mut scale = NUM_SCALE / 10;
            for &fw in frac_slice {
                let dv = parse_latin_word_integer(&[fw])?;
                if (0..10).contains(&dv) {
                    if scale == 0 {
                        return None;
                    }
                    total = total.checked_add(dv.checked_mul(scale)?)?;
                    scale /= 10;
                } else if frac_slice.len() == 1 && (10..100).contains(&dv) {
                    total = total.checked_add(dv.checked_mul(NUM_SCALE / 100)?)?;
                    break;
                } else {
                    return None;
                }
            }
            Some(total)
        } else {
            parse_latin_word_integer(slice)?.checked_mul(NUM_SCALE)
        }
    };
    let mut idx = 0usize;
    while idx < words.len() {
        let w = words[idx].2.as_str();
        let unit_role = match w {
            "dollar" | "dollars" => Some(SentenceQuantityRole::Money(CurrencyUnit::Usd)),
            "euro" | "euros" => Some(SentenceQuantityRole::Money(CurrencyUnit::Eur)),
            "pound" | "pounds" => Some(SentenceQuantityRole::Money(CurrencyUnit::Gbp)),
            "yuan" => Some(SentenceQuantityRole::Money(CurrencyUnit::Cny)),
            "yen" => Some(SentenceQuantityRole::Money(CurrencyUnit::Jpy)),
            "percent" => Some(SentenceQuantityRole::Percent),
            "item" | "items" | "piece" | "pieces" | "unit" | "units" => Some(SentenceQuantityRole::CountedLimit),
            _ => None,
        };
        if let Some(role) = unit_role {
            let mut end_idx = idx;
            let mut num_end = idx;
            if matches!(role, SentenceQuantityRole::Money(CurrencyUnit::Usd))
                && num_end > 0
                && matches!(words[num_end - 1].2.as_str(), "us" | "u.s")
            {
                num_end -= 1;
            }
            let mut num_start = num_end;
            while num_start > 0 {
                let prev = words[num_start - 1].2.as_str();
                let is_connector = (prev == "and" || prev == "point")
                    && num_start >= 2
                    && is_en_num_word(words[num_start - 2].2.as_str());
                if is_en_num_word(prev) || is_connector {
                    let between = &text[words[num_start - 1].1..words[num_start].0];
                    if between.chars().any(|c| matches!(c, '.' | ',' | ';' | ':' | '!' | '?')) {
                        break;
                    }
                    num_start -= 1;
                } else {
                    break;
                }
            }
            if num_start < num_end {
                let slice: Vec<&str> = words[num_start..num_end].iter().map(|t| t.2.as_str()).collect();
                if let Some(mut val_e9) = parse_en_words_decimal_e9(&slice) {
                    // 兼容 `twenty-five dollars and fifty cents`（带 checked_add）
                    if matches!(role, SentenceQuantityRole::Money(CurrencyUnit::Usd | CurrencyUnit::Eur | CurrencyUnit::Gbp)) {
                        let mut k = idx + 1;
                        if k < words.len() && words[k].2 == "and" {
                            k += 1;
                        }
                        let c_start = k;
                        while k < words.len() && is_en_num_word(words[k].2.as_str()) {
                            k += 1;
                        }
                        if k > c_start && k < words.len() && matches!(words[k].2.as_str(), "cent" | "cents" | "pence" | "penny") {
                            let c_slice: Vec<&str> = words[c_start..k].iter().map(|t| t.2.as_str()).collect();
                            if let Some(cv) = parse_latin_word_integer(&c_slice) {
                                if (0..100).contains(&cv) {
                                    if let Some(sum) = val_e9.checked_add(cv * (NUM_SCALE / 100)) {
                                        val_e9 = sum;
                                        end_idx = k;
                                    }
                                }
                            }
                        }
                    }
                    raw.push(SentenceQuantity {
                        value_e9: val_e9,
                        role,
                        start: words[num_start].0,
                        end: words[end_idx].1,
                    });
                    idx = end_idx + 1;
                    continue;
                }
            }
        }
        idx += 1;
    }

    // 按起始位置与长度去重重叠区间（长区间优先）
    raw.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut out: Vec<SentenceQuantity> = Vec::new();
    for q in raw {
        if let Some(prev) = out.last() {
            if q.start < prev.end {
                continue;
            }
        }
        out.push(q);
    }
    out
}

fn detect_semantic_topics(text: &str) -> SemanticTopics {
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
        "退款", "退还", "退還", "退费", "退費", "可退", "必退", "应退", "應退", "至少退", "最多退", "必须退",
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
        || text.char_indices().any(|(pos, ch)| {
            if matches!(ch, '减' | '減' | '省') {
                let after = text[pos + ch.len_utf8()..].trim_start();
                after.chars().next().is_some_and(|c| c.is_ascii_digit() || is_cjk_num_char(c) || matches!(c, '$' | '¥' | '￥' | '€' | '£'))
            } else {
                false
            }
        })
        || ["save", "saves", "saving", "discount", "discounts", "rebate"]
            .iter()
            .any(|m| contains_ascii_phrase(&low, m))
        || {
            // 识别紧邻金额/百分比后的英文 `off`（如 `$20 off`、`¥20 off`、`CNY 20 off`、`20% off`），不误伤 `turn off` / `day off`
            let mut cursor = 0usize;
            let mut found = false;
            while let Some(rel) = low[cursor..].find("off") {
                let pos = cursor + rel;
                let before_ok = pos == 0 || !low[..pos].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric());
                let after_idx = pos + 3;
                let after_ok = after_idx >= low.len() || !low[after_idx..].chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
                if before_ok && after_ok {
                    let pre = low[..pos].trim_end();
                    let win_start = pre
                        .char_indices()
                        .rev()
                        .take(18)
                        .last()
                        .map(|(idx, _)| idx)
                        .unwrap_or(0);
                    let window = &pre[win_start..];
                    let has_num_near = window.chars().any(|c| c.is_ascii_digit() || c == '%' || "$€£¥￥".contains(c));
                    let ends_num_or_curr = pre.chars().next_back().is_some_and(|c| c.is_ascii_digit() || c == '%')
                        || ["dollars", "dollar", "euros", "euro", "pounds", "pound", "yuan", "usd", "cny", "rmb", "eur", "gbp", "percent"]
                            .iter()
                            .any(|u| pre.ends_with(u));
                    if has_num_near && ends_num_or_curr {
                        found = true;
                        break;
                    }
                }
                cursor = after_idx;
            }
            found
        };
    let spend = [
        "消费", "消費", "购买", "購買", "订单", "訂單", "购满", "購滿",
    ]
    .iter()
    .any(|m| text.contains(m))
        || text.char_indices().any(|(pos, ch)| {
            if matches!(ch, '满' | '滿') {
                let after = text[pos + ch.len_utf8()..].trim_start();
                after.chars().next().is_some_and(|c| c.is_ascii_digit() || is_cjk_num_char(c) || matches!(c, '$' | '¥' | '￥' | '€' | '£'))
            } else {
                false
            }
        })
        || ["spend", "spends", "spending", "order", "orders", "purchase", "purchases", "buy"]
            .iter()
            .any(|m| contains_ascii_phrase(&low, m));
    let baggage = ["行李", "托运", "託運"].iter().any(|m| text.contains(m))
        || ["baggage", "luggage"].iter().any(|m| contains_ascii_phrase(&low, m));
    let meal = ["餐费", "餐費", "餐饮", "餐飲", "伙食", "用餐"].iter().any(|m| text.contains(m))
        || ["meal", "meals", "food", "dining"].iter().any(|m| contains_ascii_phrase(&low, m));
    SemanticTopics { refund, shipping, discount, spend, baggage, meal }
}

/// 识别句子中的上限 (`has_upper`) 与下限 (`has_lower`) 方向标志，先消解否定复词（`不得超过`/`不得低于`/`未满`/`不满`/`must not exceed`），防止反义子串误命中。
fn detect_bound_directions(text: &str) -> (bool, bool, bool) {
    let mut upper = false;
    let mut lower = false;
    let mut no_cap = false;
    let mut masked_zh = text.to_string();
    // 0) 先识别并擦除“无上限/不限”等取消界限短语，防止误触发上限标记，同时保留 no_cap 标志用于拦截矛盾译文
    for m in [
        "无上限", "無上限", "没有上限", "沒有上限", "不设上限", "不設上限",
        "无限制", "無限制", "不限额", "不限額", "不限购", "不限購", "不限",
    ] {
        if masked_zh.contains(m) {
            no_cap = true;
            masked_zh = masked_zh.replace(m, " ");
        }
    }
    // 1) 先提取并擦除中文多字否定/界限复词（`以下`/`以上`/`以内` 仅在紧跟数字/币种/单位及可选 `及`/`或`/`与` 之后才视作界限，绝不把指代词“以下两个字段 / 以上三点”误判成上下限）
    for m in [
        "不得超过", "不得超過", "不超过", "不超過", "不得超出", "不超出",
        "不得高于", "不得高於", "不高于", "不高於",
        "不得大于", "不得大於", "不大于", "不大於",
        "不得多于", "不得多於", "不多于", "不多於",
        "最多", "至多", "上限", "封顶", "封頂", "最高", "限购", "限購", "限买", "限買",
        "未满", "未滿", "不满", "不滿", "不足", "不到",
    ] {
        if masked_zh.contains(m) {
            upper = true;
            masked_zh = masked_zh.replace(m, " ");
        }
    }
    for m in [
        "不得低于", "不得低於", "不低于", "不低於", "不得少于", "不得少於", "不少于", "不少於",
        "不得小于", "不得小於", "不小于", "不小於",
        "至少", "最少", "下限", "最低", "起购", "起購", "起售",
    ] {
        if masked_zh.contains(m) {
            lower = true;
            masked_zh = masked_zh.replace(m, " ");
        }
    }
    let has_post_qty_zh_suffix = |s: &str, suf: &str| -> bool {
        let mut cursor = 0usize;
        while let Some(rel) = s[cursor..].find(suf) {
            let pos = cursor + rel;
            let mut before = s[..pos].trim_end();
            if let Some(b) = before
                .strip_suffix('及')
                .or_else(|| before.strip_suffix('或'))
                .or_else(|| before.strip_suffix('与'))
                .or_else(|| before.strip_suffix('與'))
            {
                before = b.trim_end();
            }
            if let Some(prev) = before.chars().next_back() {
                if prev.is_ascii_digit()
                    || is_cjk_num_char(prev)
                    || "%％$€£¥￥元圆圓块塊币幣镑鎊日天周週月年时時分秒件份盒箱台个個克升米".contains(prev)
                {
                    return true;
                }
            }
            cursor = pos + suf.len();
        }
        false
    };
    for suf in ["以内", "以內", "以下"] {
        if has_post_qty_zh_suffix(&masked_zh, suf) {
            upper = true;
            masked_zh = masked_zh.replace(suf, " ");
        }
    }
    if has_post_qty_zh_suffix(&masked_zh, "以上") {
        lower = true;
        masked_zh = masked_zh.replace("以上", " ");
    }
    for m in ["低于", "低於", "少于", "少於", "小于", "小於"] {
        if masked_zh.contains(m) {
            upper = true;
            masked_zh = masked_zh.replace(m, " ");
        }
    }
    for m in ["超过", "超過", "超出", "大于", "大於", "高于", "高於", "多于", "多於"] {
        if masked_zh.contains(m) {
            lower = true;
            masked_zh = masked_zh.replace(m, " ");
        }
    }
    // 中文概数下界（如 `50多美元`、`100余元`）
    if masked_zh.char_indices().any(|(pos, ch)| {
        matches!(ch, '多' | '余' | '餘')
            && masked_zh[..pos].chars().next_back().is_some_and(|p| p.is_ascii_digit() || is_cjk_num_char(p))
            && ["美元", "欧元", "英镑", "日元", "元", "块", "件", "天", "小时"]
                .iter()
                .any(|s| masked_zh[pos + ch.len_utf8()..].starts_with(s))
    }) {
        lower = true;
    }
    // `满` 紧跟数字/金额且前面已被擦除 `未满`/`不满` -> 消费门槛下限
    if masked_zh.char_indices().any(|(pos, ch)| {
        if matches!(ch, '满' | '滿') {
            let after = masked_zh[pos + ch.len_utf8()..].trim_start();
            after.chars().next().is_some_and(|c| c.is_ascii_digit() || is_cjk_num_char(c) || matches!(c, '$' | '¥' | '￥' | '€' | '£'))
        } else {
            false
        }
    }) {
        lower = true;
    }

    // 2) 英文界限词（先识别并擦除 `no limit`/`no cap`/`without limit`/`unlimited`，再优先消解否定比较短语如 `no less than`/`never exceeds`/`no greater than`；对易歧义介词 `under`/`below`/`within`/`over`/`above` 及 `min`/`max` 严格做数值语境门控，彻底避免日常句误杀）
    let mut low = text.to_ascii_lowercase().replace('\u{2019}', "'");
    for m in ["no limit", "no cap", "no maximum", "no max", "without limit", "unlimited"] {
        if contains_ascii_phrase(&low, m) {
            no_cap = true;
            low = low.replace(m, " ");
        }
    }
    let starts_with_qty_hint = |s: &str| -> bool {
        let mut rest = s.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ':' || c == '.');
        // 允许最多跳过 1 个限定/概数词（如 `over about $50`、`within a week`、`under the $50`）
        for art in ["about ", "approx ", "approximately ", "around ", "the ", "a ", "an "] {
            if let Some(r) = rest.strip_prefix(art) {
                rest = r.trim_start();
                break;
            }
        }
        if rest.is_empty() {
            return false;
        }
        let first_ch = rest.chars().next().unwrap();
        if first_ch.is_ascii_digit() || "$€£¥￥₽₹₩".contains(first_ch) {
            return true;
        }
        // 兼容带字母前缀的币号（如 `A$50`、`C$20`、`HK$100`、`US$50`、`NZ$30`、`S$25`）
        let rb = rest.as_bytes();
        for prefix_len in [1usize, 2] {
            if rb.len() > prefix_len + 1
                && rb[..prefix_len].iter().all(|b| b.is_ascii_alphabetic())
                && rb[prefix_len] == b'$'
                && rb[prefix_len + 1..]
                    .iter()
                    .find(|&&b| !b.is_ascii_whitespace())
                    .is_some_and(|b| b.is_ascii_digit())
            {
                return true;
            }
        }
        let first_tok = rest.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or("");
        matches!(
            first_tok,
            "usd" | "eur" | "gbp" | "cny" | "rmb" | "jpy" | "aud" | "cad" | "hkd" | "sgd"
                | "chf" | "nzd" | "twd" | "krw"
                | "day" | "week" | "month" | "year" | "hour"
        ) || (!first_tok.is_empty()
            && !matches!(first_tok, "a" | "an" | "and")
            && parse_latin_word_integer(&[first_tok]).is_some())
    };
    let contains_prep_before_qty = |hay: &str, prep: &str| -> bool {
        let mut cursor = 0usize;
        while let Some(rel) = hay[cursor..].find(prep) {
            let pos = cursor + rel;
            let before_ok = pos == 0 || !hay[..pos].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric());
            let after_idx = pos + prep.len();
            let after_slice = &hay[after_idx..];
            let after_ok = after_slice.is_empty() || !after_slice.chars().next().unwrap().is_ascii_alphanumeric();
            if before_ok && after_ok && starts_with_qty_hint(after_slice) {
                return true;
            }
            cursor = after_idx;
        }
        false
    };
    let contains_max_or_min_bound = |hay: &str, kw: &str| -> bool {
        let mut cursor = 0usize;
        while let Some(rel) = hay[cursor..].find(kw) {
            let pos = cursor + rel;
            let before_slice = &hay[..pos];
            let before_ok = pos == 0 || !before_slice.chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric());
            let after_idx = pos + kw.len();
            let after_slice = &hay[after_idx..];
            let after_ok = after_slice.is_empty() || !after_slice.chars().next().unwrap().is_ascii_alphanumeric();
            if before_ok && after_ok {
                let before_trim = before_slice.trim_end_matches(|c: char| {
                    c.is_ascii_whitespace() || c == ',' || c == '(' || c == '-'
                });
                let last_ws_tok = before_trim
                    .split_whitespace()
                    .last()
                    .unwrap_or("")
                    .trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | ',' | ';'));
                let prev_ws_tok = before_trim
                    .split_whitespace()
                    .rev()
                    .nth(1)
                    .unwrap_or("")
                    .trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | ',' | ';'));
                let last_tok_is_money_or_pct = last_ws_tok.ends_with('%')
                    || last_ws_tok.ends_with('％')
                    || (last_ws_tok.chars().next().is_some_and(|c| "$€£¥￥₽₹₩".contains(c))
                        && last_ws_tok.chars().any(|c| c.is_ascii_digit()))
                    || ({
                        let lb = last_ws_tok.as_bytes();
                        (lb.len() >= 3 && lb[0].is_ascii_alphabetic() && lb[1] == b'$' && lb[2].is_ascii_digit())
                            || (lb.len() >= 4
                                && lb[0].is_ascii_alphabetic()
                                && lb[1].is_ascii_alphabetic()
                                && lb[2] == b'$'
                                && lb[3].is_ascii_digit())
                    })
                    || (matches!(
                        last_ws_tok,
                        "dollars" | "dollar" | "euros" | "euro" | "pounds" | "pound"
                            | "usd" | "eur" | "gbp" | "cny" | "rmb" | "jpy" | "aud" | "cad" | "hkd"
                            | "items" | "item" | "pieces" | "piece" | "units" | "unit"
                    ) && (prev_ws_tok.chars().next().is_some_and(|c| c.is_ascii_digit())
                        || (!prev_ws_tok.is_empty() && parse_latin_word_integer(&[prev_ws_tok]).is_some())))
                    || (last_ws_tok.chars().next().is_some_and(|c| c.is_ascii_digit())
                        && matches!(
                            prev_ws_tok,
                            "usd" | "eur" | "gbp" | "cny" | "rmb" | "jpy" | "aud" | "cad" | "hkd" | "sgd"
                        ));

                // `30 min` / `five min`（前紧邻纯数字或数词而非金额/百分比/计件）是“分钟”，绝不是 minimum！
                let prev_tok = before_slice
                    .trim_end()
                    .rsplit(|c: char| !c.is_ascii_alphanumeric())
                    .next()
                    .unwrap_or("");
                let preceded_by_num = prev_tok.chars().next().is_some_and(|c| c.is_ascii_digit())
                    || (!prev_tok.is_empty() && parse_latin_word_integer(&[prev_tok]).is_some());
                if kw == "min" && preceded_by_num && !last_tok_is_money_or_pct {
                    cursor = after_idx;
                    continue;
                }
                let next_trim = after_slice.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '.' || c == ':');
                let next_tok = next_trim.split(|c: char| !c.is_ascii_alphanumeric()).next().unwrap_or("");
                let followed_by_bound_ctx = starts_with_qty_hint(after_slice)
                    || matches!(
                        next_tok,
                        "refund" | "order" | "spend" | "purchase" | "price" | "amount" | "limit" | "cap" | "qty" | "quantity" | "items" | "item" | "discount" | "shipping"
                    );
                if followed_by_bound_ctx || last_tok_is_money_or_pct {
                    return true;
                }
            }
            cursor = after_idx;
        }
        false
    };

    // 先消解否定下限（`no less than`/`not less than`/`never less than`/`no fewer than`），避免被 `less than`/`fewer than` 抢先吃掉
    for m in ["no less than", "not less than", "never less than", "no fewer than", "not fewer than"] {
        if contains_ascii_phrase(&low, m) {
            lower = true;
            low = low.replace(m, " ");
        }
    }
    for m in [
        "must not exceed", "should not exceed", "may not exceed", "cannot exceed", "can't exceed",
        "not to exceed", "never exceeds", "never exceed", "does not exceed", "doesn't exceed",
        "do not exceed", "don't exceed", "will not exceed", "won't exceed", "not exceed",
        "no more than", "not more than", "no greater than", "not greater than",
        "no higher than", "not higher than", "at most", "up to", "capped at", "cap of",
        "maximum", "price ceiling", "refund ceiling", "limit of", "limited to", "or less", "or fewer",
        "or under", "less than", "fewer than", "limit per customer", "limit per order", "limit per person",
        "-item limit", "item limit",
    ] {
        if contains_ascii_phrase(&low, m) {
            upper = true;
            low = low.replace(m, " ");
        }
    }
    if contains_max_or_min_bound(&low, "max")
        || contains_prep_before_qty(&low, "under")
        || contains_prep_before_qty(&low, "below")
        || contains_prep_before_qty(&low, "within")
    {
        upper = true;
    }
    // 英文限购/上限祈使句（如 `Limit 3 items per customer.`、`Limit: 2 per order`、`Limit one per person`）
    if contains_prep_before_qty(&low, "limit") {
        upper = true;
    }
    for m in [
        "at least", "minimum", "price floor", "refund floor",
        "or more", "or above", "or over", "more than", "greater than", "exceeds",
    ] {
        if contains_ascii_phrase(&low, m) {
            lower = true;
            low = low.replace(m, " ");
        }
    }
    if contains_max_or_min_bound(&low, "min")
        || contains_prep_before_qty(&low, "over")
        || contains_prep_before_qty(&low, "above")
    {
        lower = true;
    }
    // 符号比较符
    if text.contains('≤') || text.contains("<=") || text.contains('<') {
        upper = true;
    }
    if text.contains('≥') || text.contains(">=") || text.contains('>') {
        lower = true;
    }
    (upper, lower, no_cap)
}

fn has_per_customer_scope(text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    ["每人", "每位顾客", "每位顧客", "每位客户", "每位客戶", "每个买家", "每個買家", "单人", "單人"]
        .iter()
        .any(|m| text.contains(m))
        || [
            "per customer", "each customer", "per person", "each person", "per buyer",
            "each buyer", "per user", "per shopper",
        ]
        .iter()
        .any(|m| contains_ascii_phrase(&low, m))
}

fn has_benefit_or_action_prohibition(text: &str) -> bool {
    let low = text.to_ascii_lowercase();
    [
        "不可退", "不能退", "不得退", "不予退", "无法退", "無法退", "不支持退", "不提供退",
        "不享受", "不享有", "不适用", "不適用", "不可用", "不能用", "无法享受", "無法享受",
        "无权", "無權", "禁止", "严禁", "嚴禁", "不参与", "不參與",
    ]
    .iter()
    .any(|m| text.contains(m))
        || [
            "cannot be refunded", "can't be refunded", "not refundable", "non-refundable",
            "no refund", "no refunds", "do not qualify", "does not qualify", "not qualify",
            "not eligible", "ineligible", "not valid for", "does not apply", "do not apply",
            "cannot be used", "not entitled", "prohibited", "not permitted",
        ]
        .iter()
        .any(|m| contains_ascii_phrase(&low, m))
}

#[derive(Debug, Default, Clone, Copy)]
struct PartyObligationSummary {
    has_seller: bool,
    has_buyer: bool,
    seller_pays: bool,
    seller_exempt: bool,
    buyer_pays: bool,
    buyer_exempt: bool,
}

fn extract_party_obligations(text: &str) -> PartyObligationSummary {
    let mut sum = PartyObligationSummary::default();
    let full_low = text.to_ascii_lowercase();
    let has_payment_ctx = [
        "运费", "運費", "邮费", "郵費", "邮寄", "郵寄", "费用", "費用", "运费", "退货", "退貨",
        "退款", "退费", "退費", "付款", "垫付", "墊付", "支付", "买单", "買單", "承担", "承擔",
        "负担", "負擔", "收费", "收費",
    ]
    .iter()
    .any(|m| text.contains(m))
        || [
            "shipping", "postage", "freight", "fee", "fees", "cost", "costs", "refund",
            "return", "pay", "pays", "paying", "payment", "covers", "cover", "bears", "bear",
            "free of charge", "up front", "upfront",
        ]
        .iter()
        .any(|m| contains_ascii_phrase(&full_low, m));
    if !has_payment_ctx {
        return sum;
    }

    let seller_zh = ["卖家", "賣家", "商家", "店铺", "店鋪", "卖方", "賣方"];
    let seller_en_strict = ["seller", "sellers", "merchant", "merchants", "vendor", "vendors"];
    let buyer_zh = ["买家", "買家", "顾客", "顧客", "客户", "客戶", "消费者", "消費者", "买方", "買方"];
    let buyer_en = ["buyer", "buyers", "customer", "customers", "shopper", "consumer", "purchaser"];

    let pay_zh = ["承担", "承擔", "支付", "垫付", "墊付", "买单", "買單", "负担", "負擔"];
    let pay_zh_soft = ["负责", "負責"];
    let pay_en = ["covers", "cover", "pays", "pay", "paying", "bears", "bear"];
    let pay_en_soft = ["responsible for"];
    let exempt_zh_unconditional = [
        "不承担", "不承擔", "不支付", "不垫付", "不墊付",
        "不负责", "不負責", "不负担", "不負擔",
        "免付", "免缴", "免繳", "免承担", "免承擔",
    ];
    let exempt_zh_soft = ["不用", "无需", "無需", "不需要", "不必", "免于", "免於"];
    let exempt_en = [
        "pays nothing", "pay nothing", "pay no", "pays no", "pay zero", "pays zero",
        "does not pay", "do not pay", "doesn't pay", "don't pay", "won't pay", "will not pay",
        "does not have to pay", "do not have to pay", "doesn't have to pay", "don't have to pay",
        "need not pay", "needn't pay", "not required to pay", "no need to pay",
        "does not cover", "do not cover", "doesn't cover", "don't cover",
        "does not bear", "do not bear", "doesn't bear", "don't bear",
        "not responsible", "not liable", "exempt from paying", "exempt from",
        "free of charge",
    ];

    // 除标点外，也按并列/转折连词切分子句（解决 `The seller covers return shipping and the buyer pays nothing.` 与 `由卖家承担而非买家` 无逗号单分句漏检）
    let mut sub_clauses: Vec<String> = Vec::new();
    for raw_c in text.split(['.', '!', '?', ';', ',', '。', '！', '？', '；', '，']) {
        let mut work = raw_c.trim().to_string();
        if work.is_empty() {
            continue;
        }
        for sep in ["而非", "而不是", "但是", "但"] {
            work = work.replace(sep, "\u{001F}");
        }
        // 大小写无关按英文并列/转折连词拆分
        let mut out_parts = vec![work];
        for sep in [" and ", " while ", " whereas ", " but ", " rather than ", " instead of "] {
            let mut next_parts = Vec::new();
            for p in out_parts {
                let p_low = p.to_ascii_lowercase();
                let mut start = 0usize;
                let mut cursor = 0usize;
                while let Some(rel) = p_low[cursor..].find(sep) {
                    let pos = cursor + rel;
                    if p.is_char_boundary(pos) && p.is_char_boundary(pos + sep.len()) {
                        next_parts.push(p[start..pos].to_string());
                        start = pos + sep.len();
                        cursor = start;
                    } else {
                        break;
                    }
                }
                next_parts.push(p[start..].to_string());
            }
            out_parts = next_parts;
        }
        for p in out_parts {
            for piece in p.split('\u{001F}') {
                let t = piece.trim();
                if !t.is_empty() {
                    sub_clauses.push(t.to_string());
                }
            }
        }
    }

    let clause_has_store_noun = |low: &str| -> bool {
        for kw in ["store", "shop"] {
            if !contains_ascii_phrase(low, kw) {
                continue;
            }
            // 排除动词用法（如 `must store their keys`、`we store payment records`、`to store data`、`shop online`）
            let is_verb = [
                format!("to {kw}"), format!("must {kw}"), format!("can {kw}"), format!("will {kw}"),
                format!("may {kw}"), format!("should {kw}"), format!("could {kw}"), format!("would {kw}"),
                format!("we {kw}"), format!("they {kw}"), format!("you {kw}"), format!("i {kw}"),
                format!("not {kw}"), format!("don't {kw}"), format!("do not {kw}"), format!("never {kw}"),
                format!("{kw} their"), format!("{kw} your"), format!("{kw} data"), format!("{kw} keys"),
                format!("{kw} files"), format!("{kw} passwords"), format!("{kw} online"),
                format!("{kw} payment"), format!("{kw} records"), format!("{kw} card"),
                format!("{kw} user"), format!("{kw} customer"), format!("{kw} sensitive"),
                format!("{kw} information"), format!("{kw} credentials"), format!("{kw} tokens"),
            ]
            .iter()
            .any(|v| contains_ascii_phrase(low, v));
            if !is_verb {
                return true;
            }
        }
        false
    };

    for c in &sub_clauses {
        let low = c.to_ascii_lowercase().replace('\u{2019}', "'");
        let has_s = seller_zh.iter().any(|m| c.contains(m))
            || seller_en_strict.iter().any(|m| contains_ascii_phrase(&low, m))
            || clause_has_store_noun(&low);
        let has_b = buyer_zh.iter().any(|m| c.contains(m))
            || buyer_en.iter().any(|m| contains_ascii_phrase(&low, m));
        if has_s {
            sum.has_seller = true;
        }
        if has_b {
            sum.has_buyer = true;
        }
        if has_s == has_b {
            continue;
        }
        let clause_is_fee_like = [
            "运费", "運費", "邮费", "郵費", "费用", "費用", "退货", "退貨", "退款", "垫付", "墊付", "支付", "承担", "承擔",
        ]
        .iter()
        .any(|m| c.contains(m))
            || ["shipping", "postage", "fee", "cost", "refund", "return", "pay", "pays", "covers", "cover", "bears", "bear", "free of charge"]
                .iter()
                .any(|m| contains_ascii_phrase(&low, m));
        let is_exempt = exempt_zh_unconditional.iter().any(|m| c.contains(m))
            || (clause_is_fee_like && exempt_zh_soft.iter().any(|m| c.contains(m)))
            || exempt_en.iter().any(|m| contains_ascii_phrase(&low, m));
        let is_pay = pay_zh.iter().any(|m| c.contains(m))
            || pay_en.iter().any(|m| contains_ascii_phrase(&low, m))
            || (clause_is_fee_like
                && (pay_zh_soft.iter().any(|m| c.contains(m))
                    || pay_en_soft.iter().any(|m| contains_ascii_phrase(&low, m))));
        if !is_exempt && !is_pay {
            continue;
        }
        if has_s {
            if is_exempt {
                sum.seller_exempt = true;
            } else {
                sum.seller_pays = true;
            }
        } else if has_b {
            if is_exempt {
                sum.buyer_exempt = true;
            } else {
                sum.buyer_pays = true;
            }
        }
    }
    sum
}

/// 为句子中每个金额按其紧邻局部语境（同分句及金额前短窗）归类角色（`Spend` / `Discount` / `Refund` / `Shipping`），用于抓回双金额角色对调。
fn classify_local_amount_roles(text: &str, quantities: &[SentenceQuantity]) -> Vec<(SentenceQuantity, &'static str)> {
    let mut out = Vec::new();
    for (idx, q) in quantities.iter().enumerate() {
        if !matches!(q.role, SentenceQuantityRole::Money(_)) {
            continue;
        }
        // 取上一个数量之后、本数量之前及之后极短窗口，严格限制在同一分句内
        let mut win_start = if idx > 0 { quantities[idx - 1].end } else { 0 };
        if let Some(rel) = text[win_start..q.start].rfind(|c: char| matches!(c, ',' | '，' | ';' | '；' | '.' | '。')) {
            let sep_ch = text[win_start + rel..].chars().next().unwrap();
            win_start = win_start + rel + sep_ch.len_utf8();
        }
        let mut win_end = if idx + 1 < quantities.len() { quantities[idx + 1].start } else { text.len() };
        if let Some(rel) = text[q.end..win_end].find(|c: char| matches!(c, ',' | '，' | ';' | '；' | '.' | '。')) {
            win_end = q.end + rel;
        }
        let before = &text[win_start..q.start];
        let local = &text[win_start..win_end];
        let before_t = detect_semantic_topics(before);
        let local_t = detect_semantic_topics(local);
        let role_tag = if before_t.shipping {
            "shipping"
        } else if before_t.discount {
            "discount"
        } else if before_t.spend {
            "spend"
        } else if before_t.refund {
            "refund"
        } else if local_t.shipping {
            "shipping"
        } else if local_t.discount && !local_t.spend {
            "discount"
        } else if local_t.spend && !local_t.discount {
            "spend"
        } else if local_t.refund {
            "refund"
        } else {
            ""
        };
        if !role_tag.is_empty() {
            out.push((*q, role_tag));
        }
    }
    out
}

/// `[R7-P1-3]` 交易条款与带金额/限制/义务正文的语义完整性校验（仅在双端均属中/英且不与纯语言检查重叠时介入）：
/// 1) 金额/百分比/限购件数丢失或篡改（如 `满一百元减二十元 → Save CNY 20.` / `Spend CNY 100.` / `save CNY 200`、`退款金额：五十美元 → $500` / `€50`）；
/// 2) 上下限方向反转或丢失（如 `不超过五十美元 → We will refund $50.` / `Minimum refund: $50.` / `每笔订单至少退50美元` / `每笔订单必须退50美元`、`满一百元 → under CNY 100` / `不满100美元`、`每人限购三件 → Only 3 items are available.`）；
/// 3) 主题错配与双金额角色对调（如 `退款 → Shipping fee`、`邮寄费 → Refund`、`行李费 → Meal price`、`Spend ¥20 and save ¥100`、`Refund up to $10 and shipping up to $50`）；
/// 4) 禁令/否定极性反转或主句丢失（如 `cannot be refunded → 可以退款`、`不享受折扣 → qualify for discount`）；
/// 5) 买卖双方付款义务互换或丢弃一方（如 `卖家承担，买家不用垫付 → buyer covers, seller pays nothing` / `The buyer does not have to pay up front.`）。
fn has_transactional_semantic_mismatch(
    src: &str,
    src_hist: &ScriptHistogram,
    dst: &str,
    dst_hist: &ScriptHistogram,
    target_code: &str,
) -> bool {
    // 仅在源与目标均为中/英体系时运行双语语义核对，绝不误伤日/韩/法/德/俄/阿等其他目标语
    if !matches!(target_code, "zh" | "zh-Hant" | "en") {
        return false;
    }
    let src_is_zh_or_en = src_hist.non_latin_foreign() == 0 && (src_hist.han > 0 || src_hist.latin > 0);
    let dst_is_zh_or_en = dst_hist.non_latin_foreign() == 0 && (dst_hist.han > 0 || dst_hist.latin > 0);
    if !src_is_zh_or_en || !dst_is_zh_or_en {
        return false;
    }

    let src_qs = extract_sentence_quantities(src);
    let dst_qs = extract_sentence_quantities(dst);
    let src_topics = detect_semantic_topics(src);
    let dst_topics = detect_semantic_topics(dst);
    let (src_upper, src_lower, src_no_cap) = detect_bound_directions(src);
    let (dst_upper, dst_lower, dst_no_cap) = detect_bound_directions(dst);

    // 1) 金额与百分比逐项精确匹配（允许同类货币兼容如 `$`↔`USD`、`¥`↔`CNY`，拒绝丢项/改值/换币种；
    //    对于句子中的负百分比如 `Stock fell -5%. → 股价下跌5%。`，当且仅当另一侧含明确下降/折扣动词且无上涨/`+`提示时允许符号-动词等价，仍严拦 `-10% → -50%` 与 `-10% → +10%`）
    let has_downward_no_upward = |s: &str| -> bool {
        let low = s.to_ascii_lowercase();
        let has_down = [
            "下跌", "下降", "减少", "減少", "跌", "降", "减", "減", "省", "折扣",
        ]
        .iter()
        .any(|m| s.contains(m))
            || [
                "off", "drop", "dropped", "fell", "fall", "down", "decrease", "decreased",
                "decline", "declined", "lower", "loss", "discount",
            ]
            .iter()
            .any(|m| contains_ascii_phrase(&low, m));
        let has_up = [
            "上涨", "上漲", "上升", "增加", "增长", "增長", "提高", "涨", "漲", "+",
        ]
        .iter()
        .any(|m| s.contains(m))
            || [
                "rise", "rose", "increase", "increased", "gain", "gained", "higher", "up by",
                "went up",
            ]
            .iter()
            .any(|m| contains_ascii_phrase(&low, m));
        has_down && !has_up
    };
    let dst_downward_verbal = has_downward_no_upward(dst);
    let src_downward_verbal = has_downward_no_upward(src);
    let src_typed: Vec<&SentenceQuantity> = src_qs
        .iter()
        .filter(|q| matches!(q.role, SentenceQuantityRole::Money(_) | SentenceQuantityRole::Percent))
        .collect();
    if !src_typed.is_empty() {
        let mut used = vec![false; dst_qs.len()];
        for sq in &src_typed {
            let found = dst_qs.iter().enumerate().position(|(j, dq)| {
                if used[j] {
                    return false;
                }
                match (sq.role, dq.role) {
                    (SentenceQuantityRole::Percent, SentenceQuantityRole::Percent) => {
                        dq.value_e9 == sq.value_e9
                            || (sq.value_e9 < 0
                                && dq.value_e9.checked_neg() == Some(sq.value_e9)
                                && dst_downward_verbal)
                            || (sq.value_e9 > 0
                                && dq.value_e9 < 0
                                && dq.value_e9.checked_neg() == Some(sq.value_e9)
                                && src_downward_verbal)
                    }
                    (SentenceQuantityRole::Money(a), SentenceQuantityRole::Money(b)) => {
                        dq.value_e9 == sq.value_e9 && a.matches(b)
                    }
                    _ => false,
                }
            });
            if let Some(j) = found {
                used[j] = true;
            } else {
                return true;
            }
        }
    }

    // 2) 限购/起购计件数量匹配（带 used 消费防重复数量漏项，并允许目标端以任意名词计件如 `3台服务器 ↔ 3 servers`、`2件行李 ↔ 2 bags`）
    let src_has_limit_ctx = src_upper || src_lower || has_per_customer_scope(src);
    if src_has_limit_ctx {
        let src_counts: Vec<&SentenceQuantity> = src_qs
            .iter()
            .filter(|q| matches!(q.role, SentenceQuantityRole::CountedLimit))
            .collect();
        if !src_counts.is_empty() {
            let dst_plain_ints = extract_sentence_plain_integers(dst);
            let mut dst_count_used = vec![false; dst_qs.len()];
            let mut dst_plain_used = vec![false; dst_plain_ints.len()];
            for sc in &src_counts {
                if let Some(j) = dst_qs.iter().enumerate().position(|(j, dq)| {
                    !dst_count_used[j]
                        && matches!(dq.role, SentenceQuantityRole::CountedLimit)
                        && dq.value_e9 == sc.value_e9
                }) {
                    dst_count_used[j] = true;
                    // 同步消耗一个同值 plain int，防与下方 plain int 池重复计数
                    if let Some(pj) = dst_plain_ints.iter().enumerate().position(|(pj, &v)| !dst_plain_used[pj] && v == sc.value_e9) {
                        dst_plain_used[pj] = true;
                    }
                } else if let Some(pj) = dst_plain_ints.iter().enumerate().position(|(pj, &v)| !dst_plain_used[pj] && v == sc.value_e9) {
                    dst_plain_used[pj] = true;
                } else {
                    return true;
                }
            }
        }
    }

    // 3) 主题错配与双金额角色对调
    if !src_typed.is_empty() {
        if src_topics.refund && !src_topics.shipping && dst_topics.shipping && !dst_topics.refund {
            return true;
        }
        if src_topics.shipping && !src_topics.refund && dst_topics.refund && !dst_topics.shipping {
            return true;
        }
        if src_topics.baggage && !src_topics.meal && dst_topics.meal && !dst_topics.baggage {
            return true;
        }
        if src_topics.meal && !src_topics.baggage && dst_topics.baggage && !dst_topics.meal {
            return true;
        }
        // 双金额角色绑定检查（`Spend vs Discount` 与 `Refund vs Shipping`）
        if src_typed.len() >= 2 {
            let src_roles = classify_local_amount_roles(src, &src_qs);
            let dst_roles = classify_local_amount_roles(dst, &dst_qs);
            for (r1, r2) in [("spend", "discount"), ("refund", "shipping")] {
                let s1 = src_roles.iter().find(|(_, r)| *r == r1).map(|(q, _)| q.value_e9);
                let s2 = src_roles.iter().find(|(_, r)| *r == r2).map(|(q, _)| q.value_e9);
                if let (Some(v1), Some(v2)) = (s1, s2) {
                    if v1 != v2 {
                        let d1 = dst_roles.iter().find(|(_, r)| *r == r1).map(|(q, _)| q.value_e9);
                        let d2 = dst_roles.iter().find(|(_, r)| *r == r2).map(|(q, _)| q.value_e9);
                        if d1 == Some(v2) || d2 == Some(v1) {
                            return true;
                        }
                    }
                }
            }
        }
    }

    // 4) 上下限方向与每人限购范围一致性（仅当原文存在明确数值/金额/限购且具单向界限时生效）
    let has_tx_num = !src_qs.is_empty();
    if has_tx_num {
        if src_upper && !src_lower {
            // 原文为上限/封顶/限购/低于：译文不得反转为下限、不得自相矛盾称“无上限”，且不得删掉上限变成定额/必退
            if dst_no_cap || dst_lower || !dst_upper {
                return true;
            }
        } else if src_lower && !src_upper {
            // 原文为下限/满额门槛：译文不得反转为上限/未满/低于
            if dst_upper && !dst_lower {
                return true;
            }
            // 非「满 X 减 Y」双金额优惠句（如独立 `至少五十美元`）必须保留下限；`满一百元减二十元 → Spend ¥100 and save ¥20.` 允许隐含满额门槛
            let is_two_amount_coupon = src_typed.len() >= 2 && src_topics.spend && src_topics.discount && dst_topics.spend && dst_topics.discount;
            if !is_two_amount_coupon && !dst_lower {
                return true;
            }
        } else if src_upper && src_lower {
            // `[QC-P1-6]` 原文同时含上下限（如 `满100元最高减20元` / `Minimum order $50, maximum refund $20`）：
            // 译文必须同时保留上下限且无 `no_cap` 矛盾，并逐金额核对局部界限方向防双边互换
            if dst_no_cap || !dst_upper || !dst_lower {
                return true;
            }
            let local_bounds = |txt: &str, qs: &[SentenceQuantity]| -> Vec<(i128, bool, bool)> {
                // 仅检查紧贴金额右侧的后置界限短语（避免把下一金额的前置界限词如 `up to`/`under`/`最高减` 串扰进当前金额）
                let match_leading_post_suffix = |after_raw: &str| -> (bool, bool, usize) {
                    let trimmed = after_raw.trim_start();
                    let lead_ws = after_raw.len() - trimmed.len();
                    for suf in ["及以上", "或以上", "与以上", "與以上", "以上"] {
                        if trimmed.starts_with(suf) {
                            return (false, true, lead_ws + suf.len());
                        }
                    }
                    for suf in ["及以下", "或以下", "与以下", "與以下", "以下", "以内", "以內"] {
                        if trimmed.starts_with(suf) {
                            return (true, false, lead_ws + suf.len());
                        }
                    }
                    let low_a = trimmed.to_ascii_lowercase();
                    for &(phrase, is_up) in &[
                        ("or more", false),
                        ("or above", false),
                        ("or over", false),
                        ("minimum", false),
                        ("min", false),
                        ("or less", true),
                        ("or fewer", true),
                        ("or under", true),
                        ("maximum", true),
                        ("max", true),
                    ] {
                        if low_a.starts_with(phrase)
                            && !low_a[phrase.len()..].chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
                        {
                            return (is_up, !is_up, lead_ws + phrase.len());
                        }
                    }
                    (false, false, 0)
                };
                let mut res = Vec::new();
                for (idx, q) in qs.iter().enumerate() {
                    if !matches!(q.role, SentenceQuantityRole::Money(_) | SentenceQuantityRole::Percent) {
                        continue;
                    }
                    let mut ws = if idx > 0 { qs[idx - 1].end } else { 0 };
                    // 1) 若紧邻上一金额末尾存在其专属后置界限（如 `$100 or more` / `100元以上`），先从当前金额前置窗口剥离
                    if idx > 0 {
                        let (_, _, consumed) = match_leading_post_suffix(&txt[ws..q.start]);
                        if consumed > 0 && txt.is_char_boundary(ws + consumed) {
                            ws += consumed;
                        }
                    }
                    // 2) 在前置窗口内按分句标点与主从/并列连词及动作动词向右收紧，严防上一子句残留串入
                    if let Some(rel) = txt[ws..q.start].rfind(|c: char| {
                        matches!(c, ',' | '，' | ';' | '；' | '.' | '。' | '!' | '！' | '?' | '？')
                    }) {
                        let sep_ch = txt[ws + rel..].chars().next().unwrap();
                        ws = ws + rel + sep_ch.len_utf8();
                    }
                    for zh_sep in ["可享", "即可", "并且", "並且", "同时", "同時", "而且", "但是"] {
                        if let Some(rel) = txt[ws..q.start].rfind(zh_sep) {
                            ws = ws + rel + zh_sep.len();
                        }
                    }
                    let prefix_low = txt[ws..q.start].to_ascii_lowercase();
                    let mut best_en_cut = 0usize;
                    for en_sep in [
                        " and ", " but ", " while ", " whereas ", " when ", " if ", " then ",
                        " get ", " gets ", " receive ", " receives ", " earn ", " earns ",
                    ] {
                        if let Some(rel) = prefix_low.rfind(en_sep) {
                            let cut = rel + en_sep.len();
                            if cut > best_en_cut && txt.is_char_boundary(ws + cut) {
                                best_en_cut = cut;
                            }
                        }
                    }
                    ws += best_en_cut;

                    // 3) 前置窗口止于 `q.end`，再单独叠加紧贴 `q.end` 的后置界限短语
                    let (mut bu, mut bl, _) = detect_bound_directions(&txt[ws..q.end]);
                    let mut we = if idx + 1 < qs.len() { qs[idx + 1].start } else { txt.len() };
                    if let Some(rel) = txt[q.end..we].find(|c: char| {
                        matches!(c, ',' | '，' | ';' | '；' | '.' | '。' | '!' | '！' | '?' | '？')
                    }) {
                        we = q.end + rel;
                    }
                    let (su, sl, _) = match_leading_post_suffix(&txt[q.end..we]);
                    bu |= su;
                    bl |= sl;
                    res.push((q.value_e9, bu, bl));
                }
                res
            };
            let sb = local_bounds(src, &src_qs);
            let db = local_bounds(dst, &dst_qs);
            for &(sv, su, sl) in &sb {
                if su ^ sl {
                    if let Some(&(_, du, dl)) = db.iter().find(|&&(dv, _, _)| dv == sv) {
                        if (su && dl && !du) || (sl && du && !dl) {
                            return true;
                        }
                    }
                }
            }
        } else if src_no_cap && !src_upper && dst_upper {
            return true;
        }
        if has_per_customer_scope(src) && src_upper && !has_per_customer_scope(dst) {
            return true;
        }
    }

    // 5) 禁令/不可享受否定极性一致性（如 `cannot be refunded` / `不享受折扣` 不得翻成正向或删主句）
    if has_benefit_or_action_prohibition(src) {
        let dst_low = dst.to_ascii_lowercase();
        let dst_has_neg = has_benefit_or_action_prohibition(dst)
            || ["不可", "不能", "不得", "不予", "不享受", "不享有", "不适用", "无法", "禁止", "无权", "不退"]
                .iter()
                .any(|m| dst.contains(m))
            || ["cannot", "can't", "not", "no", "non-refundable", "ineligible", "never", "prohibited"]
                .iter()
                .any(|m| contains_ascii_phrase(&dst_low, m));
        if !dst_has_neg {
            return true;
        }
        // 原文禁止退款却删掉整个退款主题（如只留 `购买价格低于50美元。`）
        if src_topics.refund && !dst_topics.refund {
            return true;
        }
    }

    // 6) 买卖双方付款/垫付义务方向与完整性（如 `退货运费由卖家承担，买家不用垫付`）
    let sp = extract_party_obligations(src);
    let src_has_obligation = sp.seller_pays || sp.seller_exempt || sp.buyer_pays || sp.buyer_exempt;
    if src_has_obligation {
        let dp = extract_party_obligations(dst);
        if sp.has_seller && sp.has_buyer && (!dp.has_seller || !dp.has_buyer) {
            return true;
        }
        if sp.seller_pays && !sp.seller_exempt && dp.seller_exempt && !dp.seller_pays {
            return true;
        }
        if sp.seller_exempt && !sp.seller_pays && dp.seller_pays && !dp.seller_exempt {
            return true;
        }
        if sp.buyer_pays && !sp.buyer_exempt && dp.buyer_exempt && !dp.buyer_pays {
            return true;
        }
        if sp.buyer_exempt && !sp.buyer_pays && dp.buyer_pays && !dp.buyer_exempt {
            return true;
        }
        // 单方付款义务被转移给对方（如“由卖家承担”被错译为“Customer pays”）
        if sp.seller_pays && !sp.buyer_pays && dp.buyer_pays && !dp.seller_pays {
            return true;
        }
        if sp.buyer_pays && !sp.seller_pays && dp.seller_pays && !dp.buyer_pays {
            return true;
        }
    }

    false
}

/// `[R6-P2-LABEL / R6-P3-2 / R7-P2-2]` 检测长条件/操作句或带否定/上下界约束短条款被模型删减成「极短正向/泛化标签 + 冒号 + 裸数值/日期」的极端截断回复
///（如 `只有在收到完整退货，并确认商品完好后，我们才会退还二十五美元五十美分。 → Refund: $25.50`、
/// `不可退还二十五美元五十美分。 → Refund: $25.50`、
/// `退款不得超过五十美元。 → Note: $50.`、`单笔退款上限为五十美元。 → Refund: $50.`、
/// `请在二〇二六年十一月二十八日以前将带签名的退款申请发送到服务台。 → Date: 11/28/2026`），
/// 同时放行短标签原文直译（`退款金额：五十美元。 → Refund amount: $50.`，但金额/币种/项目被改错由语义校验拦下）
/// 以及无前置条件且主题准确的高信息密度费用标签（`退回商品所需支付的邮寄费用为十二美元。 → Return postage: $12.`、`旅客办理行李托运手续所需缴纳的费用为三十美元。 → Baggage fee: $30.`）。
fn is_long_prose_truncated_to_label_number(src: &str, src_hist: &ScriptHistogram, dst: &str) -> bool {
    let Some(colon_pos) = dst.find(|c: char| c == ':' || c == '：') else {
        return false;
    };
    let sep_len = dst[colon_pos..].chars().next().map_or(1, char::len_utf8);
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

    // 原文自身若也是「短标签：纯数值/日期」（如 `退款金额：五十美元。`）则不属于长句截断；
    // 但若译文将具名标签退化为泛化占位词（如 `退款金额：五十美元。 → Note: $50.`），直接拦截
    if let Some(src_colon) = src.find(|c: char| c == ':' || c == '：') {
        let sc_len = src[src_colon..].chars().next().map_or(1, char::len_utf8);
        let src_head_txt = src[..src_colon].trim();
        let src_head = script_histogram(src_head_txt);
        let src_tail = src[src_colon + sc_len..].trim();
        if src_head.han <= 6
            && src_head.latin <= 24
            && src_head.non_latin_foreign() <= 8
            && parse_pure_numeric_or_date_expr(src_tail).is_some()
        {
            let src_head_low = src_head_txt.to_ascii_lowercase();
            let src_head_is_generic = matches!(
                src_head_low.as_str(),
                "note" | "memo" | "remark" | "remarks" | "info" | "information" | "notice"
                    | "date" | "time" | "amount" | "price" | "value" | "number" | "item" | "fee" | "cost"
            ) || matches!(src_head_txt, "备注" | "備註" | "说明" | "說明" | "信息" | "日期" | "时间" | "数值" | "金额" | "费用");
            return is_generic_label && !src_head_is_generic;
        }
    }

    let src_low = src.to_ascii_lowercase();
    let (src_upper, src_lower, _) = detect_bound_directions(src);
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
                && !"零〇一二两兩三四五六七八九十百千万萬亿億兆负負正点點百分之年月日号號时時分秒元圆圓块塊角毛美元美分欧元歐英镑鎊日元韩韓港币幣人民币".contains(c)
        })
        .count();
    let src_non_num_latin_words = ordinary_latin_words(src)
        .into_iter()
        .filter(|w| parse_latin_word_integer(&[w.as_str()]).is_none() && !matches!(w.as_str(), "dollar" | "dollars" | "cent" | "cents" | "euro" | "euros" | "pound" | "pounds" | "percent" | "and" | "of"))
        .count();
    let src_non_num_foreign = src_hist.non_latin_foreign();

    // 1) 任何含否定或上下界约束的条款，若短标签为泛化词（如 `Note: $50.`）或未按词边界保留对应约束词，立即判定截断
    if src_has_neg_or_bound && (src_non_num_han >= 3 || src_non_num_latin_words >= 3) {
        if is_generic_label {
            return true;
        }
        let lbl_keeps_neg_or_bound = [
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
    }

    // 1b) `[QC-P2-4]` 具名交易主题句（含退款/运费/折扣/行李/餐费，如 `每笔订单退款金额为五十美元。`）被压成泛化占位标签（`Note: $50.` / `Memo: $50.`），一律拦截
    if is_generic_label && (src_non_num_han >= 4 || src_non_num_latin_words >= 4) {
        let st = detect_semantic_topics(src);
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
        let st = detect_semantic_topics(src);
        let lt = detect_semantic_topics(label);
        let topic_matched = (st.shipping && lt.shipping)
            || (st.baggage && lt.baggage)
            || (st.meal && lt.meal);
        if !topic_matched {
            return true;
        }
    }
    false
}

/// 判断译文是否仅剩孤立的数字/日期/金额/时间短片（如 `2026`、`11/28/2026`、`Nov 28, 2026`、`$25.50`、`USD 25.50`、`25.50 美元`、`23.5%`、`−12.5%`）。
fn is_bare_numeric_or_date_reply(dst: &str) -> bool {
    let trimmed = dst.trim();
    if trimmed.is_empty() || !trimmed.chars().any(|c| c.is_ascii_digit()) {
        return false;
    }
    let mut latin_tokens = 0usize;
    let mut han_tokens = 0usize;
    let mut total_alpha_chars = 0usize;
    let mut cur_latin = String::new();
    let mut cur_han = String::new();
    let flush_latin = |buf: &mut String, count: &mut usize, alpha_chars: &mut usize| -> bool {
        if buf.is_empty() {
            return true;
        }
        let low = buf.to_ascii_lowercase();
        *alpha_chars += low.chars().count();
        buf.clear();
        *count += 1;
        matches!(
            low.as_str(),
            "jan" | "january" | "feb" | "february" | "mar" | "march" | "apr" | "april"
                | "may" | "jun" | "june" | "jul" | "july" | "aug" | "august" | "sep" | "sept"
                | "september" | "oct" | "october" | "nov" | "november" | "dec" | "december"
                | "am" | "pm" | "utc" | "gmt" | "usd" | "eur" | "gbp" | "cny" | "rmb" | "jpy"
                | "krw" | "aud" | "cad" | "hkd" | "sgd" | "brl" | "rub" | "inr" | "chf"
                | "dollar" | "dollars" | "cent" | "cents" | "euro" | "euros" | "pound" | "pounds"
                | "yen" | "yuan" | "won" | "rupee" | "rupees" | "ruble" | "rubles" | "franc"
                | "francs" | "st" | "nd" | "rd" | "th" | "hr" | "hrs" | "hour" | "hours"
                | "min" | "mins" | "minute" | "minutes" | "sec" | "secs" | "second" | "seconds"
                | "day" | "days" | "wk" | "wks" | "week" | "weeks"
                | "percent" | "pct" | "kg" | "g" | "mg" | "gram" | "grams" | "kilogram" | "kilograms"
                | "km" | "m" | "cm" | "mm" | "meter" | "meters" | "metre" | "metres"
                | "ml" | "l" | "liter" | "liters" | "litre" | "litres" | "milliliter" | "milliliters"
        )
    };
    let flush_han = |buf: &mut String, count: &mut usize, alpha_chars: &mut usize| -> bool {
        if buf.is_empty() {
            return true;
        }
        *alpha_chars += buf.chars().count();
        let ok = buf.chars().all(|c| {
            "年月日号號天时時分秒点點上下午早晚周週星期美元美分欧元歐英镑鎊日元円韩韓港币幣人民币元块塊圆圓角毛整正克升米千毫厘公"
                .contains(c)
        });
        buf.clear();
        *count += 1;
        ok
    };
    for ch in trimmed.chars() {
        if ch.is_ascii_alphabetic() {
            if !flush_han(&mut cur_han, &mut han_tokens, &mut total_alpha_chars) {
                return false;
            }
            cur_latin.push(ch);
        } else if is_han_char(ch) {
            if !flush_latin(&mut cur_latin, &mut latin_tokens, &mut total_alpha_chars) {
                return false;
            }
            cur_han.push(ch);
        } else if matches!(ch, '원' | '엔' | '년' | '월' | '일' | '시' | '분' | '초') {
            if !flush_latin(&mut cur_latin, &mut latin_tokens, &mut total_alpha_chars)
                || !flush_han(&mut cur_han, &mut han_tokens, &mut total_alpha_chars)
            {
                return false;
            }
            han_tokens += 1;
            total_alpha_chars += 1;
        } else if ch == '$'
            && !cur_latin.is_empty()
            && cur_latin.len() <= 2
            && cur_latin.chars().all(|c| c.is_ascii_uppercase())
            && matches!(cur_latin.as_str(), "A" | "C" | "S" | "R" | "US" | "AU" | "CA" | "HK" | "NZ" | "NT")
        {
            // `[QC-P1-8]` 兼容带 1..=2 大写字母前缀的美元/比索币号（`A$50`、`C$50`、`HK$45.00`、`US$12.50`）
            total_alpha_chars += cur_latin.len();
            latin_tokens += 1;
            cur_latin.clear();
        } else if ch.is_alphabetic() {
            return false;
        } else {
            if !flush_latin(&mut cur_latin, &mut latin_tokens, &mut total_alpha_chars)
                || !flush_han(&mut cur_han, &mut han_tokens, &mut total_alpha_chars)
            {
                return false;
            }
        }
    }
    if !flush_latin(&mut cur_latin, &mut latin_tokens, &mut total_alpha_chars)
        || !flush_han(&mut cur_han, &mut han_tokens, &mut total_alpha_chars)
    {
        return false;
    }
    latin_tokens <= 3 && han_tokens <= 6 && (latin_tokens + han_tokens) <= 6 && total_alpha_chars <= 14
}

/// 针对纯数值/日期/金额译文检查目标语脚本一致性：
/// - 拉丁目标语（如 `en`/`fr`/`de`）残留汉字或非拉丁字（如 `二十五美元五十美分 → 25.50 美元`）判未译；
/// - 非汉字非拉丁目标语（如 `ko`/`ru`/`uk`/`ar`/`th`）残留汉字（如 `25.50 美元` / `2026年11月28日`）判未译；
/// - 非拉丁目标语（如 `zh`/`ja`/`ko`）出现未译英文货币/月份拼写词（如 `25.50 dollars` / `November 28, 2026`，放行国际缩写 `USD`/`AM`/`PM`/`kg`）判未译。
fn bare_numeric_reply_wrong_script(dst: &str, dst_hist: &ScriptHistogram, target_code: &str, is_echo: bool) -> bool {
    let target_is_latin = !matches!(
        target_code,
        "zh" | "zh-Hant" | "ja" | "ko" | "ru" | "uk" | "ar" | "he" | "th" | "hi" | "el"
    );
    if target_is_latin {
        return dst_hist.han >= 1 || dst_hist.non_latin_foreign() >= 1;
    }
    if !matches!(target_code, "zh" | "zh-Hant" | "ja") && dst_hist.han >= 1 {
        // 保留既有短年份回显豁免（如 `2026年 → 2026年` 译往 `ru`/`uk`），但拦截非回显残留（`二〇二六年 → 2026年`）及所有币种/其他单汉字残留（`100元 → 100元` 译往 `ko`）
        if !(is_echo && dst_hist.han == 1 && dst.trim().ends_with('年')) {
            return true;
        }
    }
    if dst_hist.latin > 0 {
        for raw in dst.split(|c: char| !c.is_ascii_alphabetic()) {
            if raw.is_empty() {
                continue;
            }
            let low = raw.to_ascii_lowercase();
            if matches!(
                low.as_str(),
                "dollar" | "dollars" | "cent" | "cents" | "euro" | "euros" | "pound" | "pounds"
                    | "yen" | "yuan" | "won" | "rupee" | "rupees" | "ruble" | "rubles"
                    | "january" | "february" | "march" | "april" | "june" | "july" | "august"
                    | "september" | "october" | "november" | "december" | "percent"
            ) {
                return true;
            }
        }
    }
    false
}

/// 保守判定：模型返回的一块文字是否明显属于「本应翻译却未译出」的正文（覆盖原样照抄、加前缀、只译首尾、整句原语种改写）。
/// 宁可放过短标签、代码、SQL、CLI、URL、文件路径、数字电话与 Title Case 品牌专名，绝不把合法原样保留或合理夹带品牌/代码/网址的译文误判为失败。
fn is_untranslated_prose(source: &str, translated: &str, target_code: &str) -> bool {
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
    // [R5-P2-1 / R6-P1-2 / R7-P1-2 / R7-P2-1] 严格按结构化语法校验纯数值/比较符/公差/日期/时间/币种/复合报价表达：
    // 1) 若原译两端均解析为纯结构化表达（含 `≤12.5%` ↔ `不超过 12.5%`、`不得超过百分之二十三点五` ↔ `≤23.5%` ↔ `Must not exceed 23.5%`、
    //    `一千五百克` ↔ `1.5 kg`、`九十分钟` ↔ `1.5 hours`、`十四天` ↔ `2 weeks`、`人民币壹佰贰拾叁元肆角伍分` ↔ `CNY 123.45`、`$12.13 -10%`），
    //    则必须精确匹配比较符、符号、值（含合法量纲换算）与币种；
    // 2) 原文不含任何字母（纯数字/符号/复合报价格如 `≤12.5%`、`±0.5%`、`$12.13 -10%`）时，绝不盲目放行被篡改方向、数量级或丢折扣的回复；
    // 3) 任何含商业条款/限定词的原文若被删成孤立数字/金额/日期，或被截成极短错误/泛化标签，或发生交易语义篡改（丢金额/方向反转/角色对调/禁令翻转/付款方互换），一律触发重试。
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
        return true;
    }
    if is_long_prose_truncated_to_label_number(&src_no_url, &src_no_url_hist, &dst_no_url) {
        return true;
    }
    if has_transactional_semantic_mismatch(&src_no_url, &src_no_url_hist, &dst_no_url, &dst_no_url_hist, target_code) {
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

    /// 偏好是 auto 时的翻译方向（以前 `translate_target` 的老口径，下面这些断言原样保留）。
    fn translate_target(blocks: &[Block]) -> Option<&'static str> {
        capture_target(blocks, lang::AUTO).map(|lang| lang.name)
    }

    fn line(text: &str, x: f64, y: f64, w: f64, h: f64) -> OcrLine {
        OcrLine {
            text: text.into(),
            x,
            y,
            w,
            h,
            ..Default::default()
        }
    }

    #[test]
    fn the_text_color_the_helper_measured_reaches_the_chinese_wrap_check() {
        // 辅助程序量到的字色（sRGB 三个通道）要原样交给折行判据：任何一个通道差得远——这里每次只有一个通道——就不并
        let merged = |first: [f64; 3], second: [f64; 3]| {
            let mut upper = line("所有的文字识别都在本机完成，图片不会离开你的电脑", 22.0, 100.0, 300.0, 20.0);
            let mut lower = line("只有识别出来的文字会发送给你选择的翻译服务。", 22.0, 126.0, 120.0, 20.0);
            upper.fg = Some(first.to_vec());
            lower.fg = Some(second.to_vec());
            merge_lines(&[upper, lower], 1.0).len()
        };
        assert_eq!(merged([30.0, 30.0, 30.0], [30.0, 30.0, 30.0]), 1, "同色：并");
        assert_eq!(merged([30.0, 30.0, 30.0], [90.0, 30.0, 30.0]), 2, "只有红色通道差得远：不并");
        assert_eq!(merged([30.0, 30.0, 30.0], [30.0, 90.0, 30.0]), 2, "只有绿色通道差得远：不并");
        assert_eq!(merged([30.0, 30.0, 30.0], [30.0, 30.0, 90.0]), 2, "只有蓝色通道差得远：不并");
    }

    #[test]
    fn a_text_color_that_is_not_three_finite_numbers_counts_as_not_measured() {
        assert_eq!(rgb_triple(None), None);
        assert_eq!(rgb_triple(Some(&vec![1.0, 2.0, 3.0])), Some([1.0, 2.0, 3.0]));
        for broken in [vec![], vec![1.0, 2.0], vec![1.0, 2.0, 3.0, 4.0], vec![f64::NAN, 2.0, 3.0], vec![1.0, f64::INFINITY, 3.0], vec![1.0, 2.0, f64::NEG_INFINITY]] {
            assert_eq!(rgb_triple(Some(&broken)), None, "{broken:?}");
        }
    }

    #[test]
    fn adjacent_lines_merge_into_one_block() {
        let lines = vec![
            line("The quick brown", 10.0, 10.0, 200.0, 20.0),
            line("fox jumps over", 10.0, 32.0, 180.0, 20.0),
            line("另一个段落", 10.0, 200.0, 120.0, 20.0),
        ];
        let blocks = merge_lines(&lines, 1.0);
        assert_eq!(blocks.len(), 2, "相邻两行应合成一段");
        assert_eq!(blocks[0].text, "The quick brown fox jumps over");
        assert!(blocks[0].h > 30.0, "高度要覆盖两行");
    }

    /// 带样式信息的一行（辅助程序新版的输出）。
    fn styled(text: &str, x: f64, y: f64, w: f64, h: f64, ink: OcrInk, room: f64) -> OcrLine {
        OcrLine {
            words: text
                .split_whitespace()
                .map(|word| OcrWord { t: word.to_string(), w: word.chars().count() as f64 * 6.0 })
                .collect(),
            bg: Some(vec![30.0, 30.0, 30.0]),
            fg: Some(vec![200.0, 201.0, 202.0]),
            ink: Some(ink),
            cover: Some(OcrInk { x: ink.x - 2.0, y: ink.y - 2.0, w: ink.w + 4.0, h: ink.h + 4.0 }),
            room: Some(room),
            ..line(text, x, y, w, h)
        }
    }

    #[test]
    fn old_sidecar_output_without_style_fields_still_parses_and_degrades_to_plain_blocks() {
        // 旧版辅助程序只有文字、位置和置信度：必须照样能用，样式字段退回「没有」
        let raw = r#"[{"text":"hello world","x":10,"y":20,"w":100,"h":16,"conf":0.9}]"#;
        let lines: Vec<OcrLine> = serde_json::from_str(raw).expect("旧格式要能解析");
        let blocks = merge_lines(&lines, 1.0);
        assert_eq!(blocks.len(), 1);
        let block = &blocks[0];
        assert_eq!((block.lines, block.bg.as_deref(), block.fg.as_deref()), (1, None, None));
        assert_eq!((block.ink, block.cover, block.room, block.words.len()), (None, None, None, 0));
    }

    #[test]
    fn new_sidecar_output_is_carried_into_the_block_in_logical_pixels() {
        let raw = r##"[{"text":"© New task","x":28,"y":168,"w":168,"h":28,"conf":1,
            "words":[{"t":"©","x":28,"w":46},{"t":"New","x":70,"w":50},{"t":"task","x":124,"w":72}],
            "bg":[30,30,30],"fg":[200,201,202],"ink":{"x":34,"y":166,"w":156,"h":26},"room":410,
            "cover":{"x":30,"y":162,"w":164,"h":34}}]"##;
        let lines: Vec<OcrLine> = serde_json::from_str(raw).expect("新格式要能解析");
        let blocks = merge_lines(&lines, 2.0); // Retina：图片像素 → 逻辑点要除以 2
        let block = &blocks[0];
        assert_eq!((block.x, block.y, block.w, block.h), (14.0, 84.0, 84.0, 14.0));
        assert_eq!(block.bg.as_deref(), Some("#1e1e1e"));
        assert_eq!(block.fg.as_deref(), Some("#c8c9ca"));
        assert_eq!(block.ink, Some(Rect { x: 17.0, y: 83.0, w: 78.0, h: 13.0 }));
        assert_eq!(block.cover, Some(Rect { x: 15.0, y: 81.0, w: 82.0, h: 17.0 }));
        assert_eq!(block.room, Some(205.0));
        assert_eq!(
            block.words,
            vec![
                Word { t: "©".into(), w: 23.0 },
                Word { t: "New".into(), w: 25.0 },
                Word { t: "task".into(), w: 36.0 },
            ]
        );
    }

    #[test]
    fn the_left_room_is_carried_in_logical_pixels_and_merged_like_the_right_room() {
        // 从右往左的文字：空白在笔画的左边。辅助程序给 room_left（图片像素），换算和合并方式与 room 一样
        let raw = r#"[{"text":"Hello world,","x":10,"y":20,"w":100,"h":16,"conf":1,"room":8,"room_left":410},
                       {"text":"and more","x":10,"y":38,"w":90,"h":16,"conf":1,"room":20,"room_left":120}]"#;
        let lines: Vec<OcrLine> = serde_json::from_str(raw).expect("新格式要能解析");
        let blocks = merge_lines(&lines, 2.0);
        assert_eq!(blocks.len(), 1);
        assert_eq!((blocks[0].room, blocks[0].room_left), (Some(4.0), Some(60.0)), "两边各取各行里最窄的，按 2 倍图换算");
        // 旧版辅助程序没有这个字段：当没量到
        let old: Vec<OcrLine> = serde_json::from_str(r#"[{"text":"hi","x":1,"y":2,"w":30,"h":10,"conf":1,"room":5}]"#).unwrap();
        assert_eq!(merge_lines(&old, 1.0)[0].room_left, None);
        // 负数、非有限数没有意义，当没量到；量到的 0 要保留（紧贴着别的东西）
        let bad = |value: &str| -> Option<f64> {
            let raw = format!(r#"[{{"text":"hi","x":1,"y":2,"w":30,"h":10,"conf":1,"room_left":{value}}}]"#);
            merge_lines(&serde_json::from_str::<Vec<OcrLine>>(&raw).unwrap(), 1.0)[0].room_left
        };
        assert_eq!((bad("-4"), bad("0"), bad("null")), (None, Some(0.0), None));
    }

    #[test]
    fn right_to_left_text_is_flagged_on_the_block_from_its_original_text() {
        let flag = |text: &str| merge_lines(&[line(text, 10.0, 10.0, 100.0, 16.0)], 1.0)[0].rtl;
        assert!(flag("الإعدادات"), "阿拉伯文");
        assert!(flag("הגדרות"), "希伯来文");
        assert!(flag("Wi-Fi الشبكة"), "夹着英文品牌名的阿拉伯文：拉丁字母 4 个、阿拉伯字母 6 个，仍是从右往左");
        assert!(flag("إعدادات 12:30 ٣٠٪"), "数字、标点不算");
        assert!(!flag("Settings"), "英文");
        assert!(!flag("设置与偏好"), "中文");
        assert!(!flag("設定 Wi-Fi"), "日文");
        assert!(!flag("설정"), "韩文");
        assert!(!flag("Настройки"), "西里尔字母是从左往右的");
        assert!(!flag("Settings الشبكة"), "拉丁字母 8 个、阿拉伯字母 6 个：不过半");
        assert!(!flag("12:30 !!"), "没有字母");
        assert!(flag("ا"), "只有一个阿拉伯字母也是从右往左");
        assert!(flag("ࢠࢡࢢ"), "阿拉伯文扩展 A（U+08A0 起）");
        assert!(flag("ݐݑݒ"), "阿拉伯文补充（U+0750 起）");
        assert!(flag("ﭐﻉﻊ"), "阿拉伯文的表现形式（U+FB50 起、U+FE70 起）");
        assert!(flag("\u{FB2A}\u{FB2B}"), "希伯来文的表现形式（U+FB1D 起，预组合的带点 שׁ שׂ）");
        assert!(flag("\u{06CC}\u{06D5}\u{06FF}"), "阿拉伯文主区间靠后的字母（波斯文 ی、库尔德文 ە、U+06FF）");
        assert!(!flag("abc ابج"), "拉丁字母 3 个、阿拉伯字母 3 个：要过半，平局不算");
        assert!(flag("abc ابجد"), "拉丁字母 3 个、阿拉伯字母 4 个：过半");
    }

    #[test]
    fn every_block_records_whether_the_target_language_is_right_to_left() {
        // 译文每一行的排版方向由目标语言定（阿拉伯语、希伯来语从右往左），和原文的方向无关：中文页译成阿拉伯语也是从右往左
        let fresh = || merge_lines(&[line("设置", 10.0, 10.0, 40.0, 16.0), line("通知", 10.0, 40.0, 40.0, 16.0)], 1.0);
        let mut blocks = fresh();
        assert!(blocks.iter().all(|block| !block.target_rtl), "刚合出来的块默认从左往右");
        for (pref, expected_code, rtl) in [("ar", "ar", true), ("he", "he", true), ("en", "en", false), (lang::AUTO, "en", false), ("ja", "ja", false)] {
            let mut blocks = fresh();
            let target = choose_target(&mut blocks, pref).map(|(lang, _)| lang).expect("中文页有目标语言");
            assert_eq!(target.code, expected_code, "偏好 {pref}");
            assert!(blocks.len() == 2 && blocks.iter().all(|block| block.target_rtl == rtl), "偏好 {pref}：target_rtl 应为 {rtl}");
        }
        // 原文是阿拉伯文、目标是中文：块的 rtl（原文方向）为 true，target_rtl 为 false
        let mut arabic = merge_lines(&[line("الإعدادات", 10.0, 10.0, 80.0, 16.0)], 1.0);
        assert_eq!(choose_target(&mut arabic, lang::AUTO).map(|(lang, _)| lang.code), Some("zh"));
        assert!(arabic[0].rtl && !arabic[0].target_rtl, "原文从右往左、译文是中文");
        // 一个字母都没有：没有目标语言，不动块
        let mut digits = merge_lines(&[line("12:30", 10.0, 10.0, 40.0, 16.0)], 1.0);
        assert!(choose_target(&mut digits, "ar").is_none() && !digits[0].target_rtl);
        // 换回英语要清掉，不能留着上一次的
        set_target_direction(&mut blocks, lang::lang_by_code("ar").unwrap());
        set_target_direction(&mut blocks, lang::lang_by_code("en").unwrap());
        assert!(blocks.iter().all(|block| !block.target_rtl));
        let json = serde_json::to_value(&blocks[0]).unwrap();
        assert_eq!(json["target_rtl"], false, "序列化的字段名是 target_rtl（前端 OverlayBlock 靠它）");
    }

    #[test]
    fn merged_lines_union_the_ink_keep_the_first_style_and_use_the_tightest_room() {
        let lines = vec![
            styled("The quick brown,", 10.0, 10.0, 200.0, 20.0, OcrInk { x: 12.0, y: 12.0, w: 190.0, h: 16.0 }, 120.0),
            OcrLine {
                bg: Some(vec![250.0, 250.0, 250.0]),
                ..styled("fox jumps over", 10.0, 32.0, 180.0, 20.0, OcrInk { x: 11.0, y: 34.0, w: 170.0, h: 16.0 }, 300.0)
            },
        ];
        let blocks = merge_lines(&lines, 1.0);
        assert_eq!(blocks.len(), 1, "以逗号结尾的行与下一行合成一段");
        let block = &blocks[0];
        assert_eq!(block.lines, 2);
        assert_eq!(block.bg.as_deref(), Some("#1e1e1e"), "沿用第一行的底色");
        assert_eq!(block.ink, Some(Rect { x: 11.0, y: 12.0, w: 191.0, h: 38.0 }), "笔画包围盒取并集");
        assert_eq!(block.cover, Some(Rect { x: 9.0, y: 10.0, w: 195.0, h: 42.0 }), "遮盖范围同样取并集");
        assert_eq!(block.room, Some(120.0), "右边的空白取各行里最窄的（最窄的在第一行：不是「取最后一行」）");
        let words: Vec<&str> = block.words.iter().map(|word| word.t.as_str()).collect();
        assert_eq!(words, ["The", "quick", "brown,", "fox", "jumps", "over"]);

        // 最窄的在最后一行：也要取到（不是「取第一行」）
        let reversed = vec![
            styled("The quick brown,", 10.0, 10.0, 200.0, 20.0, OcrInk { x: 12.0, y: 12.0, w: 190.0, h: 16.0 }, 300.0),
            styled("fox jumps over", 10.0, 32.0, 180.0, 20.0, OcrInk { x: 11.0, y: 34.0, w: 170.0, h: 16.0 }, 120.0),
        ];
        assert_eq!(merge_lines(&reversed, 1.0)[0].room, Some(120.0));
    }

    #[test]
    fn a_measured_zero_room_is_kept_not_swallowed_by_later_lines() {
        // 第一行「量到了，右边紧贴着别的东西」（0）和「没量到」（None）不是一回事
        let lines = vec![
            styled("The quick brown,", 10.0, 10.0, 200.0, 20.0, OcrInk { x: 12.0, y: 12.0, w: 190.0, h: 16.0 }, 0.0),
            styled("fox jumps over", 10.0, 32.0, 180.0, 20.0, OcrInk { x: 11.0, y: 34.0, w: 170.0, h: 16.0 }, 100.0),
        ];
        assert_eq!(merge_lines(&lines, 1.0)[0].room, Some(0.0));
    }

    #[test]
    fn a_line_without_ink_makes_the_whole_block_drop_its_boxes() {
        // 只剩部分行的笔画框，前端会按它定位：错一行、漏盖另一行。不给，前端就退回按 Vision 的框盖
        let first_missing = vec![
            OcrLine { ink: None, cover: None, room: None, ..line("The quick brown,", 10.0, 10.0, 200.0, 20.0) },
            styled("fox jumps over", 10.0, 32.0, 180.0, 20.0, OcrInk { x: 11.0, y: 34.0, w: 170.0, h: 16.0 }, 300.0),
        ];
        let block = &merge_lines(&first_missing, 1.0)[0];
        assert_eq!(block.lines, 2);
        assert_eq!((block.ink, block.cover), (None, None), "首行没有：不能只留后一行的框");
        assert_eq!(block.room, Some(300.0), "没量到的行不参与「取最窄」，不把别的行的值丢掉");

        let last_missing = vec![
            styled("The quick brown,", 10.0, 10.0, 200.0, 20.0, OcrInk { x: 12.0, y: 12.0, w: 190.0, h: 16.0 }, 300.0),
            OcrLine { ink: None, cover: None, room: None, ..line("fox jumps over", 10.0, 32.0, 180.0, 20.0) },
        ];
        let block = &merge_lines(&last_missing, 1.0)[0];
        assert_eq!((block.ink, block.cover), (None, None), "后一行没有：同样整块不给");
    }

    #[test]
    fn style_colors_missing_on_the_first_line_are_taken_from_a_later_one() {
        let lines = vec![
            OcrLine { bg: None, fg: None, ..line("The quick brown,", 10.0, 10.0, 200.0, 20.0) },
            styled("fox jumps over", 10.0, 32.0, 180.0, 20.0, OcrInk { x: 11.0, y: 34.0, w: 170.0, h: 16.0 }, 300.0),
        ];
        let block = &merge_lines(&lines, 1.0)[0];
        assert_eq!((block.bg.as_deref(), block.fg.as_deref()), (Some("#1e1e1e"), Some("#c8c9ca")));
    }

    /// 块里每一块的 (行数, 文字)，看分块结果用。
    fn shape(blocks: &[Block]) -> Vec<(u32, &str)> {
        blocks.iter().map(|block| (block.lines, block.text.as_str())).collect()
    }

    /// 真 Vision 在 1 倍图上量到的一页文章（标题、三段、脚注）。一段两行、一段三行、一段首行缩进两字（末行 `口和复制粘贴。`）。
    fn article_lines() -> Vec<OcrLine> {
        vec![
            line("SENSE 截屏翻译", 22.0, 20.0, 150.0, 22.0),
            line("SENSE 是一款运行在 macOS上的 AI 翻译器，可以翻译", 22.0, 56.0, 370.0, 20.0),
            line("你在屏幕上选中的任何内容。", 22.0, 82.0, 190.0, 20.0),
            line("为了保护你的隐私，所有的文字识别都在本机完成，图", 22.0, 120.0, 358.0, 20.0),
            line("片不会离开你的电脑。只有识别出来的文字会发送给你", 24.0, 144.0, 356.0, 22.0),
            line("选择的翻译服务，而密钥只保存在系统钥匙串里。", 22.0, 170.0, 324.0, 20.0),
            line("按下快捷键，拖出一个框，译文会直接盖在原文的", 52.0, 208.0, 328.0, 22.0),
            line("位置上，字号和颜色都和原文一致，不用再来回切换窗", 22.0, 234.0, 358.0, 20.0),
            line("口和复制粘贴。", 24.0, 260.0, 98.0, 19.0),
            line("提示：首次使用需要授权屏幕录制。", 24.0, 296.0, 186.0, 16.0),
        ]
    }

    #[test]
    fn a_wrapped_chinese_paragraph_becomes_one_block_with_no_spaces_between_characters() {
        let blocks = merge_lines(&article_lines(), 1.0);
        assert_eq!(
            shape(&blocks),
            [
                (1, "SENSE 截屏翻译"),
                (2, "SENSE 是一款运行在 macOS上的 AI 翻译器，可以翻译你在屏幕上选中的任何内容。"),
                (3, "为了保护你的隐私，所有的文字识别都在本机完成，图片不会离开你的电脑。只有识别出来的文字会发送给你选择的翻译服务，而密钥只保存在系统钥匙串里。"),
                (3, "按下快捷键，拖出一个框，译文会直接盖在原文的位置上，字号和颜色都和原文一致，不用再来回切换窗口和复制粘贴。"),
                (1, "提示：首次使用需要授权屏幕录制。"),
            ],
            "标题、三段正文、脚注：段落各合成一块，标题和脚注自己一块"
        );
        // 合并后的框是各行的并集，单行行高仍是一行的高度（译文字号靠它，不能变成两倍三倍）
        let two = &blocks[1];
        assert_eq!((two.x, two.y, two.w, two.h, two.line_h), (22.0, 56.0, 370.0, 46.0, 20.0));
        // 首行缩进（52 → 22）：块的左缘取最靠左的
        let indented = &blocks[3];
        assert_eq!((indented.x, indented.w, indented.line_h), (22.0, 358.0, 22.0));
        // 翻译方向仍按整页的汉字 / 字母判（中文为主：译成英文）
        assert_eq!(translate_target(&blocks), Some("英文"));
    }

    #[test]
    fn chinese_menus_sidebars_settings_rows_and_plain_lists_stay_one_block_per_line() {
        // 真 Vision 量到的一页（语料里的另一页，文字与夹具略有不同）：左边是侧栏菜单，中间是设置页的「标题 + 描述」，下面是一列带逗号的功能列表（宽度只差 14px）。
        // 它们每行都是独立的一条，一行不许并进别的行
        let lines = vec![
            line("新建任务", 14.0, 6.0, 58.0, 20.0),
            line("界面语言", 182.0, 20.0, 62.0, 18.0),
            line("设置与偏好", 14.0, 36.0, 72.0, 20.0),
            line("选择应用的界面语言和显示区域", 182.0, 38.0, 184.0, 18.0),
            line("使用说明与帮助中", 14.0, 66.0, 114.0, 20.0),
            line("自动更新", 184.0, 69.0, 62.0, 21.0),
            line("有新版本时自动下载并在下次启动时安装", 182.0, 90.0, 234.0, 18.0),
            line("聪手", 14.0, 98.0, 30.0, 18.0),
            line("隐私模式", 182.0, 122.0, 64.0, 20.0),
            line("退出", 14.0, 128.0, 30.0, 18.0),
            line("开启后不会保存任何查询和翻译记录", 182.0, 142.0, 208.0, 18.0),
            line("通知中心", 14.0, 158.0, 58.0, 19.0),
            line("隐私与安全设置", 14.0, 186.0, 100.0, 20.0),
            line("支持中英互译，识别准确率高", 170.0, 202.0, 182.0, 22.0),
            line("离线识别，不上传任何图片", 170.0, 224.0, 168.0, 20.0),
            line("译文原位替换到截图上", 170.0, 244.0, 142.0, 20.0),
            line("查词卡片按常用度排序义项", 170.0, 266.0, 170.0, 18.0),
        ];
        let blocks = merge_lines(&lines, 1.0);
        assert_eq!(blocks.len(), lines.len(), "一行一块：{:?}", shape(&blocks));
        assert!(blocks.iter().all(|block| block.lines == 1));
    }

    #[test]
    fn a_menu_whose_lines_have_equal_widths_is_still_not_merged_when_nothing_in_it_reads_like_prose() {
        // 宽度完全一样、紧挨着、左对齐、都不以句号结尾——只差一个逗号句号：没有它，几何再像折行也不合
        let labels = ["管理已授权的应用和设备", "查看所有已保存的搜索记录", "使用说明与帮助中心入口", "屏幕录制与辅助功能权限"];
        let lines: Vec<OcrLine> = labels.iter().enumerate().map(|(index, label)| line(label, 14.0, 6.0 + 22.0 * index as f64, 168.0, 18.0)).collect();
        assert_eq!(merge_lines(&lines, 1.0).len(), labels.len());
    }

    #[test]
    fn a_sidebar_beside_an_article_does_not_split_the_paragraph_and_blocks_stay_in_reading_order() {
        // 左边侧栏、右边正文：按 y 排序后两栏的行交错（正文的第二行和第一行之间夹着侧栏的一项）
        let lines = vec![
            line("设置与偏好", 14.0, 104.0, 76.0, 20.0),
            line("所有的文字识别都在本机完成，图片不会离开你的电脑", 200.0, 100.0, 300.0, 20.0),
            line("使用说明与帮助中心", 14.0, 134.0, 136.0, 20.0),
            line("只有识别出来的文字会发送给你选择的翻译服务，而", 200.0, 126.0, 296.0, 20.0),
            line("密钥只保存在系统钥匙串里。", 200.0, 152.0, 150.0, 20.0),
        ];
        let blocks = merge_lines(&lines, 1.0);
        assert_eq!(
            shape(&blocks),
            [
                (3, "所有的文字识别都在本机完成，图片不会离开你的电脑只有识别出来的文字会发送给你选择的翻译服务，而密钥只保存在系统钥匙串里。"),
                (1, "设置与偏好"),
                (1, "使用说明与帮助中心"),
            ],
            "块按第一行的位置排：正文先，侧栏两项随后"
        );
    }

    #[test]
    fn merged_chinese_lines_follow_the_same_union_rules_as_any_other_merge() {
        // words / ink / cover / room / 底色 的合并语义不因走了中文这条路而变：沿用第一行的底色，框取并集，空白取最窄
        let lines = vec![
            styled("所有的文字识别都在本机完成，图片不会离开你的电脑", 22.0, 100.0, 300.0, 20.0, OcrInk { x: 24.0, y: 102.0, w: 296.0, h: 16.0 }, 120.0),
            OcrLine {
                bg: Some(vec![250.0, 250.0, 250.0]),
                ..styled("只有识别出来的文字会发送给你选择的翻译服务。", 22.0, 126.0, 120.0, 20.0, OcrInk { x: 23.0, y: 128.0, w: 116.0, h: 16.0 }, 300.0)
            },
        ];
        let blocks = merge_lines(&lines, 1.0);
        assert_eq!(blocks.len(), 1);
        let block = &blocks[0];
        assert_eq!(block.lines, 2);
        assert_eq!(block.text, "所有的文字识别都在本机完成，图片不会离开你的电脑只有识别出来的文字会发送给你选择的翻译服务。");
        assert_eq!(block.bg.as_deref(), Some("#1e1e1e"), "沿用第一行的底色");
        assert_eq!(block.ink, Some(Rect { x: 23.0, y: 102.0, w: 297.0, h: 42.0 }), "笔画包围盒取并集");
        assert_eq!(block.cover, Some(Rect { x: 21.0, y: 100.0, w: 301.0, h: 46.0 }), "遮盖范围取并集");
        assert_eq!(block.room, Some(120.0), "右边的空白取各行里最窄的");
        let words: Vec<&str> = block.words.iter().map(|word| word.t.as_str()).collect();
        assert_eq!(words, ["所有的文字识别都在本机完成，图片不会离开你的电脑", "只有识别出来的文字会发送给你选择的翻译服务。"], "中文行没有空格，一行就是一个词，逐行接上");

        // 有一行没量到笔画框：整块不给（和英文行一样）
        let mut missing = lines.clone();
        missing[1].ink = None;
        missing[1].cover = None;
        let block = &merge_lines(&missing, 1.0)[0];
        assert_eq!((block.lines, block.ink, block.cover), (2, None, None));
    }

    #[test]
    fn two_chinese_lines_joined_by_the_old_comma_rule_get_no_space_between_the_characters() {
        // 以 `，` 结尾的两行，英文那条老路照合（诗句、短句都会），只是汉字之间不再塞一个半角空格
        let lines = vec![line("欲穷千里目，", 10.0, 10.0, 80.0, 20.0), line("更上一层楼。", 10.0, 32.0, 80.0, 20.0)];
        assert_eq!(shape(&merge_lines(&lines, 1.0)), [(2, "欲穷千里目，更上一层楼。")]);
    }

    #[test]
    fn english_old_rule_still_merges_what_it_merged_and_the_hard_wrap_rule_goes_on_from_there() {
        // 英文那条老路没动（它的每个子条件在下面一个用例里逐条钉着），但它不再是英文合并的全部：
        // 以前连逗号结尾的多行段落只会两两合并（合并后用整块的高度比下一行，第三行就对不上），现在一整段合成一块——
        // 老路先合上前两行，英文硬折行（`en_wrap`）把后面的行接到「同列上一行」所在的块上
        let paragraph = vec![
            line("The quick brown,", 10.0, 10.0, 200.0, 20.0),
            line("fox jumps over the,", 10.0, 32.0, 190.0, 20.0),
            line("lazy dog and then,", 10.0, 54.0, 180.0, 20.0),
            line("runs away quickly", 10.0, 76.0, 170.0, 20.0),
        ];
        assert_eq!(shape(&merge_lines(&paragraph, 1.0)), [(4, "The quick brown, fox jumps over the, lazy dog and then, runs away quickly")]);
        // 下一行小写开头
        let lowercase = vec![line("Open the settings", 10.0, 10.0, 160.0, 20.0), line("to configure the app.", 10.0, 32.0, 190.0, 20.0)];
        assert_eq!(shape(&merge_lines(&lowercase, 1.0)), [(2, "Open the settings to configure the app.")]);
        // 独立的英文行
        let menu = vec![line("Settings", 10.0, 10.0, 60.0, 20.0), line("Keyboard shortcuts", 10.0, 32.0, 130.0, 20.0), line("About", 10.0, 54.0, 40.0, 20.0)];
        assert_eq!(merge_lines(&menu, 1.0).len(), 3);
        // 连字符结尾：合并仍由老路认领，只是英文单词被连字符断开的，拼接时不再隔空格（`inter-national`；以前是 `inter- national`）
        let hyphen = vec![line("an inter-", 10.0, 10.0, 70.0, 20.0), line("national event", 10.0, 32.0, 110.0, 20.0)];
        assert_eq!(shape(&merge_lines(&hyphen, 1.0)), [(2, "an inter-national event")]);
        // 中文行后面跟小写拉丁开头的行：英文那条老路合，边界有拉丁字符，隔一个空格（与以前一样）
        let mixed = vec![line("使用前请先打开", 10.0, 10.0, 150.0, 20.0), line("macOS 的系统设置", 10.0, 32.0, 130.0, 20.0)];
        assert_eq!(shape(&merge_lines(&mixed, 1.0)), [(2, "使用前请先打开 macOS 的系统设置")]);
        // 上一行已经说完（现有那套句末字符里的任何一个）：下一行即便小写开头也是新的一句，不合
        for end in ".!?。！？:：;；$>|/\\）)】]」』".chars() {
            let lines = vec![line(&format!("done{end}"), 10.0, 10.0, 80.0, 20.0), line("next one", 10.0, 32.0, 80.0, 20.0)];
            assert_eq!(merge_lines(&lines, 1.0).len(), 2, "上一行以「{end}」结尾：不合");
        }
        // 英文段落和中文段落同在一页：各走各的
        let page = vec![
            line("Open the settings", 10.0, 10.0, 160.0, 20.0),
            line("to configure the app.", 10.0, 32.0, 190.0, 20.0),
            line("SENSE 是一款运行在 macOS上的 AI 翻译器，可以翻译", 10.0, 80.0, 370.0, 20.0),
            line("你在屏幕上选中的任何内容。", 10.0, 106.0, 190.0, 20.0),
        ];
        assert_eq!(
            shape(&merge_lines(&page, 1.0)),
            [(2, "Open the settings to configure the app."), (2, "SENSE 是一款运行在 macOS上的 AI 翻译器，可以翻译你在屏幕上选中的任何内容。")]
        );
    }

    #[test]
    fn each_condition_of_the_english_rule_is_pinned_one_by_one() {
        // 英文那条老路的子条件（同列、间隙、行高、`ends_open`、`starts_lower`）搬进了闭包：每一条单独钉住。
        // 第一行只用两个词（`Quick brown,`）：英文硬折行（`en_wrap`）要求上一行至少四个词，不会插手，这里测的是老路自己。
        // 基准：上一行以逗号结尾、下一行大写开头（只靠 `ends_open` 合并），几何合格。期望值按老判据逐行移植算出
        let merged = |first: &str, second: OcrLine| merge_lines(&[line(first, 10.0, 10.0, 200.0, 20.0), second], 1.0).len() == 1;
        assert!(merged("Quick brown,", line("Fox jumps over", 10.0, 32.0, 190.0, 20.0)), "基准：逗号结尾 + 同列 + 紧挨着 + 行高一样 → 合");
        // 同列：下一行的左缘要落在上一块左缘 ± 0.35 倍块宽之内
        assert!(merged("Quick brown,", line("Fox jumps over", 60.0, 32.0, 190.0, 20.0)));
        assert!(!merged("Quick brown,", line("Fox jumps over", 95.0, 32.0, 190.0, 20.0)), "左缘偏出去 85（> 70）");
        assert!(merged("Quick brown,", line("Fox jumps over", -40.0, 32.0, 190.0, 20.0)), "往左偏 50（< 70）也算同列");
        assert!(!merged("Quick brown,", line("Fox jumps over", -70.0, 32.0, 190.0, 20.0)), "往左偏 80（> 70）");
        // 竖直间隙：≥ −2 且 < 0.55 倍块高（块高 20 → 11）
        assert!(merged("Quick brown,", line("Fox jumps over", 10.0, 40.0, 190.0, 20.0)), "间隙 10 < 11");
        assert!(!merged("Quick brown,", line("Fox jumps over", 10.0, 42.0, 190.0, 20.0)), "间隙 12 ≥ 11");
        assert!(merged("Quick brown,", line("Fox jumps over", 10.0, 28.0, 190.0, 20.0)), "重叠 2 还算");
        assert!(!merged("Quick brown,", line("Fox jumps over", 10.0, 27.0, 190.0, 20.0)), "重叠 3 不算");
        // 行高：差 < 较大者的 40%
        assert!(merged("Quick brown,", line("Fox jumps over", 10.0, 32.0, 190.0, 13.0)), "20 vs 13：差 7 < 8");
        assert!(!merged("Quick brown,", line("Fox jumps over", 10.0, 32.0, 190.0, 12.0)), "20 vs 12：差 8 不 < 8");
        // 上一行怎么结尾：逗号、全角逗号、连字符、破折号都算「没说完」，别的（句号、分号、冒号、右括号）不算
        for open in ["Quick brown,", "Quick brown，", "Quick inter-", "Quick brown—"] {
            assert!(merged(open, line("Fox jumps over", 10.0, 32.0, 190.0, 20.0)), "「{open}」没说完，下一行大写开头也合");
        }
        for closed in ["Quick brown.", "Quick brown;", "Quick brown:", "Quick (brown)", "Quick brown"] {
            assert!(!merged(closed, line("Fox jumps over", 10.0, 32.0, 190.0, 20.0)), "「{closed}」：既没有逗号 / 连字符，下一行又不是小写开头，不合");
        }
        // 下一行小写开头（上一行没有逗号）才合；上一行已说完则不合（上面那个循环已经钉过字符表）
        assert!(merged("Quick brown", line("fox jumps over", 10.0, 32.0, 190.0, 20.0)));
        assert!(!merged("Quick brown", line("Fox jumps over", 10.0, 32.0, 190.0, 20.0)));
        assert!(!merged("Quick brown.", line("fox jumps over", 10.0, 32.0, 190.0, 20.0)), "说完了：小写开头也不合");
        let blank = merge_lines(&[line("Quick brown,", 10.0, 10.0, 200.0, 20.0), line("   ", 10.0, 32.0, 190.0, 20.0)], 1.0);
        assert_eq!(shape(&blank), [(1, "Quick brown,")], "空白行直接被丢掉，没有下一行可并");
    }

    #[test]
    fn a_merged_block_keeps_the_first_lines_color_and_starts_at_the_leftmost_edge() {
        // 首行缩进：块的左缘取最靠左的行，宽度从那里量到最右的右缘；各行里字色不同时沿用第一行的（色差在容差内才会合）
        let mut lines = vec![
            styled("按下快捷键，拖出一个框，译文会直接盖在原文的", 52.0, 208.0, 328.0, 22.0, OcrInk { x: 54.0, y: 210.0, w: 324.0, h: 17.0 }, 100.0),
            styled("位置上，字号和颜色都和原文一致，不用再来回切换窗", 22.0, 234.0, 358.0, 20.0, OcrInk { x: 24.0, y: 236.0, w: 354.0, h: 16.0 }, 90.0),
            styled("口和复制粘贴。", 24.0, 260.0, 98.0, 19.0, OcrInk { x: 26.0, y: 262.0, w: 94.0, h: 15.0 }, 250.0),
        ];
        lines[1].fg = Some(vec![210.0, 205.0, 200.0]);
        lines[2].fg = Some(vec![190.0, 190.0, 190.0]);
        let block = &merge_lines(&lines, 1.0)[0];
        assert_eq!(block.lines, 3);
        assert_eq!((block.x, block.w, block.line_h), (22.0, 358.0, 22.0));
        assert_eq!(block.fg.as_deref(), Some("#c8c9ca"), "沿用第一行的字色");
        assert_eq!(block.room, Some(90.0), "空白取最窄的");
        // 字色差得远（标题 + 灰色的摘要）：不合，各自一块、各用各的字色
        let mut apart = vec![
            styled("电科金仓发布 KES AI 数据库，面向多模态场景", 430.0, 462.0, 226.0, 22.0, OcrInk { x: 432.0, y: 464.0, w: 222.0, h: 17.0 }, 100.0),
            styled("让大模型看懂私有数据。", 430.0, 484.0, 140.0, 20.0, OcrInk { x: 432.0, y: 486.0, w: 136.0, h: 15.0 }, 200.0),
        ];
        apart[0].fg = Some(vec![38.0, 38.0, 38.0]);
        apart[1].fg = Some(vec![127.0, 127.0, 127.0]);
        assert_eq!(merge_lines(&apart, 1.0).len(), 2, "字色差 89：不是同一段文字");
        // 字色缺一边（旧版辅助程序、像素分析失败）：不能因为缺数据就不合并
        apart[1].fg = None;
        assert_eq!(merge_lines(&apart, 1.0).len(), 1);
        // 字色不是三个通道 / 有非有限数：当作没有，不影响合并
        apart[0].fg = Some(vec![38.0, 38.0]);
        apart[1].fg = Some(vec![127.0, f64::NAN, 127.0]);
        assert_eq!(merge_lines(&apart, 1.0).len(), 1);
    }

    #[test]
    fn the_translation_direction_counts_every_block_not_only_the_first() {
        let chinese_first = vec![line("你好", 10.0, 10.0, 40.0, 20.0), line("The quick brown fox jumps over the lazy dog and keeps running", 10.0, 200.0, 400.0, 20.0)];
        assert_eq!(translate_target(&merge_lines(&chinese_first, 1.0)), Some("中文"), "整页英文多：译成中文");
        let english_first = vec![line("Hi", 10.0, 10.0, 20.0, 20.0), line("这是一整段很长的中文说明文字，用来把汉字的数量堆上去", 10.0, 200.0, 400.0, 20.0)];
        assert_eq!(translate_target(&merge_lines(&english_first, 1.0)), Some("英文"), "整页中文多：译成英文");
        assert_eq!(translate_target(&merge_lines(&[line("12345 ——", 10.0, 10.0, 80.0, 20.0)], 1.0)), None, "没有汉字也没有拉丁字母");
    }

    #[test]
    fn a_retina_image_groups_lines_exactly_like_the_same_page_at_one_x() {
        let one_x = article_lines();
        let two_x: Vec<OcrLine> = one_x.iter().map(|l| line(&l.text, l.x * 2.0, l.y * 2.0, l.w * 2.0, l.h * 2.0)).collect();
        let (a, b) = (merge_lines(&one_x, 1.0), merge_lines(&two_x, 2.0));
        assert_eq!(shape(&a), shape(&b));
        for (left, right) in a.iter().zip(&b) {
            assert_eq!((left.x, left.y, left.w, left.h, left.line_h), (right.x, right.y, right.w, right.h, right.line_h));
        }
    }

    #[test]
    fn the_input_order_does_not_matter_and_empty_or_blank_lines_are_ignored() {
        let mut shuffled = article_lines();
        shuffled.reverse();
        shuffled.push(line("   ", 22.0, 100.0, 50.0, 20.0));
        shuffled.push(line("", 22.0, 101.0, 50.0, 20.0));
        assert_eq!(shape(&merge_lines(&shuffled, 1.0)), shape(&merge_lines(&article_lines(), 1.0)));
        assert!(merge_lines(&[], 1.0).is_empty());
    }

    #[test]
    fn non_finite_numbers_from_the_sidecar_never_reach_the_blocks() {
        // JSON 里写不出 NaN，但结构体里能有；一个都不能漏进块里（前端拿到 NaN 会算出整屏的 NaN 坐标）
        assert_eq!(scaled_rect(Some(OcrInk { x: f64::NAN, y: 0.0, w: 5.0, h: 5.0 }), 1.0), None);
        assert_eq!(scaled_rect(Some(OcrInk { x: 0.0, y: 0.0, w: f64::INFINITY, h: 5.0 }), 1.0), None);
        assert_eq!(scaled_rect(Some(OcrInk { x: 0.0, y: 0.0, w: 5.0, h: -1.0 }), 1.0), None);
        assert_eq!(scaled_rect(Some(OcrInk { x: 0.0, y: 0.0, w: 5.0, h: 5.0 }), 2.0), Some(Rect { x: 0.0, y: 0.0, w: 2.5, h: 2.5 }));
        assert_eq!(scaled_rect(None, 1.0), None);

        let nan_everywhere = OcrLine {
            room: Some(f64::NAN),
            words: vec![OcrWord { t: "ok".into(), w: 12.0 }, OcrWord { t: "bad".into(), w: f64::NAN }, OcrWord { t: "inf".into(), w: f64::INFINITY }],
            ink: Some(OcrInk { x: 0.0, y: f64::NAN, w: 5.0, h: 5.0 }),
            ..line("ok bad inf", 0.0, 0.0, 50.0, 10.0)
        };
        let block = &merge_lines(&[nan_everywhere], 1.0)[0];
        assert_eq!((block.room, block.ink), (None, None));
        assert_eq!(block.words, vec![Word { t: "ok".into(), w: 12.0 }]);
        assert_eq!(rgb_hex(Some(&vec![f64::NAN, 1.0, 2.0])), None);
        assert_eq!(rgb_hex(Some(&vec![f64::INFINITY, 1.0, 2.0])), None);
    }

    #[test]
    fn the_overlay_is_enlarged_whenever_there_is_a_banner_to_show() {
        let unchanged = Block { unchanged: true, ..Default::default() };
        let changed = Block::default();
        let none: Option<String> = None;
        let some = Some("x".to_string());
        assert!(needs_alert_room(&some, &none, &[changed.clone()]), "翻译失败");
        assert!(needs_alert_room(&none, &some, &[changed.clone()]), "位置不准");
        assert!(needs_alert_room(&none, &none, &[unchanged.clone(), unchanged.clone()]), "全部原样保留：覆盖层里只有一条说明，选区再小也要放得下");
        assert!(!needs_alert_room(&none, &none, &[unchanged.clone(), changed.clone()]), "只要有一块要画，就不放大");
        assert!(!needs_alert_room(&none, &none, &[changed.clone()]));
        assert!(!needs_alert_room(&none, &none, &[]), "没有任何块（识别失败走别的分支）不算「全部原样」");
    }

    #[test]
    fn nonsense_style_values_are_dropped_instead_of_breaking_the_capture() {
        let broken = OcrLine {
            bg: Some(vec![1.0, 2.0]), // 少一个通道
            fg: Some(vec![300.0, -5.0, 12.4]), // 越界：夹进 0–255
            ink: Some(OcrInk { x: 1.0, y: 1.0, w: 0.0, h: 9.0 }), // 零宽
            cover: Some(OcrInk { x: 1.0, y: 1.0, w: 5.0, h: -3.0 }), // 负高
            room: Some(-4.0),
            words: vec![OcrWord { t: "ok".into(), w: 12.0 }, OcrWord { t: "zero".into(), w: 0.0 }],
            ..line("ok zero", 0.0, 0.0, 50.0, 10.0)
        };
        let block = &merge_lines(&[broken], 1.0)[0];
        assert_eq!(block.bg, None);
        assert_eq!(block.fg.as_deref(), Some("#ff000c"));
        assert_eq!((block.ink, block.cover), (None, None));
        assert_eq!(block.room, None, "负数的空白没有意义，当没量到");
        assert_eq!(block.words, vec![Word { t: "ok".into(), w: 12.0 }], "宽度为 0 的词没有信息量，丢掉");
    }

    #[test]
    fn shifting_a_block_moves_its_ink_box_too() {
        let mut block = Block {
            x: 10.0,
            y: 20.0,
            ink: Some(Rect { x: 12.0, y: 22.0, w: 50.0, h: 10.0 }),
            cover: Some(Rect { x: 10.0, y: 20.0, w: 54.0, h: 14.0 }),
            ..Default::default()
        };
        block.shift(5.0, -3.0);
        assert_eq!((block.x, block.y), (15.0, 17.0));
        assert_eq!(block.ink, Some(Rect { x: 17.0, y: 19.0, w: 50.0, h: 10.0 }), "笔画框不跟着挪，覆盖层就盖歪了");
        assert_eq!(block.cover, Some(Rect { x: 15.0, y: 17.0, w: 54.0, h: 14.0 }), "遮盖范围也要跟着挪");
        block.ink = None;
        block.cover = None;
        block.shift(1.0, 1.0); // 没有笔画框也不能出错
        assert_eq!((block.x, block.y), (16.0, 18.0));
    }

    /// 真正的辅助程序：不是占位脚本，也不比源码旧。没有就返回 None，调用方跳过并说明。
    /// 没有 swiftc 时 build.rs 放的是占位脚本，这时没东西可测。
    fn real_sidecar() -> Option<PathBuf> {
        let Ok(binary) = ocr_binary() else {
            eprintln!("跳过：找不到 sense-ocr");
            return None;
        };
        if std::fs::read(&binary).map(|bytes| bytes.starts_with(b"#!")).unwrap_or(true) {
            eprintln!("跳过：sense-ocr 是占位脚本，不是真产物");
            return None;
        }
        // build.rs 编译失败时只发 cargo:warning 并保留旧产物——这时跑旧产物等于没测新源码，必须报出来
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
        if binary.starts_with(manifest.join("binaries")) {
            let modified = |path: &Path| std::fs::metadata(path).and_then(|meta| meta.modified()).ok();
            if let (Some(source), Some(product)) = (modified(&manifest.join("tools/ocr.swift")), modified(&binary)) {
                assert!(
                    product >= source,
                    "OCR 辅助程序比 tools/ocr.swift 旧，这里跑的不是当前源码：swiftc 编译失败了（build.rs 只发警告、保留旧产物，先 cargo build 看警告），\
                     或者编译被 SENSE_SKIP_OCR 跳过了（没有警告：去掉它再 cargo build）"
                );
            }
        }
        Some(binary)
    }

    #[test]
    fn real_ocr_sidecar_passes_its_own_pixel_selftest() {
        // 像素分析（底色 / 字色 / 笔画包围盒 / 右边的空白）、语言挑选、切词写在 Swift 里，它们的逻辑靠辅助程序自带的自检守住
        let Some(binary) = real_sidecar() else {
            return;
        };
        let mut command = Command::new(&binary);
        command.arg("--selftest");
        let (ok, stdout, stderr) = run_with_timeout(command, Duration::from_secs(30)).expect("自检要能跑起来");
        assert!(ok, "辅助程序自检失败：{}", String::from_utf8_lossy(&stderr));
        assert!(String::from_utf8_lossy(&stdout).contains("selftest ok"));
    }

    /// 跑真的 OCR。图在 tests/fixtures/（来源和重做办法见那里的 README），是真实渲染出来的截图。
    fn recognized_lines(fixture: &str) -> Vec<OcrLine> {
        let png = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(fixture);
        assert!(png.exists(), "缺测试图片 {}", png.display());
        run_ocr(&png).expect("识别要能跑完")
    }

    /// 直接跑辅助程序一次，可带环境变量：返回 stdout 解析成的 JSON 和 stderr（带 `SENSE_OCR_TRACE=1` 时里面有 trace 行）。
    /// 比较两次运行时比的是解析后的整个 JSON（置信度、逐词框、像素分析全在里面），不是关键字。
    fn sidecar_run(fixture: &str, envs: &[(&str, &str)]) -> (serde_json::Value, String) {
        let png = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(fixture);
        assert!(png.exists(), "缺测试图片 {}", png.display());
        let mut command = Command::new(ocr_binary().expect("找得到 sense-ocr"));
        command.arg(&png).envs(envs.iter().copied());
        let (ok, stdout, stderr) = run_with_timeout(command, OCR_TIMEOUT).expect("识别要能跑完");
        let stderr = String::from_utf8_lossy(&stderr).to_string();
        assert!(ok, "{fixture}：辅助程序失败：{stderr}");
        (serde_json::from_slice(&stdout).unwrap_or_else(|err| panic!("{fixture}：输出不是 JSON：{err}")), stderr)
    }

    /// 只做前两遍（`SENSE_OCR_PASSES=2`，仅供测试）时的输出
    fn two_pass_run(fixture: &str) -> serde_json::Value {
        sidecar_run(fixture, &[("SENSE_OCR_PASSES", "2")]).0
    }

    fn third_pass_used(trace: &str) -> bool {
        trace.contains("usedAutomatic=true")
    }

    fn joined(lines: &[OcrLine]) -> String {
        lines.iter().map(|line| line.text.as_str()).collect::<Vec<_>>().join("\n")
    }

    fn han_chars(text: &str) -> Vec<char> {
        text.chars().filter(|ch| ('\u{4e00}'..='\u{9fff}').contains(ch)).collect()
    }

    #[test]
    fn real_ocr_reads_chinese_text_in_a_screenshot() {
        // Vision 以识别语言列表里的第一个为主：英文排前面时，中文整行读不出来——读成乱码（`X#5127`）或者直接丢掉，
        // 中文截图就等于没法翻译。图里四行：两行纯中文、一行英文、一行中英混排。
        // 不断言 `API Key`：中文优先的识别偶尔会把 I 读成 l（`APl Key`），那是已知的小毛病，不该让测试跟着抖。
        if real_sidecar().is_none() {
            return;
        }
        let lines = recognized_lines("ocr-zh-en.png");
        let text = joined(&lines);
        for expected in ["新建任务", "设置与偏好", "Tasks", "Keychain"] {
            assert!(text.contains(expected), "识别结果里没有「{expected}」——中文截图要能读出来：\n{text}");
        }
        // 中英混排截图：在 auto 模式下结合上下文语义默认统一译成中文
        assert_eq!(translate_target(&merge_lines(&lines, 1.0)), Some("中文"), "中英混排截图默认要译成中文：\n{text}");
        // 逐词框：译文字号靠它反推，中文行现在也会走这条路。每个词都要有正的宽度、出现在它那一行里，加起来是整行的一部分
        let mut multi_word_lines = 0;
        for line in &lines {
            assert!(!line.words.is_empty(), "「{}」这一行没有逐词框", line.text);
            for word in &line.words {
                assert!(word.w.is_finite() && word.w > 0.0, "「{}」里的词「{}」宽度不对：{}", line.text, word.t, word.w);
                assert!(line.text.contains(&word.t), "词「{}」不在它那一行「{}」里", word.t, line.text);
            }
            // 词框是这一行框的一部分：加起来不会只占一小半（图标那一个词也算在里面），也不会比整行宽出一大截——
            // 每个词的框自带一点边距，词多了会累积，所以上界按词数放宽
            let total: f64 = line.words.iter().map(|word| word.w).sum();
            assert!(
                total <= line.w * 1.15 + 3.0 * line.words.len() as f64 && total >= line.w * 0.5,
                "「{}」的词框宽度加起来是 {total}，整行是 {}，对不上",
                line.text,
                line.w
            );
            if line.words.len() > 1 {
                multi_word_lines += 1;
            }
        }
        assert!(multi_word_lines >= 1, "没有一行被切成多个词：\n{text}");
    }

    #[test]
    fn real_ocr_reads_short_chinese_selections() {
        // 选一两行是最常见的用法：带图标的菜单项（`B 首页`，每行置信度只有 0.3）、中英混排的一行（`Search 搜索`，
        // 英文优先把汉字丢了、剩下的英文两遍一样）——量凑不够，要靠系统的中文分词认出「真词」（ocr.swift 的 `pickRecognition`）
        if real_sidecar().is_none() {
            return;
        }
        let icon_label = joined(&recognized_lines("ocr-zh-icon-label.png"));
        assert!(icon_label.contains("首页"), "带图标的单行菜单项要读得出来：\n{icon_label}");
        let lines = recognized_lines("ocr-zh-icon-label.png");
        assert_eq!(translate_target(&merge_lines(&lines, 1.0)), Some("英文"), "中文菜单项要译成英文：\n{icon_label}");
        // 中英混排的一行，方向由汉字和字母的多少定（`Search 搜索`：2 个汉字、6 个字母，会判成译成中文），这里只看汉字读没读出来
        let mixed = joined(&recognized_lines("ocr-zh-mixed-line.png"));
        assert!(mixed.contains("搜索"), "中英混排的一行，汉字要读得出来：\n{mixed}");
    }

    #[test]
    fn real_ocr_keeps_short_chinese_selections_made_of_katakana_lookalikes_as_chinese() {
        // 有十几个汉字长得和片假名一模一样（`力` `カ`、`才` `オ`、`八` `ハ`、`一` `ー`）：第三遍（自动识别语言）会把只有两三个字的中文选区
        // 读成置信度 1.0 的 `オー`、`カー`——翻译方向从「中→英」变成「日→中」，读到的东西也不对。
        // 这三张是评审时抓到的：`才一`（2 倍）、`@力一`（提及一个叫「力一」的人，2 倍）、`力一 八一`（1 倍）。
        if real_sidecar().is_none() {
            return;
        }
        for (fixture, expected, scale) in [("ocr-zh-lookalike-1.png", "才一", 2.0), ("ocr-zh-lookalike-2.png", "力一", 2.0), ("ocr-zh-lookalike-3.png", "八一", 1.0)] {
            let lines = recognized_lines(fixture);
            let text = joined(&lines);
            assert!(text.contains(expected), "{fixture}：要读成汉字「{expected}」：\n{text}");
            let kana = count_chars(&text, &['\u{3041}'..='\u{3096}', '\u{30a1}'..='\u{30fa}']);
            assert_eq!(kana, 0, "{fixture}：读成了假名：\n{text}");
            assert_eq!(target_of(&lines, scale), Some("en"), "{fixture}：中文选区要译成英文：\n{text}");
        }
    }

    #[test]
    fn real_ocr_reads_a_chinese_menu_decorated_with_emoji() {
        // 每行都夹着表情符号的中文菜单：Vision 给每一行的置信度都是 0.3（表情把识别拖低了），
        // 单看置信度会把它当成图标读歪的杂音。要靠「弱证据行多、汉字多」才认得出来（ocr.swift 的 `pickRecognition`）
        if real_sidecar().is_none() {
            return;
        }
        let lines = recognized_lines("ocr-zh-emoji.png");
        let text = joined(&lines);
        let found = ["帮助", "设置与偏好", "集成", "共享", "发现", "团队", "视频", "照片", "提醒", "联系人", "下载"]
            .iter()
            .filter(|word| text.contains(**word))
            .count();
        assert!(found >= 4, "只读出了 {found} 个菜单项，中文菜单要读得出来：\n{text}");
        assert_eq!(translate_target(&merge_lines(&lines, 1.0)), Some("英文"), "中文菜单要译成英文：\n{text}");
    }

    /// 把识别出的行合成块，再看译成什么语言（默认方向：中文以外的页面译成中文）。
    fn target_of(lines: &[OcrLine], scale: f64) -> Option<&'static str> {
        capture_target(&merge_lines(lines, scale), lang::AUTO).map(|lang| lang.code)
    }

    fn count_chars(text: &str, ranges: &[std::ops::RangeInclusive<char>]) -> usize {
        text.chars().filter(|ch| ranges.iter().any(|range| range.contains(ch))).count()
    }

    #[test]
    fn real_ocr_reads_a_japanese_screenshot() {
        // 日文假名在中文优先、英文优先那两遍里读成乱码或者直接丢掉（旧程序读出 7 行：`通知 許可`、`保存`……），
        // 补的第三遍（自动识别语言）才读得出来。2 倍图，一页设置：侧栏 + 标题 + 三行「标题 + 说明」+ 两个按钮。
        if real_sidecar().is_none() {
            return;
        }
        let lines = recognized_lines("ocr-ja-settings.png");
        let text = joined(&lines);
        for expected in ["通知の設定", "プライバシー", "キーボード", "サウンド", "キャンセル", "お知らせします"] {
            assert!(text.contains(expected), "识别结果里没有「{expected}」：\n{text}");
        }
        let kana = count_chars(&text, &['\u{3041}'..='\u{3096}', '\u{30a1}'..='\u{30fa}']);
        assert!(kana >= 40, "假名只读出 {kana} 个：\n{text}");
        assert_eq!(target_of(&lines, 2.0), Some("zh"), "日文页要译成中文：\n{text}");
    }

    #[test]
    fn real_ocr_lines_of_a_wrapped_japanese_paragraph_are_merged_conservatively_and_never_across_paragraphs() {
        // 日文折行：中文折行判据（`zh_wrap`）对日文照样起作用——汉字 + 假名按「中文为主」算，`。` 算正文标点；
        // 但日文的逗号 `、` 和中文的顿号一样不算，所以句中没有 `。` 的头一对常常合不上。要点是「宁可漏合、不可错合」：
        // 标题、脚注自己一块，段落之间不会被并成一块。（日文页上量过：68 页 716 对折行合并了 51%，0 次误合并，见 CHANGELOG。）
        if real_sidecar().is_none() {
            return;
        }
        let lines = recognized_lines("ocr-ja-paragraph.png");
        let text = joined(&lines);
        assert!(lines.len() >= 7, "日文段落要读成一行行的：\n{text}");
        let blocks = merge_lines(&lines, 2.0);
        assert!(blocks.len() < lines.len(), "至少有一对折行被合并了：{} 行 {} 块\n{text}", lines.len(), blocks.len());
        let first = |needle: &str| blocks.iter().position(|block| block.text.contains(needle)).unwrap_or_else(|| panic!("没有包含「{needle}」的块：\n{text}"));
        let (title, paragraph_one, paragraph_two, footnote) = (first("通知センターについて"), first("新しいメッセージ"), first("アプリごとに"), first("次回の起動時"));
        let mut distinct = vec![title, paragraph_one, paragraph_two, footnote];
        distinct.sort_unstable();
        distinct.dedup();
        assert_eq!(distinct.len(), 4, "标题、两段正文、脚注要分在四个不同的块里：\n{text}");
        for block in &blocks {
            assert!(!(block.text.contains("通知センターについて") && block.text.contains("新しいメッセージ")), "标题并进了正文：{}", block.text);
            assert!(!(block.text.contains("ことができま") && block.text.contains("アプリごとに")), "两段正文并成了一块：{}", block.text);
            assert!(!(block.text.contains("ご覧ください") && block.text.contains("次回の起動時")), "正文和脚注并成了一块：{}", block.text);
            assert!(!has_space_between_han(&block.text), "汉字之间不该夹空格：{}", block.text);
        }
    }

    #[test]
    fn real_ocr_reads_a_short_japanese_selection() {
        // 选区只有一行两个按钮：旧程序只读出 `保存`（中文优先那遍读出了汉字），假名的 `キャンセル` 两遍都没读出来
        if real_sidecar().is_none() {
            return;
        }
        let text = joined(&recognized_lines("ocr-ja-short.png"));
        assert!(text.contains("キャンセル") && text.contains("保存"), "两个按钮都要读出来：\n{text}");
    }

    #[test]
    fn real_ocr_reads_korean_text_in_a_screenshot() {
        if real_sidecar().is_none() {
            return;
        }
        let lines = recognized_lines("ocr-ko-chat.png");
        let text = joined(&lines);
        for expected in ["안녕하세요", "회의는", "시작합니다", "감사합니다", "메시지를 입력하세요"] {
            assert!(text.contains(expected), "识别结果里没有「{expected}」：\n{text}");
        }
        assert_eq!(target_of(&lines, 2.0), Some("zh"), "韩文页要译成中文：\n{text}");
    }

    #[test]
    fn real_ocr_reads_arabic_text_and_marks_the_blocks_right_to_left() {
        // 阿拉伯文：读出来的字符串是逻辑顺序（从右往左读的顺序），块要带上 rtl，覆盖层据此顶着右边起笔
        if real_sidecar().is_none() {
            return;
        }
        let lines = recognized_lines("ocr-ar-settings.png");
        let text = joined(&lines);
        for expected in ["الإشعارات", "الخصوصية", "لوحة المفاتيح", "إعدادات الإشعارات", "السماح بالإشعارات"] {
            assert!(text.contains(expected), "识别结果里没有「{expected}」：\n{text}");
        }
        let blocks = merge_lines(&lines, 2.0);
        let right_to_left = blocks.iter().filter(|block| block.rtl).count();
        assert!(right_to_left >= 8, "只有 {right_to_left} 块被标成从右往左（共 {} 块）：\n{text}", blocks.len());
        // 整页的笔画都顶着窗口右边的一列：左边的空白（译文往那边延伸）要量得出来、而且不小
        let with_room = blocks.iter().filter(|block| block.rtl && block.room_left.is_some_and(|room| room > 20.0)).count();
        assert!(with_room >= 6, "左边的空白没量出来（{with_room} 块）");
        assert_eq!(target_of(&lines, 2.0), Some("zh"), "阿拉伯文页要译成中文：\n{text}");
    }

    #[test]
    fn real_ocr_reads_thai_text_even_when_the_text_detector_finds_nothing() {
        // 泰文：前两遍一行都读不到（检测器也没找到文字区域），这时直接补第三遍
        if real_sidecar().is_none() {
            return;
        }
        let lines = recognized_lines("ocr-th-menu.png");
        let text = joined(&lines);
        for expected in ["หน้าหลัก", "การตั้งค่า", "การแจ้งเตือน", "ความเป็นส่วนตัว", "ช่วยเหลือ"] {
            assert!(text.contains(expected), "识别结果里没有「{expected}」：\n{text}");
        }
        assert_eq!(target_of(&lines, 2.0), Some("zh"), "泰文页要译成中文：\n{text}");
    }

    #[test]
    fn real_ocr_reads_cyrillic_and_accented_latin_pages_the_same_with_or_without_the_third_pass() {
        // 俄文、法文（重音字母）英文优先那遍就读得很好，用不着第三遍；这两张守住「别因为加了新逻辑反而读坏」：
        // 关键字读得出来，并且补不补第三遍输出逐项一样、不采信第三遍
        if real_sidecar().is_none() {
            return;
        }
        let russian = recognized_lines("ocr-ru-article.png");
        let text = joined(&russian);
        for expected in ["Настройки уведомлений", "Новые сообщения будут отображаться", "выбрать другой способ", "Не беспокоить"] {
            assert!(text.contains(expected), "识别结果里没有「{expected}」：\n{text}");
        }
        assert_eq!(target_of(&russian, 1.0), Some("zh"));
        let french = recognized_lines("ocr-fr-form.png");
        let text = joined(&french);
        for expected in ["Paramètres du compte", "Adresse e-mail", "Déconnexion"] {
            assert!(text.contains(expected), "重音字母要原样读出来，识别结果里没有「{expected}」：\n{text}");
        }
        assert_eq!(target_of(&french, 1.0), Some("zh"));
        for fixture in ["ocr-ru-article.png", "ocr-fr-form.png"] {
            let (default, trace) = sidecar_run(fixture, &[("SENSE_OCR_TRACE", "1")]);
            assert!(!third_pass_used(&trace), "{fixture}：不该采信第三遍：{trace}");
            assert_eq!(default, two_pass_run(fixture), "{fixture}：补第三遍改了输出");
        }
    }

    #[test]
    fn real_ocr_chinese_and_english_screenshots_come_out_exactly_as_with_two_passes() {
        // 硬承诺：补第三遍只许改变日文、韩文、阿拉伯文、泰文的截图。中文、英文截图不论第三遍补没补、读出了什么，
        // 输出都和只做前两遍时逐项一样——比解析后的整个 JSON（文字、位置、置信度、逐词框、底色、空白），不是比关键字。
        // 上一轮在 4031 张图上这样比过；这十五张是留在仓库里的代表，含很短的中文选区（`才一` 曾被读成 `オー`）和图标 / 星级的英文图
        // （补第三遍时里面会冒出汉字）。关键字级别的断言守不住这条：第三遍采信了也能读出关键字。
        if real_sidecar().is_none() {
            return;
        }
        let fixtures = [
            "ocr-zh-en.png", "ocr-zh-icon-label.png", "ocr-zh-mixed-line.png", "ocr-zh-emoji.png", "ocr-zh-paragraph.png", "ocr-zh-sidebar.png",
            "ocr-zh-lookalike-1.png", "ocr-zh-lookalike-2.png", "ocr-zh-lookalike-3.png", "ocr-zh-lookalike-4.png", "ocr-en-lookalike-nu.png",
            "ocr-en-icons.png", "ocr-en-stepper.png", "ocr-en-icons-boxed.png", "ocr-en-stars-one-line.png", "ocr-en-stars-svg.png", "ocr-en-stars.png",
        ];
        for fixture in fixtures {
            let (default, trace) = sidecar_run(fixture, &[("SENSE_OCR_TRACE", "1")]);
            assert!(!third_pass_used(&trace), "{fixture}：中文、英文截图不该采信第三遍：{trace}");
            assert_eq!(default, two_pass_run(fixture), "{fixture}：补第三遍改了中文 / 英文截图的输出（trace：{trace}）");
        }
    }

    #[test]
    fn real_ocr_third_pass_is_what_reads_japanese_korean_arabic_and_thai() {
        // 反过来：这几张日 / 韩 / 阿拉伯 / 泰文的图，补第三遍并且采信了，输出和只做前两遍时不一样
        if real_sidecar().is_none() {
            return;
        }
        for fixture in ["ocr-ja-settings.png", "ocr-ja-short.png", "ocr-ja-paragraph.png", "ocr-ko-chat.png", "ocr-ar-settings.png", "ocr-th-menu.png"] {
            let (default, trace) = sidecar_run(fixture, &[("SENSE_OCR_TRACE", "1")]);
            assert!(third_pass_used(&trace), "{fixture}：该采信第三遍：{trace}");
            assert_ne!(default, two_pass_run(fixture), "{fixture}：采信了第三遍，输出却和前两遍一样");
        }
    }

    #[test]
    fn real_ocr_third_pass_gives_up_at_its_deadline_and_keeps_the_first_two_passes() {
        // 补第三遍不能把已经读出来的结果搭进去：到期限还没出结果就放弃，保住前两遍的结果（不然 Rust 这边 60 秒一到整个杀掉）。
        // 期限改成 1 毫秒（仅供测试的开关），第三遍一定赶不上：输出和只做前两遍时逐项一样，trace 里 timedOut=true
        if real_sidecar().is_none() {
            return;
        }
        let fixture = "ocr-ja-settings.png";
        let (late, trace) = sidecar_run(fixture, &[("SENSE_OCR_TRACE", "1"), ("SENSE_OCR_THIRD_PASS_BUDGET_MS", "1")]);
        assert!(trace.contains("triedAutomatic=true") && trace.contains("timedOut=true") && !third_pass_used(&trace), "要走超时放弃那条路：{trace}");
        assert_eq!(late, two_pass_run(fixture), "超时放弃之后输出应与只做前两遍时一样");
    }

    /// 两个汉字之间夹着空格（行与行接起来时不该有）。
    fn has_space_between_han(text: &str) -> bool {
        let chars: Vec<char> = text.chars().collect();
        chars.windows(3).any(|w| w[1] == ' ' && ('\u{4e00}'..='\u{9fff}').contains(&w[0]) && ('\u{4e00}'..='\u{9fff}').contains(&w[2]))
    }

    /// 夹具里读出来的某一行：按一小段关键字找（4–6 个字）。读歪的字只要落在关键字之外就不影响；落在关键字里，这一行就找不到，用例会红。
    fn ocr_line<'a>(lines: &'a [OcrLine], anchor: &str) -> &'a OcrLine {
        lines.iter().find(|line| line.text.contains(anchor)).unwrap_or_else(|| panic!("没有读出含「{anchor}」的一行：\n{}", joined(lines)))
    }

    #[test]
    fn real_ocr_lines_of_a_wrapped_chinese_paragraph_are_merged_into_one_block_per_paragraph() {
        // 一页文章：标题、三段正文（一段两行、一段三行、一段首行缩进两字）、脚注。没有合并之前，一句话会在词中间被切成两条各译一遍
        //（`…可以翻译` / `你在屏幕上选中的任何内容。`）；现在每段合成一块，标题和脚注自己一块，汉字之间没有空格。
        // 断言只认短锚点（每段开头一个、末尾一个，同一块里都有 = 整段合上了）和块的结构，不比整行文字：Vision 偶尔读歪一两个字不该让它变红
        if real_sidecar().is_none() {
            return;
        }
        let lines = recognized_lines("ocr-zh-paragraph.png");
        let text = joined(&lines);
        let blocks = merge_lines(&lines, 1.0);
        assert!(lines.len() >= 9, "这一页至少读出 9 行（标题、三段共 8 行、脚注），只有 {} 行：\n{text}", lines.len());
        let summary = || blocks.iter().map(|b| (b.lines, b.text.as_str())).collect::<Vec<_>>();
        let block_with = |needle: &str| blocks.iter().find(|block| block.text.contains(needle)).unwrap_or_else(|| panic!("没有哪一块里有「{needle}」：{:?}", summary()));

        // 前提：这一页真的有「会折行」的几何——每段的第一行读成一条、末行读成另一条
        for (first, last) in [("可以翻译", "任何内容"), ("保护你的", "钥匙串"), ("按下快捷", "复制粘")] {
            let (a, b) = (ocr_line(&lines, first), ocr_line(&lines, last));
            assert!(a.y < b.y, "「{first}」与「{last}」要在不同的两行里：\n{text}");
        }
        // 每段：开头的锚点和末尾的锚点落在同一块里，行数不少于它折成的行数
        for (first, last, at_least) in [("可以翻译", "任何内容", 2), ("保护你的", "钥匙串", 3), ("按下快捷", "复制粘", 3)] {
            let block = block_with(first);
            assert!(block.text.contains(last) && block.lines >= at_least, "「{first}」到「{last}」应当合成一块、至少 {at_least} 行：{:?}", summary());
        }
        // 三段各是一块，标题和脚注各自一块；块与块之间不串
        assert_eq!(blocks.iter().filter(|block| block.lines > 1).count(), 3, "只有三段正文是多行块：{:?}", summary());
        assert_eq!(block_with("截屏翻").lines, 1, "标题自己一块");
        assert_eq!(block_with("首次使用").lines, 1, "脚注自己一块");
        for block in &blocks {
            assert!(!has_space_between_han(&block.text), "汉字之间不该有空格：{:?}", block.text);
        }
        // 合并后的块是各行的并集，单行行高仍是一行的高度（译文字号靠它）；方向仍是中文 → 英文
        let intro = block_with("可以翻译");
        assert!(intro.h > intro.line_h * 1.8 && intro.line_h < 30.0, "框高 {}、行高 {}", intro.h, intro.line_h);
        assert_eq!(translate_target(&blocks), Some("英文"));
    }

    #[test]
    fn real_ocr_lines_of_a_chinese_sidebar_settings_page_and_list_stay_one_block_per_line() {
        // 一页界面：侧栏菜单、设置页的「标题 + 描述」、一列带逗号的功能列表——每行都是独立的一条。
        // 其中侧栏下半是四行宽度几乎一样、紧挨着、左对齐的标签（几何上最像折行），没有逗号句号；
        // 功能列表里有逗号，但最宽的一行（第四条）把列的最右缘撑开，前面几条都不算写满。一行都不许并进别的行
        if real_sidecar().is_none() {
            return;
        }
        let lines = recognized_lines("ocr-zh-sidebar.png");
        let text = joined(&lines);
        assert!(lines.len() >= 15, "这一页有 19 行，只读出 {} 行：\n{text}", lines.len());

        // 前提一：四行紧凑的等宽标签各是独立的一条 OCR 行，右缘相差不到半个行高、间隙不到 0.55 个行高、左缘对齐——
        // 也就是说，除了没有逗号句号，它们在几何上和折行一模一样；Vision 要是把它们读成一行，这条用例就什么也没守住
        let tight = ["屏幕录制", "已授权的", "已保存的", "帮助中心入口"];
        let rows: Vec<&OcrLine> = tight.iter().map(|anchor| ocr_line(&lines, anchor)).collect();
        for pair in rows.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let h = a.h.max(b.h);
            assert!(b.y > a.y, "四行标签要按这个顺序各占一行：\n{text}");
            assert!(((a.x + a.w) - (b.x + b.w)).abs() <= 0.5 * h, "「{}」与「{}」的右缘要几乎齐（这是这条用例的前提）", a.text, b.text);
            assert!((b.y - (a.y + a.h)) <= 0.55 * h && (b.x - a.x).abs() <= 0.6 * h, "「{}」与「{}」要紧挨着、左对齐", a.text, b.text);
        }
        // 前提二：功能列表里有一行比其它宽出一大截（把列的最右缘撑开），并且每条都带逗号或本身很短
        let widest = ocr_line(&lines, "一目了然");
        let first = ocr_line(&lines, "中英互译");
        assert!(widest.w - first.w > 0.5 * widest.h.max(first.h), "功能列表的最后一条要明显比第一条宽：\n{text}");
        assert!(text.contains('，'), "功能列表里的逗号要读出来：\n{text}");

        let blocks = merge_lines(&lines, 1.0);
        assert_eq!(blocks.len(), lines.len(), "一行一块：\n{:?}", blocks.iter().map(|b| (b.lines, b.text.as_str())).collect::<Vec<_>>());
        assert!(blocks.iter().all(|block| block.lines == 1));
        assert_eq!(translate_target(&blocks), Some("英文"));
    }

    /// 英文截图里的图标、星级会被中文优先的那一遍读成汉字（见 ocr.swift 的 `pickRecognition`）：
    /// 不含中文的图必须用英文优先的那一遍，否则英文截图里会冒出汉字，翻译方向还可能被带偏。
    fn assert_english_screenshot_stays_english(fixture: &str, expected: &[&str]) {
        let lines = recognized_lines(fixture);
        let text = joined(&lines);
        let han = han_chars(&text);
        assert!(han.is_empty(), "英文截图 {fixture} 里冒出了汉字 {han:?}——多半是误用了中文优先的那一遍：\n{text}");
        for expected in expected {
            assert!(text.contains(expected), "{fixture} 的识别结果里没有「{expected}」：\n{text}");
        }
        assert_eq!(translate_target(&merge_lines(&lines, 1.0)), Some("中文"), "英文截图要译成中文：\n{text}");
    }

    #[test]
    fn real_ocr_does_not_invent_chinese_from_icons_in_an_english_screenshot() {
        // 中文优先时 Vision 会把菜单图标读成「三」、复选框读成「口」、日历图标读成「曲」、文档图标读成「目」
        if real_sidecar().is_none() {
            return;
        }
        assert_english_screenshot_stays_english(
            "ocr-en-icons.png",
            &["Menu", "Remember me", "Calendar", "Documents", "Release notes", "Favorites"],
        );
        // 数量步进器 `[−] 2 [+]`：中文优先把 `+ 2 −` 读成 `+乙一`（置信度 0.3），英文优先读成 `+ Z -`——对不上，但只有一行 0.3、
        // 不是整行方框字、也没有真词。要靠「置信度 0.3 是弱证据」才挡得住；调用处要是把置信度传丢了（当成 1.0），这行就成了强证据
        let stepper = joined(&recognized_lines("ocr-en-stepper.png"));
        assert!(han_chars(&stepper).is_empty() && stepper.contains("Quantity"), "数量步进器那一行不该冒汉字：\n{stepper}");
        // 只有成排的方框图标、一个字也没有：中文优先把它们读成「回回回」「回回回口回回」，每行置信度只有 0.3。
        // 英文优先在那里读出的是乱码字母，「解释得了」解释不了；要靠「置信度 0.3 的行要 ≥ 6 行、≥ 20 个汉字才算数」挡住
        let boxed = joined(&recognized_lines("ocr-en-icons-boxed.png"));
        let han = han_chars(&boxed);
        assert!(han.is_empty(), "纯图标的图里冒出了汉字 {han:?}——弱证据（置信度 0.3）不该被采信：\n{boxed}");
    }

    #[test]
    fn real_ocr_does_not_invent_chinese_from_star_ratings_in_an_english_screenshot() {
        // 星级、成排的图标会被中文优先读成连着的好几个汉字（`大實女實*`、`實責責次次`），光数「连续的汉字」分不开；
        // 要靠英文优先那一遍：它在同一位置读出符号，旁边的英文字母和中文优先那一遍一样
        if real_sidecar().is_none() {
            return;
        }
        assert_english_screenshot_stays_english(
            "ocr-en-stars.png",
            &["Excellent quality", "Good value", "battery life", "Reviewed in"],
        );
        // 选区只有一行星级 + 两个英文词时更要紧：中文优先读成 5 个汉字、字母只有 6 个，汉字 ×2 ≥ 字母，方向会被判成「英文」
        assert_english_screenshot_stays_english("ocr-en-stars-one-line.png", &["Not bad"]);
        // SVG 描边星：中文优先那一遍里有置信度 0.5 的星级行（`真真責众众 Okay, but …`）。没有「英文优先解释得了」这一层，
        // 一行 0.5 就够让整张图改用中文优先。上面两张的星级行都只有 0.3，被「弱证据要 6 行」挡住了，守不住这一层
        assert_english_screenshot_stays_english("ocr-en-stars-svg.png", &["Excellent quality", "Good value", "battery life"]);
    }

    #[test]
    fn enlarged_overlay_is_pulled_back_on_screen() {
        let screen = (0.0, 0.0, 1920.0, 1080.0);
        assert_eq!(shift_into(100.0, 100.0, 300.0, 84.0, screen), (0.0, 0.0), "放得下就不挪");
        assert_eq!(shift_into(1800.0, 1050.0, 300.0, 84.0, screen), (180.0, 54.0), "右下角往回挪");
        assert_eq!(shift_into(10.0, 10.0, 3000.0, 84.0, screen), (10.0, 0.0), "最多挪到贴住左边");
        assert_eq!(shift_into(-50.0, 20.0, 300.0, 84.0, screen), (-50.0, 0.0), "伸出左边要往右挪");
        assert_eq!(shift_into(100.0, -30.0, 300.0, 84.0, screen), (0.0, -30.0), "伸出上边要往下挪");
    }

    #[test]
    fn try_cancel_generation_only_closes_matching_generation_not_newer_captures() {
        let current = AtomicU64::new(5);
        // 上一代延迟触发的失焦回调：拒绝关窗，也不推进当前代数
        assert!(!try_cancel_generation(&current, Some(4)));
        assert_eq!(current.load(Ordering::SeqCst), 5);
        // 当前代主动取消 / 失焦：推进代数并允许关窗，之后同一个 5 再调也不能二次推进
        assert!(try_cancel_generation(&current, Some(5)));
        assert_eq!(current.load(Ordering::SeqCst), 6);
        assert!(!try_cancel_generation(&current, Some(5)));
        assert_eq!(current.load(Ordering::SeqCst), 6);
        // 无条件关闭（None）：总是推进代数并返回 true
        assert!(try_cancel_generation(&current, None));
        assert_eq!(current.load(Ordering::SeqCst), 7);
    }

    #[test]
    fn apply_previews_updates_ready_blocks_and_leaves_remaining_blocks_untranslated() {
        let mut blocks = vec![plain_block("First"), plain_block("Second"), plain_block("Third")];
        apply_previews(&mut blocks, &[Some("  第一块 ".into()), None, Some("   ".into())]);
        assert_eq!(blocks[0].text, "第一块");
        assert!(blocks[0].translated && !blocks[0].unchanged);
        assert_eq!(blocks[1].text, "Second");
        assert!(!blocks[1].translated && !blocks[1].unchanged);
        assert_eq!(blocks[2].text, "Third");
        assert!(!blocks[2].translated);
    }

    #[test]
    fn two_stage_capture_protocol_parses_cancelled_selected_and_ocr_events() {
        // 1. 用户按 Esc 取消
        let mut cancel_cmd = Command::new("/bin/sh");
        cancel_cmd.args(["-c", r#"printf '{"event":"cancelled"}\n'"#]);
        let cancelled = run_capture_select_with(cancel_cmd, Duration::from_secs(5)).expect("正常退出");
        assert!(cancelled.is_none());

        // 2. 选框完成立即吐 selected，随后吐 ocr
        let mut ok_cmd = Command::new("/bin/sh");
        ok_cmd.args([
            "-c",
            r#"printf '{"event":"selected","x":12,"y":34,"w":200,"h":90,"scale":2,"bounds":[0,0,1440,900]}\n'; sleep 0.05; printf '{"event":"ocr","lines":[{"text":"Hello","x":10,"y":12,"w":60,"h":16}]}\n'"#,
        ]);
        let (placement, screen, pending) =
            run_capture_select_with(ok_cmd, Duration::from_secs(5)).expect("第一阶段").expect("有选区");
        assert_eq!((placement.x, placement.y, placement.w, placement.h), (12.0, 34.0, 200.0, 90.0));
        assert_eq!((screen.scale, screen.bounds), (2.0, Some((0.0, 0.0, 1440.0, 900.0))));
        let lines = pending.wait_ocr(Duration::from_secs(5), || false).expect("第二阶段");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Hello");

        // 3. 选区阶段卡死会被超时杀掉
        let mut hung_cmd = Command::new("/bin/sleep");
        hung_cmd.arg("30");
        let started = std::time::Instant::now();
        let err = match run_capture_select_with(hung_cmd, Duration::from_millis(200)) {
            Err(err) => err,
            Ok(_) => panic!("卡住必须报错"),
        };
        assert!(err.contains("没有结果"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5));

        // 4. 第二阶段等待 OCR 时若被代数取消，立即杀掉子进程不干等 60 秒
        let mut slow_ocr_cmd = Command::new("/bin/sh");
        slow_ocr_cmd.args([
            "-c",
            r#"printf '{"event":"selected","x":0,"y":0,"w":100,"h":50,"scale":1,"bounds":[0,0,1000,800]}\n'; exec /bin/sleep 30"#,
        ]);
        let (_, _, pending) = run_capture_select_with(slow_ocr_cmd, Duration::from_secs(5)).expect("selected").expect("有选区");
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel_flag = Arc::clone(&cancelled);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(120));
            cancel_flag.store(true, Ordering::SeqCst);
        });
        let cancel_started = std::time::Instant::now();
        let err = pending
            .wait_ocr(Duration::from_secs(30), || cancelled.load(Ordering::SeqCst))
            .expect_err("取消后必须立刻中止");
        assert_eq!(err, "已取消");
        assert!(cancel_started.elapsed() < Duration::from_secs(2), "取消后不应继续阻塞");

        // 5. 第二阶段崩溃返回 stderr
        let mut crash_cmd = Command::new("/bin/sh");
        crash_cmd.args([
            "-c",
            r#"printf '{"event":"selected","x":0,"y":0,"w":100,"h":50,"scale":1,"bounds":[0,0,1000,800]}\n'; echo 'Vision boom' >&2; exit 3"#,
        ]);
        let (_, _, pending) = run_capture_select_with(crash_cmd, Duration::from_secs(5)).expect("selected").expect("有选区");
        let err = pending.wait_ocr(Duration::from_secs(5), || false).expect_err("OCR 崩溃必须报错");
        assert!(err.contains("Vision boom"), "{err}");
    }

    #[test]
    fn real_ocr_capture_mode_crops_selected_region_and_supports_cancel_hook() {
        let Some(binary) = real_sidecar() else {
            return;
        };
        let png = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ocr-zh-paragraph.png");
        assert!(png.exists(), "缺测试图片 {}", png.display());

        // 取消钩子
        let mut cancel_cmd = Command::new(&binary);
        cancel_cmd.arg("--capture");
        cancel_cmd.env("SENSE_OCR_TEST_CAPTURE_PNG", &png);
        cancel_cmd.env("SENSE_OCR_TEST_CAPTURE_CANCEL", "1");
        assert!(run_capture_select_with(cancel_cmd, Duration::from_secs(10)).expect("取消钩子").is_none());

        // 裁剪测试：框出左上 75% 区域，核对坐标与缩放，并确认真实 Vision 只在裁剪区域里读到文字
        let (pw, ph) = png_size(&png).expect("尺寸");
        let logical_w = f64::from(pw) / 2.0;
        let logical_h = f64::from(ph) / 2.0;
        let crop_w = (logical_w * 0.75).max(40.0).min(logical_w);
        let crop_h = (logical_h * 0.75).max(40.0).min(logical_h);
        let mut cmd = Command::new(&binary);
        cmd.arg("--capture");
        cmd.env("SENSE_OCR_TEST_CAPTURE_PNG", &png);
        cmd.env("SENSE_OCR_TEST_CAPTURE_SCALE", "2");
        cmd.env("SENSE_OCR_TEST_CAPTURE_RECT", format!("0,0,{crop_w:.1},{crop_h:.1}"));
        let (placement, screen, pending) = run_capture_select_with(cmd, Duration::from_secs(10))
            .expect("selected")
            .expect("有选区");
        assert_eq!(screen.scale, 2.0);
        assert!((placement.w - crop_w).abs() <= 1.5 && (placement.h - crop_h).abs() <= 1.5);
        let lines = pending.wait_ocr(OCR_TIMEOUT, || false).expect("Vision OCR");
        assert!(!lines.is_empty(), "裁剪框内应当读出文字");

        // 窗口预选单击确认测试：Dock 全屏容器 (layer=20) 被过滤，命中上层软件窗口并转为选定区域输出 OCR
        let win_w = (logical_w * 0.8).max(40.0).min(logical_w);
        let win_h = (logical_h * 0.8).max(40.0).min(logical_h);
        let windows_json = format!(
            r#"[
              {{"kCGWindowNumber":1,"kCGWindowOwnerPID":11,"kCGWindowOwnerName":"Dock","kCGWindowLayer":20,"kCGWindowAlpha":1.0,"kCGWindowBounds":{{"X":0,"Y":0,"Width":{logical_w},"Height":{logical_h}}}}},
              {{"kCGWindowNumber":2,"kCGWindowOwnerPID":22,"kCGWindowOwnerName":"Safari","kCGWindowLayer":0,"kCGWindowAlpha":1.0,"kCGWindowBounds":{{"X":4,"Y":6,"Width":{win_w:.1},"Height":{win_h:.1}}}}}
            ]"#
        );
        let mut pre_cmd = Command::new(&binary);
        pre_cmd.arg("--capture");
        pre_cmd.env("SENSE_OCR_TEST_CAPTURE_PNG", &png);
        pre_cmd.env("SENSE_OCR_TEST_CAPTURE_SCALE", "2");
        pre_cmd.env("SENSE_OCR_TEST_WINDOWS_JSON", windows_json);
        pre_cmd.env("SENSE_OCR_TEST_CLICK_POINT", "24,24");
        let (pre_place, pre_screen, pre_pending) = run_capture_select_with(pre_cmd, Duration::from_secs(10))
            .expect("preselected window")
            .expect("单击命中预选窗口");
        assert_eq!(pre_screen.scale, 2.0);
        assert!((pre_place.x - 4.0).abs() <= 1.0 && (pre_place.y - 6.0).abs() <= 1.0);
        assert!((pre_place.w - win_w).abs() <= 1.5 && (pre_place.h - win_h).abs() <= 1.5);
        let pre_lines = pre_pending.wait_ocr(OCR_TIMEOUT, || false).expect("预选窗口 Vision OCR");
        assert!(!pre_lines.is_empty(), "预选窗口裁剪区域内应当读出文字");
    }

    #[test]
    fn busy_guard_releases_on_every_exit() {
        let busy = AtomicBool::new(false);
        assert!(!busy.swap(true, Ordering::SeqCst));
        {
            let _guard = BusyGuard(&busy);
            assert!(busy.load(Ordering::SeqCst), "选框开着");
        }
        assert!(!busy.load(Ordering::SeqCst), "离开作用域必须放掉，否则之后再也截不了屏");
    }

    #[test]
    fn busy_guard_releases_when_dropped_early() {
        // start_capture 选完框就提前 drop 守卫：之后的识别 / 翻译不能再挡快捷键
        let busy = AtomicBool::new(true);
        let guard = BusyGuard(&busy);
        drop(guard);
        assert!(!busy.load(Ordering::SeqCst));
    }

    #[test]
    fn a_newer_capture_supersedes_the_older_one() {
        let generation = AtomicU64::new(0);
        let first = generation.fetch_add(1, Ordering::SeqCst) + 1;
        assert!(is_current(&generation, first));
        let second = generation.fetch_add(1, Ordering::SeqCst) + 1;
        assert!(!is_current(&generation, first), "第二次开始后，第一次的结果必须作废");
        assert!(is_current(&generation, second));
    }

    #[test]
    fn a_hung_child_is_killed_at_the_timeout() {
        let mut command = Command::new("/bin/sleep");
        command.arg("30");
        let started = std::time::Instant::now();
        let err = run_with_timeout(command, Duration::from_millis(300)).expect_err("卡住的子进程必须被中止");
        assert!(err.contains("没有结果"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(5), "要在超时附近就返回，不能等满 30 秒");
    }

    #[test]
    fn failing_child_reports_its_stderr_like_the_ocr_stub_does() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "echo 'OCR 组件没有编译成功' >&2; exit 1"]);
        let (ok, _, stderr) = run_with_timeout(command, Duration::from_secs(5)).expect("正常退出");
        assert!(!ok);
        assert!(String::from_utf8_lossy(&stderr).contains("OCR 组件没有编译成功"));
    }

    #[test]
    fn large_output_does_not_deadlock_the_pipe() {
        // 输出远超管道缓冲（64KB）：不边跑边读的话，子进程写满管道就永远退不出来
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "head -c 400000 /dev/zero | tr '\\0' 'a'"]);
        let (ok, stdout, _) = run_with_timeout(command, Duration::from_secs(10)).expect("不能死锁");
        assert!(ok);
        assert_eq!(stdout.len(), 400_000);
    }

    #[test]
    fn rect_contains_is_half_open() {
        let screen = (0.0, 0.0, 1440.0, 900.0);
        assert!(rect_contains(screen, 0.0, 0.0));
        assert!(rect_contains(screen, 1439.9, 899.9));
        assert!(!rect_contains(screen, 1440.0, 100.0), "右边界属于隔壁那块屏");
        assert!(!rect_contains(screen, -1.0, 100.0));
    }

    #[test]
    fn temp_files_never_collide_within_one_process() {
        let first = temp_png("select");
        let second = temp_png("select");
        assert_ne!(first, second, "同一进程里连续两次也要不同名");
    }

    #[test]
    fn png_size_reads_ihdr_and_rejects_other_files() {
        let path = std::env::temp_dir().join(format!("sense-png-size-{}.png", std::process::id()));
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        bytes.extend_from_slice(&277u32.to_be_bytes());
        bytes.extend_from_slice(&104u32.to_be_bytes());
        std::fs::write(&path, &bytes).expect("写测试文件");
        assert_eq!(png_size(&path).expect("应能读出尺寸"), (277, 104));

        std::fs::write(&path, b"not a png at all, just text").expect("写测试文件");
        assert!(png_size(&path).is_err(), "非 PNG 必须报错");
        let _ = std::fs::remove_file(&path);
    }

    fn plain_block(text: &str) -> Block {
        Block { text: text.into(), ..Default::default() }
    }

    #[test]
    fn translations_are_applied_in_order_and_identical_ones_are_flagged_unchanged() {
        let mut blocks = vec![plain_block("New task"), plain_block("V5.9.3"), plain_block("git commit -m fix")];
        apply_translations(&mut blocks, vec![Ok("新建任务".into()), Ok("  V5.9.3 ".into()), Ok("git  commit -m fix".into())]);
        assert_eq!(blocks[0].text, "新建任务");
        assert!(blocks[0].translated && !blocks[0].unchanged);
        assert_eq!(blocks[1].text, "V5.9.3", "两头的空白去掉");
        assert!(blocks[1].translated && blocks[1].unchanged, "原样保留的版本号：不用重画");
        assert!(blocks[2].unchanged, "只差空白也算一样");
    }

    #[test]
    fn an_empty_translation_keeps_the_original_and_is_not_marked_translated() {
        let mut blocks = vec![plain_block("Library")];
        apply_translations(&mut blocks, vec![Ok("   ".into())]);
        assert_eq!(blocks[0].text, "Library");
        assert!(!blocks[0].translated, "没有译文就是没译，覆盖层要按「原文」画并带提示");
        assert!(!blocks[0].unchanged, "没译成不能当成「译文和原文一样」");
    }

    #[test]
    fn a_block_that_failed_keeps_its_original_while_its_neighbours_are_translated() {
        let mut blocks = vec![plain_block("Home"), plain_block("Docs"), plain_block("Blog")];
        apply_translations(&mut blocks, vec![Ok("首页".into()), Err(protocol::Why::Missing), Ok("博客".into())]);
        assert_eq!(blocks.iter().map(|block| block.text.as_str()).collect::<Vec<_>>(), ["首页", "Docs", "博客"]);
        assert_eq!(blocks.iter().map(|block| block.translated).collect::<Vec<_>>(), [true, false, true]);
        assert!(!blocks[1].unchanged, "没译成不能当成「译文和原文一样」：覆盖层会照原样盖住它");
    }

    fn outcome_of(translations: Vec<Result<String, protocol::Why>>) -> protocol::Outcome {
        protocol::Outcome { translations, requests: 1, retries: 0 }
    }

    #[test]
    fn a_partial_failure_tells_the_user_how_many_blocks_and_why() {
        assert_eq!(failure_notice(&outcome_of(vec![Ok("a".into()), Ok("b".into())])), None);
        let notice = failure_notice(&outcome_of(vec![Ok("a".into()), Err(protocol::Why::Missing), Err(protocol::Why::Missing)])).unwrap();
        assert!(notice.starts_with("有 2 块没能译出："), "{notice}");
        assert!(notice.contains("模型没有给出这几条的译文"), "{notice}");
        assert!(notice.contains("仍是原文"), "{notice}");
        // 原因是一句话时不重复句号
        let notice = failure_notice(&outcome_of(vec![Ok("a".into()), Err(protocol::Why::Request("请求太频繁了。".into()))])).unwrap();
        assert!(notice.contains("请求太频繁了。那几块") && !notice.contains("。。"), "{notice}");
    }

    #[test]
    fn the_translation_step_hands_the_overlay_its_failure_and_its_notice_in_the_right_slots() {
        // 全译成：什么都不加，位置提示（如果有）原样留着
        assert_eq!(settle(Ok(None), None), (None, None));
        assert_eq!(settle(Ok(None), Some("位置提示".into())), (None, Some("位置提示".into())));
        // 一部分没译成：那句话要交给覆盖层，排在位置提示前面
        assert_eq!(settle(Ok(Some("有 2 块没能译出。".into())), None), (None, Some("有 2 块没能译出。".into())));
        assert_eq!(
            settle(Ok(Some("有 2 块没能译出。".into())), Some("位置提示".into())),
            (None, Some("有 2 块没能译出。位置提示".into()))
        );
        // 整次失败：原因进失败槽，位置提示照旧
        assert_eq!(settle(Err("连不上".into()), Some("位置提示".into())), (Some("连不上".into()), Some("位置提示".into())));
    }

    #[test]
    fn local_providers_go_one_chunk_at_a_time_and_the_direction_follows_the_source_and_target() {
        use protocol::Direction::*;
        let (cloud_en, cloud_zh) = (delivery(ToEnglish, true), delivery(ToChinese, true));
        assert!(cloud_en.parallel && cloud_en.to_english == ToEnglish);
        assert!(cloud_zh.parallel && cloud_zh.to_english == ToChinese);
        let (local_en, local_zh) = (delivery(ToEnglish, false), delivery(ToChinese, false));
        assert!(!local_en.parallel && local_en.to_english == ToEnglish);
        assert!(!local_zh.parallel && local_zh.to_english == ToChinese);
    }

    #[test]
    fn the_alignment_check_is_only_on_for_the_two_directions_whose_length_ratio_was_measured() {
        use protocol::Direction::*;
        let direction = |text: &str, pref: &str| capture_plan(&one_block(text), pref).map(|(_, direction)| direction);
        let chinese = "这是一段中文，用来确认译成英文时的方向没有变。";
        let english = "This is a plain English sentence that has to be translated into Chinese by default.";
        // 默认方向：和以前一样开
        assert_eq!(direction(chinese, lang::AUTO), Some(ToEnglish));
        assert_eq!(direction(english, lang::AUTO), Some(ToChinese));
        // 中英以外的目标、或中英以外的原文：长度比没量过，不检
        assert_eq!(direction(chinese, "ja"), Some(Other));
        assert_eq!(direction(chinese, "zh-Hant"), Some(Other));
        assert_eq!(direction(english, "fr"), Some(Other));
        assert_eq!(direction("Où est la gare, s'il vous plaît? Je voudrais acheter un billet pour demain.", "en"), Some(Other));
        assert_eq!(direction("ありがとうございます、お願いします", lang::AUTO), Some(Other));
        assert_eq!(direction("Привет, как дела? Спасибо большое", lang::AUTO), Some(Other));
        assert_eq!(direction("12345 ——", lang::AUTO), None);
    }

    #[test]
    fn a_reply_cut_off_by_the_token_limit_is_marked_truncated() {
        assert!(reply_from("[".into(), Some("length")).truncated);
        assert!(!reply_from("[]".into(), Some("stop")).truncated);
        assert!(!reply_from("[]".into(), None).truncated);
        assert_eq!(reply_from("文本".into(), None).text, "文本");
    }

    #[test]
    fn only_a_screen_where_every_block_failed_is_a_total_failure() {
        use protocol::Why;
        assert!(!all_failed(&outcome_of(vec![])), "没有块就没东西可译");
        assert!(!all_failed(&outcome_of(vec![Ok("a".into()), Err(Why::Missing)])));
        assert!(all_failed(&outcome_of(vec![Err(Why::Missing), Err(Why::Empty)])));
    }

    #[test]
    fn the_prompt_is_the_wording_that_was_evaluated_byte_for_byte() {
        // 评测用的就是这两份原文；改措辞要连同 CHANGELOG 里的数据一起重新评测，再有意识地更新金标准文件
        assert_eq!(capture_system_prompt("英文"), include_str!("../tests/fixtures/capture-prompt.to-en.txt"));
        assert_eq!(capture_system_prompt("中文"), include_str!("../tests/fixtures/capture-prompt.to-zh.txt"));
    }

    /// tools/mock-provider.mjs 里 `MARKERS.capture` 的值：从那个文件里读，别在这里再写一遍字面量
    /// （写了，mockProvider.test.ts 里「标记出现在 capture.rs 里」的检查就会被这个单测自己满足而失效）。
    fn mock_capture_marker() -> String {
        let mock = include_str!("../../tools/mock-provider.mjs");
        let after = &mock[mock.find("capture: \"").expect("mock-provider.mjs 里有 MARKERS.capture") + "capture: \"".len()..];
        after[..after.find('"').unwrap()].to_string()
    }

    #[test]
    fn the_prompt_starts_with_the_marker_the_mock_provider_recognises() {
        let marker = mock_capture_marker();
        assert!(marker.chars().count() > 10, "标记读空了：{marker:?}");
        for target in ["英文", "中文"] {
            assert!(capture_system_prompt(target).starts_with(&marker), "{target}");
        }
    }

    #[test]
    fn the_prompt_asks_for_ids_and_does_not_pressure_the_model_to_hit_a_count_or_to_keep_everything() {
        let prompt = capture_system_prompt("中文");
        assert!(prompt.contains("\"i\":编号") && prompt.contains("编号照抄输入"));
        // 老协议下试过的「必须恰好 N 条」「不要删减信息」会诱导模型凑条数 / 并回邻条，见 CHANGELOG；别加回来。
        // 反过来「可以省略 / 概括」会让模型删正文（上一轮核对过现有措辞不删）：同样不要加
        for banned in ["恰好", "不要删减", "译全", "共 ", "N 条", "删减", "省略", "概括"] {
            assert!(!prompt.contains(banned), "提示词里不该有「{banned}」");
        }
        assert!(prompt.contains("翻译成中文") && capture_system_prompt("英文").contains("翻译成英文"));
        // 第 5 条：半句话也用自己的编号单独译（PDF 两栏页上量出来的，见 CHANGELOG）；它说的是每个编号各译各的，不是凑条数
        assert!(prompt.contains("5. 有的条目只是被折行或分栏拆开的半句话") && prompt.contains("不要并进相邻的条目"));
    }

    #[test]
    fn different_text_is_never_flagged_unchanged() {
        assert!(same_text("Scheduled", "  Scheduled\n"));
        assert!(!same_text("Scheduled", "scheduled"), "大小写不同算不同");
        assert!(!same_text("© Scheduled", "已计划"));
        assert!(!same_text("a b", "ab"), "空格不能被吃掉");
    }

    #[test]
    fn target_language_follows_source() {
        let english = vec![Block {
            text: "hello world".into(),
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            line_h: 10.0,
            translated: false,
            ..Default::default()
        }];
        assert_eq!(translate_target(&english), Some("中文"));
    }

    fn one_block(text: &str) -> Vec<Block> {
        vec![Block {
            text: text.into(),
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
            line_h: 10.0,
            translated: false,
            ..Default::default()
        }]
    }

    #[test]
    fn other_scripts_are_translated_instead_of_rejected() {
        // 以前：日文假名、俄文、韩文直接报「目前只支持中英互译」。现在默认译成中文
        for text in ["今日は天気がいいですね", "Привет, как дела?", "안녕하세요", "Bonjour tout le monde"] {
            assert_eq!(capture_target(&one_block(text), lang::AUTO).map(|lang| lang.code), Some("zh"), "{text}");
        }
        // 识别出来的全是数字、符号：没什么可译的
        assert_eq!(capture_target(&one_block("12345 ——"), lang::AUTO).map(|lang| lang.code), None);
        assert_eq!(capture_target(&one_block("12345 ——"), "ja").map(|lang| lang.code), None);
    }

    #[test]
    fn a_chosen_language_applies_to_screen_translation_too() {
        let english = one_block("The weather is nice and we can go out today.");
        let chinese = one_block("今天天气很好，我们可以出去玩。");
        assert_eq!(capture_target(&english, "ja").map(|lang| lang.name), Some("日语"));
        assert_eq!(capture_target(&chinese, "fr").map(|lang| lang.name), Some("法语"));
        assert_eq!(capture_target(&chinese, "zh-Hant").map(|lang| lang.name), Some("繁体中文"));
        // 选的就是页面本身的语言：译成自己没有意义，退回默认方向
        assert_eq!(capture_target(&english, "en").map(|lang| lang.name), Some("中文"));
        assert_eq!(capture_target(&chinese, "zh").map(|lang| lang.name), Some("英文"));
        // 认不得的偏好（配置被改坏）：当 auto
        assert_eq!(capture_target(&chinese, "klingon").map(|lang| lang.name), Some("英文"));
    }

    #[test]
    fn the_prompt_names_the_target_the_blocks_are_translated_into() {
        // 提示词里写的是语言的中文名；默认方向仍是以前的「中文」「英文」，不多不少
        let names: Vec<&str> = ["zh", "en", "ja", "zh-Hant"]
            .iter()
            .filter_map(|code| lang::lang_by_code(code))
            .map(|lang| lang.name)
            .collect();
        assert_eq!(names, ["中文", "英文", "日语", "繁体中文"]);
    }

    // ───────────────────────── 英文硬折行（`en_wrap`）：`merge_lines` 这一层 ─────────────────────────

    /// 一栏两端对齐的论文正文（几何照真 Vision 在 BERT 论文第一页上量到的形状取整）：x = 134、右缘 420、行高 16、行距 18，
    /// 一段九行（末行短），隔一行空隙后是下一段。
    fn paper_column() -> Vec<OcrLine> {
        let rows: [(&str, f64); 9] = [
            ("We introduce a new language representa-", 286.0),
            ("tion model called BERT, which stands for", 286.0),
            ("Bidirectional Encoder Representations from", 286.0),
            ("Transformers. Unlike recent language repre-", 286.0),
            ("sentation models (Peters et al., 2018a; Rad-", 284.0),
            ("ford et al., 2018), BERT is designed to pre-", 284.0),
            ("train deep bidirectional representations from", 286.0),
            ("unlabeled text by jointly conditioning on both", 286.0),
            ("left and right context in all layers.", 226.0),
        ];
        let mut lines: Vec<OcrLine> = rows.iter().enumerate().map(|(k, (text, w))| line(text, 134.0, 376.0 + 18.0 * k as f64, *w, 16.0)).collect();
        // 下一段：空一行
        lines.push(line("BERT is conceptually simple and empirically", 136.0, 376.0 + 18.0 * 9.0 + 8.0, 282.0, 16.0));
        lines.push(line("powerful. It obtains new state-of-the-art re-", 134.0, 376.0 + 18.0 * 10.0 + 8.0, 286.0, 16.0));
        lines.push(line("sults on eleven natural language processing", 134.0, 376.0 + 18.0 * 11.0 + 8.0, 284.0, 16.0));
        lines.push(line("tasks, including pushing the GLUE score.", 134.0, 376.0 + 18.0 * 12.0 + 8.0, 250.0, 16.0));
        lines
    }

    #[test]
    fn a_hard_wrapped_english_paragraph_becomes_one_block_and_the_next_paragraph_another() {
        let blocks = merge_lines(&paper_column(), 1.0);
        let summary: Vec<(u32, String)> = blocks.iter().map(|b| (b.lines, b.text.chars().take(24).collect())).collect();
        assert_eq!(summary.len(), 2, "两段：{summary:?}");
        assert_eq!(blocks[0].lines, 9);
        assert_eq!(blocks[1].lines, 4);
        // 连字符断开的词紧挨着接起来；其余隔一个空格；合并后是各行的并集，单行行高仍是一行
        assert!(blocks[0].text.starts_with("We introduce a new language representa-tion model called BERT, which stands for Bidirectional"), "{}", blocks[0].text);
        assert!(blocks[0].text.contains("repre-sentation models (Peters et al., 2018a; Rad-ford et al., 2018)"), "{}", blocks[0].text);
        assert!(blocks[0].text.ends_with("conditioning on both left and right context in all layers."), "{}", blocks[0].text);
        assert!(blocks[1].text.starts_with("BERT is conceptually simple and empirically powerful."), "{}", blocks[1].text);
        assert!((blocks[0].y - 376.0).abs() < 1e-9 && (blocks[0].h - (8.0 * 18.0 + 16.0)).abs() < 1e-9 && (blocks[0].line_h - 16.0).abs() < 1e-9, "{:?}", (blocks[0].y, blocks[0].h, blocks[0].line_h));
        assert_eq!(translate_target(&blocks), Some("中文"));
    }

    #[test]
    fn the_same_paragraph_in_double_pixels_and_in_any_input_order_gives_the_same_blocks() {
        let one_x = paper_column();
        let two_x: Vec<OcrLine> = one_x.iter().map(|l| OcrLine { x: l.x * 2.0, y: l.y * 2.0, w: l.w * 2.0, h: l.h * 2.0, ..l.clone() }).collect();
        assert_eq!(shape(&merge_lines(&one_x, 1.0)), shape(&merge_lines(&two_x, 2.0)));
        let mut shuffled = one_x.clone();
        shuffled.reverse();
        shuffled.swap(2, 7);
        assert_eq!(shape(&merge_lines(&shuffled, 1.0)), shape(&merge_lines(&one_x, 1.0)));
    }

    #[test]
    fn two_columns_and_a_vertical_stamp_do_not_get_in_each_others_way() {
        // 两栏的行按 y 交替，加上页边一条竖排的 arXiv 戳（框高 270）：每一栏各自成段，戳自己一块
        let left = ["Translating text that appears on a screen is harder than", "translating a document, because the text has already been", "laid out by a typesetting engine, not by the author."];
        let right = ["We recover whole paragraphs from the geometry of the", "recognized lines instead of the sentence that was cut in", "half by the typesetting engine of the screen."];
        let mut lines = vec![line("arXiv:1810.04805v2 [cs.CL] 24 May 2019", 26.0, 100.0, 28.0, 270.0)];
        for k in 0..3 {
            let w = if k < 2 { 420.0 } else { 330.0 };
            lines.push(line(left[k], 100.0, 100.0 + 18.0 * k as f64, w, 16.0));
            lines.push(line(right[k], 560.0, 101.0 + 18.0 * k as f64, w, 16.0));
        }
        let blocks = merge_lines(&lines, 1.0);
        assert_eq!(blocks.len(), 3, "{:?}", shape(&blocks));
        assert_eq!(blocks.iter().filter(|b| b.lines == 3).count(), 2);
        assert!(blocks.iter().any(|b| b.text.starts_with("Translating text") && b.text.ends_with("by the author.")));
        assert!(blocks.iter().any(|b| b.text.starts_with("We recover whole") && b.text.ends_with("of the screen.")));
        assert!(blocks.iter().any(|b| b.lines == 1 && b.text.starts_with("arXiv")));
    }

    #[test]
    fn a_line_vision_split_in_two_is_glued_back_in_reading_order_even_when_the_right_half_sorts_first() {
        // 第二行被拆成左右两段；右半截的 y 比左半截还小一点，按 y 排会排在前面——不能先处理，更不能把顺序弄反
        let lines = vec![
            line("Translating text that appears on a screen is harder than", 100.0, 100.0, 420.0, 16.0),
            line("has already been", 400.0, 117.5, 118.0, 16.0),
            line("translating a document, because the text", 100.0, 118.0, 296.0, 16.0),
            line("engine and not by the author, so a sentence is often.", 100.0, 136.0, 385.0, 16.0),
        ];
        let blocks = merge_lines(&lines, 1.0);
        assert_eq!(shape(&blocks), [(4, "Translating text that appears on a screen is harder than translating a document, because the text has already been engine and not by the author, so a sentence is often.")]);
        // 孤零零的相邻两项（没有任何折行的上下文）不拼：导航栏
        let nav = vec![line("Home", 100.0, 40.0, 50.0, 16.0), line("Products", 156.0, 40.0, 70.0, 16.0)];
        assert_eq!(merge_lines(&nav, 1.0).len(), 2);
    }

    #[test]
    fn headings_list_items_code_tables_and_menus_are_not_pulled_into_the_paragraph_around_them() {
        let lines = vec![
            line("1 Introduction", 100.0, 20.0, 130.0, 18.0),
            line("Translating text that appears on a screen is harder than", 100.0, 46.0, 420.0, 16.0),
            line("translating a document, because the text has been", 100.0, 64.0, 404.0, 16.0),
            line("laid out by a typesetting engine and not the author.", 100.0, 82.0, 380.0, 16.0),
            line("• Headings are never merged with the text below them.", 100.0, 116.0, 400.0, 16.0),
            line("• Every list item starts a new unit of its own, as shown.", 100.0, 134.0, 420.0, 16.0),
            line("$ ./tools/install-app.sh --release", 100.0, 168.0, 250.0, 16.0),
            line("$ open /Applications/SENSE.app", 100.0, 186.0, 220.0, 16.0),
            line("Timeout", 100.0, 220.0, 60.0, 16.0),
            line("Retries", 100.0, 238.0, 56.0, 16.0),
            line("Settings", 100.0, 270.0, 60.0, 16.0),
            line("Keyboard shortcuts", 100.0, 288.0, 130.0, 16.0),
            line("About", 100.0, 306.0, 40.0, 16.0),
        ];
        let blocks = merge_lines(&lines, 1.0);
        let summary = shape(&blocks);
        assert_eq!(blocks.len(), 11, "{summary:?}");
        assert_eq!(blocks.iter().filter(|b| b.lines == 3).count(), 1, "只有那一段正文是三行：{summary:?}");
        assert!(blocks.iter().any(|b| b.lines == 3 && b.text.starts_with("Translating text") && b.text.ends_with("not the author.")));
        assert!(blocks.iter().any(|b| b.lines == 1 && b.text == "1 Introduction"));
    }

    #[test]
    fn lines_with_cjk_punctuation_or_a_chinese_majority_stay_with_the_chinese_rules() {
        // 前两行由英文老路合上（下一行小写开头）；第三行只有靠英文硬折行才接得上——它含全角逗号，英文这条路就不认领
        let third = |text: &str| {
            vec![
                line("Translating text that appears on a screen is harder than", 100.0, 100.0, 420.0, 16.0),
                line("translating a document, because the text has already", 100.0, 118.0, 405.0, 16.0),
                line(text, 100.0, 136.0, 380.0, 16.0),
            ]
        };
        assert_eq!(merge_lines(&third("been laid out by a typesetting engine, not the author."), 1.0).len(), 1, "对照：纯 ASCII 的第三行接上");
        assert_eq!(merge_lines(&third("been laid out by a typesetting engine， not the author."), 1.0).len(), 2, "含全角逗号：不接");
        assert_eq!(merge_lines(&third("been laid out by a typesetting engine（not the author）"), 1.0).len(), 2, "含全角括号：不接");
        // 英文段落和中文段落同在一页：各走各的，汉字之间不加空格
        let page = vec![
            line("Translating text that appears on a screen is harder than", 10.0, 10.0, 420.0, 16.0),
            line("translating a document, because the text has already", 10.0, 28.0, 405.0, 16.0),
            line("been laid out by a typesetting engine and not the author.", 10.0, 46.0, 380.0, 16.0),
            line("为了保护你的隐私，所有的文字识别都在本机完成，图", 500.0, 10.0, 358.0, 20.0),
            line("片不会离开你的电脑。只有识别出来的文字会发送给你", 500.0, 34.0, 356.0, 22.0),
            line("选择的翻译服务，而密钥只保存在系统钥匙串里。", 500.0, 60.0, 324.0, 20.0),
        ];
        let blocks = merge_lines(&page, 1.0);
        assert_eq!(blocks.iter().map(|b| b.lines).collect::<Vec<_>>(), [3, 3], "{:?}", shape(&blocks));
        assert!(blocks[1].text.starts_with("为了保护你的隐私，所有的文字识别都在本机完成，图片不会离开你的电脑。"), "汉字之间不加空格：{}", blocks[1].text);
    }

    #[test]
    fn a_merged_english_block_unions_the_geometry_and_keeps_the_first_lines_style() {
        let ink = |x: f64, y: f64, w: f64| OcrInk { x, y, w, h: 14.0 };
        let mut lines = vec![
            styled("Translating text that appears on a screen is harder than", 100.0, 100.0, 420.0, 16.0, ink(101.0, 101.0, 418.0), 80.0),
            styled("translating a document, because the text has been", 100.0, 118.0, 405.0, 16.0, ink(101.0, 119.0, 403.0), 30.0),
            styled("laid out by a typesetting engine and not the author.", 100.0, 136.0, 380.0, 16.0, ink(101.0, 137.0, 378.0), 55.0),
        ];
        for l in lines.iter_mut() {
            l.words = l.text.split_whitespace().map(|word| OcrWord { t: word.to_string(), w: word.chars().count() as f64 * 7.0 }).collect();
        }
        let blocks = merge_lines(&lines, 1.0);
        assert_eq!(blocks.len(), 1);
        let block = &blocks[0];
        assert_eq!(block.lines, 3);
        assert_eq!((block.x, block.y, block.w, block.h, block.line_h), (100.0, 100.0, 420.0, 52.0, 16.0));
        assert_eq!(block.ink, Some(Rect { x: 101.0, y: 101.0, w: 418.0, h: 50.0 }));
        assert_eq!(block.room, Some(30.0), "右边的空白取各行里最窄的");
        assert_eq!(block.bg.as_deref(), Some("#1e1e1e"));
        assert_eq!(block.fg.as_deref(), Some("#c8c9ca"));
        assert_eq!(block.words.len(), lines.iter().map(|l| l.words.len()).sum::<usize>(), "逐词框接上");
    }

    fn assert_block_with<'a>(blocks: &'a [Block], needle: &str) -> &'a Block {
        blocks.iter().find(|block| block.text.contains(needle)).unwrap_or_else(|| panic!("没有哪一块里有「{needle}」：{:?}", shape(blocks)))
    }

    #[test]
    fn real_ocr_lines_of_a_two_column_english_paper_become_one_block_per_paragraph() {
        // 真 Vision 读两栏、两端对齐、带连字符断词和引用链接的英文页：每段合成一块，标题、列表项、图注各自成块，
        // 左右两栏的行不串。断言只认短锚点与块的结构，不比整行文字（Vision 偶尔读歪一两个字不该让它变红）
        if real_sidecar().is_none() {
            return;
        }
        let lines = recognized_lines("ocr-en-paper.png");
        let text = joined(&lines);
        assert!(lines.len() >= 18, "这一页至少读出 18 行，只有 {} 行：\n{text}", lines.len());
        let blocks = merge_lines(&lines, 1.0);
        let summary = || shape(&blocks);
        // 每段的开头和末尾的锚点落在同一块里
        for (first, last, at_least) in [("Translating text", "phrase", 4), ("A translator", "instead", 5), ("Two lines belong", "at all", 4), ("Hyphenated", "wrote", 2), ("Figure 1", "translation", 2)] {
            let block = assert_block_with(&blocks, first);
            assert!(block.text.contains(last) && block.lines >= at_least, "「{first}」到「{last}」应当合成一块、至少 {at_least} 行：{:?}", summary());
        }
        // 前提与护栏：标题、列表项各自一块；没有哪一块把两栏的内容拼在一起
        for single in ["Reading Paragraphs", "1 Introduction", "2 Method", "Every list item", "Headings are never"] {
            assert_eq!(assert_block_with(&blocks, single).lines, 1, "「{single}」自己一块：{:?}", summary());
        }
        assert!(blocks.iter().all(|b| !(b.text.contains("Translating text") && b.text.contains("Two lines belong"))), "左右两栏不串：{:?}", summary());
        // 连字符断开的词紧挨着（`recog-` + `nized`、`sen-` + `tence`）
        let first = assert_block_with(&blocks, "Translating text");
        assert!(first.text.contains("sen-tence"), "连字符断词紧挨着：{}", first.text);
        assert_eq!(translate_target(&blocks), Some("中文"));
    }

    #[test]
    fn real_ocr_lines_of_a_hard_wrapped_monospace_readme_merge_paragraphs_but_not_code_or_table_cells() {
        // 等宽字体、按字符数硬折的 README：段落合并，缩进的列表项连着它的续行，代码行与表格单元格各自一块
        if real_sidecar().is_none() {
            return;
        }
        let lines = recognized_lines("ocr-en-readme.png");
        let text = joined(&lines);
        assert!(lines.len() >= 17, "这一页至少读出 17 行，只有 {} 行：\n{text}", lines.len());
        let blocks = merge_lines(&lines, 1.0);
        let summary = || shape(&blocks);
        for (first, last, at_least) in [("Screenshot translation", "pasted", 3), ("Download the latest", "your Mac", 2), ("The key never", "copy of it", 2)] {
            let block = assert_block_with(&blocks, first);
            assert!(block.text.contains(last) && block.lines >= at_least, "「{first}」到「{last}」应当合成一块、至少 {at_least} 行：{:?}", summary());
        }
        for single in ["Installation", "Grant the screen", "install-app", "open /Applications", "retries"] {
            assert_eq!(assert_block_with(&blocks, single).lines, 1, "「{single}」自己一块：{:?}", summary());
        }
        // 表格里同一列的两个单元格（3 个词和 4 个词，几何上像折行）不并到一起。不要求它们各自单独成块：表头 `Notes` 与 `Name` / `Value`
        // 的 y 只差 1 px，排序一变，老路（不是新判据）就会把 `Notes` 并上 `seconds, per request`——读数抖动 1 px 时有一成的概率
        let position = |anchor: &str| blocks.iter().position(|block| block.text.contains(anchor)).unwrap_or_else(|| panic!("没有包含「{anchor}」的块：{:?}", summary()));
        assert_ne!(position("seconds, per"), position("before giving"), "两个单元格不能合成一块：{:?}", summary());
        assert_eq!(translate_target(&blocks), Some("中文"));
    }

    /// 一个小的线性同余随机数发生器（测试里要可复现，不引依赖）。
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            self.0 >> 33
        }

        fn below(&mut self, n: u64) -> u64 {
            self.next() % n.max(1)
        }

        fn unit(&mut self) -> f64 {
            (self.next() % 10_000) as f64 / 10_000.0
        }
    }

    #[test]
    fn random_pages_never_panic_and_every_non_empty_line_lands_in_exactly_one_block() {
        // 三千页随机版面：英文 / 中文 / 混排 / 列表符号 / 空白 / 非有限数 / 零宽零高 / 巨大坐标。要求：不 panic、行数守恒、每块至少一行、
        // 合并后的块框里没有 NaN（输入的框都是有限数时）、结果与输入顺序无关（同一页打乱后块数一样）
        let words = [
            "the", "of", "and", "to", "a", "in", "is", "that", "Translating", "text", "screen", "layout", "inter-", "national", "e.g.", "et", "al.", "(Smith", "2018)", "1.", "•", "-", "7.2", "//", "#", "x_y", "a=b;", "->", "你好", "，", "翻译。", "，。", "SENSE", "https://x.org/a", "$", "~", "[12]", "(", ")", "“quoted”",
        ];
        let mut rng = Lcg(20261101);
        for page in 0..3000 {
            let count = rng.below(40) as usize;
            let finite = page % 7 != 0;
            let lines: Vec<OcrLine> = (0..count)
                .map(|_| {
                    let n = rng.below(12) + 1;
                    let text = if rng.below(25) == 0 { "   ".to_string() } else { (0..n).map(|_| words[rng.below(words.len() as u64) as usize]).collect::<Vec<_>>().join(" ") };
                    let column = rng.below(3) as f64 * 520.0;
                    let mut l = line(&text, column + rng.below(40) as f64, rng.below(900) as f64 + rng.unit(), 40.0 + rng.below(420) as f64, 6.0 + rng.below(30) as f64);
                    if !finite {
                        match rng.below(9) {
                            0 => l.x = f64::NAN,
                            8 => l.y = f64::NAN,
                            1 => l.y = f64::INFINITY,
                            2 => l.w = f64::NEG_INFINITY,
                            3 => l.h = f64::NAN,
                            4 => l.w = 0.0,
                            5 => l.h = 0.0,
                            6 => l.x = 1e300,
                            _ => l.y = -1e300,
                        }
                    }
                    if rng.below(3) == 0 {
                        l.fg = Some(vec![rng.below(256) as f64, rng.below(256) as f64, rng.below(256) as f64]);
                    }
                    if rng.below(3) == 0 {
                        l.words = text.split_whitespace().map(|word| OcrWord { t: word.to_string(), w: word.chars().count() as f64 * (3.0 + rng.below(8) as f64) }).collect();
                    }
                    l
                })
                .collect();
            let scale = if page % 5 == 0 { 2.0 } else { 1.0 };
            let blocks = merge_lines(&lines, scale);
            let non_empty = lines.iter().filter(|l| !l.text.trim().is_empty()).count();
            assert_eq!(blocks.iter().map(|b| b.lines as usize).sum::<usize>(), non_empty, "第 {page} 页：行数守恒");
            assert!(blocks.iter().all(|b| b.lines >= 1 && !b.text.trim().is_empty()), "第 {page} 页：每块至少一行、有字");
            if finite {
                assert!(blocks.iter().all(|b| [b.x, b.y, b.w, b.h, b.line_h].iter().all(|v| v.is_finite())), "第 {page} 页：框是有限数");
                let mut shuffled = lines.clone();
                shuffled.reverse();
                let again = merge_lines(&shuffled, scale);
                // y 相同的行顺序可以不同（排序是稳定的）：只要页上没有 y 完全相同的行，结果就该一样
                let mut ys: Vec<u64> = lines.iter().map(|l| l.y.to_bits()).collect();
                ys.sort();
                ys.dedup();
                if ys.len() == lines.len() {
                    assert_eq!(shape(&blocks), shape(&again), "第 {page} 页：与输入顺序无关");
                }
            }
        }
    }

    // ───────────────────────── 评审补的用例（接线层：崩溃、碎片顺序、字色、倍数、已知取舍） ─────────────────────────

    #[test]
    fn a_visual_row_split_into_growing_fragments_does_not_panic_when_a_taller_line_follows() {
        // 评审 A 构造的输入：同一视觉行被拆成四段，高度 8 / 12 / 18 / 27（相邻一对的比值 ≤ 1.5，所以都算同一行的碎片），底边对齐；
        // 下一行高 48、顶比最左碎片还高。最左碎片（行头）按 y 排在下一行后面，处理下一行时它的块还没有——以前这里越界 panic（release 下整个应用退出）
        let bottom = 200.0;
        let page = vec![
            line("Translating text", 100.0, bottom - 8.0, 70.0, 8.0),
            line("that appears on a", 172.0, bottom - 12.0, 80.0, 12.0),
            line("screen is harder than", 254.0, bottom - 18.0, 100.0, 18.0),
            line("translating", 356.0, bottom - 27.0, 110.0, 27.0),
            line("a document because the text has already been laid out by a typesetting", 100.0, 190.0, 366.0, 48.0),
        ];
        let blocks = merge_lines(&page, 1.0);
        assert_eq!(blocks.iter().map(|block| block.lines as usize).sum::<usize>(), 5, "行数守恒：{:?}", shape(&blocks));
    }

    #[test]
    fn random_fragment_chains_never_panic_and_every_line_lands_in_exactly_one_block() {
        // 每一行由 1–3 段碎片组成（碎片的高度、竖直错位、间隙都随机，跨过各条阈值的两侧），行与行的高度、间距也随机；四分之一的页再加一条
        // 「高度逐段变大」的碎片串，后面跟一行更高的。专门撞「处理顺序」「碎片并入」「同列上一行」这几处——上一个随机用例里各行的框互相独立，几乎不出碎片
        let snippets = [
            "translating a document, because the text has already been",
            "laid out by a typesetting engine and not by the author, so a",
            "sentence is often cut in the middle of a phrase and",
            "which is why the",
            "of the model that we",
            "Alice and Bob wrote the",
            "the second moment estimate is therefore a poor approximation to the",
        ];
        let mut rng = Lcg(20261102);
        for page in 0..4000 {
            let mut lines: Vec<OcrLine> = Vec::new();
            let right_edge = 400.0 + rng.below(200) as f64;
            let mut y = 100.0;
            for _ in 0..2 + rng.below(8) {
                let h = 8.0 + rng.below(36) as f64;
                let segments = 1 + rng.below(3);
                let mut x = 100.0 + (rng.below(5) as f64 - 2.0) * h * 0.3;
                let justified = rng.below(2) == 0;
                for segment in 0..segments {
                    let text = snippets[rng.below(snippets.len() as u64) as usize];
                    let segment_h = h * (0.6 + rng.unit());
                    let segment_y = y + (rng.unit() - 0.5) * h * 0.9;
                    let w = if segment + 1 == segments && justified { (right_edge - x).max(30.0) } else { 40.0 + rng.below(160) as f64 };
                    lines.push(line(text, x, segment_y, w, segment_h));
                    x += w + (rng.unit() * 1.1 - 0.35) * h;
                }
                y += h * (0.9 + rng.unit() * 0.7);
            }
            if page % 4 == 0 {
                // 评审 A 构造的那种：四段碎片，高度按 1.35–1.5 倍逐段变大、底边对齐，后面一行更高、右缘与碎片串的右缘对齐、顶压在最左碎片上面
                let bottom = y + 40.0;
                let growth = 1.35 + rng.unit() * 0.15;
                let mut h = 6.0 + rng.below(7) as f64;
                let mut x = 100.0;
                for (segment, (text, width)) in [("Translating text", 70.0), ("that appears on a", 80.0), ("screen is harder than", 100.0), ("translating", 110.0)].iter().enumerate() {
                    let w = width * (0.9 + rng.unit() * 0.2);
                    lines.push(line(text, x, bottom - h, w, h));
                    x += w + 2.0 + rng.unit() * 4.0;
                    if segment < 3 {
                        h *= growth;
                    }
                }
                let tall = h * (1.5 + rng.unit() * 0.5);
                lines.push(line("a document because the text has already been laid out by a typesetting", 100.0, bottom - 8.0 - rng.below(6) as f64, x - 100.0, tall));
            }
            let blocks = merge_lines(&lines, if page % 3 == 0 { 2.0 } else { 1.0 });
            assert_eq!(blocks.iter().map(|block| block.lines as usize).sum::<usize>(), lines.len(), "第 {page} 页：行数守恒");
        }
    }

    #[test]
    fn independent_bracket_prefixed_log_lines_stay_separate_blocks() {
        // 四条独立的 Maven 日志（几何取自真 Vision 对渲染页的识别）。HEAD 是 4 块；`[` 开头曾被当成「小写开头」的证据，合成了 2 块
        let lines = vec![
            line("[INFO] Downloading from central the artifact for the plugin", 24.0, 134.0, 462.0, 16.0),
            line("[INFO] Compiling 14 source files to the target directory", 26.0, 152.0, 438.0, 14.0),
            line("[INFO] Building demo-app 1.0-SNAPSHOT", 24.0, 170.0, 292.0, 16.0),
            line("[INFO] Tests run 12 Failures 0 Errors 0 Skipped 0 in the module", 24.0, 188.0, 494.0, 14.0),
        ];
        assert_eq!(merge_lines(&lines, 1.0).len(), 4, "{:?}", shape(&merge_lines(&lines, 1.0)));
    }

    #[test]
    fn a_line_vision_split_in_three_is_glued_left_to_right_whatever_the_input_order() {
        // 一条视觉行被拆成左 / 中 / 右三段，输入里右段排在中段前面：文字要按 左 中 右 拼，再接下一行
        let mut lines = vec![
            line("Translating text", 100.0, 100.0, 112.0, 16.0),
            line("that appears on a", 216.0, 100.0, 119.0, 16.0),
            line("screen is harder than", 339.0, 100.0, 147.0, 16.0),
            line("translating a document, because the text has already been", 100.0, 118.0, 399.0, 16.0),
        ];
        lines.swap(1, 2);
        let blocks = merge_lines(&lines, 1.0);
        assert_eq!(shape(&blocks), vec![(4, "Translating text that appears on a screen is harder than translating a document, because the text has already been")]);
    }

    #[test]
    fn the_text_color_the_helper_measured_reaches_the_english_wrap_check() {
        // 下一行大写开头，老路不会管它；上一行断在连接词上：只有英文硬折行这一条在判，字色差得远（页脚小字、灰色摘要）就不并
        let merged = |first: f64, second: f64| {
            let mut upper = line("Translating text that appears on a screen is harder than", 100.0, 100.0, 420.0, 16.0);
            let mut lower = line("Documents laid out by an engine, because the text has been", 100.0, 118.0, 380.0, 16.0);
            upper.fg = Some(vec![first; 3]);
            lower.fg = Some(vec![second; 3]);
            merge_lines(&[upper, lower], 1.0).len()
        };
        assert_eq!(merged(20.0, 20.0), 1, "同色：并");
        assert_eq!(merged(20.0, 70.0), 1, "亮度差 50：并");
        assert_eq!(merged(20.0, 150.0), 2, "灰字：不并");
    }

    #[test]
    fn english_wrap_geometry_and_word_boxes_are_divided_by_the_scale() {
        // 词框 `OcrWord.w` 和行框一样是物理像素，2 倍图要除以倍数。第三行的第一个词（`laid`）在 1 倍图上宽 28，放得下上一行剩下的 40：不并；
        // 词框没除以倍数（56）就成了「放不下」，把第三行并进来
        let words = |text: &str, scale: f64| -> Vec<OcrWord> { text.split_whitespace().map(|word| OcrWord { t: word.to_string(), w: word.chars().count() as f64 * 7.0 * scale }).collect() };
        let page = |scale: f64| -> Vec<OcrLine> {
            [
                ("Translating text that appears on a screen is harder than", 100.0, 100.0, 420.0),
                ("translating a document, because the text has already been", 100.0, 118.0, 380.0),
                ("laid out by a typesetting engine and not by the author.", 100.0, 136.0, 300.0),
            ]
            .iter()
            .map(|(text, x, y, w)| {
                let mut l = line(text, x * scale, y * scale, w * scale, 16.0 * scale);
                l.words = words(text, scale);
                l
            })
            .collect()
        };
        let one = merge_lines(&page(1.0), 1.0);
        let two = merge_lines(&page(2.0), 2.0);
        assert_eq!(shape(&one), shape(&two));
        assert_eq!(one.iter().map(|block| block.lines).collect::<Vec<_>>(), vec![2, 1], "{:?}", shape(&one));
    }

    #[test]
    fn known_limit_a_pair_the_old_rule_merged_is_split_when_the_line_above_joined_a_paragraph() {
        // 已知的取舍（CHANGELOG「相对 HEAD 丢掉的合并」）。HEAD 是 [1 2][3 4]；现在 1–3 先并成一段，块变高，老路认不出第 4 行，
        // 而第 4 行字母不到一半、新判据又不认领它。补回来要让新判据对「老路本来会合」的行对兜底——会带回老路的错合，没做。改了这里要同时改文档
        let lines = vec![
            line("Translating text that appears on a screen is harder than", 100.0, 100.0, 420.0, 16.0),
            line("translating a document, because the text has already been", 100.0, 118.0, 420.0, 16.0),
            line("laid out by a typesetting engine and not by the author, so", 100.0, 136.0, 420.0, 16.0),
            line("a size is in (224, 256, 384, 480, 640}).", 100.0, 154.0, 250.0, 16.0),
        ];
        let blocks = merge_lines(&lines, 1.0);
        assert_eq!(blocks.iter().map(|block| block.lines).collect::<Vec<_>>(), vec![3, 1], "{:?}", shape(&blocks));
    }

    #[test]
    fn known_limit_a_heading_the_old_rule_joins_to_a_lowercase_first_line_pulls_the_whole_paragraph_in() {
        // 已知的取舍（评审 A 的 P1-3）。HEAD 的老路只能两两合并，「标题 + 小写开头的首行」这个错合的伤害限在 2 行；
        // 现在后面每一行都是「同列上一行」，整段跟着进了标题那一块（几何取自真 Vision）。改了这里要同时改文档
        let lines = vec![
            line("Introduction to the conll-2003 shared task: Language-independent", 24.0, 234.0, 484.0, 16.0),
            line("iPhone we plan to extend the Transformer to problems involving input and output", 24.0, 256.0, 556.0, 20.0),
            line("modalities other than text and to investigate local, restricted attention", 22.0, 278.0, 480.0, 23.0),
            line("mechanisms to efficiently handle large inputs and outputs such as images, audio", 22.0, 300.0, 554.0, 22.0),
            line("and video. We adopt Faster R-CNN [32] as the detection method. For NER, we", 24.0, 320.0, 538.0, 22.0),
            line("report both fine-tuning and feature-based approaches, as we expect the", 22.0, 346.0, 500.0, 18.0),
        ];
        let blocks = merge_lines(&lines, 1.0);
        assert_eq!(blocks.iter().map(|block| block.lines).collect::<Vec<_>>(), vec![6], "{:?}", shape(&blocks));
    }

    // ---------- 开发目录里挑辅助程序 ----------

    fn sidecar_dir(name: &str, files: &[&str]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sense-sidecar-pick-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for file in files {
            std::fs::write(dir.join(file), "x").unwrap();
        }
        dir
    }

    fn picked(dir: &Path, arch: &str) -> Option<String> {
        pick_dev_sidecar(dir, arch).map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
    }

    #[test]
    fn dev_sidecar_prefers_the_one_built_for_this_processs_architecture() {
        // 发布时两种芯片的产物都在 binaries/ 里，再加上构建留下的隐藏戳文件：
        // 不管 read_dir 按什么顺序给，Apple 芯片挑 aarch64 那份，Intel 挑 x86_64 那份，戳文件永远不被挑中
        let dir = sidecar_dir(
            "both",
            &[
                "sense-ocr-x86_64-apple-darwin",
                "sense-ocr-aarch64-apple-darwin",
                ".sense-ocr-aarch64-apple-darwin.recipe",
                ".sense-ocr-x86_64-apple-darwin.recipe",
            ],
        );
        assert_eq!(picked(&dir, "aarch64").as_deref(), Some("sense-ocr-aarch64-apple-darwin"));
        assert_eq!(picked(&dir, "x86_64").as_deref(), Some("sense-ocr-x86_64-apple-darwin"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dev_sidecar_falls_back_to_whatever_is_there_and_ignores_unrelated_files() {
        // 只有另一种芯片的产物：总比找不到强（Apple 芯片上能靠 Rosetta 跑）
        let only_intel = sidecar_dir("intel", &["sense-ocr-x86_64-apple-darwin", ".gitkeep", "other-tool"]);
        assert_eq!(picked(&only_intel, "aarch64").as_deref(), Some("sense-ocr-x86_64-apple-darwin"));
        let _ = std::fs::remove_dir_all(&only_intel);

        // 只有隐藏的戳文件、别的工具：没有辅助程序，如实说找不到
        let none = sidecar_dir("none", &[".sense-ocr-aarch64-apple-darwin.recipe", "other-tool"]);
        assert_eq!(picked(&none, "aarch64"), None);
        let _ = std::fs::remove_dir_all(&none);

        assert_eq!(pick_dev_sidecar(&std::env::temp_dir().join("sense-no-such-dir-xyz"), "aarch64"), None);
    }

    #[test]
    fn small_bottom_right_selection_keeps_screen_alignment_across_ocr_translating_and_done() {
        let bounds = Some((0.0, 0.0, 1440.0, 900.0));
        let (x, y, w, h) = (1350.0, 870.0, 80.0, 22.0);
        let orig = Block {
            text: "Hello".to_string(),
            x: 2.0,
            y: 3.0,
            w: 40.0,
            h: 16.0,
            line_h: 16.0,
            ink: Some(Rect { x: 2.0, y: 3.0, w: 38.0, h: 14.0 }),
            cover: Some(Rect { x: 0.0, y: 1.0, w: 42.0, h: 18.0 }),
            ..Default::default()
        };

        // Ocr 与 Translating 共用 STATUS_MIN_WIDTH x STATUS_MIN_HEIGHT，绝不在 Translating 前缩回 80x22
        let status = fitted_overlay_frame(x, y, w, h, STATUS_MIN_WIDTH, STATUS_MIN_HEIGHT, bounds);
        assert_eq!((status.win_w, status.win_h), (STATUS_MIN_WIDTH, STATUS_MIN_HEIGHT));
        assert_eq!((status.win_x, status.win_y), (1440.0 - STATUS_MIN_WIDTH, 900.0 - STATUS_MIN_HEIGHT));
        let trans_blocks = shifted_blocks(std::slice::from_ref(&orig), status.shift_x, status.shift_y);
        assert!((status.win_x + trans_blocks[0].x - (x + orig.x)).abs() < 1e-9);
        assert!((status.win_y + trans_blocks[0].y - (y + orig.y)).abs() < 1e-9);
        assert!(trans_blocks[0].cover.unwrap().x < status.win_w);

        // Done 正常译文：对比 status_frame（而非 placement），应从 164x40 精确缩回 80x22
        let normal_done = fitted_overlay_frame(x, y, w, h, 0.0, 0.0, bounds);
        assert!(!same_overlay_frame(normal_done, status));
        assert_eq!((normal_done.win_x, normal_done.win_y, normal_done.win_w, normal_done.win_h), (1350.0, 870.0, 80.0, 22.0));
        let normal_blocks = shifted_blocks(std::slice::from_ref(&orig), normal_done.shift_x, normal_done.shift_y);
        assert!((normal_done.win_x + normal_blocks[0].x - (x + orig.x)).abs() < 1e-9);
        assert!((normal_done.win_y + normal_blocks[0].y - (y + orig.y)).abs() < 1e-9);

        // Done 告警扩窗：从 164x40 扩至 300x84，窗口往左上让位，块坐标平移后仍对准屏幕原位且落在 300x84 内
        let alert_done = fitted_overlay_frame(x, y, w, h, ALERT_MIN_WIDTH, ALERT_MIN_HEIGHT, bounds);
        assert!(!same_overlay_frame(alert_done, status));
        assert_eq!((alert_done.win_w, alert_done.win_h), (ALERT_MIN_WIDTH, ALERT_MIN_HEIGHT));
        assert_eq!((alert_done.win_x, alert_done.win_y), (1440.0 - ALERT_MIN_WIDTH, 900.0 - ALERT_MIN_HEIGHT));
        let alert_blocks = shifted_blocks(&[orig], alert_done.shift_x, alert_done.shift_y);
        assert!((alert_done.win_x + alert_blocks[0].x - (x + 2.0)).abs() < 1e-9);
        assert!((alert_done.win_y + alert_blocks[0].y - (y + 3.0)).abs() < 1e-9);
        let shifted_cover = alert_blocks[0].cover.unwrap();
        assert!(shifted_cover.x + shifted_cover.w <= alert_done.win_w);
        assert!(shifted_cover.y + shifted_cover.h <= alert_done.win_h);
    }

    #[test]
    fn reset_capture_snapshot_clears_stale_fields_and_sets_done() {
        let state = CaptureState::default();
        {
            let mut snap = state.snapshot.lock().unwrap();
            snap.blocks = vec![Block { text: "old".into(), ..Default::default() }];
            snap.error = Some("stale error".into());
            snap.notice = Some("stale notice".into());
            snap.stage = CaptureStage::Ocr;
            snap.bounds = Some(OverlayBounds { w: 164.0, h: 40.0 });
        }
        reset_capture_snapshot(&state);
        let snap = state.snapshot.lock().unwrap();
        assert!(snap.blocks.is_empty());
        assert_eq!(snap.error, None);
        assert_eq!(snap.notice, None);
        assert_eq!(snap.stage, CaptureStage::Done);
        assert_eq!(snap.bounds, None);
    }

    #[test]
    fn overlay_geometry_ops_set_size_before_position_preserving_appkit_top_left_y() {
        // 模拟 macOS AppKit NSWindow 左下角锚点行为：
        // - setContentSize(w, h) 保持左下角 (origin_x, origin_y) 不变，向上增减高度
        // - setFrameTopLeftPoint(x, top_left_y) 以当前高度算 origin_y = primary_h - top_left_y - cur_h
        fn simulate_appkit(initial: OverlayFrame, ops: &[OverlayGeometryOp]) -> (f64, f64, f64, f64) {
            let primary_h = 900.0;
            let mut origin_x = initial.win_x;
            let mut w = initial.win_w;
            let mut h = initial.win_h;
            let mut origin_y = primary_h - initial.win_y - h;
            for &op in ops {
                match op {
                    OverlayGeometryOp::SetSize(nw, nh) => {
                        w = nw;
                        h = nh;
                    }
                    OverlayGeometryOp::SetPosition(nx, ny) => {
                        origin_x = nx;
                        origin_y = primary_h - ny - h;
                    }
                }
            }
            let top_left_y = primary_h - (origin_y + h);
            (origin_x, top_left_y, w, h)
        }

        let bounds = Some((0.0, 0.0, 1440.0, 900.0));

        // 1) 同尺寸同位置：无需操作
        let status_br = fitted_overlay_frame(1350.0, 870.0, 80.0, 22.0, STATUS_MIN_WIDTH, STATUS_MIN_HEIGHT, bounds);
        assert!(plan_overlay_geometry_ops(status_br, status_br).is_empty());

        // 2) 小选区从 164x40 缩回 80x22@(1350,870)：先 SetSize 再 SetPosition 必须精确落位；反序会掉到 y=888
        let shrink_done = fitted_overlay_frame(1350.0, 870.0, 80.0, 22.0, 0.0, 0.0, bounds);
        let ops_shrink = plan_overlay_geometry_ops(status_br, shrink_done);
        assert_eq!(
            ops_shrink,
            vec![
                OverlayGeometryOp::SetSize(80.0, 22.0),
                OverlayGeometryOp::SetPosition(1350.0, 870.0),
            ]
        );
        assert_eq!(simulate_appkit(status_br, &ops_shrink), (1350.0, 870.0, 80.0, 22.0));
        let wrong_order_shrink = vec![ops_shrink[1], ops_shrink[0]];
        assert_eq!(simulate_appkit(status_br, &wrong_order_shrink).1, 888.0);

        // 3) 屏幕顶部附近选区从 164x40 扩至 300x84@(20,20)：正序精确落 (20,20)；反序会窜到屏幕外 y=-24
        let status_top = fitted_overlay_frame(20.0, 20.0, 80.0, 24.0, STATUS_MIN_WIDTH, STATUS_MIN_HEIGHT, bounds);
        let expand_top = fitted_overlay_frame(20.0, 20.0, 80.0, 24.0, ALERT_MIN_WIDTH, ALERT_MIN_HEIGHT, bounds);
        let ops_top = plan_overlay_geometry_ops(status_top, expand_top);
        assert_eq!(simulate_appkit(status_top, &ops_top), (20.0, 20.0, 300.0, 84.0));
        assert_eq!(simulate_appkit(status_top, &[ops_top[1], ops_top[0]]).1, -24.0);

        // 4) 右下角告警从 164x40@(1276,860) 扩至 300x84@(1140,816)：正序精确落 (1140,816)；反序会漂到 y=772
        let alert_br = fitted_overlay_frame(1350.0, 870.0, 80.0, 22.0, ALERT_MIN_WIDTH, ALERT_MIN_HEIGHT, bounds);
        let ops_br = plan_overlay_geometry_ops(status_br, alert_br);
        assert_eq!(simulate_appkit(status_br, &ops_br), (1140.0, 816.0, 300.0, 84.0));
        assert_eq!(simulate_appkit(status_br, &[ops_br[1], ops_br[0]]).1, 772.0);
    }

    #[test]
    fn mixed_language_detection_defaults_to_chinese_without_breaking_monolingual_zh() {
        // 纯中文界面即使夹少量产品缩写 / 图标字母，仍算纯中文，auto 下译为英文
        let zh_article = merge_lines(&article_lines(), 1.0);
        assert!(!has_mixed_languages(&zh_article));
        assert_eq!(capture_plan_with_mode(&zh_article, lang::AUTO).map(|(l, _, m)| (l.code, m)), Some(("en", false)));

        let zh_icon = one_block("B 首页");
        assert!(!has_mixed_languages(&zh_icon));
        assert_eq!(capture_plan_with_mode(&zh_icon, lang::AUTO).map(|(l, _, m)| (l.code, m)), Some(("en", false)));

        // [R3-P1-1] 纯中文软件/技术截图中包含独立品牌名、驼峰产品名、快捷键、URL、路径或命令行时，
        // 不得误判为混排并倒置译回中文，也不得被长 URL 拉偏成 Source=en
        let zh_ui_with_brand_and_tech = vec![
            merge_lines(&[line("新建任务", 10.0, 10.0, 80.0, 20.0)], 1.0).remove(0),
            merge_lines(&[line("设置与偏好", 10.0, 35.0, 90.0, 20.0)], 1.0).remove(0),
            merge_lines(&[line("SENSE", 10.0, 60.0, 60.0, 20.0)], 1.0).remove(0),
            merge_lines(&[line("macOS", 80.0, 60.0, 60.0, 20.0)], 1.0).remove(0),
            merge_lines(&[line("GitHub", 150.0, 60.0, 60.0, 20.0)], 1.0).remove(0),
            merge_lines(&[line("Ctrl+C", 10.0, 85.0, 60.0, 20.0)], 1.0).remove(0),
            merge_lines(&[line("⌘⇧Space", 80.0, 85.0, 70.0, 20.0)], 1.0).remove(0),
            merge_lines(&[line("https://github.com/cpcboy/TranslateApp/releases/latest", 10.0, 110.0, 320.0, 20.0)], 1.0).remove(0),
            merge_lines(&[line("/Applications/SENSE.app", 10.0, 135.0, 200.0, 20.0)], 1.0).remove(0),
            merge_lines(&[line("$ cargo test --locked", 10.0, 160.0, 180.0, 20.0)], 1.0).remove(0),
        ];
        assert!(!has_mixed_languages(&zh_ui_with_brand_and_tech));
        assert_eq!(
            capture_plan_with_mode(&zh_ui_with_brand_and_tech, lang::AUTO).map(|(l, d, m)| (l.code, d, m)),
            Some(("en", protocol::Direction::ToEnglish, false))
        );

        let zh_short_plus_long_url = vec![
            merge_lines(&[line("新建", 10.0, 10.0, 40.0, 20.0)], 1.0).remove(0),
            merge_lines(&[line("https://github.com/cpcboy/TranslateApp/releases/latest/download/latest.json", 10.0, 40.0, 420.0, 20.0)], 1.0).remove(0),
        ];
        assert!(!has_mixed_languages(&zh_short_plus_long_url));
        assert_eq!(
            capture_plan_with_mode(&zh_short_plus_long_url, lang::AUTO).map(|(l, _, m)| (l.code, m)),
            Some(("en", false))
        );

        let zh_inline_tech = one_block("在macOS上用GitHub管理SENSE，按Ctrl+C复制 /Applications/SENSE.app 到剪贴板");
        assert!(!has_mixed_languages(&zh_inline_tech));
        assert_eq!(
            capture_plan_with_mode(&zh_inline_tech, lang::AUTO).map(|(l, _, m)| (l.code, m)),
            Some(("en", false))
        );

        // 纯英文标题包含品牌或技术路径时仍正常判为英文→中文
        let pure_en_brand = one_block("SENSE macOS Desktop");
        assert!(!has_mixed_languages(&pure_en_brand));
        assert_eq!(
            capture_plan_with_mode(&pure_en_brand, lang::AUTO).map(|(l, _, m)| (l.code, m)),
            Some(("zh", false))
        );

        // 中英混排（哪怕汉字数量更多）：auto 与手选 zh 都必须统一译为中文，不触发英文↔中文比率误报
        let mixed_cn_en = vec![
            merge_lines(&[line("新建任务", 10.0, 10.0, 80.0, 20.0)], 1.0).remove(0),
            merge_lines(&[line("Tasks (0)", 10.0, 40.0, 80.0, 20.0)], 1.0).remove(0),
            merge_lines(&[line("API Key 只存放在 Keychain 里", 10.0, 70.0, 220.0, 20.0)], 1.0).remove(0),
        ];
        assert!(has_mixed_languages(&mixed_cn_en));
        assert_eq!(
            capture_plan_with_mode(&mixed_cn_en, lang::AUTO).map(|(l, d, m)| (l.code, d, m)),
            Some(("zh", protocol::Direction::Other, true))
        );
        assert_eq!(
            capture_plan_with_mode(&mixed_cn_en, "zh").map(|(l, _, m)| (l.code, m)),
            Some(("zh", true))
        );
        assert_eq!(
            capture_plan_with_mode(&mixed_cn_en, "ja").map(|(l, _, m)| (l.code, m)),
            Some(("ja", true))
        );

        // 单行混排 & 中文+日文混排
        let inline_mixed = one_block("遇到 Connection refused 错误，请检查防火墙端口配置并重试");
        assert!(has_mixed_languages(&inline_mixed));
        assert_eq!(capture_plan_with_mode(&inline_mixed, lang::AUTO).map(|(l, _, _)| l.code), Some("zh"));

        let cn_ja_mixed = one_block("请确认の設定を確認してください，完成后再继续下一步操作");
        assert!(has_mixed_languages(&cn_ja_mixed));
        assert_eq!(capture_plan_with_mode(&cn_ja_mixed, lang::AUTO).map(|(l, _, _)| l.code), Some("zh"));

        // 提示词仅在 mixed=true 时补充第 6 条，mixed=false 与黄金夹具完全一致
        let plain_prompt = capture_system_prompt_for("中文", false);
        assert_eq!(plain_prompt, capture_system_prompt("中文"));
        assert!(!plain_prompt.contains("6. 截图中可能同时包含多种语言"));
        let mixed_prompt = capture_system_prompt_for("中文", true);
        assert!(mixed_prompt.contains("6. 截图中可能同时包含多种语言"));
    }

    #[test]
    fn compute_capture_window_frame_keeps_image_aligned_and_leaves_room_for_toolbar() {
        let bounds = Some((0.0, 0.0, 1440.0, 900.0));

        // 1) 普通居中选区（宽于 TOOLBAR_MIN_WIDTH=640）：工具条放下方，原图偏移 (0,0)
        let normal = compute_capture_window_frame(200.0, 150.0, 700.0, 400.0, bounds);
        assert_eq!(normal.win.win_x, 200.0);
        assert_eq!(normal.win.win_y, 150.0);
        assert_eq!(normal.win.win_w, 700.0);
        assert_eq!(normal.image, ImageRect { x: 0.0, y: 0.0, w: 700.0, h: 400.0 });
        assert!(normal.win.win_h >= 400.0 + TOOLBAR_RESERVE);

        // 1b) 600×400 选区（介于 580 与 640 之间）：扩至 640 容纳四字语种工具条并左右各留 20px 对齐原图桌面坐标
        let mid = compute_capture_window_frame(200.0, 150.0, 600.0, 400.0, bounds);
        assert_eq!(mid.win.win_w, TOOLBAR_MIN_WIDTH);
        assert_eq!(mid.win.win_x, 180.0);
        assert_eq!(mid.image, ImageRect { x: 20.0, y: 0.0, w: 600.0, h: 400.0 });
        assert_eq!(mid.win.win_x + mid.image.x, 200.0);

        // 2) 贴右且极窄的 200×30 选区：窗口扩至 TOOLBAR_MIN_WIDTH 且左移不冲出屏幕，原图在窗内偏移精确贴回桌面 x=1220
        let right_small = compute_capture_window_frame(1220.0, 200.0, 200.0, 30.0, bounds);
        assert_eq!(right_small.win.win_w, TOOLBAR_MIN_WIDTH);
        assert_eq!(right_small.win.win_x + right_small.win.win_w, 1440.0);
        assert_eq!(right_small.win.win_x + right_small.image.x, 1220.0);
        assert!(right_small.win.win_h >= 30.0 + TOOLBAR_EXTRA_SMALL);

        // 2b) 居中且极窄的 200×80 选区：窗口水平居中包住选区，原图与窗口正中对齐、工具条可正对选区居中
        let center_small = compute_capture_window_frame(620.0, 200.0, 200.0, 80.0, bounds);
        assert_eq!(center_small.win.win_w, TOOLBAR_MIN_WIDTH);
        assert_eq!(center_small.win.win_x, 400.0);
        assert_eq!(center_small.image.x, 220.0);
        assert_eq!(center_small.win.win_x + center_small.image.x, 620.0);

        // 2d) 窄屏幕（如宽 400px < TOOLBAR_MIN_WIDTH）下的窄选区：窗口宽度夹紧为屏幕宽 400px，绝不越出屏幕
        let narrow_screen = compute_capture_window_frame(120.0, 100.0, 200.0, 80.0, Some((0.0, 0.0, 400.0, 700.0)));
        assert_eq!(narrow_screen.win.win_w, 400.0);
        assert_eq!(narrow_screen.win.win_x, 0.0);
        assert_eq!(narrow_screen.image.x, 120.0);

        // 2c) 贴左的窄选区：win_x 夹在屏幕左缘 sx=0，不冲出左边界
        let left_small = compute_capture_window_frame(10.0, 200.0, 120.0, 40.0, bounds);
        assert_eq!(left_small.win.win_w, TOOLBAR_MIN_WIDTH);
        assert_eq!(left_small.win.win_x, 0.0);
        assert_eq!(left_small.image.x, 10.0);

        // 3) 贴近屏幕底部（下面只剩 20px）：工具条自动翻到上方，原图桌面坐标保持 (200, 480)
        let bottom_edge = compute_capture_window_frame(200.0, 480.0, 600.0, 400.0, bounds);
        assert!(bottom_edge.image.y >= TOOLBAR_RESERVE);
        assert_eq!(bottom_edge.win.win_y + bottom_edge.image.y, 480.0);
        assert!(bottom_edge.win.win_y + bottom_edge.win.win_h <= 900.0);

        // 3b) 贴近屏幕底部的单行矮选区（如 y=810, h=30，底部仅剩 60pt < TOOLBAR_RESERVE=96pt）：
        //     必须借用屏幕上方充足空间走 top 停靠（image.y >= 96），避免生成 640×90 矮窗把二级属性条裁切在底边外
        let bottom_single_line = compute_capture_window_frame(200.0, 810.0, 200.0, 30.0, bounds);
        assert!(bottom_single_line.image.y >= TOOLBAR_RESERVE);
        assert_eq!(bottom_single_line.win.win_y + bottom_single_line.image.y, 810.0);
        assert!(bottom_single_line.win.win_h >= 30.0 + TOOLBAR_RESERVE);
        assert!(bottom_single_line.win.win_y + bottom_single_line.win.win_h <= 900.0);

        // 3c) 窄屏幕（宽 400px < 616px，双行主工具条 + 属性条需 128pt）贴底单行选区（底部剩 90pt < 128pt）：同样翻到上方
        let narrow_bottom_line = compute_capture_window_frame(100.0, 580.0, 200.0, 30.0, Some((0.0, 0.0, 400.0, 700.0)));
        assert!(narrow_bottom_line.image.y >= 128.0);
        assert_eq!(narrow_bottom_line.win.win_y + narrow_bottom_line.image.y, 580.0);
        assert!(narrow_bottom_line.win.win_y + narrow_bottom_line.win.win_h <= 700.0);

        // 3d) Dock 正上方单行矮选区（如 1440×900 上 y=774, h=30，space_below=96pt >= TOOLBAR_RESERVE，或 y=710, space_below=160pt）：
        //     下方虽够放工具条与属性条，但不够向下展开下拉菜单；必须向上借用透明空间使 image.y + image.h >= POPOVER_ABOVE_TARGET，
        //     保证原位桌面坐标零偏移、借用区默认鼠标穿透，同时点开「存为图片 ▾」/「译为 … ▾」自动向上完整展开不越出 NSWindow
        for &(sel_y, screen) in &[
            (774.0, Some((0.0, 0.0, 1440.0, 900.0))),
            (710.0, Some((0.0, 0.0, 1440.0, 900.0))),
            (954.0, Some((0.0, 0.0, 1920.0, 1080.0))),
        ] {
            let s_bottom = screen.unwrap().3;
            let above_dock = compute_capture_window_frame(200.0, sel_y, 200.0, 30.0, screen);
            assert_eq!(above_dock.win.win_y + above_dock.image.y, sel_y);
            assert!(above_dock.image.y > 0.0);
            assert!(above_dock.image.y + above_dock.image.h >= POPOVER_ABOVE_TARGET);
            assert!(above_dock.win.win_h - (above_dock.image.y + above_dock.image.h) >= TOOLBAR_RESERVE);
            assert!(above_dock.win.win_y >= 38.0);
            assert!(above_dock.win.win_y + above_dock.win.win_h <= s_bottom);
            let dock_hits = default_hit_rects(
                CaptureStage::Done,
                Some(above_dock.image),
                Some(OverlayBounds {
                    w: above_dock.win.win_w,
                    h: above_dock.win.win_h,
                }),
                false,
            );
            let dock_origin = Some((above_dock.win.win_x, above_dock.win.win_y));
            // 上方借用的透明区域在未展开菜单时必须穿透回底层桌面窗口
            assert!(should_ignore_cursor_events(
                &dock_hits,
                false,
                dock_origin,
                Some((above_dock.win.win_x + 300.0, above_dock.win.win_y + 40.0)),
            ));
        }

        // 3e) 窄屏（400×700，双行工具条高 76pt）Dock 正上方矮选区（y=540, h=30, space_below=130pt）：同样向上借高防裁切
        let narrow_above_dock = compute_capture_window_frame(100.0, 540.0, 200.0, 30.0, Some((0.0, 0.0, 400.0, 700.0)));
        assert_eq!(narrow_above_dock.win.win_y + narrow_above_dock.image.y, 540.0);
        assert!(narrow_above_dock.image.y + narrow_above_dock.image.h >= POPOVER_ABOVE_TARGET);
        assert!(narrow_above_dock.win.win_h - (narrow_above_dock.image.y + narrow_above_dock.image.h) >= 128.0);
        assert!(narrow_above_dock.win.win_y + narrow_above_dock.win.win_h <= 700.0);

        // 4) 全屏选区：窗口不超出屏幕
        let full = compute_capture_window_frame(0.0, 0.0, 1440.0, 900.0, bounds);
        assert_eq!(full.win.win_x, 0.0);
        assert_eq!(full.win.win_y, 0.0);
        assert_eq!(full.win.win_w, 1440.0);
        assert_eq!(full.win.win_h, 900.0);
        assert_eq!(full.image, ImageRect { x: 0.0, y: 0.0, w: 1440.0, h: 900.0 });
    }

    #[test]
    fn base64_encode_decode_roundtrip_and_rejects_invalid_payloads() {
        let sample = b"\x89PNG\r\n\x1a\nhello sense capture!";
        let encoded = base64_encode(sample);
        assert_eq!(base64_decode(&encoded).unwrap(), sample);
        assert_eq!(base64_decode(&format!("data:image/png;base64,{encoded}")).unwrap(), sample);
        assert!(base64_decode("not!valid").is_err());
        assert!(base64_decode("abc").is_err());
    }

    #[test]
    fn passthrough_hit_rect_logic_respects_margin_and_pointer_lock() {
        let hits = default_hit_rects(
            CaptureStage::Done,
            Some(ImageRect { x: 190.0, y: 0.0, w: 200.0, h: 80.0 }),
            Some(OverlayBounds { w: 580.0, h: 348.0 }),
            false,
        );
        assert!(hits.len() >= 2);
        let origin = Some((430.0, 200.0));
        // 选区内部与工具条区应接收鼠标
        assert!(!should_ignore_cursor_events(&hits, false, origin, Some((430.0 + 250.0, 200.0 + 40.0))));
        assert!(!should_ignore_cursor_events(&hits, false, origin, Some((430.0 + 290.0, 200.0 + 100.0))));
        // 紧贴选区外缘 4px 余量内不抖动
        assert!(!should_ignore_cursor_events(&hits, false, origin, Some((430.0 + 186.0, 200.0 + 40.0))));
        // 透明空白左侧 [0..184] 必须穿透回桌面
        assert!(should_ignore_cursor_events(&hits, false, origin, Some((430.0 + 40.0, 200.0 + 40.0))));
        // 透明空白底部超出工具条的区域也穿透回桌面
        assert!(should_ignore_cursor_events(&hits, false, origin, Some((430.0 + 40.0, 200.0 + 260.0))));
        // 正在拖拽标注（pointer_lock=true）时即使划到选区外也不得穿透，保证释放事件不丢失
        assert!(!should_ignore_cursor_events(&hits, true, origin, Some((430.0 + 40.0, 200.0 + 40.0))));
        // 无 hit_rects 或取不到光标坐标时保守关闭穿透
        assert!(!should_ignore_cursor_events(&[], false, origin, Some((470.0, 240.0))));
        assert!(!should_ignore_cursor_events(&hits, false, origin, None));
    }

    #[test]
    fn compute_capture_window_frame_supports_negative_and_offset_external_monitors() {
        // [R4-P1-1] screen_bounds 统一遵循 (left, top, right, bottom) 契约：
        // 1) 左侧负坐标副屏 (-1920, 0, 0, 1080)：right=0 不得被当成 sw=0 导致选区塌缩成 1px
        let left_bounds = Some((-1920.0, 0.0, 0.0, 1080.0));
        let left_center = compute_capture_window_frame(-1200.0, 200.0, 200.0, 80.0, left_bounds);
        assert_eq!(left_center.image.w, 200.0);
        assert_eq!(left_center.image.h, 80.0);
        assert_eq!(left_center.win.win_w, TOOLBAR_MIN_WIDTH);
        assert!(left_center.win.win_x >= -1920.0);
        assert!(left_center.win.win_x + left_center.win.win_w <= 0.0);
        assert_eq!(left_center.win.win_x + left_center.image.x, -1200.0);

        let left_right_edge = compute_capture_window_frame(-150.0, 200.0, 120.0, 60.0, left_bounds);
        assert_eq!(left_right_edge.win.win_x + left_right_edge.win.win_w, 0.0);
        assert_eq!(left_right_edge.win.win_x + left_right_edge.image.x, -150.0);

        // 2) 上方负坐标副屏 (0, -1440, 2560, 0)：bottom=0 不得把 sh 夹成 1px，贴底时工具条向上翻转
        let top_bounds = Some((0.0, -1440.0, 2560.0, 0.0));
        let top_bottom_edge = compute_capture_window_frame(400.0, -320.0, 500.0, 300.0, top_bounds);
        assert_eq!(top_bottom_edge.image.w, 500.0);
        assert_eq!(top_bottom_edge.image.h, 300.0);
        assert!(top_bottom_edge.image.y >= TOOLBAR_RESERVE);
        assert!(top_bottom_edge.win.win_y < -320.0);
        assert_eq!(top_bottom_edge.win.win_y + top_bottom_edge.image.y, -320.0);
        assert!(top_bottom_edge.win.win_y + top_bottom_edge.win.win_h <= 0.0);

        // 3) 右侧正偏移副屏 (1440, 0, 3360, 1080)：右边界是 3360 而非 sx+sw=4800
        let right_bounds = Some((1440.0, 0.0, 3360.0, 1080.0));
        let right_edge = compute_capture_window_frame(3240.0, 200.0, 100.0, 80.0, right_bounds);
        assert_eq!(right_edge.win.win_x + right_edge.win.win_w, 3360.0);
        assert_eq!(right_edge.win.win_x + right_edge.image.x, 3240.0);

        // 4) 下方正偏移副屏 (0, 900, 1920, 1980)：贴底选区工具条必须翻到上方且不超过 1980
        let bottom_bounds = Some((0.0, 900.0, 1920.0, 1980.0));
        let bottom_edge = compute_capture_window_frame(300.0, 1660.0, 400.0, 300.0, bottom_bounds);
        assert!(bottom_edge.image.y >= TOOLBAR_RESERVE);
        assert_eq!(bottom_edge.win.win_y + bottom_edge.image.y, 1660.0);
        assert!(bottom_edge.win.win_y + bottom_edge.win.win_h <= 1980.0);

        // 5) screen_bounds=None 兜底在正大坐标与负坐标下同样遵循 (left, top, right, bottom)
        let none_bounds = compute_capture_window_frame(3200.0, -800.0, 240.0, 90.0, None);
        assert_eq!(none_bounds.image.w, 240.0);
        assert_eq!(none_bounds.image.h, 90.0);
        assert_eq!(none_bounds.win.win_x + none_bounds.image.x, 3200.0);
        assert_eq!(none_bounds.win.win_y + none_bounds.image.y, -800.0);
    }

    #[test]
    fn actual_win_origin_sync_fixes_menu_bar_clamped_passthrough_and_rejects_stale_seq() {
        // [R4-P2-2] 贴顶菜单栏下框选请求 y=8，AppKit 夹紧到菜单栏底边 y=30
        let hits = vec![
            HitRect { x: 190.0, y: 0.0, w: 200.0, h: 40.0 },
            HitRect { x: 0.0, y: 48.0, w: 580.0, h: 44.0 },
        ];
        let mut slot = CaptureSnapshot {
            win_origin: Some((200.0, 8.0)),
            hit_rects: hits.clone(),
            ..Default::default()
        };

        // 校准前使用请求坐标 (200, 8)：光标落在实际工具条下半部 (350, 112) 被误算成 ly=104 > 98 -> 错误穿透
        assert!(should_ignore_cursor_events(&slot.hit_rects, false, slot.win_origin, Some((350.0, 112.0))));

        // 同步真实窗口原点 (200, 30) 后：工具条实际位于全局 y=78..122，(350, 112) 精确命中，透明区 (240, 50) 仍穿透
        assert!(apply_actual_win_origin(&mut slot, 5, 5, (200.0, 30.0)));
        assert_eq!(slot.win_origin, Some((200.0, 30.0)));
        assert!(!should_ignore_cursor_events(&slot.hit_rects, false, slot.win_origin, Some((350.0, 112.0))));
        assert!(should_ignore_cursor_events(&slot.hit_rects, false, slot.win_origin, Some((240.0, 50.0))));

        // 过期轮询代次或非有限坐标不得覆盖现有原点
        assert!(!apply_actual_win_origin(&mut slot, 6, 5, (999.0, 999.0)));
        assert!(!apply_actual_win_origin(&mut slot, 6, 6, (f64::NAN, 30.0)));
        assert_eq!(slot.win_origin, Some((200.0, 30.0)));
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
    fn real_ocr_large_full_window_canvases_recover_all_lines_without_drops_or_duplicates() {
        // 回归测试：
        // 1) 2560×1440 / 3840×2160 带四边深色窗口边框（不可裁边）的全窗口截图，验证内容感知分带找回全部正文且无重复、
        //    同时校验每行像素坐标 (x/y/w/h)、逐词框 (words) 与底色/字色 (bg/fg) 映射精确；
        // 2) [P1-1] 1400×160 扁长低像素（0.224MP <= 0.25MP 且 w > 1280）日文截图，验证第三遍自动语言识别不会因冲突被跳过。
        let Some(_binary) = real_sidecar() else {
            return;
        };
        if Command::new("swift").arg("--version").output().map(|o| !o.status.success()).unwrap_or(true) {
            return;
        }
        let zh_fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ocr-zh-paragraph.png");
        assert!(zh_fixture.exists());

        let en_big = temp_png("large-en-2560x1440");
        let zh_4k = temp_png("large-zh-3840x2160");
        let ja_strip = temp_png("wide-short-ja-1400x160");
        let gen_script = temp_png("gen-large").with_extension("swift");
        let _g1 = TempFileGuard(en_big.clone());
        let _g2 = TempFileGuard(zh_4k.clone());
        let _g3 = TempFileGuard(ja_strip.clone());
        let _g4 = TempFileGuard(gen_script.clone());

        let swift_gen = r#"
import AppKit
import CoreGraphics
import CoreText
import Foundation
import ImageIO
import UniformTypeIdentifiers

let args = CommandLine.arguments
let enOut = args[1]
let zhIn = args[2]
let zhOut = args[3]
let jaOut = args[4]

func savePNG(_ cg: CGImage, to path: String) -> Bool {
    guard let dest = CGImageDestinationCreateWithURL(URL(fileURLWithPath: path) as CFURL, UTType.png.identifier as CFString, 1, nil) else { return false }
    CGImageDestinationAddImage(dest, cg, nil)
    return CGImageDestinationFinalize(dest)
}

let space = CGColorSpace(name: CGColorSpace.sRGB)!

// 1) 2560×1440 带深色窗框 + 14 行 17px 清晰英文列表（CoreGraphics 基线 y = 1220 - idx * 38 → 顶左 y ≈ 203 + idx * 38）
let ctx1 = CGContext(data: nil, width: 2560, height: 1440, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                     bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue)!
ctx1.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
ctx1.fill(CGRect(x: 0, y: 0, width: 2560, height: 1440))
ctx1.setFillColor(red: 0.14, green: 0.15, blue: 0.18, alpha: 1)
ctx1.fill(CGRect(x: 0, y: 1380, width: 2560, height: 60))
ctx1.fill(CGRect(x: 0, y: 0, width: 2560, height: 48))
ctx1.fill(CGRect(x: 0, y: 0, width: 260, height: 1440))
ctx1.fill(CGRect(x: 2480, y: 0, width: 80, height: 1440))

let sampleLines = [
    "Thanks, that helps. Here are ideas tailored to two girls, 6 and 14.",
    "A LEGO Friends set, or a building set with a story like a bakery or treehouse",
    "A unicorn, dinosaur, or animal plush she can pick out herself",
    "A craft kit like bead jewelry, a sticker-by-number set, or a painting kit",
    "A play kitchen accessory set or a toy doctor kit, if she likes pretend play",
    "A picture book series or an early chapter book, such as the Princess in Black",
    "A kids camera, which many girls this age love to bring on family trips",
    "A gift card for a favorite store, app, or game, which teens usually appreciate",
    "Wireless earbuds or a small Bluetooth speaker for studying in her bedroom",
    "A drawing or art kit, like a good sketchbook set, alcohol markers, or watercolor",
    "A beginner guitar, ukulele, or a journal with a nice textured fabric cover",
    "A novel series she is into, or a popular book she has not read yet",
    "A board game you can all play together, like Ticket to Ride or Codenames",
    "If you let me know what each of them is into, I can narrow these down further.",
]
let font = CTFontCreateWithName("Helvetica" as CFString, 17, nil)
for (idx, text) in sampleLines.enumerated() {
    let attr = NSAttributedString(string: text, attributes: [
        .font: font,
        .foregroundColor: NSColor(calibratedWhite: 0.12, alpha: 1),
    ])
    let ctLine = CTLineCreateWithAttributedString(attr)
    ctx1.textPosition = CGPoint(x: 420, y: 1220 - CGFloat(idx) * 38)
    CTLineDraw(ctLine, ctx1)
}
guard let cg1 = ctx1.makeImage(), savePNG(cg1, to: enOut) else { exit(2) }

// 2) 3840×2160 带深色窗框 + 真实中文段落夹具（左上角在顶左坐标 (1500, 2160 - 900 - zhH)）
guard let src = CGImageSourceCreateWithURL(URL(fileURLWithPath: zhIn) as CFURL, nil),
      let zhCG = CGImageSourceCreateImageAtIndex(src, 0, nil) else { exit(3) }
let ctx2 = CGContext(data: nil, width: 3840, height: 2160, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                     bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue)!
ctx2.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
ctx2.fill(CGRect(x: 0, y: 0, width: 3840, height: 2160))
ctx2.setFillColor(red: 0.14, green: 0.15, blue: 0.18, alpha: 1)
ctx2.fill(CGRect(x: 0, y: 2080, width: 3840, height: 80))
ctx2.fill(CGRect(x: 0, y: 0, width: 3840, height: 64))
ctx2.fill(CGRect(x: 0, y: 0, width: 340, height: 2160))
ctx2.fill(CGRect(x: 3740, y: 0, width: 100, height: 2160))
ctx2.draw(zhCG, in: CGRect(x: 1500, y: 900, width: zhCG.width, height: zhCG.height))
guard let cg2 = ctx2.makeImage(), savePNG(cg2, to: zhOut) else { exit(4) }

// 3) [P1-1] 1400×160 扁长低像素（0.224MP <= 0.25MP 且 w > 1280）日文截图（含左右深边阻止裁边回小图）
let ctx3 = CGContext(data: nil, width: 1400, height: 160, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                     bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue)!
ctx3.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
ctx3.fill(CGRect(x: 0, y: 0, width: 1400, height: 160))
ctx3.setFillColor(red: 0.2, green: 0.2, blue: 0.22, alpha: 1)
ctx3.fill(CGRect(x: 0, y: 0, width: 12, height: 160))
ctx3.fill(CGRect(x: 1388, y: 0, width: 12, height: 160))
let jaFont = CTFontCreateWithName("HiraginoSans-W3" as CFString, 26, nil)
let jaAttr = NSAttributedString(string: "通知設定とプライバシーを自動的に保存します", attributes: [
    .font: jaFont,
    .foregroundColor: NSColor(calibratedWhite: 0.1, alpha: 1),
])
ctx3.textPosition = CGPoint(x: 160, y: 70)
CTLineDraw(CTLineCreateWithAttributedString(jaAttr), ctx3)
guard let cg3 = ctx3.makeImage(), savePNG(cg3, to: jaOut) else { exit(5) }
"#;
        std::fs::write(&gen_script, swift_gen).expect("写测试图生成脚本");
        let status = Command::new("swift")
            .arg(&gen_script)
            .arg(&en_big)
            .arg(&zh_fixture)
            .arg(&zh_4k)
            .arg(&ja_strip)
            .status()
            .expect("运行 swift 生成大图");
        assert!(status.success(), "生成 2K/4K/扁长日文合成测试图失败");

        // 1) 验收 2560×1440 英文 14 行全部找回、无重复、坐标/词框/底色字色精确
        let en_lines = run_ocr(&en_big).expect("2560×1440 英文大图 OCR");
        let en_text = joined(&en_lines);
        let en_needles = [
            "tailored to two girls",
            "LEGO Friends",
            "animal plush",
            "sticker-by-number",
            "pretend play",
            "Princess in Black",
            "kids camera",
            "favorite store",
            "Bluetooth speaker",
            "alcohol markers",
            "beginner guitar",
            "novel series",
            "Ticket to Ride",
            "narrow these down",
        ];
        for (idx, needle) in en_needles.iter().enumerate() {
            let matches: Vec<&OcrLine> = en_lines.iter().filter(|l| l.text.contains(needle)).collect();
            assert_eq!(matches.len(), 1, "2560×1440 英文大图「{needle}」应恰好命中 1 次（实际 {}）：\n{en_text}", matches.len());
            let line = matches[0];
            let expected_y = 204.0 + (idx as f64) * 38.0;
            assert!(
                (line.x - 420.0).abs() <= 18.0 && (line.y - expected_y).abs() <= 18.0 && line.w >= 380.0 && line.h >= 12.0 && line.h <= 32.0,
                "第 {idx} 行「{needle}」映射坐标偏移过大：actual=({:.1},{:.1},{:.1}x{:.1}) expected≈(420,{expected_y:.1})",
                line.x, line.y, line.w, line.h
            );
            assert!(line.words.len() >= 6, "第 {idx} 行逐词框缺失：{}", line.words.len());
            let total_word_w: f64 = line.words.iter().map(|w| w.w).sum();
            assert!(total_word_w >= line.w * 0.45 && total_word_w <= line.w * 1.25, "第 {idx} 行逐词框宽与行宽失配：{total_word_w:.1} vs {:.1}", line.w);
            assert!(line.bg.as_deref().is_some_and(|bg| bg.len() == 3 && bg[0] > 235.0), "第 {idx} 行底色应接近纯白：{:?}", line.bg);
            assert!(line.fg.as_deref().is_some_and(|fg| fg.len() == 3 && fg[0] < 90.0), "第 {idx} 行字色应为深色：{:?}", line.fg);
        }

        // 2) 验收 3840×2160 4K 中文段落全部找回、无重复且落位在贴图区间内
        let zh_lines = run_ocr(&zh_4k).expect("3840×2160 中文大图 OCR");
        let zh_text = joined(&zh_lines);
        let (_, zh_h) = png_size(&zh_fixture).expect("中文夹具尺寸");
        let zh_top_y = 2160.0 - 900.0 - f64::from(zh_h);
        assert!(zh_lines.len() >= 9 && zh_lines.len() <= 13, "4K 中文大图应读出全部 10 行左右且不重复，实际 {} 行：\n{zh_text}", zh_lines.len());
        for needle in ["截屏翻", "可以翻译", "任何内容", "保护你的", "钥匙串", "按下快捷", "复制粘", "首次使用"] {
            let matches: Vec<&OcrLine> = zh_lines.iter().filter(|l| l.text.contains(needle)).collect();
            assert_eq!(matches.len(), 1, "4K 中文大图「{needle}」应恰好命中 1 次（实际 {}）：\n{zh_text}", matches.len());
            let line = matches[0];
            assert!(
                line.x >= 1480.0 && line.x <= 2200.0 && line.y >= zh_top_y - 20.0 && line.y <= zh_top_y + f64::from(zh_h) + 20.0,
                "4K 中文「{needle}」坐标偏离贴图区域：({:.1},{:.1})",
                line.x, line.y
            );
        }

        // 3) [P1-1] 验收 1400×160 扁长低像素日文截图仍正确执行第三遍自动语言识别
        let ja_lines = run_ocr(&ja_strip).expect("1400×160 日文扁长图 OCR");
        let ja_text = joined(&ja_lines);
        assert!(
            ja_text.contains("プライバシー") || ja_text.contains("保存します"),
            "[P1-1] 1400×160 扁长日文选区必须正常跑完第三遍自动语言识别：\n{ja_text}"
        );
    }

    #[test]
    fn real_ocr_qc_adversarial_canvases_zero_regression_and_full_recall() {
        // 针对外部 QC 评审报告指出的全部 4 类实机对抗场景建立真 Vision 回归门禁：
        // 1) [P0-1] 3840×2160 全宽无纵缝 18px 28 行英文文档（须 28/28 召回，绝不再暴跌到 6/28）；
        // 2) [P1-2] 3840×780 宽矮无纵缝 15px 10 行中文文档（须 10/10 召回，阶段一为空时绝不锁死英文）；
        // 3) [P1-3] 2560×1440 上 16 行紧排 13px（约 265×256）方形英文卡片（须 16/16 召回，不被配图过滤误删）；
        // 4) [P1-1] 1100×750（<=1280×820）含 6 行英文 + 6 条迷你柱状图/波形条的小图（须恰好 6 行、0 乱码、`rescued=0`）。
        let Some(binary) = real_sidecar() else {
            return;
        };
        if Command::new("swift").arg("--version").output().map(|o| !o.status.success()).unwrap_or(true) {
            return;
        }
        let fw_4k_en = temp_png("qc-fw-3840x2160-18px");
        let wide_zh = temp_png("qc-wide-3840x780-zh-15px");
        let dense_card = temp_png("qc-stage2-265x256-drop");
        let small_charts = temp_png("qc-small-1100x750-charts");
        let en_banner_zh_card = temp_png("qc-en-banner-zh-card");
        let gen_script = temp_png("gen-qc-adv").with_extension("swift");
        let _g1 = TempFileGuard(fw_4k_en.clone());
        let _g2 = TempFileGuard(wide_zh.clone());
        let _g3 = TempFileGuard(dense_card.clone());
        let _g4 = TempFileGuard(small_charts.clone());
        let _g5 = TempFileGuard(en_banner_zh_card.clone());
        let _g6 = TempFileGuard(gen_script.clone());

        let swift_gen = r#"
import AppKit
import CoreGraphics
import CoreText
import Foundation
import ImageIO
import UniformTypeIdentifiers

let args = CommandLine.arguments
let fwEnOut = args[1]
let wideZhOut = args[2]
let denseOut = args[3]
let smallChartsOut = args[4]
let enBannerZhOut = args[5]

func savePNG(_ cg: CGImage, to path: String) -> Bool {
    guard let dest = CGImageDestinationCreateWithURL(URL(fileURLWithPath: path) as CFURL, UTType.png.identifier as CFString, 1, nil) else { return false }
    CGImageDestinationAddImage(dest, cg, nil)
    return CGImageDestinationFinalize(dest)
}

func makeCtx(_ w: Int, _ h: Int) -> CGContext {
    let space = CGColorSpace(name: CGColorSpace.sRGB)!
    let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: 0, space: space,
                        bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue)!
    ctx.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
    ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
    return ctx
}

func drawText(_ ctx: CGContext, _ text: String, x: CGFloat, y: CGFloat, fontName: String, size: CGFloat) {
    let font = CTFontCreateWithName(fontName as CFString, size, nil)
    let attr = NSAttributedString(string: text, attributes: [
        .font: font,
        .foregroundColor: NSColor(calibratedWhite: 0.1, alpha: 1),
    ])
    ctx.textPosition = CGPoint(x: x, y: y)
    CTLineDraw(CTLineCreateWithAttributedString(attr), ctx)
}

func drawCornerMarks(_ ctx: CGContext, w: Int, h: Int) {
    ctx.setFillColor(red: 0.2, green: 0.2, blue: 0.25, alpha: 1)
    ctx.fill(CGRect(x: 4, y: 4, width: 12, height: 12))
    ctx.fill(CGRect(x: w - 16, y: 4, width: 12, height: 12))
    ctx.fill(CGRect(x: 4, y: h - 16, width: 12, height: 12))
    ctx.fill(CGRect(x: w - 16, y: h - 16, width: 12, height: 12))
}

// 1) [P0-1] 3840×2160 全宽无纵缝 18px 28 行英文
let c1 = makeCtx(3840, 2160)
drawCornerMarks(c1, w: 3840, h: 2160)
for i in 0..<28 {
    let tag = String(format: "FWLINE%02d", i + 1)
    let text = "\(tag): Complete full-width release verification documentation explaining how SENSE translates wide desktop captures cleanly without losing middle columns or dropping full rows across high-resolution screens."
    drawText(c1, text, x: 80, y: CGFloat(2040 - i * 70), fontName: "Helvetica", size: 18)
}
guard let img1 = c1.makeImage(), savePNG(img1, to: fwEnOut) else { exit(2) }

// 2) [P1-2] 3840×780 宽矮无纵缝 15px 10 行中文
let c2 = makeCtx(3840, 780)
drawCornerMarks(c2, w: 3840, h: 780)
let zhRows = [
    "第一行中文宽屏验证：全宽矮图截屏翻译必须完整识别左右两端文字而不丢失任何内容，同时支持多语言自动判别与精准排版覆盖显示。",
    "第二行中文宽屏验证：即使阶段一整图识别因为超高宽高比返回空列表，阶段二也绝不能锁死英文语种过滤而删掉全部中文识别结果。",
    "第三行中文宽屏验证：对于超过一千八百像素宽的多行未覆盖区块，应自动拆分为带重叠区的水平瓦片并行识别后再做无重复跨缝拼接。",
    "第四行中文宽屏验证：本机离线识别不上传任何屏幕画面，所有网络请求仅由后台程序发起，严格遵守钥匙串密钥隔离与零云端成本约束。",
    "第五行中文宽屏验证：当模型把本应翻译的正文原样照抄返回时，系统会先针对漏翻区块定向补问一次，仍失败则以虚线和底部提示明示。",
    "第六行中文宽屏验证：大屏全窗截屏时悬浮工具条停靠在画面底部中央，告警提示条会自动上移避开工具条与展开后的标注属性子栏。",
    "第七行中文宽屏验证：窄栏缝切分边界严格夹紧在真实空白栏缝内部，不会因为固定重叠宽度切入邻栏正文而造成切边残片误删问题。",
    "第八行中文宽屏验证：像素扫描归档时立即丢弃单行噪点碎块，避免上半屏高纹理配图提前耗尽集群上限导致下半屏清晰正文补救失明。",
    "第九行中文宽屏验证：透明通道图片在像素缓存和放大画布上统一使用中性灰底合成，确保透明底黑字和透明底白字都能保持高对比度。",
    "第十行中文宽屏验证：所有自动化回归用例与新旧二进制对抗压测均在本机实跑通过，保证全宽屏与小图图表场景的召回率单调不倒退。",
]
for (i, text) in zhRows.enumerated() {
    drawText(c2, text, x: 80, y: CGFloat(700 - i * 68), fontName: "PingFangSC-Regular", size: 15)
}
guard let img2 = c2.makeImage(), savePNG(img2, to: wideZhOut) else { exit(3) }

// 3) [P1-3] 2560×1440 上顶部横幅 + 中部 16 行紧排 13px（约 265×256）方形英文卡片
let c3 = makeCtx(2560, 1440)
drawCornerMarks(c3, w: 2560, h: 1440)
drawText(c3, "TOP BANNER SUMMARY HEADER FOR DASHBOARD", x: 100, y: 1320, fontName: "Helvetica-Bold", size: 28)
for i in 0..<16 {
    let tag = String(format: "CARDROW%02d", i + 1)
    drawText(c3, "\(tag) dense card item note", x: 960, y: CGFloat(820 - i * 16), fontName: "Helvetica", size: 13)
}
guard let img3 = c3.makeImage(), savePNG(img3, to: denseOut) else { exit(4) }

// 4) [P1-1] 1100×750（<=1280×820）小图：6 行英文 + 6 条迷你柱状图/波形条
let c4 = makeCtx(1100, 750)
let smallRows = [
    "SMALL01: Monthly active users increased steadily",
    "SMALL02: Checkout conversion improved this week",
    "SMALL03: Average response latency stayed low",
    "SMALL04: Customer retention remained above target",
    "SMALL05: Inventory turnover reached seasonal peak",
    "SMALL06: Quality score passed weekly audit check",
]
for (i, text) in smallRows.enumerated() {
    drawText(c4, text, x: 40, y: CGFloat(660 - i * 105), fontName: "Helvetica", size: 18)
    // 迷你柱状图/波形条（紧邻右侧，旧版阶段二无条件跑小图时会幻觉成 allahbbhbb.../kullullll）
    c4.setFillColor(red: 0.15, green: 0.35, blue: 0.72, alpha: 1)
    for b in 0..<28 {
        let bh = 6 + ((b * 13 + i * 7) % 24)
        c4.fill(CGRect(x: 680 + b * 11, y: 654 - i * 105, width: 5, height: bh))
    }
}
guard let img4 = c4.makeImage(), savePNG(img4, to: smallChartsOut) else { exit(5) }

// 5) [R2-P1-3] 2560×1440 上顶部英文大标题 + 中部 12 行紧排 13px 中文卡片（验证阶段一命中英文标题后，阶段二绝不锁死英文删光中文）
let c5 = makeCtx(2560, 1440)
drawCornerMarks(c5, w: 2560, h: 1440)
drawText(c5, "GITHUB RELEASE DASHBOARD 2026-11-27", x: 100, y: 1320, fontName: "Helvetica-Bold", size: 28)
let zhCardRows = [
    "卡片第一条：截屏翻译核心模块验收通过",
    "卡片第二条：全宽四千像素单栏无漏行",
    "卡片第三条：宽矮选区双语择优不锁死",
    "卡片第四条：密集多行段落按行谷安全拆切",
    "卡片第五条：小图图表零误识且零额外耗时",
    "卡片第六条：透明底黑白字统一中性灰合成",
    "卡片第七条：跨瓦片短尾不再被重叠去重吞掉",
    "卡片第八条：大屏底部告警条自动避让工具条",
    "卡片第九条：窄栏缝重叠严格夹紧在空白内",
    "卡片第十条：六千像素视网膜整图零拷贝直返",
    "卡片第十一条：代码与自然语言双边判据精确",
    "卡片第十二条：本地自动化回归套件全量绿灯",
]
for (i, text) in zhCardRows.enumerated() {
    drawText(c5, text, x: 960, y: CGFloat(820 - i * 18), fontName: "PingFangSC-Regular", size: 13)
}
guard let img5 = c5.makeImage(), savePNG(img5, to: enBannerZhOut) else { exit(6) }
"#;
        std::fs::write(&gen_script, swift_gen).expect("写 QC 对抗图生成脚本");
        let status = Command::new("swift")
            .arg(&gen_script)
            .arg(&fw_4k_en)
            .arg(&wide_zh)
            .arg(&dense_card)
            .arg(&small_charts)
            .arg(&en_banner_zh_card)
            .status()
            .expect("运行 swift 生成 QC 对抗图");
        assert!(status.success(), "生成 QC 对抗测试图失败");

        // 1) [P0-1] 3840×2160 全宽 28 行英文必须 28/28 找回
        let fw_lines = run_ocr(&fw_4k_en).expect("4K 全宽英文 OCR");
        let fw_text = joined(&fw_lines);
        for i in 1..=28 {
            let tag = format!("FWLINE{i:02}");
            assert!(
                fw_text.contains(&tag),
                "[P0-1] 4K 全宽单栏漏行「{tag}」（共 {} 行）：\n{fw_text}",
                fw_lines.len()
            );
        }

        // 2) [P1-2] 3840×780 宽矮中文 10 行必须全部找回且无乱序丢行
        let wide_zh_lines = run_ocr(&wide_zh).expect("3840×780 宽矮中文 OCR");
        let wide_zh_text = joined(&wide_zh_lines);
        for needle in ["第一行中文", "第二行中文", "第三行中文", "第四行中文", "第五行中文", "第六行中文", "第七行中文", "第八行中文", "第九行中文", "第十行中文"] {
            assert!(
                wide_zh_text.contains(needle),
                "[P1-2] 3840×780 宽矮中文漏行「{needle}」（共 {} 行）：\n{wide_zh_text}",
                wide_zh_lines.len()
            );
        }

        // 3) [P1-3] 2560×1440 上 16 行紧排 265×256 方形英文卡片必须全部找回
        let dense_lines = run_ocr(&dense_card).expect("265×256 密集卡片 OCR");
        let dense_text = joined(&dense_lines);
        for i in 1..=16 {
            let tag = format!("CARDROW{i:02}");
            assert!(
                dense_text.contains(&tag),
                "[P1-3] 265×256 密集卡片漏行「{tag}」（共 {} 行）：\n{dense_text}",
                dense_lines.len()
            );
        }

        // 4) [P1-1] 1100×750 含迷你柱状图的小图必须恰好 6 行、0 乱码且 trace 里 rescued=0
        let out = Command::new(&binary)
            .arg(&small_charts)
            .env("SENSE_OCR_TRACE", "1")
            .output()
            .expect("运行带 trace 的小图 OCR");
        assert!(out.status.success(), "小图 OCR 执行失败");
        let trace = String::from_utf8_lossy(&out.stderr);
        assert!(
            trace.contains("regions=1 rescued=0"),
            "[P1-1] <=1280×820 小图绝不能跑阶段二补救，实际 trace: {trace}"
        );
        let small_lines: Vec<OcrLine> = serde_json::from_slice(&out.stdout).expect("解析小图 OCR JSON");
        let small_text = joined(&small_lines);
        assert_eq!(
            small_lines.len(),
            6,
            "[P1-1] 小图含 6 条柱状图只能识出 6 行正文、0 条图表乱码，实际 {} 行：\n{small_text}",
            small_lines.len()
        );
        for i in 1..=6 {
            let tag = format!("SMALL{i:02}");
            assert!(small_text.contains(&tag), "[P1-1] 小图正文漏行「{tag}」：\n{small_text}");
        }

        // 5) [R2-P1-3] 顶部英文大标题 + 12 行紧排 13px 中文卡片：全部 12 行中文必须完整救回，绝不因阶段一识出英文标题而锁死英文删光中文
        let mixed_card_lines = run_ocr(&en_banner_zh_card).expect("英文顶栏+中文卡片 OCR");
        let mixed_card_text = joined(&mixed_card_lines);
        assert!(mixed_card_text.contains("GITHUB"), "[R2-P1-3] 顶部英文标题应保留：\n{mixed_card_text}");
        for needle in ["卡片第一条", "卡片第四条", "卡片第七条", "卡片第十条", "卡片第十二条"] {
            assert!(
                mixed_card_text.contains(needle),
                "[R2-P1-3] 顶部英文标题不得锁死阶段二删光下方中文「{needle}」（共 {} 行）：\n{mixed_card_text}",
                mixed_card_lines.len()
            );
        }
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
    fn real_ocr_r2_qc_sigbus_false_kill_mixed_thai_and_small_transparent() {
        let Some(binary) = real_sidecar() else {
            return;
        };
        if Command::new("swift").arg("--version").output().map(|o| !o.status.success()).unwrap_or(true) {
            return;
        }
        let page2k = temp_png("r2-page-2560x1440");
        let page4k = temp_png("r2-page-3840x2160");
        let multi_real = temp_png("r2-multi-1500x1400-real");
        let mixed_zh_th = temp_png("r2-mixed-en-zh-th-2560x1440");
        let small_trans = temp_png("r2-small-transparent-800x400-bw");
        let gen_script = temp_png("gen-r2-qc").with_extension("swift");
        let _g1 = TempFileGuard(page2k.clone());
        let _g2 = TempFileGuard(page4k.clone());
        let _g3 = TempFileGuard(multi_real.clone());
        let _g4 = TempFileGuard(mixed_zh_th.clone());
        let _g5 = TempFileGuard(small_trans.clone());
        let _g6 = TempFileGuard(gen_script.clone());

        let swift_gen = r#"
import Foundation
import CoreGraphics
import CoreText
import ImageIO
import UniformTypeIdentifiers

let args = CommandLine.arguments
let out2k = args[1]
let out4k = args[2]
let outMulti = args[3]
let outZhTh = args[4]
let outSmallTrans = args[5]

func makeCtx(_ w: Int, _ h: Int, transparent: Bool = false) -> CGContext {
    let space = CGColorSpace(name: CGColorSpace.sRGB)!
    let alpha: CGImageAlphaInfo = transparent ? .premultipliedLast : .noneSkipLast
    let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4, space: space, bitmapInfo: alpha.rawValue | CGBitmapInfo.byteOrder32Big.rawValue)!
    if transparent {
        ctx.clear(CGRect(x: 0, y: 0, width: w, height: h))
    } else {
        ctx.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
        ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
    }
    return ctx
}

func drawText(_ ctx: CGContext, _ text: String, x: CGFloat, y: CGFloat, fontName: String, size: CGFloat, r: CGFloat = 0.08, g: CGFloat = 0.08, b: CGFloat = 0.08) {
    let font = CTFontCreateWithName(fontName as CFString, size, nil)
    let color = CGColor(srgbRed: r, green: g, blue: b, alpha: 1)
    let attr = NSAttributedString(string: text, attributes: [
        NSAttributedString.Key(kCTFontAttributeName as String): font,
        NSAttributedString.Key(kCTForegroundColorAttributeName as String): color,
    ])
    let line = CTLineCreateWithAttributedString(attr)
    ctx.textPosition = CGPoint(x: x, y: y)
    CTLineDraw(line, ctx)
}

func savePNG(_ img: CGImage, to path: String) -> Bool {
    guard let dest = CGImageDestinationCreateWithURL(URL(fileURLWithPath: path) as CFURL, UTType.png.identifier as CFString, 1, nil) else { return false }
    CGImageDestinationAddImage(dest, img, nil)
    return CGImageDestinationFinalize(dest)
}

// 1) 2560×1440 页对齐图，右底放清晰文字验证 --capture 选区 (1783,885,777,555) 零 SIGBUS
let c2k = makeCtx(2560, 1440)
drawText(c2k, "RIGHT_BOTTOM_2K_OK: Page-aligned capture works cleanly", x: 1820, y: 260, fontName: "Helvetica", size: 22)
guard let i2k = c2k.makeImage(), savePNG(i2k, to: out2k) else { exit(2) }

// 2) 3840×2160 页对齐图，右底放清晰文字验证 --capture 小/大右底选区均零 SIGBUS
let c4k = makeCtx(3840, 2160)
drawText(c4k, "RIGHT_BOTTOM_4K_OK: No CoreImage SurfaceApplyPlaneBlock SIGBUS", x: 3100, y: 260, fontName: "Helvetica", size: 22)
drawText(c4k, "LARGE_4K_RB_OK: Full right-bottom large selection passes", x: 2300, y: 600, fontName: "Helvetica", size: 24)
guard let i4k = c4k.makeImage(), savePNG(i4k, to: out4k) else { exit(3) }

// 3) [R2-P1-2] 1500×1400 多区清晰文字图：所有 9 条曾被 isLikelyGibberishRescue 误杀的真实文字必须 100% 保留
let cMulti = makeCtx(1500, 1400)
let realLines = [
    "bilibili.com",
    "1111 1111 1111",
    "ID: 1111111111",
    "load_all_data",
    "Hallelujah",
    "Oh, Hallelujah!",
    "Ballladung",
    "Alındı, halloldu",
    "Adalı halı buldu",
    "Regular heading line one for verification",
    "Regular heading line two for verification",
]
for (idx, line) in realLines.enumerated() {
    drawText(cMulti, line, x: 80, y: CGFloat(1280 - idx * 110), fontName: "Helvetica", size: 24)
}
guard let iMulti = cMulti.makeImage(), savePNG(iMulti, to: outMulti) else { exit(4) }

// 4) [R2-P2-3] 2560×1440 上英文顶栏 + 1 行中文 + 11 行泰文 13px 卡片：不得因 1 行中文锁死丢光泰文
let cZhTh = makeCtx(2560, 1440)
drawText(cZhTh, "MULTILINGUAL RELEASE DASHBOARD", x: 100, y: 1320, fontName: "Helvetica-Bold", size: 28)
drawText(cZhTh, "第一条中文摘要说明信息", x: 960, y: 820, fontName: "PingFangSC-Regular", size: 14)
let thaiRows = [
    "การตั้งค่าระบบและเครือข่าย",
    "ความเป็นส่วนตัวและความปลอดภัย",
    "การแจ้งเตือนข้อความใหม่ทั้งหมด",
    "จัดการบัญชีผู้ใช้และรหัสผ่าน",
    "อัปเดตซอฟต์แวร์เวอร์ชันล่าสุด",
    "การสำรองข้อมูลและกู้คืนระบบ",
    "ตั้งค่าภาษาและแป้นพิมพ์หลัก",
    "ประสิทธิภาพและการใช้พลังงาน",
    "พื้นที่จัดเก็บข้อมูลบนเครื่อง",
    "การเชื่อมต่ออุปกรณ์เสริมภายนอก",
    "ตรวจสอบสถานะการทำงานทั้งหมด",
]
for (i, t) in thaiRows.enumerated() {
    drawText(cZhTh, t, x: 960, y: CGFloat(796 - i * 20), fontName: "Thonburi", size: 14)
}
guard let iZhTh = cZhTh.makeImage(), savePNG(iZhTh, to: outZhTh) else { exit(5) }

// 5) [R2-P3-1] 800×400 小图透明底 PNG：同时绘制纯黑字与纯白字，必须两条全部识别
let cTr = makeCtx(800, 400, transparent: true)
drawText(cTr, "BLACK_ON_TRANSPARENT_SMALL", x: 60, y: 260, fontName: "Helvetica-Bold", size: 28, r: 0, g: 0, b: 0)
drawText(cTr, "WHITE_ON_TRANSPARENT_SMALL", x: 60, y: 120, fontName: "Helvetica-Bold", size: 28, r: 1, g: 1, b: 1)
guard let iTr = cTr.makeImage(), savePNG(iTr, to: outSmallTrans) else { exit(6) }
"#;
        std::fs::write(&gen_script, swift_gen).expect("写 Round 2 QC 回归图脚本");
        let st = Command::new("swift")
            .arg(&gen_script)
            .arg(&page2k)
            .arg(&page4k)
            .arg(&multi_real)
            .arg(&mixed_zh_th)
            .arg(&small_trans)
            .status()
            .expect("执行 swift 生成 Round 2 QC 图");
        assert!(st.success(), "生成 Round 2 QC 图失败");

        // 1) [R2-P1-1] 3 组页对齐右底 --capture 选区必须全部退出码 0（绝不 SIGBUS -10）并识别出目标行
        for (label, png, rect, needle) in [
            ("2k_rb_small", &page2k, "1783,885,777,555", "RIGHT_BOTTOM_2K_OK"),
            ("4k_rb_small", &page4k, "3063,1605,777,555", "RIGHT_BOTTOM_4K_OK"),
            ("4k_rb_large", &page4k, "2239,1259,1601,901", "LARGE_4K_RB_OK"),
        ] {
            let out = Command::new(&binary)
                .arg("--capture")
                .env("SENSE_OCR_TEST_CAPTURE_PNG", png)
                .env("SENSE_OCR_TEST_CAPTURE_RECT", rect)
                .output()
                .expect("运行 --capture 右底防 SIGBUS 测试");
            assert!(
                out.status.success(),
                "[R2-P1-1] --capture {label} ({rect}) 不得 SIGBUS，实际 status={:?} stderr={}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            );
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                stdout.contains(needle),
                "[R2-P1-1] --capture {label} 应识别「{needle}」，实际 stdout:\n{stdout}"
            );
        }

        // 2) [R2-P1-2] 1500×1400 多区图上 9 条真实高置信文字不得被误删
        let multi_lines = run_ocr(&multi_real).expect("1500×1400 多区真实文字 OCR");
        let multi_text = joined(&multi_lines);
        for needle in [
            "bilibili.com",
            "1111",
            "load_all_data",
            "Hallelujah",
            "Ballladung",
            "halloldu",
            "buldu",
        ] {
            assert!(
                multi_text.contains(needle),
                "[R2-P1-2] 多区图不得误删真实文本「{needle}」（共 {} 行）：\n{multi_text}",
                multi_lines.len()
            );
        }

        // 3) [R2-P2-3] 英文顶栏 + 1 行中文 + 11 行泰文卡片：中文与泰文均须救回
        let zh_th_lines = run_ocr(&mixed_zh_th).expect("混排中+泰卡片 OCR");
        let zh_th_text = joined(&zh_th_lines);
        let thai_chars = zh_th_text.chars().filter(|c| ('\u{0E00}'..='\u{0E7F}').contains(c)).count();
        assert!(
            zh_th_text.contains("第一条中文") && thai_chars >= 40,
            "[R2-P2-3] 混排卡片不得因 1 行中文锁死丢光泰文（thai_chars={thai_chars}，共 {} 行）：\n{zh_th_text}",
            zh_th_lines.len()
        );

        // 4) [R2-P3-1] 小图（800×400）透明底 PNG 黑字与白字均须识别
        let tr_lines = run_ocr(&small_trans).expect("小图透明底黑白字 OCR");
        let tr_text = joined(&tr_lines);
        assert!(
            tr_text.contains("BLACK_ON_TRANSPARENT") && tr_text.contains("WHITE_ON_TRANSPARENT"),
            "[R2-P3-1] 小图透明底必须同时识别黑字与白字，实际：\n{tr_text}"
        );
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
    fn real_ocr_r3_wordtable_prices_chatwords_vertical_and_local_alpha() {
        let Some(binary) = real_sidecar() else {
            return;
        };
        let wordtable = temp_png("r3-wordtable-4k");
        let prices = temp_png("r3-prices-compact");
        let chatwords = temp_png("r3-chatwords");
        let local_alpha = temp_png("r3-local-alpha-4k");
        let vertical_cjk = temp_png("r3-vertical-cjk");
        let gen_script = temp_png("gen-r3-qc").with_extension("swift");
        let _g1 = TempFileGuard(wordtable.clone());
        let _g2 = TempFileGuard(prices.clone());
        let _g3 = TempFileGuard(chatwords.clone());
        let _g4 = TempFileGuard(local_alpha.clone());
        let _g5 = TempFileGuard(vertical_cjk.clone());
        let _g6 = TempFileGuard(gen_script.clone());

        let swift_gen = r#"
import Foundation
import CoreGraphics
import CoreText
import ImageIO
import UniformTypeIdentifiers

let args = CommandLine.arguments
func makeCtx(_ w: Int, _ h: Int, alpha: Bool = false) -> CGContext {
    let space = CGColorSpace(name: CGColorSpace.sRGB)!
    let info: CGImageAlphaInfo = alpha ? .premultipliedLast : .noneSkipLast
    let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4, space: space, bitmapInfo: info.rawValue | CGBitmapInfo.byteOrder32Big.rawValue)!
    ctx.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
    ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
    return ctx
}
func drawText(_ ctx: CGContext, _ text: String, x: CGFloat, y: CGFloat, fontName: String, size: CGFloat, r: CGFloat = 0, g: CGFloat = 0, b: CGFloat = 0) {
    let font = CTFontCreateWithName(fontName as CFString, size, nil)
    let color = CGColor(srgbRed: r, green: g, blue: b, alpha: 1)
    let attr = NSAttributedString(string: text, attributes: [
        NSAttributedString.Key(kCTFontAttributeName as String): font,
        NSAttributedString.Key(kCTForegroundColorAttributeName as String): color,
    ])
    let line = CTLineCreateWithAttributedString(attr)
    ctx.textPosition = CGPoint(x: x, y: y)
    CTLineDraw(line, ctx)
}
func savePNG(_ img: CGImage, to path: String) -> Bool {
    guard let dest = CGImageDestinationCreateWithURL(URL(fileURLWithPath: path) as CFURL, UTType.png.identifier as CFString, 1, nil) else { return false }
    CGImageDestinationAddImage(dest, img, nil)
    return CGImageDestinationFinalize(dest)
}

// 1) 4K 5列×10行 13px 英文库存表（四角深灰锚点防 trimMargins 裁掉）
let wt = makeCtx(3840, 2160)
wt.setFillColor(red: 0.26, green: 0.26, blue: 0.27, alpha: 1)
for (ax, ay) in [(3, 3), (3825, 3), (3, 2145), (3825, 2145)] {
    wt.fill(CGRect(x: ax, y: ay, width: 12, height: 12))
}
drawText(wt, "Available inventory", x: 40, y: 2160 - 60, fontName: "ArialMT", size: 32)
let colors = ["Red", "Blue", "Navy", "Brown", "Black", "Green", "Yellow", "Purple", "White", "Grey"]
let nouns = ["dress", "shirt", "jacket", "skirt", "coat"]
for (r, c) in colors.enumerated() {
    for (col, noun) in nouns.enumerated() {
        let topY = CGFloat(2160 / 2 - 140 + r * 28)
        drawText(wt, "\(c) \(noun)", x: CGFloat(3840 / 2 - 260 + col * 104), y: 2160 - topY - 12, fontName: "ArialMT", size: 13)
    }
}
guard let iWt = wt.makeImage(), savePNG(iWt, to: args[1]) else { exit(2) }

// 2) 1280×920 11px 40 格报价单
let pr = makeCtx(1280, 920)
pr.setFillColor(red: 0.26, green: 0.26, blue: 0.27, alpha: 1)
for (ax, ay) in [(3, 3), (1265, 3), (3, 905), (1265, 905)] {
    pr.fill(CGRect(x: ax, y: ay, width: 12, height: 12))
}
drawText(pr, "Store pricing", x: 40, y: 920 - 55, fontName: "ArialMT", size: 30)
for row in 0..<10 {
    for col in 0..<4 {
        let amt = String(format: "%d.%02d", 130 + row * 11 + col * 7, (row * 3 + col * 11) % 100)
        let topY = CGFloat(160 + row * 46)
        drawText(pr, amt, x: CGFloat(1280 / 2 - 220 + col * 88), y: 920 - topY - 10, fontName: "ArialMT", size: 11)
    }
}
guard let iPr = pr.makeImage(), savePNG(iPr, to: args[2]) else { exit(3) }

// 3) 1320×1130 独立词列表含 Hahahahaha / Wooooooo / Hullabaloo
let cw = makeCtx(1320, 1130)
let words = ["Introduction", "Hullabaloo", "Commentary", "Hahahahaha", "Wooooooo", "Conclusion"]
for (i, w) in words.enumerated() {
    drawText(cw, w, x: 80, y: CGFloat(1000 - i * 150), fontName: "Helvetica", size: 28)
}
guard let iCw = cw.makeImage(), savePNG(iCw, to: args[3]) else { exit(4) }

// 4) 4K 局部 28px 透明条上的白字（远离四角）
let la = makeCtx(3840, 2160, alpha: true)
drawText(la, "Current availability", x: 60, y: 2160 - 70, fontName: "Helvetica", size: 28)
la.clear(CGRect(x: 60, y: 2160 - 294, width: 520, height: 28))
drawText(la, "Product returns accepted", x: 70, y: 2160 - 288, fontName: "Helvetica-Bold", size: 24, r: 1, g: 1, b: 1)
guard let iLa = la.makeImage(), savePNG(iLa, to: args[4]) else { exit(5) }

// 5) 2000×1200 真实旋转 90° 竖排坐标轴标题 + 窄侧栏：不得被可疑窄高框过滤器误删
let vc = makeCtx(2000, 1200)
vc.saveGState()
vc.translateBy(x: 120, y: 400)
vc.rotate(by: .pi / 2)
drawText(vc, "Quarterly Revenue", x: 0, y: 0, fontName: "Helvetica-Bold", size: 28)
vc.restoreGState()
for (i, nav) in ["Overview", "Analytics", "Reports", "Settings"].enumerated() {
    drawText(vc, nav, x: 260, y: CGFloat(1000 - i * 56), fontName: "Helvetica", size: 20)
}
drawText(vc, "Rotated vertical axis title should remain intact", x: 520, y: 920, fontName: "Helvetica", size: 26)
guard let iVc = vc.makeImage(), savePNG(iVc, to: args[5]) else { exit(6) }
"#;
        std::fs::write(&gen_script, swift_gen).expect("写 Round 3 QC 回归图脚本");
        let st = Command::new("swift")
            .arg(&gen_script)
            .arg(&wordtable)
            .arg(&prices)
            .arg(&chatwords)
            .arg(&local_alpha)
            .arg(&vertical_cjk)
            .status()
            .expect("执行 swift 生成 Round 3 QC 图");
        assert!(st.success(), "生成 Round 3 QC 图失败");
        let _ = binary;

        // 1) 4K 5列×10行商品表必须命中全部 50/50（含 shirt 与 coat 两列）
        let wt_lines = run_ocr(&wordtable).expect("4K 商品表 OCR");
        let wt_text = joined(&wt_lines).to_lowercase();
        let mut wt_miss = Vec::new();
        for c in ["red", "blue", "navy", "brown", "black", "green", "yellow", "purple", "white", "grey"] {
            for noun in ["dress", "shirt", "jacket", "skirt", "coat"] {
                let phrase = format!("{c} {noun}");
                if !wt_text.contains(&phrase) {
                    wt_miss.push(phrase);
                }
            }
        }
        assert!(wt_miss.is_empty(), "[HTML-P1-2] 4K 商品表漏词 {:?}（共 {} 行）", wt_miss, wt_lines.len());

        // 2) 1280×920 11px 40 格报价单必须命中 40/40
        let pr_lines = run_ocr(&prices).expect("报价单 OCR");
        let pr_text = joined(&pr_lines);
        let mut pr_miss = Vec::new();
        for row in 0..10 {
            for col in 0..4 {
                let amt = format!("{}.{:02}", 130 + row * 11 + col * 7, (row * 3 + col * 11) % 100);
                if !pr_text.contains(&amt) {
                    pr_miss.push(amt);
                }
            }
        }
        assert!(pr_miss.is_empty(), "[HTML-P2-1] 报价单漏金额 {:?}（共 {} 行）", pr_miss, pr_lines.len());

        // 3) 独立词列表不得误杀 Hahahahaha / Wooooooo / Hullabaloo
        let cw_lines = run_ocr(&chatwords).expect("独立词列表 OCR");
        let cw_text = joined(&cw_lines);
        for w in ["Hullabaloo", "Hahahahaha", "Wooooooo"] {
            assert!(cw_text.contains(w), "[HTML-P2-4] 独立词「{w}」不得被误杀，实际：\n{cw_text}");
        }

        // 4) 4K 局部透明条中的白字必须识别
        let la_lines = run_ocr(&local_alpha).expect("4K 局部透明条 OCR");
        let la_text = joined(&la_lines);
        assert!(
            la_text.contains("Current availability") && la_text.contains("Product returns accepted"),
            "[HTML-P2-5] 4K 局部透明条白字必须识别，实际：\n{la_text}"
        );

        // 5) 真实旋转 90° 竖排标题与窄侧栏必须完整保留
        let vc_lines = run_ocr(&vertical_cjk).expect("竖排旋转标题与窄侧栏 OCR");
        let vc_text = joined(&vc_lines);
        for needle in ["Quarterly", "Revenue", "Overview", "Analytics", "Reports", "Settings"] {
            assert!(
                vc_text.contains(needle),
                "[HTML-P1-2] 真实竖排旋转标题/窄侧栏「{needle}」不得丢失，实际：\n{vc_text}"
            );
        }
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
    fn real_ocr_r4_shifted_4k_tables_and_single_letter_currency_unit_prices() {
        let Some(binary) = real_sidecar() else {
            return;
        };
        let _ = binary;
        let shift_0_1 = temp_png("r4-wt-shift-0-1");
        let shift_1_1 = temp_png("r4-wt-shift-1-1");
        let shift_3_3 = temp_png("r4-wt-shift-3-3");
        let aud_prices = temp_png("r4-prices-aud");
        let gram_prices = temp_png("r4-prices-gram");
        let gen_script = temp_png("gen-r4-qc").with_extension("swift");
        let _g1 = TempFileGuard(shift_0_1.clone());
        let _g2 = TempFileGuard(shift_1_1.clone());
        let _g3 = TempFileGuard(shift_3_3.clone());
        let _g4 = TempFileGuard(aud_prices.clone());
        let _g5 = TempFileGuard(gram_prices.clone());
        let _g6 = TempFileGuard(gen_script.clone());

        let swift_gen = r#"
import Foundation
import CoreGraphics
import CoreText
import ImageIO
import UniformTypeIdentifiers

let args = CommandLine.arguments
func makeCtx(_ w: Int, _ h: Int) -> CGContext {
    let space = CGColorSpace(name: CGColorSpace.sRGB)!
    let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4, space: space, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue)!
    ctx.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
    ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
    ctx.setFillColor(red: 0.26, green: 0.26, blue: 0.27, alpha: 1)
    for (ax, ay) in [(3, 3), (w - 15, 3), (3, h - 15), (w - 15, h - 15)] {
        ctx.fill(CGRect(x: ax, y: ay, width: 12, height: 12))
    }
    return ctx
}
func drawText(_ ctx: CGContext, _ text: String, x: CGFloat, y: CGFloat, fontName: String, size: CGFloat) {
    let font = CTFontCreateWithName(fontName as CFString, size, nil)
    let color = CGColor(srgbRed: 0, green: 0, blue: 0, alpha: 1)
    let attr = NSAttributedString(string: text, attributes: [
        NSAttributedString.Key(kCTFontAttributeName as String): font,
        NSAttributedString.Key(kCTForegroundColorAttributeName as String): color,
    ])
    let line = CTLineCreateWithAttributedString(attr)
    ctx.textPosition = CGPoint(x: x, y: y)
    CTLineDraw(line, ctx)
}
func savePNG(_ img: CGImage, to path: String) -> Bool {
    guard let dest = CGImageDestinationCreateWithURL(URL(fileURLWithPath: path) as CFURL, UTType.png.identifier as CFString, 1, nil) else { return false }
    CGImageDestinationAddImage(dest, img, nil)
    return CGImageDestinationFinalize(dest)
}

let colors = ["Red", "Blue", "Navy", "Brown", "Black", "Green", "Yellow", "Purple", "White", "Grey"]
let nouns = ["dress", "shirt", "jacket", "skirt", "coat"]
func makeShiftedTable(dx: Int, dy: Int, out: String) {
    let ctx = makeCtx(3840, 2160)
    drawText(ctx, "Available inventory", x: 40, y: 2160 - 60, fontName: "ArialMT", size: 32)
    for (r, c) in colors.enumerated() {
        for (col, noun) in nouns.enumerated() {
            let topY = CGFloat(2160 / 2 - 140 + r * 28 + dy)
            drawText(ctx, "\(c) \(noun)", x: CGFloat(3840 / 2 - 260 + col * 104 + dx), y: 2160 - topY - 12, fontName: "ArialMT", size: 13)
        }
    }
    guard let img = ctx.makeImage(), savePNG(img, to: out) else { exit(2) }
}
makeShiftedTable(dx: 0, dy: 1, out: args[1])
makeShiftedTable(dx: 1, dy: 1, out: args[2])
makeShiftedTable(dx: 3, dy: 3, out: args[3])

func makePriceTable(prefix: String, suffix: String, out: String) {
    let ctx = makeCtx(3840, 2160)
    drawText(ctx, "Inventory report for product prices", x: 50, y: 2160 - 75, fontName: "ArialMT", size: 32)
    for i in 0..<12 {
        for j in 0..<5 {
            let val = String(format: "%d.%02d", 125 + i * 13 + j * 18, (13 + 7 * i + 11 * j) % 100)
            let topY = CGFloat(920 + i * 28)
            drawText(ctx, "\(prefix)\(val)\(suffix)", x: CGFloat(1660 + j * 104), y: 2160 - topY - 12, fontName: "ArialMT", size: 13)
        }
    }
    guard let img = ctx.makeImage(), savePNG(img, to: out) else { exit(3) }
}
makePriceTable(prefix: "A$", suffix: "", out: args[4])
makePriceTable(prefix: "", suffix: "g", out: args[5])
"#;
        std::fs::write(&gen_script, swift_gen).expect("写 R4 QC 回归图脚本");
        let st = Command::new("swift")
            .arg(&gen_script)
            .arg(&shift_0_1)
            .arg(&shift_1_1)
            .arg(&shift_3_3)
            .arg(&aud_prices)
            .arg(&gram_prices)
            .status()
            .expect("执行 swift 生成 R4 QC 图");
        assert!(st.success(), "生成 R4 QC 图失败");

        for (label, path) in [
            ("shift(0,+1)", &shift_0_1),
            ("shift(+1,+1)", &shift_1_1),
            ("shift(+3,+3)", &shift_3_3),
        ] {
            let lines = run_ocr(path).expect("4K 平移商品表 OCR");
            let text = joined(&lines).to_lowercase();
            let mut miss = Vec::new();
            for c in ["red", "blue", "navy", "brown", "black", "green", "yellow", "purple", "white", "grey"] {
                for noun in ["dress", "shirt", "jacket", "skirt", "coat"] {
                    let phrase = format!("{c} {noun}");
                    if !text.contains(&phrase) {
                        miss.push(phrase);
                    }
                }
            }
            assert!(
                miss.is_empty(),
                "[R4-P1-1] 4K 商品表 {label} 必须 50/50 命中，漏词 {:?}（共 {} 行）",
                miss,
                lines.len()
            );
        }

        for (label, path, prefix, suffix) in [
            ("AUD", &aud_prices, "A$", ""),
            ("gram", &gram_prices, "", "g"),
        ] {
            let lines = run_ocr(path).expect("4K 单字母币种/单位报价表 OCR");
            let cell_texts: Vec<String> = lines.iter().map(|l| l.text.trim().replace(' ', "")).collect();
            let mut miss = Vec::new();
            for i in 0..12 {
                for j in 0..5 {
                    let exact = format!(
                        "{prefix}{}.{:02}{suffix}",
                        125 + i * 13 + j * 18,
                        (13 + 7 * i + 11 * j) % 100
                    );
                    if !cell_texts.iter().any(|ct| ct == &exact) {
                        miss.push(exact);
                    }
                }
            }
            assert!(
                miss.is_empty(),
                "[R4-P2-2] 4K {label} 报价表必须 60/60 逐格精确命中币种/单位+数值，漏项 {:?}（共 {} 行）",
                miss,
                lines.len()
            );
        }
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
    fn real_ocr_r5_comparator_table_and_aud_crop_exact_cells() {
        let Some(binary) = real_sidecar() else {
            return;
        };
        let _ = binary;
        let cmp_table = temp_png("r5-comparator-2300");
        let aud_crop = temp_png("r5-aud-crop");
        let gen_script = temp_png("gen-r5-qc").with_extension("swift");
        let _g1 = TempFileGuard(cmp_table.clone());
        let _g2 = TempFileGuard(aud_crop.clone());
        let _g3 = TempFileGuard(gen_script.clone());

        let swift_gen = r#"
import Foundation
import CoreGraphics
import CoreText
import ImageIO
import UniformTypeIdentifiers

let args = CommandLine.arguments
func makeCtx(_ w: Int, _ h: Int, corners: Bool) -> CGContext {
    let space = CGColorSpace(name: CGColorSpace.sRGB)!
    let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4, space: space, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue)!
    ctx.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
    ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
    if corners {
        ctx.setFillColor(red: 0.26, green: 0.26, blue: 0.27, alpha: 1)
        for (ax, ay) in [(3, 3), (w - 15, 3), (3, h - 15), (w - 15, h - 15)] {
            ctx.fill(CGRect(x: ax, y: ay, width: 12, height: 12))
        }
    }
    return ctx
}
func drawText(_ ctx: CGContext, _ text: String, x: CGFloat, y: CGFloat, fontName: String, size: CGFloat) {
    let font = CTFontCreateWithName(fontName as CFString, size, nil)
    let color = CGColor(srgbRed: 0, green: 0, blue: 0, alpha: 1)
    let attr = NSAttributedString(string: text, attributes: [
        NSAttributedString.Key(kCTFontAttributeName as String): font,
        NSAttributedString.Key(kCTForegroundColorAttributeName as String): color,
    ])
    let line = CTLineCreateWithAttributedString(attr)
    ctx.textPosition = CGPoint(x: x, y: y)
    CTLineDraw(line, ctx)
}
func savePNG(_ img: CGImage, to path: String) -> Bool {
    guard let dest = CGImageDestinationCreateWithURL(URL(fileURLWithPath: path) as CFURL, UTType.png.identifier as CFString, 1, nil) else { return false }
    CGImageDestinationAddImage(dest, img, nil)
    return CGImageDestinationFinalize(dest)
}

// 1) 2300×1700 比较符百分比表（复现 rowP.png）
let ctx1 = makeCtx(2300, 1700, corners: true)
drawText(ctx1, "Available inventory", x: 40, y: 1700 - 54, fontName: "ArialMT", size: 32)
let prefixes = ["≤", "≥", "−", "+", "±"]
for i in 0..<12 {
    for j in 0..<5 {
        let val = String(format: "%@%d.%02d%%", prefixes[j], 125 + i * 13 + j * 18, (13 + 7 * i + 11 * j) % 100)
        let topY = CGFloat(710 + i * 28)
        drawText(ctx1, val, x: CGFloat(850 + j * 130), y: 1700 - topY - 12, fontName: "Arial-BoldMT", size: 14)
    }
}
guard let img1 = ctx1.makeImage(), savePNG(img1, to: args[1]) else { exit(2) }

// 2) 650×390 紧裁澳元报价表（复现 currency-AUD-crop.png）
let ctx2 = makeCtx(650, 390, corners: false)
for i in 0..<12 {
    for j in 0..<5 {
        let val = String(format: "A$%d.%02d", 125 + i * 13 + j * 18, (13 + 7 * i + 11 * j) % 100)
        let topY = CGFloat(24 + i * 28)
        drawText(ctx2, val, x: CGFloat(55 + j * 104), y: 390 - topY - 12, fontName: "ArialMT", size: 13)
    }
}
guard let img2 = ctx2.makeImage(), savePNG(img2, to: args[2]) else { exit(3) }
"#;
        std::fs::write(&gen_script, swift_gen).expect("写 R5 QC 回归图脚本");
        let st = Command::new("swift")
            .arg(&gen_script)
            .arg(&cmp_table)
            .arg(&aud_crop)
            .status()
            .expect("执行 swift 生成 R5 QC 图");
        assert!(st.success(), "生成 R5 QC 图失败");

        let cmp_lines = run_ocr(&cmp_table).expect("2300×1700 比较符百分比表 OCR");
        let cmp_texts: Vec<String> = cmp_lines.iter().map(|l| l.text.trim().to_string()).collect();
        for bad in ["2169.38%", "$125.13%", "2247.80%", "₺249.85%", "₺275.99%"] {
            assert!(
                !cmp_texts.iter().any(|t| t == bad),
                "[R5-P1-1] 比较符百分比表不得出现退化改错 {bad}，实际：{cmp_texts:?}"
            );
        }
        assert!(
            cmp_texts.iter().any(|t| t == "≥169.38%") && cmp_texts.iter().any(|t| t == "≤125.13%"),
            "[R5-P1-1] 比较符百分比表必须完整保住 ≥169.38% 与 ≤125.13%，实际：{cmp_texts:?}"
        );

        let aud_lines = run_ocr(&aud_crop).expect("650×390 澳元裁图 OCR");
        let aud_cells: Vec<String> = aud_lines.iter().map(|l| l.text.trim().replace(' ', "")).collect();
        let mut aud_miss = Vec::new();
        for i in 0..12 {
            for j in 0..5 {
                let exact = format!("A${}.{:02}", 125 + i * 13 + j * 18, (13 + 7 * i + 11 * j) % 100);
                if !aud_cells.iter().any(|c| c == &exact) {
                    aud_miss.push(exact);
                }
            }
        }
        assert!(
            aud_miss.is_empty(),
            "[R5-P2-AUD] 650×390 澳元裁图必须 60/60 逐格精确命中 A$ 币号与金额，漏项 {:?}（共 {} 行）",
            aud_miss,
            aud_lines.len()
        );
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
    fn real_ocr_r6_compound_discount_table_and_threshold_plusminus_exact() {
        let Some(binary) = real_sidecar() else {
            return;
        };
        let _ = binary;
        let discount_table = temp_png("r6-discount-2300");
        let cmp_table = temp_png("r6-threshold-2300");
        let gen_script = temp_png("gen-r6-qc").with_extension("swift");
        let _g1 = TempFileGuard(discount_table.clone());
        let _g2 = TempFileGuard(cmp_table.clone());
        let _g3 = TempFileGuard(gen_script.clone());

        let swift_gen = r#"
import Foundation
import CoreGraphics
import CoreText
import ImageIO
import UniformTypeIdentifiers

let args = CommandLine.arguments
func makeCtx(_ w: Int, _ h: Int) -> CGContext {
    let space = CGColorSpace(name: CGColorSpace.sRGB)!
    let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4, space: space, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue)!
    ctx.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
    ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
    ctx.setFillColor(red: 0.26, green: 0.26, blue: 0.27, alpha: 1)
    for (ax, ay) in [(3, 3), (w - 15, 3), (3, h - 15), (w - 15, h - 15)] {
        ctx.fill(CGRect(x: ax, y: ay, width: 12, height: 12))
    }
    return ctx
}
func drawText(_ ctx: CGContext, _ text: String, x: CGFloat, y: CGFloat, fontName: String, size: CGFloat) {
    let font = CTFontCreateWithName(fontName as CFString, size, nil)
    let color = CGColor(srgbRed: 0, green: 0, blue: 0, alpha: 1)
    let attr = NSAttributedString(string: text, attributes: [
        NSAttributedString.Key(kCTFontAttributeName as String): font,
        NSAttributedString.Key(kCTForegroundColorAttributeName as String): color,
    ])
    let line = CTLineCreateWithAttributedString(attr)
    ctx.textPosition = CGPoint(x: x, y: y)
    CTLineDraw(line, ctx)
}
func savePNG(_ img: CGImage, to path: String) -> Bool {
    guard let dest = CGImageDestinationCreateWithURL(URL(fileURLWithPath: path) as CFURL, UTType.png.identifier as CFString, 1, nil) else { return false }
    CGImageDestinationAddImage(dest, img, nil)
    return CGImageDestinationFinalize(dest)
}

// 1) 2300×1700 14px 促销报价+折扣复合表（复现 dis14.png，60 格）
let ctx1 = makeCtx(2300, 1700)
drawText(ctx1, "Discounted product prices", x: 40, y: 1700 - 46, fontName: "ArialMT", size: 22)
let discounts = ["-10%", "-20%", "-25%", "-35%", "-50%"]
for i in 0..<12 {
    for j in 0..<5 {
        let dollars = (12 + i * 13 + j * 18) % 99 + 1
        let cents = (13 + 7 * i + 11 * j) % 100
        let val = String(format: "$%d.%02d %@", dollars, cents, discounts[j])
        let topY = CGFloat(710 + i * 28)
        drawText(ctx1, val, x: CGFloat(850 + j * 130), y: 1700 - topY - 12, fontName: "Arial-BoldMT", size: 14)
    }
}
guard let img1 = ctx1.makeImage(), savePNG(img1, to: args[1]) else { exit(2) }

// 2) 2300×1700 14px 阈值表（复现 rowP.png，核验 ≤164.34% 及 12 个 ± 格与 12 个 + 格零混淆）
let ctx2 = makeCtx(2300, 1700)
drawText(ctx2, "Available inventory", x: 40, y: 1700 - 54, fontName: "ArialMT", size: 32)
let prefixes = ["≤", "≥", "−", "+", "±"]
for i in 0..<12 {
    for j in 0..<5 {
        let val = String(format: "%@%d.%02d%%", prefixes[j], 125 + i * 13 + j * 18, (13 + 7 * i + 11 * j) % 100)
        let topY = CGFloat(710 + i * 28)
        drawText(ctx2, val, x: CGFloat(850 + j * 130), y: 1700 - topY - 12, fontName: "Arial-BoldMT", size: 14)
    }
}
guard let img2 = ctx2.makeImage(), savePNG(img2, to: args[2]) else { exit(3) }
"#;
        std::fs::write(&gen_script, swift_gen).expect("写 R6 QC 回归图脚本");
        let st = Command::new("swift")
            .arg(&gen_script)
            .arg(&discount_table)
            .arg(&cmp_table)
            .status()
            .expect("执行 swift 生成 R6 QC 图");
        assert!(st.success(), "生成 R6 QC 图失败");

        let disc_lines = run_ocr(&discount_table).expect("2300×1700 促销报价折扣表 OCR");
        let disc_cells: Vec<String> = disc_lines.iter().map(|l| l.text.trim().replace(' ', "")).collect();
        let discounts = ["-10%", "-20%", "-25%", "-35%", "-50%"];
        let mut disc_miss = Vec::new();
        for i in 0..12 {
            for j in 0..5 {
                let dollars = (12 + i * 13 + j * 18) % 99 + 1;
                let cents = (13 + 7 * i + 11 * j) % 100;
                let exact = format!("${dollars}.{cents:02}{}", discounts[j]);
                if !disc_cells.iter().any(|c| c == &exact) {
                    disc_miss.push(exact);
                }
            }
        }
        assert!(
            disc_miss.is_empty(),
            "[R6-P1-1] 2300×1700 14px 促销报价+折扣表必须 60/60 完整召回，漏项 {:?}（共 {} 行）",
            disc_miss,
            disc_lines.len()
        );

        let cmp_lines = run_ocr(&cmp_table).expect("2300×1700 阈值表 OCR");
        let cmp_sem: Vec<String> = cmp_lines.iter().map(|l| l.text.trim().replace('−', "-")).collect();
        // 核验 12 个 ± 全部由像素几何精确恢复、12 个 + 与 12 个 − 零误改，且整表语义命中远高于旧版 45/60
        let mut pm_miss = Vec::new();
        let mut plus_miss = Vec::new();
        let mut minus_miss = Vec::new();
        let mut total_sem_hits = 0usize;
        let prefixes = ["≤", "≥", "-", "+", "±"];
        for i in 0..12 {
            for j in 0..5 {
                let exact = format!("{}{}.{:02}%", prefixes[j], 125 + i * 13 + j * 18, (13 + 7 * i + 11 * j) % 100);
                if cmp_sem.iter().any(|c| c == &exact) {
                    total_sem_hits += 1;
                } else if j == 4 {
                    pm_miss.push(exact);
                } else if j == 3 {
                    plus_miss.push(exact);
                } else if j == 2 {
                    minus_miss.push(exact);
                }
            }
        }
        assert!(
            pm_miss.is_empty() && plus_miss.is_empty() && minus_miss.is_empty() && total_sem_hits >= 55,
            "[R6-P2-ROW] CoreText 阈值表必须精确恢复 12/12 ± 且 12/12 + 与 12/12 − 零误改（总语义命中 >=55/60），实得 {total_sem_hits}/60 pm_miss={pm_miss:?} plus_miss={plus_miss:?} minus_miss={minus_miss:?}"
        );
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
    fn r7_comparators_units_receipts_precision_compound_and_transactional_semantics() {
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

        // [R7-P1-3] 交易条款语义完整性：漏条件、双金额互换、反转上下限、错主题/错币种、极性翻转、责任主体互换
        assert!(!is_untranslated_prose("满一百元减二十元", "Spend ¥100 and save ¥20.", "en"));
        assert!(!is_untranslated_prose("满一百元减二十元", "Spend CNY 100 or more and save CNY 20.", "en"));
        assert!(is_untranslated_prose("满一百元减二十元", "Save CNY 20.", "en"));
        assert!(is_untranslated_prose("满一百元减二十元", "Spend CNY 100.", "en"));
        assert!(is_untranslated_prose("满一百元减二十元", "Spend ¥20 and save ¥100.", "en"));
        assert!(is_untranslated_prose("满一百元减二十元", "Spend under CNY 100 and save CNY 20.", "en"));
        assert!(is_untranslated_prose("满一百元减二十元", "Spend CNY 100 and save CNY 200.", "en"));
        assert!(is_untranslated_prose(
            "每笔退款上限为五十美元，运费补贴上限为十美元。",
            "Refund up to $50.",
            "en"
        ));
        assert!(is_untranslated_prose(
            "每笔退款上限为五十美元，运费补贴上限为十美元。",
            "Refund up to $10 and shipping reimbursement up to $50.",
            "en"
        ));
        assert!(!is_untranslated_prose(
            "每笔退款上限为五十美元，运费补贴上限为十美元。",
            "Refund up to $50 and shipping reimbursement up to $10.",
            "en"
        ));
        assert!(is_untranslated_prose("每笔订单退款上限为五十美元。", "Minimum refund: $50.", "en"));
        assert!(is_untranslated_prose("每笔订单退款上限为五十美元。", "We will refund $50.", "en"));
        assert!(is_untranslated_prose("单笔退款上限为五十美元。", "Refund: $50.", "en"));
        assert!(is_untranslated_prose("每笔订单退款上限为五十美元。", "Note: $50.", "en"));
        assert!(is_untranslated_prose("每笔订单退款上限为五十美元。", "Shipping fee: $50.", "en"));
        assert!(is_untranslated_prose("每笔订单退款上限为五十美元。", "Refund up to €50.", "en"));
        assert!(is_untranslated_prose("每笔订单退款上限为五十美元。", "Refund up to $500.", "en"));
        assert!(is_untranslated_prose("Maximum refund is $50 per order.", "每笔订单至少退50美元。", "zh"));
        assert!(is_untranslated_prose("Maximum refund is $50 per order.", "每笔订单必须退50美元。", "zh"));
        assert!(is_untranslated_prose("Maximum refund is $50 per order.", "退款不得低于50美元。", "zh"));
        assert!(is_untranslated_prose("Maximum refund is $50 per order.", "每笔订单退款50多美元。", "zh"));
        assert!(is_untranslated_prose("Maximum refund is $50 per order.", "每笔订单退款无上限，最高50美元。", "zh"));
        assert!(!is_untranslated_prose("Maximum refund is $50 per order.", "每笔订单退款上限为50美元。", "zh"));
        assert!(is_untranslated_prose("Orders of $100 or more qualify.", "仅订单不满100美元可享受优惠。", "zh"));
        assert!(is_untranslated_prose("Orders of $100 or more qualify.", "订单不到100美元即可享受优惠。", "zh"));
        assert!(is_untranslated_prose("Limit 3 items per customer.", "每位顾客至少须购买3件。", "zh"));
        assert!(is_untranslated_prose("Limit 3 items per customer.", "Only 3 items are available.", "en"));
        assert!(!is_untranslated_prose("Limit 3 items per customer.", "每位顾客限购3件。", "zh"));
        assert!(is_untranslated_prose("已拆封商品不可退款。", "Opened items can be refunded.", "en"));
        assert!(is_untranslated_prose("Opened items cannot be refunded.", "已拆封商品可以退款。", "zh"));
        assert!(is_untranslated_prose("清仓商品不享受退换服务。", "Clearance items qualify for returns.", "en"));
        assert!(is_untranslated_prose("质量问题退货运费由卖家承担。", "Customer pays return shipping for defective items.", "en"));
        assert!(!is_untranslated_prose("质量问题退货运费由卖家承担。", "Merchant pays return shipping for defective items.", "en"));
        assert!(!is_untranslated_prose("每笔订单退款上限为五十澳元。", "Maximum refund is A$50 per order.", "en"));
        assert!(is_untranslated_prose("每笔订单退款上限为五十澳元。", "Maximum refund is C$50 per order.", "en"));
    }

    #[test]
    fn real_ocr_r7_euro_space_grouped_and_neighbor_font_plusminus() {
        let Some(binary) = real_sidecar() else {
            return;
        };
        let _ = binary;
        let fr_table = temp_png("r7-fr-euro-2300");
        let bold13_table = temp_png("r7-bold13-pm-2300");
        let reg14_table = temp_png("r7-reg14-pm-2300");
        let neg_ctrl = temp_png("r7-pm-neg-ctrl");
        let gen_script = temp_png("gen-r7-qc").with_extension("swift");
        let _g1 = TempFileGuard(fr_table.clone());
        let _g2 = TempFileGuard(bold13_table.clone());
        let _g3 = TempFileGuard(reg14_table.clone());
        let _g4 = TempFileGuard(neg_ctrl.clone());
        let _g5 = TempFileGuard(gen_script.clone());

        let swift_gen = r##"
import Foundation
import CoreGraphics
import CoreText
import ImageIO
import UniformTypeIdentifiers

let args = CommandLine.arguments
func makeCtx(_ w: Int, _ h: Int) -> CGContext {
    let space = CGColorSpace(name: CGColorSpace.sRGB)!
    let ctx = CGContext(data: nil, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4, space: space, bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue | CGBitmapInfo.byteOrder32Big.rawValue)!
    ctx.setFillColor(red: 1, green: 1, blue: 1, alpha: 1)
    ctx.fill(CGRect(x: 0, y: 0, width: w, height: h))
    ctx.setFillColor(red: 0.26, green: 0.26, blue: 0.27, alpha: 1)
    for (ax, ay) in [(3, 3), (w - 15, 3), (3, h - 15), (w - 15, h - 15)] {
        ctx.fill(CGRect(x: ax, y: ay, width: 12, height: 12))
    }
    return ctx
}
func drawText(_ ctx: CGContext, _ text: String, x: CGFloat, y: CGFloat, fontName: String, size: CGFloat) {
    let font = CTFontCreateWithName(fontName as CFString, size, nil)
    let color = CGColor(srgbRed: 0, green: 0, blue: 0, alpha: 1)
    let attr = NSAttributedString(string: text, attributes: [
        NSAttributedString.Key(kCTFontAttributeName as String): font,
        NSAttributedString.Key(kCTForegroundColorAttributeName as String): color,
    ])
    let line = CTLineCreateWithAttributedString(attr)
    ctx.textPosition = CGPoint(x: x, y: y)
    CTLineDraw(line, ctx)
}
func savePNG(_ img: CGImage, to path: String) -> Bool {
    guard let dest = CGImageDestinationCreateWithURL(URL(fileURLWithPath: path) as CFURL, UTType.png.identifier as CFString, 1, nil) else { return false }
    CGImageDestinationAddImage(dest, img, nil)
    return CGImageDestinationFinalize(dest)
}

// 1) 2300×1700 14px 法语空格千位欧元价目表（复现 frB.png，60 格）
let ctx1 = makeCtx(2300, 1700)
drawText(ctx1, "Tarifs catalogue Europe", x: 40, y: 1700 - 46, fontName: "ArialMT", size: 22)
for i in 0..<12 {
    for j in 0..<5 {
        let thousands = 1 + (i + j) % 9
        let units = 125 + i * 13 + j * 18
        let cents = (13 + 7 * i + 11 * j) % 100
        let val = String(format: "%d %03d,%02d €", thousands, units, cents)
        let topY = CGFloat(710 + i * 28)
        drawText(ctx1, val, x: CGFloat(850 + j * 130), y: 1700 - topY - 12, fontName: "Arial-BoldMT", size: 14)
    }
}
guard let img1 = ctx1.makeImage(), savePNG(img1, to: args[1]) else { exit(2) }

// 2) 2300×1700 13px Arial-BoldMT 阈值表（复现 rowBold13.png）
let prefixes = ["≤", "≥", "−", "+", "±"]
let ctx2 = makeCtx(2300, 1700)
drawText(ctx2, "Available inventory", x: 40, y: 1700 - 54, fontName: "ArialMT", size: 32)
for i in 0..<12 {
    for j in 0..<5 {
        let val = String(format: "%@%d.%02d%%", prefixes[j], 125 + i * 13 + j * 18, (13 + 7 * i + 11 * j) % 100)
        let topY = CGFloat(710 + i * 28)
        drawText(ctx2, val, x: CGFloat(850 + j * 130), y: 1700 - topY - 12, fontName: "Arial-BoldMT", size: 13)
    }
}
guard let img2 = ctx2.makeImage(), savePNG(img2, to: args[2]) else { exit(3) }

// 3) 2300×1700 14px ArialMT Regular 阈值表（复现 rowRegular14.png）
let ctx3 = makeCtx(2300, 1700)
drawText(ctx3, "Available inventory", x: 40, y: 1700 - 54, fontName: "ArialMT", size: 32)
for i in 0..<12 {
    for j in 0..<5 {
        let val = String(format: "%@%d.%02d%%", prefixes[j], 125 + i * 13 + j * 18, (13 + 7 * i + 11 * j) % 100)
        let topY = CGFloat(710 + i * 28)
        drawText(ctx3, val, x: CGFloat(850 + j * 130), y: 1700 - topY - 12, fontName: "ArialMT", size: 14)
    }
}
guard let img3 = ctx3.makeImage(), savePNG(img3, to: args[3]) else { exit(4) }

// 4) ± 负例画布（+ / = / 裸 1 / ‡ / † / t / 士 / 土 / * / # / ₺ 绝不可误改 ±）
let ctx4 = makeCtx(1750, 500)
let negSamples = ["+197.57%", "=197.57%", "197.57%", "145.83%", "‡12.34%", "†12.34%", "t12.34%", "*12.34%", "#12.34%", "₺12.34%"]
for (idx, s) in negSamples.enumerated() {
    drawText(ctx4, s, x: CGFloat(50 + idx * 140), y: 360, fontName: "ArialMT", size: 14)
    drawText(ctx4, s, x: CGFloat(50 + idx * 140), y: 260, fontName: "Arial-BoldMT", size: 13)
}
for (idx, s) in ["士12.34%", "土12.34%"].enumerated() {
    drawText(ctx4, s, x: CGFloat(1450 + idx * 140), y: 360, fontName: "PingFangSC-Regular", size: 14)
    drawText(ctx4, s, x: CGFloat(1450 + idx * 140), y: 260, fontName: "PingFangSC-Semibold", size: 13)
}
guard let img4 = ctx4.makeImage(), savePNG(img4, to: args[4]) else { exit(5) }
"##;
        std::fs::write(&gen_script, swift_gen).expect("写 R7 QC 回归图脚本");
        let st = Command::new("swift")
            .arg(&gen_script)
            .arg(&fr_table)
            .arg(&bold13_table)
            .arg(&reg14_table)
            .arg(&neg_ctrl)
            .status()
            .expect("执行 swift 生成 R7 QC 图");
        assert!(st.success(), "生成 R7 QC 图失败");

        let fr_lines = run_ocr(&fr_table).expect("2300×1700 法语空格千位欧元表 OCR");
        let fr_norm: Vec<String> = fr_lines
            .iter()
            .map(|l| l.text.trim().replace('\u{00A0}', " ").replace('\u{202F}', " ").replace('.', ","))
            .collect();
        let mut fr_miss = Vec::new();
        for i in 0..12 {
            for j in 0..5 {
                let thousands = 1 + (i + j) % 9;
                let units = 125 + i * 13 + j * 18;
                let cents = (13 + 7 * i + 11 * j) % 100;
                let exact = format!("{thousands} {units:03},{cents:02} €");
                if !fr_norm.iter().any(|c| c == &exact) {
                    fr_miss.push(exact);
                }
            }
        }
        assert!(
            fr_miss.is_empty(),
            "[R7-P1-1] 2300×1700 14px 法语空格千位欧元表必须 60/60 完整召回，漏项 {:?}（共 {} 行）",
            fr_miss,
            fr_lines.len()
        );

        let prefixes = ["≤", "≥", "-", "+", "±"];
        for (label, path, min_total_sem) in [
            ("Bold13", &bold13_table, 48usize),
            ("Regular14", &reg14_table, 55usize),
        ] {
            let lines = run_ocr(path).expect("邻近字体阈值表 OCR");
            let sem: Vec<String> = lines.iter().map(|l| l.text.trim().replace('−', "-")).collect();
            let mut pm_miss = Vec::new();
            let mut plus_miss = Vec::new();
            let mut minus_miss = Vec::new();
            let mut total_sem_hits = 0usize;
            for i in 0..12 {
                for j in 0..5 {
                    let exact = format!("{}{}.{:02}%", prefixes[j], 125 + i * 13 + j * 18, (13 + 7 * i + 11 * j) % 100);
                    if sem.iter().any(|c| c == &exact) {
                        total_sem_hits += 1;
                    } else if j == 4 {
                        pm_miss.push(exact);
                    } else if j == 3 {
                        plus_miss.push(exact);
                    } else if j == 2 {
                        minus_miss.push(exact);
                    }
                }
            }
            assert!(
                pm_miss.is_empty() && plus_miss.is_empty() && minus_miss.is_empty() && total_sem_hits >= min_total_sem,
                "[R7-P2-PM] {label} 阈值表必须精确恢复 12/12 ± 且 12/12 + 与 12/12 − 零误改（总语义命中 >={min_total_sem}/60），实得 {total_sem_hits}/60 pm_miss={pm_miss:?} plus_miss={plus_miss:?} minus_miss={minus_miss:?}"
            );
        }

        let neg_lines = run_ocr(&neg_ctrl).expect("± 负例画布 OCR");
        let false_pm: Vec<String> = neg_lines
            .iter()
            .filter(|l| l.text.contains('±'))
            .map(|l| l.text.clone())
            .collect();
        assert!(
            false_pm.is_empty(),
            "[R7-P2-PM] ± 负例画布绝不可误插 ±，命中 {:?}",
            false_pm
        );
    }

    #[test]
    fn r7_adversarial_qc_counterexamples_regression() {
        // [QC-P0-1] 超长中/英文数词在 extract_sentence_quantities 中绝不可触发 i128 乘法溢出 panic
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

        // [QC-P1-3] over/within 对齐 + 日常高频词 min(分钟)/under/below/above/floor/max 零误杀
        assert!(!is_untranslated_prose("满50美元免运费。", "Free shipping on orders over $50.", "en"));
        assert!(!is_untranslated_prose("订单满100元包邮。", "Free shipping on orders over ¥100.", "en"));
        assert!(!is_untranslated_prose("这件衣服花了50多美元。", "This shirt cost over $50.", "en"));
        assert!(is_untranslated_prose("Free shipping on orders over $50.", "订单低于50美元免运费。", "zh"));
        assert!(!is_untranslated_prose("Delivery takes 30 min and costs $5.", "配送需要30分钟，费用为5美元。", "zh"));
        assert!(!is_untranslated_prose("运费不超过5美元，30分钟送达。", "Shipping is up to $5, delivered in 30 min.", "en"));
        assert!(!is_untranslated_prose("请在7天以内支付50美元。", "Please pay $50 within 7 days.", "en"));
        assert!(!is_untranslated_prose("30天以内退货可获50美元退款。", "Return within 30 days for a $50 refund.", "en"));
        assert!(!is_untranslated_prose("Under the new policy, the fee is $10.", "根据新政策，费用为10美元。", "zh"));
        assert!(!is_untranslated_prose("See the table below for the $50 fee.", "请见下表了解50美元的费用。", "zh"));
        assert!(!is_untranslated_prose("As noted above, the tax rate is 8%.", "如上所述，税率为8%。", "zh"));
        assert!(!is_untranslated_prose("The office on the 3rd floor costs $2,000.", "三楼办公室租金为2000美元。", "zh"));
        assert!(!is_untranslated_prose("Max paid $50 for the ticket.", "马克斯花了50美元买票。", "zh"));

        // [QC-P1-4] 数量级乘数、严格千位空格、后置 ISO、非货币块/元、对称计数、连字符修饰、负百分比与区间左端
        assert!(!is_untranslated_prose("预算为50万元。", "The budget is CNY 500,000.", "en"));
        assert!(!is_untranslated_prose("The company raised $10 million.", "该公司融资1000万美元。", "zh"));
        assert!(!is_untranslated_prose("Price $12.50 100% authentic.", "售价12.50美元，100%正品。", "zh"));
        assert!(!is_untranslated_prose("Only $20 365 days a year.", "全年365天仅需20美元。", "zh"));
        assert!(!is_untranslated_prose("满100元减20元", "Spend 100 RMB and save 20 RMB.", "en"));
        assert!(!is_untranslated_prose("运费为50美元。", "Shipping is 50 USD.", "en"));
        assert!(is_untranslated_prose("The fee is 50 USD.", "费用为500欧元。", "zh"));
        assert!(!is_untranslated_prose("我买了两块蛋糕。", "I bought two pieces of cake.", "en"));
        assert!(!is_untranslated_prose("一元二次方程", "Quadratic equation in one variable.", "en"));
        assert!(!is_untranslated_prose("至少需要3台服务器。", "At least 3 servers are required.", "en"));
        assert!(!is_untranslated_prose("最多携带2件行李。", "Carry up to 2 bags.", "en"));
        assert!(!is_untranslated_prose("每人限领2份报告。", "Limited to 2 reports per person.", "en"));
        assert!(!is_untranslated_prose("Up to 3 units per order.", "每单最多3个。", "zh"));
        assert!(!is_untranslated_prose("每人限购3件。", "3-item limit per customer.", "en"));
        assert!(!is_untranslated_prose("50美元的优惠券", "A 50-dollar coupon.", "en"));
        assert!(!is_untranslated_prose("20%的折扣", "A 20-percent discount.", "en"));
        assert!(!is_untranslated_prose("Shipping costs $10 to $20.", "运费为10至20美元。", "zh"));
        assert!(is_untranslated_prose("Discount is -10%.", "折扣为-50%。", "zh"));

        // [QC-P1-5] 满减英文 off 与中文 省
        assert!(!is_untranslated_prose("满100元减20元", "Spend ¥100 and get ¥20 off.", "en"));
        assert!(is_untranslated_prose("满100美元省20美元。", "Spend $20 or more and save $100.", "en"));

        // [QC-P1-6] 双边上下限反转/丢失/矛盾拦截
        assert!(is_untranslated_prose("满100元最高减20元。", "Spend under ¥100 and save at least ¥20.", "en"));
        assert!(is_untranslated_prose("满100元最高减20元。", "Spend ¥100 and save ¥20 with no limit.", "en"));
        assert!(is_untranslated_prose("Minimum order $50, maximum refund $20.", "订单50美元，退款20美元。", "zh"));
        assert!(!is_untranslated_prose("满100元最高减20元。", "Spend at least ¥100 and save up to ¥20.", "en"));

        // [QC-P1-7] 无逗号并列单分句责任互换拦截 + 动词 store 与非付款句零误杀
        assert!(is_untranslated_prose(
            "The seller covers return shipping and the buyer pays nothing.",
            "退货运费由买家承担，卖家不用垫付。",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "买家承担运费，卖家不承担。",
            "Seller covers shipping and buyer pays nothing.",
            "en"
        ));
        assert!(is_untranslated_prose("退货运费由卖家承担而非买家。", "Buyer pays return shipping.", "en"));
        assert!(!is_untranslated_prose(
            "Users must store their keys securely; customers are responsible for backups.",
            "用户必须安全存储密钥；客户自行负责备份。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "买家无需担心质量问题，商家负责保修。",
            "Buyers don't need to worry about quality; we handle the warranty.",
            "en"
        ));

        // [QC-P1-8 / P2-3] A$/HK$ 裸回复、长条件截断与复合折扣校验 + 显式非美元前缀不得退化为裸 $
        assert!(is_untranslated_prose("只有在收到完整退货并确认商品完好后，我们才会退还五十澳元。", "A$50", "en"));
        assert!(is_untranslated_prose("只有在收到完整退货并确认商品完好后，我们才会退还五十澳元。", "Refund: A$50", "en"));
        assert!(is_untranslated_prose("A$1 245.13 -10%", "A$1 245.13 -1%", "zh"));
        assert!(is_untranslated_prose("A$1 245.13 -10%", "A$1 245.13", "zh"));
        assert!(!is_untranslated_prose("A$1 245.13 -10%", "A$1 245.13 -10%", "zh"));
        assert!(is_untranslated_prose("A$12.13 -10%", "$12.13 -10%", "zh"));
        assert!(is_untranslated_prose("A$50.00", "$50.00", "zh"));
        assert!(is_untranslated_prose("每笔订单退款上限为五十澳元。", "Maximum refund is $50 per order.", "en"));

        // [QC-P2-4 / P2-5 / P2-6 / P2-7 / P2-8 / P3-3]
        assert!(is_untranslated_prose("退款金额：五十美元。", "Note: $50.", "en"));
        assert!(is_untranslated_prose("每笔订单退款金额为五十美元。", "Note: $50.", "en"));
        assert!(!is_untranslated_prose("Everyone gets up to 20% off.", "所有人都可享最高20%折扣。", "zh"));
        assert!(!is_untranslated_prose("五十美元以下", "Under $50", "en"));
        assert!(!is_untranslated_prose("五十美元以上", "Over $50", "en"));
        assert!(!is_untranslated_prose("Under 30 days", "30天以内", "zh"));
        assert!(is_untranslated_prose("≤12.5%", "<12.5%", "zh"));
        assert!(is_untranslated_prose("<30 days", "≤30 days", "zh"));
        assert!(!is_untranslated_prose("The rate must not exceed twenty-three point five percent.", "费率不得超过23.5%。", "zh"));
        assert!(!is_untranslated_prose("收据金额为人民币壹佰贰拾叁元肆角伍分。", "The receipt amount is CNY 123.45.", "en"));
        assert!(!is_untranslated_prose("The total is 25 dollars and 50 cents.", "总价为25.50美元。", "zh"));
        assert!(!is_untranslated_prose("总价为25美元50美分。", "The total is $25.50.", "en"));
        assert!(is_untranslated_prose("每人限购三件，每单限购三件。", "Limit 3 items per customer.", "en"));
        assert!(!is_untranslated_prose("Save up to 20%.", "最高八折。", "zh"));
        assert!(is_untranslated_prose("Save up to 20%.", "至少八折。", "zh"));
        assert!(is_untranslated_prose("壹佰贰拾叁元肆角伍分", "JPY 123.45", "en"));
        assert!(!is_untranslated_prose("壹佰贰拾叁元肆角伍分", "CNY 123.45", "en"));

        // [R2-P1-2] 买卖双方否定免责表达（don't pay / pay no / 不负责 / 不负担 / does not cover）双向精确对齐
        assert!(!is_untranslated_prose("Customers don't pay return shipping.", "顾客不用承担退货运费。", "zh"));
        assert!(is_untranslated_prose("Customers don't pay return shipping.", "顾客承担退货运费。", "zh"));
        assert!(!is_untranslated_prose("Buyers pay no shipping fees.", "买家无需支付运费。", "zh"));
        assert!(is_untranslated_prose("Buyers pay no shipping fees.", "买家支付运费。", "zh"));
        assert!(!is_untranslated_prose("卖家不负责退货运费。", "The seller is not responsible for return shipping.", "en"));
        assert!(is_untranslated_prose("卖家不负责退货运费。", "The seller is responsible for return shipping.", "en"));
        assert!(!is_untranslated_prose("The seller does not cover return shipping.", "卖家不承担退货运费。", "zh"));
        assert!(is_untranslated_prose("The seller does not cover return shipping.", "卖家承担退货运费。", "zh"));

        // [R2-P1-3] 中文 `及以上`/`或以下`、带前缀币号 `over A$50`/`under HK$100` 与否定比较词 `never exceeds`/`no greater than`/`不大于`/`no less than`
        assert!(!is_untranslated_prose("Orders of $50 or more qualify.", "50美元及以上的订单符合条件。", "zh"));
        assert!(!is_untranslated_prose("Orders of $50 or less qualify.", "50美元或以下的订单符合条件。", "zh"));
        assert!(is_untranslated_prose("50美元及以上的订单享受优惠。", "Orders under $50 qualify.", "en"));
        assert!(!is_untranslated_prose("满50澳元免运费。", "Free shipping on orders over A$50.", "en"));
        assert!(!is_untranslated_prose("退款不超过50澳元。", "Refunds under A$50.", "en"));
        assert!(is_untranslated_prose("Free shipping on orders over A$50.", "订单低于50澳元免运费。", "zh"));
        assert!(!is_untranslated_prose("The refund never exceeds $50.", "退款绝不超过50美元。", "zh"));
        assert!(is_untranslated_prose("The refund never exceeds $50.", "退款至少50美元。", "zh"));
        assert!(!is_untranslated_prose("No greater than $50.", "不超过50美元。", "zh"));
        assert!(!is_untranslated_prose("退款不大于50美元。", "Refund must not exceed $50.", "en"));
        assert!(!is_untranslated_prose("No less than $50.", "不少于50美元。", "zh"));
        assert!(is_untranslated_prose("No less than $50.", "不超过50美元。", "zh"));

        // [R2-P1-4] 英文 `10 to 20 dollars`/`10 to 20%` 与连字符区间 `10-20%`/`10-20美元`/`10%-20%`
        assert!(!is_untranslated_prose("运费为10美元到20美元。", "Shipping costs 10 to 20 dollars.", "en"));
        assert!(!is_untranslated_prose("折扣为10%到20%。", "The discount is 10 to 20%.", "en"));
        assert!(!is_untranslated_prose("折扣为10%至20%。", "Save 10-20%.", "en"));
        assert!(!is_untranslated_prose("Shipping costs $10 to $20.", "运费为10-20美元。", "zh"));
        assert!(!is_untranslated_prose("折扣为10%至20%。", "Save 10%-20%.", "en"));
        assert!(is_untranslated_prose("Save 10-20%.", "折扣为50-60%。", "zh"));

        // [R2-P1-5] 双边上下限局部窗口隔离，严防跨金额串扰绕过
        assert!(is_untranslated_prose(
            "Orders of $100 or more get up to $20 off.",
            "订单不到100美元，至少减20美元。",
            "zh"
        ));
        assert!(is_untranslated_prose(
            "满100元最高减20元。",
            "Save at least ¥20 when you spend under ¥100.",
            "en"
        ));
        assert!(!is_untranslated_prose(
            "Orders of $100 or more get up to $20 off.",
            "满100美元最高减20美元。",
            "zh"
        ));
        assert!(!is_untranslated_prose(
            "满100元最高减20元。",
            "Save up to ¥20 when you spend ¥100 or more.",
            "en"
        ));

        // [R2-P2-1] 非折扣中文折叠器物与成语零误杀
        assert!(!is_untranslated_prose("请打印三折页宣传册。", "Please print the tri-fold brochure.", "en"));
        assert!(!is_untranslated_prose("这款三折手机售价2000美元。", "This tri-fold phone costs $2,000.", "en"));
        assert!(!is_untranslated_prose("我买了一把三折伞。", "I bought a folding umbrella.", "en"));

        // [R2-P2-2] 负百分比动词等价放行 + 符号反转/改值严拦
        assert!(!is_untranslated_prose("Stock fell -5%.", "股价下跌5%。", "zh"));
        assert!(!is_untranslated_prose("Profit changed by -10%.", "利润下降了10%。", "zh"));
        assert!(is_untranslated_prose("Profit changed by -10%.", "利润上涨了10%。", "zh"));
        assert!(is_untranslated_prose("Discount is -10%.", "折扣为+10%。", "zh"));
        assert!(is_untranslated_prose("Change is -5%.", "变化为5%。", "zh"));

        // [R2-P3-1] 多词英文数词、we store payment records、后置 `$50 max`
        assert!(!is_untranslated_prose("最多200台服务器。", "Up to two hundred servers.", "en"));
        assert!(!is_untranslated_prose(
            "We store payment records securely; customers are not responsible for breaches.",
            "我们安全存储付款记录；客户不对数据泄露负责。",
            "zh"
        ));
        assert!(!is_untranslated_prose("退款上限为50美元。", "Refund is $50 max.", "en"));
        assert!(is_untranslated_prose("退款上限为50美元。", "Refund is $50 min.", "en"));

        // [R3-P0-1] 阿拉伯数字 + 空格 + 多字节中文词绝不可触发 UTF-8 字节边界 panic
        assert!(!is_untranslated_prose("请在 10 天内付款。", "Please pay within 10 days.", "en"));
        assert!(!is_untranslated_prose("共 50 名员工。", "50 employees in total.", "en"));
        assert!(!is_untranslated_prose("10 天后退款。", "Refund after 10 days.", "en"));

        // [R3-P2-1] 前置币号区间省略右币号（`$10-20` / `$10–20` / `$10 to 20` / `USD 10-20`）双向对称核对，且不误伤 `$12.50 -10%`
        assert!(!is_untranslated_prose("运费为10至20美元。", "Shipping costs $10–20.", "en"));
        assert!(!is_untranslated_prose("运费为10至20美元。", "Shipping costs $10-20.", "en"));
        assert!(!is_untranslated_prose("运费为10至20美元。", "Shipping costs $10 to 20.", "en"));
        assert!(!is_untranslated_prose("运费为10至20美元。", "Shipping costs USD 10-20.", "en"));
        assert!(is_untranslated_prose("Shipping costs $10-20.", "运费为10至99美元。", "zh"));
        assert!(is_untranslated_prose("Shipping costs $10 to 20.", "运费为10至99美元。", "zh"));
        assert!(!is_untranslated_prose("Price is $12.50 -10%.", "售价为12.50美元，降价10%。", "zh"));
    }
}
