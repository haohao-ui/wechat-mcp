//! Evidence for the beginning of a private conversation after a clear or first visit.
//! Titles, authorization, handoff and delivery checks still belong to BotService.
use super::{BotService, Bubble, Frame, fingerprint};
use crate::core::{policy::clock_minutes, scheduler::shows_last_seen};

pub(crate) struct UnreadHint {
    at: f64,
    preview: Option<String>,
    time: Option<String>,
}

fn label(b: &Bubble) -> Option<&str> {
    b.extra
        .get("time_label")?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn minute_at(label: &str, captured_ms: i64) -> Option<i64> {
    let minutes = i64::from(clock_minutes(&label.replace('：', ":"))?);
    let seconds: libc::time_t = (captured_ms / 1000).try_into().ok()?;
    // WeChat renders local wall time, not UTC. A plain separator is for today.
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&seconds, &mut local) }.is_null() {
        return None;
    }
    let now = i64::from(local.tm_hour) * 60 + i64::from(local.tm_min);
    (minutes <= now).then_some(captured_ms / 60_000 - now + minutes)
}

pub(super) fn same_view(a: &Frame, b: &Frame) -> bool {
    a.window_id == b.window_id
        && a.profile == b.profile
        && a.scale == b.scale
        && a.observed_title == b.observed_title
        && a.title_lines == b.title_lines
        && a.bubbles.len() == b.bubbles.len()
        && a.bubbles
            .iter()
            .zip(&b.bubbles)
            .all(|(x, y)| fingerprint(x) == fingerprint(y) && label(x) == label(y))
}

pub(super) fn arrivals(frame: &Frame, start: usize) -> Vec<Bubble> {
    frame.bubbles[start..]
        .iter()
        .filter(|b| b.kind.as_deref() != Some("voice_transcript"))
        .cloned()
        .collect()
}

impl BotService {
    pub(crate) fn note_unread(&mut self, at: f64, preview: Option<String>, time: Option<String>) {
        self.unread_hint = Some(UnreadHint { at, preview, time });
    }

    pub(super) fn dialog_start(&self, frame: &Frame, old: Option<&Frame>) -> Option<usize> {
        let at = frame.captured_at_ms?;
        let last = frame.bubbles.last()?;
        if last.direction != "inbound_visual" || self.group || self.admin_paused() {
            return None;
        }
        let hint = self.unread_hint.as_ref().filter(|h| {
            let age = at as f64 / 1000.0 - h.at;
            (-2.0..=120.0).contains(&age)
        });
        let from = if let Some(old) = old {
            let prev = old.captured_at_ms?;
            if prev >= at {
                return None;
            }
            prev / 60_000
        } else {
            // First visit: never infer unread state from the visible text alone.
            (hint?.at as i64 / 60) - 2
        };
        let tail = frame
            .bubbles
            .iter()
            .rposition(|b| b.direction != "inbound_visual")
            .map_or(0, |i| i + 1);
        let incoming = &frame.bubbles[tail..];
        // Only take a contiguous suffix with a current time separator.
        let mut start = None;
        for (i, bubble) in incoming.iter().enumerate() {
            let Some(stamp) = label(bubble) else { continue };
            if minute_at(stamp, at).is_some_and(|m| m >= from) {
                start.get_or_insert(tail + i);
            } else {
                start = None;
            }
        }
        if let Some(index) = start {
            // A previously visible occurrence in this very minute is not proof
            // of a new message just because an earlier page was scrolled away.
            if let Some(old) = old {
                let head = &frame.bubbles[index];
                if old
                    .bubbles
                    .iter()
                    .any(|b| label(b) == label(head) && fingerprint(b) == fingerprint(head))
                {
                    return None;
                }
            }
            return Some(index);
        }
        // If the separator is absent, require an independent fresh list preview.
        // It can only identify the last bubble, never the rest of the viewport.
        let hint = hint?;
        if incoming.iter().any(|b| label(b).is_some())
            || minute_at(hint.time.as_deref()?, at)? < from
            || !shows_last_seen(hint.preview.as_deref()?, incoming)
        {
            return None;
        }
        Some(frame.bubbles.len() - 1)
    }
}
