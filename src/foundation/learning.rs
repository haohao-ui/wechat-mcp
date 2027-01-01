//! 销售学习：从真人销售经验中持续沉淀可解释、可审核、可撤销的个人表达与场景策略。
//!
//! 设计原则：
//! - 待确认草稿、未实际发送的填入与已发布案例隔离；
//! - 只从明确授权/导入/手工示范的真人样本学习，敏感承诺与事实纠正不进入表达统计；
//! - 候选由本地确定性统计生成，必须人工确认后才发布；发布版本可回退、可停用；
//! - 运行时只读取已发布版本，且不能覆盖业务事实、价格、权限或当前会话约束。

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

use crate::{
    brain::documents,
    storage::{Store, new_id, now},
};

pub const MIN_TURNS: usize = 12;
pub const MIN_FRIENDS: usize = 4;
pub const MIN_DAYS: usize = 3;
pub const MIN_RATIO_NUM: usize = 3;
pub const MIN_RATIO_DEN: usize = 4; // 75%
pub const MAX_PER_FRIEND: usize = 3;
pub const MAX_IMPORT_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_IMPORT_ROWS: usize = 20_000;
pub const MAX_TEXT_CHARS: usize = 4000;
pub const SCENES: &[&str] = &[
    "first_inquiry",
    "quantity_price",
    "price_objection",
    "order_followup",
    "after_sales",
    "general",
];

const RISKY_KEYWORDS: &[&str] = &[
    "保证",
    "绝对",
    "百分百",
    "100%",
    "最低价",
    "底价",
    "全网最低",
    "最便宜",
    "包邮",
    "全额退款",
    "今天发",
    "马上发",
    "立刻退",
    "肯定能",
    "绝不",
    "一定给您",
    "一定帮您",
];

const SALES_SPEAKERS: &[&str] = &[
    "我", "销售", "本人", "me", "sales", "agent", "self", "owner", "客服",
];
const CUSTOMER_SPEAKERS: &[&str] = &[
    "客户", "顾客", "对方", "customer", "buyer", "user", "client",
];

#[derive(Debug, Clone, Default)]
pub struct LearningState {
    pub(crate) workspace_id: String,
    pub(crate) account_id: String,
    pub(crate) operator_id: String,
    pub(crate) operator_confirmed: bool,
    pub(crate) enabled: bool,
    pub(crate) paused: bool,
    pub(crate) style_enabled: bool,
    pub(crate) scope: Vec<String>,
    pub(crate) active_profile_version: i64,
    pub(crate) updated_at: i64,
}

impl LearningState {
    fn default_for(workspace_id: &str, account_id: &str) -> Self {
        Self {
            workspace_id: workspace_id.to_string(),
            account_id: account_id.to_string(),
            operator_id: "本人".to_string(),
            operator_confirmed: false,
            enabled: true,
            paused: false,
            style_enabled: true,
            scope: Vec::new(),
            active_profile_version: 0,
            updated_at: now(),
        }
    }

    fn from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        let scope_json: String = row.get(6)?;
        let scope: Vec<String> = serde_json::from_str(&scope_json).unwrap_or_default();
        Ok(Self {
            workspace_id: row.get(0)?,
            account_id: row.get(1)?,
            operator_id: row.get(2)?,
            operator_confirmed: row.get::<_, i64>(3)? != 0,
            enabled: row.get::<_, i64>(4)? != 0,
            paused: row.get::<_, i64>(5)? != 0,
            style_enabled: row.get::<_, i64>(7)? != 0,
            scope,
            active_profile_version: row.get(8)?,
            updated_at: row.get(9)?,
        })
    }
}

pub(crate) fn auto_habits(root: &std::path::Path, account: &str, role: &str) -> Option<String> {
    let ws = crate::core::brain_profiles::sha256(
        &crate::core::brain_profiles::canonical(&(account, role)).ok()?,
    );
    if root.join(format!("disable-auto-habits-{ws}")).exists() {
        return None;
    }
    let path = super::bridge::resolve_gateway_db();
    read_auto_habits(&path, &ws, account)
}

fn read_auto_habits(path: &std::path::Path, ws: &str, account: &str) -> Option<String> {
    if !path.is_file() {
        return None;
    }
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let state = load_state_conn(&db, &ws).ok()??;
    if state.account_id != account || !state.enabled || !state.operator_confirmed {
        return None;
    }
    let profile = active_profile_conn(&db, &state).ok()??;
    let items = profile["items"].as_array()?;
    if items.is_empty() {
        return None;
    }
    Some(format!(
        "通用表达习惯，仅参考语气和顺序。好友专属要求优先，不能改变事实、价格、授权或安全规则。{}",
        serde_json::to_string(items).ok()?
    ))
}

fn load_state_conn(conn: &Connection, workspace_id: &str) -> Result<Option<LearningState>> {
    Ok(conn
        .query_row(
            "SELECT workspace_id, account_id, operator_id, operator_confirmed, enabled, paused, scope_json, style_enabled, active_profile_version, updated_at
             FROM learning_state WHERE workspace_id=?1 ORDER BY updated_at DESC LIMIT 1",
            params![workspace_id],
            LearningState::from_row,
        )
        .optional()?)
}

fn ensure_state_conn(
    conn: &Connection,
    workspace_id: &str,
    account_id: &str,
) -> Result<LearningState> {
    if let Some(state) = load_state_conn(conn, workspace_id)? {
        return Ok(state);
    }
    let state = LearningState::default_for(workspace_id, account_id);
    conn.execute(
        "INSERT INTO learning_state(workspace_id, account_id, operator_id, operator_confirmed, enabled, paused, style_enabled, scope_json, active_profile_version, consent_epoch, updated_at)
         VALUES(?1,?2,?3,0,1,0,1,'[]',0,1,?4)",
        params![state.workspace_id, state.account_id, state.operator_id, state.updated_at],
    )?;
    Ok(state)
}

fn load_operator_conn(
    conn: &Connection,
    workspace_id: &str,
    account_id: &str,
    operator_id: &str,
) -> Result<Option<(bool, i64)>> {
    Ok(conn
        .query_row(
            "SELECT operator_confirmed, active_version FROM learning_operators
             WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3",
            params![workspace_id, account_id, operator_id],
            |r| Ok((r.get::<_, i64>(0)? != 0, r.get::<_, i64>(1)?)),
        )
        .optional()?)
}

fn save_operator_conn(conn: &Connection, state: &LearningState) -> Result<()> {
    conn.execute(
        "INSERT INTO learning_operators(workspace_id, account_id, operator_id, operator_confirmed, active_version, updated_at)
         VALUES(?1,?2,?3,?4,?5,?6)
         ON CONFLICT(workspace_id, account_id, operator_id) DO UPDATE SET
           operator_confirmed=excluded.operator_confirmed,
           active_version=excluded.active_version,
           updated_at=excluded.updated_at",
        params![
            state.workspace_id,
            state.account_id,
            state.operator_id,
            state.operator_confirmed as i64,
            state.active_profile_version,
            now()
        ],
    )?;
    Ok(())
}

pub async fn load_state(
    store: &std::sync::Arc<Store>,
    workspace_id: &str,
) -> Result<Option<LearningState>> {
    let ws = workspace_id.to_string();
    store.run(move |conn| load_state_conn(conn, &ws)).await
}

/// 判断当前会话是否为群聊（历史库联系人类型）。群聊首版不参加个人销售学习。
pub fn history_contact_is_group(
    state_dir: &std::path::Path,
    account_id: &str,
    recipient: &str,
) -> bool {
    let db = state_dir.join("history").join("history.sqlite3");
    if !db.is_file() {
        return false;
    }
    // 调用方可能拿的是设备别名；历史库/联系人以当前登录微信账号为准。
    let effective_account = fs::read_to_string(state_dir.join("current-account.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| {
            value
                .get("account_id")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| account_id.to_string());
    let account_id = effective_account.as_str();
    let Ok(conn) = rusqlite::Connection::open_with_flags(
        &db,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return false;
    };
    // Exclude ambiguous names from personal learning just like group chats.
    crate::core::friend_memory::private_match(&conn, account_id, recipient).is_none()
}

/// 判断某联系人（显示名 + 稳定 ID 集合）是否在授权的学习观察范围内。
pub fn scope_permits(state: &LearningState, identifiers: &[String]) -> bool {
    state
        .scope
        .iter()
        .any(|allowed| identifiers.iter().any(|id| id == allowed))
}

// ---------------------------------------------------------------------------
// 样本去标识、场景识别与风险过滤
// ---------------------------------------------------------------------------

fn sanitize_text(raw: &str, limit: usize) -> String {
    let trimmed = raw.trim();
    let clean = super::knowledge::sanitize_pii(trimmed);
    clean.chars().take(limit).collect()
}

fn compact(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

pub(crate) fn is_risky_sales_text(text: &str) -> bool {
    RISKY_KEYWORDS.iter().any(|keyword| text.contains(keyword))
}

pub fn infer_scene(customer_text: &str, sales_text: &str) -> String {
    let input = format!("{}\n{}", customer_text, sales_text);
    let has = |keywords: &[&str]| keywords.iter().any(|k| input.contains(k));
    if has(&[
        "退货",
        "退款",
        "换货",
        "售后",
        "投诉",
        "质量问题",
        "坏了",
        "破损",
        "漏发",
        "少发",
        "不满意",
        "差评",
    ]) {
        return "after_sales".into();
    }
    if has(&[
        "贵",
        "便宜",
        "优惠",
        "折扣",
        "差价",
        "相差",
        "为什么",
        "费用",
        "涨价",
        "降价",
        "不太划算",
    ]) {
        return "price_objection".into();
    }
    if has(&[
        "地址", "收货", "电话", "下单", "付款", "订单", "发货", "交期", "物流", "快递", "开票",
        "发票", "登记", "定金", "尾款",
    ]) {
        return "order_followup".into();
    }
    if has(&[
        "单价",
        "总价",
        "合计",
        "报价",
        "多少钱",
        "价格",
        "采购",
        "数量",
        "型号",
        "sku",
        "个",
        "件",
    ]) {
        return "quantity_price".into();
    }
    if has(&[
        "在吗",
        "你好",
        "您好",
        "咨询",
        "想了解",
        "怎么卖",
        "第一次",
        "了解一下",
    ]) {
        return "first_inquiry".into();
    }
    "general".into()
}

fn starts_with_greeting(text: &str) -> bool {
    let t = text.trim_start();
    [
        "您好",
        "你好",
        "在的",
        "哈喽",
        "Hi",
        "hi",
        "Hello",
        "hello",
        "亲",
        "早上好",
        "下午好",
        "晚上好",
        "在吗",
    ]
    .iter()
    .any(|greeting| t.starts_with(greeting))
}

fn ends_with_question(text: &str) -> bool {
    let t = text.trim();
    t.contains('?')
        || t.contains('？')
        || t.ends_with('吗')
        || t.ends_with('呢')
        || t.ends_with('么')
}

fn char_len(text: &str) -> usize {
    text.chars().count()
}

fn workday_from_ts(ts: i64) -> String {
    // days since epoch -> civil date (UTC)
    let days = ts.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    format!("{:04}-{:02}-{:02}", y, m, d)
}

fn parse_timestamp(value: Option<&Value>) -> Option<i64> {
    let value = value?;
    if let Some(n) = value.as_i64() {
        return (n > 0).then_some(n);
    }
    if let Some(n) = value.as_u64() {
        return (n > 0).then_some(n as i64);
    }
    let s = value.as_str()?.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(n) = s.parse::<i64>() {
        return (n > 0).then_some(n);
    }
    let date = s.get(..10).unwrap_or(s);
    let parts: Vec<&str> = date.split('-').collect();
    if parts.len() != 3 {
        return None;
    }
    let (y, m, d) = (
        parts[0].parse::<i64>().ok()?,
        parts[1].parse::<i64>().ok()?,
        parts[2].parse::<i64>().ok()?,
    );
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y2 = y - if m <= 2 { 1 } else { 0 };
    let era = if y2 >= 0 { y2 } else { y2 - 399 } / 400;
    let yoe = y2 - era * 400;
    let mp = m + if m > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let mut ts = days * 86_400;
    if s.len() > 11 {
        let time = s[11..].trim();
        let tparts: Vec<&str> = time.split(':').collect();
        if tparts.len() >= 2 {
            ts += tparts[0].parse::<i64>().unwrap_or(0) * 3600
                + tparts[1].parse::<i64>().unwrap_or(0) * 60;
        }
    }
    Some(ts)
}

// ---------------------------------------------------------------------------
// 导入解析与配对
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct RawTurn {
    thread: String,
    event_id: String,
    occurred_at: Option<i64>,
    speaker: String,
    text: String,
    scene_hint: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ParsedSample {
    pub contact_key: String,
    pub contact_label: String,
    pub scene: String,
    pub customer_text: String,
    pub sales_text: String,
    pub occurred_at: i64,
    pub workday: String,
    pub source_event: String,
    pub status: String,
}

#[derive(Debug, Default)]
pub struct ParsedImport {
    pub total_rows: usize,
    pub skipped_rows: usize,
    pub risky_samples: usize,
    pub samples: Vec<ParsedSample>,
    pub issues: Vec<String>,
}

fn normalize_speaker(raw: &str, sales_speaker: Option<&str>) -> String {
    let trimmed = raw.trim();
    let lower = trimmed.to_lowercase();
    if let Some(me) = sales_speaker {
        if !me.trim().is_empty() && (trimmed == me.trim() || lower == me.trim().to_lowercase()) {
            return "sales".into();
        }
    }
    if SALES_SPEAKERS
        .iter()
        .any(|s| lower == s.to_lowercase() || trimmed == *s)
    {
        return "sales".into();
    }
    if CUSTOMER_SPEAKERS
        .iter()
        .any(|s| lower == s.to_lowercase() || trimmed == *s)
    {
        return "customer".into();
    }
    "customer".into()
}

fn split_txt_speaker(line: &str) -> Option<(String, String)> {
    for sep in ['：', ':'] {
        if let Some((speaker, text)) = line.split_once(sep) {
            let speaker = speaker.trim().trim_start_matches(['-', '*', ' ']).trim();
            if !speaker.is_empty() && speaker.chars().count() <= 16 {
                return Some((speaker.to_string(), text.trim().to_string()));
            }
        }
    }
    None
}

fn parse_csv_like(
    content: &str,
    delimiter: char,
    sales_speaker: Option<&str>,
    issues: &mut Vec<String>,
) -> Vec<RawTurn> {
    let rows: Vec<Vec<String>> = if delimiter == ',' {
        documents::parse_csv_simple(content)
    } else {
        content
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                line.split(delimiter)
                    .map(|c| c.trim().trim_matches('"').to_string())
                    .collect()
            })
            .collect()
    };
    let Some(header) = rows.first() else {
        return Vec::new();
    };
    let find = |name: &str| {
        header
            .iter()
            .position(|h| h.trim().trim_start_matches('\u{feff}').to_lowercase() == name)
    };
    let (Some(speaker_idx), Some(text_idx)) = (find("speaker"), find("text")) else {
        issues.push("缺少表头 speaker 或 text".into());
        return Vec::new();
    };
    let thread_idx = find("source_thread").or_else(|| find("thread"));
    let event_idx = find("source_event_id");
    let time_idx = find("occurred_at").or_else(|| find("time"));
    let scene_idx = find("scene");
    let mut turns = Vec::new();
    for (row_index, row) in rows.iter().enumerate().skip(1) {
        if row.iter().all(|cell| cell.trim().is_empty()) {
            continue;
        }
        let speaker = row
            .get(speaker_idx)
            .map(String::as_str)
            .unwrap_or("")
            .trim();
        let text = row.get(text_idx).map(String::as_str).unwrap_or("").trim();
        if speaker.is_empty() || text.is_empty() {
            issues.push(format!("第 {} 行缺少说话人或正文，已跳过", row_index + 1));
            continue;
        }
        let thread = thread_idx
            .and_then(|i| row.get(i))
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("import")
            .to_string();
        let event_id = event_idx
            .and_then(|i| row.get(i))
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("row-{}", row_index + 1));
        let occurred_at = time_idx
            .and_then(|i| row.get(i))
            .map(|s| Value::String(s.clone()))
            .and_then(|v| parse_timestamp(Some(&v)));
        let scene_hint = scene_idx
            .and_then(|i| row.get(i))
            .map(|s| s.trim().to_string())
            .filter(|s| SCENES.contains(&s.as_str()));
        turns.push(RawTurn {
            thread,
            event_id,
            occurred_at,
            speaker: normalize_speaker(speaker, sales_speaker),
            text: text.to_string(),
            scene_hint,
        });
    }
    turns
}

