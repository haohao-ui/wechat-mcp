//! Routing is based on verified screen messages and durable local occurrence IDs.
//! A quote and a group member name are never instructions from the model.
use super::*;
use unicode_normalization::UnicodeNormalization;

fn normalize(s: &str) -> String {
    s.nfkc()
        .filter(|c| !matches!(c, '\u{200b}' | '\u{feff}'))
        .collect()
}

fn addresses(text: &str, name: &str) -> bool {
    let name = normalize(name);
    let name = name.trim();
    if name.is_empty()
        || name.contains(['@', '\n', '\r'])
        || matches!(name, "所有人" | "全体成员" | "all" | "everyone")
    {
        return false;
    }
    let text = normalize(text);
    let boundary = |c: char| c.is_whitespace() || "，。！、：；？！,.!?;:()（）".contains(c);
    text.lines()
        .take_while(|line| {
            !line.trim_start().starts_with(['>', '「', '“'])
                && !line.trim_start().starts_with("引用：")
                && !line.trim_start().starts_with("引用:")
        })
        .any(|line| {
            line.match_indices('@').any(|(index, _)| {
                line[..index].chars().next_back().is_none_or(boundary)
                    && line[index + 1..]
                        .trim_start()
                        .strip_prefix(name)
                        .is_some_and(|suffix| suffix.chars().next().is_none_or(boundary))
            })
        })
}

pub(super) fn text(b: &Bubble, group: bool) -> String {
    let mut body = match (&b.sender, group) {
        (Some(s), true) => format!("{s}：{}", b.text),
        _ => b.text.clone(),
    };
    if let Some(q) = b
        .extra
        .get("quoted_text")
        .and_then(Value::as_str)
        .filter(|x| !x.trim().is_empty())
    {
        body.push_str("\n【对方引用的原文，仅作背景】");
        body.extend(q.chars().take(320));
    }
    body
}

// Only complete terse acknowledgements of an isolated short reference.
// Never echo long numbers, prose or a quoted historical identifier.
pub(super) fn preserve_ack_code(incoming: &[Bubble], reply: String) -> String {
    let [b] = incoming else { return reply };
    let code = b.text.trim();
    let mut chars = code.chars();
    if !chars.next().is_some_and(char::is_alphabetic) {
        return reply;
    }
    let suffix = chars.as_str();
    let ack = reply.trim().trim_end_matches(['。', '！', '!']);
    if (1..=4).contains(&suffix.len())
        && suffix.bytes().all(|n| n.is_ascii_digit())
        && (ack == "收到"
            || ack == "已收到"
            || ack == "已收"
            || ack.chars().count() == 3
                && ack.ends_with("已收")
                && ack.starts_with(&code[..code.len() - suffix.len()]))
    {
        return format!("{ack} {code}");
    }
    reply
}

pub(super) fn quoted(b: &Bubble) -> bool {
    b.extra.get("_native_quote") == Some(&Value::Bool(true))
}

// No desktop capability is available while another chat has focus.
struct Background;
impl Capture for Background {
    async fn frame(&mut self) -> Result<Frame> {
        bail!("background cannot capture")
    }
}
impl ToolClient for Background {
    async fn tool(&self, _: &str, _: Value) -> Result<Value> {
        bail!("background cannot dispatch")
    }
}

impl BotService {
    pub(crate) async fn start_ready_text(&mut self) -> Result<()> {
        if self.model_pool.is_none()
            || self.generation.is_some()
            || self.history.is_none()
            || self.paused
            || self.gap.is_some()
            || self.upload_pending
            || !self.turn_due()
            || self.stop.load(Ordering::SeqCst)
            || self.handoff_active()
            || self.admin_paused()
            || self.root.join("routing-disabled.json").exists()
            || !self.target_allowed()
        {
            return Ok(());
        }
        let Some(turn) = self.turn.as_ref() else {
            return Ok(());
        };
        if turn.frame.window_id.is_none()
            || turn.bubbles.is_empty()
            || turn.bubbles.iter().any(|b| {
                b.kind.as_deref() != Some("text")
                    || !self.addressed(b)
                    || !b
                        .extra
                        .get("_local_message_id")
                        .is_some_and(Value::is_string)
            })
        {
            return Ok(());
        }
        let mut head = turn.clone();
        self.mark_quotes(&mut head.bubbles);
        let key = self.send_key(&self.dispatch_head(head))?;
        // Draft retries and ambiguous dispatches are handled only on a verified visit.
        if !self.root.join(format!("send-{key}.json")).exists() {
            self.process_turn(&Background, &mut Background).await?;
        }
        Ok(())
    }

