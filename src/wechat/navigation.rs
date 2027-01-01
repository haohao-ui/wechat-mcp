//! Native visual navigation verifies the search query and an exact result before clicking.
use super::{
    NameColumnMatch, OcrItem, SessionScreenshot, Snapshot, WechatWindow, WindowRect, clipboard,
    ensure_native_snapshot_current, get_ocr_binary_path, key_press, longest_cjk_run,
    match_name_column_at_height, native_items, normalize_chat_name, query_wechat_window,
    verify_chat_title,
};
use crate::desktop::{protocol::Region, runtime};
use anyhow::{Context, Result, bail};
use std::time::Duration;
use tokio::process::Command;

fn search_field_hint(text: &str, recipient: &str) -> bool {
    if !recipient.is_empty() && normalize_chat_name(text) == normalize_chat_name(recipient) {
        return true;
    }
    // Placeholder hints may be imperfect; query and recipient gates remain exact.
    matches!(
        longest_cjk_run(text),
        "搜索" | "搜尋" | "搜察" | "搜素" | "攖察"
    ) || text.trim().eq_ignore_ascii_case("search")
}

fn query_text_matches(text: &str, recipient: &str) -> bool {
    let value = text.trim();
    let target = recipient.trim();
    value == target
        || value
            .strip_prefix('Q')
            .or_else(|| value.strip_prefix("O "))
            .is_some_and(|suffix| suffix.trim() == target)
}

// Search results mix chat destinations, message history and web actions.
// Only a result inside a recognized chat section can be a navigation target.
fn section(item: &OcrItem) -> Option<&'static str> {
    if !(0.0..=0.24).contains(&item.x) {
        return None;
    }
    match item.text.trim().to_ascii_lowercase().as_str() {
        "联系人" | "聯絡人" | "朋友" | "好友" | "contacts" | "friends" => {
            Some("contacts")
        }
        "最常使用" | "最常使用的" | "frequently used" | "most used" => Some("frequent"),
        "群聊" | "群組" | "group chats" | "groups" => Some("groups"),
        "聊天记录" | "聊天記錄" | "聊天紀錄" | "chat history" | "messages" => {
            Some("history")
        }
        "公众号" | "小程序" | "搜一搜" | "视频号" | "网络搜索" | "搜索建议"
        | "official accounts" | "mini programs" | "search" => Some("other"),
        _ => None,
    }
}

fn search_row<'a>(items: &'a [OcrItem], recipient: &str, top: f64) -> Result<&'a OcrItem> {
    let mut ordered: Vec<_> = items
        .iter()
        .filter(|i| (0.0..=1.0).contains(&i.x) && (top..=1.0).contains(&i.y))
        .collect();
    ordered.sort_by(|a, b| a.y.total_cmp(&b.y).then(a.x.total_cmp(&b.x)));
    // A floating panel can merge its leading glyph into the heading
    // ("§ 最常使用"). Recover the heading column only when an independent
    // section below it establishes the same panel layout. Never relax the name.
    let glyph_header = ordered.iter().find_map(|item| {
        if !(0.12..=0.16).contains(&item.x)
            || item.y > 0.14
            || !matches!(item.text.trim(), "§ 最常使用" | "§最常使用")
        {
            return None;
        }
        let next = ordered.iter().find(|other| {
            other.y > item.y
                && (0.18..=0.23).contains(&other.x)
                && matches!(
                    section(other),
                    Some("contacts" | "groups" | "history" | "other")
                )
        })?;
        Some((item.y, next.x))
    });
    let mut group = "unknown";
    let mut left = 0.0;
    let mut targets = Vec::new();
    let mut unresolved = false;
    let normalized = normalize_chat_name(recipient);
    // The floating panel has an inset heading and a second indent for
    // avatars. Suggestions below the contacts lack the avatar indent.
    let inset = glyph_header.map(|(_, x)| x).or_else(|| {
        ordered
            .iter()
            .find(|i| matches!(section(i), Some("contacts" | "groups" | "frequent")))
            .filter(|i| (0.18..=0.23).contains(&i.x))
            .map(|i| i.x)
    });
    for line in ordered {
        if let Some((y, column)) = glyph_header
            && y == line.y
            && matches!(line.text.trim(), "§ 最常使用" | "§最常使用")
        {
            group = "frequent";
            left = column;
            continue;
        }
        // The floating panel leaves part of the underlying list exposed.
        // A clipped preview to its left must not become a section boundary.
        if inset.is_some_and(|x| line.x < x - 0.045) {
            continue;
        }
        let exact = line.text.trim() == recipient.trim();
        let heading = section(line);
        if let Some(header) = heading {
            group = header;
            left = line.x;
            continue;
        }
        if line.x < left + 0.09 && !line.text.trim().is_empty() {
            group = "unknown";
        }
        if line.x > 0.55
            || inset.is_some_and(|x| line.x < x + 0.105)
            || normalize_chat_name(&line.text) != normalized
        {
            continue;
        }
        match group {
            "frequent" if exact && inset.is_some() && (0.12..=0.18).contains(&(line.x - left)) => {
                targets.push(line)
            }
            "contacts" | "groups"
                if exact && line.x >= 0.16 && (0.09..=0.31).contains(&(line.x - left)) =>
            {
                targets.push(line)
            }
            "history" | "other" => {}
            _ => unresolved = true,
        }
    }
    // Never include OCR strings or chat contents in diagnostics.
    tracing::debug!(
        candidates = targets.len(),
        unresolved,
        "wechat_search_layout"
    );
    if unresolved || targets.len() > 1 {
        bail!("搜索结果无法唯一确认联系人，未点击搜索结果");
    }
    targets
        .pop()
        .context("联系人或群聊分区未找到完整目标名称，未点击搜索结果")
}

