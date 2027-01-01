use anyhow::{Context, Result, anyhow, bail};
use std::hash::Hasher;
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tracing::{info, warn};

use crate::clipboard;
use crate::desktop::{protocol::Region, runtime};
use crate::domain::observation::Snapshot;
use crate::messaging::reconcile::{Continuity, reconcile};

pub mod files;
mod navigation;

// Internal outbox hint. A quoted send must never navigate to a different chat.
tokio::task_local! { pub(crate) static QUOTE_TAG: Option<String>; }
tokio::task_local! { pub(crate) static GROUP_SEND: Option<bool>; }

fn guarded_send() -> bool {
    GROUP_SEND.try_with(Option::is_some).unwrap_or(false)
}

pub(crate) fn quote_tag(text: &str) -> String {
    use sha2::{Digest, Sha256};
    use unicode_normalization::UnicodeNormalization;
    let compact: String = text
        .nfkc()
        .filter(|c| !c.is_whitespace())
        .take(12)
        .collect();
    Sha256::digest(compact.as_bytes())[..12]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct CGPoint {
    pub x: f64,
    pub y: f64,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreateMouseEvent(
        source: *const std::ffi::c_void,
        mouse_type: u32,
        position: CGPoint,
        mouse_button: u32,
    ) -> *mut std::ffi::c_void;
    fn CGEventPost(tap: u32, event: *mut std::ffi::c_void);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: *mut std::ffi::c_void);
}

fn get_click_binary_path() -> std::path::PathBuf {
    if let Ok(path) = std::env::var("WECHAT_CLICK_BIN") {
        return std::path::PathBuf::from(path);
    }
    if let Ok(exe_path) = std::env::current_exe()
        && let Some(parent) = exe_path.parent()
    {
        let candidate = parent.join("wechat_click");
        if candidate.exists() {
            return candidate;
        }
    }
    std::path::PathBuf::from("bin/wechat_click")
}

/// 调用原生工具或 macOS 原生 CoreGraphics 发送鼠标单击事件
/// Presses a key combination through the click helper (cmd+v, cmd+a, cmd+c, return).
pub async fn key_press(combo: &str) -> Result<()> {
    key_press_with(&get_click_binary_path(), combo).await
}

async fn key_press_with(click_bin: &std::path::Path, combo: &str) -> Result<()> {
    let output = Command::new(click_bin)
        .kill_on_drop(true)
        .args(["key", combo])
        .output()
        .await
        .with_context(|| format!("执行 wechat_click key {combo} 失败"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        bail!(
            "wechat_click key {combo} 退出状态异常: {:?}: {stderr}",
            output.status.code()
        );
    }
    Ok(())
}

#[derive(Debug)]
pub enum InputError {
    Mismatch(String),
    NotFront,
    Failed(anyhow::Error),
}

impl std::fmt::Display for InputError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InputError::Mismatch(detail) => {
                write!(f, "发送前输入正文读回不一致（{detail}）")
            }
            InputError::NotFront => write!(f, "前台不是微信"),
            InputError::Failed(err) => write!(f, "{err:#}"),
        }
    }
}

impl std::error::Error for InputError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            InputError::Mismatch(_) | InputError::NotFront => None,
            InputError::Failed(err) => Some(err.as_ref()),
        }
    }
}

impl From<anyhow::Error> for InputError {
    fn from(err: anyhow::Error) -> Self {
        InputError::Failed(err)
    }
}

pub async fn clear_input() -> Result<()> {
    clear_input_with(&get_click_binary_path()).await
}

pub async fn clear_input_with(click_bin: &std::path::Path) -> Result<()> {
    let output = Command::new(click_bin)
        .kill_on_drop(true)
        .arg("clear-input")
        .output()
        .await
        .context("执行 wechat_click clear-input 失败")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        bail!(
            "wechat_click clear-input 退出状态异常: {:?}: {stderr}",
            output.status.code()
        );
    }
    Ok(())
}

pub async fn input_text(x: f64, y: f64, text: &str) -> Result<(), InputError> {
    input_text_with(&get_click_binary_path(), x, y, text).await
}

pub async fn input_text_with(
    click_bin: &std::path::Path,
    x: f64,
    y: f64,
    text: &str,
) -> Result<(), InputError> {
    let mut child = Command::new(click_bin)
        .kill_on_drop(true)
        .args(["input-text", &format!("{:.0}", x), &format!("{:.0}", y)])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| {
            InputError::Failed(anyhow::Error::new(e).context("启动 wechat_click input-text 失败"))
        })?;

    if let Some(mut stdin) = child.stdin.take() {
        tokio::io::AsyncWriteExt::write_all(&mut stdin, text.as_bytes())
            .await
            .map_err(|e| {
                InputError::Failed(anyhow::Error::new(e).context("向 wechat_click 写入 stdin 失败"))
            })?;
    }

    let output = child.wait_with_output().await.map_err(|e| {
        InputError::Failed(anyhow::Error::new(e).context("等待 wechat_click 执行完成失败"))
    })?;

    let status = output.status;
    let code = status.code().unwrap_or(-1);

    match code {
        0 => Ok(()),
        3 => Err(InputError::NotFront),
        4 => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail = stderr
                .lines()
                .find_map(|line| {
                    line.trim()
                        .strip_prefix("wechat_click: input_readback_mismatch:")
                })
                .map(|s| s.trim())
                .unwrap_or_else(|| stderr.trim())
                .to_string();
            Err(InputError::Mismatch(detail))
        }
        _ => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            Err(InputError::Failed(anyhow!(
                "wechat_click input-text 退出状态异常: {:?}: {stderr}",
                status.code()
            )))
        }
    }
}

pub async fn mouse_click(x: f64, y: f64) -> Result<()> {
    crate::desktop::overlay::click(x, y, false).await;
    let click_bin = get_click_binary_path();
    info!(
        "执行鼠标点击: ({}, {}) [工具: {:?}, 是否存在: {}]",
        x,
        y,
        click_bin,
        click_bin.exists()
    );
    if click_bin.exists() {
        let output = Command::new(&click_bin)
            .kill_on_drop(true)
            .args([&x.to_string(), &y.to_string()])
            .output()
            .await
            .context("执行 wechat_click 失败")?;
        info!("wechat_click 执行结果: {:?}", output.status);
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            if stderr.is_empty() {
                bail!("wechat_click 退出状态异常: {:?}", output.status.code());
            } else {
                bail!(
                    "wechat_click 退出状态异常: {:?}: {}",
                    output.status.code(),
                    stderr
                );
            }
        }
        crate::desktop::overlay::click(x, y, true).await;
        return Ok(());
    }

    let result = tokio::task::spawn_blocking(move || -> Result<()> {
        unsafe {
            let pt = CGPoint { x, y };
            // 1 = kCGEventLeftMouseDown, 2 = kCGEventLeftMouseUp, 0 = kCGMouseButtonLeft
            let down = CGEventCreateMouseEvent(std::ptr::null(), 1, pt, 0);
            let up = CGEventCreateMouseEvent(std::ptr::null(), 2, pt, 0);
            if !down.is_null() && !up.is_null() {
                CGEventPost(0, down); // 0 = kCGHIDEventTap
                std::thread::sleep(std::time::Duration::from_millis(60));
                CGEventPost(0, up);
            }
            if !down.is_null() {
                CFRelease(down);
            }
            if !up.is_null() {
                CFRelease(up);
            }
            if down.is_null() || up.is_null() {
                bail!("创建鼠标点击事件失败");
            }
            Ok(())
        }
    })
    .await
    .context("鼠标点击任务失败")?;
    if result.is_ok() {
        crate::desktop::overlay::click(x, y, true).await;
    }
    result
}