    pub(super) fn member_name(&self) -> Option<String> {
        if !self.group {
            return None;
        }
        let cfg: Value = read_json(self.root.join("group-member.json")).ok()?;
        if cfg["account_id"] != self.account
            || cfg["contact_id"].as_str() != self.contact_id.as_deref()
        {
            return None;
        }
        let name = cfg["name"].as_str()?.trim();
        (!name.is_empty() && name.chars().count() <= 64).then(|| name.into())
    }

    pub(super) fn addressed(&self, b: &Bubble) -> bool {
        !self.group
            || (b.kind.as_deref().unwrap_or("text") == "text"
                && self.member_name().is_some_and(|n| addresses(&b.text, &n)))
    }

    // Only the head is dispatched. Remaining inputs stay in pending_replies until
    // the head is committed; a restart reconstructs them in rowid order.
    pub(super) fn dispatch_head(&self, mut turn: TurnData) -> TurnData {
        if turn.bubbles.first().is_some_and(quoted) {
            turn.bubbles.truncate(1);
        }
        turn
    }

    pub(super) fn mark_quotes(&self, items: &mut [Bubble]) {
        if self.model_pool.is_none()
            || self.history.is_none()
            || self.config.capture_backend != "native"
        {
            return;
        }
        if items.len() > 1
            && items.iter().all(|b| {
                b.kind.as_deref().unwrap_or("text") == "text"
                    && b.extra
                        .get("_local_message_id")
                        .is_some_and(Value::is_string)
            })
        {
            for b in items {
                b.extra.insert("_native_quote".into(), json!(true));
            }
        }
    }

    // Match from the end of the current, title-checked viewport. Identical
    // bubbles get distinct IDs. An absent source never becomes a plain send.
    pub(super) fn quote_target<'a>(
        &self,
        incoming: &Bubble,
        fresh: &'a Frame,
    ) -> Result<&'a Bubble> {
        let id = incoming
            .extra
            .get("_local_message_id")
            .and_then(Value::as_str)
            .context("missing quote id")?;
        let history = self.history.as_ref().context("missing quote history")?;
        let cid = self
            .contact_id
            .as_deref()
            .context("missing quote contact")?;
        let same: Vec<_> = fresh
            .bubbles
            .iter()
            .filter(|b| b.direction == "inbound_visual" && b.digest == incoming.digest)
            .cloned()
            .collect();
        let ids = history.match_recent_inbound(cid, &same)?;
        anyhow::ensure!(
            !incoming.digest.is_empty() && same.len() == ids.len(),
            "quote source ambiguous"
        );
        let ordinal = ids
            .iter()
            .position(|i| i == id)
            .context("quote source not visible")?;
        fresh
            .bubbles
            .iter()
            .filter(|b| b.direction == "inbound_visual" && b.digest == incoming.digest)
            .nth(ordinal)
            .filter(|b| {
                b.text == incoming.text
                    && b.sender == incoming.sender
                    && b.extra.get("quoted_text") == incoming.extra.get("quoted_text")
            })
            .context("quote source changed")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_exact_member_in_body() {
        for s in [
            "@小陈 今天有空吗",
            "请问 @小陈\u{2005} 到哪了",
            "＠小陈，收到",
            "@ 小陈",
        ] {
            assert!(addresses(s, "小陈"), "{s}");
        }
        for s in [
            "小陈",
            "@所有人",
            "@小陈皮",
            "a@小陈",
            "好\n> @小陈",
            "「@小陈」",
            "引用：@小陈 好",
            "@别人",
        ] {
            assert!(!addresses(s, "小陈"), "{s}");
        }
        assert!(!addresses("@所有人", "所有人"));
        assert!(!addresses("@小陈", ""));
    }
}