fn stable_position(first: (f64, f64), second: (f64, f64)) -> Result<()> {
    if (first.0 - second.0).abs() <= 4.0 && (first.1 - second.1).abs() <= 4.0 {
        return Ok(());
    }
    bail!("微信搜索结果仍在变化，未点击")
}

// Cache recognition only, never a routing decision. Each guard still takes a
// fresh screenshot and compares the complete bytes, including dimensions.
struct Recognition {
    id: u32,
    rect: WindowRect,
    image: Vec<u8>,
    lines: Vec<BoxLine>,
    at: std::time::Instant,
}

impl Recognition {
    fn matches(&self, id: u32, rect: WindowRect, image: &[u8]) -> bool {
        !image.is_empty()
            && self.id == id
            && self.rect == rect
            && self.at.elapsed() < Duration::from_secs(180)
            && self.image == image
    }
}

static TITLE: std::sync::Mutex<Option<Recognition>> = std::sync::Mutex::new(None);
static SEARCH: std::sync::Mutex<Option<Recognition>> = std::sync::Mutex::new(None);

pub(super) async fn legacy_title(window: &WechatWindow) -> Result<Vec<OcrItem>> {
    let w = window.rect;
    if w.width <= 325. {
        bail!("微信窗口过窄，无法核验聊天标题");
    }
    let rect = WindowRect {
        x: w.x + 250.,
        y: w.y,
        width: w.width - 260.,
        height: 50.,
    };
    Ok(legacy_region(window.window_id, rect, "title")
        .await?
        .into_iter()
        .map(|line| line.item)
        .collect())
}

async fn legacy_region(id: u32, rect: WindowRect, role: &str) -> Result<Vec<BoxLine>> {
    if !rect.is_valid() {
        bail!("读取区域无效")
    }
    let path = std::env::temp_dir().join(format!("wechat_{role}_{}.png", uuid::Uuid::new_v4()));
    let image = SessionScreenshot(path);
    let status = crate::desktop::overlay::capture(
        Command::new("screencapture")
            .kill_on_drop(true)
            .args([
                "-R",
                &format!(
                    "{},{},{},{}",
                    rect.x.round(),
                    rect.y.round(),
                    rect.width.round(),
                    rect.height.round()
                ),
                "-x",
            ])
            .arg(&image.0)
            .status(),
    )
    .await
    .context("读取导航区域失败")?;
    if !status.success() {
        bail!("导航区域采集失败")
    }
    let memo = match role {
        "title" => Some(&TITLE),
        "search" => Some(&SEARCH),
        _ => None,
    };
    let bytes = if let Some(cache) = memo {
        let bytes = std::fs::read(&image.0)?;
        if let Ok(guard) = cache.lock()
            && let Some(prev) = guard.as_ref()
            && prev.matches(id, rect, &bytes)
        {
            return Ok(prev.lines.clone());
        }
        bytes
    } else {
        Vec::new()
    };
    let result = Command::new(get_ocr_binary_path())
        .kill_on_drop(true)
        .arg(&image.0)
        .output()
        .await?;
    if !result.status.success() {
        bail!("导航区域无法识别文字")
    }
    let lines: Vec<BoxLine> =
        serde_json::from_slice(&result.stdout).context("导航区域OCR响应无效")?;
    if let Some(cache) = memo
        && !lines.is_empty()
        && bytes.len() <= 1024 * 1024
        && let Ok(mut guard) = cache.lock()
    {
        *guard = Some(Recognition {
            id,
            rect,
            image: bytes,
            lines: lines.clone(),
            at: std::time::Instant::now(),
        });
    }
    Ok(lines)
}

