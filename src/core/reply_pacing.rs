//! Per-conversation deadlines. Only the coordinator touches the desktop.
use super::{
    BotService, BrainReply, Bubble, Frame, RETRY_STEPS, TurnData, echo_matches, new_bubbles,
    read_json, reconcile,
};
use anyhow::Result;
use serde_json::{Value, json};
use std::path::Path;

pub(super) fn retry_delay(previous: usize) -> f64 {
    RETRY_STEPS.get(previous).copied().unwrap_or(30.)
}

pub(super) fn counts_for_limit(j: &Value) -> bool {
    // Ambiguous dispatch is reserved as a possible send, never free to replay.
    matches!(
        j["status"].as_str(),
        Some("triggered" | "attempting" | "unknown")
    ) || j["client_echo_observed"] == true
        || j["durable_status"]["status"] == "triggered"
}

pub(super) fn definitely_unsent(receipt: &Value, result: Option<&Value>) -> bool {
    // A transport error string alone does not establish whether Return was pressed.
    if result.is_some_and(|v| v["status"] == "triggered" || v["delivery"] == "triggered")
        || receipt["status"] == "triggered"
        || receipt["delivery"] == "triggered"
    {
        return false;
    }
    receipt["delivery"] == "not_sent" || receipt["status"] == "not_sent"
}

const ECHO_WINDOW_SECONDS: f64 = 20.;
const DEPARTURE_CHECK_SECONDS: f64 = 2.;

pub(super) struct EchoCheck {
    key: String,
    next: f64,
    expires: f64,
}

impl BotService {
    pub(super) fn quiet_seconds(&self, turn: &TurnData) -> f64 {
        let configured = self.config.turn_quiet_seconds as f64;
        if self.model_pool.is_none()
            || self.group
            || turn
                .bubbles
                .iter()
                .any(|b| b.kind.as_deref().unwrap_or("text") != "text")
        {
            return configured;
        }
        if turn.frame.window_id.is_some() && self.config.capture_backend == "native" {
            // A quoted head is independent of its tail. Do not extend its
            // wait for every following bubble.
            return configured.min(if turn.bubbles.len() > 1 { 0.30 } else { 0.85 });
        }
        // Keep an explicitly shorter wait. Each additional bubble extends the
        // quiet period, bounded by the operator's ceiling and turn_max_seconds.
        configured.min(1.5 + 0.5 * turn.bubbles.len().saturating_sub(1) as f64)
    }

    pub(crate) fn next_turn_in(&self) -> Option<f64> {
        let turn = self.turn.as_ref()?;
        if self.paused
            || self.upload_pending
            || self
                .generation
                .as_ref()
                .is_some_and(|g| !g.task.is_finished())
        {
            return None;
        }
        let at = (turn.last_inbound_at + self.quiet_seconds(turn))
            .min(turn.opened_at + self.config.turn_max_seconds as f64)
            .max(turn.retry_at);
        let remaining = at - (self.clock)();
        (remaining > 0.).then_some(remaining)
    }

    pub(crate) fn waiting_offscreen(&self) -> bool {
        self.model_pool.is_some()
            && (self
                .generation
                .as_ref()
                .is_some_and(|job| !job.task.is_finished())
                || self.next_turn_in().is_some())
    }

    pub(super) fn defer_unsent(
        &mut self,
        turn: &TurnData,
        path: &Path,
        j: &mut Value,
        receipt: Value,
        error: Option<String>,
    ) -> Result<()> {
        let failures = j["send_failures"].as_u64().unwrap_or_default();
        let mut retry = turn.clone();
        retry.retry_at = (self.clock)() + retry_delay(failures as usize);
        j["status"] = json!("not_sent");
        j["delivery"] = json!("not_sent");
        j["durable_status"] = receipt;
        j["send_failures"] = json!(failures.saturating_add(1));
        j["retry_at"] = json!(retry.retry_at);
        j["error"] = json!(error.map(|e| e.chars().take(400).collect::<String>()));
        self.write_journal(path, j)?;
        let details = json!({"retry_at":retry.retry_at,"attempt":failures+1});
        self.keep_turn(retry)?;
        self.health("waiting_for_turn", details.as_object().unwrap().clone())
    }

    pub(super) fn retry_reply(
        &self,
        j: &Value,
        key: &str,
        incoming: &[Bubble],
    ) -> Result<Option<BrainReply>> {
        if self.model_pool.is_none()
            || j["status"] != "not_sent"
            || j["delivery"] != "not_sent"
            || !definitely_unsent(&j["durable_status"], None)
            || j["idempotency_key"] != key
            || j["account_id"] != self.account
            || j["recipient"] != self.recipient
            || j["input"] != serde_json::to_value(incoming)?
            || counts_for_limit(j)
        {
            return Ok(None);
        }
        let Some(text) = j["reply"].as_str() else {
            return Ok(None);
        };
        Ok(Some(BrainReply {
            reply: text.into(),
            metadata: serde_json::from_value(j["model"].clone())?,
        }))
    }