fn parse_jsonl(
    content: &str,
    sales_speaker: Option<&str>,
    issues: &mut Vec<String>,
) -> Vec<RawTurn> {
    let mut turns = Vec::new();
    for (line_index, line) in content.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            issues.push(format!("第 {} 行不是有效 JSON，已跳过", line_index + 1));
            continue;
        };
        let speaker = value
            .get("speaker")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let text = value
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        if speaker.is_empty() || text.is_empty() {
            issues.push(format!(
                "第 {} 行缺少 speaker 或 text，已跳过",
                line_index + 1
            ));
            continue;
        }
        let thread = value
            .get("source_thread")
            .or_else(|| value.get("thread"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("import")
            .to_string();
        let event_id = value
            .get("source_event_id")
            .and_then(|v| {
                v.as_str()
                    .map(str::to_string)
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
            })
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("line-{}", line_index + 1));
        let occurred_at = parse_timestamp(value.get("occurred_at"));
        let scene_hint = value
            .get("scene")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| SCENES.contains(&s.as_str()));
        turns.push(RawTurn {
            thread,
            event_id,
            occurred_at,
            speaker: normalize_speaker(speaker, sales_speaker),
            text: text.to_string(),
            scene_hint,
        });
    }
    turns
}

fn parse_txt(content: &str, sales_speaker: Option<&str>, issues: &mut Vec<String>) -> Vec<RawTurn> {
    let mut turns = Vec::new();
    let mut thread = "txt".to_string();
    let mut date_ts: Option<i64> = None;
    let mut unknown_seen: BTreeSet<String> = BTreeSet::new();
    for (line_index, raw_line) in content.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line
            .strip_prefix("# thread=")
            .or_else(|| line.strip_prefix("# thread:"))
        {
            let next = rest.trim();
            if !next.is_empty() {
                thread = next.to_string();
            }
            continue;
        }
        if let Some(rest) = line
            .strip_prefix("# date=")
            .or_else(|| line.strip_prefix("# date:"))
        {
            date_ts = parse_timestamp(Some(&Value::String(rest.trim().to_string())));
            continue;
        }
        let Some((speaker_raw, text)) = split_txt_speaker(line) else {
            issues.push(format!(
                "第 {} 行缺少「说话人：正文」格式，已跳过",
                line_index + 1
            ));
            continue;
        };
        if text.is_empty() {
            continue;
        }
        let known = SALES_SPEAKERS
            .iter()
            .any(|s| speaker_raw.eq_ignore_ascii_case(s) || speaker_raw == *s)
            || CUSTOMER_SPEAKERS
                .iter()
                .any(|s| speaker_raw.eq_ignore_ascii_case(s) || speaker_raw == *s)
            || sales_speaker.is_some_and(|me| speaker_raw == me.trim());
        if !known && unknown_seen.insert(speaker_raw.clone()) {
            issues.push(format!(
                "未识别的说话人「{}」按客户处理，可在文件开头标注或使用我/客户",
                speaker_raw
            ));
        }
        turns.push(RawTurn {
            thread: thread.clone(),
            event_id: format!("line-{}", line_index + 1),
            occurred_at: date_ts,
            speaker: normalize_speaker(&speaker_raw, sales_speaker),
            text: text.to_string(),
            scene_hint: None,
        });
    }
    turns
}

fn pair_turns(
    turns: Vec<RawTurn>,
    source_name: &str,
    issues: &mut Vec<String>,
) -> (Vec<ParsedSample>, usize) {
    let mut samples = Vec::new();
    let mut skipped = 0usize;
    let mut states: BTreeMap<String, (Vec<String>, Option<i64>, Option<String>)> = BTreeMap::new();
    for turn in turns {
        let entry = states.entry(turn.thread.clone()).or_default();
        if turn.speaker == "sales" {
            let (pending, pending_time, pending_scene) = &mut *entry;
            if pending.is_empty() {
                skipped += 1;
                issues.push(format!(
                    "会话「{}」中的销售回复前缺少客户问题，已跳过",
                    turn.thread
                ));
                continue;
            }
            let customer = pending.join("\n");
            pending.clear();
            let sales = turn.text;
            if customer.trim().is_empty() || sales.trim().is_empty() {
                skipped += 1;
                continue;
            }
            let scene = turn
                .scene_hint
                .clone()
                .or_else(|| pending_scene.clone())
                .unwrap_or_else(|| infer_scene(&customer, &sales));
            let ts = turn.occurred_at.or(*pending_time).unwrap_or_else(now);
            let risky = is_risky_sales_text(&sales);
            samples.push(ParsedSample {
                contact_key: turn.thread.clone(),
                contact_label: turn.thread.clone(),
                scene,
                customer_text: sanitize_text(&customer, MAX_TEXT_CHARS),
                sales_text: sanitize_text(&sales, MAX_TEXT_CHARS),
                occurred_at: ts,
                workday: workday_from_ts(ts),
                source_event: format!("{}:{}:{}", source_name, turn.thread, turn.event_id),
                status: if risky {
                    "needs_review".into()
                } else {
                    "approved".into()
                },
            });
            *pending_time = None;
            *pending_scene = None;
        } else {
            let (pending, pending_time, pending_scene) = &mut *entry;
            pending.push(turn.text);
            if pending_time.is_none() {
                *pending_time = turn.occurred_at;
            }
            if pending_scene.is_none() {
                *pending_scene = turn.scene_hint;
            }
        }
    }
    (samples, skipped)
}

pub fn parse_import(
    format: &str,
    content: &str,
    source_name: &str,
    sales_speaker: Option<&str>,
) -> Result<ParsedImport> {
    if content.len() > MAX_IMPORT_BYTES {
        bail!("import_too_large");
    }
    let mut issues = Vec::new();
    let fmt = format.trim().to_lowercase();
    let turns = match fmt.as_str() {
        "csv" => parse_csv_like(content, ',', sales_speaker, &mut issues),
        "tsv" => parse_csv_like(content, '\t', sales_speaker, &mut issues),
        "jsonl" | "json" => parse_jsonl(content, sales_speaker, &mut issues),
        "txt" | "md" => parse_txt(content, sales_speaker, &mut issues),
        _ => bail!("invalid_arguments: 仅支持 csv / tsv / jsonl / txt"),
    };
    let total_rows = turns.len();
    if total_rows > MAX_IMPORT_ROWS {
        bail!("import_too_large");
    }
    let (samples, skipped_rows) = pair_turns(turns, source_name, &mut issues);
    let risky_samples = samples
        .iter()
        .filter(|s| s.status == "needs_review")
        .count();
    Ok(ParsedImport {
        total_rows,
        skipped_rows,
        risky_samples,
        samples,
        issues,
    })
}

fn load_import_content(req: &Value) -> Result<String> {
    if let Some(content) = req.get("content").and_then(Value::as_str) {
        if content.len() > MAX_IMPORT_BYTES {
            bail!("import_too_large");
        }
        return Ok(content.to_string());
    }
    if let Some(path) = req.get("path").and_then(Value::as_str) {
        let meta = fs::metadata(path).with_context(|| format!("无法读取导入文件: {path}"))?;
        if meta.len() as usize > MAX_IMPORT_BYTES {
            bail!("import_too_large");
        }
        return fs::read_to_string(path).with_context(|| format!("无法读取导入文件: {path}"));
    }
    bail!("invalid_arguments: 缺少导入内容或文件路径");
}

fn preview_rows(parsed: &ParsedImport) -> Value {
    let preview: Vec<Value> = parsed
        .samples
        .iter()
        .take(5)
        .map(|s| {
            json!({
                "scene": s.scene,
                "customer_text": s.customer_text,
                "sales_text": s.sales_text,
                "occurred_at": s.occurred_at,
                "contact_key": s.contact_key,
                "risky": s.status == "needs_review",
            })
        })
        .collect();
    json!(preview)
}

// ---------------------------------------------------------------------------
// 确定性统计与候选生成
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct SampleRow {
    sample_id: String,
    contact_key: String,
    scene: String,
    sales_text: String,
    occurred_at: i64,
    workday: String,
    status: String,
}

#[derive(Debug, Clone)]
struct CandidateSpec {
    key: String,
    kind: &'static str,
    scene: String,
    title: String,
    description: String,
    rule: Value,
    support: i64,
    oppose: i64,
    friends: i64,
    days: i64,
    evidence: Vec<String>,
    oppose_last10: i64,
}