pub(super) async fn unchanged_window(expected: &WechatWindow) -> Result<()> {
    let current = query_wechat_window().await?;
    if current.window_id != expected.window_id
        || current.rect != expected.rect
        || !current.on_screen
    {
        bail!("定位期间微信窗口变化，已停止操作")
    }
    Ok(())
}

#[derive(Clone, serde::Deserialize)]
struct BoxLine {
    #[serde(flatten)]
    item: OcrItem,
    width: f64,
    height: f64,
}

struct Frame {
    rect: WindowRect,
    items: Vec<OcrItem>,
    sizes: Vec<(f64, f64)>,
    epoch: Option<String>,
}

impl Frame {
    fn from_snapshot(s: &Snapshot) -> Result<Self> {
        s.validate()?;
        let w = &s.window;
        let r = s.region;
        Ok(Self {
            rect: WindowRect {
                x: w.x + r.x * w.width,
                y: w.y + r.y * w.height,
                width: r.width * w.width,
                height: r.height * w.height,
            },
            items: native_items(s),
            sizes: s
                .lines
                .iter()
                .map(|l| (l.bounds.width, l.bounds.height))
                .collect(),
            epoch: Some(s.epoch.clone()),
        })
    }

    fn center(&self, item: &OcrItem) -> Result<(f64, f64)> {
        let i = self
            .items
            .iter()
            .position(|v| std::ptr::eq(v, item))
            .context("定位文字已变化")?;
        let (w, h) = self.sizes[i];
        if !(w > 0.
            && h > 0.
            && item.x >= 0.
            && item.y >= 0.
            && item.x + w <= 1.001
            && item.y + h <= 1.001)
        {
            bail!("文字位置不完整，已停止点击")
        }
        Ok((
            self.rect.x + (item.x + w / 2.) * self.rect.width,
            self.rect.y + (item.y + h / 2.) * self.rect.height,
        ))
    }

    fn idle(&self) -> Result<(f64, f64)> {
        let mut hints = self.items.iter().filter(|i| {
            // Vision occasionally reads the magnifier and centred placeholder
            // as "Q 搜案" on the 250x55 header. Never admit that spelling as
            // a query or a contact, or if the field contains additional text.
            i.x < 0.8
                && (search_field_hint(&i.text, "")
                    || (i.text.trim() == "Q 搜案"
                        && (0.33..=0.39).contains(&i.x)
                        && (0.32..=0.45).contains(&i.y)
                        && self
                            .items
                            .iter()
                            .filter(|line| line.x < 0.8 && !line.text.trim().is_empty())
                            .count()
                            == 1))
        });
        let one = hints
            .next()
            .context("搜索框正在使用或无法识别，已停止定位")?;
        if hints.next().is_some() {
            bail!("搜索输入框不唯一")
        }
        self.center(one)
    }

    fn recent(&self, recipient: &str) -> Result<Option<(f64, f64)>> {
        match match_name_column_at_height(&self.items, recipient, self.rect.height) {
            NameColumnMatch::Missing => Ok(None),
            NameColumnMatch::Unique(row)
                if row.text.trim() == recipient.trim() && row.x >= 0.15 =>
            {
                Ok(Some(self.center(row)?))
            }
            NameColumnMatch::Unique(_) => Ok(None),
            NameColumnMatch::Ambiguous => bail!("会话列表重名，已停止定位"),
        }
    }