    pub(in crate::core) fn watch_echo(&mut self, key: &str, at: f64) {
        self.echo_checks.push(EchoCheck {
            key: key.to_owned(),
            next: at + 0.12,
            expires: at + ECHO_WINDOW_SECONDS,
        });
    }
    pub(crate) fn next_check_in(&self) -> Option<f64> {
        let now = (self.clock)();
        self.echo_checks
            .iter()
            .filter(|e| e.expires > now && e.next > now)
            .map(|e| e.next - now)
            .chain(self.next_turn_in())
            .chain(
                (!self.paused
                    && self
                        .generation
                        .as_ref()
                        .is_some_and(|g| g.task.is_finished())
                    && self
                        .turn
                        .as_ref()
                        .is_some_and(|t| t.retry_at <= now && t.frame.window_id.is_some()))
                .then_some(0.05),
            )
            .reduce(f64::min)
    }

    pub(crate) fn echo_due(&self) -> bool {
        let now = (self.clock)();
        self.echo_checks
            .iter()
            .any(|e| e.next <= now && now < e.expires)
    }

    // Return true only if a new inbound was seen while leaving. Do not
    // advance the cursor here: the normal visit owns message ingestion.
    pub(in crate::core) async fn check_departing_echo(
        &mut self,
        capture: &mut impl super::Capture,
    ) -> Result<bool> {
        let now = (self.clock)();
        if !self.echo_checks.iter().any(|e| {
            (0.0..=DEPARTURE_CHECK_SECONDS).contains(&(now - (e.expires - ECHO_WINDOW_SECONDS)))
        }) || self.group
            || self.paused
            || self.gap.is_some()
            || !self.target_allowed()
            || self.admin_paused()
            || self.handoff_active()
        {
            return Ok(false);
        }
        let Some(old) = self.cursor.as_ref().filter(|f| f.window_id.is_some()) else {
            return Ok(false);
        };
        let frame = capture.frame().await?;
        if frame.window_id != old.window_id
            || frame.profile != old.profile
            || self.policy.check_frame(&frame).is_err()
        {
            return Ok(false);
        }
        let Ok(fresh) = new_bubbles(&old.bubbles, &reconcile(&old.bubbles, &frame.bubbles)) else {
            return Ok(false);
        };
        if fresh.iter().any(|b| b.direction == "inbound_visual") {
            return Ok(true);
        }
        if !fresh.is_empty()
            && fresh.iter().all(|b| {
                b.direction == "outbound_visual" && b.kind.as_deref().unwrap_or("text") == "text"
            })
            && self.record(&frame, capture).await?
        {
            self.observe_echoes(&frame)?;
            if self.echo_checks.is_empty() && self.turn.is_none() {
                self.health("watching", Default::default())?;
            }
        }
        Ok(false)
    }

    pub(super) fn observe_echoes(&mut self, frame: &Frame) -> Result<()> {
        if self.echo_checks.is_empty() {
            return Ok(());
        }
        let now = (self.clock)();
        let mut fresh = self
            .cursor
            .as_ref()
            .and_then(|old| {
                new_bubbles(&old.bubbles, &reconcile(&old.bubbles, &frame.bubbles)).ok()
            })
            .unwrap_or_default();
        let mut keep = Vec::new();
        for mut e in std::mem::take(&mut self.echo_checks) {
            let path = self.root.join(format!("send-{}.json", e.key));
            let mut j: Value = read_json(&path)?;
            if j["idempotency_key"] != e.key
                || j["recipient"] != self.recipient
                || j["account_id"] != self.account
                || !matches!(j["status"].as_str(), Some("triggered" | "unknown"))
            {
                continue;
            }
            let paired = if let Some(h) = &self.history {
                h.send(&e.key)?.is_some_and(|s| {
                    s["echo_observed"] == true
                        && s["contact_id"].as_str() == self.contact_id.as_deref()
                })
            } else {
                false
            };
            let matched = fresh.iter().position(|b| {
                b.direction == "outbound_visual"
                    && j["reply"]
                        .as_str()
                        .is_some_and(|text| echo_matches(&b.text, text))
            });
            if let Some(index) = matched {
                fresh.remove(index);
            }
            if paired || matched.is_some() {
                let unknown = j["status"] == "unknown";
                j["status"] = json!("triggered");
                j["client_echo_observed"] = json!(true);
                self.write_journal(&path, &j)?;
                if let (Some(h), Some(cid)) = (&self.history, &self.contact_id) {
                    if unknown {
                        h.confirm_late_echo(cid, &e.key)?;
                    }
                    if j.get("fixed_snapshot").is_some() {
                        let exec = json!({"phase":"triggered","delivery":"unknown","echo_observed":true,"updated_at":now});
                        h.update_brain_turn_execution(&self.account, &e.key, &exec)?;
                    }
                }
            } else if now < e.expires {
                e.next = now + 2.;
                keep.push(e);
            }
        }
        self.echo_checks = keep;
        Ok(())
    }
}

impl EchoCheck {
    pub(super) fn restore(j: &Value, path: &Path) -> Option<Self> {
        if !matches!(j["status"].as_str(), Some("triggered" | "unknown"))
            || j["client_echo_observed"] == true
        {
            return None;
        }
        let key = j["idempotency_key"].as_str()?;
        let expires = j["attempted_at"].as_f64()? + ECHO_WINDOW_SECONDS;
        let now = crate::core::history::store::now_ms() as f64 / 1000.;
        if expires <= now || path.file_name()?.to_str()? != format!("send-{key}.json") {
            return None;
        }
        Some(Self {
            key: key.into(),
            next: now,
            expires,
        })
    }
}