fn load_sample_rows(
    conn: &Connection,
    state: &LearningState,
    status: Option<&str>,
) -> Result<Vec<SampleRow>> {
    let mut sql = String::from(
        "SELECT sample_id, contact_key, scene, sales_text, occurred_at, workday, status
         FROM learning_samples WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3",
    );
    if status.is_some() {
        sql.push_str(" AND status=?4");
    }
    sql.push_str(" ORDER BY occurred_at ASC, created_at ASC");
    let mut stmt = conn.prepare(&sql)?;
    let map = |r: &rusqlite::Row<'_>| -> rusqlite::Result<SampleRow> {
        Ok(SampleRow {
            sample_id: r.get(0)?,
            contact_key: r.get(1)?,
            scene: r.get(2)?,
            sales_text: r.get(3)?,
            occurred_at: r.get(4)?,
            workday: r.get(5)?,
            status: r.get(6)?,
        })
    };
    let rows: Vec<SampleRow> = if let Some(status) = status {
        stmt.query_map(
            params![
                state.workspace_id,
                state.account_id,
                state.operator_id,
                status
            ],
            map,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        stmt.query_map(
            params![state.workspace_id, state.account_id, state.operator_id],
            map,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?
    };
    Ok(rows)
}

/// 按客户均衡取样：每位好友最多取最近 3 条，避免一名高频客户主导画像。
fn balanced<'a>(samples: &'a [SampleRow], scene: Option<&str>) -> Vec<&'a SampleRow> {
    let mut by_contact: BTreeMap<&str, Vec<&SampleRow>> = BTreeMap::new();
    for sample in samples {
        if sample.status != "approved" {
            continue;
        }
        if let Some(scene) = scene {
            if sample.scene != scene {
                continue;
            }
        }
        by_contact
            .entry(&sample.contact_key)
            .or_default()
            .push(sample);
    }
    let mut out = Vec::new();
    for (_, mut group) in by_contact {
        group.sort_by_key(|s| s.occurred_at);
        if group.len() > MAX_PER_FRIEND {
            group = group.split_off(group.len() - MAX_PER_FRIEND);
        }
        out.extend(group);
    }
    out.sort_by_key(|s| s.occurred_at);
    out
}

fn distinct_friends(samples: &[&SampleRow]) -> i64 {
    samples
        .iter()
        .map(|s| s.contact_key.as_str())
        .collect::<BTreeSet<_>>()
        .len() as i64
}

fn distinct_days(samples: &[&SampleRow]) -> i64 {
    samples
        .iter()
        .map(|s| s.workday.as_str())
        .collect::<BTreeSet<_>>()
        .len() as i64
}

fn evaluate_candidate(
    key: &str,
    kind: &'static str,
    scene: &str,
    title: &str,
    summary: &str,
    rule: Value,
    base: &[&SampleRow],
    predicate: impl Fn(&SampleRow) -> Option<bool>,
) -> Option<CandidateSpec> {
    let total = base.len();
    if total < MIN_TURNS {
        return None;
    }
    let friends = distinct_friends(base);
    let days = distinct_days(base);
    if friends < MIN_FRIENDS as i64 || days < MIN_DAYS as i64 {
        return None;
    }
    let mut outcomes: Vec<bool> = Vec::new();
    let mut support = 0i64;
    let mut oppose = 0i64;
    let mut evidence: Vec<String> = Vec::new();
    for sample in base {
        let Some(ok) = predicate(sample) else {
            continue;
        };
        outcomes.push(ok);
        if ok {
            support += 1;
            if evidence.len() < 8 {
                evidence.push(sample.sample_id.clone());
            }
        } else {
            oppose += 1;
        }
    }
    let considered = support + oppose;
    if considered == 0 {
        return None;
    }
    if (support * MIN_RATIO_DEN as i64) < (considered * MIN_RATIO_NUM as i64) {
        return None;
    }
    let oppose_last10 = outcomes.iter().rev().take(10).filter(|ok| !**ok).count() as i64;
    let ratio = support * 100 / considered;
    let description = format!(
        "{summary} 支持 {support} 条（{ratio}%），反例 {oppose} 条；样本来自 {friends} 位好友、{days} 个工作日。"
    );
    Some(CandidateSpec {
        key: key.to_string(),
        kind,
        scene: scene.to_string(),
        title: title.to_string(),
        description,
        rule,
        support,
        oppose,
        friends,
        days,
        evidence,
        oppose_last10,
    })
}

fn analyze_specs(samples: &[SampleRow]) -> Vec<CandidateSpec> {
    let mut specs = Vec::new();
    let global = balanced(samples, None);
    if let Some(spec) = evaluate_candidate(
        "expression:concise",
        "expression",
        "",
        "表达简洁，先给结论",
        "在合格回复中，较短、先给关键信息的回复占多数。",
        json!({"action": "concise", "instruction": "回复尽量简洁，先给出结论或关键信息，再补充必要说明；避免长篇铺陈。"}),
        &global,
        |s| Some(char_len(&s.sales_text) <= 100),
    ) {
        specs.push(spec);
    }
    if let Some(spec) = evaluate_candidate(
        "expression:formal_you",
        "expression",
        "",
        "称呼客户优先用「您」",
        "在合格回复中，使用“您”的礼貌称呼占多数。",
        json!({"action": "formal_you", "instruction": "称呼客户优先使用“您”，保持礼貌稳重的语气。"}),
        &global,
        |s| {
            if s.sales_text.contains('您') {
                Some(true)
            } else if s.sales_text.contains('你') {
                Some(false)
            } else {
                None
            }
        },
    ) {
        specs.push(spec);
    }
    if let Some(spec) = evaluate_candidate(
        "expression:no_greeting",
        "expression",
        "",
        "熟客追问不重复客套",
        "在合格回复中，多数回复直接进入问题而不重复问候。",
        json!({"action": "no_greeting", "instruction": "客户已进入具体问题或追问时，直接回答，不必每句都重复“您好/在的/亲”等客套开场。"}),
        &global,
        |s| Some(!starts_with_greeting(&s.sales_text)),
    ) {
        specs.push(spec);
    }
    if let Some(spec) = evaluate_candidate(
        "expression:ask_confirm",
        "expression",
        "",
        "结尾用简短问句确认下一步",
        "在合格回复中，多数回复用问句确认下一步。",
        json!({"action": "ask_confirm", "instruction": "回复结尾可用一个简短问句确认下一步（如数量、收货信息或是否按此下单），一次只问最关键的一项。"}),
        &global,
        |s| Some(ends_with_question(&s.sales_text)),
    ) {
        specs.push(spec);
    }

    let strategies: [(&str, &str, &str, &str, Value, fn(&str) -> bool); 5] = [
        (
            "price_objection",
            "strategy:price_objection:explain_tiers",
            "价格异议：解释数量档位与差价",
            "面对“为什么贵/差价是什么”的追问，多数回复会引用数量档位或差价说明。",
            json!({
                "scene": "price_objection",
                "when": ["same_sku", "two_current_tiers_verified"],
                "steps": ["show_two_prices", "explain_threshold", "ask_only_if_quantity_unresolved"],
                "stop_if": ["customer_declined", "price_unavailable", "handoff_active"],
                "prohibit": ["invent_fee", "promise_discount", "change_price"],
                "scope": "current_agent"
            }),
            |s: &str| ["档", "差价", "相差", "阶梯"].iter().any(|k| s.contains(k)),
        ),
        (
            "quantity_price",
            "strategy:quantity_price:confirm_quantity",
            "报价前先复述数量与当前档位",
            "在数量/报价咨询中，多数回复同时给出数量口径与价格信息。",
            json!({
                "scene": "quantity_price",
                "when": ["sku_identified", "quantity_provided"],
                "steps": ["restate_quantity", "quote_current_tier", "ask_order_confirmation"],
                "stop_if": ["price_unavailable", "handoff_active"],
                "prohibit": ["change_price", "invent_fee"],
                "scope": "current_agent"
            }),
            |s: &str| {
                ["单价", "总价", "合计", "元", "报价"]
                    .iter()
                    .any(|k| s.contains(k))
                    && ["个", "件", "数量", "采购", "订"]
                        .iter()
                        .any(|k| s.contains(k))
            },
        ),
        (
            "order_followup",
            "strategy:order_followup:collect_shipping",
            "确认意向后收集收货信息",
            "在订单/发货跟进中，多数回复会确认下一步并收集收货信息。",
            json!({
                "scene": "order_followup",
                "when": ["order_intent_confirmed", "shipping_missing"],
                "steps": ["summarize_order", "ask_shipping_info", "confirm_next_step"],
                "stop_if": ["handoff_active", "order_cancelled"],
                "prohibit": ["promise_delivery_date"],
                "scope": "current_agent"
            }),
            |s: &str| {
                [
                    "地址", "收货", "电话", "登记", "订单", "开票", "发票", "付款",
                ]
                .iter()
                .any(|k| s.contains(k))
            },
        ),
        (
            "first_inquiry",
            "strategy:first_inquiry:answer_then_discover",
            "首次咨询先回答并问清需求",
            "在首次咨询中，多数回复先回应问题，再询问数量或型号等关键需求。",
            json!({
                "scene": "first_inquiry",
                "when": ["new_inquiry", "no_prior_order"],
                "steps": ["answer_question", "ask_need_quantity", "avoid_generic_greeting"],
                "stop_if": ["customer_declined", "handoff_active"],
                "prohibit": ["invent_spec", "promise_discount"],
                "scope": "current_agent"
            }),
            |s: &str| {
                ends_with_question(s)
                    || ["数量", "型号", "规格", "需要"]
                        .iter()
                        .any(|k| s.contains(k))
            },
        ),
        (
            "after_sales",
            "strategy:after_sales:ack_verify_solve",
            "售后先共情并核实处理",
            "在售后场景中，多数回复先共情/致歉，再核实信息并给出处理下一步。",
            json!({
                "scene": "after_sales",
                "when": ["issue_reported"],
                "steps": ["acknowledge_issue", "verify_order_info", "propose_next_step"],
                "stop_if": ["handoff_active"],
                "prohibit": ["deny_liability", "promise_compensation"],
                "scope": "current_agent"
            }),
            |s: &str| {
                [
                    "抱歉",
                    "不好意思",
                    "理解",
                    "核实",
                    "处理",
                    "登记",
                    "售后",
                    "退换",
                    "检查",
                    "反馈",
                ]
                .iter()
                .any(|k| s.contains(k))
            },
        ),
    ];
    for (scene, key, title, summary, rule, predicate) in strategies {
        let base = balanced(samples, Some(scene));
        if let Some(spec) =
            evaluate_candidate(key, "strategy", scene, title, summary, rule, &base, |s| {
                Some(predicate(&s.sales_text))
            })
        {
            specs.push(spec);
        }
    }
    specs
}

fn load_suppressions(conn: &Connection, state: &LearningState) -> Result<BTreeSet<String>> {
    let mut stmt = conn.prepare(
        "SELECT candidate_key FROM learning_suppressions WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3",
    )?;
    let rows = stmt
        .query_map(
            params![state.workspace_id, state.account_id, state.operator_id],
            |r| r.get::<_, String>(0),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.into_iter().collect())
}

