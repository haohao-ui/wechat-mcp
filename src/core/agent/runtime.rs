use super::*;
use crate::brain::{BrainReply, Turn};
use crate::core::{
    config::{BotConfig, BrainMode},
    control::ControlContactAccess,
    open_api::access::BrainAccess,
};
use std::path::Path;

fn private_op(op: &str) -> bool {
    matches!(op, "orders.read" | "shipments.read")
}
fn choose<'a>(
    cat: &'a Catalog,
    p: &Pins,
    text: &str,
    group: bool,
    knowledge: bool,
) -> Result<Option<&'a Skill>> {
    let text = text.to_lowercase();
    let matches = |s: &Skill| {
        if web::is_web(&s.operation) {
            return web::argument(s, &text).is_some();
        }
        if s.operation == "calc" {
            return basic::argument(s, &text).is_some();
        }
        s.triggers.iter().any(|t| text.contains(t))
    };
    if ["退款", "改地址", "改收件", "删单", "cancel order", "refund"]
        .iter()
        .any(|t| text.contains(t))
    {
        return Err(Error("manual_only"));
    }
    let builtin = [
        "human-handoff",
        "track-shipment",
        "return-guide",
        "order-status",
    ]
    .into_iter()
    .find_map(|name| cat.skills.iter().find(|s| s.name == name && matches(s)));
    let selected = if let Some(s) = builtin {
        require(p.skills.contains(&s.digest), "skill_not_enabled")?;
        Some(s)
    } else {
        let mut candidates = cat
            .skills
            .iter()
            .filter(|s| p.skills.contains(&s.digest) && matches(s));
        let first = candidates.next();
        require(candidates.next().is_none(), "ambiguous")?;
        first
    };
    if let Some(s) = selected {
        require(!group, "private_only")?;
        cat.check(
            &Pins {
                skills: vec![s.digest.clone()],
                connection: p.connection.clone(),
            },
            knowledge,
        )?;
    }
    Ok(selected)
}
fn order_number(text: &str) -> Result<&str> {
    let mut ids = text
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
        .filter(|s| s.bytes().any(|b| b.is_ascii_digit()));
    let order = ids.next().ok_or(Error("order_required"))?;
    require(
        (4..=40).contains(&order.len()) && ids.next().is_none(),
        "order_required",
    )?;
    Ok(order)
}
pub(super) fn preview(
    cat: &Catalog,
    p: &Pins,
    r: Option<&RoleRevision>,
    text: &str,
    group: bool,
) -> Result<Value> {
    require(
        !text.trim().is_empty() && text.len() <= 4096 && p.skills.len() <= 32,
        "invalid_arguments",
    )?;
    let choice = choose(
        cat,
        p,
        text,
        group,
        r.is_some_and(|v| !v.knowledge_refs.is_empty()),
    );
    let s = match choice {
        Ok(Some(s)) => s,
        Ok(None) => return Ok(json!({"state":"normal"})),
        Err(e) => return Ok(json!({"state":e.0})),
    };
    let mut result =
        json!({"name":s.name,"version":s.version,"operation":s.operation,"state":"matched"});
    if private_op(&s.operation) {
        if order_number(text) != Ok("10286") {
            result["state"] = json!("identity_unverified");
        } else {
            result["state"] = json!("simulated");
            result["reply"] = json!(connector::render(
                &s.operation,
                &json!({"status":if s.operation=="shipments.read"{"in_transit"}else{"shipped"},"eta_days":1})
            )?);
        }
    } else if s.operation == "instructions" {
        result["instructions"] = json!(s.instructions());
    } else if s.operation == "calc" {
        result["reply"] = json!(basic::calculator_reply(s, text));
    } else if s.operation == "datetime" {
        result["reply"] = json!(basic::datetime_reply());
    }
    Ok(result)
}