    fn panel(&self, recipient: &str) -> Result<(f64, f64)> {
        #[cfg(test)]
        if std::env::var_os("WBOT_TEST_CONTACT").is_some() {
            for item in &self.items {
                let tag = if item.text.trim() == recipient.trim() {
                    "target"
                } else {
                    section(item).unwrap_or("other")
                };
                eprintln!(
                    "panel {tag} {:.0} {:.0} len={}",
                    item.x * self.rect.width,
                    item.y * self.rect.height,
                    item.text.chars().count()
                );
            }
        }
        let mut query = self.items.iter().filter(|i| {
            i.y * self.rect.height < 42.
                && i.x * self.rect.width < 205.
                && !i.text.trim().is_empty()
        });
        if !query
            .next()
            .is_some_and(|i| query_text_matches(&i.text, recipient))
            || query.next().is_some()
        {
            bail!("搜索词与目标不一致，未点击")
        }
        self.center(search_row(&self.items, recipient, 42. / self.rect.height)?)
    }
}

async fn read(window: &WechatWindow, region: Region) -> Result<Frame> {
    unchanged_window(window).await?;
    if let Some(s) = runtime::shared().snapshot(region, true).await? {
        ensure_native_snapshot_current(&s).await?;
        unchanged_window(window).await?;
        return Frame::from_snapshot(&s);
    }
    let w = window.rect;
    let (role, rect) = match region {
        Region::Search => (
            "search",
            WindowRect {
                x: w.x + 65.,
                y: w.y,
                width: 250.,
                height: 55.,
            },
        ),
        Region::SearchPanel => (
            "panel",
            WindowRect {
                x: w.x + 60.,
                y: w.y,
                width: 315.,
                height: w.height,
            },
        ),
        Region::Sessions => {
            let mut rect = super::session_list_rect(w)?;
            rect.x += w.x;
            rect.y += w.y;
            ("list", rect)
        }
        _ => bail!("导航区域无效"),
    };
    let (items, sizes) = legacy_region(window.window_id, rect, role)
        .await?
        .into_iter()
        .map(|v| (v.item, (v.width, v.height)))
        .unzip();
    Ok(Frame {
        rect,
        items,
        sizes,
        epoch: None,
    })
}