fn apply_analysis_conn(conn: &mut Connection, state: &LearningState) -> Result<()> {
    let samples = load_sample_rows(conn, state, Some("approved"))?;
    let specs = analyze_specs(&samples);
    let suppressions = load_suppressions(conn, state)?;
    let ts = now();
    let tx = conn.transaction()?;
    let mut existing: BTreeMap<String, (String, String, i64)> = BTreeMap::new();
    {
        let mut stmt = tx.prepare(
            "SELECT candidate_id, candidate_key, status, locked FROM learning_candidates
             WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3",
        )?;
        let rows = stmt
            .query_map(
                params![state.workspace_id, state.account_id, state.operator_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, key, status, locked) in rows {
            existing.insert(key, (id, status, locked));
        }
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for spec in &specs {
        if suppressions.contains(&spec.key) {
            continue;
        }
        seen.insert(spec.key.clone());
        let evidence_json = serde_json::to_string(&spec.evidence)?;
        if let Some((id, status, locked)) = existing.get(&spec.key).cloned() {
            let mut new_status = status.clone();
            if status == "approved" && locked == 0 {
                let ratio_ok = spec.support * MIN_RATIO_DEN as i64
                    >= (spec.support + spec.oppose) * MIN_RATIO_NUM as i64;
                if spec.oppose_last10 >= 4 || !ratio_ok {
                    new_status = "needs_review".to_string();
                }
            }
            tx.execute(
                "UPDATE learning_candidates SET title=?1, description=?2, rule_json=?3, support=?4, oppose=?5,
                   distinct_friends=?6, active_days=?7, evidence_json=?8, risk=?9, status=?10, updated_at=?11
                 WHERE candidate_id=?12",
                params![
                    spec.title,
                    spec.description,
                    spec.rule.to_string(),
                    spec.support,
                    spec.oppose,
                    spec.friends,
                    spec.days,
                    evidence_json,
                    "",
                    new_status,
                    ts,
                    id
                ],
            )?;
        } else {
            tx.execute(
                "INSERT INTO learning_candidates(candidate_id, workspace_id, account_id, operator_id, candidate_key, kind, scene, title, description, rule_json, status, support, oppose, distinct_friends, active_days, evidence_json, risk, locked, created_at, updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'candidate',?11,?12,?13,?14,?15,'',0,?16,?17)",
                params![
                    new_id(),
                    state.workspace_id,
                    state.account_id,
                    state.operator_id,
                    spec.key,
                    spec.kind,
                    spec.scene,
                    spec.title,
                    spec.description,
                    spec.rule.to_string(),
                    spec.support,
                    spec.oppose,
                    spec.friends,
                    spec.days,
                    evidence_json,
                    ts,
                    ts
                ],
            )?;
        }
    }
    for (key, (id, status, locked)) in existing {
        if seen.contains(&key) {
            continue;
        }
        match status.as_str() {
            "candidate" => {
                tx.execute(
                    "DELETE FROM learning_candidates WHERE candidate_id=?1",
                    params![id],
                )?;
            }
            "approved" if locked == 0 => {
                tx.execute(
                    "UPDATE learning_candidates SET status='needs_review', updated_at=?1 WHERE candidate_id=?2",
                    params![ts, id],
                )?;
            }
            _ => {}
        }
    }
    tx.commit()?;
    Ok(())
}

fn publish_profile_conn(conn: &Connection, state: &LearningState) -> Result<i64> {
    let ts = now();
    let mut items: Vec<Value> = Vec::new();
    let mut expression_count = 0usize;
    let mut strategy_count = 0usize;
    {
        let mut stmt = conn.prepare(
            "SELECT candidate_id, candidate_key, kind, scene, title, description, rule_json
             FROM learning_candidates
             WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3 AND status='approved'
             ORDER BY kind, scene, candidate_key",
        )?;
        let rows = stmt
            .query_map(
                params![state.workspace_id, state.account_id, state.operator_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                    ))
                },
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, key, kind, scene, title, description, rule_json) in rows {
            let rule: Value = serde_json::from_str(&rule_json).unwrap_or_else(|_| json!({}));
            let mut item = json!({
                "candidate_id": id,
                "key": key,
                "kind": kind,
                "scene": scene,
                "title": title,
                "description": description,
            });
            if kind == "expression" {
                expression_count += 1;
                if let Some(instruction) = rule.get("instruction").and_then(Value::as_str) {
                    item["instruction"] = json!(instruction);
                }
            } else {
                strategy_count += 1;
                item["rule"] = rule;
            }
            items.push(item);
        }
    }
    let version: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version),0)+1 FROM learning_profile_versions WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3",
        params![state.workspace_id, state.account_id, state.operator_id],
        |r| r.get(0),
    )?;
    let approved_samples: i64 = conn.query_row(
        "SELECT count(*) FROM learning_samples WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3 AND status='approved'",
        params![state.workspace_id, state.account_id, state.operator_id],
        |r| r.get(0),
    )?;
    let summary = format!(
        "已启用 {expression_count} 条表达习惯、{strategy_count} 条场景策略（依据 {approved_samples} 条已确认真人样本）"
    );
    let doc = json!({
        "version": version,
        "published_at": ts,
        "operator_id": state.operator_id,
        "summary": summary,
        "items": items,
    });
    conn.execute(
        "INSERT INTO learning_profile_versions(workspace_id, account_id, operator_id, version, summary_json, created_at)
         VALUES(?1,?2,?3,?4,?5,?6)",
        params![state.workspace_id, state.account_id, state.operator_id, version, doc.to_string(), ts],
    )?;
    conn.execute(
        "UPDATE learning_state SET active_profile_version=?1, updated_at=?2 WHERE workspace_id=?3 AND account_id=?4",
        params![version, ts, state.workspace_id, state.account_id],
    )?;
    conn.execute(
        "INSERT INTO learning_operators(workspace_id, account_id, operator_id, operator_confirmed, active_version, updated_at)
         VALUES(?1,?2,?3,?4,?5,?6)
         ON CONFLICT(workspace_id, account_id, operator_id) DO UPDATE SET active_version=excluded.active_version, updated_at=excluded.updated_at",
        params![state.workspace_id, state.account_id, state.operator_id, state.operator_confirmed as i64, version, ts],
    )?;
    Ok(version)
}

fn active_profile_conn(conn: &Connection, state: &LearningState) -> Result<Option<Value>> {
    if state.active_profile_version <= 0 {
        return Ok(None);
    }
    let raw: Option<String> = conn
        .query_row(
            "SELECT summary_json FROM learning_profile_versions WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3 AND version=?4",
            params![state.workspace_id, state.account_id, state.operator_id, state.active_profile_version],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw.and_then(|text| serde_json::from_str::<Value>(&text).ok()))
}

// ---------------------------------------------------------------------------
// 状态、审核与版本控制
// ---------------------------------------------------------------------------

fn candidate_value(
    id: String,
    key: String,
    kind: String,
    scene: String,
    title: String,
    description: String,
    rule_json: String,
    status: String,
    support: i64,
    oppose: i64,
    friends: i64,
    days: i64,
    evidence_json: String,
    risk: String,
    locked: bool,
    updated_at: i64,
) -> Value {
    let rule: Value = serde_json::from_str(&rule_json).unwrap_or_else(|_| json!({}));
    let evidence: Vec<String> = serde_json::from_str(&evidence_json).unwrap_or_default();
    json!({
        "candidate_id": id,
        "candidate_key": key,
        "kind": kind,
        "scene": scene,
        "title": title,
        "description": description,
        "status": status,
        "support": support,
        "oppose": oppose,
        "distinct_friends": friends,
        "active_days": days,
        "risk": risk,
        "locked": locked,
        "rule": rule,
        "evidence": evidence,
        "updated_at": updated_at,
    })
}

fn build_status_conn(
    conn: &Connection,
    workspace_id: &str,
    account_id: &str,
    role_id: Option<&str>,
) -> Result<Value> {
    let state = load_state_conn(conn, workspace_id)?
        .unwrap_or_else(|| LearningState::default_for(workspace_id, account_id));
    let ws = &state.workspace_id;
    let acct = &state.account_id;
    let op = &state.operator_id;

    let profile = active_profile_conn(conn, &state)?.unwrap_or(Value::Null);

    let mut candidates: Vec<Value> = Vec::new();
    let mut learned: Vec<Value> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT candidate_id, candidate_key, kind, scene, title, description, rule_json, status, support, oppose, distinct_friends, active_days, evidence_json, risk, locked, updated_at
             FROM learning_candidates WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3
             ORDER BY updated_at DESC",
        )?;
        let rows = stmt
            .query_map(params![ws, acct, op], |r| {
                Ok(candidate_value(
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                    r.get(10)?,
                    r.get(11)?,
                    r.get(12)?,
                    r.get(13)?,
                    r.get::<_, i64>(14)? != 0,
                    r.get(15)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for row in rows {
            let status = row
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            match status.as_str() {
                "candidate" | "needs_review" => candidates.push(row),
                "approved" | "disabled" => learned.push(row),
                _ => {}
            }
        }
    }

    let mut versions: Vec<Value> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT version, created_at, summary_json FROM learning_profile_versions
             WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3 ORDER BY version DESC",
        )?;
        let rows = stmt
            .query_map(params![ws, acct, op], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (version, created_at, raw) in rows {
            let doc: Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({}));
            let item_count = doc
                .get("items")
                .and_then(Value::as_array)
                .map(|a| a.len())
                .unwrap_or(0);
            let summary = doc
                .get("summary")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            versions.push(json!({
                "version": version,
                "created_at": created_at,
                "active": version == state.active_profile_version,
                "item_count": item_count,
                "summary": summary,
            }));
        }
    }

    let mut status_counts: BTreeMap<String, i64> = BTreeMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT status, count(*) FROM learning_samples WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3 GROUP BY status",
        )?;
        for row in stmt.query_map(params![ws, acct, op], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })? {
            let (status, count) = row?;
            status_counts.insert(status, count);
        }
    }
    let approved_count = *status_counts.get("approved").unwrap_or(&0);
    let (friends, days): (i64, i64) = conn.query_row(
        "SELECT count(DISTINCT contact_key), count(DISTINCT workday) FROM learning_samples
         WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3 AND status='approved'",
        params![ws, acct, op],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut scenes: Vec<Value> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT scene, count(*) FROM learning_samples WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3 AND status='approved'
             GROUP BY scene ORDER BY count(*) DESC, scene ASC",
        )?;
        for row in stmt.query_map(params![ws, acct, op], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })? {
            let (scene, count) = row?;
            scenes.push(json!({"scene": scene, "count": count}));
        }
    }
    let mut recent: Vec<Value> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT sample_id, scene, source, customer_text, sales_text, status, occurred_at, contact_label
             FROM learning_samples WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3
             ORDER BY created_at DESC LIMIT 8",
        )?;
        for row in stmt.query_map(params![ws, acct, op], |r| {
            Ok(json!({
                "sample_id": r.get::<_, String>(0)?,
                "scene": r.get::<_, String>(1)?,
                "source": r.get::<_, String>(2)?,
                "customer_text": r.get::<_, String>(3)?,
                "sales_text": r.get::<_, String>(4)?,
                "status": r.get::<_, String>(5)?,
                "occurred_at": r.get::<_, i64>(6)?,
                "contact_label": r.get::<_, String>(7)?,
            }))
        })? {
            recent.push(row?);
        }
    }
    let total_samples: i64 = status_counts.values().sum();

    let mut batches: Vec<Value> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT batch_id, source_name, format, total_rows, imported_samples, skipped_rows, status, created_at, issues_json
             FROM learning_batches WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3
             ORDER BY created_at DESC LIMIT 10",
        )?;
        for row in stmt.query_map(params![ws, acct, op], |r| {
            let issues_raw: String = r.get(8)?;
            let issues: Vec<String> = serde_json::from_str(&issues_raw).unwrap_or_default();
            Ok(json!({
                "batch_id": r.get::<_, String>(0)?,
                "source_name": r.get::<_, String>(1)?,
                "format": r.get::<_, String>(2)?,
                "total_rows": r.get::<_, i64>(3)?,
                "imported_samples": r.get::<_, i64>(4)?,
                "skipped_rows": r.get::<_, i64>(5)?,
                "status": r.get::<_, String>(6)?,
                "created_at": r.get::<_, i64>(7)?,
                "issues": issues,
            }))
        })? {
            batches.push(row?);
        }
    }

    let mut draft_counts: BTreeMap<String, i64> = BTreeMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT status, count(*) FROM learning_drafts WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3 GROUP BY status",
        )?;
        for row in stmt.query_map(params![ws, acct, op], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })? {
            let (status, count) = row?;
            draft_counts.insert(status, count);
        }
    }
    let draft_total: i64 = draft_counts.values().sum();
    let draft = |name: &str| *draft_counts.get(name).unwrap_or(&0);

    Ok(json!({
        "setup": {
            "role_id": role_id.unwrap_or(""),
            "account_id": state.account_id,
            "workspace_id": state.workspace_id,
            "operator_id": state.operator_id,
            "operator_confirmed": state.operator_confirmed,
            "enabled": state.enabled,
            "paused": state.paused,
            "style_enabled": state.style_enabled,
            "scope": state.scope,
            "active_version": state.active_profile_version,
            "updated_at": state.updated_at,
        },
        "profile": profile,
        "candidates": candidates,
        "learned": learned,
        "versions": versions,
        "samples": {
            "total": total_samples,
            "approved": approved_count,
            "needs_review": *status_counts.get("needs_review").unwrap_or(&0),
            "rejected": *status_counts.get("rejected").unwrap_or(&0),
            "distinct_friends": friends,
            "active_days": days,
            "scenes": scenes,
            "recent": recent,
        },
        "batches": batches,
        "drafts": {
            "total": draft_total,
            "generated": draft("generated"),
            "filled": draft("filled"),
            "sent": draft("sent"),
            "edited_sent": draft("edited_sent"),
            "direct_adopt": draft("direct_adopt"),
            "abandoned": draft("abandoned"),
        },
        "thresholds": {
            "min_turns": MIN_TURNS,
            "min_friends": MIN_FRIENDS,
            "min_days": MIN_DAYS,
            "min_ratio": MIN_RATIO_NUM as f64 / MIN_RATIO_DEN as f64,
        },
    }))
}

fn import_preview_json(parsed: &ParsedImport, source_name: &str, format: &str) -> Value {
    json!({
        "source_name": source_name,
        "format": format,
        "total_rows": parsed.total_rows,
        "parsed_samples": parsed.samples.len(),
        "skipped_rows": parsed.skipped_rows,
        "risky_samples": parsed.risky_samples,
        "duplicates": 0,
        "issues": parsed.issues,
        "preview": preview_rows(parsed),
    })
}

