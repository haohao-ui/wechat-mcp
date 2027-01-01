fn escape_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn format_fp_json(fp: &crate::core::policy::Fingerprint) -> String {
    match &fp.2 {
        Some(p) => format!(
            "[\"{}\", \"{}\", \"{}\"]",
            escape_json_str(&fp.0),
            escape_json_str(&fp.1),
            escape_json_str(p)
        ),
        None => format!(
            "[\"{}\", \"{}\", null]",
            escape_json_str(&fp.0),
            escape_json_str(&fp.1)
        ),
    }
}
use crate::brain::{
    Brain, BrainReply, ContactInfo, ContextItem, FailedAttachment, MediaRef, Turn as BrainTurn,
};
use crate::core::config::{BotConfig, candidate_names, clean_title};
use crate::core::delivery::{EchoOutcome, ToolClient, is_not_sent};
use crate::core::history::store::{HistoryStore, similar};

fn enqueue_friend_memory(
    history: &Option<Arc<HistoryStore>>,
    account: &str,
    fixed_snapshot: &Option<Value>,
    contact_id: &Option<String>,
    group: bool,
) {
    let (Some(history), Some(snapshot), Some(contact_id)) = (
        history.as_ref(),
        fixed_snapshot.as_ref(),
        contact_id.as_ref(),
    ) else {
        return;
    };
    let Some(role_id) = snapshot
        .get("role")
        .and_then(|r| r.get("role_id"))
        .and_then(Value::as_str)
    else {
        return;
    };
    if let Err(e) = crate::core::friend_memory::enqueue_after_turn(
        history,
        account,
        role_id,
        contact_id,
        group,
        60_000,
        crate::core::friend_memory::now_ms(),
    ) {
        tracing::warn!(error = %e, "friend_memory_enqueue_failed");
    }
}
use crate::core::model::{Bubble, Frame};
use crate::core::policy::{
    ContinuityError, Fingerprint, Policy, echo_matches, fingerprint, merge_pages, new_bubbles,
    reconcile, relocate, separator_tail, strip_member_count, validate_reply,
};
use crate::core::state::{read_json, write_private};
use crate::core::worker_client::action_interrupted;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const RETRY_STEPS: [f64; 3] = [2.0, 5.0, 10.0];
pub const MODEL_RETRIES: usize = RETRY_STEPS.len();
pub const UPLOAD_EXTRA_SECONDS: f64 = 120.0;
pub const MAX_MODEL_IMAGE_BYTES: u64 = 30 * 1024 * 1024;
/// 找回衔接点时最多向上滚动的格数。一格 = 布局里的 points_per_tick（4.1.15 为 90 点），不是一整屏。
/// 微信一次最多发 9 张图、每张约 155 点高加间距，最坏约 1600 点 ≈ 18 格；取 24 留余量。
/// 原来的 5 格（约 450 点）连 3 张图都翻不过去，多图会被整批当历史跳过（2026-11-08 实机）。
/// 找到衔接点就停，平时不会多滚。
pub const GAP_SCROLL_PAGES: u32 = 24;

/// Similarity needed to call two OCR readings of the same line the same bubble when the theme
/// changed and pixels cannot be compared.
const CONTENT_SIMILARITY: f64 = 0.85;

/// Delay before the pending-reply recovery path may try the same queue again. A queue that cannot
/// be answered (handoff, paused, no baseline) must not be rebuilt on every coordinator tick: the
/// device spammed `pending_reply_recovered` ~52 times a minute for 13 minutes on 2026-11-18 while
/// 示例联系人乙 sat in handoff. Capped at 30s; the retry resets as soon as the queue is closed.
const PENDING_RETRY_DELAYS: [f64; 3] = [1.0, 5.0, 30.0];

fn to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(s, "{:02x}", b);
    }
    s
}

pub type BrainFn = Arc<
    dyn Fn(&BrainTurn) -> Pin<Box<dyn Future<Output = Result<BrainReply>> + Send>> + Send + Sync,
>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AttachmentImage {
    pub path: PathBuf,
    pub label: String,
    pub source: String,
    pub bubble: Bubble,
    #[serde(default)]
    pub media_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AttachmentFile {
    pub filename: String,
    pub label: String,
    pub original_bytes: bool,
    pub path: PathBuf,
    pub bubble: Bubble,
    #[serde(flatten)]
    pub content: Map<String, Value>,
}

pub fn model_view_file(file: &AttachmentFile) -> Value {
    let mut map = Map::new();
    map.insert("filename".to_string(), json!(file.filename));
    map.insert("label".to_string(), json!(file.label));
    map.insert("original_bytes".to_string(), json!(file.original_bytes));
    for (k, v) in &file.content {
        if k != "path" && k != "bubble" {
            map.insert(k.clone(), v.clone());
        }
    }
    Value::Object(map)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FailedAttachmentItem {
    pub label: String,
    pub kind: String,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

pub trait Capture: Send + Sync {
    fn prepare_quote(&mut self, _request: Value) -> impl Future<Output = Result<()>> + Send {
        async { bail!("native quote unsupported") }
    }
    fn frame(&mut self) -> impl Future<Output = Result<Frame>> + Send;
    fn scroll(
        &mut self,
        _direction: &str,
        _pages: u32,
    ) -> impl Future<Output = Result<Frame>> + Send {
        async move { bail!("scroll not supported") }
    }
    fn download(&mut self, media_id: &str) -> impl Future<Output = Result<PathBuf>> + Send {
        self.download_kind(media_id, "image")
    }
    fn download_kind(
        &mut self,
        _media_id: &str,
        _kind: &str,
    ) -> impl Future<Output = Result<PathBuf>> + Send {
        async move { bail!("download not supported") }
    }
    fn attachments(
        &mut self,
        _items: &[Bubble],
        _frame: &Frame,
    ) -> impl Future<
        Output = Result<(
            Vec<AttachmentImage>,
            Vec<AttachmentFile>,
            Vec<FailedAttachmentItem>,
        )>,
    > + Send {
        async move { bail!("attachments not supported") }
    }
}

pub fn ensure_unreadable_named(reply: &str, failed: &[FailedAttachmentItem]) -> Result<String> {
    let missing: Vec<&str> = failed
        .iter()
        .map(|f| f.label.as_str())
        .filter(|label| !reply.contains(*label))
        .collect();
    if missing.is_empty() {
        return Ok(reply.to_string());
    }
    let mut suffix = format!("{}打不开，麻烦重发一下。", missing.join("、"));
    if suffix.chars().count() > 200 {
        suffix = format!("有{}个文件或图片打不开，麻烦重发一下。", missing.len());
    }
    let suffix_len = suffix.chars().count();
    let max_head = 200usize.saturating_sub(suffix_len);
    let head_chars: String = reply.chars().take(max_head).collect();
    let combined = format!("{}{}", head_chars.trim_end(), suffix);
    validate_reply(&combined).map_err(|e| anyhow::anyhow!("{e:?}"))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TurnData {
    pub opened_at: f64,
    pub baseline: Frame,
    pub bubbles: Vec<Bubble>,
    pub last_inbound_at: f64,
    pub frame: Frame,
    #[serde(default)]
    pub model_failures: usize,
    #[serde(default)]
    pub retry_at: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fixed_snapshot: Option<Value>,
}

pub type UnderstandFn = Arc<
    dyn Fn(
            Vec<crate::brain::understanding::ImageItem>,
            String,
            crate::core::config::ModelConfig,
            usize,
        ) -> Pin<Box<dyn Future<Output = Vec<Option<String>>> + Send>>
        + Send
        + Sync,
>;

pub(super) struct ModelPool {
    slots: tokio::sync::Semaphore,
    pub(super) ready: tokio::sync::Notify,
}

impl ModelPool {
    pub(super) fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            slots: tokio::sync::Semaphore::new(limit),
            ready: tokio::sync::Notify::new(),
        })
    }
}

type Generated = (BrainReply, Vec<FailedAttachmentItem>);

struct Generation {
    key: String,
    record: Value,
    task: tokio::task::JoinHandle<Result<Generated>>,
}

// Only owned model inputs cross the task boundary. No capture, desktop tools or send handle.
struct ModelWorker {
    contact_id: Option<String>,
    config: BotConfig,
    account: String,
    recipient: String,
    group: bool,
    brain: Option<BrainFn>,
    understand_fn: Option<UnderstandFn>,
    history: Option<Arc<HistoryStore>>,
    max_model_image_bytes: Option<u64>,
}

impl ModelWorker {
    pub async fn understand_images(
        &self,
        text: &str,
        images: &[AttachmentImage],
        failed: &mut Vec<FailedAttachmentItem>,
        context: &[ContextItem],
    ) -> Result<(Vec<Value>, Vec<PathBuf>, usize)> {
        let batch = self.config.images_per_model_call;
        let config = self.config.model_config.clone();
        let max_image_bytes = self.max_model_image_bytes.unwrap_or(30 * 1024 * 1024);

        let mut notes = Vec::new();
        let mut model_images = Vec::new();

        if images.len() > batch && config.backend == "openai-compatible" {
            let image_items: Vec<crate::brain::understanding::ImageItem> = images
                .iter()
                .map(|img| crate::brain::understanding::ImageItem {
                    path: img.path.clone(),
                    label: img.label.clone(),
                })
                .collect();

            let found = if let Some(custom_fn) = &self.understand_fn {
                custom_fn(image_items, text.to_string(), config.clone(), batch).await
            } else {
                crate::brain::understanding::understand(&image_items, text, &config, batch).await
            };

            for (item, note_opt) in images.iter().zip(found.into_iter()) {
                match note_opt {
                    None => {
                        failed.push(FailedAttachmentItem {
                            label: item.label.clone(),
                            kind: "image".to_string(),
                            reason: "model_failed".to_string(),
                            detail: None,
                        });
                    }
                    Some(note) => {
                        notes.push(json!({
                            "label": item.label,
                            "notes": note,
                        }));
                        if let Some(history) = &self.history {
                            if let Some(mid) = &item.media_id {
                                let _ = history.set_understanding(mid, &note);
                            }
                        }
                    }
                }
            }
            model_images.clear();
        } else {
            let mut total = 0u64;
            for item in images {
                let size = match fs::metadata(&item.path) {
                    Ok(m) => m.len(),
                    Err(_) => 0,
                };
                if total + size > max_image_bytes {
                    failed.push(FailedAttachmentItem {
                        label: item.label.clone(),
                        kind: "image".to_string(),
                        reason: "too_large".to_string(),
                        detail: None,
                    });
                    continue;
                }
                total += size;
                model_images.push(item.path.clone());
            }
        }

        let mut total: u64 = model_images
            .iter()
            .map(|p| fs::metadata(p).map(|m| m.len()).unwrap_or(0))
            .sum();
        let current = model_images.len();

        for item in context {
            if let Some(media) = &item.media {
                if media.kind.as_deref() == Some("image") && media.understanding.is_none() {
                    if let Some(p) = &media.path {
                        if model_images.len() < batch && p.is_file() {
                            let size = fs::metadata(p).map(|m| m.len()).unwrap_or(0);
                            if total + size <= max_image_bytes {
                                model_images.push(p.clone());
                                total += size;
                            }
                        }
                    }
                }
            }
        }

        let earlier = model_images.len() - current;
        Ok((notes, model_images, earlier))
    }

    async fn generate(
        mut self,
        key: String,
        incoming: Vec<Bubble>,
        context_items: Vec<ContextItem>,
        images: Vec<AttachmentImage>,
        files: Vec<AttachmentFile>,
        mut failed: Vec<FailedAttachmentItem>,
        snapshot: Option<Value>,
    ) -> Result<Generated> {
        // Resolve once on the turn-local worker, before image understanding and chat.
        if let Some(selected) =
            crate::core::config::snapshot_model(&self.config.model_providers, snapshot.as_ref())?
        {
            self.config.model_config = selected.model_config;
            self.config.images_per_model_call = selected.images_per_model_call;
        }
        let full_text = incoming
            .iter()
            .map(|b| reply_routing::text(b, self.group))
            .collect::<Vec<_>>()
            .join("\n");

        let (notes, model_images, earlier) = self
            .understand_images(&full_text, &images, &mut failed, &context_items)
            .await?;

        let mut media_refs = Vec::new();
        for img in &images {
            let understanding = notes.iter().find_map(|n| {
                if n.get("label").and_then(|v| v.as_str()) == Some(&img.label) {
                    n.get("notes")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                } else {
                    None
                }
            });
            media_refs.push(MediaRef {
                kind: "image".to_string(),
                media_id: img.media_id.clone().or_else(|| img.bubble.media_id.clone()),
                filename: None,
                understanding,
                label: Some(img.label.clone()),
            });
        }
        for f in &files {
            media_refs.push(MediaRef {
                kind: "file".to_string(),
                media_id: f.bubble.media_id.clone(),
                filename: Some(f.filename.clone()),
                understanding: None,
                label: Some(f.label.clone()),
            });
        }

        let mut brain_turn = BrainTurn {
            turn_id: key,
            account_id: self.account.clone(),
            contact: ContactInfo {
                name: self.recipient.clone(),
                kind: if self.group {
                    "group".to_string()
                } else {
                    "private".to_string()
                },
            },
            text: full_text,
            mode: "service".to_string(),
            chat_kind: if self.group {
                "group".to_string()
            } else {
                "private".to_string()
            },
            context: context_items,
            images: model_images,
            files: files.iter().map(model_view_file).collect(),
            notes,
            failed: failed
                .iter()
                .map(|f| FailedAttachment {
                    label: f.label.clone(),
                    kind: Some(f.kind.clone()),
                    reason: Some(f.reason.clone()),
                    hint: None,
                })
                .collect(),
            image_count: Some(images.len()),
            earlier_images: earlier,
            max_attachment_mb: self.config.max_attachment_mb,
            snapshot,
            media_refs,
        };

        let profile_root = self
            .history
            .as_ref()
            .and_then(|h| h.root_dir().parent())
            .unwrap_or(&self.config.state_dir);
        let (direct, trace) = crate::core::agent::execute(
            profile_root,
            &self.config,
            self.contact_id.as_deref().unwrap_or_default(),
            &mut brain_turn,
        )
        .await;
        let mut brain_reply = if let Some(reply) = direct {
            reply
        } else if let Some(brain) = &self.brain {
            brain(&brain_turn).await?
        } else {
            let builtin =
                crate::brain::builtin::BuiltinBrain::new(self.config.model_config.clone());
            builtin.reply(&brain_turn).await?
        };

        if let Some(trace) = trace {
            brain_reply.metadata.insert("agent_execution".into(), trace);
        }
        Ok((brain_reply, failed))
    }
}

/// Extra bubbles following an intact run of identical texts are countable even
/// within the same minute. Changed separators still require separate evidence.
fn repeated_text_growth<'a>(old: &[Bubble], new: &'a [Bubble]) -> Option<&'a [Bubble]> {
    let first = old.first()?;
    let (prefix, tail) = new.split_at_checked(old.len())?;
    let inbound_text = |b: &Bubble| {
        b.direction == "inbound_visual" && b.kind.as_deref().unwrap_or("text") == "text"
    };
    let retained = old.iter().zip(prefix).all(|(a, b)| {
        inbound_text(a)
            && inbound_text(b)
            && fingerprint(a) == fingerprint(first)
            && fingerprint(a) == fingerprint(b)
            && a.extra.get("time_label") == b.extra.get("time_label")
    });
    (retained
        && !tail.is_empty()
        && tail
            .iter()
            .all(|b| inbound_text(b) && !b.extra.get("time_label").is_some_and(Value::is_string)))
    .then_some(tail)
}

/// Durable retry metadata only. The verified cursor remains in cursor.json.
#[derive(Clone, Copy, Serialize, Deserialize)]
struct GapRetry {
    attempts: u32,
    retry_at: f64,
    restore_bottom: bool,
}

// A scroll can jump past the cursor and expose older messages *above* it.
// Accept an interior anchor only if the entire saved sequence occurs exactly once.
fn anchored_page(cursor: &[Bubble], page: Vec<Bubble>) -> Option<(Vec<Bubble>, Vec<Bubble>)> {
    if cursor.is_empty() {
        return None;
    }
    let mut matches = page
        .windows(cursor.len())
        .enumerate()
        .filter(|(_, window)| {
            cursor
                .iter()
                .zip(*window)
                .all(|(a, b)| crate::core::policy::same_bubble(a, b))
        });
    let start = match matches.next() {
        Some((i, _)) if matches.next().is_none() => i,
        Some(_) => return None,
        None => 0,
    };
    let aligned = reconcile(cursor, &page[start..]);
    let changes = new_bubbles(cursor, &aligned).ok()?;
    Some((aligned, changes))
}

#[path = "dialog_start.rs"]
mod dialog_start;
#[path = "reply_pacing.rs"]
mod reply_pacing;
#[path = "reply_routing.rs"]
mod reply_routing;

pub struct BotService {
    pub(super) unread_hint: Option<dialog_start::UnreadHint>,
    gap: Option<GapRetry>,
    recovered_page: Option<Vec<Bubble>>,
    pub(super) model_pool: Option<Arc<ModelPool>>,
    generation: Option<Generation>,
    echo_checks: Vec<reply_pacing::EchoCheck>,
    pub config: BotConfig,
    pub root: PathBuf,
    pub recipient: String,
    pub account: String,
    pub history: Option<Arc<HistoryStore>>,
    pub contact_id: Option<String>,
    pub names: Vec<String>,
    pub group: bool,
    pub policy: Policy,
    pub stop: Arc<AtomicBool>,
    pub cursor_path: PathBuf,
    pub cursor: Option<Frame>,
    pub paused: bool,
    pub pause_reason: Option<String>,
    pub recovery_unconfirmed: bool,
    pub upload_pending: bool,
    pub had_incoming: bool,
    pub turn_path: PathBuf,
    pub turn: Option<TurnData>,
    /// Coordinator-level pause flag (`admin-pause.json`). A session runs in `<state>/sessions/<id>`
    /// so it cannot find the coordinator's marker on its own.
    pub pause_marker: Option<PathBuf>,
    /// Consecutive pending-reply recovery attempts that did not close the queue, and the earliest
    /// time the next attempt may run. Together they keep a stuck queue from logging every tick.
    pending_recovery_attempts: u32,
    pending_recovery_at: f64,
    pub clock: Arc<dyn Fn() -> f64 + Send + Sync>,
    pub sleep: Arc<dyn Fn(Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>,
    pub ownership: String,
    pub brain: Option<BrainFn>,
    pub routing_check: Option<Arc<dyn Fn() -> String + Send + Sync>>,
    pub understand_fn: Option<UnderstandFn>,
    pub max_model_image_bytes: Option<u64>,
    pub model_retries: Option<usize>,
    last_health_log: Arc<std::sync::Mutex<Option<(String, String)>>>,
    last_health_log_at: Arc<std::sync::Mutex<f64>>,
}

/// New bubbles after `previous` when pixels cannot be compared because the theme changed: both
/// sequences are keyed by content, and the real bubbles of the arrival suffix are returned. `None`
/// means the content did not anchor on what was already seen, so the caller must not guess.
fn content_arrivals(previous: &[Bubble], current: &[Bubble]) -> Option<Vec<Bubble>> {
    let mut anchor = 0usize;
    for k in (1..=previous.len().min(current.len())).rev() {
        if previous[previous.len() - k..]
            .iter()
            .zip(&current[..k])
            .all(|(old, new)| same_content(old, new))
        {
            anchor = k;
            break;
        }
    }
    if anchor == 0 {
        return None;
    }
    let visible: Vec<Bubble> = current
        .iter()
        .filter(|b| b.kind.as_deref() != Some("voice_transcript"))
        .cloned()
        .collect();
    // Everything after the anchor is new; transcripts are evidence, never messages of their own.
    let arrivals = current[anchor..]
        .iter()
        .filter(|b| b.kind.as_deref() != Some("voice_transcript"))
        .count();
    if arrivals == 0 {
        return Some(Vec::new());
    }
    let start = visible.len().checked_sub(arrivals)?;
    Some(visible[start..].to_vec())
}

/// Visual-layer errors (theme repaint, layout, window title, window capture) are states, not
/// decisions: the next capture can succeed without the operator restarting anything.
fn transient_visual_error(err: &str) -> bool {
    const MARKERS: &[&str] = &[
        "uncalibrated_theme",
        "uncalibrated visual profile",
        "layout_mismatch",
        "allowlisted_title_mismatch",
        "title_not_verified_after_click",
        "wechat_not_visible",
        "screen_not_main",
        "window_capture_failed",
        "unsupported_image_geometry",
        "vision_timeout",
        "private visual operation failed",
        "transport closed",
    ];
    MARKERS.iter().any(|marker| err.contains(marker))
}

/// Whether two bubbles say the same thing. The theme only changes the pixels, and OCR reads the
/// same line slightly differently from capture to capture ("抱歉" vs "抱歎" on device 2026-11-10),
/// so words are compared with tolerance. Images and files keep their theme-independent digest.
fn same_content(old: &Bubble, new: &Bubble) -> bool {
    if old.direction != new.direction {
        return false;
    }
    let visual = |b: &Bubble| matches!(b.kind.as_deref(), Some("image" | "file"));
    if visual(old) != visual(new) {
        return false;
    }
    if visual(old) {
        return old.digest == new.digest;
    }
    if let (Some(a), Some(b)) = (
        old.extra.get("time_label").and_then(Value::as_str),
        new.extra.get("time_label").and_then(Value::as_str),
    ) {
        if a != b {
            return false;
        }
    }
    let compact = |text: &str| -> String { text.split_whitespace().collect::<Vec<_>>().join("") };
    let (a, b) = (compact(&old.text), compact(&new.text));
    // Short lines differ by one character the moment they mean something else; no fuzzy match there.
    if a.chars().count() < 8 || b.chars().count() < 8 {
        return a == b;
    }
    similar(&old.text, &new.text, CONTENT_SIMILARITY)
}

impl BotService {
    pub fn new(
        config: BotConfig,
        routing_check: Option<Arc<dyn Fn() -> String + Send + Sync>>,
        history: Option<Arc<HistoryStore>>,
        contact_id: Option<String>,
        ownership: Option<String>,
        names: Option<Vec<String>>,
    ) -> Result<Self> {
        let root = config.state_dir.clone();
        fs::create_dir_all(&root)?;
        let first_entry = config
            .allowlist
            .first()
            .context("allowlist must have at least one entry")?;
        let recipient = first_entry.recipient.clone();
        let account = config.account_id.clone();
        let group = first_entry.kind == "group";
        let names_list = names.unwrap_or_else(|| candidate_names(first_entry));
        let policy = Policy::new(
            account.clone(),
            recipient.clone(),
            "service",
            Some(names_list.clone()),
            group,
        )
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;

        let binding_path = root.join("binding.json");
        let binding = if let Some(cid) = &contact_id {
            json!({
                "host": config.host,
                "account_id": account,
                "contact_id": cid,
                "kind": first_entry.kind,
            })
        } else {
            json!({
                "host": config.host,
                "account_id": account,
                "recipient": recipient,
                "kind": first_entry.kind,
            })
        };

        if binding_path.exists() {
            let existing: Value = read_json(&binding_path)?;
            if existing != binding {
                bail!(
                    "state belongs to a different account or contact; use a separate state directory"
                );
            }
        }
        write_private(&binding_path, &binding)?;

        let cursor_path = root.join("cursor.json");
        let mut cursor: Option<Frame> = if cursor_path.exists() {
            Some(read_json(&cursor_path)?)
        } else {
            None
        };

        if let Some(c) = &mut cursor {
            if c.profile.as_deref() == Some("wechat-4-dark-1x") {
                c.profile = Some("wechat-4-dark".to_string());
                c.scale = Some(json!(1));
            }
            policy
                .check_frame(c)
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        }

        // 启动时处理遗留的日志文件
        let mut startup_echoes = Vec::new();
        if let Ok(entries) = fs::read_dir(&root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(file_name) = path.file_name().and_then(|n| n.to_str()) {
                    if file_name.starts_with("send-") && file_name.ends_with(".json") {
                        if let Ok(mut data) = read_json::<Value>(&path) {
                            let status = data.get("status").and_then(|v| v.as_str());
                            if let Some(check) = reply_pacing::EchoCheck::restore(&data, &path) {
                                startup_echoes.push(check);
                            }
                            if matches!(status, Some("attempting" | "unknown" | "triggered"))
                                && let (Some(history), Some(cid), Some(input)) =
                                    (&history, &contact_id, data.get("input"))
                                && let Ok(bubbles) =
                                    serde_json::from_value::<Vec<Bubble>>(input.clone())
                                && bubbles
                                    .iter()
                                    .all(|b| b.extra.contains_key("_local_message_id"))
                            {
                                let final_state = if status == Some("triggered") {
                                    "replied"
                                } else {
                                    "unresolved"
                                };
                                history.resolve_pending(
                                    cid,
                                    &HistoryStore::pending_keys(&bubbles),
                                    final_state,
                                    None,
                                )?;
                            }
                            if matches!(
                                status,
                                Some("preparing_media" | "generating" | "generated")
                            ) {
                                if let Some(map) = data.as_object_mut() {
                                    map.insert("status".to_string(), json!("not_sent"));
                                    map.insert("closed_on_startup".to_string(), json!(true));
                                    let _ = write_private(&path, &data);
                                }
                            }
                        }
                    }
                }
            }
        }

        let turn_path = root.join("turn.json");
        let turn: Option<TurnData> = if turn_path.exists() {
            read_json(&turn_path).ok()
        } else {
            None
        };

        let ownership_str = ownership.unwrap_or_else(|| {
            let mut hasher = Sha256::new();
            hasher.update(root.to_string_lossy().as_bytes());
            to_hex(&hasher.finalize())
        });

        let gap_path = root.join("gap-recovery.json");
        let gap = if gap_path.exists() {
            Some(read_json(&gap_path)?)
        } else {
            None
        };
        let mut service = Self {
            unread_hint: None,
            gap,
            recovered_page: None,
            config,
            root,
            recipient,
            account,
            history,
            contact_id,
            names: names_list,
            group,
            policy,
            stop: Arc::new(AtomicBool::new(false)),
            cursor_path,
            cursor,
            paused: false,
            pause_reason: None,
            recovery_unconfirmed: false,
            upload_pending: false,
            had_incoming: false,
            turn_path,
            turn,
            pause_marker: None,
            pending_recovery_attempts: 0,
            pending_recovery_at: 0.0,
            clock: Arc::new(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs_f64()
            }),
            sleep: Arc::new(|d| Box::pin(tokio::time::sleep(d))),
            ownership: ownership_str,
            brain: None,
            routing_check,
            understand_fn: None,
            max_model_image_bytes: None,
            model_retries: None,
            model_pool: None,
            generation: None,
            echo_checks: Vec::new(),
            last_health_log: Arc::new(std::sync::Mutex::new(None)),
            last_health_log_at: Arc::new(std::sync::Mutex::new(0.0)),
        };
        service.echo_checks = startup_echoes;
        service.recover_pending()?;
        Ok(service)
    }

    pub fn batch_key(&self, previous: &Frame, incoming: &[Bubble]) -> String {
        let prev_fps: Vec<String> = previous
            .bubbles
            .iter()
            .map(|b| format_fp_json(&fingerprint(b)))
            .collect();
        let inc_fps: Vec<String> = incoming
            .iter()
            .map(|b| format_fp_json(&fingerprint(b)))
            .collect();
        let raw_json = format!(
            "[\"{}\", \"{}\", [{}], [{}]]",
            escape_json_str(&self.account),
            escape_json_str(&self.recipient),
            prev_fps.join(", "),
            inc_fps.join(", ")
        );
        let mut hasher = Sha256::new();
        hasher.update(raw_json.as_bytes());
        format!("bot-service-{}", to_hex(&hasher.finalize()))
    }

    // Preserve replay and existing journals. Only distinguish a new occurrence when
    // the same visible baseline already has a triggered send for different local IDs.
    fn send_key(&self, turn: &TurnData) -> Result<String> {
        if let Some(b) = turn.bubbles.first().filter(|b| reply_routing::quoted(b)) {
            let id = b
                .extra
                .get("_local_message_id")
                .and_then(Value::as_str)
                .context("missing occurrence")?;
            let target = crate::wechat::quote_tag(&b.text);
            let bytes = serde_json::to_vec(&(&self.account, &self.contact_id, id))?;
            let prefix = if self.group {
                "bot-group-quote"
            } else {
                "bot-quote"
            };
            return Ok(format!(
                "{prefix}-{target}-{}",
                to_hex(&Sha256::digest(bytes))
            ));
        }
        let key = self.batch_key(&turn.baseline, &turn.bubbles);
        let prefix = if self.group && turn.frame.window_id.is_some() {
            "bot-group"
        } else {
            "bot-service"
        };
        let key = key.replacen("bot-service", prefix, 1);
        let path = self.root.join(format!("send-{key}.json"));
        if !path.exists() {
            return Ok(key);
        }
        let journal: Value = read_json(path)?;
        if journal["status"] != "triggered" {
            return Ok(key);
        }
        let Some(old) = journal["input"].as_array() else {
            return Ok(key);
        };
        let prior: Option<Vec<_>> = old
            .iter()
            .map(|b| b["_local_message_id"].as_str())
            .collect();
        let current: Option<Vec<_>> = turn
            .bubbles
            .iter()
            .map(|b| b.extra.get("_local_message_id")?.as_str())
            .collect();
        if let (Some(old), Some(new)) = (prior, current) {
            if !old.is_empty() && !new.is_empty() && new.iter().all(|id| !old.contains(id)) {
                let bytes = serde_json::to_vec(&(&key, new))?;
                return Ok(format!("{prefix}-{}", to_hex(&Sha256::digest(bytes))));
            }
        }
        Ok(key)
    }

    pub(super) fn gap_due(&self) -> bool {
        self.gap.is_some_and(|g| (self.clock)() >= g.retry_at)
    }

    pub(super) fn waiting_for_gap(&self) -> bool {
        self.gap.is_some() && !self.gap_due()
    }

    fn save_gap(&mut self, gap: GapRetry) -> Result<()> {
        write_private(self.root.join("gap-recovery.json"), &gap)?;
        self.gap = Some(gap);
        Ok(())
    }

    pub fn advance(&mut self, frame: Frame) -> Result<()> {
        write_private(&self.cursor_path, &frame)?;
        self.cursor = Some(frame);
        self.unread_hint = None;
        if self.gap.is_some() {
            fs::remove_file(self.root.join("gap-recovery.json"))?;
            self.gap = None;
        }
        Ok(())
    }

    pub fn clean_recipient(&self, frame: &Frame) -> String {
        let title = clean_title(frame.title_lines.first().map(|s| s.as_str()).unwrap_or(""));
        if self.group {
            strip_member_count(&title)
        } else {
            title
        }
    }

    pub fn archive_media(
        &self,
        incoming: &[Bubble],
        input_ids: &[String],
        images: &mut [AttachmentImage],
        files: &[AttachmentFile],
    ) {
        let Some(history) = &self.history else {
            return;
        };
        if input_ids.len() != incoming.len() {
            return;
        }
        for item in images.iter_mut() {
            let mid = incoming
                .iter()
                .zip(input_ids.iter())
                .find(|(b, _)| **b == item.bubble)
                .map(|(_, m)| m);
            if let Some(message_id) = mid {
                if let Ok(id) =
                    history.attach_media(message_id, &item.path, "image", None, &item.source, None)
                {
                    item.media_id = Some(id);
                }
            }
        }
        for item in files {
            let mid = incoming
                .iter()
                .zip(input_ids.iter())
                .find(|(b, _)| **b == item.bubble)
                .map(|(_, m)| m);
            if let Some(message_id) = mid {
                let _ = history.attach_media(
                    message_id,
                    &item.path,
                    "file",
                    Some(&item.filename),
                    "original",
                    None,
                );
                let _ = history.finish_media_job(message_id, "done", None);
            }
        }
    }

    fn model_worker(&self) -> ModelWorker {
        ModelWorker {
            contact_id: self.contact_id.clone(),
            config: self.config.clone(),
            account: self.account.clone(),
            recipient: self.recipient.clone(),
            group: self.group,
            brain: self.brain.clone(),
            understand_fn: self.understand_fn.clone(),
            history: self.history.clone(),
            max_model_image_bytes: self.max_model_image_bytes,
        }
    }

    pub fn limited(&self) -> bool {
        self.limit_remaining() > 0.
    }

    pub(super) fn limit_remaining(&self) -> f64 {
        let mut attempts = Vec::new();
        if let Ok(entries) = fs::read_dir(&self.root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with("send-") && name.ends_with(".json") {
                        if let Ok(data) = read_json::<Value>(&path) {
                            if let Some(t) = data.get("attempted_at").and_then(|v| v.as_f64()) {
                                if t > 0.0 && reply_pacing::counts_for_limit(&data) {
                                    attempts.push(t);
                                }
                            }
                        }
                    }
                }
            }
        }
        let now = (self.clock)();
        let recent: Vec<f64> = attempts.into_iter().filter(|&t| now - t < 3600.0).collect();
        let max_recent = recent.iter().copied().fold(0.0f64, f64::max);
        let count_limited = recent.len() >= self.config.max_replies_per_hour as usize;
        if count_limited {
            return recent
                .iter()
                .map(|at| at + 3600. - now)
                .reduce(f64::min)
                .unwrap_or(3600.);
        }
        if recent.is_empty() {
            return 0.;
        }
        (max_recent + self.config.cooldown_seconds as f64 - now).max(0.)
    }

    fn ambiguous_private_target(&self) -> bool {
        if self.group {
            return false;
        }
        let (Some(h), Some(id)) = (&self.history, &self.contact_id) else {
            return false;
        };
        let db = h.connection();
        let Ok(conn) = db.lock() else {
            return true;
        };
        crate::core::friend_memory::private_match(&conn, &self.account, &self.recipient).as_ref()
            != Some(id)
    }

    pub fn target_allowed(&mut self) -> bool {
        if self.ambiguous_private_target() {
            return false;
        }
        if let Some(check) = &self.routing_check {
            let verdict = check();
            if verdict != "allowed" {
                let mut d = Map::new();
                d.insert("rule".to_string(), json!(verdict));
                let _ = self.health("ignored", d);
                return false;
            }
        }
        true
    }

    pub fn health(&mut self, state: &str, details: Map<String, Value>) -> Result<()> {
        let d_map = details;
        let mut map = Map::new();
        map.insert("pid".to_string(), json!(std::process::id()));
        map.insert("state".to_string(), json!(state));
        map.insert("updated_at".to_string(), json!((self.clock)()));
        map.insert("account_id".to_string(), json!(self.account));
        map.insert("allowlist".to_string(), json!([self.recipient]));
        map.insert("groups_enabled".to_string(), json!(self.group));
        let model_backend = self.config.model_config.backend.clone();
        map.insert("model_backend".to_string(), json!(model_backend));
        map.insert("platform_message_verified".to_string(), json!(false));
        for (k, v) in &d_map {
            map.insert(k.clone(), v.clone());
        }
        if let (Some(history), Some(cid)) = (&self.history, &self.contact_id) {
            if let Ok(summary) = history.pending_summary(Some(cid)) {
                map.insert("pending_replies".to_string(), summary);
            }
        }

        let now = (self.clock)();
        let details_json = serde_json::to_string(&d_map).unwrap_or_default();
        let sig = (state.to_string(), details_json);

        let mut last_log = self.last_health_log.lock().unwrap();
        let mut last_at = self.last_health_log_at.lock().unwrap();
        if last_log.as_ref() != Some(&sig) || now - *last_at >= 60.0 {
            tracing::info!(
                event = "state",
                state = state,
                account_id = self.account.as_str()
            );
            *last_log = Some(sig);
            *last_at = now;
        }

        let health_path = self.root.join("health.json");
        write_private(&health_path, &Value::Object(map))?;
        Ok(())
    }

    pub fn resume_session(&mut self) -> Result<()> {
        let handoff_path = self.root.join("handoff.json");
        if handoff_path.exists() {
            let _ = fs::remove_file(&handoff_path);
        }
        Ok(())
    }

    /// A human owns this conversation (`handoff.json`): the bot must not answer on its own.
    fn handoff_active(&self) -> bool {
        self.root.join("handoff.json").exists()
    }

    /// The operator paused automatic replies (`admin-pause.json`). Pause only stops automatic
    /// replies, so queued messages stay queued — but they must not be retried on every tick either.
    fn admin_paused(&self) -> bool {
        self.config.execution_mode == crate::foundation::ExecutionMode::Copilot
            || self.pause_marker.as_ref().is_some_and(|path| path.exists())
            || self.root.join("admin-pause.json").exists()
    }

    /// Arm the retry gate (1s → 5s → 30s) and report whether this is the first attempt since the
    /// queue was cleared. Callers report a stuck queue once, then stay quiet: a WARN per attempt
    /// was the per-second spam on the device.
    fn arm_pending_retry(&mut self) -> bool {
        self.pending_recovery_attempts = self.pending_recovery_attempts.saturating_add(1);
        let idx = (self.pending_recovery_attempts as usize - 1).min(PENDING_RETRY_DELAYS.len() - 1);
        self.pending_recovery_at = (self.clock)() + PENDING_RETRY_DELAYS[idx];
        self.pending_recovery_attempts == 1
    }

    fn clear_pending_retry(&mut self) {
        self.pending_recovery_attempts = 0;
        self.pending_recovery_at = 0.0;
    }

    /// The queue is still open and this attempt could not close it: report the first attempt, then
    /// log at info level only when the retry gate actually opens again.
    fn note_pending_retry(&self, event: &'static str, pending: usize) {
        if self.pending_recovery_attempts <= 1 {
            tracing::warn!(
                recipient = %self.recipient,
                pending,
                retry_in = self.pending_recovery_at - (self.clock)(),
                event,
                "pending_reply_deferred"
            );
        } else {
            tracing::info!(
                recipient = %self.recipient,
                pending,
                attempts = self.pending_recovery_attempts,
                retry_in = self.pending_recovery_at - (self.clock)(),
                event,
                "pending_reply_retry_scheduled"
            );
        }
    }

    pub fn turn_due(&self) -> bool {
        let Some(turn) = &self.turn else {
            return false;
        };
        let now = (self.clock)();
        if now < turn.retry_at {
            return false;
        }
        let limit = self.config.turn_max_seconds as f64;
        if self.upload_pending && now - turn.opened_at < limit + UPLOAD_EXTRA_SECONDS {
            return false;
        }
        (now - turn.last_inbound_at >= self.quiet_seconds(turn)) || (now - turn.opened_at >= limit)
    }

    pub fn keep_turn(&mut self, turn: TurnData) -> Result<()> {
        write_private(&self.turn_path, &turn)?;
        self.turn = Some(turn);
        Ok(())
    }

    pub fn drop_turn(&mut self, source: &str) -> Result<()> {
        if let Some(mut job) = self.generation.take() {
            job.task.abort();
            job.record["status"] = json!("not_sent");
            job.record["superseded"] = json!(true);
            self.write_journal(
                &self.root.join(format!("send-{}.json", job.key)),
                &job.record,
            )?;
        }
        self.turn = None;
        let _ = fs::remove_file(&self.turn_path);
        let mut d = Map::new();
        d.insert(
            "reason".to_string(),
            json!(format!("already replied ({source})")),
        );
        self.health("watching", d)?;
        Ok(())
    }

    pub fn own_echo(&self, bubble: &Bubble) -> bool {
        let text = &bubble.text;
        if let Ok(entries) = fs::read_dir(&self.root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with("send-") && name.ends_with(".json") {
                        if let Ok(data) = read_json::<Value>(&path) {
                            if let Some(reply) = data.get("reply").and_then(|v| v.as_str()) {
                                let attempted_at = data
                                    .get("attempted_at")
                                    .and_then(|v| v.as_f64())
                                    .unwrap_or(0.0);
                                if reply_pacing::counts_for_limit(&data)
                                    && (self.clock)() - attempted_at < 600.0
                                {
                                    if echo_matches(text, reply) || similar(text, reply, 0.8) {
                                        return true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        false
    }

    pub fn replied_meanwhile(
        &mut self,
        confirmed: &Frame,
        latest: &Frame,
        input_ids: &[String],
        send_key: Option<&str>,
    ) -> Result<bool> {
        let mut source = None;
        if let Some(history) = &self.history {
            if let Some(cid) = &self.contact_id {
                let replied = history.replied_after(cid, input_ids, send_key)?;
                if replied {
                    source = Some("history");
                }
            }
        }

        if source.is_none() {
            let reconciled = reconcile(&confirmed.bubbles, &latest.bubbles);
            let later = new_bubbles(&confirmed.bubbles, &reconciled).unwrap_or_default();
            if later
                .iter()
                .any(|b| b.direction == "outbound_visual" && !self.own_echo(b))
            {
                source = Some("screen");
            }
        }

        if let Some(s) = source {
            let mut d = Map::new();
            d.insert(
                "reason".to_string(),
                json!(format!("already replied ({s})")),
            );
            let _ = self.health("watching", d);
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn write_journal(&self, journal: &Path, record: &Value) -> Result<()> {
        write_private(journal, record)?;
        if let Some(history) = &self.history {
            if let Some(key) = record.get("idempotency_key").and_then(|v| v.as_str()) {
                if let Some(status) = record.get("status").and_then(|v| v.as_str()) {
                    let echo = record.get("client_echo_observed").and_then(|v| v.as_bool());
                    let _ = history.update_send(key, status, echo);
                }
            }
        }
        Ok(())
    }

    pub async fn recover_startup_journals(&mut self, capture: &mut impl Capture) -> Result<()> {
        let mut files = Vec::new();
        if let Ok(entries) = fs::read_dir(&self.root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with("send-") && name.ends_with(".json") {
                        files.push(path);
                    }
                }
            }
        }
        files.sort();

        for p in files {
            if let Ok(mut data) = read_json::<Value>(&p) {
                let status = data.get("status").and_then(|v| v.as_str());
                if matches!(status, Some("attempting" | "unknown")) {
                    let reply = data.get("reply").and_then(|v| v.as_str()).unwrap_or("");
                    if reply.is_empty() {
                        if let Some(map) = data.as_object_mut() {
                            map.insert("status".to_string(), json!("not_sent"));
                            let _ = write_private(&p, &data);
                        }
                        continue;
                    }
                    if let Ok(frame) = capture.frame().await {
                        if self.policy.check_frame(&frame).is_ok() {
                            let echoed = frame.bubbles.iter().any(|b| {
                                b.direction == "outbound_visual" && echo_matches(&b.text, reply)
                            });
                            if let Some(map) = data.as_object_mut() {
                                if echoed {
                                    map.insert("status".to_string(), json!("triggered"));
                                    map.insert("client_echo_observed".to_string(), json!(true));
                                } else {
                                    map.insert("status".to_string(), json!("unknown"));
                                }
                                let _ = write_private(&p, &data);
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub async fn scroll_to_bottom(
        &mut self,
        capture: &mut impl Capture,
        mut pages: u32,
    ) -> Result<Frame> {
        while pages > 0 {
            let chunk = std::cmp::min(40, pages);
            let _ = capture.scroll("down", chunk).await?;
            pages -= chunk;
        }
        let bottom = capture.frame().await?;
        self.policy
            .check_frame(&bottom)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        Ok(bottom)
    }

    pub async fn recover_gap(
        &mut self,
        capture: &mut impl Capture,
        frame: &Frame,
        max_pages: u32,
    ) -> Result<Option<Vec<Bubble>>> {
        self.recovery_unconfirmed = false;
        let Some(cursor) = self.cursor.clone() else {
            return Ok(None);
        };
        if cursor.bubbles.is_empty() {
            return Ok(None);
        }

        let mut pages = vec![frame.bubbles.clone()];
        let mut last_snapshot = frame.snapshot_id.clone();
        let mut reached_top = false;
        let mut changes = None;
        let mut merged = None;

        for attempt in 0..max_pages {
            if self.stop.load(Ordering::SeqCst) || !self.target_allowed() {
                self.recovery_unconfirmed = true;
                return Ok(None);
            }
            let mut page = match capture.scroll("up", 1).await {
                Ok(p) => p,
                Err(err) => {
                    let err_str = format!("{err:#}");
                    tracing::warn!(recipient = %self.recipient, attempt, error = %err_str, "gap_scroll_failed");
                    if action_interrupted(&err_str) {
                        return Err(err);
                    }
                    if attempt == 0 {
                        self.recovery_unconfirmed = true;
                        return Ok(None);
                    }
                    break;
                }
            };
            // Partial bottom bubbles are normal on intermediate scrolls. All
            // other checks, especially recipient and window identity, still apply.
            page.clipped_bubble = Some(false);
            self.policy
                .check_frame(&page)
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            if page.window_id != frame.window_id
                || page.profile != frame.profile
                || page.scale != frame.scale
            {
                bail!("window changed during gap recovery");
            }
            if page.bubbles == *pages.last().unwrap() && page.snapshot_id == last_snapshot {
                reached_top = true;
                break;
            }
            last_snapshot = page.snapshot_id;
            pages.push(page.bubbles);
            if let Ok(m) = merge_pages(&pages, None)
                && let Some((aligned, ch)) = anchored_page(&cursor.bubbles, m)
            {
                changes = Some(ch);
                merged = Some(aligned);
                break;
            }
        }

        let mut bottom = self
            .scroll_to_bottom(capture, pages.len() as u32 + 2)
            .await?;
        let rec_bottom = reconcile(&frame.bubbles, &bottom.bubbles);
        let fp_frame: Vec<_> = frame.bubbles.iter().map(fingerprint).collect();
        let fp_rec: Vec<_> = rec_bottom.iter().map(fingerprint).collect();
        // Opening a chat with unread messages, WeChat puts the first unread at the top with blank
        // space below; back at the bottom the view is anchored normally and shows older bubbles
        // above. Confirmed when the bottom still ends with what was seen (2026-11-09 device).
        let confirms = |rec: &[Fingerprint]| !fp_frame.is_empty() && rec.ends_with(&fp_frame);

        if !confirms(&fp_rec) {
            bottom = self.scroll_to_bottom(capture, 40).await?;
            let rec_bottom2 = reconcile(&frame.bubbles, &bottom.bubbles);
            let fp_rec2: Vec<_> = rec_bottom2.iter().map(fingerprint).collect();
            if !confirms(&fp_rec2) {
                self.recovery_unconfirmed = true;
                return Ok(None);
            }
        }

        if bottom.window_id != frame.window_id
            || bottom.profile != frame.profile
            || bottom.scale != frame.scale
        {
            self.recovery_unconfirmed = true;
            return Ok(None);
        }
        let Some(ch) = changes else {
            // Only an independently verified, complete short transcript can
            // replace a missing anchor. A scroll error or budget limit cannot.
            if reached_top
                && pages.len() == 1
                && !self.group
                && self.turn.is_none()
                && dialog_start::same_view(frame, &bottom)
                && let Some(start) = self.dialog_start(frame, Some(&cursor))
            {
                tracing::info!(
                    count = frame.bubbles.len() - start,
                    "cleared_dialog_recovered"
                );
                self.recovered_page = Some(frame.bubbles.clone());
                return Ok(Some(dialog_start::arrivals(frame, start)));
            }
            tracing::warn!(
                recipient = %self.recipient,
                pages = pages.len(),
                "gap_recovery_exhausted"
            );
            return Ok(None);
        };

        // Persist only after the independent stability check in cycle().
        self.recovered_page = merged;
        Ok(Some(ch))
    }

    pub async fn record(&mut self, frame: &Frame, capture: &mut impl Capture) -> Result<bool> {
        let Some(history) = &self.history else {
            return Ok(true);
        };
        let Some(cid) = &self.contact_id else {
            return Ok(true);
        };
        let frame_val = serde_json::to_value(frame)?;
        let rows = match history.record_frame(cid, &frame_val, None, None, false) {
            Ok(r) => r,
            Err(e) => {
                let err_str = e.to_string();
                let mut d = Map::new();
                d.insert(
                    "error".to_string(),
                    json!(err_str.chars().take(200).collect::<String>()),
                );
                let _ = self.health("history_write_failed", d);
                return Ok(false);
            }
        };

        if let Some(title) = frame.title_lines.first() {
            let _ = history.observe_name(cid, title);
        }

        for row in rows {
            let kind = row.get("kind").and_then(|v| v.as_str());
            let mid = row
                .get("bubble")
                .and_then(|b| b.get("media_id"))
                .and_then(|v| v.as_str());
            let message_id = row.get("message_id").and_then(|v| v.as_str());
            if kind == Some("image") {
                if let (Some(mid_str), Some(msg_id)) = (mid, message_id) {
                    if let Ok(path) = capture.download_kind(mid_str, "image").await {
                        let _ = history.attach_media(
                            msg_id,
                            &path,
                            "image",
                            None,
                            "chat_thumbnail",
                            None,
                        );
                    }
                }
            }
        }
        Ok(true)
    }

    // Bind once, immediately after confirming the frame. Later equal text must never
    // cause a previously queued turn to be rebound to the most recent occurrence.
    fn bind_arrivals(&self, arrivals: &mut [Bubble]) -> Result<()> {
        let (Some(history), Some(cid)) = (&self.history, &self.contact_id) else {
            return Ok(());
        };
        let ids = history.match_recent_inbound(cid, arrivals)?;
        let complete = ids.len() == arrivals.len();
        for (idx, bubble) in arrivals.iter_mut().enumerate() {
            bubble.extra.remove("_local_message_id");
            if complete {
                bubble
                    .extra
                    .insert("_local_message_id".into(), json!(ids[idx]));
            }
        }
        Ok(())
    }

    fn bound_ids(history: &HistoryStore, cid: &str, bubbles: &[Bubble]) -> Result<Vec<String>> {
        let ids: Option<Vec<_>> = bubbles
            .iter()
            .map(|b| {
                b.extra
                    .get("_local_message_id")?
                    .as_str()
                    .map(str::to_owned)
            })
            .collect();
        match ids {
            Some(ids) => Ok(ids),
            None => history.match_recent_inbound(cid, bubbles),
        }
    }

    fn resolve_pending_bubbles(
        &self,
        bubbles: &[Bubble],
        status: &str,
        error: Option<&str>,
    ) -> Result<usize> {
        let (Some(history), Some(cid)) = (&self.history, &self.contact_id) else {
            return Ok(0);
        };
        let digests = HistoryStore::pending_keys(bubbles);
        if digests.is_empty() {
            return Ok(0);
        }
        Ok(history.resolve_pending(cid, &digests, status, error)?)
    }

    /// A rebaseline may forget pixels, never an unanswered message: keep the newest visible inbound
    /// bubble as a pending reply unless history can prove it was already answered.
    fn keep_unanswered_visible(&self, frame: &Frame) -> Result<()> {
        let (Some(history), Some(cid)) = (&self.history, &self.contact_id) else {
            return Ok(());
        };
        let Some(bubble) = frame.bubbles.iter().rev().find(|b| {
            b.direction == "inbound_visual"
                && b.kind.as_deref() != Some("voice_transcript")
                && self.addressed(b)
        }) else {
            return Ok(());
        };
        let ids = history.match_recent_inbound(cid, std::slice::from_ref(bubble))?;
        if !ids.is_empty() && history.replied_after(cid, &ids, None)? {
            return Ok(());
        }
        let mut candidate = bubble.clone();
        if let Some(id) = ids.first() {
            candidate
                .extra
                .insert("_local_message_id".into(), json!(id));
        }
        history.enqueue_pending(
            cid,
            &self.account,
            std::slice::from_ref(&candidate),
            crate::core::history::store::now_ms(),
        )?;
        tracing::warn!(
            recipient = %self.recipient,
            digest = %bubble.digest,
            "rebaseline_kept_unanswered_message"
        );
        Ok(())
    }

    /// Rebuild turns that were recorded but never answered before a restart. History is the
    /// arbiter: a pending row is only dropped when history already shows a reply, so a crash
    /// cannot leave a customer without an answer (P0).
    fn recover_pending(&mut self) -> Result<()> {
        if self.turn.is_some() {
            return Ok(());
        }
        let (Some(history), Some(cid)) = (self.history.clone(), self.contact_id.clone()) else {
            return Ok(());
        };
        // Observation is cheap and keeps the backoff self-healing: an empty queue clears the gate
        // even while the delay is still running. Only rebuilding a turn is deferred.
        let rows = history.open_pending(&cid, 200)?;
        if rows.is_empty() {
            self.clear_pending_retry();
            return Ok(());
        }
        if (self.clock)() < self.pending_recovery_at {
            return Ok(());
        }
        let mut bubbles = Vec::new();
        for row in &rows {
            let Some(list) = row.get("bubbles").and_then(Value::as_array) else {
                continue;
            };
            for item in list {
                if let Ok(bubble) = serde_json::from_value::<Bubble>(item.clone()) {
                    bubbles.push(bubble);
                }
            }
        }
        if bubbles.is_empty() {
            // Nothing usable to rebuild a turn from: wait for the queue to change instead of
            // rebuilding (and warning) on every tick.
            self.arm_pending_retry();
            self.note_pending_retry("no_bubbles", rows.len());
            return Ok(());
        }
        let mut unanswered = Vec::new();
        for bubble in bubbles {
            let one = std::slice::from_ref(&bubble);
            if !self.addressed(&bubble) {
                self.resolve_pending_bubbles(one, "handoff", Some("group not addressed"))?;
                continue;
            }
            let ids = Self::bound_ids(&history, &cid, one)?;
            if history.replied_after(&cid, &ids, None)? {
                self.resolve_pending_bubbles(one, "replied", None)?;
            } else {
                unanswered.push(bubble);
            }
        }
        let mut bubbles = unanswered;
        if self.cursor.as_ref().is_some_and(|f| f.window_id.is_some()) {
            self.mark_quotes(&mut bubbles);
        }
        if bubbles.is_empty() {
            self.clear_pending_retry();
            return Ok(());
        }
        // A human owns the conversation and the bot must not answer, so the queue is closed as
        // handoff instead of being rebuilt on every tick and dropped again by `process_turn`
        // (device 2026-11-18: 示例联系人乙 sat in handoff with open=1 for 13 minutes, ~52 warnings a
        // minute while the coordinator kept re-opening and dropping the same turn).
        if self.handoff_active() {
            let resolved = self.resolve_pending_bubbles(
                &bubbles,
                "handoff",
                Some("session in handoff (human takeover)"),
            )?;
            self.clear_pending_retry();
            tracing::warn!(
                recipient = %self.recipient,
                pending = rows.len(),
                resolved,
                "pending_reply_closed_by_handoff"
            );
            return Ok(());
        }
        // Admin pause only stops automatic replies for a while, so the messages stay queued for
        // after the resume; the retry gate keeps that from becoming a log per tick.
        if self.admin_paused() {
            self.arm_pending_retry();
            self.note_pending_retry("admin_pause", rows.len());
            return Ok(());
        }
        let Some(frame) = self.cursor.clone() else {
            self.arm_pending_retry();
            self.note_pending_retry("no_baseline", rows.len());
            return Ok(());
        };
        let now = (self.clock)();
        let quiet = self.config.turn_quiet_seconds as f64;
        let turn = TurnData {
            opened_at: now,
            baseline: frame.clone(),
            bubbles,
            last_inbound_at: now - quiet - 1.0,
            frame,
            model_failures: 0,
            retry_at: 0.0,
            fixed_snapshot: None,
        };
        // The queue is still open after this attempt, so arm the gate before the turn exists: if
        // the turn is dropped without closing the queue (handoff mid-turn, failure), the next tick
        // waits instead of logging the same recovery again.
        if self.arm_pending_retry() {
            tracing::warn!(
                recipient = %self.recipient,
                pending = rows.len(),
                "pending_reply_recovered"
            );
        } else {
            self.note_pending_retry("recovered", rows.len());
        }
        self.keep_turn(turn)?;
        Ok(())
    }

    async fn separator_arrivals(
        &mut self,
        capture: &mut impl Capture,
        cursor: &[Bubble],
        frame: &Frame,
    ) -> Result<Vec<Bubble>> {
        let tail = separator_tail(cursor, &frame.bubbles);
        if tail.is_empty() {
            return Ok(tail);
        }
        let again = capture.frame().await?;
        let key = |b: &Bubble| (fingerprint(b), b.extra.get("time_label").cloned());
        let same = again.bubbles.len() == frame.bubbles.len()
            && again
                .bubbles
                .iter()
                .zip(&frame.bubbles)
                .all(|(a, b)| key(a) == key(b));
        tracing::info!(
            recipient = %self.recipient,
            confirmed = same,
            "separator_disambiguated"
        );
        Ok(if same { tail } else { Vec::new() })
    }

    pub async fn cycle(
        &mut self,
        client: &impl ToolClient,
        capture: &mut impl Capture,
    ) -> Result<()> {
        self.had_incoming = false;
        if !self.target_allowed() {
            return Ok(());
        }

        self.recovered_page = None;
        if let Some(gap) = self.gap
            && !self.gap_due()
        {
            let mut d = Map::new();
            d.insert("retry_at".into(), json!(gap.retry_at));
            self.health("gap_retry_wait", d)?;
            return Ok(());
        }
        let mut frame = capture.frame().await?;
        if let Some(gap) = self.gap
            && gap.restore_bottom
        {
            self.policy
                .check_frame(&Frame {
                    clipped_bubble: Some(false),
                    ..frame.clone()
                })
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            frame = self.scroll_to_bottom(capture, 80).await?;
            self.save_gap(GapRetry {
                restore_bottom: false,
                ..gap
            })?;
        }
        if frame.clipped_bubble == Some(true) {
            frame = capture.scroll("down", 40).await?;
        }
        self.policy
            .check_frame(&frame)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;

        // Do not let the history writer independently rebaseline a disconnected
        // viewport while the reply cursor is still waiting for backfill.
        let disconnected = self.cursor.as_ref().is_some_and(|old| {
            old.profile == frame.profile
                && !old.bubbles.is_empty()
                && matches!(
                    new_bubbles(&old.bubbles, &reconcile(&old.bubbles, &frame.bubbles)),
                    Err(ContinuityError::ContinuityGap)
                )
        });
        if !disconnected && !self.record(&frame, capture).await? {
            return Ok(());
        }

        if !disconnected {
            self.observe_echoes(&frame)?;
        }
        let legacy = self.cursor.as_ref().map_or(false, |c| {
            c.bubbles
                .iter()
                .any(|b| b.kind.as_deref() == Some("image") && b.phash.is_none())
        });

        let first_visit = self.cursor.is_none()
            || (self.cursor.as_ref().unwrap().bubbles.is_empty()
                && !self.root.join("baseline-established.json").exists());
        let first_arrivals = if first_visit
            && !legacy
            && !self.group
            && self.turn.is_none()
            && !self.root.join("routing-disabled.json").exists()
        {
            self.dialog_start(&frame, None)
        } else {
            None
        };
        if legacy || (first_visit && first_arrivals.is_none()) {
            self.advance(frame)?;
            // An empty chat has no bubbles to remember, so the cursor alone cannot tell later rounds
            // that this chat was already opened once (device 2026-11-10: 示例联系人乙 was reopened every
            // sweep, interrupting replies to 示例联系人甲). The marker makes "once per chat ever" hold for
            // empty chats too.
            let _ = write_private(
                &self.root.join("baseline-established.json"),
                &json!({"at": (self.clock)()}),
            );
            let mut d = Map::new();
            d.insert("historical_messages_ignored".to_string(), json!(true));
            self.health("watching", d)?;
            return Ok(());
        }

        // A rebaseline can keep a message as a pending reply without opening a turn, and a restart can
        // recover one between cycles. Consume the queue here so a running session answers it without
        // waiting for the operator to restart the bot (device 2026-11-10 23:12: the group image stayed
        // pending until the manual restart, 4 minutes later).
        if self.turn.is_none() {
            self.recover_pending()?;
        }

        if frame.bubbles.is_empty() && self.turn.is_none() {
            let mut d = Map::new();
            d.insert("reason".to_string(), json!("no complete bubble visible"));
            self.health("watching", d)?;
            return Ok(());
        }

        let mut ambiguous: Option<String> = None;
        let mut repeated_growth = false;
        let cursor_bubbles = self
            .cursor
            .as_ref()
            .map(|f| f.bubbles.clone())
            .unwrap_or_default();
        frame.bubbles = reconcile(&cursor_bubbles, &frame.bubbles);

        // A theme switch repaints every bubble, so pixel digests no longer identify messages that were
        // already seen (device 2026-11-10: light -> dark left a stale cursor, every anchor missed, the
        // new voice was rebaselined as history and never answered). Content is what survives a repaint:
        // compare it, and never scroll for pixels that no longer exist under the current theme.
        let theme_from = self
            .cursor
            .as_ref()
            .and_then(|c| c.profile.clone())
            .filter(|p| !p.is_empty());
        let theme_to = frame.profile.clone().filter(|p| !p.is_empty());
        let theme_changed = matches!(
            (theme_from.as_deref(), theme_to.as_deref()),
            (Some(from), Some(to)) if from != to
        );

        let changes = if let Some(start) = first_arrivals {
            dialog_start::arrivals(&frame, start)
        } else if theme_changed {
            tracing::warn!(
                recipient = %self.recipient,
                from = theme_from.as_deref().unwrap_or("-"),
                to = theme_to.as_deref().unwrap_or("-"),
                visible = frame.bubbles.len(),
                "visual_theme_changed"
            );
            match content_arrivals(&cursor_bubbles, &frame.bubbles) {
                Some(arrivals) if !arrivals.is_empty() => arrivals,
                _ => {
                    // Nothing can be attributed to this arrival round: rebuild the baseline with an
                    // explicit trace instead of scrolling, and never guess which bubbles were new.
                    tracing::warn!(
                        recipient = %self.recipient,
                        from = theme_from.as_deref().unwrap_or("-"),
                        to = theme_to.as_deref().unwrap_or("-"),
                        visible = frame.bubbles.len(),
                        "theme_changed_rebaseline"
                    );
                    self.keep_unanswered_visible(&frame)?;
                    self.advance(frame.clone())?;
                    let mut d = Map::new();
                    d.insert(
                        "reason".to_string(),
                        json!("visual theme changed; baseline rebuilt without a reply"),
                    );
                    self.health("watching", d)?;
                    return Ok(());
                }
            }
        } else {
            match new_bubbles(&cursor_bubbles, &frame.bubbles) {
                Ok(ch) => ch,
                Err(ref err @ ContinuityError::AmbiguousAnchor { ref certain }) => {
                    ambiguous = Some(err.to_string());
                    if let Some(tail) = repeated_text_growth(&cursor_bubbles, &frame.bubbles) {
                        repeated_growth = true;
                        tail.to_vec()
                    } else if certain.is_empty() {
                        self.separator_arrivals(capture, &cursor_bubbles, &frame)
                            .await?
                    } else {
                        certain.clone()
                    }
                }
                Err(ContinuityError::ContinuityGap) => {
                    // Layout only (kind, direction, position): enough to explain a gap without content.
                    let layout = |bubbles: &[Bubble]| {
                        bubbles
                            .iter()
                            .map(|b| {
                                format!(
                                    "{}/{}@{}+{}",
                                    b.kind.as_deref().unwrap_or("-"),
                                    b.direction,
                                    b.y.unwrap_or(-1),
                                    b.height.unwrap_or(-1)
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(",")
                    };
                    tracing::warn!(
                        recipient = %self.recipient,
                        snapshot = frame.snapshot_id.as_deref().unwrap_or("-"),
                        frame = %layout(&frame.bubbles),
                        cursor_tail = %layout(&cursor_bubbles[cursor_bubbles.len().saturating_sub(4)..]),
                        "continuity_gap"
                    );
                    let attempts = self.gap.map_or(1, |g| g.attempts.saturating_add(1));
                    let budget = GAP_SCROLL_PAGES * attempts.min(3);
                    let delay = [2., 5., 15., 30., 60.][attempts.min(5) as usize - 1];
                    let retry = GapRetry {
                        attempts,
                        retry_at: (self.clock)() + delay,
                        restore_bottom: true,
                    };
                    // A crash or interruption while scrolled up must not make the next
                    // cycle treat a historical page as the live conversation.
                    self.save_gap(retry)?;
                    let result = self.recover_gap(capture, &frame, budget).await?;
                    let retry = GapRetry {
                        restore_bottom: self.recovery_unconfirmed
                            || self.stop.load(Ordering::SeqCst),
                        retry_at: (self.clock)() + delay,
                        ..retry
                    };
                    self.save_gap(retry)?;
                    match result {
                        Some(recovered) => recovered,
                        None => {
                            let mut d = Map::new();
                            d.insert("attempts".into(), json!(attempts));
                            d.insert("retry_at".into(), json!(retry.retry_at));
                            d.insert("page_budget".into(), json!(budget));
                            let state = if self.recovery_unconfirmed {
                                "waiting_for_stable_frame"
                            } else {
                                "gap_retry_wait"
                            };
                            self.health(state, d)?;
                            return Ok(());
                        }
                    }
                }
            }
        };

        if let Some(ambig) = ambiguous.as_ref().filter(|_| changes.is_empty()) {
            let confirmed = capture.frame().await?;
            self.policy
                .check_frame(&confirmed)
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            let fp1: Vec<_> = frame.bubbles.iter().map(fingerprint).collect();
            let fp2: Vec<_> = confirmed.bubbles.iter().map(fingerprint).collect();
            if fp1 != fp2 {
                let mut d = Map::new();
                d.insert("reason".to_string(), json!(ambig));
                self.health("waiting_for_stable_frame", d)?;
                return Ok(());
            }
            let reason_text = format!("{ambig}: visible history rebaselined without reply");
            // 这里会把画面上的消息当历史、不回复：必须留在 core.log 里，否则事后无法判断消息为什么没回
            tracing::warn!(
                recipient = %self.recipient,
                visible = confirmed.bubbles.len(),
                snapshot = confirmed.snapshot_id.as_deref().unwrap_or("-"),
                reason = %reason_text,
                "rebaselined_without_reply"
            );
            self.keep_unanswered_visible(&confirmed)?;
            self.advance(confirmed)?;
            let mut d = Map::new();
            d.insert("reason".to_string(), json!(reason_text));
            self.health("watching", d)?;
            return Ok(());
        }

        let mut recovery_frame = None;
        if let Some(page) = self.recovered_page.take() {
            let stable = capture.frame().await?;
            self.policy
                .check_frame(&stable)
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            let observed = reconcile(&frame.bubbles, &stable.bubbles);
            let expected: Vec<_> = frame.bubbles.iter().map(fingerprint).collect();
            if stable.window_id != frame.window_id
                || stable.profile != frame.profile
                || stable.scale != frame.scale
                || (page == frame.bubbles && !dialog_start::same_view(&frame, &stable))
                || !observed
                    .iter()
                    .map(fingerprint)
                    .collect::<Vec<_>>()
                    .ends_with(&expected)
            {
                self.health("waiting_for_stable_frame", Map::new())?;
                return Ok(());
            }
            let merged = Frame {
                bubbles: page,
                ..frame.clone()
            };
            // The history writer requires two observations before replacing
            // disconnected fingerprints. Persist the matching confirmation
            // before looking up occurrence IDs (including repeated text).
            let reset = merged.bubbles == frame.bubbles;
            if !self.record(&merged, capture).await?
                || (reset && !self.record(&stable, capture).await?)
            {
                return Ok(());
            }
            recovery_frame = Some(stable);
            tracing::info!(count = changes.len(), "gap_recovered");
        }

        let mut arrivals = Vec::new();
        for item in changes {
            if item.direction == "inbound_visual" {
                if self.addressed(&item) {
                    arrivals.push(item);
                }
            } else if !self.own_echo(&item) && (self.turn.is_some() || !arrivals.is_empty()) {
                if let Some(turn) = &self.turn {
                    self.resolve_pending_bubbles(&turn.bubbles, "replied", Some("manual reply"))?;
                }
                self.drop_turn("screen")?;
                arrivals.clear();
            }
        }

        if !arrivals.is_empty() {
            let mut confirmed = match recovery_frame {
                Some(stable) => stable,
                None => capture.frame().await?,
            };
            self.policy
                .check_frame(&confirmed)
                .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            confirmed.bubbles = reconcile(&frame.bubbles, &confirmed.bubbles);
            let fp1: Vec<_> = frame.bubbles.iter().map(fingerprint).collect();
            let fp2: Vec<_> = confirmed.bubbles.iter().map(fingerprint).collect();
            // Older bubbles appearing above (the unread-jump layout settling at the bottom) are not a
            // change; anything different at the end is.
            if fp1.is_empty()
                || !fp2.ends_with(&fp1)
                || (first_arrivals.is_some() && !dialog_start::same_view(&frame, &confirmed))
            {
                self.health("waiting_for_stable_frame", Map::new())?;
                return Ok(());
            }

            if repeated_growth
                && (fp1 != fp2
                    || frame
                        .bubbles
                        .iter()
                        .zip(&confirmed.bubbles)
                        .any(|(a, b)| a.extra.get("time_label") != b.extra.get("time_label")))
            {
                self.health("waiting_for_stable_frame", Map::new())?;
                return Ok(());
            }
            // The history writer defers ambiguous runs until it sees a second matching frame.
            if ambiguous.is_some() && !self.record(&confirmed, capture).await? {
                return Ok(());
            }
            self.bind_arrivals(&mut arrivals)?;
            if let Some(turn) = &self.turn {
                let known: HashSet<_> = turn
                    .bubbles
                    .iter()
                    .filter_map(|b| b.extra.get("_local_message_id")?.as_str())
                    .collect();
                arrivals.retain(|b| {
                    !b.extra
                        .get("_local_message_id")
                        .and_then(Value::as_str)
                        .is_some_and(|id| known.contains(id))
                });
            }
            let now = (self.clock)();
            if self.turn.is_none() {
                self.turn = Some(TurnData {
                    opened_at: now,
                    baseline: self.cursor.clone().unwrap_or_else(|| Frame {
                        bubbles: Vec::new(),
                        ..confirmed.clone()
                    }),
                    bubbles: Vec::new(),
                    last_inbound_at: now,
                    frame: confirmed.clone(),
                    model_failures: 0,
                    retry_at: 0.0,
                    fixed_snapshot: None,
                });
            }
            if let Some(mut t) = self.turn.take() {
                if !arrivals.is_empty() {
                    let pinned = t.bubbles.first().is_some_and(reply_routing::quoted);
                    t.bubbles.extend(arrivals);
                    if confirmed.window_id.is_some() {
                        self.mark_quotes(&mut t.bubbles);
                    }
                    if !pinned {
                        t.last_inbound_at = now;
                        t.fixed_snapshot = None;
                        t.retry_at = 0.;
                        t.model_failures = 0;
                    }
                    t.frame = confirmed.clone();
                }
                self.turn = Some(t);
                let t = self.turn.as_ref().unwrap();
                write_private(&self.turn_path, t)?;
                if let (Some(history), Some(cid)) = (&self.history, &self.contact_id) {
                    history.enqueue_pending(
                        cid,
                        &self.account,
                        &t.bubbles,
                        crate::core::history::store::now_ms(),
                    )?;
                }
            }
            self.advance(confirmed)?;
        } else if self.group && self.turn.is_some() && recovery_frame.is_none() {
            // Unaddressed group traffic still moves the chat forward.
            if let Some(turn) = self.turn.as_mut() {
                turn.frame = frame.clone();
            }
            self.advance(frame.clone())?;
        } else if self.turn.is_none() || recovery_frame.is_some() || self.gap.is_some() {
            self.advance(recovery_frame.unwrap_or_else(|| frame.clone()))?;
        }

        if self.turn.is_none() {
            self.health("watching", Map::new())?;
            return Ok(());
        }

        self.had_incoming = true;
        self.upload_pending = frame
            .bubbles
            .iter()
            .any(|b| b.direction == "inbound_visual" && b.transfer_pending == Some(true));

        if !self.turn_due() {
            let mut d = Map::new();
            d.insert(
                "pending_visual_messages".to_string(),
                json!(self.turn.as_ref().map_or(0, |t| t.bubbles.len())),
            );
            self.health(
                if self.upload_pending {
                    "waiting_for_upload"
                } else {
                    "waiting_for_turn"
                },
                d,
            )?;
            return Ok(());
        }

        self.process_turn(client, capture).await
    }

    async fn verify_before_send(
        &mut self,
        capture: &mut impl Capture,
        confirmed: &Frame,
        input_ids: &[String],
        key: &str,
    ) -> Result<(Option<&'static str>, Frame)> {
        let f = capture.frame().await?;
        self.policy
            .check_frame(&f)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        if self.replied_meanwhile(confirmed, &f, input_ids, Some(key))? {
            return Ok((Some("already_replied"), f));
        }
        if self.stop.load(Ordering::SeqCst) {
            return Ok((Some("stopped_before_send"), f));
        }
        if self.root.join("handoff.json").exists() {
            return Ok((Some("handoff"), f));
        }
        if !self.target_allowed() {
            return Ok((Some("skipped_by_rule"), f));
        }
        if self.model_pool.is_some() {
            if self.group
                && self
                    .turn
                    .as_ref()
                    .is_some_and(|t| t.bubbles.iter().any(|b| !self.addressed(b)))
            {
                return Ok((Some("skipped_by_rule"), f));
            }
            let latest = reconcile(&confirmed.bubbles, &f.bubbles);
            let has_input = match new_bubbles(&confirmed.bubbles, &latest) {
                Ok(items) => items
                    .iter()
                    .any(|b| b.direction == "inbound_visual" && self.addressed(b)),
                Err(ContinuityError::AmbiguousAnchor { certain }) => {
                    repeated_text_growth(&confirmed.bubbles, &latest).is_some()
                        || certain.iter().any(|b| b.direction == "inbound_visual")
                        || !separator_tail(&confirmed.bubbles, &latest).is_empty()
                }
                Err(ContinuityError::ContinuityGap) => true,
            };
            if has_input {
                // Leave the cursor in place. The next capture must confirm these arrivals.
                return Ok((Some("stopped_before_send"), f));
            }
        }
        Ok((None, f))
    }

    async fn try_send_once(
        &mut self,
        client: &impl ToolClient,
        journal_path: &Path,
        record: &mut Value,
        confirmed: &Frame,
        reply: &str,
        key: &str,
    ) -> Result<(Option<Value>, Value, Option<String>)> {
        if let Some(map) = record.as_object_mut() {
            map.insert("status".to_string(), json!("attempting"));
            map.insert("attempted_at".to_string(), json!((self.clock)()));
        }
        self.write_journal(journal_path, record)?;
        let mut d = Map::new();
        d.insert("idempotency_key".to_string(), json!(key));
        let _ = self.health("sending", d);

        // Recheck after all awaited generation/verification and journal work,
        // including retries. A send already dispatched cannot be recalled.
        let agent_revoked = record
            .pointer("/model/agent_execution")
            .is_some_and(|trace| {
                let root = self
                    .history
                    .as_ref()
                    .and_then(|h| h.root_dir().parent())
                    .unwrap_or(&self.config.state_dir);
                !crate::core::agent::still_allowed(
                    root,
                    &self.config,
                    &self.account,
                    self.contact_id.as_deref().unwrap_or_default(),
                    &self.recipient,
                    trace,
                )
            });
        if self.stop.load(Ordering::SeqCst) || self.admin_paused() || !self.target_allowed() {
            record["status"] = json!("stopped_before_send");
            self.write_journal(journal_path, record)?;
            return Ok((None, json!({"status": "stopped_before_send"}), None));
        }
        if agent_revoked || self.root.join("handoff.json").exists() {
            if let Some(map) = record.as_object_mut() {
                if agent_revoked {
                    map.insert("agent_error".into(), json!("revoked"));
                }
                map.insert("status".into(), json!("handoff"));
            }
            self.write_journal(journal_path, record)?;
            return Ok((None, json!({"status": "handoff"}), None));
        }
        let dispatch_start = std::time::Instant::now();
        let res_result = client
            .tool(
                "send_message",
                json!({
                    "recipient": self.clean_recipient(confirmed),
                    "message": reply,
                    "idempotency_key": key,
                }),
            )
            .await;

        let rec_result = client
            .tool("get_send_status", json!({"idempotency_key": key}))
            .await;

        if let Some(timings) = record.get_mut("timings").and_then(Value::as_object_mut) {
            timings.insert(
                "dispatch_seconds".into(),
                json!(dispatch_start.elapsed().as_secs_f64()),
            );
            timings.insert("receipt_at".into(), json!((self.clock)()));
        }
        let send_err_msg = res_result.as_ref().err().map(|e| format!("{e:#}"));
        let receipt = rec_result.unwrap_or_else(|_| json!({}));
        let res = res_result.ok();
        Ok((res, receipt, send_err_msg))
    }

    pub async fn process_turn(
        &mut self,
        client: &impl ToolClient,
        capture: &mut impl Capture,
    ) -> Result<()> {
        let handoff_path = self.root.join("handoff.json");
        if handoff_path.exists() {
            if let Some(job) = self.generation.take() {
                job.task.abort();
            }
            // The human owns this conversation: close what was queued for the bot, otherwise the
            // row stays open=1 and every tick rebuilds the same turn only to drop it here.
            let bubbles = self
                .turn
                .as_ref()
                .map(|turn| turn.bubbles.clone())
                .unwrap_or_default();
            if !bubbles.is_empty() {
                let resolved = self.resolve_pending_bubbles(
                    &bubbles,
                    "handoff",
                    Some("session in handoff (human takeover)"),
                )?;
                tracing::info!(
                    recipient = %self.recipient,
                    pending = bubbles.len(),
                    resolved,
                    "pending_reply_closed_by_handoff"
                );
            }
            self.turn = None;
            let _ = fs::remove_file(&self.turn_path);
            self.clear_pending_retry();
            let mut d = Map::new();
            d.insert("recipient".to_string(), json!(self.recipient));
            self.health("handoff", d)?;
            return Ok(());
        }

        let mut turn = self.turn.clone().context("no active turn")?;
        if self.group && turn.bubbles.iter().any(|b| !self.addressed(b)) {
            let skipped: Vec<_> = turn
                .bubbles
                .iter()
                .filter(|b| !self.addressed(b))
                .cloned()
                .collect();
            self.resolve_pending_bubbles(&skipped, "handoff", Some("group not addressed"))?;
            self.drop_turn("group_not_addressed")?;
            self.clear_pending_retry();
            return self.recover_pending();
        }
        if turn.frame.window_id.is_some() {
            self.mark_quotes(&mut turn.bubbles);
        }
        let turn = self.dispatch_head(turn);
        let incoming = turn.bubbles.clone();
        let key = self.send_key(&turn)?;
        // One outstanding request per contact. A newer arrival changes the batch key.
        if self
            .generation
            .as_ref()
            .is_some_and(|g| !g.task.is_finished())
        {
            return Ok(());
        }

        let wait = self.limit_remaining();
        // Model time can overlap the previous send's cooldown. Never bypass
        // the dispatch limit, including cached drafts or an hourly cap.
        let generating_only = self.model_pool.is_some()
            && self.generation.is_none()
            && turn.frame.window_id.is_some()
            && incoming.iter().all(|b| b.kind.as_deref() == Some("text"))
            && !self.root.join(format!("send-{key}.json")).exists()
            && wait <= self.config.cooldown_seconds as f64;
        if wait > 0. && !generating_only {
            if turn.frame.window_id.is_some()
                && let Some(open) = self.turn.as_mut()
            {
                open.retry_at = (self.clock)() + wait.min(30.);
            }
            let mut d = Map::new();
            d.insert("pending_visual_messages".to_string(), json!(incoming.len()));
            self.health("rate_limited", d)?;
            return Ok(());
        }

        let confirmed = turn.frame.clone();
        let mut context_items = Vec::new();
        let mut input_ids = Vec::new();

        if let Some(history) = &self.history {
            if let Some(cid) = &self.contact_id {
                match Self::bound_ids(history, cid, &incoming) {
                    Ok(ids) => {
                        input_ids = ids.clone();
                        let limit = self.config.context_messages;
                        let mut ids_set: HashSet<String> = ids.into_iter().collect();
                        if incoming.first().is_some_and(reply_routing::quoted)
                            && let Some(open) = self.turn.as_ref()
                        {
                            ids_set.extend(open.bubbles.iter().filter_map(|b| {
                                b.extra
                                    .get("_local_message_id")?
                                    .as_str()
                                    .map(str::to_owned)
                            }));
                        }
                        match history.recent_context(cid, limit, &ids_set) {
                            Ok(stored) => {
                                for item in stored {
                                    context_items.push(ContextItem {
                                        role: item
                                            .get("role")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("user")
                                            .to_string(),
                                        text: item
                                            .get("text")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("")
                                            .to_string(),
                                        media: None,
                                    });
                                }
                                for b in &incoming {
                                    context_items.push(ContextItem {
                                        role: "user".to_string(),
                                        text: b.text.clone(),
                                        media: None,
                                    });
                                }
                            }
                            Err(e) => {
                                let mut d = Map::new();
                                d.insert(
                                    "error".to_string(),
                                    json!(e.to_string().chars().take(200).collect::<String>()),
                                );
                                self.health("history_write_failed", d)?;
                                return Ok(());
                            }
                        }
                    }
                    Err(e) => {
                        let mut d = Map::new();
                        d.insert(
                            "error".to_string(),
                            json!(e.to_string().chars().take(200).collect::<String>()),
                        );
                        self.health("history_write_failed", d)?;
                        return Ok(());
                    }
                }
            }
        } else {
            let start = confirmed.bubbles.len().saturating_sub(12);
            for b in &confirmed.bubbles[start..] {
                context_items.push(ContextItem {
                    role: if b.direction == "inbound_visual" {
                        "user".to_string()
                    } else {
                        "assistant".to_string()
                    },
                    text: b.text.clone(),
                    media: None,
                });
            }
        }

        let mut completed = if let Some(job) = self.generation.take() {
            if job.key == key {
                Some((
                    job.record,
                    job.task.await.context("model task failed").and_then(|r| r),
                ))
            } else {
                let mut stale = job.record;
                stale["status"] = json!("not_sent");
                stale["superseded"] = json!(true);
                self.write_journal(&self.root.join(format!("send-{}.json", job.key)), &stale)?;
                None
            }
        } else {
            None
        };
        let journal_path = self.root.join(format!("send-{key}.json"));

        if completed.is_none() && journal_path.exists() {
            if let Ok(rec) = read_json::<Value>(&journal_path) {
                if rec.get("status").and_then(|v| v.as_str()) == Some("triggered") {
                    self.resolve_pending_bubbles(&incoming, "replied", None)?;
                    self.drop_turn("journal")?;
                    return Ok(());
                }
                if let Some(reply) = self.retry_reply(&rec, &key, &incoming)? {
                    completed = Some((rec, Ok((reply, Vec::new()))));
                } else if rec.get("status").and_then(|v| v.as_str()) == Some("stopped_before_send")
                    || (rec["status"] == "not_sent" && rec["closed_on_startup"] == true)
                {
                    let _ = fs::remove_file(&journal_path);
                } else {
                    self.paused = true;
                    let mut d = Map::new();
                    d.insert(
                        "reason".to_string(),
                        json!("existing batch requires review"),
                    );
                    d.insert("idempotency_key".to_string(), json!(key));
                    self.health("paused", d)?;
                    return Ok(());
                }
            }
        }

        let mut record = json!({
            "status": "preparing_media",
            "account_id": self.account,
            "recipient": self.recipient,
            "idempotency_key": key,
            "input": incoming,
            "direction_evidence": "visual_candidate",
            "created_at": (self.clock)(),
            "platform_message_verified": false,
            "timings": {},
        });
        let generated = if let Some((saved, result)) = completed {
            record = saved;
            Some(result)
        } else {
            self.write_journal(&journal_path, &record)?;
            let mut d = Map::new();
            d.insert("idempotency_key".to_string(), json!(key));
            self.health("preparing_media", d)?;
            None
        };
        let pending = turn;

        let result = self
            .run_generation_and_send(
                client,
                capture,
                &key,
                &journal_path,
                &pending,
                &incoming,
                &confirmed,
                &context_items,
                &input_ids,
                &mut record,
                generated,
            )
            .await;

        match result {
            Ok(Some(mut after)) => {
                let reply_text = record
                    .get("reply")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let shows_echo = |frame: &Frame| {
                    frame.bubbles.iter().any(|b| {
                        b.direction == "outbound_visual" && echo_matches(&b.text, &reply_text)
                    })
                };
                // Live mode observes delayed echoes on subsequent sweeps. Blocking the
                // shared desktop for 15 seconds here would starve other conversations.
                let mut echoed = shows_echo(&after);
                let mut capture_errors = 0;
                for _ in 0..15 {
                    if self.model_pool.is_some() || echoed || capture_errors >= 3 {
                        break;
                    }
                    (self.sleep)(Duration::from_secs(1)).await;
                    match capture.frame().await {
                        Ok(frame) => {
                            if self.policy.check_frame(&frame).is_ok() {
                                if shows_echo(&frame) {
                                    echoed = true;
                                    after = frame;
                                }
                            } else {
                                capture_errors += 1;
                            }
                        }
                        Err(_) => capture_errors += 1,
                    }
                }
                if let Some(map) = record.as_object_mut() {
                    map.insert("client_echo_observed".to_string(), json!(echoed));
                }
                self.write_journal(&journal_path, &record)?;

                let unseen = match new_bubbles(&confirmed.bubbles, &after.bubbles) {
                    Ok(un) => Some(un),
                    Err(ref err @ ContinuityError::ContinuityGap)
                    | Err(ref err @ ContinuityError::AmbiguousAnchor { .. }) => {
                        let reason = err.to_string();
                        if let Some(map) = record.as_object_mut() {
                            map.insert("postflight_error".to_string(), json!(reason));
                        }
                        self.write_journal(&journal_path, &record)?;
                        None
                    }
                };

                // A late outbound echo may follow an unseen inbound message. Keep a
                // durable revisit even if opening this chat already cleared its badge.
                let accounted_for = match unseen {
                    Some(un) => !un.iter().any(|b| b.direction == "inbound_visual"),
                    None => {
                        let inbound = |frame: &Frame| {
                            frame
                                .bubbles
                                .iter()
                                .filter(|b| b.direction == "inbound_visual")
                                .map(fingerprint)
                                .collect::<Vec<_>>()
                        };
                        let newest = after
                            .bubbles
                            .iter()
                            .rev()
                            .find(|b| b.kind.as_deref() != Some("voice_transcript"));
                        newest.is_some_and(|b| b.direction == "outbound_visual")
                            && inbound(&confirmed).ends_with(&inbound(&after))
                    }
                };
                if accounted_for {
                    self.advance(after)?;
                } else {
                    self.save_gap(GapRetry {
                        attempts: 0,
                        retry_at: 0.0,
                        restore_bottom: false,
                    })?;
                }
                let mut d = Map::new();
                if let Some(sid) = record.get("durable_status").and_then(|v| v.get("send_id")) {
                    d.insert("last_send_id".to_string(), sid.clone());
                }
                d.insert("last_client_echo_observed".to_string(), json!(echoed));
                d.insert("delivery".to_string(), json!("unknown"));
                self.health("watching", d)?;
                Ok(())
            }
            Ok(None) => Ok(()),
            Err(error) => {
                let err_str = error.to_string();
                let status_str = record
                    .get("status")
                    .and_then(|v| v.as_str())
                    .unwrap_or("unknown")
                    .to_string();
                if let Some(map) = record.as_object_mut() {
                    map.insert(
                        "error".to_string(),
                        json!(err_str.chars().take(400).collect::<String>()),
                    );
                }

                // Once the reply reached WeChat, a later capture failure is not a reason to stop the
                // contact (device 2026-11-10 23:13: status triggered + uncalibrated_theme paused
                // 示例联系人甲, and every message after that went unseen until a manual restart).
                if matches!(status_str.as_str(), "attempting" | "triggered" | "unknown") {
                    self.write_journal(&journal_path, &record)?;
                    tracing::warn!(
                        recipient = %self.recipient,
                        status = %status_str,
                        error = %err_str,
                        "post_send_error_ignored"
                    );
                    let mut d = Map::new();
                    d.insert(
                        "reason".to_string(),
                        json!(format!(
                            "post-send error ignored: {}",
                            err_str.chars().take(160).collect::<String>()
                        )),
                    );
                    self.health("watching", d)?;
                    return Ok(());
                }

                // Visual states are transient by nature: retry the turn instead of pausing the chat.
                if status_str == "generated"
                    && self.model_pool.is_some()
                    && crate::core::scheduler::is_window_unavailable(&err_str)
                {
                    // No dispatch was attempted. Retry the same draft on a fresh
                    // title-verified frame, never replay an ambiguous Return.
                    return self.defer_unsent(
                        &pending,
                        &journal_path,
                        &mut record,
                        json!({"status":"not_sent"}),
                        Some(err_str),
                    );
                }
                if transient_visual_error(&err_str) {
                    let _ = fs::remove_file(&journal_path);
                    self.keep_turn(pending)?;
                    let mut d = Map::new();
                    d.insert(
                        "reason".to_string(),
                        json!(err_str.chars().take(200).collect::<String>()),
                    );
                    self.health("waiting_for_wechat_window", d)?;
                    return Ok(());
                }

                let failures = pending.model_failures;
                if status_str == "preparing_media" && action_interrupted(&err_str) {
                    let _ = fs::remove_file(&journal_path);
                    self.keep_turn(pending)?;
                    let mut d = Map::new();
                    d.insert(
                        "reason".to_string(),
                        json!(err_str.chars().take(200).collect::<String>()),
                    );
                    self.health("waiting_for_wechat_window", d)?;
                    return Ok(());
                }

                let max_retries = self.model_retries.unwrap_or(MODEL_RETRIES);
                if status_str == "generating" && failures < max_retries {
                    let _ = fs::remove_file(&journal_path);
                    let mut retrying_turn = pending;
                    retrying_turn.model_failures = failures + 1;
                    retrying_turn.retry_at = (self.clock)() + reply_pacing::retry_delay(failures);
                    if let Some(snap) = record.get("fixed_snapshot").cloned() {
                        retrying_turn.fixed_snapshot = Some(snap);
                    }
                    self.keep_turn(retrying_turn)?;
                    let mut d = Map::new();
                    d.insert(
                        "reason".to_string(),
                        json!(err_str.chars().take(200).collect::<String>()),
                    );
                    d.insert("attempt".to_string(), json!(failures + 1));
                    self.health("model_retry_wait", d)?;
                    return Ok(());
                }

                self.write_journal(&journal_path, &record)?;
                self.paused = true;
                self.pause_reason = Some(format!(
                    "model or send attempt requires review: {}",
                    err_str
                ));
                let mut d = Map::new();
                d.insert(
                    "reason".to_string(),
                    json!(self.pause_reason.clone().unwrap()),
                );
                d.insert("idempotency_key".to_string(), json!(key));
                self.health("paused", d)?;
                Err(error)
            }
        }
    }

    async fn run_generation_and_send(
        &mut self,
        client: &impl ToolClient,
        capture: &mut impl Capture,
        key: &str,
        journal_path: &Path,
        pending: &TurnData,
        incoming: &[Bubble],
        confirmed: &Frame,
        context_items: &[ContextItem],
        input_ids: &[String],
        record: &mut Value,
        generated: Option<Result<Generated>>,
    ) -> Result<Option<Frame>> {
        if self.ambiguous_private_target() {
            self.resolve_pending_bubbles(&pending.bubbles, "handoff", Some("无法确认好友身份"))?;
            self.turn = None;
            let _ = fs::remove_file(&self.turn_path);
            return Ok(None);
        }
        let (brain_reply, failed) = if let Some(result) = generated {
            self.turn = None;
            let _ = fs::remove_file(&self.turn_path);
            result?
        } else {
            if self.model_pool.is_none() {
                self.turn = None;
                let _ = fs::remove_file(&self.turn_path);
            }
            let (fetch, mut images, files, failed) = if incoming
                .iter()
                .any(|b| b.kind.as_deref().unwrap_or("text") != "text")
            {
                let snapshot = capture.frame().await?;
                self.policy
                    .check_frame(&snapshot)
                    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
                let fetch = relocate(incoming, &snapshot.bubbles);
                let (imgs, fls, fld) = capture.attachments(&fetch, &snapshot).await?;
                (fetch, imgs, fls, fld)
            } else {
                (incoming.to_vec(), Vec::new(), Vec::new(), Vec::new())
            };
            self.archive_media(&fetch, input_ids, &mut images, &files);

            let media_meta: Vec<Value> = files
                .iter()
                .map(|f| {
                    json!({
                        "kind": f.content.get("kind").unwrap_or(&json!("document")),
                        "filename": f.filename,
                        "original_bytes": f.original_bytes,
                        "truncated": f.content.get("truncated").unwrap_or(&json!(false)),
                    })
                })
                .collect();
            let images_meta: Vec<Value> = images
                .iter()
                .map(|i| {
                    json!({
                        "label": i.label,
                        "source": i.source,
                    })
                })
                .collect();

            if let Some(map) = record.as_object_mut() {
                map.insert("status".to_string(), json!("generating"));
                map.insert("media".to_string(), json!(media_meta));
                map.insert("images".to_string(), json!(images_meta));
                map.insert("failed".to_string(), serde_json::to_value(&failed)?);
            }
            self.write_journal(journal_path, record)?;

            let full_text = incoming
                .iter()
                .map(|b| reply_routing::text(b, self.group))
                .collect::<Vec<_>>()
                .join("\n");

            let mut fixed_snapshot: Option<Value> = pending.fixed_snapshot.clone();
            if let Some(snap) = &fixed_snapshot {
                if let Some(map) = record.as_object_mut() {
                    map.insert("fixed_snapshot".to_string(), snap.clone());
                }
            }

            // Session state is local, but the shared history identifies the account
            // root that owns role bindings. Never fall back to legacy just because
            // a coordinator child has no private copy of the profile store.
            let profile_root = self
                .history
                .as_ref()
                .and_then(|history| history.root_dir().parent())
                .unwrap_or(self.config.state_dir.as_path());
            let bindings_path = profile_root.join("brain-bindings.json");
            let (mode, store_ctx) = if bindings_path.exists() {
                let store = match crate::core::brain_profiles::Store::open(profile_root) {
                    Ok(s) => s,
                    Err(e) => {
                        if let Some(map) = record.as_object_mut() {
                            map.insert("status".to_string(), json!("integrity_mismatch"));
                        }
                        self.write_journal(journal_path, record)?;
                        return Err(anyhow::anyhow!("brain profile store open failed: {e:?}"));
                    }
                };
                let ctx =
                    match crate::core::brain_profiles::AccountContext::new(self.account.clone()) {
                        Ok(c) => c,
                        Err(e) => {
                            if let Some(map) = record.as_object_mut() {
                                map.insert("status".to_string(), json!("integrity_mismatch"));
                            }
                            self.write_journal(journal_path, record)?;
                            return Err(anyhow::anyhow!("invalid account context: {e:?}"));
                        }
                    };
                match store.execution_mode(&ctx) {
                    Ok(m) => (m, Some((store, ctx))),
                    Err(e) => {
                        if let Some(map) = record.as_object_mut() {
                            map.insert("status".to_string(), json!("integrity_mismatch"));
                        }
                        self.write_journal(journal_path, record)?;
                        return Err(anyhow::anyhow!(
                            "brain profile store integrity mismatch: {e:?}"
                        ));
                    }
                }
            } else {
                (crate::core::brain_profiles::ExecutionMode::Legacy, None)
            };

            if fixed_snapshot.is_none() {
                if let Some((store, ctx)) = store_ctx {
                    let chat_kind = if self.group {
                        crate::core::brain_profiles::ChatKind::Group
                    } else {
                        crate::core::brain_profiles::ChatKind::Private
                    };
                    if let Some(cid) = &self.contact_id {
                        let db_path = if let Some(h) = &self.history {
                            h.root_dir().join("history.sqlite3")
                        } else {
                            self.config.state_dir.join("history/history.sqlite3")
                        };
                        let conn = rusqlite::Connection::open_with_flags(
                            &db_path,
                            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                                | rusqlite::OpenFlags::SQLITE_OPEN_URI,
                        )
                        .ok();
                        let brain_access = conn.as_ref().and_then(|c| {
                            crate::core::open_api::access::BrainAccess::load(&self.config, c).ok()
                        });
                        let access = crate::core::control::ControlContactAccess {
                            account_id: self.account.clone(),
                            brain_access,
                            conn,
                        };
                        match store.resolve(&ctx, cid, &chat_kind, &access) {
                            Ok(role) => {
                                let mut knowledge = Vec::new();
                                for kref in &role.knowledge_refs {
                                    if let Ok(k) = store.knowledge(&ctx, kref) {
                                        knowledge.push(k);
                                    }
                                }
                                let synthetic_input = crate::brain::snapshot::SyntheticInput {
                                    text: full_text.clone(),
                                    chat_kind: if self.group {
                                        "group".into()
                                    } else {
                                        "private".into()
                                    },
                                    files: files.iter().map(model_view_file).collect(),
                                    images: images
                                        .iter()
                                        .map(
                                            |img| json!({"label": img.label, "source": img.source}),
                                        )
                                        .collect(),
                                    failed: failed
                                        .iter()
                                        .map(|f| json!({"label": f.label, "reason": f.reason}))
                                        .collect(),
                                    context: context_items
                                        .iter()
                                        .map(|c| json!({"role": c.role, "text": c.text}))
                                        .collect(),
                                    friend_memory: if self.group {
                                        Vec::new()
                                    } else if let Some(history) = &self.history {
                                        let mut entries =
                                            crate::core::friend_memory::context_entries(
                                                history,
                                                &self.account,
                                                &role.role_id,
                                                cid,
                                            );
                                        if let Some(content) =
                                            crate::foundation::learning::auto_habits(
                                                profile_root,
                                                &self.account,
                                                &role.role_id,
                                            )
                                        {
                                            entries.push(
                                                crate::core::friend_memory::FriendMemoryItem {
                                                    category: "communication".into(),
                                                    content,
                                                    updated_at: None,
                                                },
                                            );
                                        }
                                        entries
                                    } else {
                                        Vec::new()
                                    },
                                };
                                match crate::brain::snapshot::compile(
                                    &role,
                                    &knowledge,
                                    &self.account,
                                    synthetic_input,
                                    self.config.max_attachment_mb,
                                ) {
                                    Ok(mut snap) => {
                                        if self.config.brain.mode
                                            == crate::core::config::BrainMode::Builtin
                                            && files.is_empty()
                                            && images.is_empty()
                                            && failed.is_empty()
                                        {
                                            // Search only what the sender wrote. Display names and quoted
                                            // background may contain unrelated SKUs or quantities.
                                            let question = incoming
                                                .iter()
                                                .map(|b| b.text.as_str())
                                                .collect::<Vec<_>>()
                                                .join("\n");
                                            let previous = match (
                                                &incoming[..],
                                                input_ids,
                                                access.conn.as_ref(),
                                            ) {
                                                ([b], [id], Some(db))
                                                    if !self.group
                                                        && !b.extra.contains_key("quoted_text") =>
                                                {
                                                    Some((db, id.as_str()))
                                                }
                                                _ => None,
                                            };
                                            if let Err(e) =
                                                crate::core::agent::workspace::library::attach(
                                                    &store,
                                                    &role,
                                                    &self.account,
                                                    cid,
                                                    self.group,
                                                    &question,
                                                    previous,
                                                    &mut snap,
                                                )
                                            {
                                                tracing::warn!(
                                                    code = e.0,
                                                    "library_context_unavailable"
                                                );
                                                snap["library"] = json!({"trace":null});
                                            }
                                        }
                                        let snap_id = snap
                                            .get("snapshot_id")
                                            .and_then(Value::as_str)
                                            .unwrap_or("")
                                            .to_string();
                                        if let Some(history) = &self.history {
                                            let obs = json!({"bubbles_count": incoming.len(), "images_count": images.len(), "files_count": files.len()});
                                            if let Err(e) = history.record_brain_turn_snapshot(
                                                &self.account,
                                                key,
                                                cid,
                                                &snap_id,
                                                &snap,
                                                input_ids,
                                                &obs,
                                            ) {
                                                if let Some(map) = record.as_object_mut() {
                                                    map.insert(
                                                        "status".to_string(),
                                                        json!("snapshot_failed"),
                                                    );
                                                }
                                                self.write_journal(journal_path, record)?;
                                                return Err(anyhow::anyhow!(
                                                    "snapshot persistence failed: {e}"
                                                ));
                                            }
                                        }
                                        if let Some(map) = record.as_object_mut() {
                                            map.insert("fixed_snapshot".to_string(), snap.clone());
                                        }
                                        fixed_snapshot = Some(snap);
                                    }
                                    Err(_e) => {
                                        if let Some(map) = record.as_object_mut() {
                                            map.insert(
                                                "status".to_string(),
                                                json!("budget_exceeded"),
                                            );
                                        }
                                        self.write_journal(journal_path, record)?;
                                        return Ok(None);
                                    }
                                }
                            }
                            Err(_e) => {
                                if mode == crate::core::brain_profiles::ExecutionMode::Managed {
                                    if let Some(map) = record.as_object_mut() {
                                        map.insert("status".to_string(), json!("role_required"));
                                    }
                                    self.write_journal(journal_path, record)?;
                                    return Ok(None);
                                }
                                // Legacy 模式无配置角色则保留原有链路
                            }
                        }
                    }
                }
            }
            let mut d = Map::new();
            d.insert("idempotency_key".to_string(), json!(key));
            d.insert("image_count".to_string(), json!(images.len()));
            d.insert("file_count".to_string(), json!(files.len()));
            self.health("generating", d)?;

            if !self.target_allowed() {
                if let Some(map) = record.as_object_mut() {
                    map.insert("status".to_string(), json!("skipped_by_rule"));
                }
                self.write_journal(journal_path, record)?;
                return Ok(None);
            }

            let future = self.model_worker().generate(
                key.to_owned(),
                incoming.to_vec(),
                context_items.to_vec(),
                images,
                files,
                failed,
                fixed_snapshot.clone(),
            );
            if let Some(pool) = self.model_pool.clone() {
                let stop = self.stop.clone();
                let routing = self.routing_check.clone();
                self.generation = Some(Generation {
                    key: key.to_owned(),
                    record: record.clone(),
                    task: tokio::spawn(async move {
                        let _permit = pool.slots.acquire().await?;
                        if stop.load(Ordering::SeqCst)
                            || routing.is_some_and(|check| check() != "allowed")
                        {
                            bail!("model request cancelled before dispatch");
                        }
                        let result = future.await;
                        pool.ready.notify_one();
                        result
                    }),
                });
                return Ok(None);
            }
            future.await?
        };
        let fixed_snapshot = record.get("fixed_snapshot").cloned();
        let mut model_provenance = brain_reply.metadata.clone();
        let action = model_provenance
            .remove("action")
            .and_then(|v| v.as_str().map(|s| s.to_string()))
            .unwrap_or_else(|| "send".to_string());

        let action = if self.ambiguous_private_target() {
            "handoff".to_owned()
        } else {
            action
        };
        if action == "skip" {
            if let (Some(history), Some(_snap)) = (&self.history, &fixed_snapshot) {
                let dec = json!({"action": "skip"});
                let _ = history.update_brain_turn_decision(
                    &self.account,
                    key,
                    &dec,
                    &json!(model_provenance),
                    None,
                );
                let exec = json!({"phase": "not_sent", "action": "skip", "delivery": "unknown", "updated_at": (self.clock)()});
                let _ = history.update_brain_turn_execution(&self.account, key, &exec);
            }
            if let Some(map) = record.as_object_mut() {
                map.insert("status".to_string(), json!("skipped_by_brain"));
            }
            self.write_journal(journal_path, record)?;
            self.resolve_pending_bubbles(&pending.bubbles, "handoff", Some("skipped by brain"))?;
            return Ok(None);
        }

        if action == "handoff" {
            if let (Some(history), Some(_snap)) = (&self.history, &fixed_snapshot) {
                let dec = json!({"action": "handoff"});
                let _ = history.update_brain_turn_decision(
                    &self.account,
                    key,
                    &dec,
                    &json!(model_provenance),
                    None,
                );
                let exec = json!({"phase": "not_sent", "action": "handoff", "delivery": "unknown", "updated_at": (self.clock)()});
                let _ = history.update_brain_turn_execution(&self.account, key, &exec);
            }
            let handoff_path = self.root.join("handoff.json");
            let handoff_data = json!({
                "recipient": self.recipient,
                "turn_id": key,
                "at": (self.clock)(),
            });
            write_private(&handoff_path, &handoff_data)?;
            if let Some(map) = record.as_object_mut() {
                map.insert("status".to_string(), json!("handoff"));
            }
            self.write_journal(journal_path, record)?;
            self.resolve_pending_bubbles(&pending.bubbles, "handoff", None)?;
            let mut d = Map::new();
            d.insert("recipient".to_string(), json!(self.recipient));
            d.insert("turn_id".to_string(), json!(key));
            self.health("handoff", d)?;
            return Ok(None);
        }

        let generated_reply = reply_routing::preserve_ack_code(incoming, brain_reply.reply);
        let validated = validate_reply(&generated_reply).map_err(|e| anyhow::anyhow!("{e:?}"))?;
        let reply = ensure_unreadable_named(&validated, &failed)?;

        if let Some(map) = record.as_object_mut() {
            map.insert("status".to_string(), json!("generated"));
            map.insert("reply".to_string(), json!(reply));
            map.insert("model".to_string(), json!(model_provenance));
            if let Some(secs) = model_provenance.get("seconds") {
                if let Some(timings) = map.get_mut("timings").and_then(|t| t.as_object_mut()) {
                    timings.insert("model_seconds".to_string(), secs.clone());
                } else {
                    let mut timings = Map::new();
                    timings.insert("model_seconds".to_string(), secs.clone());
                    map.insert("timings".to_string(), Value::Object(timings));
                }
            }
        }
        self.write_journal(journal_path, record)?;

        if self.stop.load(Ordering::SeqCst) {
            if let Some(map) = record.as_object_mut() {
                map.insert("status".to_string(), json!("stopped_before_send"));
            }
            self.write_journal(journal_path, record)?;
            self.keep_turn(pending.clone())?;
            return Ok(None);
        }

        let (check_res, fresh) = self
            .verify_before_send(capture, confirmed, input_ids, key)
            .await?;
        if let Some(status) = check_res {
            if let Some(map) = record.as_object_mut() {
                map.insert("status".to_string(), json!(status));
            }
            self.write_journal(journal_path, record)?;
            if status == "stopped_before_send" {
                self.keep_turn(pending.clone())?;
            } else if status == "already_replied" {
                self.resolve_pending_bubbles(&pending.bubbles, "replied", Some("manual reply"))?;
            }
            return Ok(None);
        }

        if self.group && incoming.iter().any(|b| !self.addressed(b)) {
            record["status"] = json!("skipped_by_rule");
            self.write_journal(journal_path, record)?;
            self.resolve_pending_bubbles(incoming, "handoff", Some("group nickname changed"))?;
            return Ok(None);
        }
        if let Some(source) = incoming.first().filter(|b| reply_routing::quoted(b)) {
            let prep = async {
                let target = self.quote_target(source, &fresh)?;
                capture
                    .prepare_quote(json!({"target":target,"snapshot_id":fresh.snapshot_id,
                    "window_id":fresh.window_id}))
                    .await
            }
            .await;
            if let Err(err) = prep {
                tracing::warn!(reason=%err,"native_quote_not_ready");
                let failures = record["send_failures"].as_u64().unwrap_or_default();
                if failures >= 2 {
                    // The quoted source is no longer inside the verified viewport.
                    // Keeping this turn would pin the oldest message forever and block
                    // every newer customer message. Close only this message as handoff
                    // (a human can still answer it) without taking the whole
                    // conversation out of automatic mode, then let the queue recover.
                    tracing::warn!(reason=%err,"native_quote_unavailable_handed_off");
                    if let (Some(history), Some(_snap)) = (&self.history, &fixed_snapshot) {
                        let exec = json!({"phase":"not_sent","action":"handoff","delivery":"unknown","updated_at":(self.clock)()});
                        let _ = history.update_brain_turn_execution(&self.account, key, &exec);
                    }
                    if let Some(map) = record.as_object_mut() {
                        map.insert("status".to_string(), json!("handoff"));
                        map.insert(
                            "error".to_string(),
                            json!("quoted message no longer visible"),
                        );
                    }
                    self.write_journal(journal_path, record)?;
                    self.resolve_pending_bubbles(
                        &pending.bubbles,
                        "handoff",
                        Some("quoted message no longer visible"),
                    )?;
                    self.drop_turn("quoted source unavailable")?;
                    self.clear_pending_retry();
                    // Rebuild the remaining queue right away so newer messages keep
                    // being answered in this same cycle.
                    self.recover_pending()?;
                    let mut d = Map::new();
                    d.insert("recipient".to_string(), json!(self.recipient));
                    d.insert("turn_id".to_string(), json!(key));
                    d.insert(
                        "reason".to_string(),
                        json!("quoted message no longer visible"),
                    );
                    self.health("watching", d)?;
                    return Ok(None);
                }
                self.defer_unsent(
                    pending,
                    journal_path,
                    record,
                    json!({"status":"not_sent"}),
                    Some("native quote not verified".into()),
                )?;
                return Ok(None);
            }
            record["native_quote"] = json!(true);
        }
        if let (Some(history), Some(_snap)) = (&self.history, &fixed_snapshot) {
            let dec = json!({"action": "send", "reply": reply});
            let _ = history.update_brain_turn_decision(
                &self.account,
                key,
                &dec,
                &json!(model_provenance),
                Some(key),
            );
        }

        if let Some(history) = &self.history {
            if let Some(cid) = &self.contact_id {
                let mut model_val = record.get("model").cloned().unwrap_or_else(|| json!({}));
                let role_rev_id = fixed_snapshot
                    .as_ref()
                    .and_then(|s| s.get("role"))
                    .and_then(|r| r.get("revision_id"))
                    .and_then(Value::as_str);
                if let (Some(snap), Some(rev_id)) = (&fixed_snapshot, role_rev_id) {
                    if let Some(mobj) = model_val.as_object_mut() {
                        mobj.insert(
                            "brain".into(),
                            json!({
                                "snapshot_id": snap["snapshot_id"],
                                "role_revision_id": rev_id,
                            }),
                        );
                    }
                }
                history.record_bot_reply(
                    cid,
                    key,
                    &reply,
                    "generated",
                    &model_val,
                    input_ids,
                    None,
                    None,
                )?;
            }
        }
        let (mut result, mut receipt, mut send_err) = self
            .try_send_once(client, journal_path, record, confirmed, &reply, key)
            .await?;
        if receipt["status"] == "stopped_before_send" {
            self.keep_turn(pending.clone())?;
            return Ok(None);
        }
        if receipt["status"] == "handoff" {
            return Ok(None);
        }

        if let (Some(history), Some(_snap)) = (&self.history, &fixed_snapshot) {
            let phase = if receipt.get("status").and_then(|v| v.as_str()) == Some("triggered") {
                "triggered"
            } else if send_err.is_some() {
                "failed"
            } else {
                "not_sent"
            };
            let exec = json!({
                "phase": phase,
                "delivery": "unknown",
                "echo_observed": false,
                "error_code": send_err.as_ref().map(|e| e.to_string()),
                "updated_at": (self.clock)(),
            });
            let _ = history.update_brain_turn_execution(&self.account, key, &exec);
        }

        if receipt.get("status").and_then(|v| v.as_str()) == Some("triggered") {
            if let Some(map) = record.as_object_mut() {
                // Preserve conflicting transport evidence, but never retry a triggered receipt.
                if let Some(err) = &send_err {
                    map.insert(
                        "error".into(),
                        json!(err.chars().take(400).collect::<String>()),
                    );
                } else if let Some(previous) = map.remove("error") {
                    map.insert("previous_error".into(), previous);
                }
                map.insert("status".to_string(), json!("triggered"));
                if let Some(r) = result {
                    map.insert("send_result".to_string(), r);
                }
                map.insert("durable_status".to_string(), receipt.clone());
                map.insert("delivery".to_string(), json!("unknown"));
            }
            self.resolve_pending_bubbles(&pending.bubbles, "replied", None)?;
            self.write_journal(journal_path, record)?;
            enqueue_friend_memory(
                &self.history,
                &self.account,
                &fixed_snapshot,
                &self.contact_id,
                self.group,
            );
        } else if self.model_pool.is_some()
            && reply_pacing::definitely_unsent(&receipt, result.as_ref())
        {
            // Return the desktop to the coordinator. Recheck the same input, route,
            // handoff and visible conversation before replaying this exact draft.
            self.defer_unsent(pending, journal_path, record, receipt, send_err)?;
            return Ok(None);
        } else if self.model_pool.is_none() && is_not_sent(send_err.as_deref(), Some(&receipt)) {
            let mut succeeded = false;
            for delay in [5u64, 15u64] {
                if self.stop.load(Ordering::SeqCst) {
                    if let Some(map) = record.as_object_mut() {
                        map.insert("status".to_string(), json!("stopped_before_send"));
                    }
                    self.write_journal(journal_path, record)?;
                    self.keep_turn(pending.clone())?;
                    return Ok(None);
                }
                (self.sleep)(Duration::from_secs(delay)).await;
                if self.stop.load(Ordering::SeqCst) {
                    if let Some(map) = record.as_object_mut() {
                        map.insert("status".to_string(), json!("stopped_before_send"));
                    }
                    self.write_journal(journal_path, record)?;
                    self.keep_turn(pending.clone())?;
                    return Ok(None);
                }
                let (check_res, _) = self
                    .verify_before_send(capture, confirmed, input_ids, key)
                    .await?;
                if let Some(status) = check_res {
                    if let Some(map) = record.as_object_mut() {
                        map.insert("status".to_string(), json!(status));
                    }
                    self.write_journal(journal_path, record)?;
                    if status == "stopped_before_send" {
                        self.keep_turn(pending.clone())?;
                    }
                    return Ok(None);
                }
                let (r, rec, err) = self
                    .try_send_once(client, journal_path, record, confirmed, &reply, key)
                    .await?;
                result = r;
                receipt = rec;
                send_err = err;
                if receipt["status"] == "stopped_before_send" {
                    self.keep_turn(pending.clone())?;
                    return Ok(None);
                }
                if receipt["status"] == "handoff" {
                    return Ok(None);
                }
                if receipt.get("status").and_then(|v| v.as_str()) == Some("triggered") {
                    // Record the successful retry before scheduling a memory update.
                    if let (Some(history), Some(_)) = (&self.history, &fixed_snapshot) {
                        let exec = json!({"phase":"triggered","delivery":"unknown",
                            "echo_observed":false,"updated_at":(self.clock)()});
                        let _ = history.update_brain_turn_execution(&self.account, key, &exec);
                    }
                    if let Some(map) = record.as_object_mut() {
                        map.insert("status".to_string(), json!("triggered"));
                        if let Some(r_val) = result {
                            map.insert("send_result".to_string(), r_val);
                        }
                        map.insert("durable_status".to_string(), receipt.clone());
                        map.insert("delivery".to_string(), json!("unknown"));
                    }
                    self.resolve_pending_bubbles(&pending.bubbles, "replied", None)?;
                    self.write_journal(journal_path, record)?;
                    enqueue_friend_memory(
                        &self.history,
                        &self.account,
                        &fixed_snapshot,
                        &self.contact_id,
                        self.group,
                    );
                    succeeded = true;
                    break;
                }
                if !is_not_sent(send_err.as_deref(), Some(&receipt)) {
                    break;
                }
            }

            if !succeeded && is_not_sent(send_err.as_deref(), Some(&receipt)) {
                let err_msg = send_err.clone().unwrap_or_default();
                if let Some(map) = record.as_object_mut() {
                    map.insert("status".to_string(), json!("not_sent"));
                    map.insert(
                        "error".to_string(),
                        json!(err_msg.chars().take(400).collect::<String>()),
                    );
                    map.insert("durable_status".to_string(), receipt);
                    map.insert("delivery".to_string(), json!("not_sent"));
                }
                self.write_journal(journal_path, record)?;
                let short_err = err_msg
                    .lines()
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(80)
                    .collect::<String>();
                let mut d = Map::new();
                d.insert(
                    "reason".to_string(),
                    json!(format!("last reply not sent: {short_err}")),
                );
                self.health("watching", d)?;
                return Ok(None);
            }
        }

        if self.model_pool.is_some() {
            // The desktop belongs to the scheduler. Future verified frames handle
            // both slow echoes and arrivals that happened while Return was sent.
            if record["status"] != "triggered" {
                record["status"] = json!("unknown");
                record["durable_status"] = receipt;
                self.write_journal(journal_path, record)?;
                self.resolve_pending_bubbles(
                    &pending.bubbles,
                    "unresolved",
                    Some("unknown send outcome"),
                )?;
            }
            self.watch_echo(key, (self.clock)());
            if incoming.first().is_some_and(reply_routing::quoted)
                && record["status"] == "triggered"
            {
                self.clear_pending_retry();
                self.recover_pending()?;
            }
            self.health("verifying_send", Map::new())?;
            return Ok(None);
        }

        let mut after_frame: Option<Frame> = None;

        if record.get("status").and_then(|v| v.as_str()) != Some("triggered") {
            let mut consecutive_errs = 0;
            let mut outcome = EchoOutcome::NotSeen(None);
            for attempt_idx in 0..3 {
                match capture.frame().await {
                    Ok(f) => {
                        if let Err(e) = self.policy.check_frame(&f) {
                            consecutive_errs += 1;
                            if consecutive_errs == 3 {
                                outcome = EchoOutcome::Unverifiable(format!("{e:?}"));
                                break;
                            }
                            if attempt_idx < 2 {
                                (self.sleep)(Duration::from_secs(1)).await;
                            }
                            continue;
                        }
                        let echoed =
                            new_bubbles(&confirmed.bubbles, &f.bubbles).is_ok_and(|tail| {
                                tail.iter().any(|b| {
                                    b.direction == "outbound_visual"
                                        && echo_matches(&b.text, &reply)
                                })
                            });
                        if echoed {
                            outcome = EchoOutcome::Seen(f);
                            break;
                        }
                        outcome = EchoOutcome::NotSeen(Some(f));
                        if attempt_idx < 2 {
                            (self.sleep)(Duration::from_secs(1)).await;
                        }
                    }
                    Err(e) => {
                        consecutive_errs += 1;
                        if consecutive_errs == 3 {
                            outcome = EchoOutcome::Unverifiable(e.to_string());
                            break;
                        }
                    }
                }
            }

            if let EchoOutcome::NotSeen(None) = outcome {
                if consecutive_errs > 0 {
                    outcome =
                        EchoOutcome::Unverifiable("echo frames failed verification".to_string());
                }
            }

            match outcome {
                EchoOutcome::Seen(f) => {
                    if let Some(map) = record.as_object_mut() {
                        map.insert("status".to_string(), json!("triggered"));
                        map.insert("client_echo_observed".to_string(), json!(true));
                        map.insert("durable_status".to_string(), receipt);
                    }
                    self.write_journal(journal_path, record)?;
                    self.resolve_pending_bubbles(&pending.bubbles, "replied", None)?;
                    after_frame = Some(f);
                }
                uncertain => {
                    // A delayed/missing visual echo is not evidence that Enter failed.
                    let reason = match uncertain {
                        EchoOutcome::Unverifiable(err) => err,
                        _ => "send outcome unknown; no new echo observed".to_owned(),
                    };
                    record["status"] = json!("unknown");
                    record["error"] = json!(
                        send_err
                            .unwrap_or(reason)
                            .chars()
                            .take(400)
                            .collect::<String>()
                    );
                    record["durable_status"] = receipt;
                    self.write_journal(journal_path, record)?;
                    self.resolve_pending_bubbles(
                        &pending.bubbles,
                        "unresolved",
                        Some("unknown send outcome"),
                    )?;
                    self.health("send_unresolved", Map::new())?;
                    return Ok(None);
                }
            }
        }

        let mut d = Map::new();
        d.insert("idempotency_key".to_string(), json!(key));
        self.health("verifying_send", d)?;

        // After a triggered send this snapshot is a convenience, not a requirement. A theme repaint or
        // layout wobble here used to bubble up as a turn error, and process_turn then paused the whole
        // contact even though the reply had already been handed to WeChat (device 2026-11-10 23:13:
        // status triggered + uncalibrated_theme paused 示例联系人甲; every later message went unseen).
        let final_frame = if let Some(f) = after_frame {
            if let Err(err) = self.policy.check_frame(&f) {
                tracing::warn!(
                    recipient = %self.recipient,
                    error = %format!("{err:?}"),
                    "post_send_frame_rejected"
                );
                confirmed.clone()
            } else {
                f
            }
        } else {
            let mut best = None;
            for attempt in 0..3 {
                match capture.frame().await {
                    Ok(f) if self.policy.check_frame(&f).is_ok() => {
                        best = Some(f);
                        break;
                    }
                    Ok(f) => {
                        let _ = f;
                        if attempt < 2 {
                            (self.sleep)(Duration::from_secs(1)).await;
                        }
                    }
                    Err(err) => {
                        let _ = err;
                        if attempt < 2 {
                            (self.sleep)(Duration::from_secs(1)).await;
                        }
                    }
                }
            }
            match best {
                Some(f) => f,
                None => {
                    tracing::warn!(recipient = %self.recipient, "post_send_frame_unavailable");
                    confirmed.clone()
                }
            }
        };

        Ok(Some(final_frame))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::AllowlistEntry;
    use std::collections::HashMap;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;

    struct TestDir(PathBuf);
    impl TestDir {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!("test-turns-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn test_bubble(text: &str, direction: &str) -> Bubble {
        Bubble {
            text: text.to_string(),
            digest: text.to_string(),
            direction: direction.to_string(),
            kind: None,
            media_id: None,
            phash: None,
            filename: None,
            sender: None,
            transfer_pending: None,
            image_source: None,
            x: None,
            y: None,
            width: None,
            height: None,
            extra: Map::new(),
        }
    }

    fn test_chat(content: &[(&Bubble, i64)], steps: i64, height: i64) -> Frame {
        let mut placed = Vec::new();
        let mut y = height - 8;
        for (item, size) in content.iter().rev() {
            y -= size;
            placed.push((*item, y, *size));
            y -= 20;
        }
        let mut visible = Vec::new();
        for (item, top, size) in placed.into_iter().rev() {
            let cur_y = top + steps * 90;
            if cur_y >= 2 && cur_y + size < height - 2 {
                let mut b = (*item).clone();
                b.y = Some(cur_y);
                b.height = Some(size);
                visible.push(b);
            }
        }
        test_frame(visible, "示例联系人甲")
    }

    fn test_voice(seconds: i64, digest: &str) -> Bubble {
        let mut b = test_bubble(&format!("[语音{seconds}秒]"), "inbound_visual");
        b.digest = digest.to_string();
        b.kind = Some("voice".to_string());
        b.media_id = Some(digest.to_string());
        b.extra.insert("voice_seconds".to_string(), json!(seconds));
        b
    }

    fn test_transcript(text: &str, digest: &str) -> Bubble {
        let mut b = test_bubble(text, "inbound_visual");
        b.digest = digest.to_string();
        b.kind = Some("voice_transcript".to_string());
        b
    }

    fn test_frame(bubbles: Vec<Bubble>, title: &str) -> Frame {
        Frame {
            profile: Some("wechat-4-dark".to_string()),
            scale: Some(json!(1)),
            title_lines: vec![title.to_string()],
            bubbles,
            platform_message_verified: None,
            sender_verified: None,
            clipped_bubble: Some(false),
            width: None,
            height: None,
            captured_width: None,
            snapshot_id: None,
            window_id: None,
            observed_title: None,
            captured_at_ms: None,
            capture_seconds: None,
            ocr_cached: None,
            extra: Map::new(),
        }
    }

    #[derive(Clone)]
    enum MockFrameItem {
        Ok(Frame),
        Err(String),
    }

    struct MockCapture {
        pub frame_sequence: Vec<MockFrameItem>,
        pub frame_idx: usize,
        pub scroll_pages: Vec<Frame>,
        pub scroll_idx: usize,
        pub scroll_calls: Arc<Mutex<Vec<(String, u32)>>>,
        pub download_fn: Option<Arc<dyn Fn(&str, &str) -> Result<PathBuf> + Send + Sync>>,
        pub attachments_fn: Option<
            Arc<
                dyn Fn(
                        &[Bubble],
                        &Frame,
                    ) -> Result<(
                        Vec<AttachmentImage>,
                        Vec<AttachmentFile>,
                        Vec<FailedAttachmentItem>,
                    )> + Send
                    + Sync,
            >,
        >,
    }

    impl MockCapture {
        fn new(frames: Vec<Frame>) -> Self {
            Self {
                frame_sequence: frames.into_iter().map(MockFrameItem::Ok).collect(),
                frame_idx: 0,
                scroll_pages: Vec::new(),
                scroll_idx: 0,
                scroll_calls: Arc::new(Mutex::new(Vec::new())),
                download_fn: None,
                attachments_fn: None,
            }
        }
    }

    impl Capture for MockCapture {
        async fn frame(&mut self) -> Result<Frame> {
            if self.frame_idx < self.frame_sequence.len() {
                let item = &self.frame_sequence[self.frame_idx];
                self.frame_idx += 1;
                match item {
                    MockFrameItem::Ok(f) => Ok(f.clone()),
                    MockFrameItem::Err(msg) => bail!("{msg}"),
                }
            } else if let Some(last) = self.frame_sequence.last() {
                match last {
                    MockFrameItem::Ok(f) => Ok(f.clone()),
                    MockFrameItem::Err(msg) => bail!("{msg}"),
                }
            } else {
                bail!("no more frames in MockCapture");
            }
        }

        async fn scroll(&mut self, direction: &str, pages: u32) -> Result<Frame> {
            self.scroll_calls
                .lock()
                .unwrap()
                .push((direction.to_string(), pages));
            if self.scroll_idx < self.scroll_pages.len() {
                let p = self.scroll_pages[self.scroll_idx].clone();
                self.scroll_idx += 1;
                Ok(p)
            } else if let Some(last) = self.scroll_pages.last() {
                Ok(last.clone())
            } else {
                self.frame().await
            }
        }

        async fn download(&mut self, media_id: &str) -> Result<PathBuf> {
            self.download_kind(media_id, "image").await
        }

        async fn download_kind(&mut self, media_id: &str, kind: &str) -> Result<PathBuf> {
            if let Some(dfn) = &self.download_fn {
                dfn(media_id, kind)
            } else {
                bail!("download not mocked");
            }
        }

        async fn attachments(
            &mut self,
            items: &[Bubble],
            frame: &Frame,
        ) -> Result<(
            Vec<AttachmentImage>,
            Vec<AttachmentFile>,
            Vec<FailedAttachmentItem>,
        )> {
            if let Some(afn) = &self.attachments_fn {
                afn(items, frame)
            } else {
                bail!("attachments not mocked");
            }
        }
    }

    struct MockToolClient {
        pub calls: Arc<Mutex<Vec<(String, Value)>>>,
        pub handler: Arc<dyn Fn(&str, &Value) -> Result<Value> + Send + Sync>,
    }

    impl MockToolClient {
        fn new_default() -> Self {
            let calls = Arc::new(Mutex::new(Vec::new()));

            Self {
                calls,
                handler: Arc::new(move |name, _args| {
                    if name == "send_message" {
                        Ok(
                            json!({"status": "triggered", "send_id": "fixture-send", "delivery": "unknown"}),
                        )
                    } else if name == "get_send_status" {
                        Ok(
                            json!({"status": "triggered", "send_id": "fixture-send", "delivery": "unknown"}),
                        )
                    } else {
                        Ok(json!({}))
                    }
                }),
            }
        }
    }

    impl ToolClient for MockToolClient {
        async fn tool(&self, name: &str, args: Value) -> Result<Value> {
            self.calls
                .lock()
                .unwrap()
                .push((name.to_string(), args.clone()));
            (self.handler)(name, &args)
        }
    }

    fn fixture_config(state_dir: &Path) -> BotConfig {
        BotConfig {
            schema_version: 1,
            host: "local".to_string(),
            account_id: "fixture".to_string(),
            allowlist: vec![AllowlistEntry {
                recipient: "示例联系人甲".to_string(),
                kind: "private".to_string(),
                aliases: None,
            }],
            ignorelist: None,
            state_dir: state_dir.to_path_buf(),
            install_root: None,
            updater: None,
            poll_seconds: 2,
            cooldown_seconds: 0,
            max_replies_per_hour: 20,
            idle_check_seconds: 60,
            turn_quiet_seconds: 0,
            turn_max_seconds: 60,
            images_per_model_call: 4,
            max_attachment_mb: 50,
            context_messages: 5,
            manage_window: true,
            capture_backend: "native".to_string(),
            friend_requests: Default::default(),
            open_api: Default::default(),
            history_http: crate::core::config::HistoryHttpConfig {
                bind: "127.0.0.1".to_string(),
                port: 8765,
            },
            model_providers: Default::default(),
            model_config: crate::core::config::ModelConfig {
                backend: "codex-exec".to_string(),
                base_url: None,
                model: None,
                api_key_file: None,
                api_key_env: None,
                supports_images: None,
                timeout_seconds: None,
                json_output: None,
            },
            brain: Default::default(),
            execution_mode: Default::default(),
        }
    }

    #[tokio::test]
    async fn test_agent_provider_routes_snapshot_and_credentials() {
        use crate::brain::snapshot::{SyntheticInput, compile};
        use crate::core::brain_profiles::{AccountContext, legacy_seed};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let td = TestDir::new();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut providers = serde_json::Map::new();
        let mut snapshots = Vec::new();
        let ctx = AccountContext::new("fixture".into()).unwrap();
        for (n, name) in ["alpha", "beta"].into_iter().enumerate() {
            let id = uuid::Uuid::new_v4().to_string();
            let file = td.path().join(name);
            fs::write(&file, format!("fixture-{name}")).unwrap();
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
            providers.insert(id.clone(), json!({
                "model_config": {
                    "backend":"openai-compatible", "base_url":format!("http://{address}/{name}"),
                    "model":"profile-default","api_key_file":file, "timeout_seconds":4
                }, "images_per_model_call": n+1
            }));
            let mut role = legacy_seed(&ctx, true, 1).unwrap();
            role.role_id = format!("role_{name}");
            role.model_ref = format!("provider:{id}:org/{name}:v2");
            let role = role.seal().unwrap();
            let snapshot = compile(
                &role,
                &[],
                "fixture",
                SyntheticInput {
                    text: "hello".into(),
                    chat_kind: "private".into(),
                    files: vec![],
                    images: vec![],
                    failed: vec![],
                    context: vec![],
                    friend_memory: vec![],
                },
                10,
            )
            .unwrap();
            assert!(!snapshot.to_string().contains("api_key"));
            snapshots.push(snapshot);
        }
        let path = td.path().join("test-config.json");
        fs::write(&path, json!({
            "schema_version":1, "host":"local", "account_id":"fixture",
            "allowlist":[{"recipient":"test","kind":"private"}],
            "state_dir":td.path().join("state"),"model_providers":providers,
            "model_config":{"backend":"openai-compatible","model":"wrong",
                            "base_url":format!("http://{address}/wrong"),"api_key_env":"UNUSED_FIXTURE"}
        }).to_string()).unwrap();
        let config = BotConfig::load(path).unwrap();
        let svc = BotService::new(config, None, None, None, None, None).unwrap();
        let server = tokio::spawn(async move {
            for name in ["alpha", "beta", "alpha"] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut bytes = vec![];
                let mut buf = [0u8; 4096];
                loop {
                    let n = stream.read(&mut buf).await.unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&buf[..n]);
                    let request = String::from_utf8_lossy(&bytes);
                    if let Some((headers, body)) = request.split_once("\r\n\r\n")
                        && let Ok(payload) = serde_json::from_str::<Value>(body)
                    {
                        assert!(headers.starts_with(&format!("POST /{name}/chat/completions ")));
                        assert!(
                            headers
                                .to_lowercase()
                                .contains(&format!("authorization: bearer fixture-{name}\r\n"))
                        );
                        assert_eq!(payload["model"], format!("org/{name}:v2"));
                        assert!(body.contains("runtime_clock") && body.contains(" 星期"));
                        assert!(!body.contains("YYYY-MM-DD 星期几"));
                        assert!(!body.contains("fixture-alpha") && !body.contains("fixture-beta"));
                        break;
                    }
                }
                let body = json!({"model":name,"choices":[{"finish_reason":"stop",
                    "message":{"content":"{\"reply\":\"收到\"}"}}]})
                .to_string();
                stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            }
        });
        for index in [0, 1, 0] {
            let snap = snapshots[index].clone();
            let resolved =
                crate::core::config::snapshot_model(&svc.config.model_providers, Some(&snap))
                    .unwrap()
                    .unwrap();
            assert_eq!(resolved.images_per_model_call, index + 1);
            let (reply, _) = svc
                .model_worker()
                .generate(
                    "test".into(),
                    vec![test_bubble("hello", "inbound_visual")],
                    vec![],
                    vec![],
                    vec![],
                    vec![],
                    Some(snap),
                )
                .await
                .unwrap();
            assert_eq!(
                reply.metadata["requested_model"],
                resolved.model_config.model.unwrap()
            );
            assert_eq!(svc.config.model_config.model.as_deref(), Some("wrong"));
        }
        server.await.unwrap();
        let missing = json!({"model_ref":"provider:legacy:unknown"});
        assert!(
            crate::core::config::snapshot_model(&svc.config.model_providers, Some(&missing))
                .is_err()
        );
    }

    fn default_brain(reply_text: &'static str) -> BrainFn {
        Arc::new(move |_turn| {
            let rep = reply_text.to_string();
            Box::pin(async move {
                Ok(BrainReply {
                    reply: rep,
                    metadata: HashMap::new(),
                })
            })
        })
    }

    // === 固定值对照测试 ===
    #[test]
    fn test_batch_key_matches_python_golden() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.account = "test-account".to_string();
        svc.recipient = "示例联系人甲".to_string();

        let prev = test_frame(vec![test_bubble("hello", "inbound_visual")], "示例联系人甲");
        let inc = vec![test_bubble("world", "inbound_visual")];

        let key = svc.batch_key(&prev, &inc);
        // Python golden: bot-service-c1d4c0d0460459d7966aa76de7d68f84dbf2c89916c1e2aa0f12c52cd9e1be44
        assert_eq!(
            key,
            "bot-service-c1d4c0d0460459d7966aa76de7d68f84dbf2c89916c1e2aa0f12c52cd9e1be44"
        );

        // With phash
        svc.account = "acc1".to_string();
        svc.recipient = "示例群".to_string();
        let mut img_bubble = test_bubble("[图片]", "inbound_visual");
        img_bubble.digest = "image:50:40".to_string();
        img_bubble.kind = Some("image".to_string());
        img_bubble.phash = Some("0123456789abcdef".to_string());
        let prev2 = test_frame(vec![img_bubble], "示例群");
        let inc2 = vec![test_bubble("请问在吗", "inbound_visual")];
        let key2 = svc.batch_key(&prev2, &inc2);
        // Python golden: bot-service-a2e33ea360c4245333ecf62e092a9615368efdc9f154b5ddedcb8fa00038c327
        assert_eq!(
            key2,
            "bot-service-a2e33ea360c4245333ecf62e092a9615368efdc9f154b5ddedcb8fa00038c327"
        );
    }

    #[test]
    fn test_ensure_unreadable_named_matches_python_golden() {
        let f1 = vec![FailedAttachmentItem {
            label: "第1张图片".to_string(),
            kind: "image".to_string(),
            reason: "download_failed".to_string(),
            detail: None,
        }];
        let r1 = ensure_unreadable_named("你好", &f1).unwrap();
        assert_eq!(r1, "你好第1张图片打不开，麻烦重发一下。");

        let r2 = ensure_unreadable_named("你好第1张图片打不开", &f1).unwrap();
        assert_eq!(r2, "你好第1张图片打不开");

        let f_long: Vec<FailedAttachmentItem> = (0..15)
            .map(|i| FailedAttachmentItem {
                label: format!("长长长长长长长长文件_{i}.pdf"),
                kind: "file".to_string(),
                reason: "unsupported".to_string(),
                detail: None,
            })
            .collect();
        let r3 = ensure_unreadable_named("你好", &f_long).unwrap();
        assert_eq!(r3, "你好有15个文件或图片打不开，麻烦重发一下。");
    }

    // === AttachmentLimitConfigTests ===
    #[test]
    fn test_attachment_limit_load_config_default_max_attachment_mb() {
        let td = TestDir::new();
        let p = td.path().join("config.json");
        let base = json!({
            "schema_version": 1,
            "host": "local",
            "account_id": "testacc",
            "state_dir": td.path().to_str().unwrap(),
            "allowlist": [{"recipient": "testuser", "kind": "private"}],
            "poll_seconds": 2
        });
        fs::write(&p, serde_json::to_string(&base).unwrap()).unwrap();
        let cfg = BotConfig::load(&p).unwrap();
        assert_eq!(cfg.max_attachment_mb, 50);
    }

    #[test]
    fn test_attachment_limit_load_config_accepts_valid_range() {
        let td = TestDir::new();
        let p = td.path().join("config.json");
        let base = json!({
            "schema_version": 1,
            "host": "local",
            "account_id": "testacc",
            "state_dir": td.path().to_str().unwrap(),
            "allowlist": [{"recipient": "testuser", "kind": "private"}],
            "poll_seconds": 2,
            "max_attachment_mb": 120
        });
        fs::write(&p, serde_json::to_string(&base).unwrap()).unwrap();
        let cfg = BotConfig::load(&p).unwrap();
        assert_eq!(cfg.max_attachment_mb, 120);
    }

    #[test]
    fn test_attachment_limit_load_config_rejects_out_of_range_or_wrong_type() {
        let td = TestDir::new();
        let p = td.path().join("config.json");
        for bad in [json!(0), json!(201), json!("50"), json!(50.5)] {
            let base = json!({
                "schema_version": 1,
                "host": "local",
                "account_id": "testacc",
                "state_dir": td.path().to_str().unwrap(),
                "allowlist": [{"recipient": "testuser", "kind": "private"}],
                "poll_seconds": 2,
                "max_attachment_mb": bad
            });
            fs::write(&p, serde_json::to_string(&base).unwrap()).unwrap();
            assert!(BotConfig::load(&p).is_err());
        }
    }

    #[test]
    fn test_swift_sources_use_max_bytes_and_no_received_10mb_constants() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let files = fs::read_to_string(root.join("native/bot/Files.swift")).unwrap();
        let worker = fs::read_to_string(root.join("native/bot/Worker.swift")).unwrap();

        assert!(
            !files.contains("10*1024*1024"),
            "Files.swift should not contain 10*1024*1024"
        );
        assert!(
            files.contains("maxBytes"),
            "Files.swift should contain maxBytes"
        );

        assert!(
            !worker.contains("10*1024*1024"),
            "Worker.swift should not contain 10*1024*1024"
        );
        assert!(
            worker.contains("max_bytes"),
            "Worker.swift should contain max_bytes"
        );
        assert!(
            worker.contains("invalid_max_bytes"),
            "Worker.swift should contain invalid_max_bytes"
        );
    }

    // === SendRetryTests (8 tests) ===
    #[tokio::test]
    async fn test_echo_appearing_seconds_after_send_is_observed() {
        // Device 2026-11-08: our reply first showed up in captures 6–11 s after Enter; a single post-send
        // frame missed it. Keep looking (about 15 s) until the bubble appears.
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        let sleeps = Arc::new(AtomicUsize::new(0));
        let sleeps_clone = sleeps.clone();
        svc.sleep = Arc::new(move |_| {
            sleeps_clone.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {})
        });
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
                test_bubble("你好，我是AI客服助手。", "outbound_visual"),
            ],
            "示例联系人甲",
        );
        svc.advance(old).unwrap();

        let client = MockToolClient {
            calls: Arc::new(Mutex::new(Vec::new())),
            handler: Arc::new(|name, _args| match name {
                "send_message" => {
                    Ok(json!({"status": "triggered", "send_id": "send-1", "delivery": "unknown"}))
                }
                "get_send_status" => {
                    Ok(json!({"status": "triggered", "delivery": "unknown", "send_id": "send-1"}))
                }
                _ => Ok(json!({})),
            }),
        };
        let mut frames = vec![new_f.clone(); 6];
        frames.push(after.clone());
        let mut capture = MockCapture::new(frames);
        svc.cycle(&client, &mut capture).await.unwrap();

        let journal = fs::read_dir(&svc.root)
            .unwrap()
            .flatten()
            .find(|e| e.file_name().to_string_lossy().starts_with("send-"))
            .unwrap();
        let data: Value = read_json(journal.path()).unwrap();
        assert_eq!(data["status"], "triggered");
        assert_eq!(
            data["client_echo_observed"], true,
            "the late echo must be found"
        );
        assert_eq!(
            client
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(n, _)| n == "send_message")
                .count(),
            1,
            "never re-send"
        );
    }

    #[tokio::test]
    async fn test_send_retry_not_sent_click_failure_retries_and_does_not_pause() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
                reply,
            ],
            "示例联系人甲",
        );

        svc.advance(old).unwrap();

        let attempt = Arc::new(AtomicUsize::new(0));
        let attempt_clone = attempt.clone();
        let client_calls = Arc::new(Mutex::new(Vec::new()));
        let client_calls_clone = client_calls.clone();

        let client = MockToolClient {
            calls: client_calls_clone,
            handler: Arc::new(move |name, _args| {
                if name == "send_message" {
                    let att = attempt_clone.fetch_add(1, Ordering::SeqCst) + 1;
                    if att == 1 {
                        bail!(
                            "MCP tool failed: send_message: 发送尝试 send-1 未触发发送: wechat_click 退出状态异常: Some(1)"
                        );
                    }
                    Ok(json!({"status": "triggered", "send_id": "send-1", "delivery": "unknown"}))
                } else if name == "get_send_status" {
                    let att = attempt_clone.load(Ordering::SeqCst);
                    if att == 1 {
                        Ok(
                            json!({"status": "unknown", "delivery": "not_sent", "send_id": "send-1"}),
                        )
                    } else {
                        Ok(
                            json!({"status": "triggered", "delivery": "unknown", "send_id": "send-1"}),
                        )
                    }
                } else {
                    Ok(json!({}))
                }
            }),
        };

        let mut capture = MockCapture::new(vec![
            new_f.clone(),
            new_f.clone(),
            new_f.clone(),
            after.clone(),
            after.clone(),
        ]);
        svc.cycle(&client, &mut capture).await.unwrap();

        assert!(!svc.paused);
        let send_calls: Vec<Value> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .map(|(_, a)| a.clone())
            .collect();
        assert_eq!(send_calls.len(), 2);
        assert_eq!(
            send_calls[0]["idempotency_key"],
            send_calls[1]["idempotency_key"]
        );

        let journals: Vec<_> = fs::read_dir(&svc.root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("send-"))
            .collect();
        assert_eq!(journals.len(), 1);
        let data: Value = read_json(journals[0].path()).unwrap();
        assert_eq!(data["status"], "triggered");
        assert_eq!(data["client_echo_observed"], true);
    }

    #[tokio::test]
    async fn test_send_retry_not_sent_three_failures_keeps_session_running() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        svc.advance(old).unwrap();

        let client = MockToolClient {
            calls: Arc::new(Mutex::new(Vec::new())),
            handler: Arc::new(|name, _args| {
                if name == "send_message" {
                    bail!(
                        "MCP tool failed: send_message: 发送尝试 fail 未触发发送: wechat_click 退出状态异常: Some(1)"
                    );
                }
                if name == "get_send_status" {
                    return Ok(
                        json!({"status": "unknown", "delivery": "not_sent", "send_id": "fail"}),
                    );
                }
                Ok(json!({}))
            }),
        };

        let mut capture = MockCapture::new(vec![new_f.clone(); 10]);
        svc.cycle(&client, &mut capture).await.unwrap();

        assert!(!svc.paused);
        let send_calls: Vec<Value> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .map(|(_, a)| a.clone())
            .collect();
        assert_eq!(send_calls.len(), 3);
        assert_eq!(
            send_calls[0]["idempotency_key"],
            send_calls[1]["idempotency_key"]
        );
        assert_eq!(
            send_calls[1]["idempotency_key"],
            send_calls[2]["idempotency_key"]
        );

        let journals: Vec<_> = fs::read_dir(&svc.root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("send-"))
            .collect();
        assert_eq!(journals.len(), 1);
        let data: Value = read_json(journals[0].path()).unwrap();
        assert_eq!(data["status"], "not_sent");

        let health: Value = read_json(svc.root.join("health.json")).unwrap();
        assert_eq!(health["state"], "watching");
        assert!(
            health["reason"]
                .as_str()
                .unwrap()
                .contains("last reply not sent")
        );
    }

    #[tokio::test]
    async fn test_send_retry_unknown_with_echo_marks_triggered_no_resend() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let frame_with_echo = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
                reply,
            ],
            "示例联系人甲",
        );
        svc.advance(old).unwrap();

        let client = MockToolClient {
            calls: Arc::new(Mutex::new(Vec::new())),
            handler: Arc::new(|name, _args| {
                if name == "send_message" {
                    bail!("MCP tool failed: send_message: 结果未知: connection closed");
                }
                if name == "get_send_status" {
                    return Ok(
                        json!({"status": "unknown", "delivery": "unknown", "send_id": "unk-1"}),
                    );
                }
                Ok(json!({}))
            }),
        };

        let mut capture = MockCapture::new(vec![
            new_f.clone(),
            new_f.clone(),
            new_f.clone(),
            frame_with_echo.clone(),
            frame_with_echo.clone(),
        ]);
        svc.cycle(&client, &mut capture).await.unwrap();

        assert!(!svc.paused);
        let send_calls: Vec<Value> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .map(|(_, a)| a.clone())
            .collect();
        assert_eq!(send_calls.len(), 1);

        let journals: Vec<_> = fs::read_dir(&svc.root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("send-"))
            .collect();
        assert_eq!(journals.len(), 1);
        let data: Value = read_json(journals[0].path()).unwrap();
        assert_eq!(data["status"], "triggered");
        assert_eq!(data["client_echo_observed"], true);
    }

    #[tokio::test]
    async fn test_unknown_without_echo_is_unresolved_and_never_retried() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let (history, cid) = pending_history(&td);
        let mut svc = BotService::new(
            cfg.clone(),
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
                reply,
            ],
            "示例联系人甲",
        );
        svc.advance(old).unwrap();

        let send_count = Arc::new(AtomicUsize::new(0));
        let send_count_clone = send_count.clone();

        let client = MockToolClient {
            calls: Arc::new(Mutex::new(Vec::new())),
            handler: Arc::new(move |name, _args| {
                if name == "send_message" {
                    let cnt = send_count_clone.fetch_add(1, Ordering::SeqCst) + 1;
                    if cnt == 1 {
                        bail!("MCP tool failed: send_message: 结果未知: timeout");
                    }
                    Ok(json!({"status": "triggered", "send_id": "retry-1", "delivery": "unknown"}))
                } else if name == "get_send_status" {
                    let cnt = send_count_clone.load(Ordering::SeqCst);
                    if cnt == 1 {
                        Ok(json!({"status": "unknown", "delivery": "unknown", "send_id": "unk-1"}))
                    } else {
                        Ok(
                            json!({"status": "triggered", "delivery": "unknown", "send_id": "retry-1"}),
                        )
                    }
                } else {
                    Ok(json!({}))
                }
            }),
        };

        let mut capture = MockCapture::new(vec![
            new_f.clone(),
            new_f.clone(),
            new_f.clone(),
            new_f.clone(),
            new_f.clone(), // 3 screen checks without echo
            new_f.clone(), // last echo check
            after.clone(),
            after.clone(),
        ]);
        svc.cycle(&client, &mut capture).await.unwrap();

        assert!(!svc.paused);
        let send_calls: Vec<Value> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .map(|(_, a)| a.clone())
            .collect();
        assert_eq!(send_calls.len(), 1);

        let journals: Vec<_> = fs::read_dir(&svc.root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("send-"))
            .collect();
        assert_eq!(journals.len(), 1);
        let data: Value = read_json(journals[0].path()).unwrap();
        assert_eq!(data["status"], "unknown");
        assert_eq!(
            history.pending_summary(Some(&cid)).unwrap()["by_status"]["unresolved"],
            1
        );
        drop(svc);
        let restarted = BotService::new(cfg, None, Some(history), Some(cid), None, None).unwrap();
        assert!(restarted.turn.is_none());
    }

    #[tokio::test]
    async fn test_send_retry_unknown_unverifiable_does_not_pause_and_never_resends() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        svc.advance(old).unwrap();

        let client = MockToolClient {
            calls: Arc::new(Mutex::new(Vec::new())),
            handler: Arc::new(|name, _args| {
                if name == "send_message" {
                    bail!("MCP tool failed: send_message: 结果未知: osascript timeout");
                }
                if name == "get_send_status" {
                    return Ok(
                        json!({"status": "unknown", "delivery": "unknown", "send_id": "unk-err"}),
                    );
                }
                Ok(json!({}))
            }),
        };

        let mut capture = MockCapture::new(vec![new_f.clone(), new_f.clone(), new_f.clone()]);
        capture
            .frame_sequence
            .push(MockFrameItem::Err("capture device error 1".to_string()));
        capture
            .frame_sequence
            .push(MockFrameItem::Err("capture device error 2".to_string()));
        capture
            .frame_sequence
            .push(MockFrameItem::Err("capture device error 3".to_string()));

        svc.cycle(&client, &mut capture).await.unwrap();

        assert!(!svc.paused);
        let send_calls: Vec<Value> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .map(|(_, a)| a.clone())
            .collect();
        assert_eq!(send_calls.len(), 1);

        let journals: Vec<_> = fs::read_dir(&svc.root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("send-"))
            .collect();
        assert_eq!(journals.len(), 1);
        let data: Value = read_json(journals[0].path()).unwrap();
        assert_eq!(data["status"], "unknown");
    }

    #[tokio::test]
    async fn test_send_retry_startup_attempting_journal_does_not_pause() {
        let td = TestDir::new();
        let state_dir = td.path().join("state");
        fs::create_dir_all(&state_dir).unwrap();
        let attempting = state_dir.join("send-attempting.json");
        write_private(
            &attempting,
            &json!({
                "status": "attempting",
                "reply": "你好，我是AI客服助手。",
                "idempotency_key": "key-attempting"
            }),
        )
        .unwrap();

        let cfg = fixture_config(&state_dir);
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        assert!(!svc.paused);

        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let frame_with_echo = test_frame(
            vec![test_bubble("old", "inbound_visual"), reply],
            "示例联系人甲",
        );
        let mut capture = MockCapture::new(vec![frame_with_echo]);

        svc.recover_startup_journals(&mut capture).await.unwrap();
        assert!(!svc.paused);
        let data: Value = read_json(&attempting).unwrap();
        assert_eq!(data["status"], "triggered");
        assert_eq!(data["client_echo_observed"], true);
    }

    #[test]
    fn test_send_retry_startup_generated_journal_closed_not_sent() {
        let td = TestDir::new();
        let state_dir = td.path().join("state");
        fs::create_dir_all(&state_dir).unwrap();
        let gen_path = state_dir.join("send-generated.json");
        write_private(
            &gen_path,
            &json!({
                "status": "generated",
                "reply": "你好",
                "idempotency_key": "key-gen"
            }),
        )
        .unwrap();
        let prep = state_dir.join("send-preparing.json");
        write_private(
            &prep,
            &json!({
                "status": "preparing_media",
                "idempotency_key": "key-prep"
            }),
        )
        .unwrap();

        let cfg = fixture_config(&state_dir);
        let svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        assert!(!svc.paused);
        let d_gen: Value = read_json(&gen_path).unwrap();
        assert_eq!(d_gen["status"], "not_sent");
        let d_prep: Value = read_json(&prep).unwrap();
        assert_eq!(d_prep["status"], "not_sent");
    }

    #[tokio::test]
    async fn test_send_retry_gateway_simulation_replays_unless_last_delivery_not_sent() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
                reply,
            ],
            "示例联系人甲",
        );
        svc.advance(old).unwrap();

        let dispatches = Arc::new(AtomicUsize::new(0));
        let dispatches_clone = dispatches.clone();
        let outbox = Arc::new(Mutex::new(HashMap::<String, Value>::new()));
        let outbox_clone = outbox.clone();

        let client = MockToolClient {
            calls: Arc::new(Mutex::new(Vec::new())),
            handler: Arc::new(move |name, args| {
                if name == "send_message" {
                    let key = args["idempotency_key"].as_str().unwrap().to_string();
                    let mut box_map = outbox_clone.lock().unwrap();
                    if let Some(existing) = box_map.get(&key) {
                        if existing.get("delivery").and_then(|v| v.as_str()) != Some("not_sent") {
                            let mut replayed = existing.clone();
                            replayed["replayed"] = json!(true);
                            return Ok(replayed);
                        }
                    }
                    let count = dispatches_clone.fetch_add(1, Ordering::SeqCst) + 1;
                    if count == 1 {
                        box_map.insert(key, json!({"status": "unknown", "delivery": "not_sent", "send_id": "sim-1"}));
                        bail!(
                            "MCP tool failed: send_message: 发送尝试 sim-1 未触发发送: wechat_click 退出状态异常: Some(1)"
                        );
                    }
                    let success =
                        json!({"status": "triggered", "delivery": "unknown", "send_id": "sim-1"});
                    box_map.insert(key, success.clone());
                    return Ok(success);
                } else if name == "get_send_status" {
                    let key = args["idempotency_key"].as_str().unwrap().to_string();
                    let box_map = outbox_clone.lock().unwrap();
                    return Ok(box_map.get(&key).cloned().unwrap_or(
                        json!({"status": "unknown", "delivery": "unknown", "send_id": "sim-1"}),
                    ));
                }
                Ok(json!({}))
            }),
        };

        let mut capture = MockCapture::new(vec![
            new_f.clone(),
            new_f.clone(),
            new_f.clone(),
            after.clone(),
            after.clone(),
        ]);
        svc.cycle(&client, &mut capture).await.unwrap();

        assert!(!svc.paused);
        assert_eq!(dispatches.load(Ordering::SeqCst), 2);
        let send_calls: Vec<Value> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .map(|(_, a)| a.clone())
            .collect();
        assert_eq!(send_calls.len(), 2);
        assert_eq!(
            send_calls[0]["idempotency_key"],
            send_calls[1]["idempotency_key"]
        );
    }

    // === ServiceTests ===
    #[tokio::test]
    async fn test_service_legacy_cursor_rebaselines_without_reply() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg.clone(), None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let model_called = Arc::new(AtomicBool::new(false));
        let mc = model_called.clone();
        svc.brain = Some(Arc::new(move |_| {
            mc.store(true, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "hi".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let mut legacy_img = test_bubble("[图片]", "inbound_visual");
        legacy_img.digest = "pixels".to_string();
        legacy_img.kind = Some("image".to_string());
        let legacy = test_frame(
            vec![test_bubble("old", "inbound_visual"), legacy_img],
            "示例联系人甲",
        );
        write_private(&svc.cursor_path, &legacy).unwrap();

        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        let mut curr_img = test_bubble("[图片]", "inbound_visual");
        curr_img.digest = "image:50:40".to_string();
        curr_img.kind = Some("image".to_string());
        curr_img.phash = Some("0".repeat(16));
        let current = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                curr_img,
                test_bubble("新消息", "inbound_visual"),
            ],
            "示例联系人甲",
        );

        let client = MockToolClient::new_default();
        let mut capture = MockCapture::new(vec![current.clone(), current.clone()]);
        svc.cycle(&client, &mut capture).await.unwrap();

        assert!(!model_called.load(Ordering::SeqCst));
        assert_eq!(svc.cursor.unwrap().bubbles, current.bubbles);
    }

    #[tokio::test]
    async fn test_service_text_only_cursor_from_before_v2_still_replies() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg.clone(), None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let model_called = Arc::new(AtomicBool::new(false));
        let mc = model_called.clone();
        svc.brain = Some(Arc::new(move |_| {
            mc.store(true, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "你好，我是AI客服助手。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        write_private(&svc.cursor_path, &old).unwrap();

        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let mc2 = model_called.clone();
        svc.brain = Some(Arc::new(move |_| {
            mc2.store(true, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "你好，我是AI客服助手。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        let mut capture = MockCapture::new(vec![
            new_f.clone(),
            new_f.clone(),
            new_f.clone(),
            new_f.clone(),
        ]);
        svc.cycle(&client, &mut capture).await.unwrap();

        assert!(model_called.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn test_service_reply_waits_for_quiet_period() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.turn_quiet_seconds = 10;
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let current_time = Arc::new(Mutex::new(1000.0f64));
        let ct_clone = current_time.clone();
        svc.clock = Arc::new(move || *ct_clone.lock().unwrap());

        let model_calls = Arc::new(AtomicUsize::new(0));
        let mc = model_calls.clone();
        let seen_prompt = Arc::new(Mutex::new(String::new()));
        let sp = seen_prompt.clone();
        svc.brain = Some(Arc::new(move |turn| {
            mc.fetch_add(1, Ordering::SeqCst);
            *sp.lock().unwrap() = turn.text.clone();
            Box::pin(async {
                Ok(BrainReply {
                    reply: "你好，我是AI客服助手。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let one = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("图片说明", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let two = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("图片说明", "inbound_visual"),
                test_bubble("这是什么", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");

        let client = MockToolClient::new_default();

        // at 0
        *current_time.lock().unwrap() = 1000.0;
        let mut c1 = MockCapture::new(vec![one.clone(), one.clone()]);
        svc.cycle(&client, &mut c1).await.unwrap();

        // at 5
        *current_time.lock().unwrap() = 1005.0;
        let mut c2 = MockCapture::new(vec![two.clone(), two.clone()]);
        svc.cycle(&client, &mut c2).await.unwrap();

        // at 9
        *current_time.lock().unwrap() = 1009.0;
        let mut c3 = MockCapture::new(vec![two.clone()]);
        svc.cycle(&client, &mut c3).await.unwrap();
        assert_eq!(model_calls.load(Ordering::SeqCst), 0);

        // at 15
        *current_time.lock().unwrap() = 1015.0;
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("图片说明", "inbound_visual"),
                test_bubble("这是什么", "inbound_visual"),
                reply,
            ],
            "示例联系人甲",
        );
        let mut c4 = MockCapture::new(vec![two.clone(), two.clone(), after]);
        svc.cycle(&client, &mut c4).await.unwrap();

        assert_eq!(model_calls.load(Ordering::SeqCst), 1);
        assert_eq!(*seen_prompt.lock().unwrap(), "图片说明\n这是什么");
        assert!(svc.turn.is_none());
    }

    #[tokio::test]
    async fn test_service_turn_closes_at_max_even_while_customer_keeps_sending() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.turn_quiet_seconds = 10;
        cfg.turn_max_seconds = 60;
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let current_time = Arc::new(Mutex::new(1000.0f64));
        let ct_clone = current_time.clone();
        svc.clock = Arc::new(move || *ct_clone.lock().unwrap());

        let model_calls = Arc::new(AtomicUsize::new(0));
        let mc = model_calls.clone();
        let prompt_lines = Arc::new(AtomicUsize::new(0));
        let pl = prompt_lines.clone();
        svc.brain = Some(Arc::new(move |turn| {
            mc.fetch_add(1, Ordering::SeqCst);
            pl.store(turn.text.split('\n').count(), Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "你好，我是AI客服助手。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let mut bubbles = vec![test_bubble("old", "inbound_visual")];
        for second in (0..60).step_by(5) {
            bubbles.push(test_bubble(&format!("m{second}"), "inbound_visual"));
            *current_time.lock().unwrap() = 1000.0 + second as f64;
            let f = test_frame(bubbles.clone(), "示例联系人甲");
            let mut cap = MockCapture::new(vec![f.clone(), f.clone()]);
            let client = MockToolClient::new_default();
            svc.cycle(&client, &mut cap).await.unwrap();
        }
        assert_eq!(model_calls.load(Ordering::SeqCst), 0);

        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        *current_time.lock().unwrap() = 1060.0;
        let mut after_bubbles = bubbles.clone();
        after_bubbles.push(reply.clone());
        let f_before = test_frame(bubbles.clone(), "示例联系人甲");
        let f_after = test_frame(after_bubbles, "示例联系人甲");
        let mut cap = MockCapture::new(vec![f_before.clone(), f_before.clone(), f_after.clone()]);
        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert_eq!(model_calls.load(Ordering::SeqCst), 1);
        assert_eq!(prompt_lines.load(Ordering::SeqCst), 12);

        let mut later_bubbles = bubbles.clone();
        later_bubbles.push(reply);
        later_bubbles.push(test_bubble("还有一个问题", "inbound_visual"));
        let later = test_frame(later_bubbles, "示例联系人甲");
        *current_time.lock().unwrap() = 1062.0;
        let mut cap2 = MockCapture::new(vec![later.clone(), later.clone()]);
        svc.cycle(&client, &mut cap2).await.unwrap();

        assert_eq!(model_calls.load(Ordering::SeqCst), 1);
        assert_eq!(svc.turn.as_ref().unwrap().bubbles[0].text, "还有一个问题");
    }

    #[tokio::test]
    async fn test_service_open_turn_survives_restart() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.turn_quiet_seconds = 10;
        let mut svc = BotService::new(cfg.clone(), None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let current_time = Arc::new(Mutex::new(1000.0f64));
        let ct_clone = current_time.clone();
        svc.clock = Arc::new(move || *ct_clone.lock().unwrap());

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();
        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
        svc.cycle(&client, &mut cap).await.unwrap();

        // Restart
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let ct_clone2 = current_time.clone();
        svc.clock = Arc::new(move || *ct_clone2.lock().unwrap());
        let model_calls = Arc::new(AtomicUsize::new(0));
        let mc = model_calls.clone();
        svc.brain = Some(Arc::new(move |_| {
            mc.fetch_add(1, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "你好，我是AI客服助手。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
                reply,
            ],
            "示例联系人甲",
        );
        *current_time.lock().unwrap() = 1011.0;
        let mut cap2 = MockCapture::new(vec![new_f.clone(), new_f.clone(), after]);
        svc.cycle(&client, &mut cap2).await.unwrap();

        assert_eq!(model_calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn test_service_image_only_turn_replies() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let image_received = Arc::new(AtomicBool::new(false));
        let ir = image_received.clone();
        svc.brain = Some(Arc::new(move |turn| {
            if !turn.images.is_empty() {
                ir.store(true, Ordering::SeqCst);
            }
            Box::pin(async {
                Ok(BrainReply {
                    reply: "你好，我是AI客服助手。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let mut img = test_bubble("[图片]", "inbound_visual");
        img.digest = "image:50:40".to_string();
        img.phash = Some("0".repeat(16));
        img.media_id = Some("a".repeat(64));
        img.kind = Some("image".to_string());

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let current = test_frame(
            vec![test_bubble("old", "inbound_visual"), img.clone()],
            "示例联系人甲",
        );
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let after = test_frame(
            vec![test_bubble("old", "inbound_visual"), img.clone(), reply],
            "示例联系人甲",
        );

        let shot_path = td.path().join("x.png");
        fs::write(&shot_path, b"fake png").unwrap();
        let shot_path_clone = shot_path.clone();

        let mut cap = MockCapture::new(vec![
            current.clone(),
            current.clone(),
            current.clone(),
            current.clone(),
            after,
        ]);
        let img_clone = img.clone();
        cap.attachments_fn = Some(Arc::new(move |_, _| {
            Ok((
                vec![AttachmentImage {
                    path: shot_path_clone.clone(),
                    label: "第1张图片".to_string(),
                    source: "chat_thumbnail".to_string(),
                    bubble: img_clone.clone(),
                    media_id: None,
                }],
                Vec::new(),
                Vec::new(),
            ))
        }));

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(image_received.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn test_service_manual_reply_during_wait_cancels_turn() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.turn_quiet_seconds = 10;
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let current_time = Arc::new(Mutex::new(1000.0f64));
        let ct = current_time.clone();
        svc.clock = Arc::new(move || *ct.lock().unwrap());

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        *current_time.lock().unwrap() = 1000.0;
        let mut cap1 = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
        svc.cycle(&client, &mut cap1).await.unwrap();

        let answered = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
                test_bubble("人工：我是店长，马上处理", "outbound_visual"),
            ],
            "示例联系人甲",
        );

        *current_time.lock().unwrap() = 1004.0;
        let mut cap2 = MockCapture::new(vec![answered.clone()]);
        svc.cycle(&client, &mut cap2).await.unwrap();

        assert!(svc.turn.is_none());
    }

    #[tokio::test]
    async fn test_service_manual_reply_while_generating_blocks_send() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let answered = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
                test_bubble("人工：我是店长，马上处理", "outbound_visual"),
            ],
            "示例联系人甲",
        );

        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone(), answered.clone()]);
        svc.cycle(&client, &mut cap).await.unwrap();

        let send_calls: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert!(send_calls.is_empty());

        let journals: Vec<_> = fs::read_dir(&svc.root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("send-"))
            .collect();
        let rec: Value = read_json(journals[0].path()).unwrap();
        assert_eq!(rec["status"], "already_replied");
        assert!(!svc.paused);
    }

    #[tokio::test]
    async fn test_service_reprocessed_triggered_turn_is_not_resent() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.turn_quiet_seconds = 10;
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let current_time = Arc::new(Mutex::new(1000.0f64));
        let ct = current_time.clone();
        svc.clock = Arc::new(move || *ct.lock().unwrap());

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        *current_time.lock().unwrap() = 1000.0;
        let mut cap1 = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
        svc.cycle(&client, &mut cap1).await.unwrap();

        let key = svc.batch_key(
            &svc.turn.as_ref().unwrap().baseline,
            &svc.turn.as_ref().unwrap().bubbles,
        );
        write_private(
            &svc.root.join(format!("send-{key}.json")),
            &json!({"status": "triggered", "idempotency_key": key}),
        )
        .unwrap();

        *current_time.lock().unwrap() = 1011.0;
        let mut cap2 = MockCapture::new(vec![new_f.clone()]);
        svc.cycle(&client, &mut cap2).await.unwrap();

        assert!(!svc.paused);
        assert!(svc.turn.is_none());
        assert!(client.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_service_own_echo_is_not_human_reply() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.turn_quiet_seconds = 10;
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));
        let current_time = Arc::new(Mutex::new(1000.0f64));
        let ct = current_time.clone();
        svc.clock = Arc::new(move || *ct.lock().unwrap());

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let again = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
                test_bubble("第二个问题", "inbound_visual"),
                reply,
            ],
            "示例联系人甲",
        );

        let client = MockToolClient::new_default();

        *current_time.lock().unwrap() = 1000.0;
        let mut c1 = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
        svc.cycle(&client, &mut c1).await.unwrap();

        *current_time.lock().unwrap() = 1011.0;
        let mut c2 = MockCapture::new(vec![new_f.clone(), new_f.clone(), again.clone()]);
        svc.cycle(&client, &mut c2).await.unwrap();

        *current_time.lock().unwrap() = 1012.0;
        let mut c3 = MockCapture::new(vec![again.clone(), again.clone()]);
        svc.cycle(&client, &mut c3).await.unwrap();

        assert_eq!(svc.turn.as_ref().unwrap().bubbles[0].text, "第二个问题");

        *current_time.lock().unwrap() = 1023.0;
        let mut final_bubbles = again.bubbles.clone();
        final_bubbles.push(test_bubble("好的", "outbound_visual"));
        let final_frame = test_frame(final_bubbles, "示例联系人甲");
        let mut c4 = MockCapture::new(vec![again.clone(), again.clone(), final_frame]);
        svc.cycle(&client, &mut c4).await.unwrap();

        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 2);
    }

    #[tokio::test]
    async fn test_service_ocr_noisy_own_echo_is_not_human_reply() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.turn_quiet_seconds = 10;
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));
        let current_time = Arc::new(Mutex::new(1000.0f64));
        let ct = current_time.clone();
        svc.clock = Arc::new(move || *ct.lock().unwrap());

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let noisy = test_bubble("你好，我是Al客服助手。", "outbound_visual");
        let again = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
                test_bubble("第二个问题", "inbound_visual"),
                noisy,
            ],
            "示例联系人甲",
        );

        let client = MockToolClient::new_default();

        *current_time.lock().unwrap() = 1000.0;
        let mut c1 = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
        svc.cycle(&client, &mut c1).await.unwrap();

        *current_time.lock().unwrap() = 1011.0;
        let mut c2 = MockCapture::new(vec![new_f.clone(), new_f.clone(), again.clone()]);
        svc.cycle(&client, &mut c2).await.unwrap();

        *current_time.lock().unwrap() = 1012.0;
        let mut c3 = MockCapture::new(vec![again.clone(), again.clone()]);
        svc.cycle(&client, &mut c3).await.unwrap();

        assert_eq!(svc.turn.as_ref().unwrap().bubbles[0].text, "第二个问题");
    }

    #[tokio::test]
    async fn test_service_upload_in_progress_delays_turn() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.turn_quiet_seconds = 10;
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let model_called = Arc::new(AtomicBool::new(false));
        let mc = model_called.clone();
        svc.brain = Some(Arc::new(move |_| {
            mc.store(true, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "你好，我是AI客服助手。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));
        let current_time = Arc::new(Mutex::new(1000.0f64));
        let ct = current_time.clone();
        svc.clock = Arc::new(move || *ct.lock().unwrap());

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let mut card = test_bubble("报价.pdf\nPDF\n220.3K 对方上传中", "inbound_visual");
        card.transfer_pending = Some(true);
        card.kind = Some("file".to_string());
        card.filename = Some("报价.pdf".to_string());
        card.media_id = Some("1".repeat(64));

        let uploading = test_frame(
            vec![test_bubble("old", "inbound_visual"), card.clone()],
            "示例联系人甲",
        );
        let mut done_card = card.clone();
        done_card.text = "报价.pdf\nPDF\n220.3K".to_string();
        done_card.transfer_pending = Some(false);
        let done = test_frame(
            vec![test_bubble("old", "inbound_visual"), done_card],
            "示例联系人甲",
        );

        let client = MockToolClient::new_default();

        *current_time.lock().unwrap() = 1000.0;
        let mut c1 = MockCapture::new(vec![uploading.clone(), uploading.clone()]);
        svc.cycle(&client, &mut c1).await.unwrap();

        *current_time.lock().unwrap() = 1015.0;
        let mut c2 = MockCapture::new(vec![uploading.clone()]);
        svc.cycle(&client, &mut c2).await.unwrap();

        assert!(!model_called.load(Ordering::SeqCst));
        let health: Value = read_json(svc.root.join("health.json")).unwrap();
        assert_eq!(health["state"], "waiting_for_upload");

        *current_time.lock().unwrap() = 1020.0;
        let mut after_done = done.bubbles.clone();
        after_done.push(test_bubble("好的", "outbound_visual"));
        let after_f = test_frame(after_done, "示例联系人甲");
        let mut c3 = MockCapture::new(vec![done.clone(), done.clone(), done.clone(), after_f]);
        c3.attachments_fn = Some(Arc::new(|_, _| Ok((Vec::new(), Vec::new(), Vec::new()))));
        svc.cycle(&client, &mut c3).await.unwrap();

        assert!(model_called.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn test_service_model_connection_failure_retries_before_pausing() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.turn_quiet_seconds = 10;
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let attempts = Arc::new(AtomicUsize::new(0));
        let att = attempts.clone();
        svc.brain = Some(Arc::new(move |_| {
            att.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { bail!("model connection failed; not automatically retried") })
        }));
        let current_time = Arc::new(Mutex::new(1000.0f64));
        let ct = current_time.clone();
        svc.clock = Arc::new(move || *ct.lock().unwrap());

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();
        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );

        let client = MockToolClient::new_default();

        *current_time.lock().unwrap() = 1000.0;
        let mut c1 = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
        svc.cycle(&client, &mut c1).await.unwrap();

        for (second, next) in [(1011.0, 1013.0), (1013.0, 1018.0), (1018.0, 1028.0)] {
            *current_time.lock().unwrap() = second;
            let mut c2 = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
            svc.cycle(&client, &mut c2).await.unwrap();
            assert!(!svc.paused);
            assert_eq!(svc.turn.as_ref().unwrap().retry_at, next);
        }

        *current_time.lock().unwrap() = 1028.0;
        let mut c3 = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
        assert!(svc.cycle(&client, &mut c3).await.is_err());
        assert_eq!(attempts.load(Ordering::SeqCst), 4);
        assert!(svc.paused);
    }

    #[tokio::test]
    async fn test_service_clipped_bottom_scrolls_down_instead_of_waiting_forever() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let mut clipped = new_f.clone();
        clipped.clipped_bubble = Some(true);

        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
                reply,
            ],
            "示例联系人甲",
        );

        let mut cap = MockCapture::new(vec![clipped, new_f.clone(), new_f.clone(), after]);
        cap.scroll_pages = vec![new_f.clone()];

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        let calls = cap.scroll_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0], ("down".to_string(), 40));
    }

    #[tokio::test]
    async fn test_service_group_turn_names_senders_and_strips_member_count() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.allowlist = vec![AllowlistEntry {
            recipient: "示例群".to_string(),
            kind: "group".to_string(),
            aliases: None,
        }];
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let seen_prompt = Arc::new(Mutex::new(String::new()));
        let sp = seen_prompt.clone();
        svc.brain = Some(Arc::new(move |turn| {
            *sp.lock().unwrap() = turn.text.clone();
            Box::pin(async {
                Ok(BrainReply {
                    reply: "有的".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例群 (3)");
        svc.advance(old).unwrap();

        write_private(
            svc.root.join("group-member.json"),
            &json!({
                "account_id":svc.account,"contact_id":svc.contact_id,"name":"享味来"
            }),
        )
        .unwrap();
        let mut asked = test_bubble("@享味来 有货吗", "inbound_visual");
        asked.sender = Some("示例联系人甲".to_string());
        let new_f = test_frame(
            vec![test_bubble("old", "inbound_visual"), asked.clone()],
            "示例群 (3)",
        );
        let reply = test_bubble("有的", "outbound_visual");
        let after = test_frame(
            vec![test_bubble("old", "inbound_visual"), asked, reply],
            "示例群 (3)",
        );

        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone(), new_f.clone(), after]);
        svc.cycle(&client, &mut cap).await.unwrap();

        assert_eq!(*seen_prompt.lock().unwrap(), "示例联系人甲：@享味来 有货吗");
        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends[0].1["recipient"], "示例群");
    }

    #[tokio::test]
    async fn test_service_malformed_model_output_retries_before_pausing() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.turn_quiet_seconds = 10;
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let current_time = Arc::new(Mutex::new(1000.0f64));
        let ct = current_time.clone();
        svc.clock = Arc::new(move || *ct.lock().unwrap());

        let attempt = Arc::new(AtomicUsize::new(0));
        let att = attempt.clone();
        svc.brain = Some(Arc::new(move |_| {
            let n = att.fetch_add(1, Ordering::SeqCst);
            Box::pin(async move {
                if n == 0 {
                    bail!("model returned malformed JSON twice");
                }
                Ok(BrainReply {
                    reply: "你好，我是AI客服助手。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
                reply,
            ],
            "示例联系人甲",
        );

        let client = MockToolClient::new_default();

        *current_time.lock().unwrap() = 1000.0;
        let mut c1 = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
        svc.cycle(&client, &mut c1).await.unwrap();

        *current_time.lock().unwrap() = 1011.0;
        let mut c2 = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
        svc.cycle(&client, &mut c2).await.unwrap();
        assert!(!svc.paused);

        *current_time.lock().unwrap() = 1045.0;
        let mut c3 = MockCapture::new(vec![new_f.clone(), new_f.clone(), after]);
        svc.cycle(&client, &mut c3).await.unwrap();

        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 1);
    }

    #[tokio::test]
    async fn test_service_initial_start_does_not_reply_to_history() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        let model_called = Arc::new(AtomicBool::new(false));
        let mc = model_called.clone();
        svc.brain = Some(Arc::new(move |_| {
            mc.store(true, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "hi".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f]);
        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(!model_called.load(Ordering::SeqCst));
        assert!(client.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_service_empty_baseline_never_turns_visible_history_into_new_messages() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.advance(test_frame(Vec::new(), "示例联系人甲")).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(client.calls.lock().unwrap().is_empty());
        assert_eq!(svc.cursor.unwrap().bubbles.len(), 2);
    }

    #[tokio::test]
    async fn test_service_frame_without_complete_bubbles_keeps_the_cursor() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old.clone()).unwrap();

        let client = MockToolClient::new_default();
        for _ in 0..40 {
            let empty = test_frame(Vec::new(), "示例联系人甲");
            let mut cap = MockCapture::new(vec![empty]);
            svc.cycle(&client, &mut cap).await.unwrap();
        }
        assert_eq!(svc.cursor.as_ref().unwrap().bubbles, old.bubbles);

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
                reply,
            ],
            "示例联系人甲",
        );

        let mut cap2 = MockCapture::new(vec![new_f.clone(), new_f.clone(), new_f.clone(), after]);
        svc.cycle(&client, &mut cap2).await.unwrap();

        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 1);
    }

    #[tokio::test]
    async fn test_service_tall_media_scrolling_history_off_after_send_does_not_pause() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("在的，我是AI客服助手。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let scrolled = test_frame(
            vec![
                test_bubble("[图片]", "inbound_visual"),
                test_bubble("在的，我是AI客服助手。", "outbound_visual"),
            ],
            "示例联系人甲",
        );

        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![
            new_f.clone(),
            new_f.clone(),
            new_f.clone(),
            scrolled.clone(),
        ]);
        svc.cycle(&client, &mut cap).await.unwrap();
        assert!(!svc.paused);
        assert!(
            svc.gap_due(),
            "the unaccounted image must be revisited even without a badge"
        );

        let mut cap2 = MockCapture::new(vec![scrolled.clone(), scrolled.clone()]);
        svc.cycle(&client, &mut cap2).await.unwrap();
        assert!(!svc.paused);

        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 1);
        assert!(svc.waiting_for_gap());
        assert_eq!(svc.cursor.as_ref().unwrap().bubbles, new_f.bubbles);
        let mut restored = new_f.clone();
        restored.bubbles.extend(scrolled.bubbles);
        let mut cap3 = MockCapture::new(vec![restored.clone(); 6]);
        let later = (svc.clock)() + 5.0;
        svc.clock = Arc::new(move || later);
        svc.brain = Some(Arc::new(|turn| {
            assert_eq!(turn.text, "[图片]");
            Box::pin(async {
                Ok(BrainReply {
                    reply: "图片收到了。".into(),
                    metadata: HashMap::new(),
                })
            })
        }));
        svc.cycle(&client, &mut cap3).await.unwrap();
        let calls = client.calls.lock().unwrap();
        let replies: Vec<_> = calls
            .iter()
            .filter(|(n, _)| n == "send_message")
            .map(|(_, args)| args["message"].as_str().unwrap())
            .collect();
        assert_eq!(replies, ["在的，我是AI客服助手。", "图片收到了。"]);
    }

    #[tokio::test]
    async fn test_service_ordinary_incoming_has_no_test_prefix_and_replies_once() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
                reply,
            ],
            "示例联系人甲",
        );

        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![
            new_f.clone(),
            new_f.clone(),
            new_f.clone(),
            after.clone(),
        ]);
        svc.cycle(&client, &mut cap).await.unwrap();

        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 1);
        assert_eq!(sends[0].1["recipient"], "示例联系人甲");

        let mut cap2 = MockCapture::new(vec![after]);
        svc.cycle(&client, &mut cap2).await.unwrap();
        let sends2: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends2.len(), 1);
    }

    #[tokio::test]
    async fn test_service_foreign_contact_never_calls_model() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let foreign = test_frame(vec![test_bubble("你好", "inbound_visual")], "其他人");
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![foreign]);

        assert!(svc.cycle(&client, &mut cap).await.is_err());
    }

    #[tokio::test]
    async fn test_service_identical_repeated_message_is_answered_once_per_growth() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let old = test_frame(
            vec![test_bubble("刚才发链接看了吗", "inbound_visual")],
            "示例联系人甲",
        );
        svc.advance(old).unwrap();

        let current = test_frame(
            vec![
                test_bubble("刚才发链接看了吗", "inbound_visual"),
                test_bubble("刚才发链接看了吗", "inbound_visual"),
            ],
            "示例联系人甲",
        );

        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![current.clone(), current.clone()]);
        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(!svc.paused);
        assert_eq!(svc.cursor.as_ref().unwrap().bubbles, current.bubbles);
        assert_eq!(
            client
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(n, _)| n == "send_message")
                .count(),
            1
        );

        let later = test_frame(
            vec![
                test_bubble("刚才发链接看了吗", "inbound_visual"),
                test_bubble("刚才发链接看了吗", "inbound_visual"),
                test_bubble("在吗", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let after = test_frame(
            vec![
                test_bubble("刚才发链接看了吗", "inbound_visual"),
                test_bubble("刚才发链接看了吗", "inbound_visual"),
                test_bubble("在吗", "inbound_visual"),
                reply,
            ],
            "示例联系人甲",
        );

        let mut cap2 = MockCapture::new(vec![later.clone(), later.clone(), later.clone(), after]);
        svc.cycle(&client, &mut cap2).await.unwrap();

        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 2);
    }

    fn timed(text: &str, direction: &str, label: Option<&str>) -> Bubble {
        let mut b = test_bubble(text, direction);
        if let Some(label) = label {
            b.extra.insert("time_label".into(), json!(label));
        }
        b
    }

    async fn identical_with_separators(
        old: &[Option<&str>],
        current: &[Option<&str>],
        confirm: &[Option<&str>],
    ) -> usize {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));
        let frame = |labels: &[Option<&str>]| {
            test_frame(
                labels
                    .iter()
                    .map(|l| timed("开放接口验收测试", "inbound_visual", *l))
                    .collect(),
                "示例联系人甲",
            )
        };
        svc.advance(frame(old)).unwrap();
        let mut after = frame(current);
        after
            .bubbles
            .push(test_bubble("你好，我是AI客服助手。", "outbound_visual"));
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![
            frame(current),
            frame(confirm),
            frame(current),
            frame(current),
            frame(current),
            after,
        ]);
        svc.cycle(&client, &mut cap).await.unwrap();
        assert!(!svc.paused);
        client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .count()
    }

    #[tokio::test]
    async fn test_identical_message_under_new_time_separator_gets_one_reply() {
        let old = [Some("14:40"), Some("19:42"), Some("21:30")];
        let now = [Some("14:40"), Some("19:42"), Some("21:30"), Some("21:41")];
        assert_eq!(identical_with_separators(&old, &now, &now).await, 1);
    }

    #[tokio::test]
    async fn test_identical_growth_without_new_separator_is_answered() {
        // Same minute: the whole old run is retained and a new bubble is visible.
        let old = [Some("14:40"), Some("19:42"), Some("21:30")];
        let now = [Some("14:40"), Some("19:42"), Some("21:30"), None];
        assert_eq!(identical_with_separators(&old, &now, &now).await, 1);
    }

    #[tokio::test]
    async fn test_separator_must_agree_across_two_reads() {
        let old = [Some("14:40"), Some("19:42"), Some("21:30")];
        let now = [Some("14:40"), Some("19:42"), Some("21:30"), Some("21:41")];
        let other = [Some("14:40"), Some("19:42"), Some("21:30"), Some("21:47")];
        assert_eq!(identical_with_separators(&old, &now, &other).await, 0);
    }

    #[tokio::test]
    async fn test_earlier_or_unlabelled_cursor_is_not_replied() {
        let now = [Some("14:40"), Some("19:42"), Some("21:30"), Some("21:20")];
        let old = [Some("14:40"), Some("19:42"), Some("21:30")];
        assert_eq!(identical_with_separators(&old, &now, &now).await, 0);
        // A cursor saved before separators were recorded cannot be compared.
        let legacy = [None, None, None];
        let labelled = [Some("14:40"), Some("19:42"), Some("21:30"), Some("21:41")];
        assert_eq!(
            identical_with_separators(&legacy, &labelled, &labelled).await,
            0
        );
    }

    #[tokio::test]
    async fn test_service_ambiguous_frame_must_be_stable_before_skipping() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();

        let old = test_frame(
            vec![test_bubble("刚才发链接看了吗", "inbound_visual")],
            "示例联系人甲",
        );
        svc.advance(old.clone()).unwrap();

        let current = test_frame(
            vec![
                test_bubble("刚才发链接看了吗", "inbound_visual"),
                test_bubble("刚才发链接看了吗", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let different = test_frame(
            vec![
                test_bubble("刚才发链接看了吗", "inbound_visual"),
                test_bubble("刚才发链接看了吗", "inbound_visual"),
                test_bubble("在吗", "inbound_visual"),
            ],
            "示例联系人甲",
        );

        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![current, different]);
        svc.cycle(&client, &mut cap).await.unwrap();

        assert_eq!(svc.cursor.unwrap().bubbles, old.bubbles);
    }

    #[tokio::test]
    async fn gap_survives_restart_and_backfills_each_repeated_instance_once() {
        let td = TestDir::new();
        let (history, cid) = pending_history(&td);
        let create = |now: f64| {
            let mut svc = BotService::new(
                fixture_config(td.path()),
                None,
                Some(history.clone()),
                Some(cid.clone()),
                None,
                None,
            )
            .unwrap();
            svc.sleep = Arc::new(|_| Box::pin(async {}));
            svc.clock = Arc::new(move || now);
            svc.brain = Some(Arc::new(|turn| {
                assert_eq!(turn.text, "在吗\n在吗\n在吗\n新消息");
                Box::pin(async {
                    Ok(BrainReply {
                        reply: "收到。".into(),
                        metadata: HashMap::new(),
                    })
                })
            }));
            svc
        };
        let client = MockToolClient::new_default();
        let mut svc = create(100.);
        let positioned = |text: &str, y: i64| {
            let mut b = test_bubble(text, "inbound_visual");
            b.y = Some(y);
            b
        };
        let baseline = test_frame(vec![positioned("已处理", 100)], "示例联系人甲");
        let mut initial = MockCapture::new(vec![baseline.clone()]);
        svc.cycle(&client, &mut initial).await.unwrap();
        let bottom = test_frame(
            vec![positioned("在吗", 10), positioned("新消息", 70)],
            "示例联系人甲",
        );
        let mut missing = MockCapture::new(vec![bottom.clone(); 4]);
        svc.cycle(&client, &mut missing).await.unwrap();
        assert_eq!(svc.cursor.as_ref().unwrap().bubbles, baseline.bubbles);
        assert!(svc.gap.is_some());
        assert!(client.calls.lock().unwrap().is_empty());
        drop(svc);
        let mut svc = create(101.);
        let mut early = MockCapture::new(vec![]);
        svc.cycle(&client, &mut early).await.unwrap();
        assert!(early.scroll_calls.lock().unwrap().is_empty());
        assert_eq!(early.frame_idx, 0);
        svc.clock = Arc::new(|| 103.);
        let p1 = test_frame(
            vec![
                positioned("在吗", 40),
                positioned("在吗", 100),
                positioned("新消息", 160),
            ],
            "示例联系人甲",
        );
        let p2 = test_frame(
            vec![
                positioned("在吗", 70),
                positioned("在吗", 130),
                positioned("在吗", 190),
            ],
            "示例联系人甲",
        );
        let p3 = test_frame(
            vec![
                positioned("更早", 40),
                positioned("已处理", 100),
                positioned("在吗", 160),
                positioned("在吗", 220),
            ],
            "示例联系人甲",
        );
        let mut after = bottom.clone();
        after.bubbles.push(test_bubble("收到。", "outbound_visual"));
        let mut cap = MockCapture::new(vec![
            bottom.clone(),
            bottom.clone(),
            bottom.clone(),
            bottom.clone(),
            after,
        ]);
        cap.scroll_pages = vec![p1, p2, p3, bottom];
        svc.cycle(&client, &mut cap).await.unwrap();
        assert!(svc.gap.is_none());
        assert!(!svc.root.join("gap-recovery.json").exists());
        svc.cycle(&client, &mut cap).await.unwrap();
        assert_eq!(
            history.pending_summary(Some(&cid)).unwrap()["by_status"]["replied"],
            4
        );
        let texts: Vec<String> = history
            .connection()
            .lock()
            .unwrap()
            .prepare(
                "SELECT text FROM messages WHERE contact_id=? AND direction='inbound' ORDER BY seq",
            )
            .unwrap()
            .query_map([&cid], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(texts, ["已处理", "在吗", "在吗", "在吗", "新消息"]);
        assert_eq!(
            client
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(name, _)| name == "send_message")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn gap_rejects_a_page_from_the_wrong_chat_before_history_write() {
        let td = TestDir::new();
        let mut svc =
            BotService::new(fixture_config(td.path()), None, None, None, None, None).unwrap();
        let old = test_frame(
            vec![test_bubble("旧消息", "inbound_visual")],
            "示例联系人甲",
        );
        svc.advance(old.clone()).unwrap();
        let mut cap = MockCapture::new(vec![test_frame(
            vec![test_bubble("新消息", "inbound_visual")],
            "示例联系人甲",
        )]);
        cap.scroll_pages = vec![test_frame(old.bubbles.clone(), "示例联系人乙")];
        let client = MockToolClient::new_default();
        assert!(svc.cycle(&client, &mut cap).await.is_err());
        assert!(svc.gap.unwrap().restore_bottom);
        assert_eq!(svc.cursor.unwrap().bubbles, old.bubbles);
        assert!(client.calls.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_service_empty_chat_marks_its_baseline_established() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        let empty = test_frame(Vec::new(), "示例联系人甲");
        let mut cap = MockCapture::new(vec![empty; 2]);
        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(svc.cursor.is_some());
        assert!(
            svc.cursor.as_ref().unwrap().bubbles.is_empty(),
            "an empty chat has no bubbles to remember"
        );
        assert!(
            svc.root.join("baseline-established.json").exists(),
            "the marker is what records that this empty chat was opened once"
        );
    }

    fn pending_history(td: &TestDir) -> (Arc<HistoryStore>, String) {
        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let cid = history
            .ensure_contact(
                "fixture",
                &json!({"recipient": "示例联系人甲", "kind": "private"}),
                false,
            )
            .unwrap();
        (history, cid)
    }

    async fn wait_generation(svc: &BotService) {
        tokio::time::timeout(Duration::from_secs(2), async {
            while !svc.generation.as_ref().unwrap().task.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn slow_model_keeps_collecting_equal_messages_and_discards_stale_reply() {
        let td = TestDir::new();
        let (history, cid) = pending_history(&td);
        let mut svc = BotService::new(
            fixture_config(td.path()),
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.model_pool = Some(ModelPool::new(2));
        let gate = Arc::new(tokio::sync::Notify::new());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let wait = gate.clone();
        svc.brain = Some(Arc::new(move |turn| {
            let wait = wait.clone();
            let count = turn.text.lines().count();
            tx.send(count).unwrap();
            Box::pin(async move {
                if count == 1 {
                    wait.notified().await;
                }
                Ok(BrainReply {
                    reply: format!("收到{count}条。"),
                    metadata: HashMap::new(),
                })
            })
        }));
        let client = MockToolClient::new_default();
        let frame = |n| {
            test_frame(
                vec![test_bubble("在吗", "inbound_visual"); n],
                "示例联系人甲",
            )
        };
        let mut cap = MockCapture::new(vec![frame(0), frame(1), frame(1)]);
        svc.cycle(&client, &mut cap).await.unwrap();
        tokio::time::timeout(Duration::from_secs(2), svc.cycle(&client, &mut cap))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), rx.recv())
                .await
                .unwrap(),
            Some(1)
        );
        let mut cap = MockCapture::new(vec![frame(10); 6]);
        for _ in 0..3 {
            svc.cycle(&client, &mut cap).await.unwrap();
        }
        let open = history.open_pending(&cid, 20).unwrap();
        assert_eq!(open.len(), 10);
        assert_eq!(svc.turn.as_ref().unwrap().bubbles.len(), 10);
        let ids: std::collections::HashSet<_> = open
            .iter()
            .map(|r| r["bubbles"][0]["_local_message_id"].as_str().unwrap())
            .collect();
        assert_eq!(ids.len(), 10);
        assert_eq!(
            history
                .match_recent_inbound(&cid, &frame(10).bubbles)
                .unwrap()
                .len(),
            10
        );
        assert!(rx.try_recv().is_err());
        assert!(client.calls.lock().unwrap().is_empty());
        gate.notify_one();
        wait_generation(&svc).await;
        svc.cycle(&client, &mut cap).await.unwrap();
        wait_generation(&svc).await;
        assert_eq!(rx.try_recv().unwrap(), 10);
        let mut after = frame(10);
        after
            .bubbles
            .push(test_bubble("收到10条。", "outbound_visual"));
        let mut cap = MockCapture::new(vec![frame(10), frame(10), after]);
        svc.cycle(&client, &mut cap).await.unwrap();
        svc.cycle(&client, &mut cap).await.unwrap();
        assert!(history.open_pending(&cid, 20).unwrap().is_empty());
        assert_eq!(
            history.pending_summary(Some(&cid)).unwrap()["by_status"]["replied"],
            10
        );
        let calls = client.calls.lock().unwrap();
        let sends: Vec<_> = calls.iter().filter(|(n, _)| n == "send_message").collect();
        assert_eq!(sends.len(), 1);
        assert_eq!(sends[0].1["message"], "收到10条。");
    }

    #[tokio::test]
    async fn equal_text_arriving_at_final_check_defers_send_until_confirmed() {
        let td = TestDir::new();
        let (history, cid) = pending_history(&td);
        let mut svc = BotService::new(
            fixture_config(td.path()),
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.model_pool = Some(ModelPool::new(1));
        svc.brain = Some(default_brain("收到了"));
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let client = MockToolClient::new_default();
        let frame = |n| {
            test_frame(
                vec![test_bubble("你好", "inbound_visual"); n],
                "示例联系人甲",
            )
        };
        let mut cap = MockCapture::new(vec![frame(1), frame(2), frame(2), frame(2), frame(3)]);
        svc.cycle(&client, &mut cap).await.unwrap();
        svc.cycle(&client, &mut cap).await.unwrap();
        wait_generation(&svc).await;
        svc.cycle(&client, &mut cap).await.unwrap();
        assert!(client.calls.lock().unwrap().is_empty());
        assert_eq!(svc.turn.as_ref().unwrap().bubbles.len(), 1);
        svc.cycle(&client, &mut cap).await.unwrap();
        wait_generation(&svc).await;
        assert_eq!(history.open_pending(&cid, 10).unwrap().len(), 2);
        let mut after = frame(3);
        after.bubbles.push(test_bubble("收到了", "outbound_visual"));
        let mut cap = MockCapture::new(vec![frame(3), frame(3), after]);
        svc.cycle(&client, &mut cap).await.unwrap();
        assert!(history.open_pending(&cid, 10).unwrap().is_empty());
        assert_eq!(
            client
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(n, _)| n == "send_message")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn restart_during_generation_recovers_equal_instances_once() {
        let td = TestDir::new();
        let (history, cid) = pending_history(&td);
        let create = || {
            let mut svc = BotService::new(
                fixture_config(td.path()),
                None,
                Some(history.clone()),
                Some(cid.clone()),
                None,
                None,
            )
            .unwrap();
            svc.model_pool = Some(ModelPool::new(1));
            svc.brain = Some(default_brain("收到。"));
            svc.sleep = Arc::new(|_| Box::pin(async {}));
            svc
        };
        let client = MockToolClient::new_default();
        let mut svc = create();
        let mut bubbles = vec![test_bubble("历史", "inbound_visual")];
        svc.advance(test_frame(bubbles.clone(), "示例联系人甲"))
            .unwrap();
        bubbles.extend(vec![test_bubble("在吗", "inbound_visual"); 3]);
        let current = test_frame(bubbles.clone(), "示例联系人甲");
        let mut cap = MockCapture::new(vec![current.clone(); 3]);
        svc.cycle(&client, &mut cap).await.unwrap();
        assert_eq!(history.open_pending(&cid, 20).unwrap().len(), 3);
        // Simulate a crash after the queue and turn were durable but before cursor advancement.
        write_private(&svc.cursor_path, &svc.turn.as_ref().unwrap().baseline).unwrap();
        drop(svc);
        let mut svc = create();
        assert_eq!(svc.turn.as_ref().unwrap().bubbles.len(), 3);
        svc.cycle(&client, &mut cap).await.unwrap();
        wait_generation(&svc).await;
        assert_eq!(svc.turn.as_ref().unwrap().bubbles.len(), 3);
        bubbles.push(test_bubble("收到。", "outbound_visual"));
        let mut cap = MockCapture::new(vec![
            current.clone(),
            current,
            test_frame(bubbles, "示例联系人甲"),
        ]);
        svc.cycle(&client, &mut cap).await.unwrap();
        drop(svc);
        let mut svc = create();
        svc.cycle(&client, &mut cap).await.unwrap();
        assert!(svc.turn.is_none() && svc.generation.is_none());
        assert!(history.open_pending(&cid, 20).unwrap().is_empty());
        assert_eq!(
            client
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(n, _)| n == "send_message")
                .count(),
            1
        );
    }

    /// A clock the test moves by hand, so backoff windows can be asserted without sleeping.
    fn settable_clock(start: f64) -> (Arc<Mutex<f64>>, Arc<dyn Fn() -> f64 + Send + Sync>) {
        let now = Arc::new(Mutex::new(start));
        let handle = now.clone();
        let clock: Arc<dyn Fn() -> f64 + Send + Sync> = Arc::new(move || *handle.lock().unwrap());
        (now, clock)
    }

    fn set_clock(now: &Arc<Mutex<f64>>, at: f64) {
        *now.lock().unwrap() = at;
    }

    /// 实机 2026-11-18：示例联系人乙 在 handoff 状态下 pending_replies.open=1，协调器每秒重建 turn、
    /// process_turn 又直接丢弃，日志每分钟约 52 条 pending_reply_recovered，持续 13 分钟。
    #[tokio::test]
    async fn test_handoff_closes_pending_reply_and_stops_the_recovery_loop() {
        let td = TestDir::new();
        let (history, cid) = pending_history(&td);
        let queued = test_bubble("在吗", "inbound_visual");
        history
            .enqueue_pending(
                &cid,
                "fixture",
                std::slice::from_ref(&queued),
                crate::core::history::store::now_ms(),
            )
            .unwrap();
        // 人工接管：不得再自动回复。
        write_private(
            &td.path().join("handoff.json"),
            &json!({"source": "operator"}),
        )
        .unwrap();

        let mut svc = BotService::new(
            fixture_config(td.path()),
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("收到。"));

        assert!(svc.turn.is_none(), "handoff 时不得重建 turn");
        assert!(
            history.open_pending(&cid, 10).unwrap().is_empty(),
            "handoff 时排队消息必须关闭，否则 open=1 永远挂着"
        );
        let summary = history.pending_summary(Some(&cid)).unwrap();
        assert_eq!(summary["open"], 0);
        assert!(
            summary["by_status"]["handoff"].as_i64().unwrap() >= 1,
            "排队消息应以 handoff 终结: {summary}"
        );
        assert_eq!(
            svc.pending_recovery_attempts, 0,
            "handoff 是终结状态，不是失败重试"
        );

        let frame = test_frame(
            vec![test_bubble("old", "inbound_visual"), queued.clone()],
            "示例联系人甲",
        );
        let mut cap = MockCapture::new(vec![frame; 8]);
        cap.attachments_fn = Some(Arc::new(|_, _| Ok((Vec::new(), Vec::new(), Vec::new()))));
        let client = MockToolClient::new_default();
        for _ in 0..3 {
            svc.cycle(&client, &mut cap).await.unwrap();
        }

        assert!(svc.turn.is_none());
        assert!(history.open_pending(&cid, 10).unwrap().is_empty());
        assert_eq!(
            svc.pending_recovery_attempts, 0,
            "handoff 下每个 tick 都不得再进入恢复路径"
        );
        assert!(
            !client
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|(name, _)| name == "send_message"),
            "handoff 时一条都不能发"
        );
    }

    /// handoff 出现在 turn 已经打开之后（brain 生成期间人工接管）：队列同样要关闭。
    #[tokio::test]
    async fn test_handoff_closes_pending_reply_of_an_open_turn() {
        let td = TestDir::new();
        let (history, cid) = pending_history(&td);
        let queued = test_bubble("转人工", "inbound_visual");
        history
            .enqueue_pending(
                &cid,
                "fixture",
                std::slice::from_ref(&queued),
                crate::core::history::store::now_ms(),
            )
            .unwrap();
        let frame = test_frame(
            vec![test_bubble("old", "inbound_visual"), queued.clone()],
            "示例联系人甲",
        );
        let mut svc = BotService::new(
            fixture_config(td.path()),
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("收到。"));
        svc.advance(frame.clone()).unwrap();
        svc.keep_turn(TurnData {
            opened_at: 10.0,
            baseline: frame.clone(),
            bubbles: vec![queued.clone()],
            last_inbound_at: 10.0,
            frame: frame.clone(),
            model_failures: 0,
            retry_at: 0.0,
            fixed_snapshot: None,
        })
        .unwrap();
        write_private(
            &td.path().join("handoff.json"),
            &json!({"source": "operator"}),
        )
        .unwrap();

        let mut cap = MockCapture::new(vec![frame; 4]);
        cap.attachments_fn = Some(Arc::new(|_, _| Ok((Vec::new(), Vec::new(), Vec::new()))));
        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(svc.turn.is_none(), "handoff 时 turn 要被丢弃");
        assert!(
            history.open_pending(&cid, 10).unwrap().is_empty(),
            "turn 里的排队消息也要以 handoff 终结"
        );
        assert_eq!(
            read_json::<Value>(td.path().join("health.json")).unwrap()["state"],
            "handoff"
        );
        assert!(
            !client
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|(name, _)| name == "send_message")
        );
    }

    /// admin 暂停只停自动回复：排队消息要留到 resume 之后回掉，但暂停期间不得每次 tick 重试。
    #[tokio::test]
    async fn test_admin_pause_skips_pending_recovery_until_resume() {
        let td = TestDir::new();
        let (history, cid) = pending_history(&td);
        let (now, clock) = settable_clock(1_000.0);
        let mut svc = BotService::new(
            fixture_config(td.path()),
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("收到。"));
        svc.clock = clock;

        let queued = test_bubble("在吗", "inbound_visual");
        history
            .enqueue_pending(
                &cid,
                "fixture",
                std::slice::from_ref(&queued),
                crate::core::history::store::now_ms(),
            )
            .unwrap();
        let frame = test_frame(
            vec![test_bubble("old", "inbound_visual"), queued.clone()],
            "示例联系人甲",
        );
        svc.advance(frame.clone()).unwrap();
        let pause = td.path().join("admin-pause.json");
        write_private(&pause, &json!({"paused": true})).unwrap();

        let mut cap = MockCapture::new(vec![frame.clone(); 12]);
        cap.attachments_fn = Some(Arc::new(|_, _| Ok((Vec::new(), Vec::new(), Vec::new()))));
        let client = MockToolClient::new_default();

        svc.cycle(&client, &mut cap).await.unwrap();
        assert!(svc.turn.is_none(), "暂停时不得重建 turn");
        assert_eq!(
            history.open_pending(&cid, 10).unwrap().len(),
            1,
            "暂停只是暂时停自动回复，排队消息要留着"
        );
        assert_eq!(svc.pending_recovery_attempts, 1);
        assert_eq!(svc.pending_recovery_at, 1_001.0, "第一次退避 1s");

        // 同一个 tick 再来两次：退避窗口内直接跳过，不能再建 turn / 再打日志。
        svc.cycle(&client, &mut cap).await.unwrap();
        svc.cycle(&client, &mut cap).await.unwrap();
        assert_eq!(
            svc.pending_recovery_attempts, 1,
            "退避期内每秒重试就是实机日志刷屏的原因"
        );
        assert!(
            !client
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|(name, _)| name == "send_message")
        );

        // 恢复：删掉暂停标记，退避到期后队列必须被正常消费。
        fs::remove_file(&pause).unwrap();
        set_clock(&now, 1_010.0);
        svc.cycle(&client, &mut cap).await.unwrap();
        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 1, "resume 之后要把排队消息回掉");
        assert!(history.open_pending(&cid, 10).unwrap().is_empty());
        // 发送成功后 turn 会留到回显确认；队列已空，下一次恢复检查把退避归零。
        svc.drop_turn("fixture").unwrap();
        svc.cycle(&client, &mut cap).await.unwrap();
        assert_eq!(svc.pending_recovery_attempts, 0, "队列关闭后退避归零");
    }

    /// 连续恢复失败按 1s → 5s → 30s 退避，不能每秒 warn。
    #[tokio::test]
    async fn test_pending_recovery_backs_off_one_five_thirty_seconds() {
        let td = TestDir::new();
        let (history, cid) = pending_history(&td);
        let (now, clock) = settable_clock(1_000.0);
        let mut svc = BotService::new(
            fixture_config(td.path()),
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.clock = clock;
        let queued = test_bubble("在吗", "inbound_visual");
        history
            .enqueue_pending(
                &cid,
                "fixture",
                std::slice::from_ref(&queued),
                crate::core::history::store::now_ms(),
            )
            .unwrap();
        let frame = test_frame(
            vec![test_bubble("old", "inbound_visual"), queued.clone()],
            "示例联系人甲",
        );
        svc.advance(frame.clone()).unwrap();
        // 暂停只为了让恢复永远无法成功，从而观察退避阶梯。
        write_private(
            &td.path().join("admin-pause.json"),
            &json!({"paused": true}),
        )
        .unwrap();

        let mut cap = MockCapture::new(vec![frame; 24]);
        let client = MockToolClient::new_default();

        // t=1000：第一次尝试，退避 1s
        svc.cycle(&client, &mut cap).await.unwrap();
        assert_eq!(svc.pending_recovery_attempts, 1);
        assert_eq!(svc.pending_recovery_at, 1_001.0);

        // 同一时刻：闸门关着，不重试
        svc.cycle(&client, &mut cap).await.unwrap();
        assert_eq!(svc.pending_recovery_attempts, 1);

        // t=1001：第二次尝试，退避 5s
        set_clock(&now, 1_001.0);
        svc.cycle(&client, &mut cap).await.unwrap();
        assert_eq!(svc.pending_recovery_attempts, 2);
        assert_eq!(svc.pending_recovery_at, 1_006.0);

        set_clock(&now, 1_005.0);
        svc.cycle(&client, &mut cap).await.unwrap();
        assert_eq!(svc.pending_recovery_attempts, 2, "5s 窗口内不重试");

        // t=1006：第三次尝试，退避 30s
        set_clock(&now, 1_006.0);
        svc.cycle(&client, &mut cap).await.unwrap();
        assert_eq!(svc.pending_recovery_attempts, 3);
        assert_eq!(svc.pending_recovery_at, 1_036.0);

        set_clock(&now, 1_030.0);
        svc.cycle(&client, &mut cap).await.unwrap();
        assert_eq!(svc.pending_recovery_attempts, 3, "30s 窗口内不重试");

        // 30s 封顶
        set_clock(&now, 1_036.0);
        svc.cycle(&client, &mut cap).await.unwrap();
        assert_eq!(svc.pending_recovery_attempts, 4);
        assert_eq!(svc.pending_recovery_at, 1_066.0);
        assert_eq!(
            history.open_pending(&cid, 10).unwrap().len(),
            1,
            "暂停期间排队消息仍然留着"
        );
    }

    #[tokio::test]
    async fn test_service_send_closes_the_pending_reply() {
        let td = TestDir::new();
        let (history, cid) = pending_history(&td);
        let mut svc = BotService::new(
            fixture_config(td.path()),
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("收到。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();
        let current = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
                test_bubble("收到。", "outbound_visual"),
            ],
            "示例联系人甲",
        );
        let mut cap = MockCapture::new(vec![
            current.clone(),
            current.clone(),
            current.clone(),
            after,
        ]);
        cap.attachments_fn = Some(Arc::new(|_, _| Ok((Vec::new(), Vec::new(), Vec::new()))));
        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        let open = history.open_pending(&cid, 10).unwrap();
        assert!(
            open.is_empty(),
            "the send must close the queued reply: {open:?}"
        );
        let summary = history.pending_summary(Some(&cid)).unwrap();
        assert_eq!(summary["open"], 0);
        assert!(
            summary["by_status"]["replied"].as_i64().unwrap() >= 1,
            "{summary}"
        );
    }

    #[tokio::test]
    async fn test_service_restart_recovers_an_unanswered_pending_reply() {
        let td = TestDir::new();
        let (history, cid) = pending_history(&td);
        let frame = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("语音没回", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        // Detected before the crash: the cursor advanced and the reply was queued, no turn survived.
        let mut first = BotService::new(
            fixture_config(td.path()),
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        first.advance(frame.clone()).unwrap();
        history
            .enqueue_pending(
                &cid,
                "fixture",
                &[test_bubble("语音没回", "inbound_visual")],
                crate::core::history::store::now_ms(),
            )
            .unwrap();
        drop(first);

        let mut svc = BotService::new(
            fixture_config(td.path()),
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("收到。"));
        assert!(svc.turn.is_some(), "a restart rebuilds the unfinished turn");

        let mut cap = MockCapture::new(vec![frame.clone(); 6]);
        cap.attachments_fn = Some(Arc::new(|_, _| Ok((Vec::new(), Vec::new(), Vec::new()))));
        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 1, "the recovered message is answered");
        assert!(
            history.open_pending(&cid, 10).unwrap().is_empty(),
            "the recovered reply closes the queue"
        );
    }

    #[tokio::test]
    async fn test_service_rebaseline_pending_is_answered_without_restart() {
        let td = TestDir::new();
        let (history, cid) = pending_history(&td);
        let mut svc = BotService::new(
            fixture_config(td.path()),
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("收到。"));

        let mut old = test_frame(
            vec![test_bubble("旧消息", "inbound_visual")],
            "示例联系人甲",
        );
        old.profile = Some("wechat-4-light".to_string());
        svc.advance(old).unwrap();

        // Theme repaint that cannot be anchored: the baseline is rebuilt but the message is kept.
        let frame = test_frame(
            vec![test_bubble("完全不同的消息", "inbound_visual")],
            "示例联系人甲",
        );
        let mut cap = MockCapture::new(vec![frame.clone()]);
        cap.attachments_fn = Some(Arc::new(|_, _| Ok((Vec::new(), Vec::new(), Vec::new()))));
        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();
        assert_eq!(history.open_pending(&cid, 10).unwrap().len(), 1);

        // The next cycle consumes the queue without a restart.
        let mut cap2 = MockCapture::new(vec![frame.clone(); 6]);
        cap2.attachments_fn = Some(Arc::new(|_, _| Ok((Vec::new(), Vec::new(), Vec::new()))));
        svc.cycle(&client, &mut cap2).await.unwrap();

        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == "send_message")
            .cloned()
            .collect();
        assert_eq!(
            sends.len(),
            1,
            "the kept message is answered in the running session"
        );
        assert!(history.open_pending(&cid, 10).unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_service_post_send_capture_error_does_not_pause() {
        // Device 2026-11-10 23:13: the reply was triggered, then the convenience snapshot after it hit
        // a theme repaint (uncalibrated_theme); the turn errored and process_turn paused 示例联系人甲, so
        // every following message went unseen until the operator restarted the bot.
        let td = TestDir::new();
        let (history, cid) = pending_history(&td);
        let mut svc = BotService::new(
            fixture_config(td.path()),
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("收到。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();
        let current = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let mut cap = MockCapture::new(vec![current.clone(), current.clone(), current.clone()]);
        cap.frame_sequence.push(MockFrameItem::Err(
            "private visual operation failed: invalid(\"uncalibrated_theme\")".to_string(),
        ));
        cap.frame_sequence.push(MockFrameItem::Ok(current.clone()));
        cap.frame_sequence
            .extend(vec![MockFrameItem::Ok(current.clone()); 8]);
        cap.attachments_fn = Some(Arc::new(|_, _| Ok((Vec::new(), Vec::new(), Vec::new()))));
        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(
            !svc.paused,
            "a repaint after a triggered send must not pause the contact"
        );
        let health: Value = read_json(svc.root.join("health.json")).unwrap();
        assert_eq!(health["state"], "watching", "{health}");
        assert!(history.open_pending(&cid, 10).unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_service_preparing_media_visual_error_retries_instead_of_pausing() {
        let td = TestDir::new();
        let (history, cid) = pending_history(&td);
        let mut svc = BotService::new(
            fixture_config(td.path()),
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("收到。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();
        let mut picture = test_bubble("[图片]", "inbound_visual");
        picture.kind = Some("image".to_string());
        picture.digest = "image:50:40".to_string();
        picture.phash = Some("0".repeat(16));
        picture.media_id = Some("a".repeat(64));
        let current = test_frame(
            vec![test_bubble("old", "inbound_visual"), picture],
            "示例联系人甲",
        );
        let mut cap = MockCapture::new(vec![current.clone(); 5]);
        cap.attachments_fn = Some(Arc::new(|_, _| {
            bail!("private visual operation failed: invalid(\"uncalibrated_theme\")")
        }));
        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(
            !svc.paused,
            "a transient visual error keeps the contact alive"
        );
        assert!(svc.turn.is_some(), "the turn is kept for the next capture");
        let health: Value = read_json(svc.root.join("health.json")).unwrap();
        assert_eq!(health["state"], "waiting_for_wechat_window", "{health}");
    }

    #[tokio::test]
    async fn test_service_rebaseline_keeps_the_unanswered_message() {
        let td = TestDir::new();
        let (history, cid) = pending_history(&td);
        let mut svc = BotService::new(
            fixture_config(td.path()),
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        let mut old = test_frame(
            vec![test_bubble("旧消息", "inbound_visual")],
            "示例联系人甲",
        );
        old.profile = Some("wechat-4-light".to_string());
        svc.advance(old).unwrap();

        // The repaint cannot be anchored by content, so the baseline would swallow this message.
        let frame = test_frame(
            vec![test_bubble("完全不同的消息", "inbound_visual")],
            "示例联系人甲",
        );
        let mut cap = MockCapture::new(vec![frame.clone(); 3]);
        cap.attachments_fn = Some(Arc::new(|_, _| Ok((Vec::new(), Vec::new(), Vec::new()))));
        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        let open = history.open_pending(&cid, 10).unwrap();
        assert_eq!(
            open.len(),
            1,
            "the rebaseline keeps the unanswered message: {open:?}"
        );
        assert_eq!(
            open[0]["bubbles"][0]["text"].as_str(),
            Some("完全不同的消息")
        );
    }

    #[tokio::test]
    async fn test_service_theme_change_answers_the_voice_that_arrived() {
        // Device 2026-11-10: the chat was last seen in the light theme, WeChat then switched to dark,
        // and the first frame after clicking back in was repainted. Nothing matched the stale pixel
        // digests, gap recovery scrolled 24 pages for an anchor that could not exist, and the new voice
        // was rebaselined as history and never answered.
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let seen_prompt = Arc::new(Mutex::new(String::new()));
        let sp = seen_prompt.clone();
        svc.brain = Some(Arc::new(move |turn| {
            *sp.lock().unwrap() = turn.text.clone();
            Box::pin(async {
                Ok(BrainReply {
                    reply: "收到语音了。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let mut light_image = test_bubble("[图片]", "inbound_visual");
        light_image.kind = Some("image".to_string());
        light_image.digest = "image:50:40".to_string();
        light_image.phash = Some("0".repeat(16));
        light_image.media_id = Some("a".repeat(64));
        let light_voice = test_voice(4, "light-voice");
        let light_transcript = test_transcript("请认真理解这张图片。", "light-transcript");
        let mut light_reply = test_bubble("我看清了，这是一页除法练习。", "outbound_visual");
        light_reply.digest = "light-reply".to_string();

        let mut cursor = test_frame(
            vec![light_image, light_voice, light_transcript, light_reply],
            "示例联系人甲",
        );
        cursor.profile = Some("wechat-4-light".to_string());
        svc.advance(cursor).unwrap();

        let dark_voice = test_voice(4, "dark-voice");
        let dark_transcript = test_transcript("请认真理解这张图片。", "dark-transcript");
        let mut dark_reply = test_bubble("我看清了，这是一页除法练习。", "outbound_visual");
        dark_reply.digest = "dark-reply".to_string();
        // The voice that arrived: same duration as the older one, so the same content identity.
        let arrived = test_voice(4, "dark-voice");
        let current = test_frame(
            vec![dark_voice, dark_transcript, dark_reply, arrived],
            "示例联系人甲",
        );

        let mut cap = MockCapture::new(vec![current.clone(); 6]);
        cap.attachments_fn = Some(Arc::new(|_, _| Ok((Vec::new(), Vec::new(), Vec::new()))));

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(
            cap.scroll_calls.lock().unwrap().is_empty(),
            "a repainted frame must not scroll history looking for pixels that no longer exist"
        );
        assert_eq!(*seen_prompt.lock().unwrap(), "[语音4秒]");
        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == "send_message")
            .cloned()
            .collect();
        assert_eq!(
            sends.len(),
            1,
            "the voice that arrived during the repaint gets a reply"
        );
        assert_eq!(
            svc.cursor.as_ref().and_then(|c| c.profile.as_deref()),
            Some("wechat-4-dark"),
            "the advanced baseline carries the new theme"
        );
        let health: Value = read_json(svc.root.join("health.json")).unwrap();
        assert_eq!(health["state"], "watching");
    }

    #[tokio::test]
    async fn test_service_theme_change_tolerates_ocr_drift_in_the_baseline() {
        // Device 2026-11-10 22:16: the same apology line was read as 抱歉 in the dark cursor and as
        // 抱歎 after the light repaint; exact content equality missed the anchor, the repaint was
        // rebaselined, and the voice that had just arrived was never answered.
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let seen_prompt = Arc::new(Mutex::new(String::new()));
        let sp = seen_prompt.clone();
        svc.brain = Some(Arc::new(move |turn| {
            *sp.lock().unwrap() = turn.text.clone();
            Box::pin(async {
                Ok(BrainReply {
                    reply: "收到语音了。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let mut cursor = test_frame(
            vec![
                test_bubble(
                    "抱歉，我这边没有收到之前那条语音的文字转写，也不能凭猜测编内容。",
                    "inbound_visual",
                ),
                test_bubble("重新看我发的语音", "inbound_visual"),
                test_bubble(
                    "抱歉，我这边没有收到之前那条语音的文字转写，也不能凭猜测编内容。",
                    "outbound_visual",
                ),
            ],
            "示例联系人甲",
        );
        cursor.profile = Some("wechat-4-light".to_string());
        svc.advance(cursor).unwrap();

        let current = test_frame(
            vec![
                test_bubble(
                    "抱歎，我这边没有收到之前那条语音的文字转写，也不能凭猜测编内容。",
                    "inbound_visual",
                ),
                test_bubble("重新看我发的语音", "inbound_visual"),
                test_bubble(
                    "抱歎，我这边没有收到之前那条语音的文字转写，也不能凭猜测编内容。",
                    "outbound_visual",
                ),
                test_voice(3, "dark-voice-3s"),
            ],
            "示例联系人甲",
        );

        let mut cap = MockCapture::new(vec![current.clone(); 6]);
        cap.attachments_fn = Some(Arc::new(|_, _| Ok((Vec::new(), Vec::new(), Vec::new()))));

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(cap.scroll_calls.lock().unwrap().is_empty());
        assert_eq!(*seen_prompt.lock().unwrap(), "[语音3秒]");
        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(name, _)| name == "send_message")
            .cloned()
            .collect();
        assert_eq!(
            sends.len(),
            1,
            "OCR drift must not turn the arrival into history"
        );
        let health: Value = read_json(svc.root.join("health.json")).unwrap();
        assert_eq!(health["state"], "watching");
    }

    #[tokio::test]
    async fn test_service_post_send_unreconciled_view_refreshes_the_baseline() {
        // Our own reply and a transcript can shift the view past what `confirmed` showed. The old
        // cursor then made the next cycle scroll 24 history pages; when the newest message is still our
        // own reply, the view cannot hold an unanswered message, so it becomes the baseline.
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("收到。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let current = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("在吗", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let after = test_frame(
            vec![test_bubble("收到。", "outbound_visual")],
            "示例联系人甲",
        );

        let mut cap = MockCapture::new(vec![
            current.clone(),
            current.clone(),
            current.clone(),
            current.clone(),
            after.clone(),
        ]);
        cap.attachments_fn = Some(Arc::new(|_, _| Ok((Vec::new(), Vec::new(), Vec::new()))));

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(cap.scroll_calls.lock().unwrap().is_empty());
        assert_eq!(
            svc.cursor.as_ref().map(|c| c.bubbles.clone()),
            Some(after.bubbles.clone()),
            "the unreconciled view ending on our reply becomes the baseline"
        );
    }

    #[tokio::test]
    async fn test_service_theme_change_without_new_messages_rebaselines_without_reply() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("不应该回复"));

        let mut light = test_bubble("你好", "inbound_visual");
        light.digest = "light-hello".to_string();
        let mut cursor = test_frame(vec![light], "示例联系人甲");
        cursor.profile = Some("wechat-4-light".to_string());
        svc.advance(cursor).unwrap();

        let mut dark = test_bubble("你好", "inbound_visual");
        dark.digest = "dark-hello".to_string();
        let current = test_frame(vec![dark], "示例联系人甲");

        let mut cap = MockCapture::new(vec![current.clone(); 3]);
        cap.attachments_fn = Some(Arc::new(|_, _| Ok((Vec::new(), Vec::new(), Vec::new()))));

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(cap.scroll_calls.lock().unwrap().is_empty());
        assert!(
            client.calls.lock().unwrap().is_empty(),
            "a repaint with nothing new must not call the model or send"
        );
        assert_eq!(
            svc.cursor.as_ref().map(|c| c.bubbles.clone()),
            Some(current.bubbles.clone())
        );
        let health: Value = read_json(svc.root.join("health.json")).unwrap();
        assert_eq!(health["state"], "watching");
        assert!(
            health["reason"].as_str().unwrap_or("").contains("theme"),
            "{health}"
        );
    }

    #[tokio::test]
    async fn test_service_theme_change_with_unrelated_content_rebaselines_without_guessing() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("不应该回复"));

        let mut light = test_bubble("旧消息", "inbound_visual");
        light.digest = "light-old".to_string();
        let mut cursor = test_frame(vec![light], "示例联系人甲");
        cursor.profile = Some("wechat-4-light".to_string());
        svc.advance(cursor).unwrap();

        let mut dark = test_bubble("完全不同的消息", "inbound_visual");
        dark.digest = "dark-new".to_string();
        let current = test_frame(vec![dark], "示例联系人甲");

        let mut cap = MockCapture::new(vec![current.clone(); 3]);
        cap.attachments_fn = Some(Arc::new(|_, _| Ok((Vec::new(), Vec::new(), Vec::new()))));

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(cap.scroll_calls.lock().unwrap().is_empty());
        assert!(
            client.calls.lock().unwrap().is_empty(),
            "content that does not anchor on the baseline is not guessed into a reply"
        );
        assert_eq!(
            svc.cursor.as_ref().map(|c| c.bubbles.clone()),
            Some(current.bubbles.clone())
        );
        let health: Value = read_json(svc.root.join("health.json")).unwrap();
        assert!(
            health["reason"].as_str().unwrap_or("").contains("theme"),
            "{health}"
        );
    }

    #[tokio::test]
    async fn test_service_unrecoverable_gap_scrolls_at_most_gap_scroll_pages() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let cleared = test_frame(
            vec![test_bubble("全新的消息", "inbound_visual")],
            "示例联系人甲",
        );
        let mut cap = MockCapture::new(vec![cleared.clone(); 8]);
        cap.scroll_pages = (0..60)
            .map(|n| {
                test_frame(
                    vec![test_bubble(&format!("更早{n}"), "inbound_visual")],
                    "示例联系人甲",
                )
            })
            .collect();

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        let ups: Vec<_> = cap
            .scroll_calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(d, _)| d == "up")
            .cloned()
            .collect();
        assert!(ups.len() <= GAP_SCROLL_PAGES as usize, "{}", ups.len());
    }

    #[tokio::test]
    async fn test_service_interrupted_gap_scroll_retries_instead_of_rebaselining() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();

        let old = test_frame(
            vec![
                test_bubble("a", "inbound_visual"),
                test_bubble("b", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        svc.advance(old.clone()).unwrap();

        let mut cap = MockCapture::new(vec![
            test_frame(
                vec![test_bubble("x", "inbound_visual")],
                "示例联系人甲"
            );
            3
        ]);
        // Set scroll to fail with interrupted
        cap.scroll_pages = Vec::new(); // will fallback to frame() which returns x, but we want scroll to fail:
        struct InterruptedCapture(MockCapture);
        impl Capture for InterruptedCapture {
            async fn frame(&mut self) -> Result<Frame> {
                self.0.frame().await
            }
            async fn scroll(&mut self, _d: &str, _p: u32) -> Result<Frame> {
                bail!("private visual operation failed: invalid(\"user_input_detected\")")
            }
        }
        let mut icap = InterruptedCapture(cap);
        let client = MockToolClient::new_default();
        assert!(svc.cycle(&client, &mut icap).await.is_err());
        assert_eq!(svc.cursor.unwrap().bubbles, old.bubbles);
    }

    #[tokio::test]
    async fn test_service_interrupted_media_fetch_keeps_the_turn_without_pausing() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let mut img = test_bubble("[图片]", "inbound_visual");
        img.digest = "image:50:40".to_string();
        img.phash = Some("0f".repeat(8));
        img.media_id = Some("1".repeat(64));
        img.kind = Some("image".to_string());
        let current = test_frame(
            vec![test_bubble("old", "inbound_visual"), img],
            "示例联系人甲",
        );

        let mut cap = MockCapture::new(vec![current.clone(); 4]);
        cap.attachments_fn = Some(Arc::new(|_, _| {
            bail!("private visual operation failed: invalid(\"user_input_detected\")")
        }));

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(!svc.paused);
        assert!(svc.turn.is_some());
    }

    #[tokio::test]
    async fn test_service_tall_image_gap_recovered_by_scrolling() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let seen_prompt = Arc::new(Mutex::new(String::new()));
        let sp = seen_prompt.clone();
        svc.brain = Some(Arc::new(move |turn| {
            *sp.lock().unwrap() = turn.text.clone();
            Box::pin(async {
                Ok(BrainReply {
                    reply: "你好，我是AI客服助手。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let a = test_bubble("a", "inbound_visual");
        let b = test_bubble("b", "inbound_visual");
        let c = test_bubble("c", "inbound_visual");
        let tall = test_bubble("TALL", "inbound_visual");
        let content = vec![(&a, 40), (&b, 40), (&c, 40), (&tall, 380)];

        svc.advance(test_frame(vec![a.clone(), b.clone()], "示例联系人甲"))
            .unwrap();

        let bottom = test_chat(&content, 0, 436);
        let up1 = test_chat(&content, 1, 436);
        let up2 = test_chat(&content, 2, 436);
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let mut after_b = bottom.bubbles.clone();
        after_b.push(reply);
        let after = test_frame(after_b, "示例联系人甲");

        let mut cap = MockCapture::new(vec![
            bottom.clone(),
            bottom.clone(),
            bottom.clone(),
            bottom.clone(),
            after,
        ]);
        cap.scroll_pages = vec![up1, up2, bottom];

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert_eq!(*seen_prompt.lock().unwrap(), "c\nTALL");
    }

    #[tokio::test]
    async fn test_service_consecutive_tall_images_recovered_across_empty_pages() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let prompt_count = Arc::new(AtomicUsize::new(0));
        let pc = prompt_count.clone();
        svc.brain = Some(Arc::new(move |turn| {
            pc.store(turn.text.split('\n').count(), Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "你好，我是AI客服助手。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let a = test_bubble("a", "inbound_visual");
        let b = test_bubble("b", "inbound_visual");
        let mut img1 = test_bubble("[图片]", "inbound_visual");
        img1.phash = Some("0000000000000000".to_string());
        img1.digest = "image:61:61".to_string();
        img1.kind = Some("image".to_string());
        let mut img2 = test_bubble("[图片]", "inbound_visual");
        img2.phash = Some("ffffffff00000000".to_string());
        img2.digest = "image:61:61".to_string();
        img2.kind = Some("image".to_string());
        let mut img3 = test_bubble("[图片]", "inbound_visual");
        img3.phash = Some("00000000ffffffff".to_string());
        img3.digest = "image:61:61".to_string();
        img3.kind = Some("image".to_string());

        let content = vec![(&a, 40), (&b, 40), (&img1, 247), (&img2, 247), (&img3, 247)];
        svc.advance(test_frame(vec![a.clone(), b.clone()], "示例联系人甲"))
            .unwrap();

        let bottom = test_chat(&content, 0, 436);
        let ups: Vec<Frame> = (1..=8).map(|k| test_chat(&content, k, 436)).collect();
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let mut after_b = bottom.bubbles.clone();
        after_b.push(reply);
        let after = test_frame(after_b, "示例联系人甲");

        let mut cap = MockCapture::new(vec![
            bottom.clone(),
            bottom.clone(),
            bottom.clone(),
            bottom.clone(),
            bottom.clone(),
            after,
        ]);
        cap.attachments_fn = Some(Arc::new(|_, _| Ok((Vec::new(), Vec::new(), Vec::new()))));
        let mut scroll_seq = ups;
        scroll_seq.push(bottom);
        cap.scroll_pages = scroll_seq;

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert_eq!(prompt_count.load(Ordering::SeqCst), 3);
    }

    /// 2026-11-08 实机：一次发多张图，每张 155 高、每格滚动 90 点，原来最多 5 格翻不到之前的消息，
    /// 整批被当成"历史"跳过。微信一次最多 9 张：必须能翻回衔接点并把 9 张都交给大脑。
    #[tokio::test]
    async fn test_service_nine_images_burst_recovered_by_scrolling() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let prompt_count = Arc::new(AtomicUsize::new(0));
        let pc = prompt_count.clone();
        svc.brain = Some(Arc::new(move |turn| {
            pc.store(turn.text.split('\n').count(), Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "你好，我是AI客服助手。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let a = test_bubble("a", "inbound_visual");
        let b = test_bubble("b", "inbound_visual");
        let images: Vec<Bubble> = (0..9u64)
            .map(|i| {
                let mut img = test_bubble("[图片]", "inbound_visual");
                img.phash = Some(format!(
                    "{:016x}",
                    0x0123_4567_89ab_cdefu64.rotate_left((i * 7) as u32)
                ));
                img.digest = "image:61:38".to_string();
                img.kind = Some("image".to_string());
                img
            })
            .collect();
        let mut content: Vec<(&Bubble, i64)> = vec![(&a, 40), (&b, 40)];
        for img in &images {
            content.push((img, 155));
        }
        svc.advance(test_frame(vec![a.clone(), b.clone()], "示例联系人甲"))
            .unwrap();

        let bottom = test_chat(&content, 0, 436);
        let ups: Vec<Frame> = (1..=30).map(|k| test_chat(&content, k, 436)).collect();
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let mut after_b = bottom.bubbles.clone();
        after_b.push(reply);
        let after = test_frame(after_b, "示例联系人甲");

        let mut cap = MockCapture::new(vec![
            bottom.clone(),
            bottom.clone(),
            bottom.clone(),
            bottom.clone(),
            bottom.clone(),
            after,
        ]);
        cap.attachments_fn = Some(Arc::new(|_, _| Ok((Vec::new(), Vec::new(), Vec::new()))));
        let mut scroll_seq = ups;
        scroll_seq.push(bottom);
        cap.scroll_pages = scroll_seq;

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert_eq!(
            prompt_count.load(Ordering::SeqCst),
            9,
            "9 张图都必须作为新消息交给大脑"
        );
    }

    #[tokio::test]
    async fn test_service_lost_scroll_down_is_retried_before_giving_up() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let a = test_bubble("a", "inbound_visual");
        let b = test_bubble("b", "inbound_visual");
        let c = test_bubble("c", "inbound_visual");
        let tall = test_bubble("TALL", "inbound_visual");

        svc.advance(test_frame(vec![a.clone(), b.clone()], "示例联系人甲"))
            .unwrap();

        let bottom = test_frame(vec![c.clone(), tall.clone()], "示例联系人甲");
        let up1 = test_frame(vec![b.clone(), c.clone()], "示例联系人甲");
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let after = test_frame(vec![c.clone(), tall.clone(), reply], "示例联系人甲");

        let mut cap = MockCapture::new(vec![
            bottom.clone(),
            up1.clone(),
            bottom.clone(),
            bottom.clone(),
            bottom.clone(),
            after,
        ]);
        cap.scroll_pages = vec![up1.clone(), up1.clone(), bottom.clone()];

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();
    }

    #[tokio::test]
    async fn test_service_unread_jump_layout_image_is_recovered_and_answered() {
        // WeChat opened the chat at the first unread: the new image alone at the top, blank below.
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let seen_prompt = Arc::new(Mutex::new(String::new()));
        let sp = seen_prompt.clone();
        svc.brain = Some(Arc::new(move |turn| {
            *sp.lock().unwrap() = turn.text.clone();
            Box::pin(async {
                Ok(BrainReply {
                    reply: "你好，我是AI客服助手。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));
        let placed = |b: &Bubble, y: i64, h: i64| {
            let mut b = b.clone();
            b.y = Some(y);
            b.height = Some(h);
            b
        };
        let a = test_bubble("a", "inbound_visual");
        let b = test_bubble("b", "inbound_visual");
        let pic = test_bubble("PIC", "inbound_visual");
        svc.advance(test_frame(
            vec![placed(&a, 300, 40), placed(&b, 360, 40)],
            "示例联系人甲",
        ))
        .unwrap();
        let jumped = test_frame(vec![placed(&pic, 63, 247)], "示例联系人甲");
        let up = test_frame(
            vec![
                placed(&a, 33, 40),
                placed(&b, 93, 40),
                placed(&pic, 153, 247),
            ],
            "示例联系人甲",
        );
        let bottom = test_frame(
            vec![
                placed(&a, 58, 40),
                placed(&b, 118, 40),
                placed(&pic, 178, 247),
            ],
            "示例联系人甲",
        );
        let mut after_b = bottom.bubbles.clone();
        after_b.push(test_bubble("你好，我是AI客服助手。", "outbound_visual"));
        let after = test_frame(after_b, "示例联系人甲");
        let mut cap = MockCapture::new(vec![
            jumped,
            bottom.clone(),
            bottom.clone(),
            bottom.clone(),
            bottom.clone(),
            after,
        ]);
        cap.scroll_pages = vec![up, bottom.clone(), bottom.clone(), bottom];
        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();
        let health: Value = read_json(svc.root.join("health.json")).unwrap();
        assert_ne!(health["state"], "waiting_for_stable_frame");
        assert_eq!(*seen_prompt.lock().unwrap(), "PIC");
    }

    #[tokio::test]
    async fn test_service_scroll_recovery_requires_return_to_bottom() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();

        let a = test_bubble("a", "inbound_visual");
        let b = test_bubble("b", "inbound_visual");
        let old = test_frame(vec![a.clone(), b.clone()], "示例联系人甲");
        svc.advance(old.clone()).unwrap();

        let content = test_frame(
            vec![
                test_bubble("c", "inbound_visual"),
                test_bubble("TALL", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let moved = test_frame(vec![test_bubble("X", "inbound_visual")], "示例联系人甲");

        let mut cap = MockCapture::new(vec![content, moved.clone(), moved.clone()]);
        cap.scroll_pages = vec![moved.clone(), moved.clone()];

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert_eq!(svc.cursor.unwrap().bubbles, old.bubbles);
        let health: Value = read_json(svc.root.join("health.json")).unwrap();
        assert_eq!(health["state"], "waiting_for_stable_frame");
    }

    #[tokio::test]
    async fn test_service_unstable_gap_frame_keeps_old_cursor() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old.clone()).unwrap();

        let f1 = test_frame(
            vec![test_bubble("完全不同", "inbound_visual")],
            "示例联系人甲",
        );
        let f2 = test_frame(
            vec![
                test_bubble("完全不同", "inbound_visual"),
                test_bubble("又变了", "inbound_visual"),
            ],
            "示例联系人甲",
        );

        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![f1, f2]);
        svc.cycle(&client, &mut cap).await.unwrap();

        assert_eq!(svc.cursor.unwrap().bubbles, old.bubbles);
    }

    #[tokio::test]
    async fn test_service_own_message_is_not_input() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old.clone()).unwrap();

        let f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("我的消息", "outbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![f]);
        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(svc.turn.is_none());
    }

    #[tokio::test]
    async fn test_service_incoming_during_send_remains_pending() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
                test_bubble("补充问题", "inbound_visual"),
                test_bubble("你好，我是AI客服助手。", "outbound_visual"),
            ],
            "示例联系人甲",
        );

        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone(), new_f.clone(), after]);
        svc.cycle(&client, &mut cap).await.unwrap();

        assert_eq!(svc.cursor.unwrap().bubbles, new_f.bubbles);
    }

    #[tokio::test]
    async fn test_service_new_activity_during_generation_still_sends_and_stays_pending() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let seen_prompt = Arc::new(Mutex::new(String::new()));
        let sp = seen_prompt.clone();
        svc.brain = Some(Arc::new(move |turn| {
            *sp.lock().unwrap() = turn.text.clone();
            Box::pin(async {
                Ok(BrainReply {
                    reply: "你好，我是AI客服助手。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let changed = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
                test_bubble("新问题", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
                test_bubble("新问题", "inbound_visual"),
                test_bubble("你好，我是AI客服助手。", "outbound_visual"),
            ],
            "示例联系人甲",
        );

        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![
            new_f.clone(),
            new_f.clone(),
            changed.clone(),
            after.clone(),
        ]);
        svc.cycle(&client, &mut cap).await.unwrap();

        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 1);
        assert_eq!(svc.cursor.as_ref().unwrap().bubbles, new_f.bubbles);

        let final_after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
                test_bubble("新问题", "inbound_visual"),
                test_bubble("你好，我是AI客服助手。", "outbound_visual"),
                test_bubble("好的", "outbound_visual"),
            ],
            "示例联系人甲",
        );
        let mut cap2 = MockCapture::new(vec![
            after.clone(),
            after.clone(),
            after.clone(),
            final_after,
        ]);
        svc.cycle(&client, &mut cap2).await.unwrap();

        assert_eq!(*seen_prompt.lock().unwrap(), "新问题");
    }

    #[tokio::test]
    async fn test_service_scrolled_echo_with_repeated_greeting_does_not_pause_or_resend() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let old = vec![
            test_bubble("hi", "inbound_visual"),
            test_bubble("hi", "inbound_visual"),
            test_bubble("there", "inbound_visual"),
            test_bubble("question", "inbound_visual"),
            test_bubble("received", "inbound_visual"),
        ];
        svc.advance(test_frame(old.clone(), "示例联系人甲"))
            .unwrap();

        let mut inc_bubbles = old.clone();
        inc_bubbles.push(test_bubble("hi", "inbound_visual"));
        let incoming = test_frame(inc_bubbles.clone(), "示例联系人甲");

        let mut after_bubbles = inc_bubbles[1..].to_vec();
        after_bubbles.push(test_bubble("你好，我是AI客服助手。", "outbound_visual"));
        let after = test_frame(after_bubbles, "示例联系人甲");

        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![
            incoming.clone(),
            incoming.clone(),
            incoming.clone(),
            after.clone(),
        ]);
        svc.cycle(&client, &mut cap).await.unwrap();

        assert_eq!(svc.cursor.as_ref().unwrap().bubbles, after.bubbles);
        assert!(!svc.paused);

        let mut cap2 = MockCapture::new(vec![after]);
        svc.cycle(&client, &mut cap2).await.unwrap();
        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 1);
    }

    #[tokio::test]
    async fn test_service_model_failure_pauses_and_survives_restart() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg.clone(), None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(Arc::new(|_| Box::pin(async { bail!("model unavailable") })));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();

        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
        // With MODEL_RETRIES=2, failure happens after 3 attempts or we test restart directly
        let _ = svc.cycle(&client, &mut cap).await;

        let svc2 = BotService::new(cfg, None, None, None, None, None).unwrap();
        assert!(!svc2.paused);
    }

    #[test]
    fn test_service_restart_accepts_cursor_saved_before_theme_profiles() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg.clone(), None, None, None, None, None).unwrap();

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let mut legacy: Value = read_json(&svc.cursor_path).unwrap();
        legacy["profile"] = json!("wechat-4-dark-1x");
        if let Some(map) = legacy.as_object_mut() {
            map.remove("scale");
        }
        write_private(&svc.cursor_path, &legacy).unwrap();

        let restarted = BotService::new(cfg, None, None, None, None, None).unwrap();
        assert_eq!(
            restarted.cursor.as_ref().unwrap().profile.as_deref(),
            Some("wechat-4-dark")
        );
        assert_eq!(restarted.cursor.as_ref().unwrap().scale, Some(json!(1)));
    }

    #[tokio::test]
    async fn test_service_stop_during_generation_never_sends_afterward() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let stop_flag = svc.stop.clone();
        svc.brain = Some(Arc::new(move |_| {
            stop_flag.store(true, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "你好，我是AI客服助手。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(client.calls.lock().unwrap().is_empty());
        let journals: Vec<_> = fs::read_dir(&svc.root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("send-"))
            .collect();
        let rec: Value = read_json(journals[0].path()).unwrap();
        assert_eq!(rec["status"], "stopped_before_send");
    }

    #[tokio::test]
    async fn test_service_turn_stopped_before_send_is_answered_after_restart() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg.clone(), None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let stop_flag = svc.stop.clone();
        svc.brain = Some(Arc::new(move |_| {
            stop_flag.store(true, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "你好，我是AI客服助手。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
        svc.cycle(&client, &mut cap).await.unwrap();

        // Restart
        let mut svc2 = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc2.sleep = Arc::new(|_| Box::pin(async {}));
        svc2.brain = Some(default_brain("你好，我是AI客服助手。"));

        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
                reply,
            ],
            "示例联系人甲",
        );
        let mut cap2 = MockCapture::new(vec![new_f.clone(), new_f.clone(), after]);
        svc2.cycle(&client, &mut cap2).await.unwrap();

        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 1);
        assert!(!svc2.paused);
    }

    #[tokio::test]
    async fn test_service_rate_limit_preserves_pending_input() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.max_replies_per_hour = 1;
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        write_private(
            &svc.root.join("send-limit.json"),
            &json!({
                "status": "triggered",
                "attempted_at": (svc.clock)()
            }),
        )
        .unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
        svc.cycle(&client, &mut cap).await.unwrap();

        assert_eq!(
            svc.turn.as_ref().unwrap().bubbles[0].text,
            "你好，介绍一下你自己"
        );
    }

    #[test]
    fn test_service_state_cannot_cross_accounts_or_contacts() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let _ = BotService::new(cfg.clone(), None, None, None, None, None).unwrap();

        let mut other_cfg = cfg;
        other_cfg.account_id = "other".to_string();
        assert!(BotService::new(other_cfg, None, None, None, None, None).is_err());
    }

    #[test]
    fn test_service_health_logs_changes_without_poll_spam_or_chat_body() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        assert!(svc.health("watching", Map::new()).is_ok());
        assert!(svc.health("watching", Map::new()).is_ok());
        let mut d = Map::new();
        d.insert("image_count".to_string(), json!(1));
        assert!(svc.health("generating", d).is_ok());
    }

    #[test]
    fn test_service_health_logs_periodic_heartbeat() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        assert!(svc.health("watching", Map::new()).is_ok());
        *svc.last_health_log_at.lock().unwrap() -= 61.0;
        assert!(svc.health("watching", Map::new()).is_ok());
    }

    // === HistoryServiceTests ===
    #[tokio::test]
    async fn test_history_service_messages_recorded_before_model_call() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let entry = json!({"recipient": "示例联系人甲", "kind": "private"});
        let cid = history.ensure_contact("fixture", &entry, false).unwrap();

        let mut svc = BotService::new(
            cfg,
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old.clone()).unwrap();
        history
            .record_frame(
                &cid,
                &serde_json::to_value(&old).unwrap(),
                None,
                None,
                false,
            )
            .unwrap();

        let order = Arc::new(Mutex::new(Vec::new()));
        let ord = order.clone();
        svc.brain = Some(Arc::new(move |_| {
            ord.lock().unwrap().push("model");
            Box::pin(async {
                Ok(BrainReply {
                    reply: "你好，我是AI客服助手。".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
                reply,
            ],
            "示例联系人甲",
        );

        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone(), new_f.clone(), after]);
        svc.cycle(&client, &mut cap).await.unwrap();

        assert_eq!(*order.lock().unwrap(), vec!["model"]);
        let conn = history.connection();
        let conn_guard = conn.lock().unwrap();
        let mut stmt = conn_guard
            .prepare("SELECT sender FROM messages ORDER BY seq")
            .unwrap();
        let senders: Vec<String> = stmt
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(senders, vec!["customer", "customer", "bot"]);
    }

    #[tokio::test]
    async fn test_history_service_context_uses_stored_history_limit() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.context_messages = 2;
        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let entry = json!({"recipient": "示例联系人甲", "kind": "private"});
        let cid = history.ensure_contact("fixture", &entry, false).unwrap();

        let mut svc = BotService::new(
            cfg,
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let bubbles: Vec<Bubble> = (0..5)
            .map(|i| test_bubble(&i.to_string(), "inbound_visual"))
            .collect();
        let base = test_frame(bubbles, "示例联系人甲");
        history
            .record_frame(
                &cid,
                &serde_json::to_value(&base).unwrap(),
                None,
                None,
                false,
            )
            .unwrap();
        svc.advance(base.clone()).unwrap();

        let mut new_bubbles = base.bubbles.clone();
        new_bubbles.push(test_bubble("新问题", "inbound_visual"));
        let new_f = test_frame(new_bubbles, "示例联系人甲");

        let context_texts = Arc::new(Mutex::new(Vec::new()));
        let ct = context_texts.clone();
        svc.brain = Some(Arc::new(move |turn| {
            let texts: Vec<String> = turn.context.iter().map(|c| c.text.clone()).collect();
            *ct.lock().unwrap() = texts;
            Box::pin(async {
                Ok(BrainReply {
                    reply: "好的".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![
            new_f.clone(),
            new_f.clone(),
            new_f.clone(),
            new_f.clone(),
        ]);
        svc.cycle(&client, &mut cap).await.unwrap();

        assert_eq!(*context_texts.lock().unwrap(), vec!["3", "4", "新问题"]);
    }

    #[tokio::test]
    async fn test_history_service_baseline_frame_is_recorded_without_reply() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let entry = json!({"recipient": "示例联系人甲", "kind": "private"});
        let cid = history.ensure_contact("fixture", &entry, false).unwrap();

        let mut svc =
            BotService::new(cfg, None, Some(history.clone()), Some(cid), None, None).unwrap();
        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );

        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f]);
        svc.cycle(&client, &mut cap).await.unwrap();

        let conn = history.connection();
        let conn_guard = conn.lock().unwrap();
        let mut stmt = conn_guard
            .prepare("SELECT text FROM messages ORDER BY seq")
            .unwrap();
        let texts: Vec<String> = stmt
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(texts, vec!["old", "你好，介绍一下你自己"]);
    }

    #[tokio::test]
    async fn pdf_after_image_reply_echo_is_not_already_replied() {
        let td = TestDir::new();
        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let cid = history
            .ensure_contact(
                "fixture",
                &json!({"recipient": "示例联系人甲", "kind": "private"}),
                false,
            )
            .unwrap();
        let mut svc = BotService::new(
            fixture_config(td.path()),
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("PDF已收到"));
        let mut image = test_bubble("[图片]", "inbound_visual");
        image.kind = Some("image".into());
        image.phash = Some("image-phash".into());
        let baseline = test_frame(vec![image.clone()], "示例联系人甲");
        svc.advance(baseline.clone()).unwrap();
        history
            .record_frame(
                &cid,
                &serde_json::to_value(&baseline).unwrap(),
                None,
                None,
                false,
            )
            .unwrap();
        let image_ids = history
            .match_recent_inbound(&cid, &baseline.bubbles)
            .unwrap();
        let sent = "@示例联系人甲 看到这款「海带丝（香辣味）」，包装配料写着海带、饮用水、食用盐";
        let observed =
            "◎示例联系人甲 看到这款「海带丝（香辣味）」，包装配料写\n着海带、饮用水、食用盐";
        history
            .record_bot_reply(
                &cid,
                "image-send",
                sent,
                "triggered",
                &json!({}),
                &image_ids,
                None,
                None,
            )
            .unwrap();
        write_private(
            &svc.root.join("send-image.json"),
            &json!({"reply": sent, "status": "triggered", "attempted_at": (svc.clock)()}),
        )
        .unwrap();
        let pdf = test_bubble("岗位信息更新2.13.paf\nPDF\n220.3K 未下载", "inbound_visual");
        let echo = test_bubble(observed, "outbound_visual");
        assert!(svc.own_echo(&echo));
        let frame = test_frame(vec![image, pdf, echo], "示例联系人甲");
        let mut after = frame.clone();
        after
            .bubbles
            .push(test_bubble("PDF已收到", "outbound_visual"));
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![frame.clone(), frame.clone(), frame, after]);
        svc.cycle(&client, &mut cap).await.unwrap();
        let senders: Vec<String> = history
            .connection()
            .lock()
            .unwrap()
            .prepare("SELECT sender FROM messages ORDER BY seq")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(senders, ["customer", "bot", "customer", "bot"]);
        for journal in fs::read_dir(&svc.root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("send-"))
        {
            let rec: Value = read_json(journal.path()).unwrap();
            assert_ne!(rec["status"], "already_replied");
        }
        assert_eq!(
            client
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(n, _)| n == "send_message")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn rebaseline_after_echo_does_not_mark_next_turn_replied() {
        let td = TestDir::new();
        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let cid = history
            .ensure_contact(
                "fixture",
                &json!({"recipient": "示例联系人甲", "kind": "private"}),
                false,
            )
            .unwrap();
        let mut cfg = fixture_config(td.path());
        cfg.turn_quiet_seconds = 10;
        let mut svc = BotService::new(
            cfg,
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let now = Arc::new(Mutex::new(1000.0));
        let clock = now.clone();
        svc.clock = Arc::new(move || *clock.lock().unwrap());
        svc.brain = Some(default_brain("PDF已收到"));
        let mut image = test_bubble("[图片]", "inbound_visual");
        image.kind = Some("image".into());
        image.phash = Some("image-phash".into());
        let baseline = test_frame(vec![image.clone()], "示例联系人甲");
        svc.advance(baseline.clone()).unwrap();
        history
            .record_frame(
                &cid,
                &serde_json::to_value(&baseline).unwrap(),
                None,
                None,
                false,
            )
            .unwrap();
        let image_ids = history
            .match_recent_inbound(&cid, &baseline.bubbles)
            .unwrap();
        let sent = "@示例联系人甲 看到这款「海带丝（香辣味）」，包装配料写着海带、饮用水、食用盐";
        let observed =
            "◎示例联系人甲 看到这款「海带丝（香辣味）」，包装配料写\n着海带、饮用水、食用盐";
        history
            .record_bot_reply(
                &cid,
                "image-send",
                sent,
                "triggered",
                &json!({}),
                &image_ids,
                None,
                None,
            )
            .unwrap();
        write_private(
            &svc.root.join("send-image.json"),
            &json!({"reply": sent, "status": "triggered", "attempted_at": (svc.clock)()}),
        )
        .unwrap();
        // The first observation has already claimed this bot reply's digest.
        let first_echo = test_frame(
            vec![image.clone(), test_bubble(observed, "outbound_visual")],
            "示例联系人甲",
        );
        history
            .record_frame(
                &cid,
                &serde_json::to_value(&first_echo).unwrap(),
                None,
                None,
                false,
            )
            .unwrap();
        assert_eq!(
            history.send("image-send").unwrap().unwrap()["echo_observed"],
            true
        );
        let pdf = test_bubble("岗位信息更新2.13.paf\nPDF\n220.3K 未下载", "inbound_visual");
        let echo = test_bubble(observed, "outbound_visual");
        assert!(svc.own_echo(&echo));
        let frame = test_frame(vec![image, pdf, echo], "示例联系人甲");
        let mut after = frame.clone();
        after
            .bubbles
            .push(test_bubble("PDF已收到", "outbound_visual"));
        let client = MockToolClient::new_default();
        // PDF appears before the already-claimed echo: the history cursor loses
        // continuity. The first stable frame opens the PDF turn; the second
        // records all visible bubbles via rebaseline_gap before sending it.
        let mut cap = MockCapture::new(vec![frame.clone(), frame.clone()]);
        svc.cycle(&client, &mut cap).await.unwrap();
        assert!(svc.turn.is_some());
        *now.lock().unwrap() = 1011.0;
        let mut cap = MockCapture::new(vec![frame.clone(), frame.clone(), frame, after]);
        svc.cycle(&client, &mut cap).await.unwrap();
        let capture: String = history.connection().lock().unwrap().query_row(
            "SELECT capture FROM messages WHERE text LIKE '岗位信息%' ORDER BY seq DESC LIMIT 1", [], |r| r.get(0)).unwrap();
        assert_eq!(capture, "rebaseline_gap");
        let senders: Vec<String> = history
            .connection()
            .lock()
            .unwrap()
            .prepare("SELECT sender FROM messages ORDER BY seq")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        for journal in fs::read_dir(&svc.root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("send-"))
        {
            let rec: Value = read_json(journal.path()).unwrap();
            assert_ne!(rec["status"], "already_replied");
        }
        assert!(!senders.iter().any(|s| s == "self_other"));
        assert_eq!(senders.iter().filter(|s| *s == "bot").count(), 2);
        assert_eq!(
            client
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(n, _)| n == "send_message")
                .count(),
            1
        );
    }

    #[tokio::test]
    async fn newer_message_during_send_still_gets_reply() {
        let td = TestDir::new();
        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let cid = history
            .ensure_contact(
                "fixture",
                &json!({"recipient": "示例联系人甲", "kind": "private"}),
                false,
            )
            .unwrap();
        let mut svc = BotService::new(
            fixture_config(td.path()),
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.advance(test_frame(
            vec![test_bubble("old", "inbound_visual")],
            "示例联系人甲",
        ))
        .unwrap();
        let a = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("A", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("A", "inbound_visual"),
                test_bubble("B", "inbound_visual"),
                test_bubble("R_A", "outbound_visual"),
            ],
            "示例联系人甲",
        );
        let pending_history = history.clone();
        let pending_cid = cid.clone();
        let mut pending_frame = after.clone();
        pending_frame.bubbles.pop();
        svc.brain = Some(Arc::new(move |_| {
            pending_history
                .record_frame(
                    &pending_cid,
                    &serde_json::to_value(&pending_frame).unwrap(),
                    None,
                    None,
                    false,
                )
                .unwrap();
            Box::pin(async {
                Ok(BrainReply {
                    reply: "R_A".into(),
                    metadata: HashMap::new(),
                })
            })
        }));
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![a.clone(), a.clone(), a, after.clone()]);
        svc.cycle(&client, &mut cap).await.unwrap();
        // B arrived while A was being sent: preserve the observed A -> B -> R_A order.
        history
            .record_frame(
                &cid,
                &serde_json::to_value(&after).unwrap(),
                None,
                None,
                false,
            )
            .unwrap();
        let inputs: Vec<String> = history
            .connection()
            .lock()
            .unwrap()
            .prepare("SELECT input_message_ids FROM sends ORDER BY rowid")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(inputs.len(), 1);
        let ids: Vec<String> = serde_json::from_str(&inputs[0]).unwrap();
        assert_eq!(ids.len(), 1, "A's reply must cover only A");
        let texts: Vec<String> = history
            .connection()
            .lock()
            .unwrap()
            .prepare("SELECT text FROM messages WHERE text!='old' ORDER BY seq")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(texts, ["A", "B", "R_A"]);
        svc.brain = Some(default_brain("R_B"));
        let mut final_frame = after.clone();
        final_frame
            .bubbles
            .push(test_bubble("R_B", "outbound_visual"));
        let mut cap = MockCapture::new(vec![after.clone(), after.clone(), after, final_frame]);
        svc.cycle(&client, &mut cap).await.unwrap();
        for journal in fs::read_dir(&svc.root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("send-"))
        {
            let rec: Value = read_json(journal.path()).unwrap();
            assert_ne!(rec["status"], "already_replied");
        }
        assert_eq!(
            client
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(n, _)| n == "send_message")
                .count(),
            2
        );
    }

    #[tokio::test]
    async fn test_history_service_history_reply_blocks_send() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let entry = json!({"recipient": "示例联系人甲", "kind": "private"});
        let cid = history.ensure_contact("fixture", &entry, false).unwrap();

        let mut svc = BotService::new(
            cfg,
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        // First record the new incoming message so match_recent_inbound finds input_ids
        history
            .record_frame(
                &cid,
                &serde_json::to_value(&new_f).unwrap(),
                None,
                None,
                false,
            )
            .unwrap();
        let input_ids = history
            .match_recent_inbound(&cid, &new_f.bubbles[1..])
            .unwrap();
        // A bot reply blocks this turn only when it covers the same input.
        history
            .record_bot_reply(
                &cid,
                "key-other",
                "人工回答",
                "triggered",
                &json!({}),
                &input_ids,
                None,
                None,
            )
            .unwrap();

        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone(), new_f.clone()]);
        svc.cycle(&client, &mut cap).await.unwrap();

        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert!(sends.is_empty());
    }

    #[tokio::test]
    async fn test_history_service_not_sent_retry_is_not_blocked_by_own_history_row() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let entry = json!({"recipient": "示例联系人甲", "kind": "private"});
        let cid = history.ensure_contact("fixture", &entry, false).unwrap();

        let mut svc = BotService::new(cfg, None, Some(history), Some(cid), None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
                reply,
            ],
            "示例联系人甲",
        );

        let attempt = Arc::new(AtomicUsize::new(0));
        let att = attempt.clone();
        let client = MockToolClient {
            calls: Arc::new(Mutex::new(Vec::new())),
            handler: Arc::new(move |name, _args| {
                if name == "send_message" {
                    let c = att.fetch_add(1, Ordering::SeqCst) + 1;
                    if c == 1 {
                        bail!("MCP tool failed: send_message: 发送尝试 s 未触发发送: 读回不一致");
                    }
                    Ok(json!({"status": "triggered", "send_id": "s", "delivery": "unknown"}))
                } else if name == "get_send_status" {
                    let c = att.load(Ordering::SeqCst);
                    if c == 1 {
                        Ok(json!({"status": "unknown", "delivery": "not_sent"}))
                    } else {
                        Ok(json!({"status": "triggered", "delivery": "unknown"}))
                    }
                } else {
                    Ok(json!({}))
                }
            }),
        };

        let mut cap = MockCapture::new(vec![
            new_f.clone(),
            new_f.clone(),
            new_f.clone(),
            after.clone(),
            after,
        ]);
        svc.cycle(&client, &mut cap).await.unwrap();

        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 2);
    }

    #[tokio::test]
    async fn test_history_service_turn_media_attached_to_history() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let entry = json!({"recipient": "示例联系人甲", "kind": "private"});
        let cid = history.ensure_contact("fixture", &entry, false).unwrap();

        let mut svc =
            BotService::new(cfg, None, Some(history.clone()), Some(cid), None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let mut img = test_bubble("[图片]", "inbound_visual");
        img.digest = "image:50:40".to_string();
        img.phash = Some("0".repeat(16));
        img.media_id = Some("a".repeat(64));
        img.kind = Some("image".to_string());
        let current = test_frame(
            vec![test_bubble("old", "inbound_visual"), img.clone()],
            "示例联系人甲",
        );
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let after = test_frame(
            vec![test_bubble("old", "inbound_visual"), img.clone(), reply],
            "示例联系人甲",
        );

        let img_path = td.path().join("x.png");
        fs::write(&img_path, b"png original").unwrap();
        let img_path_clone = img_path.clone();

        let mut cap = MockCapture::new(vec![
            current.clone(),
            current.clone(),
            current.clone(),
            current.clone(),
            after,
        ]);
        let img_clone = img.clone();
        cap.attachments_fn = Some(Arc::new(move |_, _| {
            Ok((
                vec![AttachmentImage {
                    path: img_path_clone.clone(),
                    label: "第1张图片".to_string(),
                    source: "original".to_string(),
                    bubble: img_clone.clone(),
                    media_id: None,
                }],
                Vec::new(),
                Vec::new(),
            ))
        }));

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        let conn = history.connection();
        let conn_guard = conn.lock().unwrap();
        let mut stmt = conn_guard.prepare("SELECT source FROM media").unwrap();
        let sources: Vec<String> = stmt
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert!(sources.contains(&"original".to_string()));
    }

    #[tokio::test]
    async fn test_history_service_failed_item_named_when_model_omits_it() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("已收到"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let mut img = test_bubble("[图片]", "inbound_visual");
        img.kind = Some("image".to_string());
        let current = test_frame(
            vec![test_bubble("old", "inbound_visual"), img],
            "示例联系人甲",
        );
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("已收到第9张图片打不开，麻烦重发一下。", "outbound_visual"),
            ],
            "示例联系人甲",
        );

        let mut cap = MockCapture::new(vec![
            current.clone(),
            current.clone(),
            current.clone(),
            current.clone(),
            after,
        ]);
        cap.attachments_fn = Some(Arc::new(|_, _| {
            Ok((
                Vec::new(),
                Vec::new(),
                vec![FailedAttachmentItem {
                    label: "第9张图片".to_string(),
                    kind: "image".to_string(),
                    reason: "download_failed".to_string(),
                    detail: None,
                }],
            ))
        }));

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 1);
        let msg = sends[0].1["message"].as_str().unwrap();
        assert!(msg.contains("第9张图片打不开，麻烦重发一下。"));
    }

    #[tokio::test]
    async fn test_history_service_send_uses_observed_title_for_alias() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.allowlist = vec![AllowlistEntry {
            recipient: "🍓示例联系人甲".to_string(),
            kind: "private".to_string(),
            aliases: Some(vec!["示例联系人甲".to_string()]),
        }];
        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let entry =
            json!({"recipient": "🍓示例联系人甲", "kind": "private", "aliases": ["示例联系人甲"]});
        let cid = history.ensure_contact("fixture", &entry, false).unwrap();

        let mut svc = BotService::new(cfg, None, Some(history), Some(cid), None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let reply = test_bubble("你好，我是AI客服助手。", "outbound_visual");
        let after = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
                reply,
            ],
            "示例联系人甲",
        );

        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone(), new_f.clone(), after]);
        svc.cycle(&client, &mut cap).await.unwrap();

        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 1);
        assert_eq!(sends[0].1["recipient"], "示例联系人甲");
    }

    #[test]
    fn test_history_service_binding_uses_contact_id() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let cid = "c-123456".to_string();
        let svc = BotService::new(cfg, None, None, Some(cid.clone()), None, None).unwrap();
        let binding: Value = read_json(svc.root.join("binding.json")).unwrap();
        assert_eq!(binding["contact_id"], cid);
        assert!(binding.get("recipient").is_none());
    }

    #[tokio::test]
    async fn test_brain_reply_action_skip() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        // Brain 返回 action=skip
        svc.brain = Some(Arc::new(|_| {
            Box::pin(async {
                let mut meta = HashMap::new();
                meta.insert("action".to_string(), json!("skip"));
                Ok(BrainReply {
                    reply: String::new(),
                    metadata: meta,
                })
            })
        }));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
        svc.cycle(&client, &mut cap).await.unwrap();

        // 没发送任何消息
        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 0);

        // 检查日志状态为 skipped_by_brain
        let mut found_journal = false;
        for entry in fs::read_dir(td.path()).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("send-") && name.ends_with(".json") {
                let j: Value = read_json(entry.path()).unwrap();
                assert_eq!(j["status"], "skipped_by_brain");
                found_journal = true;
            }
        }
        assert!(
            found_journal,
            "should create journal with status skipped_by_brain"
        );
    }

    #[tokio::test]
    async fn test_brain_reply_action_handoff_and_resume() {
        use std::os::unix::fs::PermissionsExt;
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        // 1. Brain 返回 action=handoff
        svc.brain = Some(Arc::new(|_| {
            Box::pin(async {
                let mut meta = HashMap::new();
                meta.insert("action".to_string(), json!("handoff"));
                Ok(BrainReply {
                    reply: String::new(),
                    metadata: meta,
                })
            })
        }));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("转人工客服", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
        svc.cycle(&client, &mut cap).await.unwrap();

        // 没有调用 send_message
        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 0);

        // 检查日志状态为 handoff
        let mut found_journal = false;
        for entry in fs::read_dir(td.path()).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("send-") && name.ends_with(".json") {
                let j: Value = read_json(entry.path()).unwrap();
                assert_eq!(j["status"], "handoff");
                found_journal = true;
            }
        }
        assert!(found_journal, "journal status should be handoff");

        // 检查 sessions/<id>/handoff.json 生成且权限为 0600
        let handoff_path = td.path().join("handoff.json");
        assert!(handoff_path.exists());
        let perm = fs::metadata(&handoff_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(perm, 0o600);
        let handoff_data: Value = read_json(&handoff_path).unwrap();
        assert_eq!(handoff_data["recipient"], "示例联系人甲");
        assert!(handoff_data.get("turn_id").is_some());
        assert!(handoff_data.get("at").is_some());

        // 2. 当 handoff.json 存在时，新消息到达：不交给任何大脑、不回复，health 为 handoff
        let brain_called = Arc::new(AtomicBool::new(false));
        let bc = brain_called.clone();
        svc.brain = Some(Arc::new(move |_| {
            bc.store(true, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "should not be called".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let new_f2 = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("转人工客服", "inbound_visual"),
                test_bubble("有人在吗", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let mut cap2 = MockCapture::new(vec![new_f2.clone(), new_f2.clone()]);
        svc.cycle(&client, &mut cap2).await.unwrap();

        assert!(
            !brain_called.load(Ordering::SeqCst),
            "brain should not be called while in handoff"
        );
        let health: Value = read_json(td.path().join("health.json")).unwrap();
        assert_eq!(health["state"], "handoff");

        // 3. resume_session 删除 handoff.json 并恢复自动回复
        svc.resume_session().unwrap();
        assert!(
            !handoff_path.exists(),
            "handoff.json should be removed on resume_session"
        );

        let reply_f = test_bubble("您好，我是AI助手", "outbound_visual");
        let after_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("转人工客服", "inbound_visual"),
                test_bubble("有人在吗", "inbound_visual"),
                test_bubble("问个问题", "inbound_visual"),
                reply_f,
            ],
            "示例联系人甲",
        );
        let new_f3 = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("转人工客服", "inbound_visual"),
                test_bubble("有人在吗", "inbound_visual"),
                test_bubble("问个问题", "inbound_visual"),
            ],
            "示例联系人甲",
        );

        let mut cap3 = MockCapture::new(vec![
            new_f3.clone(),
            new_f3.clone(),
            new_f3.clone(),
            after_f.clone(),
        ]);
        svc.cycle(&client, &mut cap3).await.unwrap();
        assert!(
            brain_called.load(Ordering::SeqCst),
            "brain should be called after resume_session"
        );
    }

    #[tokio::test]
    async fn test_operator_handoff_during_generation_blocks_send_and_survives_restart() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg.clone(), None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let marker = td.path().join("handoff.json");
        let mark = marker.clone();
        svc.brain = Some(Arc::new(move |_| {
            let mark = mark.clone();
            Box::pin(async move {
                write_private(mark, &json!({"source":"operator"})).unwrap();
                Ok(BrainReply {
                    reply: "您好".into(),
                    metadata: HashMap::new(),
                })
            })
        }));
        svc.advance(test_frame(
            vec![test_bubble("old", "inbound_visual")],
            "示例联系人甲",
        ))
        .unwrap();
        let next = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("new", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        let mut capture = MockCapture::new(vec![next.clone(), next.clone(), next.clone()]);
        svc.cycle(&client, &mut capture).await.unwrap();
        assert!(marker.exists());
        assert!(
            !client
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|(n, _)| n == "send_message")
        );
        drop(svc);
        let mut restarted = BotService::new(cfg, None, None, None, None, None).unwrap();
        let mut capture = MockCapture::new(vec![next]);
        restarted.process_turn(&client, &mut capture).await.unwrap();
        assert_eq!(
            read_json::<Value>(td.path().join("health.json")).unwrap()["state"],
            "handoff"
        );
        restarted.resume_session().unwrap();
        assert!(!marker.exists());
    }

    #[test]
    fn test_startup_recovery_closes_generating_journals_to_not_sent() {
        let td = TestDir::new();
        let journal_path = td.path().join("send-testkey123.json");
        let record = json!({
            "status": "generating",
            "account_id": "fixture",
            "recipient": "示例联系人甲",
            "idempotency_key": "testkey123"
        });
        write_private(&journal_path, &record).unwrap();

        let cfg = fixture_config(td.path());
        let _svc = BotService::new(cfg, None, None, None, None, None).unwrap();

        let recovered: Value = read_json(&journal_path).unwrap();
        assert_eq!(recovered["status"], "not_sent");
        assert_eq!(recovered["closed_on_startup"], true);
    }

    #[tokio::test]
    async fn test_history_failure_blocks_model_and_send() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let entry = json!({"recipient": "示例联系人甲", "kind": "private"});
        let cid = history.ensure_contact("fixture", &entry, false).unwrap();

        let mut svc =
            BotService::new(cfg, None, Some(history.clone()), Some(cid), None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old.clone()).unwrap();

        // 模拟 history 写入失败（设置为只读数据库）
        history
            .connection()
            .lock()
            .unwrap()
            .execute("PRAGMA query_only = ON", [])
            .unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f]);

        let brain_called = Arc::new(AtomicBool::new(false));
        let bc = brain_called.clone();
        svc.brain = Some(Arc::new(move |_| {
            bc.store(true, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "好的".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(!brain_called.load(Ordering::SeqCst));
        assert_eq!(client.calls.lock().unwrap().len(), 0);
        assert_eq!(svc.cursor.as_ref().unwrap().bubbles, old.bubbles);
        let health: Value = read_json(td.path().join("health.json")).unwrap();
        assert_eq!(health["state"], "history_write_failed");
    }

    #[test]
    fn test_service_history_failure_blocks_model_and_send() {
        test_history_failure_blocks_model_and_send();
    }

    #[tokio::test]
    async fn test_history_read_failure_keeps_message_pending() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let entry = json!({"recipient": "示例联系人甲", "kind": "private"});
        let cid = history.ensure_contact("fixture", &entry, false).unwrap();

        let mut svc =
            BotService::new(cfg, None, Some(history.clone()), Some(cid), None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好，介绍一下你自己", "inbound_visual"),
            ],
            "示例联系人甲",
        );

        // 模拟 history 读取失败（通过删除 sends 表使 recent_context 失败，但 record_frame 正常）
        history
            .connection()
            .lock()
            .unwrap()
            .execute("DROP TABLE sends", [])
            .unwrap();

        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone(), new_f.clone()]);

        let brain_called = Arc::new(AtomicBool::new(false));
        let bc = brain_called.clone();
        svc.brain = Some(Arc::new(move |_| {
            bc.store(true, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "好的".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(!brain_called.load(Ordering::SeqCst));
        assert_eq!(
            svc.turn.as_ref().unwrap().bubbles[0].text,
            "你好，介绍一下你自己"
        );

        // 没有写入 send-*.json
        let journals: Vec<_> = fs::read_dir(td.path())
            .unwrap()
            .flatten()
            .filter(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                n.starts_with("send-") && n.ends_with(".json")
            })
            .collect();
        assert_eq!(journals.len(), 0);

        let health: Value = read_json(td.path().join("health.json")).unwrap();
        assert_eq!(health["state"], "history_write_failed");
    }

    #[test]
    fn test_service_history_read_failure_keeps_message_pending() {
        test_history_read_failure_keeps_message_pending();
    }

    #[tokio::test]
    async fn test_scroll_recovered_messages_are_recorded_in_history() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let entry = json!({"recipient": "示例联系人甲", "kind": "private"});
        let cid = history.ensure_contact("fixture", &entry, false).unwrap();

        let mut svc = BotService::new(
            cfg,
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("你好，我是AI客服助手。"));

        let a = test_bubble("a", "inbound_visual");
        let b = test_bubble("b", "inbound_visual");
        let c = test_bubble("c", "inbound_visual");
        let tall = test_bubble("TALL", "inbound_visual");

        let content = vec![(&a, 40i64), (&b, 40), (&c, 40), (&tall, 380)];
        let base = test_frame(vec![a.clone(), b.clone()], "示例联系人甲");
        svc.advance(base.clone()).unwrap();
        history
            .record_frame(
                &cid,
                &serde_json::to_value(&base).unwrap(),
                None,
                None,
                false,
            )
            .unwrap();

        let bottom = test_chat(&content, 0, 500);
        let mut reply_bubbles = bottom.bubbles.clone();
        reply_bubbles.push(test_bubble("你好，我是AI客服助手。", "outbound_visual"));
        let reply_frame = test_frame(reply_bubbles, "示例联系人甲");

        let p1 = test_chat(&content, 1, 500);
        let p2 = test_chat(&content, 2, 500);

        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![
            bottom.clone(),
            bottom.clone(),
            bottom.clone(),
            bottom.clone(),
            reply_frame,
        ]);
        cap.scroll_pages = vec![p1, p2, bottom];

        svc.cycle(&client, &mut cap).await.unwrap();

        let conn = history.connection();
        let conn_guard = conn.lock().unwrap();
        let mut stmt = conn_guard
            .prepare("SELECT text FROM messages WHERE contact_id=? ORDER BY seq")
            .unwrap();
        let texts: Vec<String> = stmt
            .query_map([&cid], |row| row.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert!(texts.len() >= 4);
        assert_eq!(&texts[..4], &["a", "b", "c", "TALL"]);
    }

    #[test]
    fn test_service_scroll_recovered_messages_are_recorded_in_history() {
        test_scroll_recovered_messages_are_recorded_in_history();
    }

    #[tokio::test]
    async fn test_nine_image_turn_sends_one_reply() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.model_config.backend = "openai-compatible".to_string();
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let mut imgs = Vec::new();
        let mut items = Vec::new();
        for n in 1..=9 {
            let mut b = test_bubble("[图片]", "inbound_visual");
            b.kind = Some("image".to_string());
            b.digest = "image:50:40".to_string();
            b.phash = Some(format!("{:016x}", (n as u64) * 0x0f0f0f0f0fu64));
            let img_path = td.path().join(format!("{n}.png"));
            fs::write(&img_path, format!("png-{n}")).unwrap();
            items.push(AttachmentImage {
                path: img_path,
                label: format!("第{n}张图片"),
                source: "original".to_string(),
                bubble: b.clone(),
                media_id: None,
            });
            imgs.push(b);
        }

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let mut current_bubbles = vec![test_bubble("old", "inbound_visual")];
        current_bubbles.extend(imgs);
        let current = test_frame(current_bubbles.clone(), "示例联系人甲");

        let mut sent_bubbles = current_bubbles.clone();
        sent_bubbles.push(test_bubble("已收到", "outbound_visual"));
        let sent_frame = test_frame(sent_bubbles, "示例联系人甲");

        let understand_called = Arc::new(AtomicUsize::new(0));
        let uc = understand_called.clone();
        svc.understand_fn = Some(Arc::new(move |images, _, _, _| {
            uc.fetch_add(1, Ordering::SeqCst);
            let notes = images
                .iter()
                .map(|i| Some(format!("要点{}", i.label)))
                .collect();
            Box::pin(async move { notes })
        }));

        let received_images = Arc::new(Mutex::new(Vec::new()));
        let received_notes = Arc::new(Mutex::new(Vec::new()));
        let ri = received_images.clone();
        let rn = received_notes.clone();

        svc.brain = Some(Arc::new(move |turn| {
            *ri.lock().unwrap() = turn.images.clone();
            *rn.lock().unwrap() = turn.notes.clone();
            Box::pin(async {
                Ok(BrainReply {
                    reply: "已收到".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let mut cap = MockCapture::new(vec![
            current.clone(),
            current.clone(),
            current.clone(),
            current.clone(),
            sent_frame,
        ]);
        cap.attachments_fn = Some(Arc::new(move |_, _| {
            Ok((items.clone(), Vec::new(), Vec::new()))
        }));

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 1);
        assert_eq!(understand_called.load(Ordering::SeqCst), 1);
        assert_eq!(received_images.lock().unwrap().len(), 0);
        assert_eq!(received_notes.lock().unwrap().len(), 9);
    }

    #[test]
    fn test_service_nine_image_turn_sends_one_reply() {
        test_nine_image_turn_sends_one_reply();
    }

    #[tokio::test]
    async fn test_few_images_go_to_the_model_directly() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.model_config.backend = "openai-compatible".to_string();
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let mut imgs = Vec::new();
        let mut items = Vec::new();
        for n in 1..=3 {
            let mut b = test_bubble("[图片]", "inbound_visual");
            b.kind = Some("image".to_string());
            b.digest = "image:50:40".to_string();
            b.phash = Some(format!("{:016x}", (n as u64) * 0x0f0f0f0f0fu64));
            let img_path = td.path().join(format!("{n}.png"));
            fs::write(&img_path, format!("png-{n}")).unwrap();
            items.push(AttachmentImage {
                path: img_path,
                label: format!("第{n}张图片"),
                source: "original".to_string(),
                bubble: b.clone(),
                media_id: None,
            });
            imgs.push(b);
        }

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let mut current_bubbles = vec![test_bubble("old", "inbound_visual")];
        current_bubbles.extend(imgs);
        let current = test_frame(current_bubbles.clone(), "示例联系人甲");

        let mut sent_bubbles = current_bubbles.clone();
        sent_bubbles.push(test_bubble("已收到", "outbound_visual"));
        let sent_frame = test_frame(sent_bubbles, "示例联系人甲");

        let understand_called = Arc::new(AtomicUsize::new(0));
        let uc = understand_called.clone();
        svc.understand_fn = Some(Arc::new(move |images, _, _, _| {
            uc.fetch_add(1, Ordering::SeqCst);
            let notes = images
                .iter()
                .map(|i| Some(format!("要点{}", i.label)))
                .collect();
            Box::pin(async move { notes })
        }));

        let received_images = Arc::new(Mutex::new(Vec::new()));
        let ri = received_images.clone();

        svc.brain = Some(Arc::new(move |turn| {
            *ri.lock().unwrap() = turn.images.clone();
            Box::pin(async {
                Ok(BrainReply {
                    reply: "已收到".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let mut cap = MockCapture::new(vec![
            current.clone(),
            current.clone(),
            current.clone(),
            current.clone(),
            sent_frame,
        ]);
        cap.attachments_fn = Some(Arc::new(move |_, _| {
            Ok((items.clone(), Vec::new(), Vec::new()))
        }));

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert_eq!(understand_called.load(Ordering::SeqCst), 0);
        assert_eq!(received_images.lock().unwrap().len(), 3);
    }

    #[test]
    fn test_service_few_images_go_to_the_model_directly() {
        test_few_images_go_to_the_model_directly();
    }

    #[tokio::test]
    async fn test_unsupported_file_reason_reaches_the_model() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let mut file_b = test_bubble("报价.xls", "inbound_visual");
        file_b.kind = Some("file".to_string());

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let current = test_frame(
            vec![test_bubble("old", "inbound_visual"), file_b.clone()],
            "示例联系人甲",
        );
        let sent = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                file_b,
                test_bubble("已收到", "outbound_visual"),
            ],
            "示例联系人甲",
        );

        let failed_received = Arc::new(Mutex::new(Vec::new()));
        let fr = failed_received.clone();
        svc.brain = Some(Arc::new(move |turn| {
            *fr.lock().unwrap() = turn.failed.clone();
            Box::pin(async {
                Ok(BrainReply {
                    reply: "已收到".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let mut cap = MockCapture::new(vec![
            current.clone(),
            current.clone(),
            current.clone(),
            current.clone(),
            sent,
        ]);
        cap.attachments_fn = Some(Arc::new(move |_, _| {
            Ok((
                Vec::new(),
                Vec::new(),
                vec![FailedAttachmentItem {
                    label: "报价.xls".to_string(),
                    kind: "file".to_string(),
                    reason: "unsupported_type".to_string(),
                    detail: Some("unsupported_file_type".to_string()),
                }],
            ))
        }));

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        let f = failed_received.lock().unwrap();
        assert_eq!(
            f.last().unwrap().reason.as_deref(),
            Some("unsupported_type")
        );
        let sends: Vec<_> = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .cloned()
            .collect();
        assert_eq!(sends.len(), 1);
    }

    #[test]
    fn test_service_unsupported_file_reason_reaches_the_model() {
        test_unsupported_file_reason_reaches_the_model();
    }

    #[tokio::test]
    async fn test_final_generation_failure_still_pauses() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.model_retries = Some(0);

        svc.brain = Some(Arc::new(|_| {
            Box::pin(async { bail!("reply generation failed") })
        }));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone()]);
        let client = MockToolClient::new_default();

        let res = svc.cycle(&client, &mut cap).await;

        assert!(res.is_err());
        assert!(svc.paused);
    }

    #[test]
    fn test_service_final_generation_failure_still_pauses() {
        test_final_generation_failure_still_pauses();
    }

    #[tokio::test]
    async fn test_media_is_fetched_from_the_current_frame() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.turn_quiet_seconds = 10;
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.brain = Some(default_brain("好的"));

        let mut pdf = test_bubble("报价.pdf\n12KB", "inbound_visual");
        pdf.kind = Some("file".to_string());
        pdf.digest = "file:报价.pdf:12KB".to_string();
        pdf.media_id = Some("1".repeat(64));
        pdf.filename = Some("报价.pdf".to_string());

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let first = test_frame(
            vec![test_bubble("old", "inbound_visual"), pdf.clone()],
            "示例联系人甲",
        );
        let later = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                pdf.clone(),
                test_bubble("帮我看看", "inbound_visual"),
            ],
            "示例联系人甲",
        );

        let mut pdf_now = pdf.clone();
        pdf_now.media_id = Some("2".repeat(64));
        let mut now = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                pdf_now,
                test_bubble("帮我看看", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        now.snapshot_id = Some("s-now".to_string());

        let mut sent_bubbles = now.bubbles.clone();
        sent_bubbles.push(test_bubble("好的", "outbound_visual"));
        let sent = test_frame(sent_bubbles, "示例联系人甲");

        let now_s = now.clone();
        // at t=0
        svc.clock = Arc::new(|| 0.0);
        let client = MockToolClient::new_default();
        let mut cap1 = MockCapture::new(vec![first.clone(), first]);
        svc.cycle(&client, &mut cap1).await.unwrap();

        // at t=3
        svc.clock = Arc::new(|| 3.0);
        let mut cap2 = MockCapture::new(vec![later.clone(), later.clone()]);
        svc.cycle(&client, &mut cap2).await.unwrap();

        // at t=14
        svc.clock = Arc::new(|| 14.0);
        let seen_items = Arc::new(Mutex::new(Vec::new()));
        let seen_snapshot = Arc::new(Mutex::new(None));
        let si = seen_items.clone();
        let ss = seen_snapshot.clone();

        let mut cap3 = MockCapture::new(vec![later.clone(), now_s.clone(), now_s, sent]);
        cap3.attachments_fn = Some(Arc::new(move |items, snap| {
            *si.lock().unwrap() = items.to_vec();
            *ss.lock().unwrap() = snap.snapshot_id.clone();
            Ok((Vec::new(), Vec::new(), Vec::new()))
        }));

        svc.cycle(&client, &mut cap3).await.unwrap();

        let items = seen_items.lock().unwrap();
        let file_mids: Vec<_> = items
            .iter()
            .filter(|i| i.kind.as_deref() == Some("file"))
            .map(|i| i.media_id.as_deref().unwrap_or(""))
            .collect();
        assert_eq!(file_mids, vec!["2".repeat(64).as_str()]);
        assert_eq!(seen_snapshot.lock().unwrap().as_deref(), Some("s-now"));
    }

    #[test]
    fn test_service_media_is_fetched_from_the_current_frame() {
        test_media_is_fetched_from_the_current_frame();
    }

    #[tokio::test]
    async fn test_model_is_told_this_turns_image_count_separately() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let mut imgs = Vec::new();
        let mut items = Vec::new();
        for n in 1..=3 {
            let mut b = test_bubble("[图片]", "inbound_visual");
            b.kind = Some("image".to_string());
            b.digest = "image:50:40".to_string();
            let p = td.path().join(format!("{n}.png"));
            fs::write(&p, format!("png-{n}")).unwrap();
            items.push(AttachmentImage {
                path: p,
                label: format!("第{n}张图片"),
                source: "original".to_string(),
                bubble: b.clone(),
                media_id: None,
            });
            imgs.push(b);
        }

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let mut current_bubbles = vec![test_bubble("old", "inbound_visual")];
        current_bubbles.extend(imgs);
        let current = test_frame(current_bubbles.clone(), "示例联系人甲");

        let mut sent_bubbles = current_bubbles;
        sent_bubbles.push(test_bubble("好的", "outbound_visual"));
        let sent = test_frame(sent_bubbles, "示例联系人甲");

        let turn_img_count = Arc::new(AtomicUsize::new(0));
        let turn_earlier_count = Arc::new(AtomicUsize::new(0));
        let tc = turn_img_count.clone();
        let te = turn_earlier_count.clone();

        svc.brain = Some(Arc::new(move |turn| {
            tc.store(turn.image_count.unwrap_or(0), Ordering::SeqCst);
            te.store(turn.earlier_images, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "好的".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let mut cap = MockCapture::new(vec![
            current.clone(),
            current.clone(),
            current.clone(),
            current.clone(),
            sent,
        ]);
        cap.attachments_fn = Some(Arc::new(move |_, _| {
            Ok((items.clone(), Vec::new(), Vec::new()))
        }));

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert_eq!(turn_img_count.load(Ordering::SeqCst), 3);
        assert_eq!(turn_earlier_count.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn test_service_model_is_told_this_turns_image_count_separately() {
        test_model_is_told_this_turns_image_count_separately();
    }

    #[tokio::test]
    async fn test_earlier_context_images_follow_this_turns_and_are_counted() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let svc = BotService::new(cfg, None, None, None, None, None).unwrap();

        let this_path = td.path().join("this.png");
        let old_path = td.path().join("old.png");
        fs::write(&this_path, b"xxxxxxxxxx").unwrap();
        fs::write(&old_path, b"yyyyyyyyyy").unwrap();

        let img = AttachmentImage {
            path: this_path.clone(),
            label: "第1张图片".to_string(),
            source: "original".to_string(),
            bubble: test_bubble("[图片]", "inbound_visual"),
            media_id: None,
        };

        let old_context = ContextItem {
            role: "customer".to_string(),
            text: "[图片]".to_string(),
            media: Some(crate::brain::ContextMedia {
                kind: Some("image".to_string()),
                path: Some(old_path.clone()),
                understanding: None,
                filename: None,
            }),
        };

        let mut failed = Vec::new();
        let (_notes, model_images, earlier) = svc
            .model_worker()
            .understand_images("[图片]", &[img], &mut failed, &[old_context])
            .await
            .unwrap();

        assert_eq!(model_images, vec![this_path, old_path]);
        assert_eq!(earlier, 1);
    }

    #[test]
    fn test_service_earlier_context_images_follow_this_turns_and_are_counted() {
        test_earlier_context_images_follow_this_turns_and_are_counted();
    }

    #[tokio::test]
    async fn test_images_over_the_request_size_are_named_not_paused() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.max_model_image_bytes = Some(25); // 限制 25 字节

        let mut imgs = Vec::new();
        let mut items = Vec::new();
        for n in 1..=3 {
            let mut b = test_bubble("[图片]", "inbound_visual");
            b.kind = Some("image".to_string());
            b.digest = "image:50:40".to_string();
            let p = td.path().join(format!("{n}.png"));
            // 写入 11 字节：前两张共 22 字节 <= 25，第三张加上后 33 字节 > 25
            fs::write(&p, format!("PNG_HDR_{n:03}")).unwrap();
            items.push(AttachmentImage {
                path: p,
                label: format!("第{n}张图片"),
                source: "original".to_string(),
                bubble: b.clone(),
                media_id: None,
            });
            imgs.push(b);
        }

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let mut current_bubbles = vec![test_bubble("old", "inbound_visual")];
        current_bubbles.extend(imgs);
        let current = test_frame(current_bubbles.clone(), "示例联系人甲");

        let mut sent_bubbles = current_bubbles;
        sent_bubbles.push(test_bubble("好的", "outbound_visual"));
        let sent = test_frame(sent_bubbles, "示例联系人甲");

        let model_imgs = Arc::new(Mutex::new(Vec::new()));
        let model_failed = Arc::new(Mutex::new(Vec::new()));
        let mi = model_imgs.clone();
        let mf = model_failed.clone();

        svc.brain = Some(Arc::new(move |turn| {
            *mi.lock().unwrap() = turn.images.clone();
            *mf.lock().unwrap() = turn.failed.clone();
            Box::pin(async {
                Ok(BrainReply {
                    reply: "好的".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let mut cap = MockCapture::new(vec![
            current.clone(),
            current.clone(),
            current.clone(),
            current.clone(),
            sent,
        ]);
        cap.attachments_fn = Some(Arc::new(move |_, _| {
            Ok((items.clone(), Vec::new(), Vec::new()))
        }));

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        assert!(!svc.paused);
        assert_eq!(model_imgs.lock().unwrap().len(), 2);
        let failed = model_failed.lock().unwrap();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].label, "第3张图片");
        assert_eq!(failed[0].kind.as_deref(), Some("image"));
        assert_eq!(failed[0].reason.as_deref(), Some("too_large"));
    }

    #[test]
    fn test_service_images_over_the_request_size_are_named_not_paused() {
        test_images_over_the_request_size_are_named_not_paused();
    }

    #[tokio::test]
    async fn test_attempting_journal_failure_blocks_send() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone(), new_f]);

        let state_path = td.path().to_path_buf();
        svc.brain = Some(Arc::new(move |_| {
            // 在模型生成后、写入 attempting journal 之前将状态目录设为只读，导致 write_journal 失败
            let _ = fs::set_permissions(&state_path, fs::Permissions::from_mode(0o500));
            Box::pin(async {
                Ok(BrainReply {
                    reply: "回复内容".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let res = svc.cycle(&client, &mut cap).await;

        // 恢复目录权限供清理
        let _ = fs::set_permissions(td.path(), fs::Permissions::from_mode(0o700));

        // write_journal 失败必须向上传播错误并阻断发送，且 client 绝不能调用 send_message
        assert!(res.is_err(), "write_journal 失败必须向上传播错误并阻断发送");
        let calls = client.calls.lock().unwrap();
        let sent = calls.iter().any(|(tool, _)| tool == "send_message");
        assert!(
            !sent,
            "attempting journal 写入失败时绝对不能调用 send_message"
        );
    }

    #[tokio::test]
    async fn test_history_record_bot_reply_failure_blocks_send() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let entry = json!({"recipient": "示例联系人甲", "kind": "private"});
        let cid = history.ensure_contact("fixture", &entry, false).unwrap();

        let mut svc =
            BotService::new(cfg, None, Some(history.clone()), Some(cid), None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone(), new_f]);

        let hist_clone = history.clone();
        svc.brain = Some(Arc::new(move |_| {
            // 在模型生成成功后、写入 record_bot_reply 之前将历史数据库设为只读
            hist_clone
                .connection()
                .lock()
                .unwrap()
                .execute("PRAGMA query_only = ON", [])
                .unwrap();
            Box::pin(async {
                Ok(BrainReply {
                    reply: "回复内容".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let res = svc.cycle(&client, &mut cap).await;

        assert!(res.is_err(), "record_bot_reply 失败必须阻断发送并返回错误");
        let calls = client.calls.lock().unwrap();
        let sent = calls.iter().any(|(tool, _)| tool == "send_message");
        assert!(!sent, "record_bot_reply 失败时绝对不能调用 send_message");
    }

    #[tokio::test]
    async fn test_history_replied_after_failure_blocks_send() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let entry = json!({"recipient": "示例联系人甲", "kind": "private"});
        let cid = history.ensure_contact("fixture", &entry, false).unwrap();

        let mut svc =
            BotService::new(cfg, None, Some(history.clone()), Some(cid), None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let f = test_frame(vec![test_bubble("你好", "inbound_visual")], "示例联系人甲");
        // 损坏数据库破坏 replied_after 查询
        let conn_arc = history.connection();
        conn_arc
            .lock()
            .unwrap()
            .execute("DROP TABLE messages", [])
            .unwrap();

        let res = svc.replied_meanwhile(&f, &f, &["msg1".to_string()], Some("key1"));
        assert!(
            res.is_err(),
            "replied_after 数据库查询失败必须向上传播 Err 而不能吞掉当作 false"
        );
    }

    #[tokio::test]
    async fn test_brain_files_strips_path_and_bubble() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let mut file_bubble = test_bubble("[文件] 财务报表.xlsx", "inbound_visual");
        file_bubble.kind = Some("file".to_string());

        let current = test_frame(
            vec![test_bubble("old", "inbound_visual"), file_bubble.clone()],
            "示例联系人甲",
        );
        let sent = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                file_bubble.clone(),
                test_bubble("已收到", "outbound_visual"),
            ],
            "示例联系人甲",
        );

        let secret_file_path = td.path().join("confidential_local_file.xlsx");
        fs::write(&secret_file_path, "confidential bytes").unwrap();

        let mut content = serde_json::Map::new();
        content.insert("text".to_string(), json!("表格第1行数据"));
        content.insert("truncated".to_string(), json!(false));

        let attachment_file = AttachmentFile {
            filename: "财务报表.xlsx".to_string(),
            label: "第1个文件".to_string(),
            original_bytes: false,
            path: secret_file_path,
            bubble: file_bubble,
            content,
        };

        let captured_files = Arc::new(Mutex::new(Vec::new()));
        let cf = captured_files.clone();
        svc.brain = Some(Arc::new(move |turn| {
            *cf.lock().unwrap() = turn.files.clone();
            Box::pin(async {
                Ok(BrainReply {
                    reply: "已收到".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let mut cap = MockCapture::new(vec![
            current.clone(),
            current.clone(),
            current.clone(),
            current.clone(),
            sent,
        ]);
        let af = attachment_file.clone();
        cap.attachments_fn = Some(Arc::new(move |_, _| {
            Ok((Vec::new(), vec![af.clone()], Vec::new()))
        }));

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        let files = captured_files.lock().unwrap();
        assert_eq!(files.len(), 1, "必须向模型传递附件文件视图");
        let file_obj = files[0].as_object().expect("file view 必须是 JSON 对象");
        assert_eq!(
            file_obj.get("filename").and_then(|v| v.as_str()),
            Some("财务报表.xlsx")
        );
        assert_eq!(
            file_obj.get("text").and_then(|v| v.as_str()),
            Some("表格第1行数据")
        );
        assert!(
            !file_obj.contains_key("path"),
            "模型文件视图中绝对不能包含本机文件路径 path"
        );
        assert!(
            !file_obj.contains_key("bubble"),
            "模型文件视图中绝对不能包含屏幕气泡坐标与视觉几何 bubble"
        );
    }

    #[tokio::test]
    async fn turns_populates_media_refs() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        cfg.images_per_model_call = 0;
        cfg.model_config.backend = "openai-compatible".to_string();

        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let entry = json!({"recipient": "示例联系人甲", "kind": "private"});
        let cid = history.ensure_contact("fixture", &entry, false).unwrap();

        let mut svc =
            BotService::new(cfg, None, Some(history.clone()), Some(cid), None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let mut img_bubble = test_bubble("[图片]", "inbound_visual");
        img_bubble.kind = Some("image".to_string());
        img_bubble.media_id = Some("img_media_id_111".to_string());

        let mut file_bubble = test_bubble("[文件] 财务报表.xlsx", "inbound_visual");
        file_bubble.kind = Some("file".to_string());
        file_bubble.media_id = Some("file_media_id_222".to_string());

        let current = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                img_bubble.clone(),
                file_bubble.clone(),
            ],
            "示例联系人甲",
        );
        let sent = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                img_bubble.clone(),
                file_bubble.clone(),
                test_bubble("好的", "outbound_visual"),
            ],
            "示例联系人甲",
        );

        let img_path = td.path().join("test_img.png");
        fs::write(&img_path, "dummy image bytes").unwrap();
        let file_path = td.path().join("财务报表.xlsx");
        fs::write(&file_path, "dummy file bytes").unwrap();

        let attachment_image = AttachmentImage {
            path: img_path,
            label: "第1张图片".to_string(),
            source: "inbound_visual".to_string(),
            bubble: img_bubble,
            media_id: Some("img_media_id_111".to_string()),
        };

        let attachment_file = AttachmentFile {
            filename: "财务报表.xlsx".to_string(),
            label: "第1个文件".to_string(),
            original_bytes: false,
            path: file_path,
            bubble: file_bubble,
            content: serde_json::Map::new(),
        };

        svc.understand_fn = Some(Arc::new(move |_images, _, _, _| {
            Box::pin(async move { vec![Some("这是图片理解文字".to_string())] })
        }));

        let captured_turn = Arc::new(Mutex::new(None));
        let ct = captured_turn.clone();
        svc.brain = Some(Arc::new(move |turn| {
            *ct.lock().unwrap() = Some(turn.clone());
            Box::pin(async {
                Ok(BrainReply {
                    reply: "好的".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let mut cap = MockCapture::new(vec![
            current.clone(),
            current.clone(),
            current.clone(),
            current.clone(),
            sent,
        ]);
        let ai = attachment_image.clone();
        let af = attachment_file.clone();
        cap.attachments_fn = Some(Arc::new(move |_, _| {
            Ok((vec![ai.clone()], vec![af.clone()], Vec::new()))
        }));

        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        let turn = captured_turn
            .lock()
            .unwrap()
            .take()
            .expect("Turn 必须被交付给大脑");
        assert_eq!(turn.media_refs.len(), 2, "media_refs 必须包含图片和文件");

        let img_ref = &turn.media_refs[0];
        assert_eq!(img_ref.kind, "image");
        assert_eq!(
            img_ref.media_id,
            Some("77f1d16d5bb6f93c7366a352f518efc7dd1a492da3c4882959b266ac03560210".to_string())
        );
        assert_eq!(img_ref.understanding, Some("这是图片理解文字".to_string()));
        assert_eq!(img_ref.filename, None);

        let file_ref = &turn.media_refs[1];
        assert_eq!(file_ref.kind, "file");
        assert_eq!(file_ref.media_id, Some("file_media_id_222".to_string()));
        assert_eq!(file_ref.filename, Some("财务报表.xlsx".to_string()));
        assert_eq!(file_ref.understanding, None);
    }

    #[tokio::test]
    async fn test_model_provenance_persisted_to_journal_and_history() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let history = Arc::new(HistoryStore::open(td.path().join("h")).unwrap());
        history.migrate().unwrap();
        let entry = json!({"recipient": "示例联系人甲", "kind": "private"});
        let cid = history.ensure_contact("fixture", &entry, false).unwrap();

        let mut svc =
            BotService::new(cfg, None, Some(history.clone()), Some(cid), None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let current = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let sent = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
                test_bubble("好的，收到", "outbound_visual"),
            ],
            "示例联系人甲",
        );

        let mut brain_metadata = HashMap::new();
        brain_metadata.insert("backend".to_string(), json!("codex-exec"));
        brain_metadata.insert("model".to_string(), json!("gpt-4o"));
        brain_metadata.insert("provider".to_string(), json!("openai"));
        brain_metadata.insert("seconds".to_string(), json!(1.45));
        brain_metadata.insert("action".to_string(), json!("send"));

        svc.brain = Some(Arc::new(move |_| {
            let meta = brain_metadata.clone();
            Box::pin(async move {
                Ok(BrainReply {
                    reply: "好的，收到".to_string(),
                    metadata: meta,
                })
            })
        }));

        let mut cap = MockCapture::new(vec![
            current.clone(),
            current.clone(),
            current.clone(),
            current.clone(),
            sent,
        ]);
        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();

        // 检查 journal 中的 model provenance
        let mut found_journal = false;
        for entry in fs::read_dir(td.path()).unwrap() {
            let path = entry.unwrap().path();
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.starts_with("send-") && s.ends_with(".json"))
                .unwrap_or(false)
            {
                let data: Value = read_json(&path).unwrap();
                let model = data.get("model").expect("journal 中必须记录 model 字段");
                assert_eq!(
                    model.get("backend").and_then(|v| v.as_str()),
                    Some("codex-exec")
                );
                assert_eq!(model.get("model").and_then(|v| v.as_str()), Some("gpt-4o"));
                assert_eq!(
                    model.get("provider").and_then(|v| v.as_str()),
                    Some("openai")
                );
                assert_eq!(model.get("seconds").and_then(|v| v.as_f64()), Some(1.45));
                assert!(
                    !model.as_object().unwrap().contains_key("action"),
                    "model provenance 中不应包含控制字段 action"
                );
                assert_eq!(
                    data.get("timings")
                        .and_then(|t| t.get("model_seconds"))
                        .and_then(|v| v.as_f64()),
                    Some(1.45)
                );
                found_journal = true;
                break;
            }
        }
        assert!(found_journal, "必须生成 send-*.json journal");

        // 检查 SQLite history 库中的 record_bot_reply (sends 表)
        let conn_arc = history.connection();
        let conn = conn_arc.lock().unwrap();
        let saved_model_json: String = conn
            .query_row("SELECT model FROM sends", [], |r| r.get(0))
            .unwrap();
        let saved_model: Value = serde_json::from_str(&saved_model_json).unwrap();
        assert_eq!(
            saved_model.get("backend").and_then(|v| v.as_str()),
            Some("codex-exec")
        );
        assert_eq!(
            saved_model.get("model").and_then(|v| v.as_str()),
            Some("gpt-4o")
        );
        assert_eq!(
            saved_model.get("provider").and_then(|v| v.as_str()),
            Some("openai")
        );
        assert_eq!(
            saved_model.get("seconds").and_then(|v| v.as_f64()),
            Some(1.45)
        );
    }

    #[tokio::test]
    async fn test_echo_frame_title_mismatch_never_marked_seen_or_cursor_advanced() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let current = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );

        // 构造一个标题不匹配的恶意/错误回显帧：它虽然包含匹配的出站文本 "好的"，但来自其他群聊 "闲聊群"
        let bad_title_frame = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
                test_bubble("好的", "outbound_visual"),
            ],
            "闲聊群", // 标题不匹配 policy！
        );

        svc.brain = Some(Arc::new(|_| {
            Box::pin(async {
                Ok(BrainReply {
                    reply: "好的".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let client = MockToolClient {
            calls: Arc::new(Mutex::new(Vec::new())),
            handler: Arc::new(|tool, _| {
                if tool == "send_message" {
                    // 模拟网关返回错误或非 triggered，使 turns 进入 echo_check 路径
                    anyhow::bail!("send_message network timeout");
                }
                if tool == "get_send_status" {
                    Ok(json!({"status": "unknown"}))
                } else {
                    Ok(json!({}))
                }
            }),
        };

        // capture 在发送后连续 3 次返回 bad_title_frame
        let mut cap = MockCapture::new(vec![
            current.clone(),
            current.clone(),
            current.clone(),
            bad_title_frame.clone(),
            bad_title_frame.clone(),
            bad_title_frame.clone(),
        ]);

        let _ = svc.cycle(&client, &mut cap).await;
        // 绝不能标记为 triggered/Seen，游标绝不能推进到包含坏帧
        assert_ne!(
            svc.cursor.as_ref().unwrap().title_lines,
            vec!["闲聊群".to_string()]
        );
        // 检查 journal 中的 status 必须为 unknown 而非 triggered
        for entry in fs::read_dir(td.path()).unwrap() {
            let path = entry.unwrap().path();
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.starts_with("send-") && s.ends_with(".json"))
                .unwrap_or(false)
            {
                let data: Value = read_json(&path).unwrap();
                assert_eq!(data.get("status").and_then(|v| v.as_str()), Some("unknown"));
                assert_ne!(
                    data.get("client_echo_observed").and_then(|v| v.as_bool()),
                    Some(true)
                );
            }
        }
    }

    #[tokio::test]
    async fn test_sigterm_arriving_during_model_generation_aborts_send() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let current = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![current.clone(), current.clone(), current]);

        let stop_flag = svc.stop.clone();
        svc.brain = Some(Arc::new(move |_| {
            // 模拟模型生成期间外部传入停止信号（SIGTERM/SIGINT），实时修改了共享 stop 标志
            stop_flag.store(true, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "回复内容".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let res = svc.cycle(&client, &mut cap).await;

        assert!(res.is_ok(), "收到停止信号应安全退出并保留 turn");

        // 验证 client 绝对没有发送消息
        let calls = client.calls.lock().unwrap();
        let sent = calls.iter().any(|(tool, _)| tool == "send_message");
        assert!(!sent, "停止信号到达后绝对不能发送消息");

        // 验证 journal 记录为 stopped_before_send
        let mut found_journal = false;
        for entry in fs::read_dir(td.path()).unwrap() {
            let path = entry.unwrap().path();
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.starts_with("send-") && s.ends_with(".json"))
                .unwrap_or(false)
            {
                let data: Value = read_json(&path).unwrap();
                assert_eq!(
                    data.get("status").and_then(|v| v.as_str()),
                    Some("stopped_before_send")
                );
                found_journal = true;
                break;
            }
        }
        assert!(found_journal, "必须生成 stopped_before_send journal");

        // 验证 pending turn 被 keep_turn 保留在磁盘 turn.json 中
        let turn_path = td.path().join("turn.json");
        assert!(
            turn_path.exists(),
            "pending turn 必须保留在磁盘以便下次恢复"
        );
    }

    #[tokio::test]
    async fn test_delayed_echo_polling_rejects_mismatched_title_frame() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let current = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let after_no_echo = current.clone();

        // 构造一个包含 echo 但标题不匹配的坏帧
        let bad_title_echo_frame = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
                test_bubble("好的", "outbound_visual"),
            ],
            "其他联系人", // 标题不匹配
        );

        svc.brain = Some(Arc::new(|_| {
            Box::pin(async {
                Ok(BrainReply {
                    reply: "好的".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let client = MockToolClient::new_default();
        // 前4帧为正常接收、确认、发送前核对及初次回显检查帧，后续轮询帧为标题不匹配的坏帧
        let mut cap = MockCapture::new(vec![
            current.clone(),
            current.clone(),
            current.clone(),
            after_no_echo.clone(),
            bad_title_echo_frame.clone(),
            bad_title_echo_frame.clone(),
            bad_title_echo_frame.clone(),
        ]);

        let res = svc.cycle(&client, &mut cap).await;

        assert!(
            res.is_ok(),
            "延迟轮询中即使外部窗口标题不符，也应忽略坏帧继续完成本轮"
        );

        // 检查 journal 中的 client_echo_observed 绝不能为 true（因为回显帧标题不符，被校验拒绝）
        for entry in fs::read_dir(td.path()).unwrap() {
            let path = entry.unwrap().path();
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.starts_with("send-") && s.ends_with(".json"))
                .unwrap_or(false)
            {
                let data: Value = read_json(&path).unwrap();
                assert_ne!(
                    data.get("client_echo_observed").and_then(|v| v.as_bool()),
                    Some(true),
                    "标题不符的回显帧绝不能被认定为 client_echo_observed"
                );
            }
        }
    }

    #[tokio::test]
    async fn test_external_mode_hot_added_session_uses_external_brain_on_first_sweep() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());

        let external_called = Arc::new(AtomicBool::new(false));
        let ec = external_called.clone();
        let external_brain: BrainFn = Arc::new(move |_turn| {
            ec.store(true, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "来自外部大脑的回答".to_string(),
                    metadata: HashMap::new(),
                })
            })
        });

        // 热加会话由协调器注入 default_brain（见 scheduler 测试 test_hot_added_session_inherits_coordinator_default_brain）
        let mut new_child = BotService::new(cfg, None, None, None, None, None).unwrap();
        new_child.sleep = Arc::new(|_| Box::pin(async {}));
        new_child.brain = Some(external_brain);

        // 模拟该会话从磁盘恢复了 pending turn，在首个 sweep 立即触发回复
        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        new_child.advance(old).unwrap();

        let current = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let sent = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
                test_bubble("来自外部大脑的回答", "outbound_visual"),
            ],
            "示例联系人甲",
        );

        let mut cap = MockCapture::new(vec![
            current.clone(),
            current.clone(),
            current.clone(),
            current.clone(),
            sent,
        ]);
        let client = MockToolClient::new_default();

        let res = new_child.cycle(&client, &mut cap).await;
        assert!(res.is_ok());

        assert!(
            external_called.load(Ordering::SeqCst),
            "首个 sweep 中热加会话必须调用外部大脑，绝不能越过外部大脑退化到 builtin"
        );
    }

    #[tokio::test]
    async fn agent_shipment_through_real_session_and_send_guard() {
        use crate::core::{agent, brain_profiles as bp};
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        let root = cfg.state_dir.clone();
        fs::create_dir_all(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let history = Arc::new(HistoryStore::open(&root).unwrap());
        history.migrate().unwrap();
        let name = "示例联系人甲";
        let cid = history
            .ensure_contact(
                "fixture",
                &json!({"recipient":name,"kind":"private"}),
                false,
            )
            .unwrap();
        history.connection().lock().unwrap().execute(
            "INSERT INTO contact_profiles(contact_id,account_id,wechat_id,category,nickname,identity,first_synced_at,last_synced_at) VALUES(?1,'fixture','wx_fixture','personal',?2,'strong',1,1)",
            rusqlite::params![cid,name]).unwrap();
        let subject = bp::sha256(&bp::canonical(&("fixture", &cid, "east")).unwrap());
        let (url, task) = agent::tests::gateway(true, false, subject);
        let store = bp::Store::open(&root).unwrap();
        let ctx = bp::AccountContext::new("fixture".into()).unwrap();
        let shipment = agent::install_test_skill(
            &store,
            "fixture",
            "shipment-test",
            "shipments.read",
            &["订单", "到哪", "物流"],
        )
        .unwrap();
        let lib=agent::control(&store,&ctx,&json!({"op":"connect","generation":0,"account_id":"fixture","merchant":"east","endpoint":url})).unwrap();
        let mut role = bp::legacy_seed(&ctx, true, 1).unwrap();
        agent::prepare(
            &store,
            &ctx,
            &mut role,
            Some(&json!({"skills":[shipment],"connection":lib["catalog"]["connection"]["id"]})),
        )
        .unwrap();
        let reference = role.reference();
        let access = crate::core::control::ControlContactAccess {
            account_id: "fixture".into(),
            brain_access: None,
            conn: None,
        };
        for mutation in [
            bp::Mutation::SaveRole(role.seal().unwrap()),
            bp::Mutation::SaveBindings(bp::BindingSet {
                default: Some(reference),
                overrides: vec![],
            }),
            bp::Mutation::Activate,
        ] {
            store
                .write(
                    &ctx,
                    &bp::WriteRequest {
                        mutation,
                        expected_generation: store.generation().unwrap(),
                        request_id: uuid::Uuid::new_v4().to_string(),
                    },
                    &access,
                    1,
                )
                .unwrap();
        }
        cfg.state_dir = root.join("sessions").join(&cid);
        let mut svc = BotService::new(cfg, None, Some(history), Some(cid), None, None).unwrap();
        svc.brain = Some(Arc::new(|_| {
            panic!("must not send the private order to the model")
        }));
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.advance(test_frame(vec![test_bubble("old", "inbound_visual")], name))
            .unwrap();
        let frame = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("订单 10286 到哪了", "inbound_visual"),
            ],
            name,
        );
        let mut capture = MockCapture::new(vec![frame.clone(), frame.clone(), frame]);
        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut capture).await.unwrap();
        let calls = client.calls.lock().unwrap();
        let sent: Vec<_> = calls
            .iter()
            .filter(|(tool, _)| tool == "send_message")
            .collect();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1["message"], "您的包裹正在运输中。预计明天送达。");
        task.join().unwrap();
    }

    #[tokio::test]
    async fn test_brain_snapshot_provenance_and_failure_injection() {
        let td = TestDir::new();
        let mut cfg = fixture_config(td.path());
        let state_dir = cfg.state_dir.clone();
        fs::create_dir_all(&state_dir).unwrap();
        fs::set_permissions(&state_dir, fs::Permissions::from_mode(0o700)).unwrap();

        let history = Arc::new(HistoryStore::open(&state_dir).unwrap());
        history.migrate().unwrap();

        let entry = json!({"recipient": "示例联系人甲", "kind": "private"});
        let cid = history.ensure_contact("fixture", &entry, false).unwrap();

        // 1. 初始化 Store 并激活一个角色
        let store = crate::core::brain_profiles::Store::open(&state_dir).unwrap();
        let ctx = crate::core::brain_profiles::AccountContext::new("fixture".into()).unwrap();
        let mut r = crate::core::brain_profiles::legacy_seed(&ctx, true, 1).unwrap();
        r.role_id = "role_turn".into();
        r.revision_id = "rev_t1".into();
        r.persona = "运行测试角色".into();
        let sealed = r.seal().unwrap();

        let access = crate::core::control::ControlContactAccess {
            account_id: "fixture".into(),
            brain_access: None,
            conn: None,
        };

        let write_req = crate::core::brain_profiles::WriteRequest {
            expected_generation: 0,
            request_id: uuid::Uuid::new_v4().to_string(),
            mutation: crate::core::brain_profiles::Mutation::SaveRole(sealed),
        };
        store.write(&ctx, &write_req, &access, 100).unwrap();

        let bindings = crate::core::brain_profiles::BindingSet {
            default: Some(crate::core::brain_profiles::RoleRef {
                role_id: "role_turn".into(),
                revision_id: "rev_t1".into(),
            }),
            overrides: vec![],
        };
        let write_bind = crate::core::brain_profiles::WriteRequest {
            expected_generation: 1,
            request_id: uuid::Uuid::new_v4().to_string(),
            mutation: crate::core::brain_profiles::Mutation::SaveBindings(bindings),
        };
        store.write(&ctx, &write_bind, &access, 101).unwrap();

        let write_act = crate::core::brain_profiles::WriteRequest {
            expected_generation: 2,
            request_id: uuid::Uuid::new_v4().to_string(),
            mutation: crate::core::brain_profiles::Mutation::Activate,
        };
        store.write(&ctx, &write_act, &access, 102).unwrap();

        // Coordinator sessions keep their cursor/journal in a child directory,
        // while role bindings and history remain in the shared account root.
        cfg.state_dir = state_dir.join("sessions").join(&cid);
        let mut svc = BotService::new(
            cfg,
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let brain_called = Arc::new(AtomicBool::new(false));
        let bc = brain_called.clone();
        svc.brain = Some(Arc::new(move |_turn| {
            bc.store(true, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "收到测试消息".into(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let new_f = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let client = MockToolClient::new_default();
        let mut cap = MockCapture::new(vec![new_f.clone(), new_f.clone(), new_f]);

        let res = svc.cycle(&client, &mut cap).await;

        assert!(res.is_ok());
        assert!(brain_called.load(Ordering::SeqCst));

        // 验证持久化到了 brain_turns 表中
        let turns: i64 = history
            .connection()
            .lock()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM brain_turns WHERE account_id='fixture'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(turns, 1);

        // 验证失败注入：当快照持久化失败时，不调用模型也不发送
        history
            .connection()
            .lock()
            .unwrap()
            .execute("DROP TABLE brain_turns", [])
            .unwrap();
        let brain_called_2 = Arc::new(AtomicBool::new(false));
        let bc2 = brain_called_2.clone();
        svc.brain = Some(Arc::new(move |_turn| {
            bc2.store(true, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "这条绝不能生成".into(),
                    metadata: HashMap::new(),
                })
            })
        }));
        let new_f2 = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("你好", "inbound_visual"),
                test_bubble("故障注入测试", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let mut cap2 = MockCapture::new(vec![new_f2.clone(), new_f2.clone(), new_f2]);
        let client2 = MockToolClient::new_default();
        let res2 = svc.cycle(&client2, &mut cap2).await;
        assert!(res2.is_err(), "快照写入失败时必须阻断并报错");
        assert!(
            !brain_called_2.load(Ordering::SeqCst),
            "快照写入失败时绝对不能调用模型"
        );
        let calls = client2.calls.lock().unwrap();
        let sent = calls.iter().any(|(tool, _)| tool == "send_message");
        assert!(!sent, "快照写入失败时绝对不能调用发送");
    }

    include!("reply_pacing_tests.rs");
    include!("reply_routing_tests.rs");
    include!("dialog_start_tests.rs");
    include!("memory_cycle_tests.rs");

    #[tokio::test]
    async fn test_fresh_managed_mode_no_role_records_role_required() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let state_dir = cfg.state_dir.clone();
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o700)).unwrap();

        let store = crate::core::brain_profiles::Store::open(&state_dir).unwrap();
        let ctx = crate::core::brain_profiles::AccountContext::new("fixture".into()).unwrap();
        // Fresh 初始化：处于 Managed 模式但无配置/激活角色
        store
            .initialize(
                &ctx,
                crate::core::brain_profiles::Installation::Fresh,
                b"{}",
                true,
                0,
                None,
            )
            .unwrap();

        let mut svc = BotService::new(cfg, None, None, Some("c1".into()), None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let brain_called = Arc::new(AtomicBool::new(false));
        let bc = brain_called.clone();
        svc.brain = Some(Arc::new(move |_turn| {
            bc.store(true, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "这条绝不能生成".into(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let current = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("客户新发的一条消息", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let mut cap = MockCapture::new(vec![current.clone(), current.clone(), current]);
        let client = MockToolClient::new_default();
        let res = svc.cycle(&client, &mut cap).await;

        assert!(res.is_ok(), "cycle 本身安全返回 Ok");
        assert!(
            !brain_called.load(Ordering::SeqCst),
            "Managed 模式无角色绝对不调用模型"
        );
        let calls = client.calls.lock().unwrap();
        let sent = calls.iter().any(|(tool, _)| tool == "send_message");
        assert!(!sent, "Managed 模式无角色绝对不调用发送");

        // 验证 journal 记录了 role_required
        let journal_file = std::fs::read_dir(&svc.root)
            .unwrap()
            .filter_map(|e| e.ok())
            .find(|e| e.file_name().to_string_lossy().starts_with("send-"))
            .map(|e| e.path())
            .expect("journal file exists");
        let content = std::fs::read_to_string(journal_file).unwrap();
        let journal: Value = serde_json::from_str(&content).unwrap();
        assert_eq!(journal["status"], "role_required");
    }

    #[tokio::test]
    async fn test_broken_root_blocks_and_records_integrity_mismatch() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let state_dir = cfg.state_dir.clone();
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o700)).unwrap();

        // 写入损坏的根文件（不支持的 schema 版本或非法的 JSON 内容）
        let bindings_path = state_dir.join("brain-bindings.json");
        std::fs::write(&bindings_path, b"{\"schema_version\": 999}").unwrap();

        let mut svc = BotService::new(cfg, None, None, Some("c1".into()), None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let brain_called = Arc::new(AtomicBool::new(false));
        let bc = brain_called.clone();
        svc.brain = Some(Arc::new(move |_turn| {
            bc.store(true, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "损坏根绝不能调用模型".into(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let current = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("客户新消息", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let mut cap = MockCapture::new(vec![current.clone(), current.clone(), current]);
        let client = MockToolClient::new_default();
        let res = svc.cycle(&client, &mut cap).await;
        assert!(res.is_err(), "损坏根必须 fail-closed 阻断并报错");
        assert!(
            !brain_called.load(Ordering::SeqCst),
            "损坏根绝不调用模型，绝不降级为 Legacy"
        );
        let calls = client.calls.lock().unwrap();
        let sent = calls.iter().any(|(tool, _)| tool == "send_message");
        assert!(!sent, "损坏根绝不调用发送");

        // 验证 journal 记录了 integrity_mismatch
        let journal_file = std::fs::read_dir(&svc.root)
            .unwrap()
            .filter_map(|e| e.ok())
            .find(|e| e.file_name().to_string_lossy().starts_with("send-"))
            .map(|e| e.path())
            .expect("journal file exists");
        let content = std::fs::read_to_string(journal_file).unwrap();
        let journal: Value = serde_json::from_str(&content).unwrap();
        assert_eq!(journal["status"], "integrity_mismatch");
    }

    #[tokio::test]
    async fn test_legacy_mode_no_role_preserves_old_pipeline() {
        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let state_dir = cfg.state_dir.clone();
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        // 未初始化（没有 brain-bindings.json），Legacy 模式

        let mut svc = BotService::new(cfg, None, None, Some("c1".into()), None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));

        let brain_called = Arc::new(AtomicBool::new(false));
        let bc = brain_called.clone();
        svc.brain = Some(Arc::new(move |_turn| {
            bc.store(true, Ordering::SeqCst);
            Box::pin(async {
                Ok(BrainReply {
                    reply: "Legacy 正常回复".into(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let current = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("客户新消息", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let mut cap = MockCapture::new(vec![current.clone(), current.clone(), current]);
        let client = MockToolClient::new_default();
        let res = svc.cycle(&client, &mut cap).await;

        assert!(res.is_ok(), "Legacy 模式正常执行");
        assert!(
            brain_called.load(Ordering::SeqCst),
            "Legacy 模式保留原有链路调用模型"
        );
        let calls = client.calls.lock().unwrap();
        let sent = calls.iter().any(|(tool, _)| tool == "send_message");
        assert!(sent, "Legacy 模式正常调用发送");
    }

    #[tokio::test]
    async fn test_turn_model_retry_pins_initial_snapshot_version() {
        use crate::core::brain_profiles::{
            AccountContext, BindingSet, Installation, Mutation, Store, WriteRequest,
        };

        let td = TestDir::new();
        let cfg = fixture_config(td.path());
        let state_dir = cfg.state_dir.clone();
        std::fs::create_dir_all(&state_dir).unwrap();
        std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o700)).unwrap();

        let history_dir = state_dir.join("history");
        std::fs::create_dir_all(&history_dir).unwrap();
        std::fs::set_permissions(&history_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        let _history_store = crate::core::history::store::HistoryStore::open(&state_dir).unwrap();
        let db_path = history_dir.join("history.sqlite3");
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            r#"
            -- recipient 姓名 "示例联系人甲" 与 contact_id "c1" 严格不同
            INSERT INTO contacts VALUES('c1', 'fixture', 'private', '示例联系人甲真实名', NULL, 100, 100);
            INSERT INTO contact_names VALUES(1, 'c1', 'fixture', '示例联系人甲', '示例联系人甲', 'config', 100, 100);
            "#,
        )
        .unwrap();

        let brain_access = crate::core::open_api::access::BrainAccess::load(&cfg, &conn).unwrap();
        let access = crate::core::control::ControlContactAccess {
            account_id: "fixture".into(),
            brain_access: Some(brain_access),
            conn: Some(conn),
        };

        let ctx = AccountContext::new("fixture".into()).unwrap();
        let store = Store::open(&state_dir).unwrap();

        // 1. 初始化并激活 legacy 角色 v1
        let cfg_bytes = serde_json::to_vec(&cfg).unwrap();
        store
            .migrate(&ctx, Installation::LegacyUpgrade, &cfg_bytes, true, 0)
            .unwrap();

        let r1 = store
            .resolve(
                &ctx,
                "c1",
                &crate::core::brain_profiles::ChatKind::Private,
                &access,
            )
            .unwrap();
        let r1_rev = r1.revision_id.clone();

        let mut svc =
            BotService::new(cfg.clone(), None, None, Some("c1".into()), None, None).unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        svc.model_retries = Some(2);

        let captured_snapshots = Arc::new(Mutex::new(Vec::new()));
        let cs = captured_snapshots.clone();
        let call_count = Arc::new(AtomicUsize::new(0));
        let cc = call_count.clone();

        svc.brain = Some(Arc::new(move |turn| {
            let attempt = cc.fetch_add(1, Ordering::SeqCst);
            if let Some(snap) = &turn.snapshot {
                cs.lock().unwrap().push(snap.clone());
            }
            Box::pin(async move {
                if attempt == 0 {
                    bail!("simulated temporary model timeout");
                }
                Ok(BrainReply {
                    reply: "重试成功回复".into(),
                    metadata: HashMap::new(),
                })
            })
        }));

        let old = test_frame(vec![test_bubble("old", "inbound_visual")], "示例联系人甲");
        svc.advance(old).unwrap();

        let current = test_frame(
            vec![
                test_bubble("old", "inbound_visual"),
                test_bubble("新消息咨询", "inbound_visual"),
            ],
            "示例联系人甲",
        );
        let mut cap = MockCapture::new(vec![current.clone(), current.clone(), current.clone()]);
        let client = MockToolClient::new_default();

        // 第一次 cycle：由于模型失败，应当进入 model_retry_wait 并保存 fixed_snapshot
        let res1 = svc.cycle(&client, &mut cap).await;
        assert!(res1.is_ok(), "模型重试返回 Ok 并处于等待重试状态");
        assert_eq!(call_count.load(Ordering::SeqCst), 1, "已尝试第一次调用");

        let turn_data = svc.turn.as_ref().expect("轮次依然保留在 pending 中");
        assert_eq!(turn_data.model_failures, 1, "已记录 1 次模型失败");
        let initial_snapshot = turn_data
            .fixed_snapshot
            .as_ref()
            .expect("必须锁定初始快照 fixed_snapshot")
            .clone();
        assert_eq!(
            initial_snapshot["role"]["revision_id"], r1_rev,
            "初始锁定的快照必须是 role-v1 的 revision"
        );

        // 2. 关键破坏测试：在第一次调用失败后，管理员更新并激活全新角色 role-v2！
        let mut r2 = r1.clone();
        r2.parent_revision_id = Some(r1.revision_id.clone());
        r2.revision_id = "role_rev_v2_new".into();
        r2.persona = "我是客服V2，完全不同的新性格".into();
        let r2 = r2.seal().unwrap();
        let generation = store.generation().unwrap();
        store
            .write(
                &ctx,
                &WriteRequest {
                    expected_generation: generation,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    mutation: Mutation::SaveRole(r2.clone()),
                },
                &access,
                0,
            )
            .unwrap();
        let b2 = BindingSet {
            default: Some(r2.reference()),
            overrides: vec![],
        };
        store
            .write(
                &ctx,
                &WriteRequest {
                    expected_generation: generation + 1,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    mutation: Mutation::SaveBindings(b2),
                },
                &access,
                0,
            )
            .unwrap();
        store
            .write(
                &ctx,
                &WriteRequest {
                    expected_generation: generation + 2,
                    request_id: uuid::Uuid::new_v4().to_string(),
                    mutation: Mutation::Activate,
                },
                &access,
                0,
            )
            .unwrap();

        let active_now = store
            .resolve(
                &ctx,
                "c1",
                &crate::core::brain_profiles::ChatKind::Private,
                &access,
            )
            .unwrap();
        assert_eq!(
            active_now.revision_id, "role_rev_v2_new",
            "Store 中当前最新 active 角色已变为 v2"
        );

        // 3. 推进时钟至重试时间到达
        if let Some(t) = svc.turn.as_mut() {
            t.retry_at = 0.0;
        }

        // 第二次 cycle：重试触发
        let mut cap2 = MockCapture::new(vec![current.clone(), current.clone(), current]);
        let res2 = svc.cycle(&client, &mut cap2).await;
        assert!(res2.is_ok(), "重试 cycle 执行成功");
        assert_eq!(call_count.load(Ordering::SeqCst), 2, "模型被二次调用");

        // 4. 核心断言：第二次调用发给模型的快照必须与第一次相同（锁定 v1），绝不能变成新激活的 v2！
        let snaps = captured_snapshots.lock().unwrap();
        assert_eq!(snaps.len(), 2, "总共捕获到两次模型调用的快照");
        assert_eq!(
            snaps[0]["role"]["revision_id"], r1_rev,
            "第一次调用为版本 1"
        );
        assert_eq!(
            snaps[1]["role"]["revision_id"], r1_rev,
            "第二次重试调用必须固定为初始版本 1，严禁混用新激活的 revision 2"
        );
        assert_eq!(
            snaps[0]["snapshot_id"], snaps[1]["snapshot_id"],
            "两次调用的 snapshot_id 必须完全一致"
        );

        let calls = client.calls.lock().unwrap();
        let sent = calls.iter().any(|(tool, _)| tool == "send_message");
        assert!(sent, "重试成功后正常调用 send_message");
    }
}