fn strong(root: &Path, account: &str, cid: &str) -> bool {
    let Ok(conn) = rusqlite::Connection::open_with_flags(
        root.join("history/history.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    ) else {
        return false;
    };
    conn.query_row("SELECT 1 FROM contact_profiles WHERE account_id=?1 AND contact_id=?2 AND identity='strong' AND removed_at IS NULL AND length(wechat_id)>0",[account,cid],|_|Ok(())).is_ok()
}
fn current(
    root: &Path,
    cfg: &BotConfig,
    account: &str,
    cid: &str,
    recipient: &str,
    trace: &Value,
) -> Result<()> {
    require(
        cfg.brain.mode == BrainMode::Builtin && !cid.is_empty(),
        "revoked",
    )?;
    let store = Store::open(root)?;
    let ctx = AccountContext::new(account.to_owned())?;
    let conn = rusqlite::Connection::open_with_flags(
        root.join("history/history.sqlite3"),
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|_| Error("revoked"))?;
    let mut shared = cfg.clone();
    shared.state_dir = root.to_path_buf();
    shared.account_id = account.into();
    let access = BrainAccess::load(&shared, &conn).map_err(|_| Error("revoked"))?;
    let group = trace["operation"] == "library.read" && trace["group"] == true;
    require(
        access.account_id() == account
            && access
                .contact_for_turn(recipient, if group { "group" } else { "private" })
                .as_deref()
                == Some(cid),
        "revoked",
    )?;
    let access = ControlContactAccess {
        account_id: account.to_owned(),
        brain_access: Some(access),
        conn: Some(conn),
    };
    let role = store.resolve(
        &ctx,
        cid,
        if group {
            &ChatKind::Group
        } else {
            &ChatKind::Private
        },
        &access,
    )?;
    require(
        trace["role_id"] == role.role_id && trace["revision"] == role.revision_id,
        "revoked",
    )?;
    if trace["operation"] == "library.read" {
        return workspace::library::verify(&store, account, cid, trace);
    }
    let p = pins(&store, &role)?;
    let digest = trace["digest"].as_str().ok_or(Error("revoked"))?;
    require(p.skills.iter().any(|x| x == digest), "revoked")?;
    let cat = Catalog::load(&store, account)?;
    let s = cat.skill(digest)?;
    if private_op(&s.operation) {
        require(
            strong(root, account, cid)
                && trace["expires_at"]
                    .as_u64()
                    .is_none_or(|expiry| expiry > connector::now()),
            "revoked",
        )?;
    }
    cat.check(
        &Pins {
            skills: vec![digest.into()],
            connection: p.connection,
        },
        !role.knowledge_refs.is_empty(),
    )
}
pub(crate) fn still_allowed(
    root: &Path,
    cfg: &BotConfig,
    account: &str,
    cid: &str,
    recipient: &str,
    trace: &Value,
) -> bool {
    current(root, cfg, account, cid, recipient, trace).is_ok()
}

fn handoff(code: &str) -> BrainReply {
    BrainReply {
        reply: String::new(),
        metadata: [
            ("action".into(), json!("handoff")),
            ("agent_error".into(), json!(code)),
        ]
        .into(),
    }
}
pub(crate) async fn execute(
    root: &Path,
    cfg: &BotConfig,
    cid: &str,
    turn: &mut Turn,
) -> (Option<BrainReply>, Option<Value>) {
    if let Some(hit) = turn.snapshot.as_ref().and_then(|snap| snap.get("library")) {
        let trace = &hit["trace"];
        if !still_allowed(root, cfg, &turn.account_id, cid, &turn.contact.name, trace) {
            return (Some(handoff("library_revoked")), None);
        }
        let direct = hit["reply"].as_str().map(|reply| BrainReply {
            reply: reply.into(),
            metadata: Default::default(),
        });
        return (direct, Some(trace.clone()));
    }
    if cfg.brain.mode != BrainMode::Builtin
        || !turn
            .snapshot
            .as_ref()
            .and_then(|v| v["role"]["revision_id"].as_str())
            .is_some_and(|id| id.starts_with("ag2_"))
    {
        return (None, None);
    }
    match run(root, cfg, cid, turn).await {
        Ok(v) => v,
        Err(e) => (Some(handoff(e.0)), None),
    }
}

async fn run(
    root: &Path,
    cfg: &BotConfig,
    cid: &str,
    turn: &mut Turn,
) -> Result<(Option<BrainReply>, Option<Value>)> {
    let store = Store::open(root)?;
    let ctx = AccountContext::new(turn.account_id.clone())?;
    let snap = turn.snapshot.as_mut().ok_or(Error("snapshot_missing"))?;
    let role = store.role(
        &ctx,
        &RoleRef {
            role_id: snap["role"]["role_id"].as_str().unwrap_or_default().into(),
            revision_id: snap["role"]["revision_id"]
                .as_str()
                .unwrap_or_default()
                .into(),
        },
    )?;
    let p = pins(&store, &role)?;
    let cat = Catalog::load(&store, &turn.account_id)?;
    let Some(skill) = choose(
        &cat,
        &p,
        &turn.text,
        turn.chat_kind != "private",
        !role.knowledge_refs.is_empty(),
    )?
    else {
        return Ok((None, None));
    };
    let mut trace = json!({"role_id":role.role_id,"revision":role.revision_id,"name":skill.name,"version":skill.version,"digest":skill.digest,"operation":skill.operation});
    let allowed = || still_allowed(root, cfg, &turn.account_id, cid, &turn.contact.name, &trace);
    require(allowed(), "revoked")?;
    if web::is_web(&skill.operation) {
        // Only pass the explicit argument, never chat history, files, or memory.
        let argument = web::argument(skill, &turn.text).ok_or(Error("invalid_arguments"))?;
        let reply = if !turn.files.is_empty()
            || !turn.images.is_empty()
            || !turn.failed.is_empty()
            || turn.text.contains(['\r', '\n'])
        {
            "请单独发送一条网页链接或搜索指令。".to_owned()
        } else {
            web::reply(skill, argument, allowed).await?
        };
        require(allowed(), "revoked")?;
        return Ok((
            Some(BrainReply {
                reply,
                metadata: Default::default(),
            }),
            Some(trace),
        ));
    }
    if skill.operation == "handoff" {
        return Ok((Some(handoff("human_requested")), Some(trace)));
    }
    if skill.operation == "calc" || skill.operation == "datetime" {
        let reply = if skill.operation == "calc" {
            basic::calculator_reply(skill, &turn.text)
        } else {
            basic::datetime_reply()
        };
        require(allowed(), "revoked")?;
        return Ok((
            Some(BrainReply {
                reply,
                metadata: Default::default(),
            }),
            Some(trace),
        ));
    }
    if private_op(&skill.operation) {
        let order = order_number(&turn.text)?;
        let conn = cat
            .connections
            .iter()
            .find(|connection| Some(&connection.id) == p.connection.as_ref())
            .ok_or(Error("connection_required"))?;
        let subject = sha256(&canonical(&(&turn.account_id, cid, &conn.merchant))?);
        let (reply, expires) =
            connector::lookup(conn, &subject, order, &skill.operation, allowed).await?;
        trace["expires_at"] = json!(expires);
        trace["instance"] = json!(conn.id);
        return Ok((
            Some(BrainReply {
                reply,
                metadata: Default::default(),
            }),
            Some(trace),
        ));
    }
    let mut payload: Value =
        serde_json::from_str(snap["compiled"].as_str().ok_or(Error("snapshot_missing"))?)?;
    let instructions = if skill.operation == "knowledge.read" {
        require(
            payload["knowledge"]
                .as_array()
                .is_some_and(|ks| !ks.is_empty() && ks.iter().all(|k| k["truncated"] == false))
                && payload["knowledge"].as_array().map(Vec::len) == Some(role.knowledge_refs.len()),
            "knowledge_required",
        )?;
        "仅依据已提供的退换货条款说明流程。条件不清楚时请客户联系人工，不承诺退款或已办理。"
            .to_string()
    } else {
        skill.instructions()
    };
    payload["agent_skill"] =
        json!({"name":skill.name,"instructions":instructions,"scope":"text_only"});
    let compiled = serde_json::to_string(&payload)?;
    require(
        compiled.len() <= role.context_budget.max_input_bytes as usize,
        "context_budget_exceeded",
    )?;
    trace["compiled_sha256"] = json!(sha256(compiled.as_bytes()));
    snap["compiled"] = json!(compiled);
    Ok((None, Some(trace)))
}