/// 处理 brain-learning-* 控制动作。调用方负责解析账号/角色/工作区。
pub async fn handle_action(
    store: &std::sync::Arc<Store>,
    workspace_id: &str,
    account_id: &str,
    role_id: Option<&str>,
    action: &str,
    req: &Value,
) -> Result<Value> {
    let ws = workspace_id.to_string();
    let acct = account_id.to_string();
    let role = role_id.map(str::to_string);
    match action {
        "brain-learning-teach" => {
            let text=req["instruction"].as_str().unwrap_or("").trim().to_owned();
            if text.is_empty() || text.chars().count()>500 || is_risky_sales_text(&text) || req["confirmed"]!=true {
                bail!("invalid_arguments: 请确认一条安全的表达习惯");
            }
            let operator=req["operator_id"].as_str().unwrap_or("").to_owned();
            store.run(move |conn| {
                let tx=conn.transaction()?;
                let state=ensure_state_conn(&tx,&ws,&acct)?;
                if !state.operator_confirmed || state.operator_id!=operator || !state.enabled {bail!("invalid_arguments: 请先确认使用人并开启学习");}
                let key=format!("teach:{}",crate::core::brain_profiles::sha256(text.as_bytes()));
                let existing:Option<String>=tx.query_row("SELECT candidate_id FROM learning_candidates WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3 AND kind='expression' AND description=?4 AND status='approved'",params![ws,acct,operator,text],|r|r.get(0)).optional()?;
                if existing.is_some(){return build_status_conn(&tx,&ws,&acct,role.as_deref());}
                let changed=tx.execute("INSERT INTO learning_candidates(candidate_id,workspace_id,account_id,operator_id,candidate_key,kind,title,description,rule_json,status,locked,created_at,updated_at)
                 VALUES(?1,?2,?3,?4,?5,'expression',?6,?7,?8,'approved',1,?9,?9)
                 ON CONFLICT(workspace_id,account_id,operator_id,candidate_key) DO UPDATE SET status='approved',updated_at=excluded.updated_at WHERE status='disabled' AND description=excluded.description",
                 params![new_id(),ws,acct,operator,key,text.chars().take(28).collect::<String>(),text,json!({"instruction":text}).to_string(),now()])?;
                if changed>0 {publish_profile_conn(&tx,&state)?;}
                tx.commit()?;
                build_status_conn(conn,&ws,&acct,role.as_deref())
            }).await
        }
        "brain-learning-status" => {
            store
                .run(move |conn| build_status_conn(conn, &ws, &acct, role.as_deref()))
                .await
        }
        "brain-learning-set" => {
            let req = req.clone();
            store
                .run(move |conn| {
                    let mut state = ensure_state_conn(conn, &ws, &acct)?;
                    if let Some(operator) = req.get("operator_id").and_then(Value::as_str) {
                        let operator = operator.trim();
                        if operator.is_empty() || operator.chars().count() > 64 {
                            bail!("invalid_arguments: 使用人名称不合法");
                        }
                        if operator != state.operator_id {
                            save_operator_conn(conn, &state)?;
                            state.operator_id = operator.to_string();
                            match load_operator_conn(conn, &state.workspace_id, &state.account_id, operator)? {
                                Some((confirmed, active_version)) => {
                                    state.operator_confirmed = confirmed;
                                    state.active_profile_version = active_version;
                                }
                                None => {
                                    state.operator_confirmed = false;
                                    state.active_profile_version = 0;
                                }
                            }
                        }
                    }
                    if let Some(v) = req.get("operator_confirmed").and_then(Value::as_bool) {
                        state.operator_confirmed = v;
                    }
                    if let Some(v) = req.get("enabled").and_then(Value::as_bool) {
                        state.enabled = v;
                    }
                    if let Some(v) = req.get("paused").and_then(Value::as_bool) {
                        state.paused = v;
                    }
                    if let Some(v) = req.get("style_enabled").and_then(Value::as_bool) {
                        state.style_enabled = v;
                    }
                    if let Some(list) = req.get("scope").and_then(Value::as_array) {
                        let mut scope: Vec<String> = Vec::new();
                        for value in list {
                            let Some(text) = value.as_str() else {
                                bail!("invalid_arguments: 学习范围只能是联系人标识字符串");
                            };
                            let text = text.trim();
                            if text.is_empty() || text.chars().count() > 200 {
                                bail!("invalid_arguments: 学习范围联系人标识不合法");
                            }
                            if !scope.iter().any(|item| item == text) {
                                scope.push(text.to_string());
                            }
                        }
                        if scope.len() > 128 {
                            bail!("invalid_arguments: 学习范围联系人过多");
                        }
                        state.scope = scope;
                    }
                    let now_ts = now();
                    save_operator_conn(conn, &state)?;
                    conn.execute(
                        "INSERT INTO learning_state(workspace_id, account_id, operator_id, operator_confirmed, enabled, paused, style_enabled, scope_json, active_profile_version, consent_epoch, updated_at)
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,1,?10)
                         ON CONFLICT(workspace_id, account_id) DO UPDATE SET
                           operator_id=excluded.operator_id,
                           operator_confirmed=excluded.operator_confirmed,
                           enabled=excluded.enabled,
                           paused=excluded.paused,
                           style_enabled=excluded.style_enabled,
                           scope_json=excluded.scope_json,
                           active_profile_version=excluded.active_profile_version,
                           updated_at=excluded.updated_at",
                        params![
                            state.workspace_id,
                            state.account_id,
                            state.operator_id,
                            state.operator_confirmed as i64,
                            state.enabled as i64,
                            state.paused as i64,
                            state.style_enabled as i64,
                            serde_json::to_string(&state.scope)?,
                            state.active_profile_version,
                            now_ts
                        ],
                    )?;
                    build_status_conn(conn, &ws, &acct, role.as_deref())
                })
                .await
        }
        "brain-learning-analyze" => {
            store
                .run(move |conn| {
                    let state = ensure_state_conn(conn, &ws, &acct)?;
                    apply_analysis_conn(conn, &state)?;
                    build_status_conn(conn, &ws, &acct, role.as_deref())
                })
                .await
        }
        "brain-learning-approve" => {
            let candidate_id = req
                .get("candidate_id")
                .and_then(Value::as_str)
                .context("invalid_arguments: 缺少 candidate_id")?
                .to_string();
            store
                .run(move |conn| {
                    let state = ensure_state_conn(conn, &ws, &acct)?;
                    let changed = conn.execute(
                        "UPDATE learning_candidates SET status='approved', locked=1, updated_at=?1
                         WHERE candidate_id=?2 AND workspace_id=?3 AND account_id=?4 AND operator_id=?5
                           AND status IN ('candidate','needs_review','approved','disabled')",
                        params![now(), candidate_id, state.workspace_id, state.account_id, state.operator_id],
                    )?;
                    if changed == 0 {
                        bail!("not_found: 候选习惯不存在或状态不可采用");
                    }
                    publish_profile_conn(conn, &state)?;
                    build_status_conn(conn, &ws, &acct, role.as_deref())
                })
                .await
        }
        "brain-learning-reject" => {
            let candidate_id = req
                .get("candidate_id")
                .and_then(Value::as_str)
                .context("invalid_arguments: 缺少 candidate_id")?
                .to_string();
            store
                .run(move |conn| {
                    let state = ensure_state_conn(conn, &ws, &acct)?;
                    let old: Option<(String, String)> = conn
                        .query_row(
                            "SELECT candidate_key, status FROM learning_candidates
                             WHERE candidate_id=?1 AND workspace_id=?2 AND account_id=?3 AND operator_id=?4",
                            params![candidate_id, state.workspace_id, state.account_id, state.operator_id],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    let Some((key, old_status)) = old else {
                        bail!("not_found: 候选习惯不存在");
                    };
                    if old_status != "rejected" {
                        let ts = now();
                        conn.execute(
                            "UPDATE learning_candidates SET status='rejected', updated_at=?1 WHERE candidate_id=?2",
                            params![ts, candidate_id],
                        )?;
                        conn.execute(
                            "INSERT INTO learning_suppressions(workspace_id, account_id, operator_id, candidate_key, created_at)
                             VALUES(?1,?2,?3,?4,?5) ON CONFLICT(workspace_id, account_id, operator_id, candidate_key) DO UPDATE SET created_at=excluded.created_at",
                            params![state.workspace_id, state.account_id, state.operator_id, key, ts],
                        )?;
                        if old_status == "approved" {
                            publish_profile_conn(conn, &state)?;
                        }
                    }
                    build_status_conn(conn, &ws, &acct, role.as_deref())
                })
                .await
        }
        "brain-learning-disable" => {
            let candidate_id = req
                .get("candidate_id")
                .and_then(Value::as_str)
                .context("invalid_arguments: 缺少 candidate_id")?
                .to_string();
            store
                .run(move |conn| {
                    let state = ensure_state_conn(conn, &ws, &acct)?;
                    let old_status: Option<String> = conn
                        .query_row(
                            "SELECT status FROM learning_candidates WHERE candidate_id=?1 AND workspace_id=?2 AND account_id=?3 AND operator_id=?4",
                            params![candidate_id, state.workspace_id, state.account_id, state.operator_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(old_status) = old_status else {
                        bail!("not_found: 已学会项不存在");
                    };
                    if old_status == "disabled" { return build_status_conn(conn,&ws,&acct,role.as_deref()); }
                    if old_status != "approved" && old_status != "needs_review" {
                        bail!("not_found: 当前状态不可停用");
                    }
                    conn.execute(
                        "UPDATE learning_candidates SET status='disabled', updated_at=?1 WHERE candidate_id=?2",
                        params![now(), candidate_id],
                    )?;
                    publish_profile_conn(conn, &state)?;
                    build_status_conn(conn, &ws, &acct, role.as_deref())
                })
                .await
        }
        "brain-learning-update" => {
            let candidate_id = req
                .get("candidate_id")
                .and_then(Value::as_str)
                .context("invalid_arguments: 缺少 candidate_id")?
                .to_string();
            let title = req.get("title").and_then(Value::as_str).map(|s| s.trim().to_string());
            let description = req.get("description").and_then(Value::as_str).map(|s| s.trim().to_string());
            if let Some(t) = &title {
                if t.is_empty() || t.chars().count() > 80 {
                    bail!("invalid_arguments: 标题长度需为 1-80 字");
                }
            }
            if let Some(d) = &description {
                if d.is_empty() || d.chars().count() > 500 || is_risky_sales_text(d) {
                    bail!("invalid_arguments: 说明长度需为 1-500 字");
                }
            }
            store
                .run(move |conn| {
                    let state = ensure_state_conn(conn, &ws, &acct)?;
                    let old_status: Option<String> = conn
                        .query_row(
                            "SELECT status FROM learning_candidates WHERE candidate_id=?1 AND workspace_id=?2 AND account_id=?3 AND operator_id=?4",
                            params![candidate_id, state.workspace_id, state.account_id, state.operator_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(old_status) = old_status else {
                        bail!("not_found: 候选习惯不存在");
                    };
                    if let Some(title) = title {
                        conn.execute(
                            "UPDATE learning_candidates SET title=?1, updated_at=?2 WHERE candidate_id=?3",
                            params![title, now(), candidate_id],
                        )?;
                    }
                    if let Some(description) = description {
                        conn.execute(
                            "UPDATE learning_candidates SET description=?1, candidate_key=CASE WHEN candidate_key LIKE 'teach:%' THEN 'manual:' || candidate_id ELSE candidate_key END, rule_json=CASE WHEN kind='expression' THEN json_set(rule_json,'$.instruction',?1) ELSE rule_json END, updated_at=?2 WHERE candidate_id=?3",
                            params![description, now(), candidate_id],
                        )?;
                    }
                    if old_status == "approved" {
                        publish_profile_conn(conn, &state)?;
                    }
                    build_status_conn(conn, &ws, &acct, role.as_deref())
                })
                .await
        }
        "brain-learning-rollback" => {
            let version = req
                .get("version")
                .and_then(Value::as_i64)
                .context("invalid_arguments: 缺少 version")?;
            store
                .run(move |conn| {
                    let state = ensure_state_conn(conn, &ws, &acct)?;
                    let exists: Option<i64> = conn
                        .query_row(
                            "SELECT version FROM learning_profile_versions WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3 AND version=?4",
                            params![state.workspace_id, state.account_id, state.operator_id, version],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if exists.is_none() {
                        bail!("not_found: 版本不存在");
                    }
                    let tx=conn.transaction()?;
                    let mut snapshot=state.clone();
                    snapshot.active_profile_version=version;
                    let doc=active_profile_conn(&tx,&snapshot)?.context("missing profile")?;
                    let items=doc["items"].as_array().context("invalid profile")?;
                    tx.execute("UPDATE learning_candidates SET status='disabled' WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3 AND status='approved'",params![ws,acct,state.operator_id])?;
                    for item in items {
                        let rule=if item["kind"]=="expression" {json!({"instruction":item["instruction"]})} else {item["rule"].clone()};
                        let n=tx.execute("UPDATE learning_candidates SET status='approved',locked=1,title=?1,description=?2,rule_json=?3 WHERE candidate_id=?4 AND workspace_id=?5 AND account_id=?6 AND operator_id=?7", params![item["title"].as_str(),item["description"].as_str(),rule.to_string(),item["candidate_id"].as_str(),ws,acct,state.operator_id])?;
                        if n!=1 {bail!("stale_candidate: 原习惯已删除");}
                    }
                    tx.execute(
                        "UPDATE learning_state SET active_profile_version=?1, updated_at=?2 WHERE workspace_id=?3 AND account_id=?4",
                        params![version, now(), state.workspace_id, state.account_id],
                    )?;
                    tx.execute(
                        "UPDATE learning_operators SET active_version=?1, updated_at=?2 WHERE workspace_id=?3 AND account_id=?4 AND operator_id=?5",
                        params![version, now(), state.workspace_id, state.account_id, state.operator_id],
                    )?;
                    tx.commit()?;
                    build_status_conn(conn, &ws, &acct, role.as_deref())
                })
                .await
        }
        "brain-learning-undo-batch" => {
            let batch_id = req
                .get("batch_id")
                .and_then(Value::as_str)
                .context("invalid_arguments: 缺少 batch_id")?
                .to_string();
            store
                .run(move |conn| {
                    let state = ensure_state_conn(conn, &ws, &acct)?;
                    let status: Option<String> = conn
                        .query_row(
                            "SELECT status FROM learning_batches WHERE batch_id=?1 AND workspace_id=?2 AND account_id=?3 AND operator_id=?4",
                            params![batch_id, state.workspace_id, state.account_id, state.operator_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    let Some(status) = status else {
                        bail!("not_found: 导入批次不存在");
                    };
                    if status == "undone" {
                        bail!("invalid_arguments: 该批次已撤回");
                    }
                    let tx = conn.transaction()?;
                    tx.execute(
                        "DELETE FROM learning_samples WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3 AND batch_id=?4",
                        params![state.workspace_id, state.account_id, state.operator_id, batch_id],
                    )?;
                    tx.execute(
                        "UPDATE learning_batches SET status='undone', undone_at=?1 WHERE batch_id=?2",
                        params![now(), batch_id],
                    )?;
                    tx.commit()?;
                    apply_analysis_conn(conn, &state)?;
                    build_status_conn(conn, &ws, &acct, role.as_deref())
                })
                .await
        }
        "brain-learning-clear" => {
            store
                .run(move |conn| {
                    let state = ensure_state_conn(conn, &ws, &acct)?;
                    let tx = conn.transaction()?;
                    for table in [
                        "learning_samples",
                        "learning_drafts",
                        "learning_candidates",
                        "learning_profile_versions",
                        "learning_suppressions",
                        "learning_batches",
                    ] {
                        tx.execute(
                            &format!("DELETE FROM {table} WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3"),
                            params![state.workspace_id, state.account_id, state.operator_id],
                        )?;
                    }
                    tx.execute(
                        "UPDATE learning_state SET active_profile_version=0, paused=0, updated_at=?1 WHERE workspace_id=?2 AND account_id=?3",
                        params![now(), state.workspace_id, state.account_id],
                    )?;
                    tx.execute(
                        "DELETE FROM learning_operators WHERE workspace_id=?1 AND account_id=?2 AND operator_id=?3",
                        params![state.workspace_id, state.account_id, state.operator_id],
                    )?;
                    tx.commit()?;
                    build_status_conn(conn, &ws, &acct, role.as_deref())
                })
                .await
        }
        "brain-learning-import-preview" => {
            let format = req.get("format").and_then(Value::as_str).unwrap_or("txt").to_string();
            let source_name = req
                .get("source_name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("导入记录")
                .to_string();
            let sales_speaker = req.get("sales_speaker").and_then(Value::as_str);
            let content = load_import_content(req)?;
            let parsed = parse_import(&format, &content, &source_name, sales_speaker)?;
            Ok(import_preview_json(&parsed, &source_name, &format))
        }
        "brain-learning-import" => {
            let format = req.get("format").and_then(Value::as_str).unwrap_or("txt").to_string();
            let source_name = req
                .get("source_name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("导入记录")
                .to_string();
            let sales_speaker = req
                .get("sales_speaker")
                .and_then(Value::as_str)
                .map(str::to_string);
            let content = load_import_content(req)?;
            store
                .run(move |conn| {
                    let parsed = parse_import(&format, &content, &source_name, sales_speaker.as_deref())?;
                    if parsed.samples.is_empty() {
                        bail!("import_empty: 未解析到可用的真人对话样本");
                    }
                    let state = ensure_state_conn(conn, &ws, &acct)?;
                    let batch_id = new_id();
                    let ts = now();
                    let tx = conn.transaction()?;
                    let mut inserted = 0i64;
                    let mut duplicates = 0i64;
                    for sample in &parsed.samples {
                        let changed = tx.execute(
                            "INSERT OR IGNORE INTO learning_samples(sample_id, workspace_id, account_id, operator_id, source, batch_id, contact_key, contact_label, scene, customer_text, sales_text, occurred_at, workday, status, source_event, created_at, updated_at)
                             VALUES(?1,?2,?3,?4,'import',?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
                            params![
                                new_id(),
                                state.workspace_id,
                                state.account_id,
                                state.operator_id,
                                batch_id,
                                sample.contact_key,
                                sample.contact_label,
                                sample.scene,
                                sample.customer_text,
                                sample.sales_text,
                                sample.occurred_at,
                                sample.workday,
                                sample.status,
                                sample.source_event,
                                ts,
                                ts
                            ],
                        )?;
                        if changed > 0 {
                            inserted += 1;
                        } else {
                            duplicates += 1;
                        }
                    }
                    let mut issues = parsed.issues.clone();
                    if duplicates > 0 {
                        issues.push(format!("检测到 {duplicates} 条重复样本（相同来源与事件 ID），已自动去重"));
                    }
                    tx.execute(
                        "INSERT INTO learning_batches(batch_id, workspace_id, account_id, operator_id, source_name, format, total_rows, imported_samples, skipped_rows, issues_json, status, created_at)
                         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'imported',?11)",
                        params![
                            batch_id,
                            state.workspace_id,
                            state.account_id,
                            state.operator_id,
                            source_name,
                            format,
                            parsed.total_rows as i64,
                            inserted,
                            parsed.skipped_rows as i64,
                            serde_json::to_string(&issues)?,
                            ts
                        ],
                    )?;
                    tx.commit()?;
                    apply_analysis_conn(conn, &state)?;
                    build_status_conn(conn, &ws, &acct, role.as_deref())
                })
                .await
        }
        "brain-learning-add-demo" => {
            let customer_text = req
                .get("customer_text")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("invalid_arguments: 缺少客户问题")?
                .to_string();
            let sales_reply = req
                .get("sales_reply")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("invalid_arguments: 缺少本人回复")?
                .to_string();
            let scene = req
                .get("scene")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if let Some(scene) = &scene {
                if !SCENES.contains(&scene.as_str()) {
                    bail!("invalid_arguments: 未知场景");
                }
            }
            store
                .run(move |conn| {
                    let state = ensure_state_conn(conn, &ws, &acct)?;
                    let customer = sanitize_text(&customer_text, MAX_TEXT_CHARS);
                    let sales = sanitize_text(&sales_reply, MAX_TEXT_CHARS);
                    if customer.is_empty() || sales.is_empty() {
                        bail!("invalid_arguments: 客户问题与本人回复不能为空");
                    }
                    let scene = scene.unwrap_or_else(|| infer_scene(&customer, &sales));
                    let risky = is_risky_sales_text(&sales);
                    let ts = now();
                    conn.execute(
                        "INSERT INTO learning_samples(sample_id, workspace_id, account_id, operator_id, source, batch_id, contact_key, contact_label, scene, customer_text, sales_text, occurred_at, workday, status, source_event, created_at, updated_at)
                         VALUES(?1,?2,?3,?4,'manual_demo','','demo','手工示范',?5,?6,?7,?8,?9,?10,?11,?12,?13)",
                        params![
                            new_id(),
                            state.workspace_id,
                            state.account_id,
                            state.operator_id,
                            scene,
                            customer,
                            sales,
                            ts,
                            workday_from_ts(ts),
                            if risky { "needs_review" } else { "approved" },
                            new_id(),
                            ts,
                            ts
                        ],
                    )?;
                    apply_analysis_conn(conn, &state)?;
                    build_status_conn(conn, &ws, &acct, role.as_deref())
                })
                .await
        }
        "brain-learning-preview" => {
            let state = load_state(store, &ws).await?;
            let Some(state) = state else {
                return Ok(json!({"scene": "general", "applies": false, "items": [], "note": "尚未确认使用人或启用学习画像"}));
            };
            let scene = req
                .get("customer_text")
                .and_then(Value::as_str)
                .map(|text| infer_scene(text, ""))
                .unwrap_or_else(|| "general".into());
            let applies = state.enabled
                && state.style_enabled
                && state.operator_confirmed
                && state.active_profile_version > 0;
            let items = if applies {
                let state_for_items = state.clone();
                store
                    .run(move |conn| {
                        let Some(profile) = active_profile_conn(conn, &state_for_items)? else {
                            return Ok(json!([]));
                        };
                        Ok(profile.get("items").cloned().unwrap_or_else(|| json!([])))
                    })
                    .await?
            } else {
                json!([])
            };
            Ok(json!({
                "scene": scene,
                "applies": applies,
                "profile_version": state.active_profile_version,
                "items": items,
                "note": "试写仅预览将参考的表达习惯与场景策略，不发送消息、不写记忆、不调用外部工具。",
            }))
        }
        other => bail!("invalid_arguments: 未知学习动作 {other}"),
    }
}

// ---------------------------------------------------------------------------
// 运行时接入：草稿、填入、实际发送观察与画像注入
// ---------------------------------------------------------------------------

pub async fn record_draft(
    store: &std::sync::Arc<Store>,
    workspace_id: &str,
    account_id: &str,
    contact_key: &str,
    recipient: &str,
    customer_text: &str,
    suggestions: Vec<(String, String)>,
) -> Result<Option<String>> {
    let ws = workspace_id.to_string();
    let acct = account_id.to_string();
    let contact_key = contact_key.to_string();
    let recipient = recipient.to_string();
    let customer_text = sanitize_text(customer_text, 4000);
    let suggestions_json = serde_json::to_string(
        &suggestions
            .iter()
            .map(|(label, text)| json!({"label": label, "reply_text": text}))
            .collect::<Vec<_>>(),
    )?;
    store
        .run(move |conn| {
            let state = ensure_state_conn(conn, &ws, &acct)?;
            let draft_id = new_id();
            let ts = now();
            conn.execute(
                "INSERT INTO learning_drafts(draft_id, workspace_id, account_id, operator_id, contact_key, recipient, customer_text, suggestions_json, status, created_at, updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'generated',?9,?9)",
                params![
                    draft_id,
                    state.workspace_id,
                    state.account_id,
                    state.operator_id,
                    contact_key,
                    recipient,
                    customer_text,
                    suggestions_json,
                    ts
                ],
            )?;
            Ok(Some(draft_id))
        })
        .await
}

pub async fn record_fill(
    store: &std::sync::Arc<Store>,
    draft_id: &str,
    filled_text: &str,
) -> Result<()> {
    let draft_id = draft_id.to_string();
    let filled_text = filled_text.to_string();
    store
        .run(move |conn| {
            let suggestions: Option<String> = conn
                .query_row(
                    "SELECT suggestions_json FROM learning_drafts WHERE draft_id=?1",
                    params![draft_id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(suggestions) = suggestions else {
                return Ok(());
            };
            let list: Vec<Value> = serde_json::from_str(&suggestions).unwrap_or_default();
            let target = compact(&filled_text);
            let chosen = list.iter().position(|item| {
                item.get("reply_text")
                    .and_then(Value::as_str)
                    .map(|text| compact(text) == target)
                    .unwrap_or(false)
            });
            let ts = now();
            conn.execute(
                "UPDATE learning_drafts SET status='filled', filled_text=?1, chosen_index=?2, filled_at=?3, updated_at=?3 WHERE draft_id=?4",
                params![filled_text, chosen.map(|i| i as i64), ts, draft_id],
            )?;
            Ok(())
        })
        .await
}

pub async fn abandon_draft(store: &std::sync::Arc<Store>, draft_id: &str) -> Result<()> {
    let draft_id = draft_id.to_string();
    store
        .run(move |conn| {
            conn.execute(
                "UPDATE learning_drafts SET status='abandoned', updated_at=?1 WHERE draft_id=?2 AND status IN ('filled','generated')",
                params![now(), draft_id],
            )?;
            Ok(())
        })
        .await
}

/// 观察到实际发送后的处理：
/// - 与填入内容一致 → 仅记直接采纳，不作为本人语言样本；
/// - 在微信输入框内被改稿后发出 → 作为人工改稿样本（需当前联系人/账号在授权观察范围且已确认使用人）；
/// - 未确认使用人、暂停学习或联系人不在范围 → 只更新草稿状态，不学习。
pub async fn observe_sent(
    store: &std::sync::Arc<Store>,
    draft_id: &str,
    final_text: &str,
) -> Result<bool> {
    let draft_id = draft_id.to_string();
    let final_text = final_text.to_string();
    store
        .run(move |conn| {
            let row = conn
                .query_row(
                    "SELECT workspace_id, account_id, operator_id, contact_key, recipient, customer_text, filled_text FROM learning_drafts WHERE draft_id=?1",
                    params![draft_id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?,
                            r.get::<_, String>(5)?,
                            r.get::<_, String>(6)?,
                        ))
                    },
                )
                .optional()?;
            let Some((ws, acct, op, contact_key, recipient, customer_text, filled_text)) = row else {
                return Ok(false);
            };
            let ts = now();
            let same = compact(&final_text) == compact(&filled_text);
            if same {
                conn.execute(
                    "UPDATE learning_drafts SET status='direct_adopt', final_text=?1, observed_at=?2, updated_at=?2 WHERE draft_id=?3",
                    params![final_text, ts, draft_id],
                )?;
                return Ok(false);
            }
            conn.execute(
                "UPDATE learning_drafts SET status='edited_sent', final_text=?1, observed_at=?2, updated_at=?2 WHERE draft_id=?3",
                params![final_text, ts, draft_id],
            )?;
            let Some(state) = load_state_conn(conn, &ws)? else {
                return Ok(false);
            };
            if state.account_id != acct
                || state.operator_id != op
                || !state.enabled
                || state.paused
                || !state.operator_confirmed
            {
                return Ok(false);
            }
            let identifiers = vec![contact_key.clone(), recipient.clone()];
            if !scope_permits(&state, &identifiers) {
                return Ok(false);
            }
            let sales = sanitize_text(&final_text, MAX_TEXT_CHARS);
            if sales.trim().is_empty() {
                return Ok(false);
            }
            let customer = sanitize_text(&customer_text, MAX_TEXT_CHARS);
            let risky = is_risky_sales_text(&sales);
            let scene = infer_scene(&customer, &sales);
            let ts = now();
            let inserted = conn.execute(
                "INSERT OR IGNORE INTO learning_samples(sample_id, workspace_id, account_id, operator_id, source, batch_id, contact_key, contact_label, scene, customer_text, sales_text, occurred_at, workday, status, source_event, created_at, updated_at)
                 VALUES(?1,?2,?3,?4,'observed_edit','',?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?14)",
                params![
                    new_id(),
                    state.workspace_id,
                    state.account_id,
                    state.operator_id,
                    contact_key,
                    recipient,
                    scene,
                    customer,
                    sales,
                    ts,
                    workday_from_ts(ts),
                    if risky { "needs_review" } else { "approved" },
                    draft_id,
                    ts
                ],
            )?;
            if inserted > 0 {
                apply_analysis_conn(conn, &state)?;
                Ok(true)
            } else {
                Ok(false)
            }
        })
        .await
}

/// 生成运行时注入的已发布学习画像；只读取当前工作区已确认使用人的 active version 快照。
pub async fn learning_note(
    store: &std::sync::Arc<Store>,
    workspace_id: &str,
) -> Result<Option<Value>> {
    let ws = workspace_id.to_string();
    store
        .run(move |conn| {
            let Some(state) = load_state_conn(conn, &ws)? else {
                return Ok(None);
            };
            if !state.enabled || !state.style_enabled || !state.operator_confirmed {
                return Ok(None);
            }
            let Some(profile) = active_profile_conn(conn, &state)? else {
                return Ok(None);
            };
            let items = profile.get("items").cloned().unwrap_or_else(|| json!([]));
            if items.as_array().map(|list| list.is_empty()).unwrap_or(true) {
                return Ok(None);
            }
            Ok(Some(json!({
                "kind": "learning_profile",
                "profile_version": profile.get("version").cloned().unwrap_or(json!(0)),
                "operator_id": state.operator_id,
                "items": items,
                "contract": "以下为销售本人已审核启用的表达习惯与沟通顺序策略，仅作表达参考；不得改变业务事实、价格、库存、交期、政策或工具权限；不得据此虚构已核实、已发送或已批准；与业务知识或当前会话事实冲突时以当前事实为准；不要向客户提及学习画像。"
            })))
        })
        .await
}

/// 清理已失效的待发送关联：会话切换时放弃旧草稿观察。
pub async fn expire_draft_observation(store: &std::sync::Arc<Store>, draft_id: &str) -> Result<()> {
    abandon_draft(store, draft_id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foundation::knowledge::{
        record_human_feedback_case, record_pending_fill_case, search_dialogue_cases,
    };

    fn sample_csv() -> String {
        let contacts = ["客户A", "客户B", "客户C", "客户D"];
        let days = ["2027-01-01", "2027-01-02", "2027-01-03"];
        let mut out = String::from("source_thread,source_event_id,occurred_at,speaker,text\n");
        for (ci, contact) in contacts.iter().enumerate() {
            for (di, day) in days.iter().enumerate() {
                out.push_str(&format!(
                    "{contact},{contact}-q-{di},{day} 10:0{di}:00,客户,为什么100个比500个贵？\n"
                ));
                out.push_str(&format!(
                    "{contact},{contact}-a-{di},{day} 10:0{di}:30,我,100个和500个是两个数量档，100个单价13.80元，500个单价12.47元，每个相差1.33元，表里没有其他费用，您看按哪个数量确认呢？\n"
                ));
                let _ = ci;
            }
        }
        out
    }

    async fn confirmed_store() -> (std::sync::Arc<Store>, String) {
        let store = Store::memory();
        let status = handle_action(
            &store,
            "ws1",
            "acct",
            Some("role-1"),
            "brain-learning-set",
            &json!({"operator_id": "本人", "operator_confirmed": true, "scope": ["stable-1", "客户甲"]}),
        )
        .await
        .unwrap();
        assert_eq!(status["setup"]["operator_confirmed"], true);
        (store, "ws1".to_string())
    }

    #[tokio::test]
    async fn modes_share_only_confirmed_scoped_habits() {
        let root = std::env::temp_dir().join(new_id());
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("test.sqlite3");
        let store = Store::open(&path).unwrap();
        let req = json!({"operator_id":"本人","operator_confirmed":true,"style_enabled":false});
        handle_action(&store, "s", "a", Some("r"), "brain-learning-set", &req)
            .await
            .unwrap();
        let teach = json!({"confirmed":true,"operator_id":"本人","instruction":"先说结论"});
        handle_action(&store, "s", "a", Some("r"), "brain-learning-teach", &teach)
            .await
            .unwrap();
        assert!(learning_note(&store, "s").await.unwrap().is_none());
        assert!(
            read_auto_habits(&path, "s", "a")
                .unwrap()
                .contains("先说结论")
        );
        assert!(read_auto_habits(&path, "s", "b").is_none());
        assert!(read_auto_habits(&path, "other", "a").is_none());
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn teach_once_and_rollback_does_not_resurrect() {
        let (store, ws) = confirmed_store().await;
        let call = |action, req| handle_action(&store, &ws, "acct", Some("role-1"), action, req);
        let teach = |text: &str| json!({"confirmed":true,"operator_id":"本人","instruction":text});
        let first = teach("语气自然");
        call("brain-learning-teach", &first).await.unwrap();
        call("brain-learning-teach", &first).await.unwrap();
        let second = teach("先问时间");
        call("brain-learning-teach", &second).await.unwrap();
        let back = json!({"version":1});
        call("brain-learning-rollback", &back).await.unwrap();
        let third = teach("用短句");
        call("brain-learning-teach", &third).await.unwrap();
        let note = learning_note(&store, &ws).await.unwrap().unwrap();
        assert_eq!(note["items"].as_array().unwrap().len(), 2);
        assert!(!note.to_string().contains("先问时间"));
    }

    fn candidate_id(status: &Value, key: &str) -> String {
        status["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["candidate_key"] == key)
            .unwrap_or_else(|| panic!("candidate {key} not found in {}", status["candidates"]))["candidate_id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[tokio::test]
    async fn pending_drafts_are_isolated_from_published_cases() {
        let store = Store::memory();
        record_human_feedback_case(
            &store,
            "default",
            "报价咨询",
            "这款报价多少？",
            "这款报价是100个13.8元。",
            "亲切专业",
        )
        .await
        .unwrap();
        record_pending_fill_case(
            &store,
            "default",
            "销售助手草稿",
            "这款报价多少？",
            "这款报价我帮您确认一下。",
            "客户甲",
        )
        .await
        .unwrap();
        let cases = search_dialogue_cases(&store, "default", "报价多少", 10)
            .await
            .unwrap();
        assert_eq!(cases.len(), 1, "未确认的填入草稿不应进入案例检索");
        assert!(cases[0].verified_by_human);
        assert_eq!(cases[0].outcome, "human_accepted");
    }

    #[tokio::test]
    async fn learning_pipeline_requires_thresholds_and_human_approval() {
        let (store, ws) = confirmed_store().await;
        let csv = sample_csv();
        let preview = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-import-preview",
            &json!({"source_name": "历史对话.csv", "format": "csv", "content": csv}),
        )
        .await
        .unwrap();
        assert_eq!(preview["total_rows"], 24);
        assert_eq!(preview["parsed_samples"], 12);
        assert_eq!(preview["risky_samples"], 0);

        let status = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-import",
            &json!({"source_name": "历史对话.csv", "format": "csv", "content": csv, "confirm": true}),
        )
        .await
        .unwrap();
        assert_eq!(status["samples"]["total"], 12);
        assert_eq!(status["samples"]["approved"], 12);
        assert_eq!(status["samples"]["distinct_friends"], 4);
        assert_eq!(status["samples"]["active_days"], 3);
        assert_eq!(status["batches"][0]["imported_samples"], 12);
        assert_eq!(status["versions"].as_array().unwrap().len(), 0);
        assert!(learning_note(&store, &ws).await.unwrap().is_none());

        let keys: Vec<String> = status["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["candidate_key"].as_str().unwrap().to_string())
            .collect();
        for expected in [
            "expression:concise",
            "expression:formal_you",
            "expression:no_greeting",
            "expression:ask_confirm",
            "strategy:price_objection:explain_tiers",
        ] {
            assert!(
                keys.iter().any(|k| k == expected),
                "missing candidate {expected}: {keys:?}"
            );
        }
        let concise = candidate_id(&status, "expression:concise");
        let strategy = candidate_id(&status, "strategy:price_objection:explain_tiers");
        assert_eq!(status["candidates"][0]["support"], 12);
        assert_eq!(status["profile"], Value::Null);

        // 人工采用表达习惯 → 发布版本 1
        let status = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-approve",
            &json!({"candidate_id": concise}),
        )
        .await
        .unwrap();
        assert_eq!(status["setup"]["active_version"], 1);
        assert_eq!(status["profile"]["items"].as_array().unwrap().len(), 1);
        let note = learning_note(&store, &ws).await.unwrap().unwrap();
        assert_eq!(note["kind"], "learning_profile");
        assert_eq!(note["profile_version"], 1);
        assert!(
            note["items"][0]["instruction"]
                .as_str()
                .unwrap()
                .contains("简洁")
        );

        // 采用策略 → 发布版本 2；运行时只读取已发布快照
        let status = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-approve",
            &json!({"candidate_id": strategy}),
        )
        .await
        .unwrap();
        assert_eq!(status["setup"]["active_version"], 2);
        let note = learning_note(&store, &ws).await.unwrap().unwrap();
        assert_eq!(note["items"].as_array().unwrap().len(), 2);
        assert!(note["items"].as_array().unwrap().iter().any(|item| {
            item["rule"]["steps"]
                .as_array()
                .is_some_and(|steps| steps.len() == 3)
        }));

        // 忽略候选 → 写入抑制；再次分析不会重新提出
        let ignore_id = candidate_id(&status, "expression:no_greeting");
        let status = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-reject",
            &json!({"candidate_id": ignore_id}),
        )
        .await
        .unwrap();
        assert!(
            status["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["candidate_key"] != "expression:no_greeting")
        );
        let status = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-analyze",
            &json!({}),
        )
        .await
        .unwrap();
        assert!(
            status["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["candidate_key"] != "expression:no_greeting")
        );
        assert!(
            status["learned"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["candidate_key"] != "expression:no_greeting")
        );

        // 回退到版本 1：运行时画像立即只包含当时的 1 条
        let status = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-rollback",
            &json!({"version": 1}),
        )
        .await
        .unwrap();
        assert_eq!(status["setup"]["active_version"], 1);
        let note = learning_note(&store, &ws).await.unwrap().unwrap();
        assert_eq!(note["items"].as_array().unwrap().len(), 1);

        // 停用已学会项 → 新版本移除；全部停用后不再注入
        let status = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-disable",
            &json!({"candidate_id": concise}),
        )
        .await
        .unwrap();
        let active = status["setup"]["active_version"].as_i64().unwrap();
        assert!(active >= 3);
        let status = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-disable",
            &json!({"candidate_id": strategy}),
        )
        .await
        .unwrap();
        assert!(
            status["learned"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["status"] == "disabled")
        );
        assert!(learning_note(&store, &ws).await.unwrap().is_none());

        // 撤回导入批次后样本与候选清理
        let batch_id = status["batches"][0]["batch_id"]
            .as_str()
            .unwrap()
            .to_string();
        let status = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-undo-batch",
            &json!({"batch_id": batch_id}),
        )
        .await
        .unwrap();
        assert_eq!(status["batches"][0]["status"], "undone");
        assert_eq!(status["samples"]["total"], 0);
        assert!(status["candidates"].as_array().unwrap().is_empty());
        assert!(
            status["learned"]
                .as_array()
                .unwrap()
                .iter()
                .all(|item| item["status"] == "disabled")
        );

        // 清空学习数据
        let status = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-clear",
            &json!({}),
        )
        .await
        .unwrap();
        assert_eq!(status["setup"]["active_version"], 0);
        assert_eq!(status["samples"]["total"], 0);
        assert_eq!(status["versions"].as_array().unwrap().len(), 0);
    }

    #[tokio::test]
    async fn small_or_risky_samples_do_not_become_long_term_habits() {
        let (store, ws) = confirmed_store().await;
        let demo = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-add-demo",
            &json!({"customer_text": "在吗？想了解产品", "sales_reply": "您好，这款有500ml和1L两种规格，您需要哪种？"}),
        )
        .await
        .unwrap();
        assert_eq!(demo["samples"]["total"], 1);
        assert!(
            demo["candidates"].as_array().unwrap().is_empty(),
            "少于门槛的示范不生成长期习惯"
        );
        let risky = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-add-demo",
            &json!({"customer_text": "能便宜点吗？", "sales_reply": "保证今天全额退款，绝对最低价！"}),
        )
        .await
        .unwrap();
        assert_eq!(risky["samples"]["needs_review"], 1);
        assert_eq!(risky["samples"]["approved"], 1);
        assert!(risky["candidates"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn observed_human_edit_is_learned_only_after_sent_and_only_in_scope() {
        let (store, ws) = confirmed_store().await;
        let draft = record_draft(
            &store,
            &ws,
            "acct",
            "stable-1",
            "客户甲",
            "价格能便宜吗？",
            vec![(
                "回复 1".into(),
                "这款100个单价13.8元，500个单价12.47元，您看需要多少个？".into(),
            )],
        )
        .await
        .unwrap()
        .unwrap();
        record_fill(
            &store,
            &draft,
            "这款100个单价13.8元，500个单价12.47元，您看需要多少个？",
        )
        .await
        .unwrap();
        // 填入后尚未实际发送：不产生样本
        let status = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-status",
            &json!({}),
        )
        .await
        .unwrap();
        assert_eq!(status["samples"]["total"], 0);
        assert_eq!(status["drafts"]["filled"], 1);
        assert_eq!(status["drafts"]["edited_sent"], 0);

        // 用户在微信输入框中改稿后发出（与填入不同）→ 人工改稿样本
        let learned = observe_sent(
            &store,
            &draft,
            "这款100个单价13.8元，500个单价12.47元，您看需要多少个？数量多的话我帮您确认一下。",
        )
        .await
        .unwrap();
        assert!(learned);
        let status = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-status",
            &json!({}),
        )
        .await
        .unwrap();
        assert_eq!(status["samples"]["total"], 1);
        assert_eq!(status["samples"]["recent"][0]["source"], "observed_edit");
        assert_eq!(status["drafts"]["edited_sent"], 1);
        assert_eq!(status["drafts"]["filled"], 0);

        // 原封不动发出 → 仅记直接采纳，不作为本人语言样本
        let draft2 = record_draft(
            &store,
            &ws,
            "acct",
            "stable-1",
            "客户甲",
            "有货吗？",
            vec![("回复 1".into(), "有的，您需要多少个？".into())],
        )
        .await
        .unwrap()
        .unwrap();
        record_fill(&store, &draft2, "有的，您需要多少个？")
            .await
            .unwrap();
        let learned = observe_sent(&store, &draft2, "有的，您需要多少个？")
            .await
            .unwrap();
        assert!(!learned);
        let status = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-status",
            &json!({}),
        )
        .await
        .unwrap();
        assert_eq!(status["samples"]["total"], 1);
        assert_eq!(status["drafts"]["direct_adopt"], 1);

        // 不在授权观察范围的联系人 → 只更新草稿状态，不学习
        let draft3 = record_draft(
            &store,
            &ws,
            "acct",
            "stable-2",
            "客户乙",
            "价格能便宜吗？",
            vec![(
                "回复 1".into(),
                "这款100个单价13.8元，您看需要多少个？".into(),
            )],
        )
        .await
        .unwrap()
        .unwrap();
        record_fill(&store, &draft3, "这款100个单价13.8元，您看需要多少个？")
            .await
            .unwrap();
        let learned = observe_sent(
            &store,
            &draft3,
            "这款100个单价13.8元，您看需要多少个？我帮您留货。",
        )
        .await
        .unwrap();
        assert!(!learned);
        let status = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-status",
            &json!({}),
        )
        .await
        .unwrap();
        assert_eq!(status["samples"]["total"], 1);

        // 含敏感承诺的改稿只进入待核对，不计入 approved
        let draft4 = record_draft(
            &store,
            &ws,
            "acct",
            "stable-1",
            "客户甲",
            "能退吗？",
            vec![("回复 1".into(), "我帮您核实一下退货流程。".into())],
        )
        .await
        .unwrap()
        .unwrap();
        record_fill(&store, &draft4, "我帮您核实一下退货流程。")
            .await
            .unwrap();
        let _ = observe_sent(&store, &draft4, "保证今天全额退款，您放心。")
            .await
            .unwrap();
        let status = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-status",
            &json!({}),
        )
        .await
        .unwrap();
        assert_eq!(status["samples"]["total"], 2);
        assert_eq!(status["samples"]["needs_review"], 1);
        assert_eq!(status["samples"]["approved"], 1);
    }

    #[tokio::test]
    async fn operator_switch_isolates_samples_and_restores_profile() {
        let (store, ws) = confirmed_store().await;
        let csv = sample_csv();
        let status = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-import",
            &json!({"source_name": "历史对话.csv", "format": "csv", "content": csv}),
        )
        .await
        .unwrap();
        let concise = candidate_id(&status, "expression:concise");
        let status = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-approve",
            &json!({"candidate_id": concise}),
        )
        .await
        .unwrap();
        assert_eq!(status["setup"]["active_version"], 1);
        let preview = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-preview",
            &json!({"customer_text": "为什么100个比500个贵？"}),
        )
        .await
        .unwrap();
        assert_eq!(preview["applies"], true);
        assert_eq!(preview["scene"], "price_objection");
        assert_eq!(preview["items"].as_array().unwrap().len(), 1);

        // 切换到另一位销售：从空样本/空画像开始，不继承上一位的画像
        let other = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-set",
            &json!({"operator_id": "同事B"}),
        )
        .await
        .unwrap();
        assert_eq!(other["setup"]["operator_id"], "同事B");
        assert_eq!(other["setup"]["operator_confirmed"], false);
        assert_eq!(other["setup"]["active_version"], 0);
        assert_eq!(other["samples"]["total"], 0);
        assert!(other["learned"].as_array().unwrap().is_empty());
        assert!(learning_note(&store, &ws).await.unwrap().is_none());

        // 切回本人：恢复其确认状态、发布版本与样本
        let back = handle_action(
            &store,
            &ws,
            "acct",
            Some("role-1"),
            "brain-learning-set",
            &json!({"operator_id": "本人"}),
        )
        .await
        .unwrap();
        assert_eq!(back["setup"]["operator_id"], "本人");
        assert_eq!(back["setup"]["operator_confirmed"], true);
        assert_eq!(back["setup"]["active_version"], 1);
        assert_eq!(back["samples"]["total"], 12);
        let note = learning_note(&store, &ws).await.unwrap().unwrap();
        assert_eq!(note["profile_version"], 1);
    }

    #[tokio::test]
    async fn learning_profile_is_injected_into_notes_only_when_published_and_confirmed() {
        use crate::foundation::{
            ExecutionMode, ToolContext, plugin::PluginHost, rag_plugin::KnowledgeRagPlugin,
            tools::ToolRegistry,
        };
        let store = Store::memory();
        // 未确认使用人时导入 + 采用，但运行时不得注入
        let csv = sample_csv();
        let status = handle_action(
            &store,
            "ws1",
            "acct",
            Some("role-1"),
            "brain-learning-import",
            &json!({"source_name": "历史对话.csv", "format": "csv", "content": csv}),
        )
        .await
        .unwrap();
        let concise = candidate_id(&status, "expression:concise");
        let _ = handle_action(
            &store,
            "ws1",
            "acct",
            Some("role-1"),
            "brain-learning-approve",
            &json!({"candidate_id": concise}),
        )
        .await
        .unwrap();
        assert!(
            learning_note(&store, "ws1").await.unwrap().is_none(),
            "未确认使用人不得注入画像"
        );

        let _ = handle_action(
            &store,
            "ws1",
            "acct",
            Some("role-1"),
            "brain-learning-set",
            &json!({"operator_id": "本人", "operator_confirmed": true}),
        )
        .await
        .unwrap();
        assert!(learning_note(&store, "ws1").await.unwrap().is_some());

        // 暂停学习：停止采集但已启用规则继续可用
        let _ = handle_action(
            &store,
            "ws1",
            "acct",
            Some("role-1"),
            "brain-learning-set",
            &json!({"paused": true}),
        )
        .await
        .unwrap();
        assert!(
            learning_note(&store, "ws1").await.unwrap().is_some(),
            "暂停学习不应停用已批准画像"
        );

        // 停用风格：立即移除运行时注入
        let _ = handle_action(
            &store,
            "ws1",
            "acct",
            Some("role-1"),
            "brain-learning-set",
            &json!({"style_enabled": false}),
        )
        .await
        .unwrap();
        assert!(learning_note(&store, "ws1").await.unwrap().is_none());
        let _ = handle_action(
            &store,
            "ws1",
            "acct",
            Some("role-1"),
            "brain-learning-set",
            &json!({"style_enabled": true, "paused": false}),
        )
        .await
        .unwrap();

        let mut tools = ToolRegistry::default();
        let mut host = PluginHost::default();
        host.register(
            std::sync::Arc::new(KnowledgeRagPlugin::new(store.clone())),
            &mut tools,
        )
        .unwrap();
        let ctx = ToolContext {
            mode: ExecutionMode::Copilot,
            workspace_id: "ws1".into(),
            platform: "wechat".into(),
            account_id: "acct".into(),
            active_recipient: Some("客户甲".into()),
        };
        let turn = crate::brain::Turn {
            turn_id: "learning-notes".into(),
            account_id: "acct".into(),
            contact: Default::default(),
            text: "为什么100个比500个贵？".into(),
            mode: "copilot".into(),
            chat_kind: "private".into(),
            context: vec![],
            images: vec![],
            files: vec![],
            notes: vec![],
            failed: vec![],
            image_count: None,
            earlier_images: 0,
            max_attachment_mb: 50,
            snapshot: None,
            media_refs: vec![],
        };
        let enriched = host.run_before_turn(&ctx, turn).await.unwrap();
        let learning = enriched
            .notes
            .iter()
            .find(|note| note["kind"] == "learning_profile")
            .expect("模型上下文应包含已发布学习画像");
        assert_eq!(learning["profile_version"], 1);
        assert!(
            learning["contract"]
                .as_str()
                .unwrap()
                .contains("不得改变业务事实")
        );
    }

    #[tokio::test]
    async fn import_parsers_support_csv_jsonl_and_txt() {
        let csv = "source_thread,source_event_id,occurred_at,speaker,text\n会话1,1,2027-01-01,客户,多少钱？\n会话1,2,2027-01-01,我,100个13.8元，您需要多少个？\n";
        let parsed = parse_import("csv", csv, "a.csv", None).unwrap();
        assert_eq!(parsed.samples.len(), 1);
        assert_eq!(parsed.samples[0].contact_key, "会话1");
        assert!(parsed.samples[0].sales_text.contains("13.8"));

        let jsonl = "{\"source_thread\":\"会话2\",\"source_event_id\":\"e1\",\"occurred_at\":\"2027-01-02\",\"speaker\":\"客户\",\"text\":\"能便宜吗\"}\n{\"source_thread\":\"会话2\",\"source_event_id\":\"e2\",\"occurred_at\":\"2027-01-02\",\"speaker\":\"sales\",\"text\":\"100个13.8元，您看可以吗？\"}\n";
        let parsed = parse_import("jsonl", jsonl, "b.jsonl", None).unwrap();
        assert_eq!(parsed.samples.len(), 1);
        assert_eq!(parsed.samples[0].scene, "price_objection");

        let txt =
            "# thread=会话3\n# date=2027-01-03\n客户：多少钱？\n我：100个13.8元，您需要多少个？\n";
        let parsed = parse_import("txt", txt, "c.txt", None).unwrap();
        assert_eq!(parsed.samples.len(), 1);
        assert_eq!(parsed.samples[0].contact_key, "会话3");
        assert_eq!(parsed.samples[0].workday, "2027-01-03");
    }
}