// The helper stops after moving. A dropped/failed check closes its stdin without a press.
async fn guarded_click<F>(point: (f64, f64), check: F) -> Result<()>
where
    F: std::future::Future<Output = Result<()>>,
{
    use std::process::Stdio;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (x, y) = point;
    crate::desktop::overlay::click(x, y, false).await;
    let mut child = Command::new(super::get_click_binary_path())
        .args(["guarded", &x.to_string(), &y.to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let mut ready = [0; 6];
    let wait = child
        .stdout
        .as_mut()
        .context("点击助手未启动")?
        .read_exact(&mut ready);
    if tokio::time::timeout(Duration::from_secs(5), wait)
        .await?
        .is_err()
        || &ready != b"ready\n"
    {
        let out = child.wait_with_output().await?;
        bail!(
            "点击助手未就绪，已取消点击 {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    tokio::time::timeout(Duration::from_secs(9), check).await??;
    child
        .stdin
        .take()
        .context("点击助手已关闭")?
        .write_all(b"press\n")
        .await?;
    let out = child.wait_with_output().await?;
    if !out.status.success() {
        bail!("微信点击取消 {}", String::from_utf8_lossy(&out.stderr))
    }
    crate::desktop::overlay::click(x, y, true).await;
    Ok(())
}

async fn click_row(
    window: &WechatWindow,
    recipient: &str,
    frame: &Frame,
    point: (f64, f64),
    search: bool,
) -> Result<()> {
    guarded_click(point, async {
        let region = if search {
            Region::SearchPanel
        } else {
            read(window, Region::Search).await?.idle()?;
            Region::Sessions
        };
        let now = read(window, region).await?;
        if frame.rect != now.rect || frame.epoch != now.epoch {
            bail!("微信布局已变化，未点击")
        }
        let current = if search {
            now.panel(recipient)?
        } else {
            now.recent(recipient)?.context("会话行已离开，未点击")?
        };
        stable_position(point, current)?;
        unchanged_window(window).await?;
        // A switch starts a new observation even if the compositor is still
        // displaying the preceding header while WeChat changes conversations.
        for cache in [&TITLE, &SEARCH] {
            if let Ok(mut slot) = cache.lock() {
                *slot = None;
            }
        }
        Ok(())
    })
    .await?;
    tokio::time::sleep(Duration::from_millis(400)).await;
    read(window, Region::Search).await?.idle()?;
    verify_chat_title(recipient).await?;
    unchanged_window(window).await
}

async fn search(window: &WechatWindow, recipient: &str) -> Result<()> {
    let point = read(window, Region::Search).await?.idle()?;
    guarded_click(point, async {
        let now = read(window, Region::Search).await?.idle()?;
        stable_position(point, now)?;
        unchanged_window(window).await
    })
    .await?;
    let mut guard = clipboard::ClipboardGuard::replace(recipient).await?;
    let result = async {
        key_press("cmd+a").await?;
        key_press("cmd+v").await?;
        tokio::time::sleep(Duration::from_millis(700)).await;
        let panel = read(window, Region::SearchPanel).await?;
        let point = panel.panel(recipient)?;
        click_row(window, recipient, &panel, point, true).await
    }
    .await;
    let restored = guard.restore().await;
    if result.is_err()
        && unchanged_window(window).await.is_ok()
        && let Ok(field) = read(window, Region::Search).await
        && field
            .items
            .iter()
            .any(|i| i.x < 0.8 && query_text_matches(&i.text, recipient))
    {
        let _ = key_press("escape").await;
    }
    result.and(restored)
}

// Reuse a chat only on a fresh exact match. Never edit another search or
// use a cached "active" name as evidence for a send.
pub(super) async fn text_window(recipient: &str) -> Result<WechatWindow> {
    if normalize_chat_name(recipient).is_empty() {
        bail!("接收人规范化后不能为空");
    }
    let window = query_wechat_window().await?;
    // A window dragged a few pixels off-screen is still fully usable and OCR-verifiable.
    // Only require a usable size; guarded sends must never move the user's window anyway.
    if window.on_screen && window.rect.width >= 800.0 && window.rect.height >= 600.0 {
        let (field, title) =
            tokio::join!(read(&window, Region::Search), verify_chat_title(recipient));
        let field = field?;
        field.idle()?;
        unchanged_window(&window).await?;
        if title.is_ok() {
            tracing::info!("verified_current_chat");
            return Ok(window);
        }
    }
    if super::guarded_send() {
        bail!("自动回复窗口已切换，未触发发送")
    }
    super::open_chat_conversation(recipient).await?;
    let window = query_wechat_window().await?;
    super::ensure_window_observable(&window)?;
    verify_chat_title(recipient).await?;
    unchanged_window(&window).await?;
    Ok(window)
}

pub(super) async fn open(recipient: &str, window: &WechatWindow) -> Result<()> {
    let field = read(window, Region::Search).await?;
    if field.items.is_empty() {
        bail!("搜索区无可读文字，已停止定位")
    }
    field.idle()?;
    if verify_chat_title(recipient).await.is_ok() {
        return unchanged_window(window).await;
    }
    let list = read(window, Region::Sessions).await?;
    if let Some(point) = list.recent(recipient)? {
        tracing::info!("最近会话名称定位");
        click_row(window, recipient, &list, point, false).await
    } else {
        tracing::info!("启动全局搜索定位");
        search(window, recipient).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn recognition_requires_identical_pixels_geometry_and_window() {
        let rect = WindowRect {
            x: 40.,
            y: 60.,
            width: 600.,
            height: 50.,
        };
        let mut cached = Recognition {
            id: 3,
            rect,
            image: vec![2, 4, 6],
            lines: vec![],
            at: std::time::Instant::now(),
        };
        assert!(cached.matches(3, rect, &[2, 4, 6]));
        assert!(!cached.matches(3, rect, &[2, 5, 6]));
        assert!(!cached.matches(4, rect, &[2, 4, 6]));
        assert!(!cached.matches(3, WindowRect { x: 41., ..rect }, &[2, 4, 6]));
        cached.at -= Duration::from_secs(181);
        assert!(!cached.matches(3, rect, &[2, 4, 6]));
    }

    #[test]
    fn query_readback_removes_only_the_known_magnifier_prefix() {
        for value in ["示例联系人甲", "Q示例联系人甲", "Q 示例联系人甲"] {
            assert!(query_text_matches(value, "示例联系人甲"));
        }
        for value in ["午夜咖", "Q午夜咖", "示例联系人甲x", "Wrong"] {
            assert!(!query_text_matches(value, "示例联系人甲"));
        }
        assert!(query_text_matches("Q示例联系人甲", "Q示例联系人甲"));
    }

    #[test]
    fn search_hints_tolerate_placeholder_noise_without_fuzzy_recipient_matching() {
        for hint in ["搜索", "Q 搜察", "Q 攖察", "搜素", "Search", "示例联系人甲"] {
            assert!(search_field_hint(hint, "示例联系人甲"), "{hint}");
        }
        for text in ["发送", "新的朋友", "午夜咖", "搜狗"] {
            assert!(!search_field_hint(text, "示例联系人甲"), "{text}");
        }
    }

    #[test]
    fn centred_search_placeholder_is_not_a_query_or_a_result() {
        let mut header = Frame {
            rect: WindowRect {
                x: 65.,
                y: 0.,
                width: 250.,
                height: 55.,
            },
            items: vec![line("Q 搜案", 0.359, 0.389)],
            sizes: vec![(0.18, 0.25)],
            epoch: None,
        };
        assert!(header.idle().is_ok());
        assert!(!query_text_matches("Q 搜案", "搜索"));
        assert!(search_row(&header.items, "搜索", 0.).is_err());
        for (label, x, y) in [
            ("搜案", 0.359, 0.389),
            ("Q 搜案", 0.06, 0.389),
            ("Q 搜案", 0.359, 0.08),
            ("Q 搜案 7", 0.359, 0.389),
        ] {
            header.items[0] = line(label, x, y);
            assert!(header.idle().is_err());
        }
        header.items = vec![line("Q 搜案", 0.359, 0.389), line("7", 0.55, 0.39)];
        assert!(header.idle().is_err());
    }

    fn line(text: &str, x: f64, y: f64) -> OcrItem {
        OcrItem {
            text: text.into(),
            x,
            y,
        }
    }

    #[test]
    fn search_uses_the_contact_not_history_or_web_results() {
        let rows = [
            line("联系人", 0.04, 0.01),
            line("示例联系人", 0.23, 0.07),
            line("聊天记录", 0.04, 0.20),
            line("示例联系人", 0.23, 0.26),
            line("搜一搜", 0.04, 0.40),
            line("示例联系人", 0.23, 0.49),
        ];
        assert_eq!(search_row(&rows, "示例联系人", 0.).unwrap().y, 0.07);
        assert!(search_row(&rows[2..], "示例联系人", 0.).is_err());
        assert!(search_row(&rows[1..], "示例联系人", 0.).is_err());
    }

    #[test]
    fn frequent_contacts_require_the_avatar_column_and_exclude_web_suggestions() {
        let mut items = vec![
            line("最常使用", 64. / 315., 0.08),
            line("影", 14. / 315., 0.125),
            line("测试甲", 111. / 315., 0.16),
            line("群聊", 66. / 315., 0.23),
            line("其他群", 0.35, 0.29),
            line("网络搜索结果", 0.29, 0.63),
            line("测试甲", 89. / 315., 0.69),
        ];
        assert_eq!(search_row(&items, "测试甲", 0.).unwrap().y, 0.16);
        items.insert(2, line("测试甲", 110. / 315., 0.21));
        assert!(search_row(&items, "测试甲", 0.).is_err());
        items.drain(1..4);
        assert!(search_row(&items, "测试甲", 0.).is_err());
        assert!(query_text_matches("O 测试甲", "测试甲"));
        assert!(!query_text_matches("O测试甲", "测试甲"));
    }

    #[test]
    fn merged_heading_glyph_requires_a_second_section_and_unique_avatar() {
        let mut items = vec![
            line("§ 最常使用", 43. / 315., 49. / 640.),
            line("测试甲", 111. / 315., 99. / 640.),
            line("群聊", 66. / 315., 149. / 640.),
            line("测试甲、测试乙", 109. / 315., 246. / 640.),
            line("测试甲", 89. / 315., 526. / 640.),
        ];
        assert_eq!(
            search_row(&items, "测试甲", 42. / 640.).unwrap().y,
            99. / 640.
        );
        assert!(search_row(&items[..2], "测试甲", 42. / 640.).is_err());
        items.insert(2, line("测试甲", 110. / 315., 130. / 640.));
        assert!(search_row(&items, "测试甲", 42. / 640.).is_err());
        items.remove(2);
        items[0].text = "未知 最常使用".into();
        assert!(search_row(&items, "测试甲", 42. / 640.).is_err());
    }

    #[test]
    fn search_rejects_duplicate_contact_unknown_section_and_moving_row() {
        let mut rows = vec![line("联系人", 0.05, 0.02), line("测试甲", 0.24, 0.07)];
        rows.push(line("测试甲", 0.24, 0.14));
        assert!(search_row(&rows, "测试甲", 0.).is_err());
        rows.insert(2, line("群聊", 0.04, 0.11));
        assert!(search_row(&rows, "测试甲", 0.).is_err());
        rows[2].text = "未知分区".into();
        assert!(search_row(&rows, "测试甲", 0.).is_err());
        assert!(search_row(&rows, "测试", 0.).is_err());
        assert!(stable_position((80., 95.), (81., 97.)).is_ok());
        assert!(stable_position((80., 95.), (80., 145.)).is_err());
    }

    #[test]
    fn floating_panel_preserves_heading_and_excludes_query_and_title() {
        let panel = WindowRect {
            x: 214.,
            y: 117.,
            width: 315.,
            height: 640.,
        };
        let fixture = || {
            vec![
                line("测试甲", 80. / 315., 21. / 640.),
                line("测试甲", 255. / 315., 19. / 640.),
                line("联系人", 64. / 315., 52. / 640.),
                line("测试甲", 111. / 315., 100. / 640.),
                line("未知", 66. / 315., 149. / 640.),
                line("包含测试甲", 112. / 315., 206. / 640.),
                line("网络建议", 63. / 315., 369. / 640.),
                line("测试甲", 88. / 315., 440. / 640.),
            ]
        };
        let panel_candidate = |items: Vec<OcrItem>, rect: WindowRect, recipient: &str| {
            let sizes = vec![(16. / 315., 14. / 640.); items.len()];
            Frame {
                items,
                rect,
                sizes,
                epoch: None,
            }
            .panel(recipient)
        };
        let target = panel_candidate(fixture(), panel, "测试甲").unwrap();
        assert!(stable_position(target, (333., 224.)).is_ok());
        let mut items = fixture();
        items.push(line("测试甲", 110. / 315., 469. / 640.));
        assert!(panel_candidate(items, panel, "测试甲").is_err());
        let mut items = fixture();
        items[0].text = "测试乙".into();
        assert!(panel_candidate(items, panel, "测试甲").is_err());
        let mut items = fixture();
        items.remove(2);
        assert!(panel_candidate(items, panel, "测试甲").is_err());
    }

    // Run explicitly with the dedicated Mac paused. This exercises global search
    // even for a friend who is already visible. No message is composed or sent.
    #[tokio::test]
    #[ignore = "requires a dedicated signed WeChat desktop and an approved test contact"]
    async fn live_search_only() -> Result<()> {
        let target = std::env::var("WBOT_TEST_CONTACT")?;
        anyhow::ensure!(!target.trim().is_empty() && !target.contains(['\n', '\r']));
        super::super::focus_wechat().await?;
        let window = query_wechat_window().await?;
        search(&window, &target).await
    }

    #[tokio::test]
    #[ignore = "requires an idle dedicated WeChat worker and approved test contact"]
    async fn live_worker_only() -> Result<()> {
        let target = std::env::var("WBOT_TEST_CONTACT")?;
        run_live_switches(target, None).await
    }

    #[tokio::test]
    #[ignore = "requires a paused dedicated Mac and two approved contacts"]
    async fn live_worker_switch_burst() -> Result<()> {
        let first = std::env::var("WBOT_TEST_CONTACT")?;
        let second = std::env::var("WBOT_TEST_SECOND")?;
        anyhow::ensure!(normalize_chat_name(&first) != normalize_chat_name(&second));
        run_live_switches(first, Some(second)).await
    }

    async fn run_live_switches(target: String, other: Option<String>) -> Result<()> {
        for name in std::iter::once(&target).chain(other.iter()) {
            anyhow::ensure!(!name.trim().is_empty() && !name.contains(['\n', '\r']));
        }
        let dir = std::path::PathBuf::from(std::env::var_os("HOME").context("missing HOME")?)
            .join(".wechat-rpa");
        let socket = dir.join("bot-worker.sock");
        anyhow::ensure!(!socket.exists() && !dir.join("bot-worker.enabled").exists());
        let mut client = crate::core::worker_client::WorkerClient::new(
            dir.clone(),
            socket,
            uuid::Uuid::new_v4().to_string(),
            target.clone(),
            dir,
            None,
            true,
            false,
            1024 * 1024,
            None,
        );
        let result = async {
            client.start().await?;
            verify_chat_title(&target).await?;
            if let Some(second) = other {
                for (i, name) in [&second, &target].into_iter().cycle().take(20).enumerate() {
                    let start = std::time::Instant::now();
                    let opened = client
                        .open_session(name, std::slice::from_ref(name))
                        .await?;
                    anyhow::ensure!(opened["opened"] == true && opened["clicked"] == true);
                    let elapsed = start.elapsed().as_millis();
                    verify_chat_title(name).await?;
                    eprintln!("switch {} verified open_ms={elapsed}", i + 1);
                }
            }
            Ok(())
        }
        .await;
        client.close().await?;
        result
    }

    fn snapshot() -> Snapshot {
        serde_json::from_value(json!({
            "epoch":"test","sequence":1,"captured_at_ms":1,"digest":"a".repeat(64),"ocr_cached":false,
            "window":{"window_id":1,"pid":2,"x":-100,"y":40,"width":1000,"height":800,"on_screen":true},
            "region":{"x":0.1,"y":0.1,"width":0.3,"height":0.8},
            "lines":[{"text":"示例联系人甲","confidence":0.9,"bounds":{"x":0.2,"y":0.3,"width":0.4,"height":0.1}}]
        })).unwrap()
    }

    #[test]
    fn name_click_uses_region_and_text_bounds_in_desktop_points() {
        let (x, y) = Frame::from_snapshot(&snapshot())
            .unwrap()
            .recent("示例联系人甲")
            .unwrap()
            .unwrap();
        assert!((x - 120.0).abs() < 1e-9);
        assert!((y - 344.0).abs() < 1e-9);
    }

    #[test]
    fn ambiguous_preview_or_invalid_candidates_cannot_produce_clicks() {
        let mut frame = snapshot();
        let mut duplicate = frame.lines[0].clone();
        duplicate.bounds.y = 0.6;
        frame.lines.push(duplicate);
        assert!(
            Frame::from_snapshot(&frame)
                .and_then(|f| f.recent("示例联系人甲"))
                .is_err()
        );
        frame.lines.pop();
        frame.lines[0].bounds.x = 0.8;
        frame.lines[0].bounds.width = 0.1;
        assert!(
            Frame::from_snapshot(&frame)
                .and_then(|f| f.recent("示例联系人甲"))
                .unwrap()
                .is_none()
        );
        frame.lines[0].bounds.width = 2.0;
        assert!(
            Frame::from_snapshot(&frame)
                .and_then(|f| f.recent("示例联系人甲"))
                .is_err()
        );
    }
}

// Check the visible native composer after the paste. Speaker labels are not
// fixed: friends can use a different display name for this account.
pub(super) async fn verify_quote(window: &WechatWindow, tag: &str) -> Result<()> {
    let w = window.rect;
    let area = WindowRect {
        x: w.x + 315.,
        y: w.y + w.height - 144.,
        width: w.width - 325.,
        height: 144.,
    };
    unchanged_window(window).await?;
    let lines = legacy_region(window.window_id, area, "quote").await?;
    if !lines.iter().any(|line| quote_line(&line.item.text, tag)) {
        bail!("引用内容未核实，未触发发送")
    }
    Ok(())
}
fn quote_line(line: &str, tag: &str) -> bool {
    line.match_indices(['：', ':']).any(|(i, c)| {
        let text = &line[i + c.len()..];
        !line[..i].trim().is_empty() && !text.trim().is_empty() && super::quote_tag(text) == tag
    })
}

#[test]
fn quote_requires_speaker_and_expected_source() {
    let tag = super::quote_tag("号 31");
    assert!(quote_line("好友：号31", &tag));
    assert!(!quote_line("好友：号32", &tag));
    assert!(!quote_line("号31", &tag));
}