/// 执行一段 AppleScript 代码，通过 stdin 输入以避免 shell 转义与参数长度问题
async fn run_applescript(script: &str) -> Result<String> {
    let mut child = Command::new("osascript")
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("启动 osascript 进程失败")?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(script.as_bytes())
            .await
            .context("向 osascript stdin 写入脚本失败")?;
        drop(stdin);
    }

    let output = child
        .wait_with_output()
        .await
        .context("等待 osascript 执行失败")?;
    if !output.status.success() {
        let err_msg = String::from_utf8_lossy(&output.stderr);
        bail!("AppleScript 执行错误: {}", err_msg.trim());
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// 检查微信客户端是否正在运行
pub async fn is_wechat_running() -> Result<bool> {
    let script = r#"application "WeChat" is running"#;
    let res = run_applescript(script).await?;
    Ok(res == "true")
}

/// 获取微信当前主窗口屏幕位置与尺寸 (x, y, width, height)
pub async fn get_wechat_window_rect() -> Result<(f64, f64, f64, f64)> {
    let rect = query_wechat_window().await?.rect;
    Ok((rect.x, rect.y, rect.width, rect.height))
}

/// 获取微信当前窗口屏幕坐标原点 (x, y)
#[allow(dead_code)]
pub async fn get_wechat_window_pos() -> Result<(f64, f64)> {
    let (x, y, _, _) = get_wechat_window_rect().await?;
    Ok((x, y))
}

/// 前台激活微信窗口（不含任何按键）
pub async fn activate_wechat() -> Result<()> {
    let output = Command::new(get_click_binary_path())
        .kill_on_drop(true)
        .arg("activate")
        .output()
        .await
        .context("微信前台激活助手未就绪")?;
    if !output.status.success() {
        bail!(
            "微信前台激活失败 {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// 前台激活微信；仅在窗口过小或超出所有屏幕范围时调整窗口
pub async fn focus_wechat() -> Result<(f64, f64, f64, f64)> {
    if !is_wechat_running().await? {
        bail!("微信客户端未运行，请先启动并登录微信");
    }

    activate_wechat().await?;
    key_press("cmd+1").await?;
    tokio::time::sleep(tokio::time::Duration::from_millis(200)).await;
    let window = query_wechat_window().await?;
    let screens: Vec<WindowRect> = serde_json::from_str(&run_window_tool(&["--screens"]).await?)
        .context("无法解析屏幕范围 JSON")?;
    if let Some(target) = adjusted_window_rect(window.rect, &screens)? {
        // AX 窗口排序与 CGWindow 不同，以面积最大的窗口与查询工具保持一致。
        let script = format!(
            r#"
            tell application "System Events"
                tell process "WeChat"
                    set targetWin to missing value
                    set largestArea to 0
                    repeat with w in (every window)
                        set sz to size of w
                        set area to (item 1 of sz) * (item 2 of sz)
                        if area > largestArea then
                            set largestArea to area
                            set targetWin to w
                        end if
                    end repeat
                    if targetWin is missing value then error "未找到微信主窗口"
                    set size of targetWin to {{{}, {}}}
                    set position of targetWin to {{{}, {}}}
                end tell
            end tell
            "#,
            target.width.round(),
            target.height.round(),
            target.x.round(),
            target.y.round()
        );
        run_applescript(&script).await?;
        tokio::time::sleep(tokio::time::Duration::from_millis(200)).await;
        let after = query_wechat_window().await?.rect;
        if !resize_took_effect(after, target) {
            // 实机 2026-11-20：微信退出登录后只剩 280x380 的登录窗口，尺寸固定、放大不了；
            // 这时不是“窗口过小”，而是主窗口不在（多半未登录），不能继续点界面
            bail!(
                "{WECHAT_MAIN_WINDOW_UNAVAILABLE}: 微信主窗口不可用（窗口 {}x{}，放大无效），可能未登录，请先在微信里登录",
                after.width.round(),
                after.height.round()
            );
        }
    }
    get_wechat_window_rect().await
}

/// 只查询、不激活也不改窗口：微信最大的窗口是否已是可用的主窗口大小（登录后恢复的快速判断）
pub async fn wechat_main_window_looks_ready() -> bool {
    query_wechat_window()
        .await
        .is_ok_and(|w| w.rect.width + 20.0 >= 800.0 && w.rect.height + 20.0 >= 600.0)
}

/// 主窗口不可用（多半未登录）时报错的固定前缀，调用方据此区分“未登录”和其它失败
pub const WECHAT_MAIN_WINDOW_UNAVAILABLE: &str = "wechat_main_window_unavailable";

/// 调整窗口后是否真的变成了目标尺寸（容差 20 点）
fn resize_took_effect(after: WindowRect, target: WindowRect) -> bool {
    after.width + 20.0 >= target.width && after.height + 20.0 >= target.height
}

#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize)]
struct WindowRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl WindowRect {
    fn is_valid(self) -> bool {
        [
            self.x,
            self.y,
            self.width,
            self.height,
            self.x + self.width,
            self.y + self.height,
        ]
        .iter()
        .all(|value| value.is_finite())
            && self.width > 0.0
            && self.height > 0.0
    }
}

#[derive(Debug, serde::Deserialize)]
struct WechatWindow {
    window_id: u32,
    #[serde(flatten)]
    rect: WindowRect,
    on_screen: bool,
}

fn parse_wechat_window(json: &str) -> Result<WechatWindow> {
    let window: WechatWindow = serde_json::from_str(json).context("无法解析微信窗口 JSON")?;
    if window.window_id == 0 || !window.rect.is_valid() {
        bail!("微信窗口 JSON 包含无效的窗口 ID 或矩形");
    }
    Ok(window)
}

fn get_window_binary_path() -> std::path::PathBuf {
    if let Ok(exe_path) = std::env::current_exe()
        && let Some(parent) = exe_path.parent()
    {
        let candidate = parent.join("wechat_window");
        if candidate.exists() {
            return candidate;
        }
    }
    std::path::PathBuf::from("bin/wechat_window")
}

async fn run_window_tool(args: &[&str]) -> Result<String> {
    let output = crate::desktop::overlay::capture(
        Command::new(get_window_binary_path())
            .kill_on_drop(true)
            .args(args)
            .output(),
    )
    .await
    .context("执行 wechat_window 失败，请先运行 scripts/build.sh 编译原生工具")?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

async fn query_wechat_window() -> Result<WechatWindow> {
    let window = parse_wechat_window(&run_window_tool(&[]).await?)?;
    if window.on_screen {
        let rect = window.rect;
        crate::desktop::overlay::window(rect.x, rect.y, rect.width, rect.height).await;
    } else {
        crate::desktop::overlay::hide().await;
    }
    Ok(window)
}

/// 检查屏幕矩形的并集，允许窗口跨相邻屏幕及位于负坐标屏幕。
fn window_inside_screens(window: WindowRect, screens: &[WindowRect]) -> bool {
    let mut xs = vec![window.x, window.x + window.width];
    let mut ys = vec![window.y, window.y + window.height];
    for screen in screens {
        xs.extend(
            [screen.x, screen.x + screen.width]
                .into_iter()
                .filter(|x| *x > window.x && *x < window.x + window.width),
        );
        ys.extend(
            [screen.y, screen.y + screen.height]
                .into_iter()
                .filter(|y| *y > window.y && *y < window.y + window.height),
        );
    }
    xs.sort_by(f64::total_cmp);
    ys.sort_by(f64::total_cmp);
    xs.dedup();
    ys.dedup();
    xs.windows(2).all(|x_pair| {
        ys.windows(2).all(|y_pair| {
            let x = (x_pair[0] + x_pair[1]) / 2.0;
            let y = (y_pair[0] + y_pair[1]) / 2.0;
            screens.iter().any(|screen| {
                x >= screen.x
                    && x <= screen.x + screen.width
                    && y >= screen.y
                    && y <= screen.y + screen.height
            })
        })
    })
}

fn adjusted_window_rect(window: WindowRect, screens: &[WindowRect]) -> Result<Option<WindowRect>> {
    if !window.is_valid() || screens.is_empty() || screens.iter().any(|screen| !screen.is_valid()) {
        bail!("微信窗口或屏幕范围无效，无法安全调整窗口");
    }
    if window.width >= 800.0 && window.height >= 600.0 && window_inside_screens(window, screens) {
        return Ok(None);
    }
    let center_x = window.x + window.width / 2.0;
    let center_y = window.y + window.height / 2.0;
    let distance = |screen: &WindowRect| {
        (center_x - center_x.clamp(screen.x, screen.x + screen.width)).powi(2)
            + (center_y - center_y.clamp(screen.y, screen.y + screen.height)).powi(2)
    };
    let screen = screens
        .iter()
        .min_by(|a, b| distance(a).total_cmp(&distance(b)))
        .unwrap();
    let width = window.width.max(800.0).min(screen.width);
    let height = window.height.max(600.0).min(screen.height);
    Ok(Some(WindowRect {
        x: window.x.clamp(screen.x, screen.x + screen.width - width),
        y: window.y.clamp(screen.y, screen.y + screen.height - height),
        width,
        height,
    }))
}

/// 切换并打开指定联系人/群聊的会话窗口 (优先左侧最近会话列表 OCR 直达，fallback 到搜索栏)
pub async fn open_chat_conversation(recipient: &str) -> Result<()> {
    if recipient.trim().is_empty() {
        bail!("接收人不能为空");
    }

    if normalize_chat_name(recipient).is_empty() {
        bail!("接收人规范化后不能为空");
    }
    focus_wechat().await?;
    let window = query_wechat_window().await?;
    ensure_window_observable(&window)?;
    navigation::open(recipient, &window).await
}

#[derive(Debug)]
pub enum SendError {
    NotSent(anyhow::Error),
    Unknown(anyhow::Error),
}

impl std::fmt::Display for SendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SendError::NotSent(err) => {
                let s = format!("{err:#}");
                if s.contains("未触发发送") {
                    write!(f, "{s}")
                } else {
                    write!(f, "未触发发送: {s}")
                }
            }
            SendError::Unknown(err) => write!(f, "{err:#}"),
        }
    }
}

impl std::error::Error for SendError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            SendError::NotSent(err) => Some(err.as_ref()),
            SendError::Unknown(err) => Some(err.as_ref()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendFault {
    Click(Option<&'static str>),
    AfterEnter(Option<&'static str>),
}

tokio::task_local! {
    pub static TEST_FAULT: Option<SendFault>;
}

pub async fn with_test_send_fault<F, R>(fault: SendFault, f: F) -> R
where
    F: std::future::Future<Output = R>,
{
    TEST_FAULT.scope(Some(fault), f).await
}

/// 校验目标、定位会话、填入输入框并复核标题与窗口（不触发回车发送）。
async fn prepare_and_fill_input(recipient: &str, message: &str) -> Result<(), SendError> {
    if recipient.trim().is_empty() {
        return Err(SendError::NotSent(anyhow!("接收人不能为空")));
    }
    if message.trim().is_empty() {
        return Err(SendError::NotSent(anyhow!("消息内容不能为空")));
    }

    let started = std::time::Instant::now();
    // focus_wechat also pulls a partially off-screen window back inside the display.
    // Leaving its left edge hidden clips the search box, so OCR can no longer verify
    // the active chat and both reply sending and sales-assistant fill fail.
    focus_wechat().await.map_err(SendError::NotSent)?;
    let window = navigation::text_window(recipient)
        .await
        .map_err(SendError::NotSent)?;
    let located_ms = started.elapsed().as_millis() as u64;
    let input_x = window.rect.x + 450.0;
    let input_y = window.rect.y + window.rect.height - 80.0;
    info!("向聊天输入框输入正文: ({}, {})", input_x, input_y);
    if let Err(err) = input_text(input_x, input_y, message).await {
        return Err(SendError::NotSent(match err {
            InputError::Mismatch(detail) => {
                anyhow!("发送前输入正文读回不一致（{detail}），未触发发送")
            }
            InputError::NotFront => anyhow!("前台不是微信，未触发发送"),
            InputError::Failed(e) => e,
        }));
    }

    // Never clear a draft in another conversation if the user switched.
    let input_ms = started.elapsed().as_millis() as u64 - located_ms;
    if let Some(tag) = QUOTE_TAG.try_with(Clone::clone).ok().flatten() {
        navigation::verify_quote(&window, &tag)
            .await
            .map_err(SendError::NotSent)?;
    }
    verify_chat_title(recipient)
        .await
        .map_err(SendError::NotSent)?;
    navigation::unchanged_window(&window)
        .await
        .map_err(SendError::NotSent)?;
    tracing::info!(
        located_ms,
        input_ms,
        total_ms = started.elapsed().as_millis() as u64,
        "text_fill_timing"
    );
    Ok(())
}

fn is_transient_fill_interruption(detail: &str) -> bool {
    detail.contains("user_input_detected") || detail.contains("target_not_reached")
}

/// 销售助手模式专用：仅将话术填充到微信输入框，不触发回车发送，由人工核对后发出。
/// 人工刚点完面板按钮时鼠标可能仍在移动，底层动作会以 user_input_detected 中止本次点击；
/// 这里在未发送任何内容的前提下短暂退避重试，避免用户看到一次点击就失败。
pub async fn fill_input_only(recipient: &str, message: &str) -> Result<()> {
    info!("准备向 [{}] 输入框填充销售助手草稿...", recipient);
    const MAX_ATTEMPTS: u32 = 4;
    let mut last_detail = String::new();
    for attempt in 1..=MAX_ATTEMPTS {
        match prepare_and_fill_input(recipient, message).await {
            Ok(()) => {
                info!("已完成输入框填充，等待人工确认发送");
                return Ok(());
            }
            Err(err) => {
                let detail = format!("{err}");
                let transient = is_transient_fill_interruption(&detail);
                last_detail = detail;
                if transient && attempt < MAX_ATTEMPTS {
                    let delay_ms = 400 * u64::from(attempt);
                    tracing::info!(attempt, delay_ms, "输入框填充被人工操作打断，稍后重试");
                    tokio::time::sleep(std::time::Duration::from_millis(delay_ms)).await;
                    continue;
                }
                break;
            }
        }
    }
    if is_transient_fill_interruption(&last_detail) {
        anyhow::bail!(
            "填入输入框时检测到鼠标/键盘正在被操作，未写入也未发送；请松开鼠标稍等 1 秒后再点一次「放进微信」"
        );
    }
    anyhow::bail!("{last_detail}")
}

/// 发送微信消息给指定联系人或群组
pub async fn send_message(recipient: &str, message: &str) -> Result<(), SendError> {
    if let Some(fault) = TEST_FAULT.try_with(|f| *f).ok().flatten() {
        match fault {
            SendFault::Click(msg) => {
                let err_detail =
                    msg.unwrap_or("accessibility_permission_missing_for_executing_process");
                return Err(SendError::NotSent(anyhow!(
                    "wechat_click 退出状态异常: Some(1): {err_detail}"
                )));
            }
            SendFault::AfterEnter(msg) => {
                let err_detail = msg.unwrap_or("applescript execution failed after enter");
                return Err(SendError::Unknown(anyhow!("{err_detail}")));
            }
        }
    }

    info!("准备向 [{}] 发送微信消息...", recipient);
    let started = std::time::Instant::now();
    prepare_and_fill_input(recipient, message).await?;
    key_press("return").await.map_err(SendError::Unknown)?;
    tracing::info!(
        total_ms = started.elapsed().as_millis() as u64,
        "text_send_timing"
    );

    info!("已触发微信发送操作，送达状态未验证");
    Ok(())
}

/// 发送本机文件（路径已由 files::prepare_send_file 校验）。
/// 粘贴后先 OCR 输入框确认出现该文件，再复核标题后回车；任何一步失败都清空输入框且不回车。
pub async fn send_file(recipient: &str, file: &files::FileToSend) -> Result<()> {
    if !is_wechat_running().await? {
        bail!("微信客户端未运行，请先启动并登录微信");
    }
    info!("准备向 [{}] 发送文件 {}...", recipient, file.name);
    open_chat_conversation(recipient).await?;
    let (win_x, win_y, win_w, win_h) = get_wechat_window_rect().await?;
    mouse_click(win_x + 450.0, win_y + win_h - 80.0).await?;
    tokio::time::sleep(tokio::time::Duration::from_millis(350)).await;
    verify_chat_title(recipient).await?;

    // 先保存文本剪贴板；文件引用写入后，结束时恢复原文本。
    let mut clipboard_guard =
        clipboard::ClipboardGuard::replace(&format!("wechat-file-{}", uuid::Uuid::new_v4()))
            .await?;
    let send_result = async {
        // 输入框里残留的草稿不能和文件一起发出。
        clear_input().await?;
        set_clipboard_file(&file.path).await?;
        key_press("cmd+v").await?;
        tokio::time::sleep(tokio::time::Duration::from_millis(1000)).await;
        let lines =
            ocr_screen_region(win_x + 315.0, win_y + win_h - 160.0, win_w - 325.0, 150.0).await?;
        if !files::input_shows_file(&lines, &file.name) {
            let _ = clear_input().await;
            bail!("粘贴后输入框未出现文件 {}，已清空且未触发发送", file.name);
        }
        if let Err(error) = verify_chat_title(recipient).await {
            let _ = clear_input().await;
            return Err(error);
        }
        key_press("return").await?;
        Ok::<(), anyhow::Error>(())
    }
    .await;
    let restore_result = clipboard_guard.restore().await;
    if let Err(error) = &restore_result {
        warn!("发送文件后恢复剪贴板失败，将同步兜底: {error:#}");
    }
    send_result?;
    restore_result?;
    info!("已触发微信文件发送操作，送达状态未验证");
    Ok(())
}

/// 把一个文件引用写入通用剪贴板（与 Finder 拷贝文件相同的 NSURL 形式）。
async fn set_clipboard_file(path: &std::path::Path) -> Result<()> {
    let script = r#"ObjC.import('AppKit');
function run(argv) {
    const board = $.NSPasteboard.generalPasteboard;
    board.clearContents;
    const ok = board.writeObjects($([$.NSURL.fileURLWithPath(argv[0])]));
    return ok ? 'ok' : 'failed';
}"#;
    let output = Command::new("osascript")
        .kill_on_drop(true)
        .args(["-l", "JavaScript", "-e", script])
        .arg(path)
        .output()
        .await
        .context("执行文件剪贴板脚本失败")?;
    if !output.status.success() || String::from_utf8_lossy(&output.stdout).trim() != "ok" {
        bail!(
            "无法把文件写入剪贴板: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

/// 截取屏幕区域（点坐标）并 OCR，返回识别出的文字行。
async fn ocr_screen_region(x: f64, y: f64, width: f64, height: f64) -> Result<Vec<String>> {
    if width <= 0.0 || height <= 0.0 {
        bail!("截图区域无效");
    }
    let region = format!(
        "{},{},{},{}",
        x.round() as i64,
        y.round() as i64,
        width.round() as i64,
        height.round() as i64
    );
    let tmp_file = std::env::temp_dir().join(format!("wechat_input_{}.png", uuid::Uuid::new_v4()));
    let result = async {
        let status = crate::desktop::overlay::capture(
            Command::new("screencapture")
                .kill_on_drop(true)
                .args(["-R", &region, "-x"])
                .arg(&tmp_file)
                .status(),
        )
        .await
        .context("截取输入框失败")?;
        if !status.success() {
            bail!("截取输入框失败，已停止操作");
        }
        let output = Command::new(get_ocr_binary_path())
            .kill_on_drop(true)
            .arg(&tmp_file)
            .output()
            .await
            .context("执行输入框 OCR 失败")?;
        if !output.status.success() {
            bail!(
                "输入框 OCR 失败: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        let items: Vec<OcrItem> =
            serde_json::from_slice(&output.stdout).context("输入框 OCR 返回不是有效 JSON")?;
        Ok(items.into_iter().map(|item| item.text).collect())
    }
    .await;
    let _ = std::fs::remove_file(&tmp_file);
    result
}

/// Shape of a failed read-back for the log: lengths and containment only, never the text itself.
fn readback_mismatch_detail(actual: &str, expected: &str, sentinel: &str) -> String {
    let expected_len = expected.chars().count();
    if actual == sentinel {
        return format!("复制未取到输入框内容，应为 {expected_len} 字");
    }
    let contains = if actual.contains(expected) {
        "包含正文"
    } else {
        "不含正文"
    };
    format!(
        "读回 {} 字，应为 {expected_len} 字，{contains}",
        actual.chars().count()
    )
}

fn same_input_text(actual: &str, expected: &str) -> bool {
    let normalize = |text: &str| text.replace("\r\n", "\n").replace('\r', "\n");
    normalize(actual) == normalize(expected)
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct OcrItem {
    pub text: String,
    pub x: f64,
    pub y: f64,
}

fn is_name_boundary(c: char) -> bool {
    c.is_whitespace()
        || c.is_ascii_punctuation()
        || matches!(
            c,
            '，' | '。'
                | '、'
                | '；'
                | '：'
                | '！'
                | '？'
                | '“'
                | '”'
                | '‘'
                | '’'
                | '（'
                | '）'
                | '【'
                | '】'
                | '《'
                | '》'
                | '…'
                | '—'
                | '·'
        )
}

fn normalize_chat_name(name: &str) -> String {
    // 保留括号到人数后缀检查结束，避免先删掉右括号而留下数字。
    let name = name.trim_matches(|c| is_name_boundary(c) && !matches!(c, '(' | ')' | '（' | '）'));
    let mut without_count = name;
    for (open, close) in [('(', ')'), ('（', '）')] {
        if let Some(body) = name.strip_suffix(close)
            && let Some((prefix, count)) = body.rsplit_once(open)
            && !count.trim().is_empty()
            && count.trim().chars().all(|c| c.is_ascii_digit())
        {
            without_count = prefix;
            break;
        }
    }
    without_count.trim_matches(is_name_boundary).to_string()
}

#[derive(Debug)]
enum NameColumnMatch<'a> {
    Missing,
    Unique(&'a OcrItem),
    Ambiguous,
}

#[cfg(test)]
fn match_name_column<'a>(items: &'a [OcrItem], recipient: &str) -> NameColumnMatch<'a> {
    match_name_column_at_height(items, recipient, 580.)
}

fn match_name_column_at_height<'a>(
    items: &'a [OcrItem],
    recipient: &str,
    height: f64,
) -> NameColumnMatch<'a> {
    let recipient = normalize_chat_name(recipient);
    if recipient.is_empty() {
        return NameColumnMatch::Missing;
    }
    let mut ordered: Vec<_> = items
        .iter()
        .filter(|item| {
            item.x.is_finite()
                && item.y.is_finite()
                && (0.0..=1.0).contains(&item.x)
                && (0.0..=1.0).contains(&item.y)
        })
        .collect();
    ordered.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));

    // Use points rather than a fraction of the list height, so tall windows never merge rows.
    let mut groups: Vec<(f64, Option<&OcrItem>)> = Vec::new();
    for item in ordered {
        if let Some((_, name)) = groups
            .iter_mut()
            .find(|(base_y, _)| (item.y - base_y).abs() * height < 34.)
        {
            if name.is_none() && item.x <= 0.55 {
                *name = Some(item);
            }
        } else {
            groups.push((item.y, (item.x <= 0.55).then_some(item)));
        }
    }
    let mut matches = groups
        .into_iter()
        .filter_map(|(_, name)| name)
        .filter(|item| normalize_chat_name(&item.text) == recipient);
    match (matches.next(), matches.next()) {
        (Some(_), Some(_)) => NameColumnMatch::Ambiguous,
        (Some(item), None) => NameColumnMatch::Unique(item),
        _ => NameColumnMatch::Missing,
    }
}

fn title_matches_recipient(title: &str, recipient: &str) -> bool {
    let recipient = normalize_chat_name(recipient);
    !recipient.is_empty() && normalize_chat_name(title) == recipient
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF)
}

/// Tesseract 兜底时标题两侧常粘连图标/英文碎片；取最长连续中文片段作为候选。
/// 仍要求与接收人规范化后完全相等，不接受“包含”关系。
fn longest_cjk_run(text: &str) -> &str {
    let mut best = (0, 0);
    let mut start = None;
    for (index, c) in text.char_indices() {
        if is_cjk(c) {
            start.get_or_insert(index);
        } else if let Some(begin) = start.take()
            && index - begin > best.1 - best.0
        {
            best = (begin, index);
        }
    }
    if let Some(begin) = start
        && text.len() - begin > best.1 - best.0
    {
        best = (begin, text.len());
    }
    &text[best.0..best.1]
}

fn check_chat_title(title: &str, recipient: &str) -> Result<()> {
    if let Some(group) = GROUP_SEND.try_with(|value| *value).ok().flatten() {
        let has_count = [('(', ')'), ('（', '）')].into_iter().any(|(open, close)| {
            title
                .trim()
                .strip_suffix(close)
                .and_then(|body| body.rsplit_once(open))
                .is_some_and(|(_, count)| {
                    !count.trim().is_empty() && count.trim().chars().all(|ch| ch.is_ascii_digit())
                })
        });
        if group != has_count {
            bail!("聊天类型与目标不符，未触发发送");
        }
    }
    if !title_matches_recipient(title, recipient) {
        bail!(
            "聊天标题核验失败，接收人 [{}]，OCR 标题 [{}]，已停止操作",
            recipient,
            title
        );
    }
    Ok(())
}

/// 核验聊天区顶部标题的显示名称；这不是微信 ID 级身份核验。
pub async fn verify_chat_title(recipient: &str) -> Result<()> {
    if let Some(snapshot) = runtime::shared().snapshot(Region::Title, true).await? {
        ensure_native_snapshot_current(&snapshot).await?;
        return verify_title_items(native_items(&snapshot), recipient);
    }
    let window = query_wechat_window().await?;
    ensure_window_observable(&window)?;
    verify_title_items(navigation::legacy_title(&window).await?, recipient)
}

fn verify_title_items(mut items: Vec<OcrItem>, recipient: &str) -> Result<()> {
    // Keep the complete name area. Toolbar icons at the far right can be
    // recognized as a separate line, including letters and digits.
    items.retain(|i| (0.0..0.75).contains(&i.x));
    items.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    let title = items
        .iter()
        .map(|item| item.text.trim())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    check_chat_title(&title, recipient)
}

fn native_items(snapshot: &Snapshot) -> Vec<OcrItem> {
    snapshot
        .lines
        .iter()
        .map(|line| OcrItem {
            text: line.text.clone(),
            x: line.bounds.x,
            y: line.bounds.y,
        })
        .collect()
}

async fn ensure_native_snapshot_current(snapshot: &Snapshot) -> Result<()> {
    let current = query_wechat_window().await?;
    ensure_window_observable(&current)?;
    let window = &snapshot.window;
    if current.window_id != window.window_id
        || current.rect
            != (WindowRect {
                x: window.x,
                y: window.y,
                width: window.width,
                height: window.height,
            })
    {
        bail!("微信窗口在原生观察期间发生变化，已丢弃本轮结果");
    }
    Ok(())
}

pub fn get_ocr_binary_path() -> std::path::PathBuf {
    if let Ok(exe_path) = std::env::current_exe()
        && let Some(parent) = exe_path.parent()
    {
        let candidate = parent.join("wechat_ocr");
        if candidate.exists() {
            return candidate;
        }
    }
    std::path::PathBuf::from("bin/wechat_ocr")
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ChatSession {
    pub name: String,
    pub time: String,
    pub preview: String,
    pub click_x: f64,
    pub click_y: f64,
}

/// 对截图文件做快速内容摘要，用于判断界面是否发生变化，避免每次轮询都执行 OCR。
fn file_digest(path: &std::path::Path) -> Result<u64> {
    let mut file =
        std::fs::File::open(path).with_context(|| format!("无法读取截图 {}", path.display()))?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = std::io::Read::read(&mut file, &mut buffer)
            .with_context(|| format!("读取截图 {} 失败", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.write(&buffer[..read]);
    }
    Ok(hasher.finish())
}

/// 一帧会话列表截图；截图文件在 Drop 时删除。
struct SessionFrame {
    screenshot: SessionScreenshot,
    window: WechatWindow,
    pixels: PixelRect,
    list_crop_y: f64,
    list_crop_h: f64,
    click_x: f64,
    digest: u64,
}

async fn capture_session_frame() -> Result<SessionFrame> {
    if !is_wechat_running().await? {
        bail!("微信客户端未运行，请先启动并登录微信");
    }

    let window = query_wechat_window().await?;
    ensure_window_observable(&window)?;
    let crop = session_list_rect(window.rect)?;
    let tmp_file = SessionScreenshot(
        std::env::temp_dir().join(format!("wechat_sessions_{}.png", uuid::Uuid::new_v4())),
    );
    // 去掉窗口阴影，使图片边界与 CGWindow 的窗口点尺寸对应。
    let capture = crate::desktop::overlay::capture(
        Command::new("screencapture")
            .kill_on_drop(true)
            .args(["-l", &window.window_id.to_string(), "-x", "-o", "-t", "png"])
            .arg(&tmp_file.0)
            .output(),
    )
    .await
    .context("截图微信窗口失败，请在系统设置中授予屏幕录制权限")?;

    if !capture.status.success() {
        // 截图期间最小化时，优先报告暂停原因。
        if let Ok(current) = query_wechat_window().await {
            ensure_window_observable(&current)?;
        }
        bail!(
            "截图微信窗口失败，请在系统设置中授予屏幕录制权限: {}",
            String::from_utf8_lossy(&capture.stderr).trim()
        );
    }

    let (image_width, image_height) = screenshot_pixel_size(&tmp_file.0)?;
    let pixels = crop_pixel_rect(crop, window.rect, image_width, image_height)?;
    let digest = file_digest(&tmp_file.0)?;
    // 像素裁剪的边界经过取整，反算点坐标避免 Retina 下点击偏移。
    let scale_x = image_width as f64 / window.rect.width;
    let scale_y = image_height as f64 / window.rect.height;
    let list_crop_y = window.rect.y + pixels.y as f64 / scale_y;
    let list_crop_h = pixels.height as f64 / scale_y;
    let list_left = window.rect.x + pixels.x as f64 / scale_x;
    let list_width = pixels.width as f64 / scale_x;
    let click_x = (window.rect.x + 150.0).clamp(list_left, list_left + list_width / 2.0);
    Ok(SessionFrame {
        screenshot: tmp_file,
        window,
        pixels,
        list_crop_y,
        list_crop_h,
        click_x,
        digest,
    })
}

async fn parse_session_frame(frame: &SessionFrame) -> Result<Vec<ChatSession>> {
    let ocr_bin = get_ocr_binary_path();
    let ocr_output = Command::new(&ocr_bin)
        .kill_on_drop(true)
        .arg(&frame.screenshot.0)
        .args([
            "--crop",
            &frame.pixels.x.to_string(),
            &frame.pixels.y.to_string(),
            &frame.pixels.width.to_string(),
            &frame.pixels.height.to_string(),
        ])
        .output()
        .await
        .context("执行 OCR 解析会话列表失败")?;

    if !ocr_output.status.success() {
        let err = String::from_utf8_lossy(&ocr_output.stderr);
        bail!("OCR 会话列表识别失败: {}", err);
    }

    let raw_json = String::from_utf8_lossy(&ocr_output.stdout);
    let items: Vec<OcrItem> =
        serde_json::from_str(raw_json.trim()).context("OCR 返回不是有效 JSON")?;

    let current = query_wechat_window().await?;
    ensure_window_observable(&current)?;
    if current.window_id != frame.window.window_id || current.rect != frame.window.rect {
        bail!("微信窗口位置或尺寸已变化，本轮后台观察跳过");
    }
    Ok(group_recent_sessions(
        items,
        frame.click_x,
        frame.list_crop_y,
        frame.list_crop_h,
    ))
}

/// 获取当前微信左侧最近会话列表及各会话的最新消息预览
pub(crate) struct SessionRead {
    pub sessions: Vec<ChatSession>,
    pub observation: Option<Snapshot>,
}

pub(crate) async fn read_session_observation() -> Result<SessionRead> {
    if let Some(snapshot) = runtime::shared().snapshot(Region::Sessions, false).await? {
        ensure_native_snapshot_current(&snapshot).await?;
        let window = &snapshot.window;
        let sessions = group_recent_sessions(
            native_items(&snapshot),
            window.x
                + snapshot.region.x * window.width
                + snapshot.region.width * window.width / 3.0,
            window.y + snapshot.region.y * window.height,
            snapshot.region.height * window.height,
        );
        return Ok(SessionRead {
            sessions,
            observation: Some(snapshot),
        });
    }
    let frame = capture_session_frame().await?;
    Ok(SessionRead {
        sessions: parse_session_frame(&frame).await?,
        observation: None,
    })
}

struct SessionScreenshot(std::path::PathBuf);

impl Drop for SessionScreenshot {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn ensure_window_observable(window: &WechatWindow) -> Result<()> {
    if !window.on_screen {
        bail!("微信窗口已最小化，后台观察暂停");
    }
    Ok(())
}

fn session_list_rect(window: WindowRect) -> Result<WindowRect> {
    let rect = WindowRect {
        x: 65.0,
        y: 60.0,
        width: (window.width - 65.0).min(250.0),
        height: window.height - 60.0,
    };
    if !window.is_valid() || !rect.is_valid() {
        bail!("微信窗口过小，无法截取会话列表，后台观察暂停");
    }
    Ok(rect)
}

#[derive(Debug, PartialEq)]
struct PixelRect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

fn crop_pixel_rect(
    crop: WindowRect,
    window: WindowRect,
    image_width: u32,
    image_height: u32,
) -> Result<PixelRect> {
    if !window.is_valid()
        || !crop.is_valid()
        || image_width == 0
        || image_height == 0
        || crop.x < 0.0
        || crop.y < 0.0
        || crop.x + crop.width > window.width
        || crop.y + crop.height > window.height
    {
        bail!("会话列表裁剪范围或截图像素尺寸无效");
    }
    let scale_x = image_width as f64 / window.width;
    let scale_y = image_height as f64 / window.height;
    let x = (crop.x * scale_x).round() as u32;
    let y = (crop.y * scale_y).round() as u32;
    let right = ((crop.x + crop.width) * scale_x)
        .round()
        .min(image_width as f64) as u32;
    let bottom = ((crop.y + crop.height) * scale_y)
        .round()
        .min(image_height as f64) as u32;
    if right <= x || bottom <= y {
        bail!("会话列表裁剪后的图片为空");
    }
    Ok(PixelRect {
        x,
        y,
        width: right - x,
        height: bottom - y,
    })
}

fn screenshot_pixel_size(path: &std::path::Path) -> Result<(u32, u32)> {
    use std::io::Read;
    let mut header = [0u8; 24];
    std::fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut header))
        .context("无法读取微信窗口截图，请检查屏幕录制权限")?;
    if &header[..8] != b"\x89PNG\r\n\x1a\n" || &header[12..16] != b"IHDR" {
        bail!("微信窗口截图不是有效 PNG，请检查屏幕录制权限");
    }
    let width = u32::from_be_bytes(header[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(header[20..24].try_into().unwrap());
    if width == 0 || height == 0 {
        bail!("微信窗口截图为空，请检查屏幕录制权限");
    }
    Ok((width, height))
}

fn group_recent_sessions(
    mut items: Vec<OcrItem>,
    click_x: f64,
    list_crop_y: f64,
    list_crop_h: f64,
) -> Vec<ChatSession> {
    items.sort_by(|a, b| a.y.partial_cmp(&b.y).unwrap_or(std::cmp::Ordering::Equal));

    struct RawSessionGroup {
        base_y: f64,
        name: String,
        time: String,
        preview_parts: Vec<String>,
    }

    let mut groups: Vec<RawSessionGroup> = Vec::new();

    for item in items {
        let mut placed = false;
        for g in &mut groups {
            if (item.y - g.base_y).abs() < 0.08 {
                if item.x > 0.55 && g.time.is_empty() {
                    g.time = item.text.clone();
                } else if g.name.is_empty() && item.x <= 0.55 {
                    g.name = item.text.clone();
                } else {
                    g.preview_parts.push(item.text.clone());
                }
                placed = true;
                break;
            }
        }

        if !placed {
            let mut new_g = RawSessionGroup {
                base_y: item.y,
                name: String::new(),
                time: String::new(),
                preview_parts: Vec::new(),
            };
            if item.x > 0.55 {
                new_g.time = item.text;
            } else {
                new_g.name = item.text;
            }
            groups.push(new_g);
        }
    }

    let mut result = Vec::new();
    for g in groups {
        if g.name.trim().is_empty() {
            continue;
        }
        let target_y = list_crop_y + (g.base_y * list_crop_h) + 6.0;
        result.push(ChatSession {
            name: g.name.trim().to_string(),
            time: g.time.trim().to_string(),
            preview: g.preview_parts.join(" ").trim().to_string(),
            click_x,
            click_y: target_y,
        });
    }

    result
}

/// 聊天区域截图；文件在 Drop 时删除。
enum ChatFrame {
    Legacy {
        screenshot: ChatScreenshot,
        digest: u64,
    },
    Native(Snapshot),
}

impl ChatFrame {
    fn digest(&self) -> u64 {
        match self {
            Self::Legacy { digest, .. } => *digest,
            Self::Native(snapshot) => {
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                hasher.write(snapshot.digest.as_bytes());
                hasher.finish()
            }
        }
    }

    fn epoch(&self) -> String {
        match self {
            Self::Native(snapshot) => snapshot.epoch.clone(),
            Self::Legacy { .. } => "legacy".into(),
        }
    }
}

struct ChatScreenshot(std::path::PathBuf);

impl Drop for ChatScreenshot {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn chat_text_rect(window: WindowRect) -> Result<WindowRect> {
    let rect = WindowRect {
        x: window.x + 315.0,
        y: window.y + 60.0,
        width: window.width - 325.0,
        height: window.height - 220.0,
    };
    if !window.is_valid() || !rect.is_valid() {
        bail!("微信窗口过小，无法截取聊天正文");
    }
    Ok(rect)
}

async fn capture_chat_frame() -> Result<ChatFrame> {
    capture_chat_frame_with(false).await
}

async fn capture_chat_frame_with(refresh: bool) -> Result<ChatFrame> {
    if let Some(snapshot) = runtime::shared().snapshot(Region::Chat, refresh).await? {
        ensure_native_snapshot_current(&snapshot).await?;
        return Ok(ChatFrame::Native(snapshot));
    }
    let (win_x, win_y, win_w, win_h) = get_wechat_window_rect().await?;

    // 计算右侧真实聊天气泡区域：
    // 微信左侧导航栏 (~65px) + 会话列表栏 (~250px) 共约 315px
    // 避开顶部标题栏 (~60pt) 与底部工具栏、输入框 (~160pt)。
    let chat = chat_text_rect(WindowRect {
        x: win_x,
        y: win_y,
        width: win_w,
        height: win_h,
    })?;
    let chat_x = chat.x.round() as i64;
    let chat_y = chat.y.round() as i64;
    let chat_w = chat.width.round() as i64;
    let chat_h = chat.height.round() as i64;

    info!(
        "读取聊天区域几何坐标: ({}, {}, {}, {})",
        chat_x, chat_y, chat_w, chat_h
    );

    let tmp_file = ChatScreenshot(
        std::env::temp_dir().join(format!("wechat_chat_{}.png", uuid::Uuid::new_v4())),
    );

    // 调用系统 screencapture
    let cap_status = crate::desktop::overlay::capture(
        Command::new("screencapture")
            .kill_on_drop(true)
            .args([
                "-R",
                &format!("{},{},{},{}", chat_x, chat_y, chat_w, chat_h),
                "-x",
            ])
            .arg(&tmp_file.0)
            .status(),
    )
    .await
    .context("执行 screencapture 失败")?;

    if !cap_status.success() {
        bail!("截取聊天区域失败");
    }

    let digest = file_digest(&tmp_file.0)?;
    Ok(ChatFrame::Legacy {
        screenshot: tmp_file,
        digest,
    })
}

async fn parse_chat_frame(frame: &ChatFrame) -> Result<Vec<String>> {
    let screenshot = match frame {
        ChatFrame::Native(snapshot) => {
            return Ok(snapshot
                .lines
                .iter()
                .map(|line| line.text.trim().to_owned())
                .collect());
        }
        ChatFrame::Legacy { screenshot, .. } => screenshot,
    };
    let ocr_bin = get_ocr_binary_path();
    let ocr_output = Command::new(&ocr_bin)
        .kill_on_drop(true)
        .arg(&screenshot.0)
        .output()
        .await
        .context("执行 wechat_ocr 失败")?;

    if !ocr_output.status.success() {
        let err = String::from_utf8_lossy(&ocr_output.stderr);
        bail!("Apple Vision OCR 识别失败: {}", err);
    }

    let raw_json = String::from_utf8_lossy(&ocr_output.stdout);
    info!("OCR 识别输出长度: {} 字节", raw_json.len());
    let items: Vec<OcrItem> =
        serde_json::from_str(raw_json.trim()).context("OCR 返回不是有效 JSON")?;

    Ok(items
        .into_iter()
        .map(|item| item.text.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect())
}

/// 读取指定联系人/群聊（或当前打开窗口）的聊天记录文字（纯净右侧气泡区域）
pub async fn read_chat_messages(recipient: Option<&str>) -> Result<Vec<String>> {
    Ok(read_chat_observation(recipient).await?.text_lines)
}

pub(crate) struct ChatRead {
    pub text_lines: Vec<String>,
    pub observation: Option<Snapshot>,
}

pub(crate) async fn read_chat_observation(recipient: Option<&str>) -> Result<ChatRead> {
    if !is_wechat_running().await? {
        bail!("微信客户端未运行，请先启动并登录微信");
    }

    if let Some(target) = recipient {
        open_chat_conversation(target).await?;
        verify_chat_title(target).await?;
    } else {
        focus_wechat().await?;
    }

    let frame = capture_chat_frame().await?;
    if let Some(target) = recipient {
        verify_frame_title(&frame, target).await?;
    }
    let text_lines = parse_chat_frame(&frame).await?;
    let observation = match frame {
        ChatFrame::Native(snapshot) => Some(snapshot),
        ChatFrame::Legacy { .. } => None,
    };
    Ok(ChatRead {
        text_lines,
        observation,
    })
}

/// 当前活动聊天探测结果（销售助手模式使用；调用方不应据此激活或改动微信窗口）。
pub struct ActiveChatProbe {
    pub window: (f64, f64, f64, f64),
    pub recipient: Option<String>,
    pub title: Option<String>,
    pub text_lines: Vec<String>,
}

fn title_text_from_native(items: &[crate::domain::observation::TextObservation]) -> Option<String> {
    let mut items: Vec<_> = items
        .iter()
        .filter(|item| (0.0..0.75).contains(&item.bounds.x))
        .collect();
    items.sort_by(|a, b| {
        a.bounds
            .y
            .total_cmp(&b.bounds.y)
            .then(a.bounds.x.total_cmp(&b.bounds.x))
    });
    let title = items
        .iter()
        .map(|item| item.text.trim())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (!title.is_empty()).then_some(title)
}

fn title_text_from_items(mut items: Vec<OcrItem>) -> Option<String> {
    items.retain(|i| (0.0..0.75).contains(&i.x));
    items.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    let title = items
        .iter()
        .map(|item| item.text.trim())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    (!title.is_empty()).then_some(title)
}

/// 读取当前微信活动会话（窗口坐标、会话标题与可见对话文字），不抢占前台焦点。
pub async fn inspect_active_chat() -> Result<ActiveChatProbe> {
    if !is_wechat_running().await? {
        bail!("微信客户端未运行，请先启动并登录微信");
    }
    let window = query_wechat_window().await?;
    ensure_window_observable(&window)?;
    let frame = capture_chat_frame_with(true).await?;
    let title = match &frame {
        ChatFrame::Native(snapshot) => title_text_from_native(&snapshot.title_lines),
        ChatFrame::Legacy { .. } => title_text_from_items(navigation::legacy_title(&window).await?),
    };
    let text_lines = parse_chat_frame(&frame).await?;
    let recipient = title
        .as_deref()
        .map(normalize_chat_name)
        .filter(|name| !name.is_empty());
    Ok(ActiveChatProbe {
        window: (
            window.rect.x,
            window.rect.y,
            window.rect.width,
            window.rect.height,
        ),
        recipient,
        title,
        text_lines,
    })
}

/// 从自己的微信资料卡 OCR 文本里取昵称：资料卡上“微信号：...”上一行就是昵称。
fn parse_profile_nickname(items: &[OcrItem]) -> Result<String> {
    let id_line = items
        .iter()
        .filter(|item| item.text.contains("微信号"))
        .min_by(|a, b| a.y.total_cmp(&b.y))
        .context("资料卡上未识别到微信号")?;
    let mut candidates: Vec<&OcrItem> = items
        .iter()
        .filter(|item| {
            item.y < id_line.y - 0.001
                && id_line.y - item.y <= 0.12
                && (item.x - id_line.x).abs() <= 0.15
                && !item.text.contains("微信号")
                && !item.text.contains("地区")
        })
        .collect();
    candidates.sort_by(|a, b| b.y.total_cmp(&a.y));
    let raw = candidates
        .first()
        .map(|item| item.text.trim())
        .context("资料卡上未识别到昵称")?;
    let nickname = raw
        .trim_matches(|c: char| {
            c.is_whitespace()
                || c.is_ascii_punctuation()
                || matches!(
                    c,
                    '『' | '』'
                        | '「'
                        | '」'
                        | '【'
                        | '】'
                        | '“'
                        | '”'
                        | '‘'
                        | '’'
                        | '，'
                        | '。'
                        | '、'
                        | '；'
                        | '：'
                        | '！'
                        | '？'
                        | '·'
                )
        })
        .trim();
    if nickname.is_empty() || nickname.chars().count() > 64 {
        bail!("资料卡上的微信昵称无效");
    }
    Ok(nickname.to_string())
}

/// 读取当前登录微信的昵称：点开左上角自己的头像读取资料卡，再点聊天区关闭资料卡。
/// 调用方应缓存结果，只在首次登录或缓存缺失时调用，避免反复打扰微信界面。
pub async fn detect_logged_in_nickname() -> Result<String> {
    if !is_wechat_running().await? {
        bail!("微信客户端未运行，请先启动并登录微信");
    }
    focus_wechat().await?;
    let window = query_wechat_window().await?;
    ensure_window_observable(&window)?;
    // 主窗口左上角自己的头像（窗口相对坐标，微信 4.1.15/4.2.1 实测）。
    let avatar_x = window.rect.x + 30.0;
    let avatar_y = window.rect.y + 65.0;
    mouse_click(avatar_x, avatar_y).await?;
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    let tmp_file =
        std::env::temp_dir().join(format!("wechat_profile_{}.png", uuid::Uuid::new_v4()));
    let read = async {
        // 资料卡是独立浮层窗口，截微信主窗口拍不到它；只截主窗口左上角资料卡所在区域。
        let region = format!(
            "{},{},{},{}",
            (window.rect.x + 40.0).round() as i64,
            (window.rect.y + 35.0).round() as i64,
            310,
            350
        );
        let status = crate::desktop::overlay::capture(
            Command::new("screencapture")
                .kill_on_drop(true)
                .args(["-R", &region, "-x"])
                .arg(&tmp_file)
                .status(),
        )
        .await
        .context("截图微信资料卡失败")?;
        if !status.success() {
            bail!("截图微信资料卡失败，请在系统设置中授予屏幕录制权限");
        }
        let output = Command::new(get_ocr_binary_path())
            .kill_on_drop(true)
            .arg(&tmp_file)
            .output()
            .await
            .context("执行资料卡 OCR 失败")?;
        if !output.status.success() {
            bail!(
                "资料卡 OCR 失败: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        let items: Vec<OcrItem> =
            serde_json::from_slice(&output.stdout).context("资料卡 OCR 返回不是有效 JSON")?;
        parse_profile_nickname(&items)
    }
    .await;
    // 点击右侧聊天区域关闭资料卡，不切换当前会话、不触碰输入框。
    let dismiss_x = window.rect.x + window.rect.width * 0.78;
    let dismiss_y = window.rect.y + window.rect.height * 0.30;
    let _ = mouse_click(dismiss_x, dismiss_y).await;
    let _ = std::fs::remove_file(&tmp_file);
    read
}

async fn verify_frame_title(frame: &ChatFrame, target: &str) -> Result<()> {
    match frame {
        ChatFrame::Native(snapshot) => verify_title_items(
            snapshot
                .title_lines
                .iter()
                .map(|line| OcrItem {
                    text: line.text.clone(),
                    x: line.bounds.x,
                    y: line.bounds.y,
                })
                .collect(),
            target,
        ),
        ChatFrame::Legacy { .. } => verify_chat_title(target).await,
    }
}

/// 长轮询等待新消息到达：
/// - 若 recipient 填入指定好友/群聊：专门监听该会话的新增消息
/// - 若 recipient 为空或 None：全局监听左侧会话列表，任何好友/群聊发来新消息时自动捕获，并点击打开该会话提取完整聊天内容
pub async fn wait_for_new_message(
    recipient: Option<&str>,
    timeout_seconds: u64,
) -> Result<Option<String>> {
    if !is_wechat_running().await? {
        bail!("微信客户端未运行，请先启动并登录微信");
    }

    let timeout = std::time::Duration::from_secs(timeout_seconds.max(5));
    let start = std::time::Instant::now();

    if let Some(target) = recipient.filter(|r| !r.trim().is_empty()) {
        // === 模式 A：单目标会话长轮询 ===
        info!(
            "开始长轮询监听目标 [{}] 的新消息，超时设定: {} 秒",
            target, timeout_seconds
        );
        open_chat_conversation(target).await?;

        let initial_frame = capture_chat_frame().await?;
        verify_frame_title(&initial_frame, target).await?;
        let mut last_digest = initial_frame.digest();
        let mut epoch = initial_frame.epoch();
        let mut previous_lines = parse_chat_frame(&initial_frame).await?;

        while start.elapsed() < timeout {
            tokio::time::sleep(tokio::time::Duration::from_millis(1500)).await;

            // 先比较截图摘要；界面没变化就不跑 OCR。
            let frame = capture_chat_frame().await?;
            if frame.digest() == last_digest && frame.epoch() == epoch {
                continue;
            }
            // A manually switched chat must never be attributed to the old target.
            verify_frame_title(&frame, target).await?;
            last_digest = frame.digest();
            let current_lines = parse_chat_frame(&frame).await?;
            let result = reconcile(&previous_lines, &current_lines, frame.epoch() == epoch);
            epoch = frame.epoch();
            previous_lines = current_lines;
            if matches!(result.continuity, Continuity::Gap | Continuity::Ambiguous) {
                return Ok(Some("会话文字连续性无法确认，可能有滚动、窗口重建或重复正文；需要重新读取，未判定为新入站消息".into()));
            }
            let new_lines = result.new_lines;

            if !new_lines.is_empty() {
                let combined = new_lines.join("\n");
                info!("监听到会话文字变化，共 {} 行", new_lines.len());
                return Ok(Some(combined));
            }
        }

        Ok(None)
    } else {
        // === 模式 B：全局会话收件箱长轮询（支持任意好友/群聊新消息自动感知） ===
        info!(
            "开始全局长轮询监听微信新消息（收件箱模式），超时设定: {} 秒",
            timeout_seconds
        );

        // 获取初始会话列表基线和截图摘要
        let initial_frame = capture_session_frame().await?;
        let mut last_digest = initial_frame.digest;
        let initial_sessions = parse_session_frame(&initial_frame).await?;
        // 保存 key: name -> (time, preview)
        let mut session_baseline: std::collections::HashMap<String, (String, String)> =
            std::collections::HashMap::new();
        for s in initial_sessions {
            session_baseline.insert(s.name, (s.time, s.preview));
        }

        while start.elapsed() < timeout {
            tokio::time::sleep(tokio::time::Duration::from_millis(1800)).await;

            // 先比较截图摘要；界面没变化就不跑 OCR。
            let frame = capture_session_frame().await?;
            if frame.digest == last_digest {
                continue;
            }
            last_digest = frame.digest;
            let current_sessions = parse_session_frame(&frame).await?;
            for s in current_sessions {
                let is_changed = match session_baseline.get(&s.name) {
                    Some((old_time, old_preview)) => {
                        // 时间变动或最新消息预览变动且非空
                        (!s.preview.is_empty() && s.preview != *old_preview)
                            || (!s.time.is_empty() && s.time != *old_time)
                    }
                    None => {
                        // 新冒出的置顶会话且有消息
                        !s.preview.is_empty()
                    }
                };

                if is_changed {
                    info!("检测到会话列表变化，尝试安全打开会话...");
                    // 后台截图坐标可能被其他窗口遮挡，须激活微信并核验会话身份。
                    if let Err(error) = open_chat_conversation(&s.name).await {
                        return Ok(Some(format!(
                            "检测到会话 [{}] 的列表变化：\n【时间】: {}\n【消息摘要】: {}\n未能安全打开会话，未读取聊天气泡\n【错误原因】: {error:#}",
                            s.name, s.time, s.preview
                        )));
                    }

                    // 读取该会话的右侧真实气泡记录
                    let full_chat = read_chat_messages(Some(&s.name)).await?;
                    let recent_bubbles = if full_chat.len() > 5 {
                        full_chat[full_chat.len() - 5..].join("\n")
                    } else {
                        full_chat.join("\n")
                    };

                    let result_msg = format!(
                        "观察到会话 [{}] 的列表变化（未确认收发方向）：\n【时间】: {}\n【列表摘要】: {}\n【可见聊天文字】:\n{}",
                        s.name, s.time, s.preview, recent_bubbles
                    );
                    return Ok(Some(result_msg));
                }
            }
        }

        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, width: f64, height: f64) -> WindowRect {
        WindowRect {
            x,
            y,
            width,
            height,
        }
    }

    fn item(text: &str, x: f64, y: f64) -> OcrItem {
        OcrItem {
            text: text.into(),
            x,
            y,
        }
    }

    #[test]
    fn window_json_preserves_actual_geometry_and_visibility() {
        for on_screen in [true, false] {
            let json = format!(
                r#"{{"window_id":42,"x":-1200.5,"y":80,"width":950,"height":680,"on_screen":{on_screen}}}"#
            );
            let window = parse_wechat_window(&json).unwrap();
            assert_eq!(window.window_id, 42);
            assert_eq!(window.rect, rect(-1200.5, 80.0, 950.0, 680.0));
            assert_eq!(window.on_screen, on_screen);
            let result = ensure_window_observable(&window);
            if on_screen {
                result.unwrap();
            } else {
                assert_eq!(
                    result.unwrap_err().to_string(),
                    "微信窗口已最小化，后台观察暂停"
                );
            }
        }
    }

    #[test]
    fn window_json_rejects_missing_malformed_or_invalid_fields() {
        for json in [
            "not json",
            r#"{"window_id":42,"x":0,"y":0,"width":950,"height":680}"#,
            r#"{"window_id":0,"x":0,"y":0,"width":950,"height":680,"on_screen":true}"#,
            r#"{"window_id":42,"x":0,"y":0,"width":0,"height":680,"on_screen":true}"#,
            r#"{"window_id":42,"x":0,"y":0,"width":950,"height":-680,"on_screen":true}"#,
            r#"{"window_id":"42","x":0,"y":0,"width":950,"height":680,"on_screen":true}"#,
        ] {
            assert!(parse_wechat_window(json).is_err(), "{json}");
        }
    }

    #[test]
    fn valid_windows_on_negative_screens_and_across_screens_are_unchanged() {
        let screens = [
            rect(-1440.0, 0.0, 1440.0, 900.0),
            rect(0.0, 0.0, 1440.0, 900.0),
        ];
        for window in [
            rect(-1300.0, 80.0, 950.0, 680.0),
            rect(-400.0, 0.0, 950.0, 900.0),
        ] {
            assert_eq!(adjusted_window_rect(window, &screens).unwrap(), None);
        }
    }

    #[test]
    fn screen_gaps_are_not_treated_as_visible_window_area() {
        let screens = [
            rect(-1440.0, 0.0, 1440.0, 900.0),
            rect(100.0, 0.0, 1440.0, 900.0),
        ];
        let window = rect(-400.0, 80.0, 950.0, 680.0);
        assert!(!window_inside_screens(window, &screens));
        let adjusted = adjusted_window_rect(window, &screens).unwrap().unwrap();
        assert!(window_inside_screens(adjusted, &screens));
    }

    #[test]
    fn offscreen_and_small_windows_are_adjusted_only_as_needed() {
        let screens = [
            rect(-1440.0, 0.0, 1440.0, 900.0),
            rect(0.0, 0.0, 1440.0, 900.0),
        ];
        assert_eq!(
            adjusted_window_rect(rect(-1500.0, 80.0, 950.0, 680.0), &screens).unwrap(),
            Some(rect(-1440.0, 80.0, 950.0, 680.0))
        );
        assert_eq!(
            adjusted_window_rect(rect(-1300.0, 80.0, 700.0, 500.0), &screens).unwrap(),
            Some(rect(-1300.0, 80.0, 800.0, 600.0))
        );
        assert_eq!(
            adjusted_window_rect(rect(100.0, 100.0, 950.0, 680.0), &screens).unwrap(),
            None
        );
        assert_eq!(
            adjusted_window_rect(rect(100.0, 100.0, 800.0, 600.0), &screens).unwrap(),
            None
        );
    }

    #[test]
    fn resize_that_does_not_take_means_main_window_unavailable() {
        let target = rect(31.0, 124.0, 800.0, 600.0);
        // 实机登录窗口：放大后仍是 280x380
        assert!(!resize_took_effect(
            rect(400.0, 301.0, 280.0, 380.0),
            target
        ));
        assert!(resize_took_effect(rect(31.0, 124.0, 800.0, 600.0), target));
        assert!(resize_took_effect(rect(31.0, 124.0, 790.0, 590.0), target));
        // 小屏幕：目标就是屏幕大小，放大到屏幕即算成功
        let small = rect(0.0, 0.0, 640.0, 480.0);
        assert!(resize_took_effect(small, small));
    }

    #[test]
    fn partially_offscreen_window_is_pulled_back_for_input() {
        let screens = [rect(0.0, 0.0, 1280.0, 1024.0)];
        let window = rect(-179.0, 83.0, 880.0, 640.0);
        assert!(!window_inside_screens(window, &screens));
        assert_eq!(
            adjusted_window_rect(window, &screens).unwrap(),
            Some(rect(0.0, 83.0, 880.0, 640.0))
        );
    }

    #[test]
    fn window_adjustment_handles_small_screens_and_rejects_invalid_bounds() {
        let screen = rect(0.0, 0.0, 640.0, 480.0);
        assert_eq!(
            adjusted_window_rect(rect(100.0, 100.0, 700.0, 500.0), &[screen]).unwrap(),
            Some(screen)
        );
        assert!(adjusted_window_rect(screen, &[]).is_err());
        assert!(adjusted_window_rect(screen, &[rect(0.0, 0.0, 0.0, 480.0)]).is_err());
        assert!(adjusted_window_rect(rect(f64::NAN, 0.0, 800.0, 600.0), &[screen]).is_err());
    }

    #[test]
    fn session_crop_uses_actual_image_scale_for_retina_and_standard_displays() {
        let window = rect(-1300.0, 80.0, 950.0, 680.0);
        let crop = session_list_rect(window).unwrap();
        assert_eq!(crop, rect(65.0, 60.0, 250.0, 620.0));
        for scale in [1, 2] {
            assert_eq!(
                crop_pixel_rect(crop, window, 950 * scale, 680 * scale).unwrap(),
                PixelRect {
                    x: 65 * scale,
                    y: 60 * scale,
                    width: 250 * scale,
                    height: 620 * scale
                }
            );
        }
    }

    #[test]
    fn pixel_crop_rounds_edges_and_uses_independent_image_axes() {
        let window = rect(0.0, 0.0, 950.0, 680.0);
        let crop = session_list_rect(window).unwrap();
        assert_eq!(
            crop_pixel_rect(crop, window, 1425, 1360).unwrap(),
            PixelRect {
                x: 98,
                y: 120,
                width: 375,
                height: 1240
            }
        );
    }

    #[test]
    fn small_window_crop_is_clipped_without_resizing_the_window() {
        let window = rect(20.0, 30.0, 300.0, 400.0);
        let crop = session_list_rect(window).unwrap();
        assert_eq!(crop, rect(65.0, 60.0, 235.0, 340.0));
        assert_eq!(
            crop_pixel_rect(crop, window, 600, 800).unwrap(),
            PixelRect {
                x: 130,
                y: 120,
                width: 470,
                height: 680
            }
        );
        assert!(session_list_rect(rect(0.0, 0.0, 65.0, 680.0)).is_err());
        assert!(session_list_rect(rect(0.0, 0.0, 950.0, 60.0)).is_err());
    }

    #[test]
    fn pixel_crop_rejects_empty_or_out_of_bounds_images() {
        let window = rect(0.0, 0.0, 950.0, 680.0);
        let crop = session_list_rect(window).unwrap();
        assert!(crop_pixel_rect(crop, window, 0, 1360).is_err());
        assert!(crop_pixel_rect(crop, window, 1, 1).is_err());
        assert!(crop_pixel_rect(rect(-1.0, 0.0, 250.0, 620.0), window, 1900, 1360).is_err());
        assert!(crop_pixel_rect(rect(65.0, 60.0, 950.0, 620.0), window, 1900, 1360).is_err());
    }

    #[test]
    fn session_grouping_preserves_sorting_names_times_previews_and_screen_coordinates() {
        let groups = group_recent_sessions(
            vec![
                item(" 后一条 ", 0.1, 0.3),
                item(" 第二段 ", 0.1, 0.15),
                item(" 09:00 ", 0.8, 0.1),
                item(" 第一条 ", 0.1, 0.1),
                item(" 第一段 ", 0.1, 0.13),
                item(" 10:00 ", 0.8, 0.3),
            ],
            -1150.0,
            140.0,
            620.0,
        );
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].name, "第一条");
        assert_eq!(groups[0].time, "09:00");
        assert_eq!(groups[0].preview, "第一段   第二段");
        assert_eq!(groups[0].click_x, -1150.0);
        assert_eq!(groups[0].click_y, 208.0);
        assert_eq!(groups[1].name, "后一条");
        assert_eq!(groups[1].time, "10:00");
        assert_eq!(groups[1].click_y, 332.0);
    }

    #[test]
    fn session_grouping_keeps_threshold_and_discards_groups_without_names() {
        let groups = group_recent_sessions(
            vec![
                item("仅时间", 0.8, 0.0),
                item("   ", 0.1, 0.2),
                item("第一条", 0.55, 0.4),
                item("摘要", 0.1, 0.479),
                item("第二条", 0.1, 0.481),
                item("第二条时间", 0.56, 0.481),
            ],
            350.0,
            260.0,
            620.0,
        );
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].name, "第一条");
        assert_eq!(groups[0].preview, "摘要");
        assert_eq!(groups[1].name, "第二条");
        assert_eq!(groups[1].time, "第二条时间");
        assert!(group_recent_sessions(vec![], 350.0, 260.0, 620.0).is_empty());
    }

    #[test]
    fn temporary_screenshot_is_removed_on_error_or_cancellation_drop() {
        let path =
            std::env::temp_dir().join(format!("wechat_cleanup_{}.png", uuid::Uuid::new_v4()));
        std::fs::write(&path, b"partial screenshot").unwrap();
        {
            let _screenshot = SessionScreenshot(path.clone());
        }
        assert!(!path.exists());
    }

    #[test]
    fn screenshot_dimensions_are_read_from_png_and_invalid_files_are_rejected() {
        let screenshot = SessionScreenshot(
            std::env::temp_dir().join(format!("wechat_header_{}.png", uuid::Uuid::new_v4())),
        );
        let mut header = Vec::from(&b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR"[..]);
        header.extend(1900u32.to_be_bytes());
        header.extend(1360u32.to_be_bytes());
        std::fs::write(&screenshot.0, &header).unwrap();
        assert_eq!(screenshot_pixel_size(&screenshot.0).unwrap(), (1900, 1360));
        header[16..20].fill(0);
        std::fs::write(&screenshot.0, &header).unwrap();
        assert!(screenshot_pixel_size(&screenshot.0).is_err());
        std::fs::write(&screenshot.0, b"not a png").unwrap();
        assert!(screenshot_pixel_size(&screenshot.0).is_err());
    }
}

#[cfg(test)]
mod send_safety_tests {
    use super::*;

    #[test]
    fn chat_crop_excludes_tested_input_area_and_never_expands_small_windows() {
        let chat = chat_text_rect(rect(29.0, 143.0, 880.0, 640.0)).unwrap();
        // Test-machine input starts at window-relative y=498.
        assert!(chat.y + chat.height < 143.0 + 498.0);
        for (width, height) in [(500.0, 400.0), (715.0, 721.0)] {
            let chat = chat_text_rect(rect(0.0, 0.0, width, height)).unwrap();
            assert!(chat.x + chat.width <= width);
            assert!(chat.y + chat.height <= height);
        }
        assert!(chat_text_rect(rect(0.0, 0.0, 325.0, 640.0)).is_err());
        assert!(chat_text_rect(rect(0.0, 0.0, 880.0, 220.0)).is_err());
    }

    #[test]
    fn input_readback_preserves_content_and_normalizes_only_line_endings() {
        assert!(same_input_text("第一行\r\n第二行", "第一行\n第二行"));
        assert!(same_input_text(
            "微信 RPA 测试消息，请忽略。",
            "微信 RPA 测试消息，请忽略。"
        ));
        assert!(!same_input_text(
            "微信RPA测试消息，请忽略。",
            "微信 RPA 测试消息，请忽略。"
        ));
        assert!(!same_input_text(
            "旧草稿微信 RPA 测试消息，请忽略。",
            "微信 RPA 测试消息，请忽略。"
        ));
        assert!(!same_input_text("金额 100.00", "金额 100"));
        assert!(!same_input_text(" 正文", "正文"));
    }

    #[test]
    fn readback_mismatch_detail_reports_shape_without_content() {
        let sentinel = "wechat-readback-1";
        let copy_missed = readback_mismatch_detail(sentinel, "你好呀", sentinel);
        assert!(
            copy_missed.contains("复制未取到输入框内容"),
            "{copy_missed}"
        );
        assert!(!copy_missed.contains("你好呀"));

        let extra = readback_mismatch_detail("旧草稿你好呀", "你好呀", sentinel);
        assert!(extra.contains("读回 6 字，应为 3 字"), "{extra}");
        assert!(extra.contains("包含正文"), "{extra}");
        assert!(!extra.contains("你好呀"));

        let empty = readback_mismatch_detail("", "你好呀", sentinel);
        assert!(empty.contains("读回 0 字"), "{empty}");
        assert!(empty.contains("不含正文"), "{empty}");
    }

    fn rect(x: f64, y: f64, width: f64, height: f64) -> WindowRect {
        WindowRect {
            x,
            y,
            width,
            height,
        }
    }

    fn item(text: &str, x: f64, y: f64) -> OcrItem {
        OcrItem {
            text: text.into(),
            x,
            y,
        }
    }

    #[test]
    fn names_trim_boundaries_and_numeric_member_suffixes() {
        for (raw, expected) in [
            ("  张三  ", "张三"),
            ("【研发群 (12)】！", "研发群"),
            ("“研发群（ 12 ）”", "研发群"),
            ("研发(内部)群", "研发(内部)群"),
            ("张 三", "张 三"),
            ("张三123", "张三123"),
            ("... （12） ...", ""),
            ("！ ， ", ""),
        ] {
            assert_eq!(normalize_chat_name(raw), expected, "{raw}");
        }
    }

    #[test]
    fn preview_lines_do_not_select_a_conversation() {
        for preview in ["张三: 好的", "张三"] {
            let items = [item(preview, 0.25, 0.14), item("工作群", 0.25, 0.10)];
            assert!(matches!(
                match_name_column(&items, "张三"),
                NameColumnMatch::Missing
            ));
        }
    }

    #[test]
    fn fragments_and_prefixes_do_not_match() {
        for (name, recipient) in [
            ("文件", "文件传输助手"),
            ("群", "研发群"),
            ("张三丰", "张三"),
            ("张三", "张三丰"),
            ("", "张三"),
        ] {
            let items = [item(name, 0.2, 0.1)];
            assert!(matches!(
                match_name_column(&items, recipient),
                NameColumnMatch::Missing
            ));
        }
    }

    #[test]
    fn only_top_left_name_column_item_can_match() {
        let items = [
            item("张三", 0.8, 0.10),
            item("李四", 0.2, 0.10),
            item("张三", 0.4, 0.10),
            item("张三", 0.2, 0.14),
        ];
        assert!(matches!(
            match_name_column(&items, "张三"),
            NameColumnMatch::Missing
        ));
        match match_name_column(&items, "李四") {
            NameColumnMatch::Unique(name) => assert_eq!(name.text, "李四"),
            other => panic!("名称列应命中李四: {other:?}"),
        }
    }

    #[test]
    fn unique_name_matches_after_normalization() {
        let items = [
            item("09:00", 0.85, 0.10),
            item("研发群 (12)", 0.55, 0.11),
            item("张三: 好的", 0.2, 0.15),
            item("其他群", 0.2, 0.25),
        ];
        match match_name_column(&items, "【研发群】") {
            NameColumnMatch::Unique(name) => assert_eq!(name.y, 0.11),
            other => panic!("唯一名称应命中: {other:?}"),
        }
    }

    #[test]
    fn duplicate_normalized_names_are_ambiguous() {
        let items = [item("研发群(12)", 0.2, 0.1), item("研发群（24）", 0.2, 0.3)];
        assert!(matches!(
            match_name_column(&items, "研发群"),
            NameColumnMatch::Ambiguous
        ));
    }

    #[test]
    fn invalid_coordinates_and_empty_targets_are_rejected() {
        let items = [
            item("张三", f64::NAN, 0.1),
            item("张三", 0.2, f64::INFINITY),
            item("张三", -0.1, 0.1),
            item("张三", 0.2, 1.1),
        ];
        assert!(matches!(
            match_name_column(&items, "张三"),
            NameColumnMatch::Missing
        ));
        assert!(matches!(
            match_name_column(&[item("...", 0.2, 0.1)], "..."),
            NameColumnMatch::Missing
        ));
    }

    #[test]
    fn titles_require_complete_normalized_equality() {
        assert!(title_matches_recipient("“研发群（12）”", "研发群"));
        assert!(title_matches_recipient("张三", " 张三 "));
        for (title, recipient) in [
            ("张三丰", "张三"),
            ("张", "张三"),
            ("工作群 张三", "张三"),
            ("张三 聊天记录", "张三"),
            ("", "张三"),
            ("...", "..."),
            ("alice", "Alice"),
            ("张 三", "张三"),
        ] {
            assert!(
                !title_matches_recipient(title, recipient),
                "{title} / {recipient}"
            );
        }
    }

    #[test]
    fn title_mismatch_error_includes_observed_title() {
        let error = check_chat_title("张三丰 (12)", "张三")
            .unwrap_err()
            .to_string();
        assert!(error.contains("张三丰 (12)"));
        assert!(error.contains("已停止操作"));
        assert!(check_chat_title("张三", "张三").is_ok());
    }

    #[test]
    fn screenshot_digest_detects_content_changes() {
        let path =
            std::env::temp_dir().join(format!("wechat_digest_test_{}.bin", uuid::Uuid::new_v4()));
        std::fs::write(&path, b"first frame").unwrap();
        let first = file_digest(&path).unwrap();
        std::fs::write(&path, b"second frame").unwrap();
        let second = file_digest(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_ne!(first, second);
    }

    #[test]
    fn title_does_not_accept_a_fragment_or_a_matching_secondary_label() {
        assert!(
            verify_title_items(vec![item("◎", 0.86, 0.38), item("张三", 0.1, 0.38)], "张三")
                .is_ok()
        );
        assert!(
            verify_title_items(
                vec![item("®、 AB", 0.81, 0.37), item("张三", 0.1, 0.38)],
                "张三"
            )
            .is_ok()
        );
        assert!(verify_title_items(vec![item("张三", 0.81, 0.38)], "张三").is_err());
        for title in ["张三VIP", "A张三", "张三2", "张三-客服"] {
            assert!(verify_title_items(vec![item(title, 0.1, 0.1)], "张三").is_err());
        }
        assert!(
            verify_title_items(
                vec![item("张三", 0.1, 0.1), item("聊天记录", 0.4, 0.1)],
                "张三"
            )
            .is_err()
        );
    }

    #[test]
    fn cjk_run_ignores_tesseract_title_noise() {
        let noisy = ">)常德长沙拼车微信交流二群(477)OrvEe-";
        assert_eq!(longest_cjk_run(noisy), "常德长沙拼车微信交流二群");
        assert!(title_matches_recipient(
            longest_cjk_run(noisy),
            "常德长沙拼车微信交流二群"
        ));
        assert!(!title_matches_recipient(
            longest_cjk_run(noisy),
            "常德长沙拼车微信交流一群"
        ));
    }

    #[tokio::test]
    async fn key_press_runs_click_helper_key_command_and_reports_stderr() {
        // Device 2026-11-07: System Events keystrokes no longer reached WeChat; keys go through
        // the same helper (and event path) as clicks.
        let dir = std::env::temp_dir().join(format!("fake_keys_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("args.log");
        let ok = dir.join("ok.sh");
        let refuse = dir.join("refuse.sh");
        std::fs::write(
            &ok,
            format!("#!/bin/sh\necho \"$@\" >> '{}'\n", log.display()),
        )
        .unwrap();
        std::fs::write(
            &refuse,
            "#!/bin/sh\necho 'wechat_click: frontmost_not_wechat' >&2\nexit 3\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for f in [&ok, &refuse] {
                std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        key_press_with(&ok, "cmd+v").await.unwrap();
        key_press_with(&ok, "return").await.unwrap();
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "key cmd+v\nkey return\n"
        );
        let err = key_press_with(&refuse, "cmd+a")
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("frontmost_not_wechat"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn mouse_click_includes_stderr_on_failure() {
        let tmp_dir = std::env::temp_dir();
        let script_path = tmp_dir.join(format!("fake_click_{}.sh", uuid::Uuid::new_v4()));
        std::fs::write(
            &script_path,
            "#!/bin/sh\necho 'accessibility_permission_missing_for_executing_process' >&2\nexit 1\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        unsafe {
            std::env::set_var("WECHAT_CLICK_BIN", &script_path);
        }
        let result = mouse_click(100.0, 100.0).await;
        unsafe {
            std::env::remove_var("WECHAT_CLICK_BIN");
        }
        let _ = std::fs::remove_file(&script_path);

        assert!(result.is_err());
        let err_msg = result.unwrap_err().to_string();
        assert!(
            err_msg.contains(
                "wechat_click 退出状态异常: Some(1): accessibility_permission_missing_for_executing_process"
            ),
            "Unexpected error message: {err_msg}"
        );
    }

    #[tokio::test]
    async fn input_text_maps_exit_codes() {
        let dir = std::env::temp_dir().join(format!("fake_input_exit_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();

        let sh_0 = dir.join("exit_0.sh");
        let sh_3 = dir.join("exit_3.sh");
        let sh_4 = dir.join("exit_4.sh");
        let sh_1 = dir.join("exit_1.sh");

        std::fs::write(&sh_0, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::write(
            &sh_3,
            "#!/bin/sh\necho 'wechat_click: frontmost_not_wechat' >&2\nexit 3\n",
        )
        .unwrap();
        std::fs::write(
            &sh_4,
            "#!/bin/sh\necho 'wechat_click: input_readback_mismatch: 读回 5 字，应为 4 字，不含正文' >&2\nexit 4\n",
        )
        .unwrap();
        std::fs::write(&sh_1, "#!/bin/sh\necho 'error' >&2\nexit 1\n").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for f in [&sh_0, &sh_3, &sh_4, &sh_1] {
                std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }

        let secret = "机密消息内容";
        let res_0 = input_text_with(&sh_0, 100.0, 200.0, secret).await;
        assert!(res_0.is_ok());

        let res_3 = input_text_with(&sh_3, 100.0, 200.0, secret).await;
        match res_3 {
            Err(InputError::NotFront) => {}
            other => panic!("expected NotFront, got {:?}", other),
        }

        let res_4 = input_text_with(&sh_4, 100.0, 200.0, secret).await;
        match res_4 {
            Err(InputError::Mismatch(detail)) => {
                assert_eq!(detail, "读回 5 字，应为 4 字，不含正文");
                assert!(!detail.contains(secret));
            }
            other => panic!("expected Mismatch, got {:?}", other),
        }

        let res_1 = input_text_with(&sh_1, 100.0, 200.0, secret).await;
        match res_1 {
            Err(InputError::Failed(_)) => {}
            other => panic!("expected Failed, got {:?}", other),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn input_text_passes_body_on_stdin_and_coordinates_as_args() {
        let dir = std::env::temp_dir().join(format!("fake_input_args_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let args_file = dir.join("args.txt");
        let stdin_file = dir.join("stdin.txt");
        let script = dir.join("capture.sh");

        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\necho \"$@\" > '{}'\ncat > '{}'\nexit 0\n",
                args_file.display(),
                stdin_file.display()
            ),
        )
        .unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let body = "你好\n微信世界！\r\n第三行";
        let res = input_text_with(&script, 545.0, 609.0, body).await;
        assert!(res.is_ok());

        let recorded_args = std::fs::read_to_string(&args_file).unwrap();
        assert_eq!(recorded_args.trim(), "input-text 545 609");

        let recorded_stdin = std::fs::read_to_string(&stdin_file).unwrap();
        assert_eq!(recorded_stdin, body);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_system_events_keystrokes_left() {
        let wechat_src = include_str!("wechat.rs");
        let nav_src = include_str!("wechat/navigation.rs");

        fn strip_tests(src: &str) -> &str {
            if let Some(pos) = src.find("#[cfg(test)]") {
                &src[..pos]
            } else {
                src
            }
        }

        let wechat_code = strip_tests(wechat_src);
        let nav_code = strip_tests(nav_src);

        for (name, code) in [
            ("wechat.rs", wechat_code),
            ("wechat/navigation.rs", nav_code),
        ] {
            assert!(!code.contains("keystroke"), "{name} 仍然包含 keystroke");
            assert!(!code.contains("key code"), "{name} 仍然包含 key code");
        }
    }
}

#[tokio::test]
async fn automatic_send_cannot_cross_chat_types() {
    for group in [true, false] {
        GROUP_SEND
            .scope(Some(group), async {
                assert_eq!(check_chat_title("同名 (3)", "同名").is_ok(), group);
                assert_eq!(check_chat_title("同名", "同名").is_ok(), !group);
            })
            .await;
    }
}

#[cfg(test)]
mod fill_retry_tests {
    #[test]
    fn transient_fill_interruptions_are_retryable() {
        assert!(super::is_transient_fill_interruption(
            "wechat_click input-text 退出状态异常: Some(1): wechat_click: user_input_detected"
        ));
        assert!(super::is_transient_fill_interruption(
            "wechat_click: target_not_reached"
        ));
        assert!(!super::is_transient_fill_interruption(
            "wechat_click: input_readback_mismatch"
        ));
        assert!(!super::is_transient_fill_interruption(
            "wechat_click: frontmost_not_wechat"
        ));
    }
}

#[cfg(test)]
mod profile_nickname_tests {
    use super::*;

    fn item(text: &str, x: f64, y: f64) -> OcrItem {
        OcrItem {
            text: text.into(),
            x,
            y,
        }
    }

    #[test]
    fn reads_nickname_line_above_wechat_id() {
        let items = vec![
            item("爱咖啡_", 0.368, 0.129),
            item("微信号：get8068", 0.36, 0.213),
            item("地区：爱尔兰 科克", 0.37, 0.263),
        ];
        assert_eq!(parse_profile_nickname(&items).unwrap(), "爱咖啡");
        let full_screen = vec![
            item("午夜咖啡", 0.34, 0.15),
            item("爱咖啡』", 0.118, 0.193),
            item("微信号：get8068", 0.118, 0.22),
            item("地区：爱尔兰科克", 0.118, 0.237),
        ];
        assert_eq!(parse_profile_nickname(&full_screen).unwrap(), "爱咖啡");
    }

    #[test]
    fn rejects_profile_without_id_or_name() {
        assert!(parse_profile_nickname(&[item("微信号：a", 0.1, 0.2)]).is_err());
        assert!(parse_profile_nickname(&[item("爱咖啡", 0.1, 0.2)]).is_err());
    }
}
