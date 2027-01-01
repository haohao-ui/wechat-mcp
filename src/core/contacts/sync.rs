use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tracing::info;

#[cfg(test)]
use crate::core::contacts::parse::group_title_category;
use crate::core::contacts::parse::levenshtein;
use crate::core::contacts::parse::{
    GroupHeader, OcrLine, find_group_headers, is_manager_button, parse_profile,
};
use crate::core::history::store::{HistoryStore, ProfileInput, UpsertOutcome};
use crate::core::scheduler::CoordinatorCapture;
use crate::core::state::write_private;
use crate::core::worker_client::{action_interrupted, worker_code};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncMode {
    Full,
    Incremental,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncReport {
    pub per_category: Vec<(String, u32, u32)>, // 分类, 期望, 已同步
    pub unreadable_rows: u32,
    pub needs_review: u32,
    pub yielded: bool,
    pub complete: bool,
}

/// 同步时微信桌面被别的操作抢占（用户正在操作电脑、别的自动化任务在点微信）会收到
/// user_input_detected / target_not_reached（见 worker_client::ACTION_INTERRUPTED）。
/// 这类冲突是瞬时的，整趟同步共用一份重试预算：0.5s → 1s → 2s → 4s 退避重试，
/// 所有重试等待合计不超过 15s；预算或次数用尽才把错误按原样返回。
#[derive(Debug, Clone)]
struct RetryBudget {
    backoff_ms: Vec<u64>,
    remaining_ms: u64,
    /// 本趟同步实际重试了多少次（只用于日志）
    retries: u32,
}

impl Default for RetryBudget {
    fn default() -> Self {
        Self {
            backoff_ms: vec![500, 1000, 2000, 4000],
            remaining_ms: 15_000,
            retries: 0,
        }
    }
}

impl RetryBudget {
    /// 单测用：退避为 0（不拖慢测试），重试次数与总预算与线上一致
    #[cfg(test)]
    fn instant() -> Self {
        Self {
            backoff_ms: vec![0, 0, 0, 0],
            remaining_ms: 15_000,
            retries: 0,
        }
    }

    /// 下一次重试要等多久：次数或总预算耗尽返回 None。
    /// 单次等待不超过剩余预算，因此总等待时长严格不超过 remaining_ms 初值。
    fn take_delay(&mut self, attempt: usize) -> Option<u64> {
        let base = *self.backoff_ms.get(attempt)?;
        if self.remaining_ms == 0 {
            return None;
        }
        let delay = base.min(self.remaining_ms);
        self.remaining_ms -= delay;
        self.retries += 1;
        Some(delay)
    }
}

/// 点分组标题这种「切换展开/收起」的操作：点了可能已经生效，也可能没生效，
/// 中断时错误里看不出来。所以不盲目重试（重试会把分组又切回去），
/// 而是让调用方重新读屏、按实际状态再决定（实机 2026-11-18：重试点击把分组切回收起，整组 0 人）。
/// 非瞬时错误照旧往上抛。
fn click_outcome_unknown(error: &str) -> bool {
    action_interrupted(error)
}

/// 一次桌面操作；只有瞬时中断（ACTION_INTERRUPTED）按预算退避重试，
/// 其它错误（版式不符、找不到行等）立刻返回，重试用尽也返回最后一次错误。
async fn call_resilient(
    capture: &mut dyn CoordinatorCapture,
    budget: &mut RetryBudget,
    op: &str,
    params: Value,
) -> Result<Value> {
    let mut attempt = 0usize;
    loop {
        match capture.call(op, params.clone()).await {
            Ok(v) => return Ok(v),
            Err(e) => {
                let msg = format!("{e:#}");
                if !action_interrupted(&msg) {
                    return Err(e);
                }
                match budget.take_delay(attempt) {
                    Some(delay_ms) => {
                        info!(
                            op,
                            attempt = attempt + 1,
                            delay_ms,
                            code = worker_code(&msg).as_str(),
                            "contacts_sync_retry_after_interrupt"
                        );
                        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                        attempt += 1;
                    }
                    None => {
                        info!(
                            op,
                            attempts = attempt,
                            code = worker_code(&msg).as_str(),
                            "contacts_sync_interrupt_retries_exhausted"
                        );
                        return Err(e);
                    }
                }
            }
        }
    }
}

/// 屏幕签名：每行 (text.trim(), y.round() as i64) 排序后的列表。
fn screen_signature(lines: &[OcrLine]) -> Vec<(&str, i64)> {
    let mut sig: Vec<(&str, i64)> = lines
        .iter()
        .map(|l| (l.text.trim(), l.y.round() as i64))
        .collect();
    sig.sort();
    sig
}

/// 分组是否展开：看标题下方 (h.y+15, min(h.y+110, 下一个标题.y-5)) 区间内，
/// 有没有既不是标题（find_group_headers 认出的行）、也不是人数（x>250 的纯数字）、
/// 也不是 is_manager_button 的行。不能看箭头、x 或人数（真机上都不可靠）。
fn group_expanded(lines: &[OcrLine], h: &GroupHeader, headers: &[GroupHeader]) -> bool {
    let next_header_y = headers
        .iter()
        .filter(|other| other.y > h.y + 5.0)
        .map(|other| other.y)
        .fold(f64::INFINITY, f64::min);
    let upper = (h.y + 110.0).min(next_header_y - 5.0);
    lines.iter().any(|l| {
        l.y > h.y + 15.0
            && l.y < upper
            && !headers
                .iter()
                .any(|gh| (gh.y - l.y).abs() < 2.0 && (gh.x - l.x).abs() < 2.0)
            && !(l.x > 250.0 && l.text.trim().chars().all(|c| c.is_ascii_digit()))
            && !is_manager_button(l)
    })
}

/// 切换展开/收起点击：点后状态可能已变，不盲目重试，遇到未知中断重新读屏
async fn toggle_click(capture: &mut dyn CoordinatorCapture, y: f64) -> Result<()> {
    if let Err(e) = capture
        .call("contacts_click_list", json!({"x": 180.0, "y": y}))
        .await
    {
        let msg = format!("{e:#}");
        if !click_outcome_unknown(&msg) {
            return Err(e);
        }
        info!(
            op = "contacts_click_list",
            code = worker_code(&msg).as_str(),
            "contacts_sync_toggle_outcome_unknown"
        );
    }
    Ok(())
}

/// 复位时防止对同一个标题来回点击：同一分组、同一位置（±3 点）连续最多点 2 次。
#[derive(Default)]
struct ToggleGuard {
    last: Option<(&'static str, f64)>,
    count: usize,
}

impl ToggleGuard {
    /// 允许点击就记下并返回 true；同一标题已连点 2 次则返回 false
    fn allow(&mut self, h: &GroupHeader) -> bool {
        let same = self
            .last
            .is_some_and(|(c, y)| c == h.category && (y - h.y).abs() <= 3.0);
        if same {
            if self.count >= 2 {
                return false;
            }
            self.count += 1;
        } else {
            self.last = Some((h.category, h.y));
            self.count = 1;
        }
        true
    }
}

/// 把所有展开的分组收起，并将列表可靠复位到顶部。
/// 能够处理：吸顶标题（点击收起并跳顶）、展开后读错的标题、展开的新的朋友、偶发读错的通讯录管理。
async fn reset_list_to_top(
    capture: &mut dyn CoordinatorCapture,
    budget: &mut RetryBudget,
) -> Result<Vec<OcrLine>> {
    const MAX_ROUNDS: usize = 12;
    let mut guard = ToggleGuard::default();

    for _ in 0..MAX_ROUNDS {
        let v = call_resilient(capture, budget, "contacts_headers", json!({})).await?;
        let lines = lines_of(&v);
        let headers = find_group_headers(&lines);

        if lines.iter().any(is_manager_button) {
            // 在顶部：逐个收起展开的分组
            if let Some(h) = headers.iter().find(|h| group_expanded(&lines, h, &headers)) {
                if guard.allow(h) {
                    toggle_click(capture, h.y).await?;
                    continue;
                }
            }
            return Ok(lines);
        }

        // 吸顶：50 <= y <= 80 且展开的标题，点它会收起并跳回顶部
        if let Some(h) = headers
            .iter()
            .find(|h| h.y >= 50.0 && h.y <= 80.0 && group_expanded(&lines, h, &headers))
        {
            if guard.allow(h) {
                toggle_click(capture, h.y).await?;
                continue;
            }
            // 同一标题已连点 2 次仍在原处：不再点它，改为向上滚动
        }

        let before = screen_signature(&lines);
        call_resilient(
            capture,
            budget,
            "contacts_scroll_list",
            json!({"direction": "up", "ticks": 30}),
        )
        .await?; // 出错必须返回 Err，禁止 let _ 吞掉

        let after_v = call_resilient(capture, budget, "contacts_headers", json!({})).await?;
        let after_lines = lines_of(&after_v);
        if screen_signature(&after_lines) == before {
            // 滚不动了=已到顶，只是「通讯录管理」读错
            let after_headers = find_group_headers(&after_lines);
            if let Some(h) = after_headers
                .iter()
                .find(|h| group_expanded(&after_lines, h, &after_headers))
            {
                if guard.allow(h) {
                    toggle_click(capture, h.y).await?;
                    continue;
                }
            }
            return Ok(after_lines);
        }
    }
    anyhow::bail!("contacts_list_reset_failed")
}

/// 名字比对用的规范化：只保留汉字、字母、数字（小写）。去掉截断省略号、空白、表情、性别图标等
fn name_key_for_match(text: &str) -> String {
    text.chars()
        .filter(|c| ('\u{4e00}'..='\u{9fff}').contains(c) || c.is_ascii_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// 列表行名字与资料卡名字是否指同一人：规范化后相等，或一方包含另一方且较短一方至少 2 个字
/// （列表名字会被截断，资料卡名字可能带额外图标）
fn names_match(row: &str, profile: &str) -> bool {
    let a = name_key_for_match(row);
    let b = name_key_for_match(profile);
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        return true;
    }
    let (short, long) = if a.chars().count() <= b.chars().count() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    if short.chars().count() >= 2 && long.contains(short.as_str()) {
        return true;
    }
    // 同长度、4 字及以上，只差 1 个字：识别个别字出入（实机：长度相同却判为不一致）
    let ac: Vec<char> = a.chars().collect();
    let bc: Vec<char> = b.chars().collect();
    ac.len() == bc.len() && ac.len() >= 4 && ac.iter().zip(&bc).filter(|(x, y)| x != y).count() <= 1
}

/// 账号只进入摘要，既防止路径注入，也不在文件名泄露微信号。
pub fn account_state_path(state_dir: &Path, account_id: &str, kind: &str) -> PathBuf {
    let key = Sha256::digest(account_id.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    state_dir.join(format!("contacts-sync-{kind}-{key}.json"))
}

pub fn write_sync_result(state_dir: &Path, account_id: &str, result: &Value) -> Result<()> {
    let mut result = result.clone();
    result["account_id"] = json!(account_id);
    // 未完成原因统一在这里补：协调器和命令行各自拼结果 JSON，其它调用点不用改。
    // 已经带该字段时保留（调用方可能知道更多上下文）。
    if result.get("incomplete_reasons").is_none() {
        result["incomplete_reasons"] = json!(incomplete_reasons(&result));
    }
    write_private(
        &account_state_path(state_dir, account_id, "result"),
        &result,
    )?;
    if result["complete"] == true {
        write_private(
            &account_state_path(state_dir, account_id, "success"),
            &result,
        )?;
    }
    // 保留已有控制命令的响应位置，但消费者必须校验账号和请求 ID。
    write_private(&state_dir.join("contacts-sync-result.json"), &result)
}

/// 分类的中文名（只用于给人看的未完成原因）。
fn category_label(category: &str) -> &'static str {
    match category {
        "personal" => "联系人",
        "work" => "企业微信联系人",
        "group" => "群聊",
        "official" => "公众号/服务号",
        "new_friends" => "新的朋友",
        _ => "",
    }
}

/// 一条机器错误码翻成人话（UI 直接展示，不再只显示「同步未完整」）。
fn describe_sync_error(error: &str) -> String {
    let raw = error.trim();
    let text = match raw {
        "expired" => "同步请求已过期（超过 10 分钟没被处理），请重新点「立即同步」".to_string(),
        "worker_not_connected" => "机器人没有连上微信窗口，无法同步".to_string(),
        "account_mismatch" => {
            "当前登录的微信账号和同步请求不一致（刚换过号），请重新同步".to_string()
        }
        _ if raw.contains("user_input_detected") => {
            "同步时桌面被别的操作占用（你正在操作电脑或机器人正在操作微信），自动重试后仍然被打断"
                .to_string()
        }
        _ if raw.contains("target_not_reached") => {
            "微信窗口中途被切走（target_not_reached），自动重试后仍然打不到通讯录".to_string()
        }
        _ if raw.contains("layout_mismatch") => {
            "微信通讯录界面版式和预期不一致（layout_mismatch），可能微信界面变了".to_string()
        }
        _ if raw.contains("desktop_busy") => {
            "微信桌面正被别的操作独占（desktop_busy），本次同步没有开始".to_string()
        }
        _ if raw.contains("contacts_sync_interrupted") => {
            "同步被中途打断（收到暂停/停止，或检测到切换了微信号）".to_string()
        }
        _ => format!("同步失败：{}", raw.chars().take(300).collect::<String>()),
    };
    text
}

/// 结果里可读的未完成原因；complete=true 时为空。
/// 只读结果 JSON 里已有的字段（complete / error / per_category / unreadable_rows /
/// needs_review / stopped|yielded），所以协调器和命令行先后写结果都能补上。
fn incomplete_reasons(result: &Value) -> Vec<String> {
    if result.get("complete").and_then(Value::as_bool) == Some(true) {
        return Vec::new();
    }
    let mut reasons: Vec<String> = Vec::new();
    if let Some(error) = result.get("error").and_then(Value::as_str) {
        reasons.push(describe_sync_error(error));
    }

    if let Some(missing) = result.get("missing_groups").and_then(Value::as_array) {
        for m in missing {
            if let Some(cat) = m.as_str() {
                let label = category_label(cat);
                let name = if label.is_empty() { cat } else { label };
                reasons.push(format!("「{}」分组标题没找到，列表没能复位", name));
            }
        }
    }
    if let Some(stuck) = result.get("scroll_stuck_groups").and_then(Value::as_array) {
        for cat in stuck.iter().filter_map(Value::as_str) {
            let label = category_label(cat);
            let name = if label.is_empty() { cat } else { label };
            reasons.push(format!(
                "「{name}」分组没滚到底：滚动后对不上位置，后面的人没读完"
            ));
        }
    }

    let per_category: Vec<(String, u32, u32)> = result
        .get("per_category")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|r| {
                    let category = r.get("category")?.as_str()?.to_string();
                    let expected = r.get("expected")?.as_u64()? as u32;
                    let synced = r.get("synced")?.as_u64()? as u32;
                    Some((category, expected, synced))
                })
                .collect()
        })
        .unwrap_or_default();

    let mut shortfall = 0u32;
    for (category, expected, synced) in &per_category {
        if synced >= expected {
            continue;
        }
        let missing = expected - synced;
        shortfall = shortfall.saturating_add(missing);
        let label = category_label(category);
        let head = if label.is_empty() {
            category.as_str()
        } else {
            label
        };
        reasons.push(format!("{head} {synced}/{expected}，{missing} 行读不到"));
    }

    // 资料卡读失败但该分类人数已经对上的部分（重复读、点到字母行等）也要说清楚
    let unreadable = result
        .get("unreadable_rows")
        .and_then(Value::as_u64)
        .unwrap_or(0) as u32;
    if unreadable > shortfall {
        reasons.push(format!(
            "{} 行资料卡读取失败（未计入同步）",
            unreadable - shortfall
        ));
    }

    let needs_review = result
        .get("needs_review")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if needs_review > 0 {
        reasons.push(format!(
            "{needs_review} 条资料无法确认是否同一个人，已转人工确认"
        ));
    }

    // 协调器写 stopped，命令行/旧结果写 yielded：两个都认
    let stopped = result
        .get("stopped")
        .and_then(Value::as_bool)
        .or_else(|| result.get("yielded").and_then(Value::as_bool))
        .unwrap_or(false);
    if stopped {
        reasons.push("同步被中途打断（收到暂停/停止，或检测到切换了微信号）".to_string());
    }

    if per_category.is_empty() && result.get("error").is_none() {
        reasons.push("没有读到通讯录分组（微信可能不在通讯录页，或界面版式变了）".to_string());
    }
    reasons
}

/// 只有分类、名字精确一致且唯一的有效强身份才可免开资料卡。
fn incremental_contact<'a>(existing: &'a [Value], category: &str, name: &str) -> Option<&'a str> {
    // The list displays the remark when present. If it vanished, reopening
    // the card is required even when the new row still matches the nickname.
    let mut matches = existing.iter().filter(|p| {
        let display = p["remark"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| p["nickname"].as_str());
        p["category"] == category
            && !name.trim().is_empty()
            && display.is_some_and(|s| s.trim() == name.trim())
    });
    let first = matches.next()?;
    if matches.next().is_some() || first["identity"] != "strong" || !first["removed_at"].is_null() {
        return None;
    }
    first["contact_id"].as_str()
}

pub fn should_attempt_daily_sync(
    state_dir: &Path,
    account_id: &str,
    is_idle: bool,
    now_sec: f64,
) -> bool {
    if !is_idle {
        return false;
    }
    let attempt_file = account_state_path(state_dir, account_id, "daily-attempt");
    if attempt_file.exists() {
        if let Ok(content) = fs::read_to_string(&attempt_file) {
            if let Ok(v) = serde_json::from_str::<Value>(&content) {
                if let Some(last_sec) = v.get("last_attempt_sec").and_then(|t| t.as_f64()) {
                    if now_sec - last_sec < 20.0 * 3600.0 {
                        return false;
                    }
                }
            }
        }
    }

    let res_file = account_state_path(state_dir, account_id, "result");
    if res_file.exists() {
        if let Ok(content) = fs::read_to_string(&res_file) {
            if let Ok(v) = serde_json::from_str::<Value>(&content) {
                if let Some(fin_ms) = v.get("finished_at_ms").and_then(|t| t.as_f64()) {
                    let fin_sec = fin_ms / 1000.0;
                    if now_sec - fin_sec < 20.0 * 3600.0 {
                        return false;
                    }
                }
            }
        }
    }

    true
}

pub fn record_daily_sync_attempt(state_dir: &Path, account_id: &str, now_sec: f64) -> Result<()> {
    let attempt_file = account_state_path(state_dir, account_id, "daily-attempt");
    write_private(
        &attempt_file,
        &json!({"account_id": account_id, "last_attempt_sec": now_sec}),
    )
}

pub fn clean_stale_contacts_sync_pause(state_dir: &Path) {
    let pause_file = state_dir.join("admin-pause.json");
    if pause_file.exists() {
        if let Ok(content) = fs::read_to_string(&pause_file) {
            if let Ok(v) = serde_json::from_str::<Value>(&content) {
                if v.get("reason").and_then(|r| r.as_str()) == Some("contacts_sync") {
                    let _ = fs::remove_file(&pause_file);
                }
            }
        }
    }
}

pub async fn run_sync(
    capture: &mut dyn CoordinatorCapture,
    store: &HistoryStore,
    account_id: &str,
    mode: SyncMode,
    checkpoint: &Path,
    should_yield: &(dyn Fn() -> bool + Send + Sync),
    now_ms: i64,
) -> Result<SyncReport> {
    run_sync_with(
        capture,
        store,
        account_id,
        mode,
        checkpoint,
        should_yield,
        now_ms,
        RetryBudget::default(),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn run_sync_with(
    capture: &mut dyn CoordinatorCapture,
    store: &HistoryStore,
    account_id: &str,
    mode: SyncMode,
    checkpoint: &Path,
    should_yield: &(dyn Fn() -> bool + Send + Sync),
    now_ms: i64,
    mut retry: RetryBudget,
) -> Result<SyncReport> {
    // 先独占微信（对话监控已停、网关等其他进程也不能在两次操作之间插进来），整个同步结束再释放
    if let Err(e) = capture.call("contacts_lease_begin", json!({})).await {
        let _ = capture.call("contacts_lease_end", json!({})).await;
        if let Some(dir) = checkpoint.parent() {
            let _ = write_sync_result(
                dir,
                account_id,
                &json!({"finished_at_ms": now_ms, "complete": false, "error": format!("desktop_busy: {e:#}")}),
            );
        }
        return Err(e);
    }
    let result = run_sync_inner(
        capture,
        store,
        account_id,
        mode,
        checkpoint,
        should_yield,
        now_ms,
        &mut retry,
    )
    .await;
    if let Err(e) = &result {
        // 出错不自动续做：清掉断点并写明错误，否则协调器每轮续做、立刻失败，形成死循环（实机 347 次，机器人停摆）
        let _ = fs::remove_file(checkpoint);
        if let Some(dir) = checkpoint.parent() {
            let _ = write_sync_result(
                dir,
                account_id,
                &json!({"finished_at_ms": now_ms, "complete": false, "error": format!("{e:#}")}),
            );
        }
    }
    if result.is_err() {
        // 进过通讯录后任何一步失败，都必须切回聊天页：否则微信停在通讯录页，机器人看不到聊天（2026-11-08 实机）
        if let Err(e) = call_resilient(capture, &mut retry, "contacts_leave", json!({})).await {
            tracing::warn!("contacts_leave after failed sync also failed: {e:#}");
        }
    }
    // 无论成败都释放独占
    if let Err(e) = capture.call("contacts_lease_end", json!({})).await {
        tracing::warn!("contacts_lease_end failed: {e:#}");
    }
    result
}

#[allow(clippy::too_many_arguments)]
async fn run_sync_inner(
    capture: &mut dyn CoordinatorCapture,
    store: &HistoryStore,
    account_id: &str,
    mode: SyncMode,
    checkpoint: &Path,
    should_yield: &(dyn Fn() -> bool + Send + Sync),
    now_ms: i64,
    retry: &mut RetryBudget,
) -> Result<SyncReport> {
    let state_dir = checkpoint.parent().unwrap_or_else(|| Path::new("."));
    // 一次同步从顶部连续往下读到当前末尾；中途不回顶、不按片重放。
    let _ = fs::remove_file(checkpoint);
    anyhow::ensure!(!should_yield(), "contacts_sync_interrupted");
    call_resilient(capture, retry, "contacts_enter", json!({})).await?;
    let top = reset_list_to_top(capture, retry).await?;
    let all_headers = find_group_headers(&top);
    let groups: Vec<GroupHeader> = all_headers
        .into_iter()
        .filter(|h| h.category != "new_friends")
        .collect();
    let cat_list = groups
        .iter()
        .map(|h| h.category)
        .collect::<Vec<_>>()
        .join(",");
    info!(
        lines = top.len(),
        headers = groups.len(),
        categories = cat_list.as_str(),
        "contacts_sync_headers"
    );
    let existing = store.list_profiles(account_id, None)?;

    let mut per_category = Vec::new();
    let mut unreadable = 0u32;
    let mut needs_review = 0u32;
    let mut stopped = false;
    let mut missing_groups: Vec<&'static str> = Vec::new();
    let mut stuck_groups: Vec<&'static str> = Vec::new();
    for gh in &groups {
        let cat = gh.category;
        let expected = gh.count.unwrap_or(0);
        if cat == "official" {
            info!("contacts_sync_skip_official");
            continue; // 公众号/服务号不采集（用户 2026-11-08）
        }
        if should_yield() {
            stopped = true;
            break;
        }
        let mut r = sync_group(
            capture,
            store,
            account_id,
            cat,
            mode,
            &existing,
            should_yield,
            now_ms,
            retry,
        )
        .await?;
        r.stopped |= should_yield();
        if r.header_missing {
            missing_groups.push(cat);
            unreadable += expected;
            per_category.push((cat.to_string(), expected, 0));
        } else {
            if !r.stopped
                && r.unreadable == 0
                && r.needs_review == 0
                && r.ids.len() == expected as usize
            {
                store.mark_missing(account_id, cat, &r.ids, now_ms)?;
            }
            if r.scroll_stuck && !r.stopped {
                stuck_groups.push(cat);
            }
            let synced = r.ids.len() as u32;
            // 期望数与已同步数的差额都算"未读到"，不悄悄放过
            unreadable += r.unreadable.max(expected.saturating_sub(synced));
            needs_review += r.needs_review;
            per_category.push((cat.to_string(), expected, synced));
        }
        if r.stopped {
            stopped = true;
            break;
        }
    }

    if let Err(e) = reset_list_to_top(capture, retry).await {
        tracing::warn!(
            error = format!("{e:#}").as_str(),
            "contacts_sync_final_reset_failed"
        );
    }

    call_resilient(capture, retry, "contacts_leave", json!({})).await?;

    let complete = !stopped
        && !per_category.is_empty()
        && per_category.iter().all(|(_, e, s)| e == s)
        && unreadable == 0
        && needs_review == 0
        && missing_groups.is_empty()
        && stuck_groups.is_empty();
    let report = SyncReport {
        per_category: per_category.clone(),
        unreadable_rows: unreadable,
        needs_review,
        yielded: stopped,
        complete,
    };
    let mut res_obj = json!({
        "finished_at_ms": now_ms,
        "complete": complete,
        "per_category": per_category.iter().map(|(c, e, s)| json!({"category": c, "expected": e, "synced": s})).collect::<Vec<_>>(),
        "unreadable_rows": unreadable,
        "needs_review": needs_review,
        "stopped": stopped,
    });
    if !missing_groups.is_empty() {
        res_obj["missing_groups"] = json!(missing_groups);
    }
    if !stuck_groups.is_empty() {
        res_obj["scroll_stuck_groups"] = json!(stuck_groups);
    }
    let _ = fs::remove_file(checkpoint);
    write_sync_result(state_dir, account_id, &res_obj)?;
    info!(complete, stopped, unreadable, needs_review, "sync finished");
    Ok(report)
}

#[derive(Clone)]
struct GroupResult {
    ids: Vec<String>,
    unreadable: u32,
    needs_review: u32,
    stopped: bool,
    header_missing: bool,
    /// 滚动后一直对不上位置（或翻屏次数用完）还没走到分组末尾：后面的人没读完
    scroll_stuck: bool,
}

/// 一屏的识别结果：文字行 + 头像中心 y（动作组件按像素找的，只有联系人行有头像）
struct Screen {
    lines: Vec<OcrLine>,
    avatars: Vec<f64>,
}

fn screen_of(v: &Value) -> Screen {
    Screen {
        lines: lines_of(v),
        avatars: v
            .get("avatars")
            .and_then(|a| a.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_f64()).collect())
            .unwrap_or_default(),
    }
}

fn line_center(l: &OcrLine) -> f64 {
    l.y + l.h / 2.0
}

/// 本屏属于本分组的联系人行（从上到下）。
/// 实测（2026-11-08 截图）：每个字母单独占一行（约 36 点高，字母常识别不出），联系人行约 54 点高；
/// 只有联系人行左侧有头像，所以"行"按头像定，名字只用来核对。
/// 只取本分组标题下方、下一个分组标题上方的头像；返回 (头像 y, 同一高度识别出的名字) 和下一个分组标题是否在本屏。
fn group_rows(screen: &Screen, category: &str) -> (Vec<(f64, Option<String>)>, bool) {
    let headers = find_group_headers(&screen.lines);
    let own_header = headers
        .iter()
        .filter(|h| h.category == category)
        .map(|h| h.y)
        .fold(None, |acc: Option<f64>, y| {
            Some(acc.map_or(y, |a: f64| a.max(y)))
        });
    let next_header = headers
        .iter()
        .filter(|h| h.category != category)
        .map(|h| h.y)
        .filter(|y| own_header.map_or(true, |h| *y > h))
        .fold(None, |acc: Option<f64>, y| {
            Some(acc.map_or(y, |a: f64| a.min(y)))
        });
    let mut rows: Vec<(f64, Option<String>)> = screen
        .avatars
        .iter()
        .copied()
        .filter(|y| own_header.map_or(true, |h| *y > h + 20.0))
        .filter(|y| next_header.map_or(true, |n| *y < n - 20.0))
        .map(|ay| {
            let name = screen
                .lines
                .iter()
                .filter(|l| l.x >= 115.0 && (line_center(l) - ay).abs() < 18.0)
                .filter(|l| {
                    !headers
                        .iter()
                        .any(|h| (h.y - l.y).abs() < 2.0 && (h.x - l.x).abs() < 2.0)
                        && !is_manager_button(l)
                })
                .filter(|l| !(l.x > 250.0 && l.text.trim().chars().all(|c| c.is_ascii_digit())))
                .min_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
                .map(|l| l.text.trim().to_string());
            (ay, name)
        })
        .collect();
    rows.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    (rows, next_header.is_some())
}

fn lines_of(v: &serde_json::Value) -> Vec<OcrLine> {
    v.get("lines")
        .and_then(|l| serde_json::from_value(l.clone()).ok())
        .unwrap_or_default()
}

type ScrollRow = (f64, Option<String>);

const ANCHOR_TOLERANCE: f64 = 6.0;
const MIN_TICK_PX: f64 = 40.0;
const MAX_TICK_PX: f64 = 160.0;
/// 一步滚动后，上一屏最后一行最多上移到距列表顶 240 点的位置（列表顶 130 点内 + 两行余量）
const SCROLL_KEEP_BELOW_TOP: f64 = 240.0;
/// 一个分组最多翻多少屏（223 人约 30 屏，留足余量）
const MAX_GROUP_PAGES: usize = 200;
/// 连续多少次“滚 1 格却量不出位移”就放弃本组并写明原因
const MAX_UNMEASURED_SINGLE_TICKS: u32 = 8;

/// 一次滚动后两屏之间的位移测量结果。
#[derive(Debug, Clone, Copy, PartialEq)]
enum ShiftMeasurement {
    /// 画面没变，或锚点一致地测得几乎没动：列表已经滚不动了
    Stop,
    /// 位移可信且在预期范围内
    Measured(f64),
    /// 同方向、锚点一致，但明显小于预期：列表到底时多格滚动只剩少量可滚距离
    Partial(f64),
    /// 反向、锚点矛盾、超过预期上限或无法可信测量：需要安全恢复
    Implausible,
}

fn same_scroll_screen(prev: &Screen, next: &Screen) -> bool {
    prev.avatars == next.avatars
        && prev
            .lines
            .iter()
            .map(|line| &line.text)
            .eq(next.lines.iter().map(|line| &line.text))
}

fn scroll_row_keys(rows: &[ScrollRow]) -> Vec<(f64, String)> {
    rows.iter()
        .map(|(y, name)| {
            (
                *y,
                name.as_deref().map_or_else(String::new, name_key_for_match),
            )
        })
        .collect()
}

fn unique_key_y(rows: &[(f64, String)], key: &str) -> Option<f64> {
    let mut matches = rows.iter().filter(|(_, other)| other == key);
    let (y, _) = matches.next()?;
    matches.next().is_none().then_some(*y)
}

fn measure_shift(
    prev: &[ScrollRow],
    prev_screen: &Screen,
    next: &Screen,
    next_rows: &[ScrollRow],
    expected: Option<f64>,
) -> ShiftMeasurement {
    if same_scroll_screen(prev_screen, next) {
        return ShiftMeasurement::Stop;
    }

    let prior = scroll_row_keys(prev);
    let current = scroll_row_keys(next_rows);
    let mut named = Vec::new();
    for (y, key) in &prior {
        if !key.is_empty()
            && unique_key_y(&prior, key).is_some()
            && let Some(next_y) = unique_key_y(&current, key)
        {
            named.push(y - next_y);
        }
    }

    let shift = if let Some(&first) = named.first() {
        if named.iter().any(|left| {
            named
                .iter()
                .any(|right| (left - right).abs() > ANCHOR_TOLERANCE)
        }) || (named.len() == 1 && avatar_shift_hits(&prior, &current, first) < 2)
        {
            return ShiftMeasurement::Implausible;
        }
        first
    } else {
        let aim = expected.unwrap_or(90.0);
        // 名字全都认不出时只能按头像对位：优先选重合行数最多的位移，
        // 避免把“滚到底只动了 26 点”误认成 26 + 54k 这种行距整数倍。
        let mut best: Option<(usize, f64)> = None;
        for (before, _) in &prior {
            for (after, _) in &current {
                let candidate = before - after;
                if candidate < 1.0 {
                    continue;
                }
                let hits = avatar_shift_hits(&prior, &current, candidate);
                if hits < 2 {
                    continue;
                }
                let better = match best {
                    None => true,
                    Some((best_hits, best_shift)) => {
                        hits > best_hits
                            || (hits == best_hits
                                && (candidate - aim).abs() < (best_shift - aim).abs())
                    }
                };
                if better {
                    best = Some((hits, candidate));
                }
            }
        }
        let Some((_, best_shift)) = best else {
            return ShiftMeasurement::Implausible;
        };
        best_shift
    };

    // 几个锚点一致地量出“没动”：列表已经到底（滚不动了），不是量错
    if shift.abs() <= 2.0 {
        return ShiftMeasurement::Stop;
    }
    if let Some(expect) = expected {
        // 有预期时反向、超过 1.4 倍都属于不可信位移；小于 0.6 倍且确为正位移时
        // 视为列表到底附近的部分滚动（多格滚动只剩少量可滚距离），按实际位移继续。
        if shift < 0.0 || shift > 1.4 * expect {
            info!(shift, expected = expect, "contacts_sync_shift_implausible");
            return ShiftMeasurement::Implausible;
        }
        if shift < 0.6 * expect {
            return ShiftMeasurement::Partial(shift);
        }
        return ShiftMeasurement::Measured(shift);
    }
    // 没有预期（例如恢复滚动、首次单格滚动）：保持原语义，正负位移都可用于判断
    ShiftMeasurement::Measured(shift)
}

/// 量不出位移时的诊断（只记数字）：两屏各有几行、几行有名字、几个名字在本屏唯一、两屏共有几个唯一名字
fn log_unmeasured_shift(category: &str, ticks: u32, prev: &[ScrollRow], next: &[ScrollRow]) {
    let prior = scroll_row_keys(prev);
    let current = scroll_row_keys(next);
    let unique = |rows: &[(f64, String)]| {
        rows.iter()
            .filter(|(_, k)| !k.is_empty() && unique_key_y(rows, k).is_some())
            .count()
    };
    let common = prior
        .iter()
        .filter(|(_, k)| {
            !k.is_empty()
                && unique_key_y(&prior, k).is_some()
                && unique_key_y(&current, k).is_some()
        })
        .count();
    info!(
        category,
        ticks,
        prev_rows = prior.len(),
        prev_named = prior.iter().filter(|(_, k)| !k.is_empty()).count(),
        prev_unique = unique(&prior),
        next_rows = current.len(),
        next_named = current.iter().filter(|(_, k)| !k.is_empty()).count(),
        next_unique = unique(&current),
        common_unique = common,
        "contacts_sync_shift_unmeasured"
    );
}

fn avatar_shift_hits(prior: &[(f64, String)], current: &[(f64, String)], shift: f64) -> usize {
    let mut hits = 0;
    let mut remaining = current;
    for (before, key) in prior {
        if let Some(index) = remaining
            .iter()
            .position(|(after, _)| (before - after - shift).abs() <= ANCHOR_TOLERANCE)
        {
            let (_, other) = &remaining[index];
            if !key.is_empty() && !other.is_empty() && key != other {
                return 0;
            }
            remaining = &remaining[index + 1..];
            hits += 1;
        }
    }
    hits
}

#[derive(Default)]
struct ScrollCalibration {
    samples: Vec<f64>,
    last_sample: Option<f64>,
}

impl ScrollCalibration {
    fn record(&mut self, shift: f64, ticks: u32) {
        let sample = shift / f64::from(ticks);
        let index = self.samples.partition_point(|value| *value <= sample);
        self.samples.insert(index, sample);
        self.last_sample = Some(sample);
    }

    fn median(&self) -> Option<f64> {
        let middle = self.samples.len() / 2;
        let upper = *self.samples.get(middle)?;
        Some(if self.samples.len().is_multiple_of(2) {
            f64::midpoint(self.samples[middle - 1], upper)
        } else {
            upper
        })
    }

    fn px_per_tick(&self) -> Option<f64> {
        self.median().map(|px| px.clamp(MIN_TICK_PX, MAX_TICK_PX))
    }

    fn reliable_px(&self) -> Option<f64> {
        let px = self.median()?;
        let last = self.last_sample?;
        ((MIN_TICK_PX..=MAX_TICK_PX).contains(&px) && (0.6 * px..=1.4 * px).contains(&last))
            .then_some(px)
    }
}

fn scroll_step(last_y: f64, px: f64) -> u32 {
    // 让上一屏最下面至少 3 行（约 54 点一行）还留在屏上做锚点：真机 2026-11-20 只留 1–2 行时，
    // 滚 5 格约 8 成量不出位移，退回后只能一格一格走，反而更慢。
    let limit = (last_y - SCROLL_KEEP_BELOW_TOP).min(480.0);
    (1..=12)
        .take_while(|ticks| f64::from(*ticks) * px <= limit)
        .last()
        .unwrap_or(0)
}

async fn scroll_list(
    capture: &mut dyn CoordinatorCapture,
    retry: &mut RetryBudget,
    direction: &str,
    ticks: u32,
) -> Result<Screen> {
    Ok(screen_of(
        &call_resilient(
            capture,
            retry,
            "contacts_scroll_list",
            json!({"direction": direction, "ticks": ticks}),
        )
        .await?,
    ))
}

async fn recover_scroll(
    capture: &mut dyn CoordinatorCapture,
    retry: &mut RetryBudget,
    ticks: u32,
    prev: &Screen,
    rows: &[ScrollRow],
    category: &str,
) -> Result<(Screen, Option<f64>)> {
    scroll_list(capture, retry, "up", ticks).await?;
    let mut back = screen_of(&call_resilient(capture, retry, "contacts_headers", json!({})).await?);
    let back_rows = group_rows(&back, category).0;
    let back_shift = match measure_shift(rows, prev, &back, &back_rows, None) {
        ShiftMeasurement::Stop => Some(0.0),
        ShiftMeasurement::Measured(shift) | ShiftMeasurement::Partial(shift) => Some(shift),
        ShiftMeasurement::Implausible => None,
    };
    if back_shift.is_some_and(|shift| shift.abs() <= 2.0) {
        return Ok((back, back_shift));
    }

    info!("contacts_sync_lost_track");
    if back_shift.is_some_and(|shift| shift < 0.0) {
        return Ok((back, back_shift));
    }
    for _ in 0..2400 {
        let earlier = scroll_list(capture, retry, "up", 1).await?;
        if same_scroll_screen(&back, &earlier) {
            return Ok((earlier, None));
        }
        let earlier_rows = group_rows(&earlier, category).0;
        let earlier_shift = match measure_shift(rows, prev, &earlier, &earlier_rows, None) {
            ShiftMeasurement::Stop => Some(0.0),
            ShiftMeasurement::Measured(shift) | ShiftMeasurement::Partial(shift) => Some(shift),
            ShiftMeasurement::Implausible => None,
        };
        if let Some(shift) = earlier_shift
            && shift <= 0.0
        {
            return Ok((earlier, Some(shift)));
        }
        back = earlier;
    }
    anyhow::bail!("contacts_sync_rewind_limit")
}

/// key 是否按顺序出现在 long 里（不要求连续）
fn is_subsequence(key: &[char], long: &[char]) -> bool {
    let mut it = long.iter();
    key.iter().all(|c| it.any(|x| x == c))
}

/// 列表上这一行与点开的资料卡是不是同一个人。
/// 1. 原规则（names_match）：规范化后相等、包含（≥2 字）、同长度差 1 字；
/// 2. 列表名字 ≥4 字、按顺序全在资料卡名字里（实机：名字里的字母被识别成 "@"）；
/// 3. 企业微信（实测 2026-11-08）：列表显示"名字…@企业"，资料卡第一行是完整名字、另有一行单独是"@企业"。
///    按 @ 拆开：资料卡上有"@企业"行时，企业名必须对上（截断时按开头），名字要是资料卡名字的开头、允许差 1 字；
///    资料卡上没有"@企业"行时，名字是资料卡名字的开头即可（≥2 字）。
fn row_matches_profile(row: &str, prof: &[OcrLine], nickname: &str, remark: Option<&str>) -> bool {
    let names: Vec<&str> = std::iter::once(nickname)
        .chain(remark)
        .filter(|n| !n.trim().is_empty())
        .collect();
    if names.iter().any(|n| names_match(row, n)) {
        return true;
    }
    let rk: Vec<char> = name_key_for_match(row).chars().collect();
    if rk.len() >= 4
        && names
            .iter()
            .any(|n| is_subsequence(&rk, &name_key_for_match(n).chars().collect::<Vec<_>>()))
    {
        return true;
    }
    let Some(at) = row.find(['@', '＠']) else {
        return false;
    };
    let name_part: Vec<char> = name_key_for_match(&row[..at]).chars().collect();
    let company_row = name_key_for_match(&row[at..]);
    if name_part.is_empty() {
        return false;
    }
    let company_card = prof
        .iter()
        .map(|l| l.text.trim())
        .find(|t| t.starts_with('@') || t.starts_with('＠'))
        .map(name_key_for_match);
    let company_ok = match &company_card {
        Some(card) => {
            !company_row.is_empty()
                && (card.starts_with(&company_row) || company_row.starts_with(card.as_str()))
        }
        None => false,
    };
    names.iter().any(|n| {
        let nk: Vec<char> = name_key_for_match(n).chars().collect();
        if nk.len() < name_part.len() {
            return false;
        }
        let diff = name_part.iter().zip(&nk).filter(|(a, b)| a != b).count();
        match &company_card {
            Some(_) => company_ok && (diff == 0 || (diff == 1 && name_part.len() >= 2)),
            None => diff == 0 && name_part.len() >= 2,
        }
    })
}

/// 列表名字（规范化后）与资料卡上某个名字开头的最小编辑距离，在容差内才返回。
/// 列表字号小，常被截断、个别字认错；容差按长度分级（与分组标题的封闭词表规则一致）：
/// 3–5 字最多差 1，6 字及以上最多差 2；不到 3 字不放宽。
fn near_prefix_distance(row: &str, name: &str) -> Option<usize> {
    let rk: Vec<char> = name_key_for_match(row).chars().collect();
    let nk: Vec<char> = name_key_for_match(name).chars().collect();
    if rk.len() < 3 {
        return None;
    }
    let allow = if rk.len() <= 5 { 1 } else { 2 };
    let best = (rk.len() - 1..=rk.len() + 1)
        .filter(|len| *len <= nk.len())
        .map(|len| levenshtein(&rk, &nk[..len]))
        .min()?;
    (best <= allow).then_some(best)
}

/// 资料卡上可能对应列表名字的几处：昵称、备注、第一行（企业微信第一行是完整名字）
fn profile_name_candidates<'a>(
    prof: &'a [OcrLine],
    nickname: &'a str,
    remark: Option<&'a str>,
) -> Vec<&'a str> {
    std::iter::once(nickname)
        .chain(remark)
        .chain(prof.first().map(|l| l.text.as_str()))
        .filter(|n| !n.trim().is_empty())
        .collect()
}

fn best_near_prefix(row: &str, candidates: &[&str]) -> Option<usize> {
    candidates
        .iter()
        .filter_map(|n| near_prefix_distance(row, n))
        .min()
}

/// 严格规则对不上时的放宽核对：资料卡确实换了人（changed），列表名字是资料卡名字的近似开头，
/// 而且同屏上下相邻两行都不比本行更像这张资料卡（防点错行：点到邻行时邻行会一样像或更像）。
fn row_near_matches_profile(
    name: &str,
    neighbors: &[&str],
    prof: &[OcrLine],
    nickname: &str,
    remark: Option<&str>,
    changed: bool,
) -> bool {
    if !changed {
        return false;
    }
    let candidates = profile_name_candidates(prof, nickname, remark);
    let Some(mine) = best_near_prefix(name, &candidates) else {
        return false;
    };
    !neighbors.iter().any(|other| {
        row_matches_profile(other, prof, nickname, remark)
            || best_near_prefix(other, &candidates).is_some_and(|d| d <= mine)
    })
}

/// 资料卡一行的结构（只用于日志）：界面固有文字原样保留，其余汉字记 c、字母数字记 a、空格记 _，符号原样
fn card_line_shape(text: &str) -> String {
    const UI_WORDS: [&str; 16] = [
        "企业",
        "实名",
        "来源",
        "备注",
        "添加备注名",
        "朋友圈",
        "视频号",
        "更多信息",
        "地区",
        "微信号",
        "共同群聊",
        "添加时间",
        "发消息",
        "语音聊天",
        "视频聊天",
        "企业微信",
    ];
    let mut out = String::new();
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(w) = UI_WORDS
            .iter()
            .filter(|w| rest.starts_with(**w))
            .max_by_key(|w| w.len())
        {
            out.push('[');
            out.push_str(w);
            out.push(']');
            rest = &rest[w.len()..];
            continue;
        }
        let ch = rest.chars().next().unwrap();
        out.push(if ('\u{4e00}'..='\u{9fff}').contains(&ch) {
            'c'
        } else if ch.is_ascii_alphanumeric() {
            'a'
        } else if ch == ' ' {
            '_'
        } else {
            ch
        });
        rest = &rest[ch.len_utf8()..];
    }
    out
}

/// 文字的短指纹（只用于日志比对两张资料卡是否相同，不含文字本身）
fn short_fp(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .take(3)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// 字形结构（只用于日志，不含文字本身）：在 other 里出现的字记 "="，其余汉字记 "c"、字母数字记 "a"，
/// 空格记 "_"，@ … ( ) 原样保留，其他符号记 "."
fn shape_against(text: &str, other: &str) -> String {
    let mut pool: Vec<char> = name_key_for_match(other).chars().collect();
    text.chars()
        .map(|ch| {
            let low = ch.to_lowercase().next().unwrap_or(ch);
            if ('\u{4e00}'..='\u{9fff}').contains(&ch) || ch.is_ascii_alphanumeric() {
                if let Some(pos) = pool.iter().position(|x| *x == low) {
                    pool.remove(pos);
                    '='
                } else if ch.is_ascii_alphanumeric() {
                    'a'
                } else {
                    'c'
                }
            } else if ch == ' ' {
                '_'
            } else if "@…()（）＠".contains(ch) {
                ch
            } else {
                '.'
            }
        })
        .collect()
}

/// 资料卡哪一行和列表名字最像（只用于日志，输出数字不输出名字）：(行号, 相同字数)
fn best_profile_line(row: &str, prof: &[OcrLine]) -> (usize, usize) {
    let rk: Vec<char> = name_key_for_match(row).chars().collect();
    let mut best = (usize::MAX, 0usize);
    for (i, l) in prof.iter().enumerate() {
        let mut lk: Vec<char> = name_key_for_match(&l.text).chars().collect();
        let mut common = 0;
        for c in &rk {
            if let Some(pos) = lk.iter().position(|x| x == c) {
                lk.remove(pos);
                common += 1;
            }
        }
        if common > best.1 {
            best = (i, common);
        }
    }
    best
}

/// 固定流程：收起所有分组 → 展开本分组 → 每屏按头像从上到下逐个点开采集 → 出现下一个分组标题或滚不动就结束 → 否则滚一屏
#[allow(clippy::too_many_arguments)]
async fn sync_group(
    capture: &mut dyn CoordinatorCapture,
    store: &HistoryStore,
    account_id: &str,
    category: &str,
    mode: SyncMode,
    existing: &[serde_json::Value],
    should_yield: &(dyn Fn() -> bool + Send + Sync),
    now_ms: i64,
    retry: &mut RetryBudget,
) -> Result<GroupResult> {
    // 每格滚多少点事先不知道（实机 5 格就超过一屏、把人跳过去了）：先滚 1 格量出来，之后按实测算格数
    let mut calibration = ScrollCalibration::default();
    let mut single_steps = 1_u32;
    let mut r = GroupResult {
        ids: Vec::new(),
        unreadable: 0,
        needs_review: 0,
        stopped: false,
        header_missing: false,
        scroll_stuck: false,
    };

    // 1. 找本组标题：reset_list_to_top 之后在 find_group_headers 里按 category 找。
    // 找不到时再 reset 一次重找；仍找不到就返回 header_missing = true 的结果（rows 为空）。
    let mut top = reset_list_to_top(capture, retry).await?;
    let mut headers = find_group_headers(&top);
    let mut target_header = headers.iter().find(|h| h.category == category).cloned();
    if target_header.is_none() {
        top = reset_list_to_top(capture, retry).await?;
        headers = find_group_headers(&top);
        target_header = headers.iter().find(|h| h.category == category).cloned();
    }
    let Some(target) = target_header else {
        info!(category, "contacts_sync_group_header_missing");
        r.header_missing = true;
        return Ok(r);
    };
    let hy = target.y;

    let mut screen = Screen {
        lines: top,
        avatars: Vec::new(),
    };
    // 展开也是切换操作：被打断时不补点（补点会把已经展开的分组又切回收起），
    // 而是重新读屏，下一轮按实际状态决定还要不要点。判断展开改用新的 group_expanded。
    for _ in 0..3 {
        let cur_headers = find_group_headers(&screen.lines);
        if let Some(h) = cur_headers.iter().find(|h| h.category == category) {
            if group_expanded(&screen.lines, h, &cur_headers) {
                break;
            }
        }
        match capture
            .call("contacts_click_list", json!({"x": 180.0, "y": hy}))
            .await
        {
            Ok(v) => screen = screen_of(&v),
            Err(e) => {
                let msg = format!("{e:#}");
                if !click_outcome_unknown(&msg) {
                    return Err(e);
                }
                info!(
                    category,
                    op = "contacts_click_list",
                    code = worker_code(&msg).as_str(),
                    "contacts_sync_toggle_outcome_unknown"
                );
                screen = screen_of(
                    &call_resilient(capture, retry, "contacts_headers", json!({})).await?,
                );
            }
        }
    }
    if screen.avatars.is_empty() {
        // 已展开但还没有头像数据（例如展开前就是展开状态）：重新取一次本屏
        screen = screen_of(&call_resilient(capture, retry, "contacts_headers", json!({})).await?);
    }

    // 2. 逐屏处理。done_until：本屏上已处理到的位置（这个 y 及以上的行都处理过）
    let mut done_until = 0.0f64;
    let mut reached_end = false;
    let mut unmeasured_single = 0_u32;
    for _page in 0..MAX_GROUP_PAGES {
        let (rows, next_visible) = group_rows(&screen, category);
        info!(
            category,
            rows = rows.len(),
            named = rows.iter().filter(|(_, n)| n.is_some()).count(),
            next_group_visible = next_visible,
            "contacts_sync_screen"
        );
        let limit = done_until + 10.0;
        'row: for (y, name) in rows.iter().filter(|(y, _)| *y > limit) {
            if should_yield() {
                r.stopped = true;
                return Ok(r);
            }
            done_until = *y;

            if mode == SyncMode::Incremental {
                if let Some(name) = name {
                    let unique_on_screen = rows
                        .iter()
                        .filter(|(_, other)| {
                            other.as_deref().is_some_and(|other| {
                                crate::core::config::name_key(other)
                                    == crate::core::config::name_key(name)
                            })
                        })
                        .count()
                        == 1;
                    if let Some(cid) =
                        incremental_contact(existing, category, name).filter(|_| unique_on_screen)
                    {
                        if !r.ids.iter().any(|x| x == cid) {
                            r.ids.push(cid.to_string());
                        }
                        continue;
                    }
                }
            }
            // A transitioning card may still show the previous contact. Retry a
            // named row once, without relaxing the row/profile identity checks.
            let mut attempt = 0;
            let (prof, f, changed) = loop {
                // 点资料卡也可能被瞬时打断：按预算重试；重试用尽仍失败就按原来的“这一行读不到”处理
                let resp = match call_resilient(
                    capture,
                    retry,
                    "contacts_open_row",
                    json!({"y": y,"verbatim": attempt > 0}),
                )
                .await
                {
                    Ok(v) => v,
                    Err(e) => {
                        info!(
                            category,
                            row_y = *y,
                            error = format!("{e:#}").as_str(),
                            "contacts_sync_open_row_failed"
                        );
                        Value::default()
                    }
                };
                if should_yield() {
                    r.stopped = true;
                    return Ok(r);
                }
                let prof = lines_of(&resp);
                // 资料卡画面没变：只有本行名字和资料卡对得上才算（点的正好是已显示的那个人），否则不记
                let changed = resp
                    .get("changed")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                if prof.is_empty() {
                    info!(category, row_y = *y, "contacts_sync_profile_empty");
                    if attempt == 0 && name.is_some() && !resp.is_null() && !should_yield() {
                        attempt += 1;
                        continue;
                    }
                    r.unreadable += 1;
                    continue 'row;
                }
                let f = parse_profile(&prof, category).fields;
                if category == "work" {
                    // 诊断：企业微信资料卡逐行结构（界面固有文字原样，其余只记字形），用于核对名字/企业的解析
                    let layout: Vec<String> = prof
                        .iter()
                        .map(|l| {
                            format!("{}@{},{}", card_line_shape(&l.text), l.x as i64, l.y as i64)
                        })
                        .collect();
                    info!(
                        category,
                        row_y = *y,
                        card = layout.join(" | ").as_str(),
                        "contacts_sync_card_layout"
                    );
                }
                let matched = match name {
                    Some(name) => {
                        row_matches_profile(name, &prof, &f.nickname, f.remark.as_deref()) || {
                            let at = rows.iter().position(|(ry, _)| ry == y);
                            let neighbors: Vec<&str> = at
                                .into_iter()
                                .flat_map(|i| [i.checked_sub(1), Some(i + 1)])
                                .flatten()
                                .filter_map(|i| rows.get(i).and_then(|(_, n)| n.as_deref()))
                                .collect();
                            let near = row_near_matches_profile(
                                name,
                                &neighbors,
                                &prof,
                                &f.nickname,
                                f.remark.as_deref(),
                                changed,
                            );
                            if near {
                                info!(category, row_y = *y, "contacts_sync_profile_near_match");
                            }
                            near
                        }
                    }
                    None => changed && !f.nickname.trim().is_empty(),
                };
                if !matched {
                    info!(
                        category,
                        row_y = *y,
                        changed,
                        profile_lines = prof.len(),
                        row_len = name
                            .as_deref()
                            .map_or(0, |n| name_key_for_match(n).chars().count()),
                        nickname_len = name_key_for_match(&f.nickname).chars().count(),
                        has_wechat_id = f.wechat_id.is_some(),
                        best_line = name.as_deref().map_or(-1, |n| {
                            let (i, _) = best_profile_line(n, &prof);
                            if i == usize::MAX { -1 } else { i as i64 }
                        }),
                        best_common = name.as_deref().map_or(0, |n| best_profile_line(n, &prof).1),
                        nickname_common = name.as_deref().map_or(0, |n| best_profile_line(
                            n,
                            &[OcrLine {
                                text: f.nickname.clone(),
                                x: 0.0,
                                y: 0.0,
                                w: 0.0,
                                h: 0.0
                            }]
                        )
                        .1),
                        row_shape = name
                            .as_deref()
                            .map_or(String::new(), |n| shape_against(n, &f.nickname)),
                        nick_shape = name
                            .as_deref()
                            .map_or(String::new(), |n| shape_against(&f.nickname, n)),
                        line0_shape = name.as_deref().map_or(String::new(), |n| prof
                            .first()
                            .map_or(String::new(), |l| shape_against(&l.text, n))),
                        line1_shape = name.as_deref().map_or(String::new(), |n| prof
                            .get(1)
                            .map_or(String::new(), |l| shape_against(&l.text, n))),
                        "contacts_sync_profile_name_mismatch"
                    );
                    if attempt == 0 && name.is_some() && !resp.is_null() && !should_yield() {
                        attempt += 1;
                        continue;
                    }
                    r.unreadable += 1;
                    continue 'row;
                }
                break (prof, f, changed);
            };
            let input = ProfileInput {
                category: category.to_string(),
                wechat_id: f.wechat_id,
                nickname: f.nickname,
                remark: f.remark,
                region: f.region,
                source: f.source,
                added_on: f.added_on,
                common_groups: f.common_groups,
                enterprise: f.enterprise,
                real_name: f.real_name,
                tags: f.tags,
                friend_permission: f.friend_permission,
            };
            let outcome = store.upsert_profile(account_id, &input, now_ms);
            {
                let (kind, cid_tail) = match &outcome {
                    Ok(UpsertOutcome::Created(c)) => {
                        ("created", c.chars().rev().take(4).collect::<String>())
                    }
                    Ok(UpsertOutcome::Updated(c)) => {
                        ("updated", c.chars().rev().take(4).collect::<String>())
                    }
                    Ok(UpsertOutcome::NeedsReview { .. }) => ("needs_review", String::new()),
                    Err(_) => ("error", String::new()),
                };
                info!(
                    category,
                    row_y = *y,
                    row_named = name.is_some(),
                    changed,
                    has_wechat_id = input.wechat_id.is_some(),
                    outcome = kind,
                    cid_tail = cid_tail.as_str(),
                    row_shape = name
                        .as_deref()
                        .map_or(String::new(), |n| shape_against(n, &input.nickname)),
                    card_fp = short_fp(
                        &prof
                            .iter()
                            .map(|l| l.text.as_str())
                            .collect::<Vec<_>>()
                            .join("\n")
                    )
                    .as_str(),
                    nick_fp = short_fp(&input.nickname).as_str(),
                    ent_fp = short_fp(input.enterprise.as_deref().unwrap_or("")).as_str(),
                    "contacts_sync_row_ok"
                );
            }
            match outcome {
                Ok(UpsertOutcome::Created(cid)) | Ok(UpsertOutcome::Updated(cid)) => {
                    if !r.ids.contains(&cid) {
                        r.ids.push(cid);
                    }
                }
                Ok(UpsertOutcome::NeedsReview { .. }) => r.needs_review += 1,
                Err(_) => r.unreadable += 1,
            }
        }

        // 3. 本屏已到下一个分组：本分组结束
        if next_visible {
            reached_end = true;
            break;
        }
        // 4. 滚动：让本屏最后一个联系人滚到列表上部（还留在屏幕上），这样绝不会跳过人
        let last_y = rows.last().map_or(400.0, |(y, _)| *y);
        let reliable_px = calibration.reliable_px();
        let px_per_tick = calibration.px_per_tick().unwrap_or(MAX_TICK_PX);
        let ticks = if single_steps > 0 {
            1
        } else {
            reliable_px.map_or(1, |px| scroll_step(last_y, px).max(1))
        };
        let next = scroll_list(capture, retry, "down", ticks).await?;
        let next_rows = group_rows(&next, category).0;
        let expected = reliable_px.map(|px| px * f64::from(ticks));
        let measurement = measure_shift(&rows, &screen, &next, &next_rows, expected);
        let logged_shift = match measurement {
            ShiftMeasurement::Stop => 0.0,
            ShiftMeasurement::Measured(shift) | ShiftMeasurement::Partial(shift) => shift,
            ShiftMeasurement::Implausible => -1.0,
        };
        info!(
            category,
            ticks,
            shift = logged_shift,
            px_per_tick,
            "contacts_sync_scrolled"
        );
        match measurement {
            ShiftMeasurement::Stop => {
                reached_end = true;
                break;
            }
            ShiftMeasurement::Measured(shift) if shift >= 1.0 => {
                unmeasured_single = 0;
                calibration.record(shift, ticks);
                done_until -= shift;
                single_steps = single_steps.saturating_sub(1);
                screen = next;
            }
            ShiftMeasurement::Partial(shift) => {
                // 列表到底时多格滚动只移动少量像素：按实际位移继续处理当前屏剩余行，
                // 不更新/不重置校准（位移不是整步滚动），不回滚；下次滚不动(Stop)才结束分组。
                info!(
                    category,
                    ticks,
                    shift,
                    expected = expected.unwrap_or(-1.0),
                    "contacts_sync_shift_partial"
                );
                unmeasured_single = 0;
                done_until -= shift;
                single_steps = single_steps.saturating_sub(1);
                screen = next;
            }
            _ if ticks == 1 => {
                log_unmeasured_shift(category, ticks, &rows, &next_rows);
                // 1 格远小于一屏，不可能跳过人：量不出位移也直接接受新的一屏，
                // 并把本屏所有行重新核对一遍（done_until 清零）。退回去重来只会原地打转。
                unmeasured_single += 1;
                info!(
                    category,
                    unmeasured_single, "contacts_sync_single_tick_unmeasured"
                );
                if unmeasured_single > MAX_UNMEASURED_SINGLE_TICKS {
                    break;
                }
                done_until = 0.0;
                calibration = ScrollCalibration::default();
                single_steps = 1;
                screen = next;
            }
            _ => {
                log_unmeasured_shift(category, ticks, &rows, &next_rows);
                let (back, restored) =
                    recover_scroll(capture, retry, ticks, &screen, &rows, category).await?;
                single_steps = ticks;
                if let Some(shift) = restored {
                    done_until -= shift;
                    if ticks == 1 || shift.abs() > 2.0 {
                        calibration = ScrollCalibration::default();
                    }
                } else {
                    done_until = 0.0;
                    calibration = ScrollCalibration::default();
                }
                screen = back;
            }
        }
    }
    if !reached_end {
        r.scroll_stuck = true;
        tracing::warn!(
            category,
            unmeasured_single,
            "contacts_sync_group_scroll_stuck"
        );
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::contacts::parse::ManagerRow;
    use crate::core::model::Frame;
    use crate::core::worker_client::OcrStatus;
    use anyhow::bail;
    use serde_json::Value;
    use std::future::Future;
    use std::path::PathBuf;
    use std::pin::Pin;
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Mutex};

    struct TestTempDir(PathBuf);
    impl TestTempDir {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!(
                "wechat-sync-test-{}",
                uuid::Uuid::new_v4().simple()
            ));
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TestTempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Debug, Clone)]
    #[allow(dead_code)]
    pub struct VirtualContactItem {
        pub name: String,
        pub remark: Option<String>,
        pub wechat_id: Option<String>,
        pub enterprise: Option<String>,
        pub real_name: Option<String>,
        pub tags: Vec<String>,
        pub friend_permission: Option<String>,
        pub unreadable: bool,
        pub misaligned_profile: Option<Vec<OcrLine>>,
    }

    #[derive(Debug, Clone)]
    #[allow(dead_code)]
    pub struct VirtualGroup {
        pub category: String,
        pub title: String,
        pub letter_sections: Vec<(String, Vec<VirtualContactItem>)>,
        pub expanded: bool,
        pub expanded_misread: Option<String>,
    }

    impl VirtualGroup {
        pub fn total_contacts(&self) -> u32 {
            self.letter_sections
                .iter()
                .map(|(_, items)| items.len() as u32)
                .sum()
        }
    }

    pub struct VirtualContactsUi {
        pub groups: Vec<VirtualGroup>,
        pub scroll_offset: f64,
        pub calls: Arc<Mutex<Vec<(String, Value)>>>,
        pub manager_open: bool,
        pub manager_rows: Vec<ManagerRow>,
        pub manager_scroll_row: usize,
        pub manager_tags: Vec<(String, f64)>, // (tag_name, y)
        pub current_filter_tag: Option<String>,
        pub manager_close_countdown: Option<usize>,
        pub list_clicks: Vec<(f64, f64)>,
        pub row_open_clicks: Vec<f64>,
        /// 真机识别出的分组标题带展开箭头前缀（如 "> 联系人" / "∨ 联系人"）
        pub header_arrows: bool,
        /// 用"打开资料卡"点到了分组标题（真机上会把分组收起）
        pub header_open_clicks: usize,
        /// 模拟某个操作失败（如真机上的 layout_mismatch）
        pub fail_op: Option<String>,
        /// 模拟瞬时中断（真机上的 user_input_detected）：该操作前 interrupt_left 次失败，之后恢复正常
        pub interrupt_op: Option<String>,
        pub interrupt_left: usize,
        /// 真机：分组展开后标题旁的人数仍然显示（不能用人数判断是否展开）
        pub counts_always: bool,
        /// 真机：字母行常识别不出来
        pub letters_unread: bool,
        /// 当前资料卡显示的是谁（点同一个人资料卡不变化）
        pub shown_profile: Option<String>,
        /// 每格滚动的点数（真机事先未知）
        pub tick_px: f64,
        extra_scroll_once: Option<f64>,
        extra_on_down: Option<(usize, f64)>,
        scroll_moves: Vec<(String, u32, f64)>,
        /// 列表最多能滚到的位置（默认按内容高度算；测试可用来模拟最后一页只剩一小段可滚距离）
        pub scroll_limit: Option<f64>,
        /// 模拟 OCR 文本框上下抖动：每次渲染文字行整体偏移 0 / +1.5 / -1.5 点，头像位置保持稳定
        pub ocr_jitter: bool,
        ocr_render_counter: usize,
        top_avatar_limit: Option<usize>,
        /// 列表滚到这个位置以后，每次滚动读出的名字都带上不同的尾巴（模拟识别抖动，位移量不出）
        scramble_names_from: Option<f64>,
        scramble_counter: usize,
        pub new_friends: Vec<String>,
        pub new_friends_expanded: bool,
        pub manager_misread: bool,
        pub scroll_fail: bool,
        pub hide_delay: usize,
        pub hide_header_reads: std::collections::HashMap<&'static str, usize>,
    }

    impl VirtualContactsUi {
        pub fn new(groups: Vec<VirtualGroup>) -> Self {
            Self {
                groups,
                scroll_offset: 0.0,
                calls: Arc::new(Mutex::new(Vec::new())),
                manager_open: false,
                manager_rows: Vec::new(),
                manager_scroll_row: 0,
                manager_tags: Vec::new(),
                current_filter_tag: None,
                manager_close_countdown: None,
                list_clicks: Vec::new(),
                row_open_clicks: Vec::new(),
                header_arrows: false,
                header_open_clicks: 0,
                fail_op: None,
                interrupt_op: None,
                interrupt_left: 0,
                counts_always: false,
                letters_unread: false,
                shown_profile: None,
                tick_px: 90.0,
                extra_scroll_once: None,
                extra_on_down: None,
                scroll_moves: Vec::new(),
                scroll_limit: None,
                ocr_jitter: false,
                ocr_render_counter: 0,
                top_avatar_limit: None,
                scramble_names_from: None,
                scramble_counter: 0,
                new_friends: Vec::new(),
                new_friends_expanded: false,
                manager_misread: false,
                scroll_fail: false,
                hide_delay: 0,
                hide_header_reads: std::collections::HashMap::new(),
            }
        }

        fn current_sticky_group_idx(&self) -> Option<usize> {
            let has_nf = !self.new_friends.is_empty() || self.new_friends_expanded;
            let mut cur_y = if has_nf {
                130.0
                    + if self.new_friends_expanded {
                        self.new_friends.len() as f64 * 70.0
                    } else {
                        0.0
                    }
            } else {
                90.0
            };
            for (idx, g) in self.groups.iter().enumerate() {
                let header_y = cur_y - self.scroll_offset;
                let content_start_vy = cur_y + 40.0;
                let mut content_end_vy = content_start_vy;
                if g.expanded {
                    for (_l, items) in &g.letter_sections {
                        content_end_vy += 36.0 + 54.0 * items.len() as f64;
                    }
                }
                cur_y = if g.expanded {
                    content_end_vy
                } else {
                    cur_y + 40.0
                };

                if g.expanded {
                    let content_screen_end = content_end_vy - self.scroll_offset;
                    let content_screen_start = content_start_vy - self.scroll_offset;
                    if header_y < 62.0 && content_screen_end > 62.0 && content_screen_start < 640.0
                    {
                        return Some(idx);
                    }
                }
            }
            None
        }

        fn render_list(&self) -> (Vec<OcrLine>, Vec<f64>) {
            let sticky_idx = self.current_sticky_group_idx();
            let mut lines = Vec::new();
            let mut avatars: Vec<f64> = Vec::new();

            // 搜索框：center_y = 20.0
            let search_y = 20.0 - self.scroll_offset;
            if search_y >= 40.0 && search_y <= 640.0 {
                lines.push(OcrLine {
                    text: "搜索".to_string(),
                    x: 100.0,
                    y: search_y,
                    w: 60.0,
                    h: 20.0,
                });
            }

            // 通讯录管理按钮：实测 x≈131、y≈59
            let mgr_y = 59.0 - self.scroll_offset;
            if mgr_y >= 40.0 && mgr_y <= 640.0 {
                let mgr_text = if self.manager_misread {
                    "8通i录官埋".to_string()
                } else {
                    "8通讯录管理".to_string()
                };
                lines.push(OcrLine {
                    text: mgr_text,
                    x: 131.0,
                    y: mgr_y,
                    w: 80.0,
                    h: 20.0,
                });
            }

            let has_nf = !self.new_friends.is_empty() || self.new_friends_expanded;
            if has_nf {
                // 新的朋友：在「通讯录管理」下方渲染 〉新的朋友（展开时渲染为 新的朋友、x=91），展开时每条申请占 70 点：名字行（x=133）+ 消息行（x=133，y+24），并给名字行一个头像 y。
                let nf_header_y = 114.0 - self.scroll_offset;
                if nf_header_y >= 40.0 && nf_header_y <= 640.0 {
                    let nf_title = if self.new_friends_expanded {
                        "新的朋友".to_string()
                    } else {
                        "〉新的朋友".to_string()
                    };
                    let nf_x = if self.new_friends_expanded {
                        91.0
                    } else {
                        79.0
                    };
                    lines.push(OcrLine {
                        text: nf_title,
                        x: nf_x,
                        y: nf_header_y,
                        w: 100.0,
                        h: 24.0,
                    });
                }
            }

            let mut cur_y = if has_nf {
                let mut y_acc = 130.0;
                if self.new_friends_expanded {
                    for app_name in &self.new_friends {
                        let name_y = y_acc + 20.0 - self.scroll_offset;
                        if name_y - 14.0 >= 0.0 && name_y + 14.0 <= 640.0 {
                            avatars.push(name_y);
                        }
                        if name_y >= 40.0 && name_y <= 640.0 {
                            lines.push(OcrLine {
                                text: app_name.clone(),
                                x: 133.0,
                                y: name_y,
                                w: 100.0,
                                h: 20.0,
                            });
                        }
                        let msg_y = name_y + 24.0;
                        if msg_y >= 40.0 && msg_y <= 640.0 {
                            lines.push(OcrLine {
                                text: "请求添加你为朋友".to_string(),
                                x: 133.0,
                                y: msg_y,
                                w: 120.0,
                                h: 20.0,
                            });
                        }
                        y_acc += 70.0;
                    }
                }
                y_acc
            } else {
                90.0
            };

            for g in &self.groups {
                let header_center_y = cur_y + 20.0 - self.scroll_offset;
                if header_center_y >= 40.0 && header_center_y <= 640.0 {
                    let title = if g.expanded {
                        g.expanded_misread.clone().unwrap_or_else(|| {
                            g.title
                                .trim_start_matches(|c| {
                                    c == '〉' || c == '>' || c == '∨' || c == ' '
                                })
                                .to_string()
                        })
                    } else if self.header_arrows {
                        format!(
                            "> {}",
                            g.title.trim_start_matches(|c| c == '〉'
                                || c == '>'
                                || c == '∨'
                                || c == ' ')
                        )
                    } else if g.title.starts_with('〉') || g.title.starts_with('>') {
                        g.title.clone()
                    } else {
                        format!("〉{}", g.title)
                    };
                    let x = if g.expanded { 93.0 } else { 79.0 };
                    lines.push(OcrLine {
                        text: title,
                        x,
                        y: header_center_y,
                        w: 120.0,
                        h: 24.0,
                    });
                    if !g.expanded || self.counts_always {
                        lines.push(OcrLine {
                            text: g.total_contacts().to_string(),
                            x: 271.0,
                            y: header_center_y,
                            w: 30.0,
                            h: 20.0,
                        });
                    }
                }
                cur_y += 40.0;

                if g.expanded {
                    for (letter, items) in &g.letter_sections {
                        let letter_center_y = cur_y + 18.0 - self.scroll_offset;
                        if letter_center_y >= 40.0
                            && letter_center_y <= 640.0
                            && !self.letters_unread
                        {
                            lines.push(OcrLine {
                                text: letter.clone(),
                                x: 95.0,
                                y: letter_center_y,
                                w: 20.0,
                                h: 20.0,
                            });
                        }
                        cur_y += 36.0;

                        for item in items {
                            let item_center_y = cur_y + 27.0 - self.scroll_offset;
                            if item_center_y - 14.0 >= 0.0 && item_center_y + 14.0 <= 640.0 {
                                avatars.push(item_center_y);
                            }
                            if item_center_y >= 40.0 && item_center_y <= 640.0 {
                                if !item.unreadable {
                                    let display_name = item.remark.as_deref().unwrap_or(&item.name);
                                    lines.push(OcrLine {
                                        text: display_name.to_string(),
                                        x: 133.0,
                                        y: item_center_y,
                                        w: 100.0,
                                        h: 20.0,
                                    });
                                }
                            }
                            cur_y += 54.0;
                        }
                    }
                }
            }

            if self.scroll_offset <= 0.0
                && let Some(limit) = self.top_avatar_limit
            {
                avatars.truncate(limit);
            }

            // 真机识别结果的 y 是文字框上沿
            for l in &mut lines {
                l.y -= l.h / 2.0;
            }

            if let Some(idx) = sticky_idx {
                let g = &self.groups[idx];
                lines.retain(|l| l.y >= 80.0);
                avatars.retain(|ay| *ay >= 80.0);

                let title = g.expanded_misread.clone().unwrap_or_else(|| {
                    g.title
                        .trim_start_matches(|c| c == '〉' || c == '>' || c == '∨' || c == ' ')
                        .to_string()
                });
                lines.push(OcrLine {
                    text: title,
                    x: 93.0,
                    y: 62.0,
                    w: 120.0,
                    h: 24.0,
                });
                lines.push(OcrLine {
                    text: g.total_contacts().to_string(),
                    x: 271.0,
                    y: 65.0,
                    w: 30.0,
                    h: 20.0,
                });
            }

            (lines, avatars)
        }

        fn render_list_with_hide(&mut self) -> (Vec<OcrLine>, Vec<f64>) {
            let (mut lines, avatars) = self.render_list();
            if self.ocr_jitter {
                let delta = match self.ocr_render_counter % 3 {
                    1 => 1.5,
                    2 => -1.5,
                    _ => 0.0,
                };
                self.ocr_render_counter = self.ocr_render_counter.wrapping_add(1);
                for l in &mut lines {
                    l.y += delta;
                }
            }
            if self.hide_delay > 0 {
                self.hide_delay -= 1;
                return (lines, avatars);
            }
            for (&cat, count) in self.hide_header_reads.iter_mut() {
                if *count > 0 {
                    lines.retain(|l| {
                        if l.x < 115.0 {
                            if let Some(c) = group_title_category(&l.text) {
                                if c == cat {
                                    return false;
                                }
                            }
                        }
                        true
                    });
                    if *count != usize::MAX {
                        *count -= 1;
                    }
                }
            }
            (lines, avatars)
        }

        /// 列表内容总高度（虚拟坐标，从 0 起）
        fn content_height(&self) -> f64 {
            let has_nf = !self.new_friends.is_empty() || self.new_friends_expanded;
            let mut cur_y = if has_nf {
                130.0
                    + if self.new_friends_expanded {
                        self.new_friends.len() as f64 * 70.0
                    } else {
                        0.0
                    }
            } else {
                90.0
            };
            for g in &self.groups {
                cur_y += 40.0;
                if g.expanded {
                    for (_l, items) in &g.letter_sections {
                        cur_y += 36.0 + 54.0 * items.len() as f64;
                    }
                }
            }
            cur_y
        }

        fn find_item_at_virtual_y(
            &self,
            vy: f64,
        ) -> Option<(&VirtualGroup, Option<&VirtualContactItem>, bool, bool)> {
            let has_nf = !self.new_friends.is_empty() || self.new_friends_expanded;
            let mut cur_y = if has_nf {
                130.0
                    + if self.new_friends_expanded {
                        self.new_friends.len() as f64 * 70.0
                    } else {
                        0.0
                    }
            } else {
                90.0
            };
            for g in &self.groups {
                if vy >= cur_y && vy < cur_y + 40.0 {
                    return Some((g, None, true, false));
                }
                cur_y += 40.0;

                if g.expanded {
                    for (_letter, items) in &g.letter_sections {
                        if vy >= cur_y && vy < cur_y + 36.0 {
                            return Some((g, None, false, true));
                        }
                        cur_y += 36.0;

                        for item in items {
                            if vy >= cur_y && vy < cur_y + 54.0 {
                                return Some((g, Some(item), false, false));
                            }
                            cur_y += 54.0;
                        }
                    }
                }
            }
            None
        }
    }

    impl CoordinatorCapture for VirtualContactsUi {
        fn start<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }
        fn close<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }
        fn frame<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = Result<Frame>> + Send + 'a>> {
            Box::pin(async { bail!("not implemented") })
        }
        fn scroll<'a>(
            &'a mut self,
            _direction: &'a str,
            _amount: u32,
        ) -> Pin<Box<dyn Future<Output = Result<Frame>> + Send + 'a>> {
            Box::pin(async { bail!("not implemented") })
        }
        fn call<'a>(
            &'a mut self,
            op: &'a str,
            params: Value,
        ) -> Pin<Box<dyn Future<Output = Result<Value>> + Send + 'a>> {
            let calls = self.calls.clone();
            calls.lock().unwrap().push((op.to_string(), params.clone()));

            if self.interrupt_op.as_deref() == Some(op) && self.interrupt_left > 0 {
                self.interrupt_left -= 1;
                return Box::pin(async {
                    bail!("private visual operation failed: invalid(\"user_input_detected\")")
                });
            }
            if self.fail_op.as_deref() == Some(op) {
                return Box::pin(async {
                    bail!(
                        "private visual operation failed: invalid(\"layout_mismatch:input_divider\")"
                    )
                });
            }
            if op == "contacts_enter" {
                self.scroll_offset = 0.0;
                return Box::pin(async { Ok(json!({"ok": true})) });
            }
            if op == "contacts_leave" {
                return Box::pin(async { Ok(json!({"ok": true})) });
            }
            if op == "contacts_headers" {
                let (lines, avatars) = self.render_list_with_hide();
                return Box::pin(async move { Ok(json!({"lines": lines, "avatars": avatars})) });
            }
            if op == "contacts_scroll_list" {
                if self.scroll_fail {
                    return Box::pin(async {
                        bail!(
                            "private visual operation failed: invalid(\"layout_mismatch:scroll_failed\")"
                        )
                    });
                }
                let dir = params
                    .get("direction")
                    .and_then(|v| v.as_str())
                    .unwrap_or("down");
                let ticks = params
                    .get("ticks")
                    .and_then(|v| v.as_u64())
                    .and_then(|v| u32::try_from(v).ok())
                    .unwrap_or(1);
                if dir == "down"
                    && let Some((step, extra)) = self.extra_on_down
                    && self
                        .scroll_moves
                        .iter()
                        .filter(|(dir, _, _)| dir == "down")
                        .count()
                        == step
                {
                    self.extra_scroll_once = Some(extra);
                    self.extra_on_down = None;
                }
                let before = self.scroll_offset;
                let distance =
                    f64::from(ticks) * self.tick_px + self.extra_scroll_once.take().unwrap_or(0.0);
                if dir == "down" {
                    // 与真机一致：滚到底就停住
                    let natural_max = (self.content_height() - 600.0).max(0.0);
                    let max_offset = self
                        .scroll_limit
                        .map_or(natural_max, |limit| limit.max(0.0).min(natural_max));
                    self.scroll_offset = (self.scroll_offset + distance).clamp(0.0, max_offset);
                } else {
                    self.scroll_offset = (self.scroll_offset - distance).max(0.0);
                }
                self.scroll_moves
                    .push((dir.to_string(), ticks, self.scroll_offset - before));
                let (mut lines, avatars) = self.render_list_with_hide();
                if self
                    .scramble_names_from
                    .is_some_and(|from| self.scroll_offset >= from)
                {
                    self.scramble_counter += 1;
                    for line in lines.iter_mut().filter(|l| l.x >= 115.0 && l.x < 250.0) {
                        line.text.push_str(&format!("{}", self.scramble_counter));
                    }
                }
                return Box::pin(async move { Ok(json!({"lines": lines, "avatars": avatars})) });
            }
            if op == "contacts_click_list" {
                let x = params.get("x").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let y = params.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
                if x < 60.0 || x > 300.0 || y < 40.0 || y > 640.0 {
                    return Box::pin(async { bail!("contacts_click_outside_list") });
                }
                self.list_clicks.push((x, y));

                // 点在吸顶标题上（50<=y<=80 且当前有吸顶）→ 该组收起，并且 scroll_offset = 0
                if y >= 50.0 && y <= 80.0 {
                    if let Some(sticky_idx) = self.current_sticky_group_idx() {
                        self.groups[sticky_idx].expanded = false;
                        self.scroll_offset = 0.0;
                        let (lines, avatars) = self.render_list_with_hide();
                        return Box::pin(
                            async move { Ok(json!({"lines": lines, "avatars": avatars})) },
                        );
                    }
                }

                let vy = y + self.scroll_offset;
                if (vy - 59.0).abs() <= 15.0 {
                    self.manager_open = true;
                    self.calls.lock().unwrap().push((
                        "contacts_manager_opened_by_click".to_string(),
                        json!({"y": y}),
                    ));
                    let (lines, avatars) = self.render_list_with_hide();
                    return Box::pin(
                        async move { Ok(json!({"lines": lines, "avatars": avatars})) },
                    );
                }

                let has_nf = !self.new_friends.is_empty() || self.new_friends_expanded;
                if has_nf && vy >= 90.0 && vy < 130.0 {
                    self.new_friends_expanded = !self.new_friends_expanded;
                    let (lines, avatars) = self.render_list_with_hide();
                    return Box::pin(
                        async move { Ok(json!({"lines": lines, "avatars": avatars})) },
                    );
                }

                let mut cur_y = if has_nf {
                    130.0
                        + if self.new_friends_expanded {
                            self.new_friends.len() as f64 * 70.0
                        } else {
                            0.0
                        }
                } else {
                    90.0
                };
                for g in &mut self.groups {
                    if vy >= cur_y && vy < cur_y + 40.0 {
                        g.expanded = !g.expanded;
                        break;
                    }
                    cur_y += 40.0;
                    if g.expanded {
                        for (_letter, items) in &g.letter_sections {
                            cur_y += 36.0;
                            cur_y += 54.0 * items.len() as f64;
                        }
                    }
                }
                let (lines, avatars) = self.render_list_with_hide();
                return Box::pin(async move { Ok(json!({"lines": lines, "avatars": avatars})) });
            }
            if op == "contacts_open_row" {
                let y = params.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
                if y < 40.0 || y > 640.0 {
                    return Box::pin(async { bail!("contacts_click_outside_list") });
                }
                self.row_open_clicks.push(y);
                let vy = y + self.scroll_offset;
                if (vy - 59.0).abs() <= 15.0 {
                    // 点到「通讯录管理」按钮：真机会打开管理窗口
                    self.manager_open = true;
                    self.calls.lock().unwrap().push((
                        "contacts_manager_opened_by_click".to_string(),
                        json!({"y": y}),
                    ));
                    return Box::pin(async { Ok(json!({"lines": []})) });
                }
                let found = self.find_item_at_virtual_y(vy);
                if let Some((_group, Some(item), false, false)) = found {
                    let changed = self.shown_profile.as_deref() != Some(item.name.as_str());
                    if let Some(ref mis) = item.misaligned_profile {
                        let lines = mis.clone();
                        return Box::pin(
                            async move { Ok(json!({"lines": lines, "changed": true})) },
                        );
                    }
                    let item_name = item.name.clone();
                    let mut lines = Vec::new();
                    lines.push(line(&item.name, 520.0, 60.0));
                    if let Some(ref wid) = item.wechat_id {
                        lines.push(line(&format!("微信号：{}", wid), 520.0, 90.0));
                    }
                    if let Some(ref rmk) = item.remark {
                        lines.push(line(&format!("备注：{}", rmk), 520.0, 120.0));
                    }
                    lines.push(line("地区中国 测试省", 520.0, 150.0));
                    if let Some(ref ent) = item.enterprise {
                        lines.push(line(&format!("企业{}", ent), 520.0, 180.0));
                    }
                    if let Some(ref rn) = item.real_name {
                        lines.push(line(&format!("实名{}", rn), 520.0, 210.0));
                    }
                    self.shown_profile = Some(item_name);
                    return Box::pin(
                        async move { Ok(json!({"lines": lines, "changed": changed})) },
                    );
                }
                // 点到分组标题：真机上会切换展开/收起（危险点击）
                if let Some((_g, None, true, false)) = found {
                    self.header_open_clicks += 1;
                    let mut cur_y = 130.0
                        + if self.new_friends_expanded {
                            self.new_friends.len() as f64 * 70.0
                        } else {
                            0.0
                        };
                    for g in &mut self.groups {
                        if vy >= cur_y && vy < cur_y + 40.0 {
                            g.expanded = !g.expanded;
                            break;
                        }
                        cur_y += 40.0;
                        if g.expanded {
                            for (_letter, items) in &g.letter_sections {
                                cur_y += 36.0 + 54.0 * items.len() as f64;
                            }
                        }
                    }
                    return Box::pin(async { Ok(json!({"lines": []})) });
                }
                // 字母行或空白区：无资料卡
                return Box::pin(async { Ok(json!({"lines": []})) });
            }
            if op == "contacts_manager_open" {
                self.manager_open = true;
                self.manager_scroll_row = 0;
                return Box::pin(async {
                    Ok(json!({"window": {"x": 200, "y": 100, "w": 720, "h": 560}}))
                });
            }
            if op == "contacts_manager_close" {
                if !self.manager_open {
                    return Box::pin(async { bail!("contacts_manager_missing") });
                }
                self.manager_open = false;
                return Box::pin(async { Ok(json!({"closed": true})) });
            }
            if op == "contacts_manager_page"
                || op == "contacts_manager_scroll"
                || op == "contacts_manager_filter"
            {
                if !self.manager_open {
                    return Box::pin(async { bail!("contacts_manager_missing") });
                }
                if let Some(ref mut cnt) = self.manager_close_countdown {
                    if *cnt == 0 {
                        self.manager_open = false;
                        self.manager_close_countdown = None;
                        return Box::pin(async { bail!("contacts_manager_missing") });
                    } else {
                        *cnt -= 1;
                    }
                }

                if op == "contacts_manager_filter" {
                    let kind = params.get("kind").and_then(|v| v.as_str()).unwrap_or("all");
                    if kind == "tag" {
                        let y = params.get("y").and_then(|v| v.as_f64()).unwrap_or(0.0);
                        if let Some((tag, _)) = self
                            .manager_tags
                            .iter()
                            .find(|(_, ty)| (ty - y).abs() < 10.0)
                        {
                            self.current_filter_tag = Some(tag.clone());
                        } else {
                            return Box::pin(async { bail!("contacts_filter_position_invalid") });
                        }
                    } else {
                        self.current_filter_tag = None;
                    }
                    self.manager_scroll_row = 0;
                } else if op == "contacts_manager_scroll" {
                    let dir = params
                        .get("direction")
                        .and_then(|v| v.as_str())
                        .unwrap_or("down");
                    let ticks = params.get("ticks").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
                    let filtered_rows: Vec<_> = self
                        .manager_rows
                        .iter()
                        .filter(|r| {
                            if let Some(ref tag) = self.current_filter_tag {
                                r.tags.contains(tag)
                            } else {
                                true
                            }
                        })
                        .collect();
                    let max_start = filtered_rows.len().saturating_sub(10);
                    if dir == "down" {
                        self.manager_scroll_row = (self.manager_scroll_row + ticks).min(max_start);
                    } else {
                        self.manager_scroll_row = self.manager_scroll_row.saturating_sub(ticks);
                    }
                }

                let filtered_rows: Vec<_> = self
                    .manager_rows
                    .iter()
                    .filter(|r| {
                        if let Some(ref tag) = self.current_filter_tag {
                            r.tags.contains(tag)
                        } else {
                            true
                        }
                    })
                    .collect();

                let mut lines = Vec::new();
                lines.push(line("全部", 40.0, 52.0));
                lines.push(line("标签", 40.0, 167.0));
                for (tag_name, tag_y) in &self.manager_tags {
                    lines.push(line(tag_name, 40.0, *tag_y));
                }

                let page_rows = filtered_rows.iter().skip(self.manager_scroll_row).take(10);
                for (idx, r) in page_rows.enumerate() {
                    let y = 96.0 + 48.0 * idx as f64;
                    if let Some(ref nm) = r.name {
                        lines.push(line(nm, 300.0, y));
                    }
                    if let Some(ref rmk) = r.remark {
                        lines.push(line(rmk, 385.0, y));
                    }
                    if !r.tags.is_empty() {
                        lines.push(line(&r.tags.join(","), 500.0, y));
                    }
                    if let Some(ref p) = r.permission {
                        lines.push(line(p, 620.0, y));
                    }
                }

                return Box::pin(async move {
                    Ok(json!({
                        "lines": lines,
                        "window": {"x": 200, "y": 100, "w": 720, "h": 560}
                    }))
                });
            }

            Box::pin(async { Ok(json!({})) })
        }
        fn retarget<'a>(
            &'a mut self,
            _recipient: &'a str,
            _directory: &'a Path,
            _names: &'a [String],
            _group: bool,
        ) -> Pin<Box<dyn Future<Output = Result<()>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }
        fn sessions<'a>(
            &'a mut self,
            _names: &'a [String],
        ) -> Pin<
            Box<dyn Future<Output = Result<Vec<crate::core::scheduler::SessionRow>>> + Send + 'a>,
        > {
            Box::pin(async { Ok(vec![]) })
        }
        fn download<'a>(
            &'a mut self,
            _media_id: &'a str,
            _kind: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<PathBuf>> + Send + 'a>> {
            Box::pin(async { bail!("not implemented") })
        }
        fn last_switch(&self) -> Option<Value> {
            None
        }
        fn ocr_status(&self) -> Option<OcrStatus> {
            None
        }
        fn is_connected(&self) -> bool {
            true
        }
    }

    fn line(text: &str, x: f64, y: f64) -> OcrLine {
        OcrLine {
            text: text.to_string(),
            x,
            y,
            w: 100.0,
            h: 20.0,
        }
    }

    #[tokio::test]
    async fn test_full_sync_counts_match_headers() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");

        let p_items = vec![
            VirtualContactItem {
                name: "张三".to_string(),
                remark: None,
                wechat_id: Some("wxid_p1".to_string()),
                enterprise: None,
                real_name: None,
                tags: vec![],
                friend_permission: None,
                unreadable: false,
                misaligned_profile: None,
            },
            VirtualContactItem {
                name: "李四".to_string(),
                remark: None,
                wechat_id: Some("wxid_p2".to_string()),
                enterprise: None,
                real_name: None,
                tags: vec![],
                friend_permission: None,
                unreadable: false,
                misaligned_profile: None,
            },
            VirtualContactItem {
                name: "王五".to_string(),
                remark: None,
                wechat_id: Some("wxid_p3".to_string()),
                enterprise: None,
                real_name: None,
                tags: vec![],
                friend_permission: None,
                unreadable: false,
                misaligned_profile: None,
            },
        ];
        let w_items = vec![VirtualContactItem {
            name: "企微员工赵".to_string(),
            remark: None,
            wechat_id: None,
            enterprise: Some("某某公司".to_string()),
            real_name: Some("赵六".to_string()),
            tags: vec![],
            friend_permission: None,
            unreadable: false,
            misaligned_profile: None,
        }];
        let o_items = vec![
            VirtualContactItem {
                name: "公众号一".to_string(),
                remark: None,
                wechat_id: Some("gh_off1".to_string()),
                enterprise: None,
                real_name: None,
                tags: vec![],
                friend_permission: None,
                unreadable: false,
                misaligned_profile: None,
            },
            VirtualContactItem {
                name: "公众号二".to_string(),
                remark: None,
                wechat_id: Some("gh_off2".to_string()),
                enterprise: None,
                real_name: None,
                tags: vec![],
                friend_permission: None,
                unreadable: false,
                misaligned_profile: None,
            },
        ];

        let g_personal = VirtualGroup {
            category: "personal".to_string(),
            title: "联系人".to_string(),
            letter_sections: vec![("P".to_string(), p_items)],
            expanded: false,
            expanded_misread: None,
        };
        let g_work = VirtualGroup {
            category: "work".to_string(),
            title: "企业微信联系人".to_string(),
            letter_sections: vec![("W".to_string(), w_items)],
            expanded: false,
            expanded_misread: None,
        };
        let g_official = VirtualGroup {
            category: "official".to_string(),
            title: "公众号、服务号".to_string(),
            letter_sections: vec![("O".to_string(), o_items)],
            expanded: false,
            expanded_misread: None,
        };

        let mut ui = VirtualContactsUi::new(vec![g_personal, g_work, g_official]);
        let no_yield = || false;
        let report = run_sync(
            &mut ui,
            &store,
            "test_acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();

        assert!(report.complete, "report: {report:?}");
        assert!(!report.yielded);
        assert_eq!(report.unreadable_rows, 0);
        let profiles = store.list_profiles("test_acct", None).unwrap();
        // 公众号不采集（用户 2026-11-08）：只有 3 个联系人 + 1 个企业微信联系人
        assert_eq!(profiles.len(), 4);
        assert!(
            profiles.iter().all(|p| p["category"] != "official"),
            "{profiles:?}"
        );
        assert!(report.per_category.iter().all(|(c, _, _)| c != "official"));
    }

    #[tokio::test]
    async fn test_sync_reports_incomplete_when_rows_unreadable() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");

        let p_items = vec![
            VirtualContactItem {
                name: "张三".to_string(),
                remark: None,
                wechat_id: Some("wxid_p1".to_string()),
                enterprise: None,
                real_name: None,
                tags: vec![],
                friend_permission: None,
                unreadable: false,
                misaligned_profile: None,
            },
            // 资料卡读不出任何文字
            VirtualContactItem {
                name: "李四".to_string(),
                remark: None,
                wechat_id: Some("wxid_p2".to_string()),
                enterprise: None,
                real_name: None,
                tags: vec![],
                friend_permission: None,
                unreadable: false,
                misaligned_profile: Some(vec![]),
            },
        ];
        let g_personal = VirtualGroup {
            category: "personal".to_string(),
            title: "联系人".to_string(),
            letter_sections: vec![("P".to_string(), p_items)],
            expanded: false,
            expanded_misread: None,
        };

        let mut ui = VirtualContactsUi::new(vec![g_personal]);
        let no_yield = || false;
        let report = run_sync(
            &mut ui,
            &store,
            "test_acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();
        assert!(!report.complete);
        assert_eq!(report.unreadable_rows, 1);
        let res_file = state_dir.join("contacts-sync-result.json");
        assert!(res_file.exists());
        let val: Value = serde_json::from_str(&fs::read_to_string(res_file).unwrap()).unwrap();
        assert_eq!(val["complete"], false);
    }

    #[tokio::test]
    async fn test_incremental_only_opens_changed_rows() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");

        for i in 1..=3 {
            let p = ProfileInput {
                category: "personal".to_string(),
                wechat_id: Some(format!("wxid_p{i}")),
                nickname: format!("用户{i}"),
                remark: None,
                region: None,
                source: None,
                added_on: None,
                common_groups: None,
                enterprise: None,
                real_name: None,
                tags: vec![],
                friend_permission: None,
            };
            store.upsert_profile("test_acct", &p, 500).unwrap();
        }

        let p_items = (1..=4)
            .map(|i| VirtualContactItem {
                name: format!("用户{i}"),
                remark: None,
                wechat_id: Some(format!("wxid_p{i}")),
                enterprise: None,
                real_name: None,
                tags: vec![],
                friend_permission: None,
                unreadable: false,
                misaligned_profile: None,
            })
            .collect();
        let g_personal = VirtualGroup {
            category: "personal".to_string(),
            title: "联系人".to_string(),
            letter_sections: vec![("U".to_string(), p_items)],
            expanded: false,
            expanded_misread: None,
        };

        let mut ui = VirtualContactsUi::new(vec![g_personal]);
        ui.manager_rows = (1..=4)
            .map(|i| ManagerRow {
                row_y: 96.0 + 48.0 * ((i - 1) as f64),
                name: Some(format!("用户{i}")),
                remark: None,
                tags: vec![],
                permission: None,
            })
            .collect();

        let no_yield = || false;
        let report = run_sync(
            &mut ui,
            &store,
            "test_acct",
            SyncMode::Incremental,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();
        assert!(report.complete);
        let open_row_calls = ui
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(op, _)| op == "contacts_open_row")
            .count();
        assert_eq!(
            open_row_calls, 1,
            "Only the 4th new user should trigger contacts_open_row"
        );
    }

    #[tokio::test]
    async fn test_sync_never_requests_forbidden_click() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");

        let p_items = vec![VirtualContactItem {
            name: "张三".to_string(),
            remark: None,
            wechat_id: Some("wxid_p1".to_string()),
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
            unreadable: false,
            misaligned_profile: None,
        }];
        let g = VirtualGroup {
            category: "personal".to_string(),
            title: "联系人".to_string(),
            letter_sections: vec![("Z".to_string(), p_items)],
            expanded: false,
            expanded_misread: None,
        };

        let mut ui = VirtualContactsUi::new(vec![g]);
        let no_yield = || false;
        run_sync(
            &mut ui,
            &store,
            "test_acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();

        let calls = ui.calls.lock().unwrap();
        for (op, params) in calls.iter() {
            if op == "contacts_click_list" {
                let x = params["x"].as_f64().unwrap_or(0.0);
                let y = params["y"].as_f64().unwrap_or(0.0);
                assert!(!(x >= 420.0 && x <= 840.0 && y >= 440.0));
            }
        }
    }

    #[tokio::test]
    async fn test_sync_pauses_and_restores_auto_reply() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        fs::create_dir_all(&state_dir).unwrap();
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
        let pause_file = state_dir.join("admin-pause.json");

        let p_items = vec![VirtualContactItem {
            name: "张三".to_string(),
            remark: None,
            wechat_id: Some("wxid_p1".to_string()),
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
            unreadable: false,
            misaligned_profile: None,
        }];
        let g = VirtualGroup {
            category: "personal".to_string(),
            title: "联系人".to_string(),
            letter_sections: vec![("Z".to_string(), p_items)],
            expanded: false,
            expanded_misread: None,
        };

        let mut ui = VirtualContactsUi::new(vec![g]);

        // Case A: pause_file did not exist initially -> removed after sync
        assert!(!pause_file.exists());
        let no_yield = || false;
        run_sync(
            &mut ui,
            &store,
            "test_acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();
        assert!(!pause_file.exists());

        // Case B: pause_file existed initially -> remains after sync
        fs::write(&pause_file, b"{\"paused\":true}").unwrap();
        run_sync(
            &mut ui,
            &store,
            "test_acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            2000,
        )
        .await
        .unwrap();
        assert!(pause_file.exists());
    }

    #[tokio::test]
    async fn test_sync_logs_counts_only() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");

        let secret_name = "秘密联系人甲";
        let secret_wxid = "wxid_secret_999";
        let p_items = vec![VirtualContactItem {
            name: secret_name.to_string(),
            remark: None,
            wechat_id: Some(secret_wxid.to_string()),
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
            unreadable: false,
            misaligned_profile: None,
        }];
        let g = VirtualGroup {
            category: "personal".to_string(),
            title: "联系人".to_string(),
            letter_sections: vec![("M".to_string(), p_items)],
            expanded: false,
            expanded_misread: None,
        };

        let mut ui = VirtualContactsUi::new(vec![g]);

        let log_buffer = Arc::new(Mutex::new(Vec::<u8>::new()));
        let writer = log_buffer.clone();

        struct BufWriter(Arc<Mutex<Vec<u8>>>);
        impl std::io::Write for BufWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || BufWriter(writer.clone()))
            .finish();

        let no_yield = || false;
        let _guard = tracing::subscriber::set_default(subscriber);
        run_sync(
            &mut ui,
            &store,
            "test_acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();
        drop(_guard);

        let logs = String::from_utf8(log_buffer.lock().unwrap().clone()).unwrap();
        assert!(
            !logs.contains(secret_name),
            "Logs leaked secret name: {}",
            logs
        );
        assert!(
            !logs.contains(secret_wxid),
            "Logs leaked secret wxid: {}",
            logs
        );
    }

    #[tokio::test]
    async fn test_full_sync_with_letter_rows_and_scrolling_attaches_profiles_to_right_names() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");

        // 22 人带字母行，需滚动
        let letters = vec![
            ("A", vec!["安安", "傲天", "艾伦", "阿强"]),
            ("B", vec!["白白", "包包", "贝贝", "冰冰", "彬彬"]),
            ("C", vec!["陈陈", "程程", "楚楚", "春春"]),
            ("D", vec!["大大", "丹丹", "点点", "东东", "冬冬"]),
            ("E", vec!["鄂鄂", "恩恩", "二郎", "尔康"]),
        ];

        let mut contact_idx = 0;
        let mut sections = Vec::new();
        for (let_str, names) in letters {
            let mut items = Vec::new();
            for n in names {
                contact_idx += 1;
                items.push(VirtualContactItem {
                    name: n.to_string(),
                    remark: None,
                    wechat_id: Some(format!("wxid_user_{contact_idx:02}")),
                    enterprise: None,
                    real_name: None,
                    tags: vec![],
                    friend_permission: None,
                    unreadable: false,
                    misaligned_profile: None,
                });
            }
            sections.push((let_str.to_string(), items));
        }

        let group = VirtualGroup {
            category: "personal".to_string(),
            title: "联系人".to_string(),
            letter_sections: sections,
            expanded: false,
            expanded_misread: None,
        };

        let mut ui = VirtualContactsUi::new(vec![group]);
        let no_yield = || false;
        let report = run_sync(
            &mut ui,
            &store,
            "test_acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();
        assert!(report.complete, "report should be complete: {report:?}");
        assert_eq!(report.per_category, vec![("personal".to_string(), 22, 22)]);

        let profiles = store.list_profiles("test_acct", Some("personal")).unwrap();
        assert_eq!(profiles.len(), 22);

        // 验证每个微信号对应名字正确
        for (i, p) in profiles.iter().enumerate() {
            let wid = p.get("wechat_id").and_then(|v| v.as_str()).unwrap();
            let _nick = p.get("nickname").and_then(|v| v.as_str()).unwrap();
            let expected_idx: usize = wid.strip_prefix("wxid_user_").unwrap().parse().unwrap();
            assert_eq!(expected_idx, i + 1);
        }
    }

    #[tokio::test]
    async fn test_sync_never_clicks_group_header_as_contact() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");

        let g1 = VirtualGroup {
            category: "official".to_string(),
            title: "公众号、服务号".to_string(),
            letter_sections: vec![(
                "G".to_string(),
                vec![VirtualContactItem {
                    name: "公众号甲".to_string(),
                    remark: None,
                    wechat_id: Some("gh_111".to_string()),
                    enterprise: None,
                    real_name: None,
                    tags: vec![],
                    friend_permission: None,
                    unreadable: false,
                    misaligned_profile: None,
                }],
            )],
            expanded: false,
            expanded_misread: None,
        };
        let g2 = VirtualGroup {
            category: "personal".to_string(),
            title: "联系人".to_string(),
            letter_sections: vec![(
                "Z".to_string(),
                vec![VirtualContactItem {
                    name: "张三".to_string(),
                    remark: None,
                    wechat_id: Some("wxid_zs".to_string()),
                    enterprise: None,
                    real_name: None,
                    tags: vec![],
                    friend_permission: None,
                    unreadable: false,
                    misaligned_profile: None,
                }],
            )],
            expanded: false,
            expanded_misread: None,
        };

        let mut ui = VirtualContactsUi::new(vec![g1, g2]);
        let no_yield = || false;
        run_sync(
            &mut ui,
            &store,
            "test_acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();

        // 检查所有 open_row 点击的 y，不得落在 header 或字母行
        for &y in &ui.row_open_clicks {
            let vy = y + ui.scroll_offset;
            let found = ui.find_item_at_virtual_y(vy);
            if let Some((_, _, is_header, is_letter)) = found {
                assert!(
                    !is_header,
                    "contacts_open_row clicked on group header at y={y}"
                );
                assert!(
                    !is_letter,
                    "contacts_open_row clicked on letter row at y={y}"
                );
            }
        }
    }

    #[tokio::test]
    async fn test_misaligned_profile_is_not_written() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");

        // 张三行的资料卡返回了李四的资料（名字错位）
        let misaligned_lines = vec![
            line("李四", 520.0, 60.0),
            line("微信号：wxid_lisi", 520.0, 90.0),
        ];

        let g = VirtualGroup {
            category: "personal".to_string(),
            title: "联系人".to_string(),
            letter_sections: vec![(
                "Z".to_string(),
                vec![VirtualContactItem {
                    name: "张三".to_string(),
                    remark: None,
                    wechat_id: Some("wxid_zhangsan".to_string()),
                    enterprise: None,
                    real_name: None,
                    tags: vec![],
                    friend_permission: None,
                    unreadable: false,
                    misaligned_profile: Some(misaligned_lines),
                }],
            )],
            expanded: false,
            expanded_misread: None,
        };

        let mut ui = VirtualContactsUi::new(vec![g]);
        let no_yield = || false;
        let report = run_sync(
            &mut ui,
            &store,
            "test_acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();

        assert!(!report.complete);
        assert_eq!(report.unreadable_rows, 1);
        assert!(
            ui.row_open_clicks.len() == 2,
            "Retry a mismatched named card exactly once"
        );
        let profiles = store.list_profiles("test_acct", None).unwrap();
        assert_eq!(
            profiles.len(),
            0,
            "Misaligned profile must not be written to db"
        );
    }

    #[tokio::test]
    async fn test_row_without_readable_name_is_opened_by_avatar_without_misattribution() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");

        let g = VirtualGroup {
            category: "personal".to_string(),
            title: "联系人".to_string(),
            letter_sections: vec![(
                "A".to_string(),
                vec![
                    VirtualContactItem {
                        name: "用户A".to_string(),
                        remark: None,
                        wechat_id: Some("wxid_a".to_string()),
                        enterprise: None,
                        real_name: None,
                        tags: vec![],
                        friend_permission: None,
                        unreadable: false,
                        misaligned_profile: None,
                    },
                    VirtualContactItem {
                        name: "用户B".to_string(),
                        remark: None,
                        wechat_id: Some("wxid_b".to_string()),
                        enterprise: None,
                        real_name: None,
                        tags: vec![],
                        friend_permission: None,
                        unreadable: true, // 认不出名字
                        misaligned_profile: None,
                    },
                    VirtualContactItem {
                        name: "用户C".to_string(),
                        remark: None,
                        wechat_id: Some("wxid_c".to_string()),
                        enterprise: None,
                        real_name: None,
                        tags: vec![],
                        friend_permission: None,
                        unreadable: false,
                        misaligned_profile: None,
                    },
                ],
            )],
            expanded: false,
            expanded_misread: None,
        };

        let mut ui = VirtualContactsUi::new(vec![g]);
        let no_yield = || false;
        let report = run_sync(
            &mut ui,
            &store,
            "test_acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();

        // 列表上认不出名字的行仍按头像点开，资料卡换成了新的人就记下；三个人的微信号各归各位
        assert!(report.complete, "{report:?}");
        let profiles = store.list_profiles("test_acct", None).unwrap();
        assert_eq!(profiles.len(), 3);
        for (nick, wid) in [
            ("用户A", "wxid_a"),
            ("用户B", "wxid_b"),
            ("用户C", "wxid_c"),
        ] {
            assert!(
                profiles
                    .iter()
                    .any(|p| p["nickname"] == nick && p["wechat_id"] == wid),
                "{nick} 应对应 {wid}: {profiles:?}"
            );
        }
    }

    #[tokio::test]
    async fn test_daily_sync_attempted_at_most_once_per_day_even_if_incomplete() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        fs::create_dir_all(&state_dir).unwrap();
        let res_path = account_state_path(&state_dir, "test_acct", "result");
        let _attempt_path = state_dir.join("contacts-sync-daily-attempt.json");

        // 写入一次不完整同步结果
        fs::write(
            &res_path,
            serde_json::to_string(&json!({
                "finished_at_ms": 1000000000000_i64,
                "complete": false,
            }))
            .unwrap(),
        )
        .unwrap();

        // 检查在同一天（未跨天且未满20小时）是否会再次触发
        let now_sec = 1000000000.0 + 3600.0; // 1小时后
        assert!(!should_attempt_daily_sync(
            &state_dir,
            "test_acct",
            true,
            now_sec
        ));

        // 记录当天 attempt
        record_daily_sync_attempt(&state_dir, "test_acct", now_sec).unwrap();
        assert!(!should_attempt_daily_sync(
            &state_dir,
            "test_acct",
            true,
            now_sec + 3600.0
        ));
    }

    #[test]
    fn test_stale_contacts_sync_pause_cleared_on_startup() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        fs::create_dir_all(&state_dir).unwrap();
        let pause_file = state_dir.join("admin-pause.json");

        // Case 1: reason == contacts_sync -> 清理
        fs::write(
            &pause_file,
            serde_json::to_string(&json!({
                "paused": true,
                "reason": "contacts_sync"
            }))
            .unwrap(),
        )
        .unwrap();
        clean_stale_contacts_sync_pause(&state_dir);
        assert!(
            !pause_file.exists(),
            "Stale contacts_sync pause must be removed"
        );

        // Case 2: reason == manual -> 不清理
        fs::write(
            &pause_file,
            serde_json::to_string(&json!({
                "paused": true,
                "reason": "manual_admin"
            }))
            .unwrap(),
        )
        .unwrap();
        clean_stale_contacts_sync_pause(&state_dir);
        assert!(pause_file.exists(), "User manual pause must NOT be removed");
    }
    fn letter_group(
        category: &str,
        title: &str,
        prefix: &str,
        sections: &[(&str, usize)],
    ) -> VirtualGroup {
        let mut n = 0;
        let letter_sections = sections
            .iter()
            .map(|(letter, count)| {
                let items = (0..*count)
                    .map(|_| {
                        n += 1;
                        VirtualContactItem {
                            name: format!("{prefix}{n:02}"),
                            remark: None,
                            wechat_id: Some(format!("wxid_{prefix}_{n:02}")),
                            enterprise: None,
                            real_name: None,
                            tags: vec![],
                            friend_permission: None,
                            unreadable: false,
                            misaligned_profile: None,
                        }
                    })
                    .collect();
                (letter.to_string(), items)
            })
            .collect();
        VirtualGroup {
            category: category.to_string(),
            title: title.to_string(),
            letter_sections,
            expanded: false,
            expanded_misread: None,
        }
    }

    fn lookalike_group() -> VirtualGroup {
        let mut group = letter_group("personal", "联系人", "人", &[("A", 80)]);
        let items = &mut group.letter_sections[0].1;
        for (index, name) in [
            (9, "小王"),
            (16, "小王总"),
            (17, "王总"),
            (18, "李小王"),
            (19, "重名"),
            (20, "重 名"),
        ] {
            items[index].name = name.to_string();
        }
        assert_eq!(
            name_key_for_match(&items[19].name),
            name_key_for_match(&items[20].name)
        );
        items[19].wechat_id = Some("wxid_example_alpha".to_string());
        items[20].wechat_id = Some("wxid_distinct_zulu".to_string());
        group
    }

    async fn assert_full_scroll_sync(ui: &mut VirtualContactsUi) {
        let temp = TestTempDir::new();
        let store = HistoryStore::open(temp.path()).unwrap();
        let report = run_sync(
            ui,
            &store,
            "acct",
            SyncMode::Full,
            &temp.path().join("checkpoint.json"),
            &|| false,
            1000,
        )
        .await
        .unwrap();
        assert!(report.complete, "{report:?}");
        let profiles = store.list_profiles("acct", None).unwrap();
        let expected: std::collections::BTreeSet<_> = ui
            .groups
            .iter()
            .flat_map(|group| &group.letter_sections)
            .flat_map(|(_, items)| items)
            .filter_map(|item| item.wechat_id.as_deref())
            .collect();
        let actual: std::collections::BTreeSet<_> = profiles
            .iter()
            .map(|profile| profile["wechat_id"].as_str().unwrap())
            .collect();
        assert_eq!(actual, expected);
    }

    fn measured_rows(
        before: &[(f64, &str)],
        after: &[(f64, &str)],
        expected: Option<f64>,
    ) -> ShiftMeasurement {
        let rows = |pairs: &[(f64, &str)]| {
            pairs
                .iter()
                .map(|(y, name)| (*y, (!name.is_empty()).then(|| name.to_string())))
                .collect::<Vec<_>>()
        };
        let screen = |pairs: &[(f64, &str)]| Screen {
            lines: vec![],
            avatars: pairs.iter().map(|(y, _)| *y).collect(),
        };
        measure_shift(
            &rows(before),
            &screen(before),
            &screen(after),
            &rows(after),
            expected,
        )
    }

    #[tokio::test]
    async fn test_uncalibrated_short_screen_does_not_end_group() {
        let mut ui =
            VirtualContactsUi::new(vec![letter_group("personal", "联系人", "人", &[("A", 30)])]);
        ui.top_avatar_limit = Some(2);
        ui.groups[0].expanded = true;
        let (_, avatars) = ui.render_list();
        assert_eq!(avatars.len(), 2);
        assert!(avatars[1] < 290.0);
        ui.groups[0].expanded = false;

        assert_full_scroll_sync(&mut ui).await;
        let mut downs = ui.scroll_moves.iter().filter(|(dir, _, _)| dir == "down");
        assert_eq!(downs.next().map(|(_, ticks, _)| *ticks), Some(1));
        assert!(downs.count() > 1);
    }

    #[tokio::test]
    async fn test_lookalike_names_never_skip_contacts() {
        assert_eq!(
            measured_rows(&[(350.0, "小王")], &[(260.0, "小王总")], None),
            ShiftMeasurement::Implausible
        );
        assert_eq!(
            measured_rows(&[(350.0, "甲乙丙丁")], &[(260.0, "甲乙丙戊")], None),
            ShiftMeasurement::Implausible
        );
        assert_eq!(
            measured_rows(
                &[(350.0, "重名"), (404.0, "重 名"), (460.0, "唯一")],
                &[(240.0, "重名"), (370.0, "唯一")],
                None
            ),
            ShiftMeasurement::Implausible
        );
        assert_eq!(
            measured_rows(
                &[(350.0, "重名"), (460.0, "唯一")],
                &[(240.0, "重名"), (294.0, "重 名"), (370.0, "唯一")],
                None
            ),
            ShiftMeasurement::Implausible
        );
        assert_eq!(
            measured_rows(
                &[(350.0, "小王"), (404.0, "王总")],
                &[(260.0, "小王"), (308.0, "王总")],
                Some(90.0)
            ),
            ShiftMeasurement::Measured(90.0)
        );
        assert_eq!(
            measured_rows(
                &[(350.0, "小王"), (404.0, "王总")],
                &[(260.0, "小王"), (307.0, "王总")],
                Some(90.0)
            ),
            ShiftMeasurement::Implausible
        );
        assert_eq!(
            measured_rows(
                &[(350.0, "小王"), (404.0, "")],
                &[(260.0, "小王"), (314.0, "")],
                Some(90.0)
            ),
            ShiftMeasurement::Measured(90.0)
        );
        assert_eq!(
            measured_rows(
                &[(350.0, ""), (404.0, "")],
                &[(260.0, ""), (314.0, "")],
                Some(90.0)
            ),
            ShiftMeasurement::Measured(90.0)
        );
        assert_eq!(
            measured_rows(&[(350.0, "小王")], &[(350.0, "小王")], Some(90.0)),
            ShiftMeasurement::Stop
        );
        let mut calibration = ScrollCalibration::default();
        for shift in [20.0, 900.0, 800.0] {
            calibration.record(shift, 1);
            assert!((40.0..=160.0).contains(&calibration.px_per_tick().unwrap()));
        }
        assert_full_scroll_sync(&mut VirtualContactsUi::new(vec![lookalike_group()])).await;
    }

    #[tokio::test]
    async fn test_implausible_shift_not_used_for_calibration() {
        let before = [(350.0, "小王"), (404.0, "王总"), (458.0, "李小王")];
        let after = [(250.0, "小王总"), (368.0, "王总"), (422.0, "李小王")];
        assert_eq!(
            measured_rows(&before, &after, None),
            ShiftMeasurement::Measured(36.0)
        );
        // 36 < 0.6 * 90：锚点一致的同方向小位移，判为部分滚动，不用于校准
        assert_eq!(
            measured_rows(&before, &after, Some(90.0)),
            ShiftMeasurement::Partial(36.0)
        );
        assert_eq!(
            measured_rows(
                &before,
                &[(250.0, "小王总"), (260.0, "王总"), (314.0, "李小王")],
                Some(90.0)
            ),
            ShiftMeasurement::Implausible
        );
        let mut ui = VirtualContactsUi::new(vec![lookalike_group()]);
        assert_full_scroll_sync(&mut ui).await;
        assert!(
            ui.scroll_moves
                .iter()
                .filter(|(dir, _, _)| dir == "down")
                .all(|(_, _, delta)| delta.abs() <= 480.0)
        );
    }

    #[tokio::test]
    async fn test_lost_track_scrolls_back_and_skips_nobody() {
        let mut ui = VirtualContactsUi::new(vec![lookalike_group()]);
        ui.extra_on_down = Some((2, 700.0));
        assert_full_scroll_sync(&mut ui).await;
        let overshoot = ui
            .scroll_moves
            .iter()
            .position(|(dir, _, delta)| dir == "down" && *delta > 700.0)
            .unwrap();
        let (_, ticks, _) = ui.scroll_moves[overshoot];
        assert_eq!(
            (
                &*ui.scroll_moves[overshoot + 1].0,
                ui.scroll_moves[overshoot + 1].1
            ),
            ("up", ticks)
        );
        assert_eq!(
            ui.scroll_moves[overshoot + 1..]
                .iter()
                .find(|(dir, _, _)| dir == "down")
                .unwrap()
                .1,
            1
        );
    }

    #[test]
    fn test_shift_measurement_partial_measured_implausible_semantics() {
        let before_named = [
            (300.0, "甲乙"),
            (354.0, "丙丁"),
            (408.0, "戊己"),
            (462.0, "庚辛"),
            (516.0, "壬癸"),
        ];
        let after_partial = [
            (274.0, "甲乙"),
            (328.0, "丙丁"),
            (382.0, "戊己"),
            (436.0, "庚辛"),
            (490.0, "壬癸"),
        ];
        // 2 < 26 < 0.6 * 270：列表到底附近的部分滚动
        assert_eq!(
            measured_rows(&before_named, &after_partial, Some(270.0)),
            ShiftMeasurement::Partial(26.0)
        );
        // 名字全部读不出（无名字行 / OCR 抖动）：按头像最大重合行数对位，不能误认成 26 + 54k
        let before_unnamed = [
            (300.0, ""),
            (354.0, ""),
            (408.0, ""),
            (462.0, ""),
            (516.0, ""),
        ];
        let after_unnamed = [
            (274.0, ""),
            (328.0, ""),
            (382.0, ""),
            (436.0, ""),
            (490.0, ""),
        ];
        assert_eq!(
            measured_rows(&before_unnamed, &after_unnamed, Some(270.0)),
            ShiftMeasurement::Partial(26.0)
        );
        // 反向、超过 1.4 倍预期都不可信，必须安全恢复
        let after_backwards = [
            (326.0, "甲乙"),
            (380.0, "丙丁"),
            (434.0, "戊己"),
            (488.0, "庚辛"),
            (542.0, "壬癸"),
        ];
        assert_eq!(
            measured_rows(&before_named, &after_backwards, Some(270.0)),
            ShiftMeasurement::Implausible
        );
        let after_far = [
            (-100.0, "甲乙"),
            (-46.0, "丙丁"),
            (8.0, "戊己"),
            (62.0, "庚辛"),
            (116.0, "壬癸"),
        ];
        assert_eq!(
            measured_rows(&before_named, &after_far, Some(270.0)),
            ShiftMeasurement::Implausible
        );
        // 边界：0.6 倍与 1.4 倍算可信整步位移；几乎没动算滚不动
        let after_min = [
            (138.0, "甲乙"),
            (192.0, "丙丁"),
            (246.0, "戊己"),
            (300.0, "庚辛"),
            (354.0, "壬癸"),
        ];
        assert_eq!(
            measured_rows(&before_named, &after_min, Some(270.0)),
            ShiftMeasurement::Measured(162.0)
        );
        let after_max = [
            (-78.0, "甲乙"),
            (-24.0, "丙丁"),
            (30.0, "戊己"),
            (84.0, "庚辛"),
            (138.0, "壬癸"),
        ];
        assert_eq!(
            measured_rows(&before_named, &after_max, Some(270.0)),
            ShiftMeasurement::Measured(378.0)
        );
        let after_still = [
            (298.0, "甲乙"),
            (352.0, "丙丁"),
            (406.0, "戊己"),
            (460.0, "庚辛"),
            (514.0, "壬癸"),
        ];
        assert_eq!(
            measured_rows(&before_named, &after_still, Some(270.0)),
            ShiftMeasurement::Stop
        );
        // 没有预期时（首次单格滚动 / 恢复滚动）保持原语义：正负一致位移都测得出
        assert_eq!(
            measured_rows(&before_named, &after_partial, None),
            ShiftMeasurement::Measured(26.0)
        );
        assert_eq!(
            measured_rows(&before_named, &after_backwards, None),
            ShiftMeasurement::Measured(-26.0)
        );
    }

    /// 最后一页多格滚动因到底只移动 26px（旧逻辑会判 implausible 并向上回滚重来）：
    /// 应按部分滚动继续消费当前屏剩余行，点击 y 严格递增、无向上滚动/lost_track、每人只采一次、complete=true。
    /// 覆盖无名字行与 OCR 文本框抖动。
    #[tokio::test]
    async fn test_last_page_partial_shift_moves_26px_without_jumping_or_rewinding() {
        for all_unreadable in [false, true] {
            let mut group =
                letter_group("personal", "联系人", "人", &[("A", 8), ("B", 0), ("C", 1)]);
            for (index, item) in group
                .letter_sections
                .iter_mut()
                .flat_map(|(_, items)| items.iter_mut())
                .enumerate()
            {
                if all_unreadable || matches!(index, 1 | 4 | 8) {
                    item.unreadable = true;
                }
            }
            let mut ui = VirtualContactsUi::new(vec![group]);
            // 每格 45 点：第一次单格滚 45 点完成校准；之后本屏最后一行 y=526
            // 触发 6 格滚动（预期 270 点），但列表最多只能滚到 71，实际只移动 26 点。
            ui.tick_px = 45.0;
            ui.scroll_limit = Some(71.0);
            ui.ocr_jitter = true;

            let temp = TestTempDir::new();
            let state_dir = temp.path().join("state");
            let store = HistoryStore::open(&state_dir).unwrap();
            let checkpoint = state_dir.join("contacts-sync-checkpoint.json");

            let no_yield = || false;
            let report = run_sync(
                &mut ui,
                &store,
                "acct",
                SyncMode::Full,
                &checkpoint,
                &no_yield,
                1000,
            )
            .await
            .unwrap();

            assert!(
                report.complete,
                "all_unreadable={all_unreadable}: {report:?}"
            );
            assert_eq!(
                report.per_category,
                vec![("personal".to_string(), 9, 9)],
                "all_unreadable={all_unreadable}"
            );
            assert_eq!(report.unreadable_rows, 0);
            let profiles = store.list_profiles("acct", None).unwrap();
            let mut ids: Vec<String> = profiles
                .iter()
                .map(|p| p["wechat_id"].as_str().unwrap().to_string())
                .collect();
            ids.sort();
            let mut expected: Vec<String> = (1..=9).map(|i| format!("wxid_人_{i:02}")).collect();
            expected.sort();
            assert_eq!(ids, expected, "all_unreadable={all_unreadable}");

            let clicks = ui.row_open_clicks.clone();
            assert_eq!(clicks.len(), 9, "每人只采一次: {clicks:?}");
            assert!(
                clicks.windows(2).all(|w| w[0] < w[1]),
                "点击 y 必须严格递增: {clicks:?}"
            );
            assert!(
                {
                    let first_down = ui
                        .scroll_moves
                        .iter()
                        .position(|(dir, _, _)| dir == "down")
                        .unwrap();
                    let last_down = ui
                        .scroll_moves
                        .iter()
                        .rposition(|(dir, _, _)| dir == "down")
                        .unwrap();
                    ui.scroll_moves[first_down..=last_down]
                        .iter()
                        .all(|(dir, _, _)| dir != "up")
                },
                "处理过程中不能向上回滚: {:?}",
                ui.scroll_moves
            );
            // 结束后只允许一次复位回顶（reset_list_to_top 的 up 30），其后不能再向下滚
            let last_down = ui
                .scroll_moves
                .iter()
                .rposition(|(dir, _, _)| dir == "down")
                .unwrap();
            assert!(
                ui.scroll_moves[last_down + 1..]
                    .iter()
                    .all(|(dir, ticks, _)| dir == "up" && *ticks == 30),
                "处理结束只做复位回顶: {:?}",
                ui.scroll_moves
            );
            let downs: Vec<(u32, f64)> = ui
                .scroll_moves
                .iter()
                .filter(|(dir, _, _)| dir == "down")
                .map(|(_, t, d)| (*t, *d))
                .collect();
            // 1 格校准 → 6 格滚到 26 点（Partial，不重置校准）→ 仍按 45/格算出 8 格再滚，到底 Stop
            assert_eq!(
                downs.iter().map(|(ticks, _)| *ticks).collect::<Vec<_>>(),
                vec![1, 6, 8],
                "all_unreadable={all_unreadable}: {downs:?}"
            );
            assert_eq!(downs[1].1, 26.0, "最后一页多格滚动实际只移动 26px");
            assert_eq!(downs[2].1, 0.0, "到底滚不动应判 Stop");
        }
    }

    fn card(first: &str) -> Vec<OcrLine> {
        vec![OcrLine {
            text: first.to_string(),
            x: 505.0,
            y: 70.0,
            w: 100.0,
            h: 20.0,
        }]
    }

    #[test]
    fn test_near_prefix_tolerates_truncation_and_one_misread() {
        // 列表截断 + 认错 1 字（4 字名）
        assert_eq!(near_prefix_distance("甲乙丙戊", "甲乙丙丁庚"), Some(1));
        // 7 字名差 2 字
        assert_eq!(
            near_prefix_distance("甲乙丙丁戊己庚", "甲乙子丁戊丑庚辛"),
            Some(2)
        );
        // 4 字名差 2 字：超出容差
        assert_eq!(near_prefix_distance("甲乙子丑", "甲乙丙丁"), None);
        // 不到 3 字不放宽
        assert_eq!(near_prefix_distance("甲乙", "甲丙"), None);
    }

    #[test]
    fn test_near_match_requires_changed_card_and_no_closer_neighbor() {
        let prof = card("甲乙丙丁庚");
        // 资料卡换了人、邻行都不像：接受
        assert!(row_near_matches_profile(
            "甲乙丙戊",
            &["子丑寅卯", "辰巳午未"],
            &prof,
            "甲乙丙丁庚",
            None,
            true
        ));
        // 资料卡没变：不放宽
        assert!(!row_near_matches_profile(
            "甲乙丙戊",
            &["子丑寅卯"],
            &prof,
            "甲乙丙丁庚",
            None,
            false
        ));
        // 点错行：邻行和资料卡完全对得上，本行只是近似 → 拒绝
        assert!(!row_near_matches_profile(
            "甲乙丙戊",
            &["甲乙丙丁庚"],
            &prof,
            "甲乙丙丁庚",
            None,
            true
        ));
        // 邻行一样像（同样差 1）→ 分不清是哪一行，拒绝
        assert!(!row_near_matches_profile(
            "甲乙丙戊",
            &["甲乙丙己"],
            &prof,
            "甲乙丙丁庚",
            None,
            true
        ));
    }

    #[tokio::test]
    async fn test_unmeasurable_single_ticks_do_not_spin_and_report_stuck_group() {
        // 真机 2026-11-20：企业微信联系人分组末尾，滚 1 格后每次都量不出位移，
        // 旧逻辑“退回 → 再滚 1 格”原地打转 6 分钟，耗尽 200 屏后悄悄结束本组。
        let mut ui =
            VirtualContactsUi::new(vec![letter_group("personal", "联系人", "人", &[("A", 60)])]);
        ui.scramble_names_from = Some(1200.0);
        let temp = TestTempDir::new();
        let store = HistoryStore::open(temp.path()).unwrap();
        let report = run_sync(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &temp.path().join("checkpoint.json"),
            &|| false,
            1000,
        )
        .await
        .unwrap();
        assert!(!report.complete, "{report:?}");
        let downs = ui
            .scroll_moves
            .iter()
            .filter(|(dir, _, _)| dir == "down")
            .count();
        assert!(downs < 60, "不能原地打转：down={downs}");
        let rewinds_after_single = ui
            .scroll_moves
            .windows(2)
            .filter(|w| w[0].0 == "down" && w[0].1 == 1 && w[1].0 == "up" && w[1].1 == 1)
            .count();
        assert!(
            rewinds_after_single <= 1,
            "1 格量不出时不该退回重来：{rewinds_after_single}"
        );
        let result: Value = serde_json::from_str(
            &std::fs::read_to_string(
                std::fs::read_dir(temp.path())
                    .unwrap()
                    .filter_map(Result::ok)
                    .map(|e| e.path())
                    .find(|p| {
                        p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.contains("result"))
                    })
                    .expect("sync result file"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            result["scroll_stuck_groups"],
            json!(["personal"]),
            "{result}"
        );
        let reasons = incomplete_reasons(&result);
        assert!(
            reasons.iter().any(|r| r.contains("「联系人」分组没滚到底")),
            "{reasons:?}"
        );
    }

    #[tokio::test]
    async fn test_single_tick_measurements_recalibrate() {
        let mut calibration = ScrollCalibration::default();
        calibration.record(20.0, 1);
        assert_eq!(calibration.px_per_tick(), Some(40.0));
        assert_eq!(calibration.reliable_px(), None);
        calibration.record(90.0, 1);
        assert_eq!(calibration.reliable_px(), None);
        calibration.record(90.0, 1);
        assert_eq!(calibration.reliable_px(), Some(90.0));
        assert_eq!(scroll_step(625.0, calibration.reliable_px().unwrap()), 4);
        let mut ui = VirtualContactsUi::new(vec![lookalike_group()]);
        ui.extra_on_down = Some((0, -70.0));
        assert_full_scroll_sync(&mut ui).await;
        let mut down = ui.scroll_moves.iter().filter(|(dir, _, _)| dir == "down");
        assert!(down.by_ref().take(3).all(|(_, ticks, _)| *ticks == 1));
        assert!(down.any(|(_, ticks, _)| *ticks > 1));
    }

    #[tokio::test]
    async fn test_scroll_step_never_exceeds_screen() {
        for (last, px, ticks) in [
            (129.0, 90.0, 0),
            (300.0, 90.0, 0),
            (340.0, 90.0, 1),
            (630.0, 90.0, 4),
            (650.0, 40.0, 10),
            (650.0, 160.0, 2),
        ] {
            assert_eq!(scroll_step(last, px), ticks);
        }
        for px in [40.0, 90.0, 140.0, 230.0] {
            let mut ui = VirtualContactsUi::new(vec![lookalike_group()]);
            ui.tick_px = px;
            assert_full_scroll_sync(&mut ui).await;
            for (dir, ticks, delta) in ui.scroll_moves.iter().skip_while(|(dir, _, _)| dir == "up")
            {
                if dir == "down" || *ticks <= 12 {
                    assert!(
                        f64::from(*ticks) * px <= 480.0 && delta.abs() <= 480.0,
                        "{dir}: {ticks} at {px} = {delta}"
                    );
                }
            }
        }
    }

    /// 真机识别出的分组标题带箭头（"> 公众号、服务号"、展开后 "∨ 联系人"），不能被当成联系人去"打开资料卡"
    /// ——真机上那一下会把分组收起。按位置区分：联系人名字 x≈133，分组标题与字母索引 x≈77–95。
    #[tokio::test]
    async fn test_headers_with_arrow_prefix_are_never_opened_as_contacts() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
        let official = letter_group("official", "公众号、服务号", "号", &[("G", 3)]);
        let personal = letter_group("personal", "联系人", "人", &[("A", 3), ("B", 4)]);
        let mut ui = VirtualContactsUi::new(vec![official, personal]);
        ui.header_arrows = true;

        let no_yield = || false;
        let report = run_sync(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();

        assert_eq!(ui.header_open_clicks, 0, "不得用打开资料卡点分组标题");
        assert!(report.complete, "{report:?}");
        assert_eq!(report.per_category, vec![("personal".to_string(), 7, 7)]);
    }

    /// 真机首次同步：进入通讯录后下一步失败，原实现直接返回、没有切回聊天页，微信停在通讯录页，机器人停摆。
    /// 只要进过通讯录，无论成败都必须调用 contacts_leave。
    #[tokio::test]
    async fn test_failure_after_enter_always_leaves_contacts() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
        let personal = letter_group("personal", "联系人", "人", &[("A", 2)]);
        let mut ui = VirtualContactsUi::new(vec![personal]);
        ui.fail_op = Some("contacts_headers".to_string());

        let no_yield = || false;
        let res = run_sync(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await;
        assert!(res.is_err(), "读分组失败应当返回错误");
        let ops: Vec<String> = ui
            .calls
            .lock()
            .unwrap()
            .iter()
            .map(|(op, _)| op.clone())
            .collect();
        let enter = ops
            .iter()
            .position(|o| o == "contacts_enter")
            .expect("entered");
        assert!(
            ops[enter..].iter().any(|o| o == "contacts_leave"),
            "进过通讯录就必须离开: {ops:?}"
        );
        assert!(
            !state_dir.join("admin-pause.json").exists(),
            "同步写的暂停标记必须清除"
        );
    }

    /// 用户要求（2026-11-08）：初始化通讯录不打开「通讯录管理」（那里没有每个人的详细资料），
    /// 直接展开分组逐个点开联系人采集。实机上读管理表格耗尽了 15 秒预算、窗口没关上导致机器人停摆。
    #[tokio::test]
    async fn test_sync_never_opens_manager_window() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
        let official = letter_group("official", "公众号、服务号", "号", &[("G", 2)]);
        let personal = letter_group("personal", "联系人", "人", &[("A", 3), ("B", 2)]);
        let mut ui = VirtualContactsUi::new(vec![official, personal]);
        let no_yield = || false;
        for mode in [SyncMode::Full, SyncMode::Incremental] {
            let report = run_sync(&mut ui, &store, "acct", mode, &checkpoint, &no_yield, 1000)
                .await
                .unwrap();
            assert!(report.complete, "{mode:?}: {report:?}");
        }
        let ops: Vec<String> = ui
            .calls
            .lock()
            .unwrap()
            .iter()
            .map(|(op, _)| op.clone())
            .collect();
        assert!(
            !ops.iter().any(|o| o.starts_with("contacts_manager_")),
            "不得打开通讯录管理: {ops:?}"
        );
    }

    /// 实机：断点续做时每一轮都立刻失败，断点还在，下一轮又续做——每秒一次的死循环（347 次），机器人停摆。
    /// 同步出错后必须清掉断点并在结果里写明错误，不自动续做。
    #[tokio::test]
    async fn test_failed_sync_clears_checkpoint_to_avoid_retry_loop() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
        let personal = letter_group("personal", "联系人", "人", &[("A", 4), ("B", 4)]);
        let mut ui = VirtualContactsUi::new(vec![personal]);

        fs::write(&checkpoint, "{}").unwrap(); // 旧版本留下的断点
        ui.fail_op = Some("contacts_scroll_list".to_string());
        let no_yield = || false;
        assert!(
            run_sync(
                &mut ui,
                &store,
                "acct",
                SyncMode::Full,
                &checkpoint,
                &no_yield,
                2000
            )
            .await
            .is_err()
        );
        assert!(
            !checkpoint.exists(),
            "出错后必须清掉断点，否则协调器会每轮续做、陷入循环"
        );
        let result: serde_json::Value = serde_json::from_str(
            &fs::read_to_string(state_dir.join("contacts-sync-result.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(result["complete"], false);
        assert!(
            result["error"]
                .as_str()
                .unwrap_or("")
                .contains("layout_mismatch"),
            "{result}"
        );
    }

    /// 中途停下不做断点续做：下次从头按固定流程再走一遍，按微信号更新，不重复记录
    #[tokio::test]
    async fn test_stopped_run_restarts_from_top_without_duplicates() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
        let personal = letter_group("personal", "联系人", "人", &[("A", 5), ("B", 5)]);
        let mut ui = VirtualContactsUi::new(vec![personal]);
        let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let n2 = n.clone();
        let stop_soon = move || n2.fetch_add(1, Ordering::SeqCst) >= 4;
        let first = run_sync(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &checkpoint,
            &stop_soon,
            1000,
        )
        .await
        .unwrap();
        assert!(first.yielded && !first.complete, "{first:?}");
        assert!(!checkpoint.exists());
        let no_yield = || false;
        let second = run_sync(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            2000,
        )
        .await
        .unwrap();
        assert!(second.complete, "{second:?}");
        assert_eq!(store.list_profiles("acct", None).unwrap().len(), 10);
    }

    /// 实测（2026-11-08 截图）：每个字母单独占一行（36 点高），联系人行 54 点高，字母常识别不出。
    /// 按头像逐个点开、点完一屏滚一屏：每个人只点一次、全部记对。
    #[tokio::test]
    async fn test_unread_letter_rows_and_scrolling_open_each_contact_once() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
        let work = letter_group(
            "work",
            "企业微信联系人",
            "企",
            &[("A", 3), ("C", 1), ("D", 2), ("L", 4), ("Z", 4)],
        );
        let personal = letter_group(
            "personal",
            "联系人",
            "人",
            &[("K", 1), ("L", 1), ("M", 2), ("N", 1), ("W", 6), ("X", 11)],
        );
        let mut ui = VirtualContactsUi::new(vec![work, personal]);
        ui.letters_unread = true;
        ui.counts_always = true;
        ui.header_arrows = true;
        let no_yield = || false;
        let report = run_sync(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();
        assert!(report.complete, "{report:?}");
        assert_eq!(
            report.per_category,
            vec![
                ("work".to_string(), 14, 14),
                ("personal".to_string(), 22, 22)
            ]
        );
        let profiles = store.list_profiles("acct", None).unwrap();
        assert_eq!(profiles.len(), 36);
        for p in &profiles {
            let nick = p["nickname"].as_str().unwrap();
            let want = if p["category"] == "work" {
                "企"
            } else {
                "人"
            };
            assert!(nick.starts_with(want), "分类记错: {p:?}");
        }
        let opens: Vec<f64> = ui
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(op, _)| op == "contacts_open_row")
            .map(|(_, p)| p["y"].as_f64().unwrap())
            .collect();
        eprintln!("OPENS ({}): {:?}", opens.len(), opens);
        assert_eq!(opens.len(), 36, "每个人只点一次");
    }

    /// 实机 2026-11-08：每格滚得比估计的多，5 格就超过一屏，第二屏开始跳人。
    /// 每格距离事先未知（这里 140 点/格），也必须每人只点一次、一个不漏。
    /// 用户 2026-11-08：微信团队（weixin）、文件传输助手（filehelper）在微信里就归「联系人」分组，
    /// 和普通联系人一样能收发消息和文件，不能单独归为官方号；分组人数照微信显示的核对。全量、增量都一样。
    #[tokio::test]
    async fn test_wechat_built_in_accounts_stay_in_contacts_group() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
        let mut personal = letter_group("personal", "联系人", "人", &[("A", 2), ("W", 1)]);
        let sys = |name: &str, id: &str| VirtualContactItem {
            name: name.to_string(),
            remark: None,
            wechat_id: Some(id.to_string()),
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
            unreadable: false,
            misaligned_profile: None,
        };
        personal
            .letter_sections
            .push(("W".to_string(), vec![sys("微信团队", "weixin")]));
        personal.letter_sections.insert(
            1,
            ("F".to_string(), vec![sys("文件传输助手", "filehelper")]),
        );
        let mut ui = VirtualContactsUi::new(vec![personal]);
        let no_yield = || false;
        for (mode, now) in [(SyncMode::Full, 1000), (SyncMode::Incremental, 2000)] {
            let report = run_sync(&mut ui, &store, "acct", mode, &checkpoint, &no_yield, now)
                .await
                .unwrap();
            assert!(report.complete, "{mode:?}: {report:?}");
            assert_eq!(
                report.per_category,
                vec![("personal".to_string(), 5, 5)],
                "{mode:?}"
            );
        }
        let profiles = store.list_profiles("acct", None).unwrap();
        assert_eq!(profiles.len(), 5);
        for id in ["weixin", "filehelper"] {
            let p = profiles.iter().find(|p| p["wechat_id"] == id).expect(id);
            assert_eq!(p["category"], "personal", "{p:?}");
            assert!(p["removed_at"].is_null(), "{p:?}");
        }
    }

    #[tokio::test]
    async fn test_unknown_scroll_distance_never_skips_contacts() {
        for tick_px in [40.0, 90.0, 140.0, 230.0] {
            let temp = TestTempDir::new();
            let state_dir = temp.path().join("state");
            let store = HistoryStore::open(&state_dir).unwrap();
            let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
            let personal = letter_group(
                "personal",
                "联系人",
                "人",
                &[("A", 2), ("K", 1), ("L", 1), ("M", 2), ("W", 6), ("X", 10)],
            );
            let mut ui = VirtualContactsUi::new(vec![personal]);
            ui.letters_unread = true;
            ui.tick_px = tick_px;
            let no_yield = || false;
            let report = run_sync(
                &mut ui,
                &store,
                "acct",
                SyncMode::Full,
                &checkpoint,
                &no_yield,
                1000,
            )
            .await
            .unwrap();
            assert!(report.complete, "tick_px={tick_px}: {report:?}");
            let opens = ui
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(op, _)| op == "contacts_open_row")
                .count();
            assert_eq!(opens, 22, "tick_px={tick_px}: 每人只点一次");
        }
    }

    /// 实机：联系人分组每一行都"资料卡名字与列表名字不一致"、一个也没写入。列表名字会被截断（…），
    /// 资料卡名字后可能多出性别图标等字符。比对时只看汉字/字母/数字，一方包含另一方（≥2 字）即视为同一人。
    /// 实机 2026-11-08（字形结构日志）：企业微信列表显示"名字…@企业"（名字过长被截断），
    /// 资料卡第一行是完整名字，下一行单独是"@企业"。按 @ 拆开分别核对。
    #[test]
    fn test_work_row_matches_card_by_name_prefix_and_company_line() {
        let card = |nick: &str, company: &str| {
            vec![
                line(nick, 520.0, 60.0),
                line(company, 520.0, 90.0),
                line("备注", 430.0, 200.0),
            ]
        };
        // 名字截断
        assert!(row_matches_profile(
            "王小明…@腾讯科技",
            &card("王小明明白", "@腾讯科技"),
            "王小明明白",
            None
        ));
        // 企业名也被截断
        assert!(row_matches_profile(
            "王小明..@腾讯科",
            &card("王小明明白", "@腾讯科技有限公司"),
            "王小明明白",
            None
        ));
        // 名字有 1 个字识别不同，企业对得上
        assert!(row_matches_profile(
            "李西@某某公司",
            &card("李四", "@某某公司"),
            "李四",
            None
        ));
        assert!(row_matches_profile(
            "季小 @某某公司",
            &card("李小", "@某某公司"),
            "李小",
            None
        ));
        // 企业对不上：不是同一人
        assert!(!row_matches_profile(
            "李西@某某公司",
            &card("李四", "@另一家公司"),
            "李四",
            None
        ));
        // 名字差太多：不是同一人
        assert!(!row_matches_profile(
            "张大山@某某公司",
            &card("李四光", "@某某公司"),
            "李四光",
            None
        ));
    }

    /// 实机：名字里的英文字母在列表上被识别成 "@"，列表名字的字按顺序都在资料卡名字里（≥4 字）也算同一人
    #[test]
    fn test_row_chars_in_order_within_profile_name_match() {
        let card = vec![line("春a夏秋冬东南西北xyz", 520.0, 60.0)];
        assert!(row_matches_profile(
            "春@夏秋冬东南…",
            &card,
            "春a夏秋冬东南西北xyz",
            None
        ));
        // 少于 4 个字不按此规则
        assert!(!row_matches_profile(
            "春冬",
            &card,
            "春a夏秋冬东南西北xyz",
            None
        ));
        // 顺序不对不算
        assert!(!row_matches_profile(
            "冬秋夏春",
            &card,
            "春a夏秋冬东南西北xyz",
            None
        ));
    }

    #[test]
    fn test_card_line_shape_keeps_ui_words_only() {
        assert_eq!(card_line_shape("企业某某科技◎"), "[企业]cccc◎");
        assert_eq!(card_line_shape("来源 企业微信"), "[来源]_[企业微信]");
        assert_eq!(card_line_shape("@某某 Ab"), "@cc_aa");
    }

    #[test]
    fn test_shape_log_hides_text() {
        assert_eq!(shape_against("张三@腾讯", "张三"), "==@cc");
        assert_eq!(shape_against("Ab 1…", "ab"), "==_a…");
    }

    #[test]
    fn test_row_and_profile_names_match_after_normalization() {
        assert!(names_match("测试甲", "测试甲 ♂"));
        assert!(names_match("很长的客户名字…", "很长的客户名字后面还有"));
        assert!(names_match("Coffee 咖啡", "coffee咖啡"));
        assert!(names_match("😀小王", "小王"));
        assert!(!names_match("张三", "李四"));
        assert!(!names_match("王", "王五")); // 不足 2 字不做包含匹配
        assert!(!names_match("", "王五"));
        // 实机：同长度名字个别字识别有出入（4 字及以上允许差 1 个字）
        assert!(names_match("测试客户甲乙", "测试客户甲已"));
        assert!(names_match("咖啡小站", "咖啡小沾"));
        assert!(!names_match("张三", "李三")); // 短名字不放宽
        assert!(!names_match("咖啡小站", "茶饮大站")); // 差 2 个字不算
    }

    /// 用户要求（2026-11-08）：一屏里逐个点开采集，点完往下滚一整屏，不重复点。
    /// 原实现每次只滚一格（90 点）、按文字判断是否处理过，识别稍有出入就重复点同一行。
    #[tokio::test]
    async fn test_each_row_opened_once_and_list_scrolls_by_screen() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
        let personal = letter_group(
            "personal",
            "联系人",
            "人",
            &[("A", 4), ("B", 5), ("C", 4), ("D", 5), ("E", 4)],
        );
        let mut ui = VirtualContactsUi::new(vec![personal]);
        let no_yield = || false;
        let report = run_sync(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();
        assert!(report.complete, "{report:?}");
        assert_eq!(
            ui.row_open_clicks.len(),
            22,
            "每人只点开一次，实际 {} 次",
            ui.row_open_clicks.len()
        );
        let downs: Vec<u64> = ui
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(op, p)| op == "contacts_scroll_list" && p["direction"] == "down")
            .map(|(_, p)| p["ticks"].as_u64().unwrap_or(1))
            .collect();
        // 第一次滚 1 格量出每格距离，之后每次把本屏最后一人滚到列表上部（一屏一滚）
        assert_eq!(downs.first(), Some(&1), "{downs:?}");
        assert!(
            downs.iter().skip(1).all(|t| *t >= 3),
            "之后应按整屏滚动: {downs:?}"
        );
        assert!(
            downs.len() <= 6,
            "22 人约 3 屏，滚动次数不应过多: {downs:?}"
        );
    }

    /// 实机：开始时"企业微信联系人"处于展开状态（之前操作遗留），把"联系人"标题挤出第一屏，
    /// 只读到 2 个分组；处理完公众号后也找不到下一个分组标题。每个分组开始前必须先收起所有展开的分组。
    #[tokio::test]
    async fn test_groups_left_expanded_are_collapsed_before_each_group() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
        let official = letter_group("official", "公众号、服务号", "号", &[("G", 6), ("H", 6)]);
        let mut work = letter_group("work", "企业微信联系人", "企", &[("Q", 5), ("R", 5)]);
        work.expanded = true; // 遗留的展开状态
        let personal = letter_group("personal", "联系人", "人", &[("A", 4), ("B", 4)]);
        let mut ui = VirtualContactsUi::new(vec![official, work, personal]);
        ui.header_arrows = true;
        let no_yield = || false;
        let report = run_sync(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();
        assert_eq!(
            report.per_category,
            vec![("work".to_string(), 10, 10), ("personal".to_string(), 8, 8)],
            "{report:?}"
        );
        assert!(report.complete, "{report:?}");
        assert_eq!(ui.header_open_clicks, 0);
    }

    /// 实机：分组展开后人数照样显示，标题与第一个联系人之间隔着（可能没识别出的）字母行约 80 点。
    /// 用人数判断展开会把收起的当成展开（不去点开、0 个联系人），把展开的当成收起（不收起、挤掉别的标题）。
    #[tokio::test]
    async fn test_expansion_judged_by_content_not_counts() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
        let official = letter_group("official", "公众号、服务号", "号", &[("G", 6), ("H", 6)]);
        let work = letter_group("work", "企业微信联系人", "企", &[("Q", 5)]);
        let mut personal = letter_group("personal", "联系人", "人", &[("A", 4), ("B", 4)]);
        personal.expanded = true; // 遗留展开，且人数照样显示
        let mut ui = VirtualContactsUi::new(vec![official, work, personal]);
        ui.header_arrows = true;
        ui.counts_always = true;
        let no_yield = || false;
        let report = run_sync(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();
        assert_eq!(
            report.per_category,
            vec![("work".to_string(), 5, 5), ("personal".to_string(), 8, 8)],
            "{report:?}"
        );
        assert!(report.complete, "{report:?}");
    }

    /// 用户要求：初始化时先停对话监控、整个过程独占微信。同步第一步拿租约（在进入通讯录之前），
    /// 最后一步释放（在离开通讯录之后），出错也必须释放。
    #[tokio::test]
    async fn test_sync_holds_exclusive_lease_for_whole_run() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
        let personal = letter_group("personal", "联系人", "人", &[("A", 3)]);
        let no_yield = || false;
        for fail in [None, Some("contacts_headers".to_string())] {
            let mut ui = VirtualContactsUi::new(vec![personal.clone()]);
            ui.fail_op = fail.clone();
            let _ = run_sync(
                &mut ui,
                &store,
                "acct",
                SyncMode::Full,
                &checkpoint,
                &no_yield,
                1000,
            )
            .await;
            let ops: Vec<String> = ui
                .calls
                .lock()
                .unwrap()
                .iter()
                .map(|(op, _)| op.clone())
                .collect();
            assert_eq!(
                ops.first().map(String::as_str),
                Some("contacts_lease_begin"),
                "{fail:?}: {ops:?}"
            );
            assert_eq!(
                ops.last().map(String::as_str),
                Some("contacts_lease_end"),
                "{fail:?}: {ops:?}"
            );
            let leave = ops
                .iter()
                .rposition(|o| o == "contacts_leave")
                .expect("leave");
            assert!(leave < ops.len() - 1, "先离开通讯录再释放租约");
        }
    }

    fn fixture_profile(
        category: &str,
        name: &str,
        wid: Option<&str>,
        enterprise: Option<&str>,
    ) -> ProfileInput {
        ProfileInput {
            category: category.into(),
            wechat_id: wid.map(str::to_string),
            nickname: name.into(),
            remark: None,
            region: None,
            source: None,
            added_on: None,
            common_groups: None,
            enterprise: enterprise.map(str::to_string),
            real_name: None,
            tags: vec![],
            friend_permission: None,
        }
    }

    #[test]
    fn test_incremental_matching_requires_category_unique_exact_active_strong_identity() {
        let profiles = vec![
            json!({"contact_id":"personal", "category":"personal", "nickname":"同名客户", "identity":"strong"}),
            json!({"contact_id":"work", "category":"work", "nickname":"同名客户", "identity":"weak"}),
        ];
        assert_eq!(
            incremental_contact(&profiles, "personal", "同名客户"),
            Some("personal")
        );
        let mut renamed = profiles.clone();
        renamed[0]["remark"] = json!("客户备注");
        assert_eq!(incremental_contact(&renamed, "personal", "同名客户"), None);
        assert_eq!(
            incremental_contact(&renamed, "personal", "客户备注"),
            Some("personal")
        );
        assert_eq!(
            incremental_contact(&renamed, "personal", "客户备注🌿"),
            None
        );
        assert_eq!(incremental_contact(&profiles, "work", "同名客户"), None);
        assert_eq!(incremental_contact(&profiles, "personal", "同名"), None);
        let mut duplicates = profiles.clone();
        duplicates.push(profiles[0].clone());
        assert_eq!(
            incremental_contact(&duplicates, "personal", "同名客户"),
            None
        );
        let removed = vec![
            json!({"contact_id":"removed", "category":"personal", "nickname":"同名客户", "identity":"strong", "removed_at":1}),
        ];
        assert_eq!(incremental_contact(&removed, "personal", "同名客户"), None);
    }

    #[test]
    fn test_sync_state_and_daily_attempt_are_account_scoped() {
        let temp = TestTempDir::new();
        write_sync_result(
            temp.path(),
            "account-a",
            &json!({"complete":true,"finished_at_ms":1000000}),
        )
        .unwrap();
        record_daily_sync_attempt(temp.path(), "account-a", 1000.0).unwrap();
        assert!(!should_attempt_daily_sync(
            temp.path(),
            "account-a",
            true,
            1001.0
        ));
        assert!(should_attempt_daily_sync(
            temp.path(),
            "account-b",
            true,
            1001.0
        ));
        write_sync_result(
            temp.path(),
            "account-b",
            &json!({"complete":false,"finished_at_ms":1001000}),
        )
        .unwrap();
        write_sync_result(
            temp.path(),
            "account-a",
            &json!({"complete":false,"finished_at_ms":1002000}),
        )
        .unwrap();
        let success: Value = serde_json::from_slice(
            &fs::read(account_state_path(temp.path(), "account-a", "success")).unwrap(),
        )
        .unwrap();
        assert_eq!(success["finished_at_ms"], 1000000);
        assert_eq!(success["account_id"], "account-a");
        assert!(!account_state_path(temp.path(), "account-b", "success").exists());
        assert_eq!(
            account_state_path(temp.path(), "../account-a", "result").parent(),
            Some(temp.path())
        );
    }

    #[tokio::test]
    async fn test_incomplete_sync_preserves_missing_contact_and_other_account() {
        let temp = TestTempDir::new();
        let store = HistoryStore::open(temp.path()).unwrap();
        let p = fixture_profile("personal", "未读客户", Some("wxid_unread"), None);
        store.upsert_profile("account-a", &p, 1).unwrap();
        store.upsert_profile("account-b", &p, 1).unwrap();
        let item = VirtualContactItem {
            name: p.nickname,
            remark: None,
            wechat_id: p.wechat_id,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
            unreadable: false,
            misaligned_profile: Some(vec![]),
        };
        let mut ui = VirtualContactsUi::new(vec![VirtualGroup {
            category: "personal".into(),
            title: "联系人".into(),
            letter_sections: vec![("A".into(), vec![item])],
            expanded: false,
            expanded_misread: None,
        }]);
        let report = run_sync(
            &mut ui,
            &store,
            "account-a",
            SyncMode::Full,
            &temp.path().join("contacts-sync-checkpoint.json"),
            &|| false,
            2000,
        )
        .await
        .unwrap();
        assert!(!report.complete);
        for account in ["account-a", "account-b"] {
            assert!(store.list_profiles(account, None).unwrap()[0]["removed_at"].is_null());
        }
    }

    #[tokio::test]
    async fn test_incremental_reappearance_reopens_card_and_restores_contact() {
        let temp = TestTempDir::new();
        let store = HistoryStore::open(temp.path()).unwrap();
        let p = fixture_profile("personal", "返回客户", Some("wxid_returned"), None);
        store.upsert_profile("account-a", &p, 1).unwrap();
        store.mark_missing("account-a", "personal", &[], 2).unwrap();
        let item = VirtualContactItem {
            name: p.nickname,
            remark: None,
            wechat_id: p.wechat_id,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
            unreadable: false,
            misaligned_profile: None,
        };
        let mut ui = VirtualContactsUi::new(vec![VirtualGroup {
            category: "personal".into(),
            title: "联系人".into(),
            letter_sections: vec![("A".into(), vec![item])],
            expanded: false,
            expanded_misread: None,
        }]);
        let report = run_sync(
            &mut ui,
            &store,
            "account-a",
            SyncMode::Incremental,
            &temp.path().join("contacts-sync-checkpoint.json"),
            &|| false,
            2000,
        )
        .await
        .unwrap();
        assert!(report.complete, "{report:?}");
        let profiles = store.list_profiles("account-a", None).unwrap();
        assert_eq!(profiles.len(), 1);
        assert!(profiles[0]["removed_at"].is_null());
        assert!(
            ui.calls
                .lock()
                .unwrap()
                .iter()
                .any(|(op, _)| op == "contacts_open_row")
        );
    }

    #[tokio::test]
    async fn test_account_change_during_card_read_cannot_write_or_mark_missing() {
        let temp = TestTempDir::new();
        let store = HistoryStore::open(temp.path()).unwrap();
        let p = fixture_profile("personal", "切换测试", Some("wxid_change"), None);
        store.upsert_profile("account-a", &p, 1).unwrap();
        let item = VirtualContactItem {
            name: p.nickname,
            remark: None,
            wechat_id: p.wechat_id,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
            unreadable: false,
            misaligned_profile: None,
        };
        let mut ui = VirtualContactsUi::new(vec![VirtualGroup {
            category: "personal".into(),
            title: "联系人".into(),
            letter_sections: vec![("A".into(), vec![item])],
            expanded: false,
            expanded_misread: None,
        }]);
        let calls = ui.calls.clone();
        let account_changed = move || {
            calls
                .lock()
                .unwrap()
                .iter()
                .any(|(op, _)| op == "contacts_open_row")
        };
        let report = run_sync(
            &mut ui,
            &store,
            "account-a",
            SyncMode::Full,
            &temp.path().join("contacts-sync-checkpoint.json"),
            &account_changed,
            2000,
        )
        .await
        .unwrap();
        assert!(!report.complete);
        assert!(report.yielded);
        let profiles = store.list_profiles("account-a", None).unwrap();
        assert_eq!(profiles[0]["last_synced_at"], 1);
        assert!(profiles[0]["removed_at"].is_null());
        assert!(store.list_profiles("account-b", None).unwrap().is_empty());
    }

    #[tokio::test]
    async fn test_incremental_same_name_work_contacts_keep_both_enterprises() {
        let temp = TestTempDir::new();
        let store = HistoryStore::open(temp.path()).unwrap();
        let mut items = Vec::new();
        for ent in ["测试企业甲", "测试企业乙"] {
            let p = fixture_profile("work", "同名员工", None, Some(ent));
            store.upsert_profile("account-a", &p, 1).unwrap();
            items.push(VirtualContactItem {
                name: p.nickname,
                remark: None,
                wechat_id: None,
                enterprise: p.enterprise,
                real_name: None,
                tags: vec![],
                friend_permission: None,
                unreadable: false,
                misaligned_profile: None,
            });
        }
        let mut ui = VirtualContactsUi::new(vec![VirtualGroup {
            category: "work".into(),
            title: "企业微信联系人".into(),
            letter_sections: vec![("A".into(), items)],
            expanded: false,
            expanded_misread: None,
        }]);
        let report = run_sync(
            &mut ui,
            &store,
            "account-a",
            SyncMode::Incremental,
            &temp.path().join("contacts-sync-checkpoint.json"),
            &|| false,
            2000,
        )
        .await
        .unwrap();
        assert!(report.complete, "{report:?}");
        assert_eq!(report.per_category, vec![("work".into(), 2, 2)]);
        let profiles = store.list_profiles("account-a", None).unwrap();
        assert_eq!(profiles.len(), 2);
        assert!(
            profiles
                .iter()
                .all(|p| p["removed_at"].is_null() && p["last_synced_at"] == 2000)
        );
    }

    #[tokio::test]
    async fn test_incremental_does_not_reuse_another_accounts_same_name() {
        let temp = TestTempDir::new();
        let store = HistoryStore::open(temp.path()).unwrap();
        let p = fixture_profile("personal", "跨号客户", Some("wxid_shared"), None);
        store.upsert_profile("account-a", &p, 1).unwrap();
        let item = VirtualContactItem {
            name: p.nickname,
            remark: None,
            wechat_id: p.wechat_id,
            enterprise: None,
            real_name: None,
            tags: vec![],
            friend_permission: None,
            unreadable: false,
            misaligned_profile: None,
        };
        let mut ui = VirtualContactsUi::new(vec![VirtualGroup {
            category: "personal".into(),
            title: "联系人".into(),
            letter_sections: vec![("A".into(), vec![item])],
            expanded: false,
            expanded_misread: None,
        }]);
        let report = run_sync(
            &mut ui,
            &store,
            "account-b",
            SyncMode::Incremental,
            &temp.path().join("contacts-sync-checkpoint.json"),
            &|| false,
            2000,
        )
        .await
        .unwrap();
        assert!(report.complete, "{report:?}");
        let a = store.list_profiles("account-a", None).unwrap();
        let b = store.list_profiles("account-b", None).unwrap();
        assert_eq!(a[0]["last_synced_at"], 1);
        assert_eq!(b.len(), 1);
        assert_eq!(b[0]["last_synced_at"], 2000);
        assert_ne!(a[0]["contact_id"], b[0]["contact_id"]);
    }

    // ==== 瞬时中断（user_input_detected）的有界退避重试 ====

    /// 预算算术：0.5/1/2/4 秒四档，用尽后不再重试；总等待不超过预算初值
    #[test]
    fn test_retry_budget_backoff_and_cap() {
        let mut budget = RetryBudget::default();
        assert_eq!(budget.take_delay(0), Some(500));
        assert_eq!(budget.take_delay(1), Some(1000));
        assert_eq!(budget.take_delay(2), Some(2000));
        assert_eq!(budget.take_delay(3), Some(4000));
        // 次数用尽（同一操作最多 4 次重试）
        assert_eq!(budget.take_delay(4), None);
        assert_eq!(budget.retries, 4);

        // 预算小于一档退避时时被截断，之后不再重试
        let mut small = RetryBudget {
            backoff_ms: vec![500, 1000, 2000, 4000],
            remaining_ms: 1200,
            retries: 0,
        };
        assert_eq!(small.take_delay(0), Some(500));
        assert_eq!(small.take_delay(1), Some(700));
        assert_eq!(small.take_delay(2), None);
        assert_eq!(small.remaining_ms, 0);
    }

    /// 机器人并发操作微信时（user_input_detected）同步不能一次就失败：
    /// 进入通讯录、读屏、滚动被打断后会退避重试并最终完成
    #[tokio::test]
    async fn test_sync_retries_transient_interrupts_and_completes() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
        let personal = letter_group("personal", "联系人", "人", &[("A", 3), ("B", 2)]);
        let mut ui = VirtualContactsUi::new(vec![personal]);

        // 进入通讯录被打断 2 次、读屏被打断 1 次、滚动被打断 1 次，之后恢复正常
        ui.interrupt_op = Some("contacts_enter".to_string());
        ui.interrupt_left = 2;
        let report = run_sync_with(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &checkpoint,
            &|| false,
            1000,
            RetryBudget::instant(),
        )
        .await
        .unwrap();
        assert!(report.complete, "{report:?}");
        let enter_calls = ui
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(op, _)| op == "contacts_enter")
            .count();
        assert_eq!(enter_calls, 3, "两次中断 + 一次成功");

        // 同一趟同步里读屏（联系人分组展开）被打断也能恢复
        let mut ui =
            VirtualContactsUi::new(vec![letter_group("personal", "联系人", "人", &[("A", 2)])]);
        ui.interrupt_op = Some("contacts_headers".to_string());
        ui.interrupt_left = 1;
        let report = run_sync_with(
            &mut ui,
            &store,
            "acct2",
            SyncMode::Full,
            &checkpoint,
            &|| false,
            2000,
            RetryBudget::instant(),
        )
        .await
        .unwrap();
        assert!(report.complete, "{report:?}");
        assert!(!state_dir.join("admin-pause.json").exists());
    }

    /// 重试用尽后仍按原来的错误返回，并把可读原因写进结果
    #[tokio::test]
    async fn test_sync_gives_up_after_interrupt_retries_exhausted() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
        let mut ui =
            VirtualContactsUi::new(vec![letter_group("personal", "联系人", "人", &[("A", 2)])]);
        ui.interrupt_op = Some("contacts_enter".to_string());
        ui.interrupt_left = 100; // 一直被打断

        let res = run_sync_with(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &checkpoint,
            &|| false,
            1000,
            RetryBudget::instant(),
        )
        .await;
        let err = res.expect_err("重试用尽必须失败");
        assert!(
            format!("{err:#}").contains("user_input_detected"),
            "{err:#}"
        );
        let enter_calls = ui
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(op, _)| op == "contacts_enter")
            .count();
        assert_eq!(enter_calls, 5, "1 次 + 4 次重试");

        let result: Value = serde_json::from_str(
            &fs::read_to_string(state_dir.join("contacts-sync-result.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(result["complete"], false);
        let reasons = result["incomplete_reasons"].as_array().expect("reasons");
        let text = serde_json::to_string(reasons).unwrap();
        assert!(text.contains("桌面被别的操作占用"), "{text}");
        // 旧字段全在
        assert!(result.get("error").is_some(), "{result}");
        assert!(result.get("finished_at_ms").is_some(), "{result}");
        assert!(result.get("account_id").is_some(), "{result}");
    }

    /// 版式不符之类不是瞬时冲突，不得重试（否则白等 7.5 秒）
    #[tokio::test]
    async fn test_sync_does_not_retry_non_interrupt_errors() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
        let mut ui =
            VirtualContactsUi::new(vec![letter_group("personal", "联系人", "人", &[("A", 2)])]);
        ui.fail_op = Some("contacts_headers".to_string());
        let res = run_sync_with(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &checkpoint,
            &|| false,
            1000,
            RetryBudget::instant(),
        )
        .await;
        assert!(res.is_err());
        let headers_calls = ui
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(op, _)| op == "contacts_headers")
            .count();
        assert_eq!(headers_calls, 1, "非瞬时错误只尝试一次");
    }

    // ==== 未完成原因（incomplete_reasons） ====

    /// 分类人数不足时给出可读原因，并且旧字段全部保留
    #[tokio::test]
    async fn test_incomplete_reasons_report_category_shortfall() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
        let mut group = letter_group("personal", "联系人", "人", &[("A", 2)]);
        // 第二行点开资料卡是空的（实机：被并发操作打断后资料卡没读出来）
        group.letter_sections[0].1[1].misaligned_profile = Some(vec![]);
        let mut ui = VirtualContactsUi::new(vec![group]);
        let report = run_sync_with(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &checkpoint,
            &|| false,
            1000,
            RetryBudget::instant(),
        )
        .await
        .unwrap();
        assert!(!report.complete);

        let result: Value = serde_json::from_str(
            &fs::read_to_string(state_dir.join("contacts-sync-result.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(result["complete"], false);
        assert_eq!(result["unreadable_rows"], 1);
        assert_eq!(result["per_category"][0]["category"], "personal");
        assert_eq!(result["per_category"][0]["expected"], 2);
        assert_eq!(result["per_category"][0]["synced"], 1);
        let reasons: Vec<String> = result["incomplete_reasons"]
            .as_array()
            .expect("reasons")
            .iter()
            .map(|r| r.as_str().unwrap().to_string())
            .collect();
        assert!(
            reasons
                .iter()
                .any(|r| r.contains("联系人 1/2") && r.contains("1 行读不到")),
            "{reasons:?}"
        );
    }

    /// 协调器和命令行写结果的路径不同：写结果时统一补 incomplete_reasons，旧字段不动
    #[test]
    fn test_write_sync_result_adds_incomplete_reasons() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        fs::create_dir_all(&state_dir).unwrap();

        // 命令行（scheduler）写的形状：yielded 而不是 stopped
        let result = json!({
            "id": "req_1",
            "finished_at_ms": 1000,
            "complete": false,
            "per_category": [{"category": "work", "expected": 17, "synced": 16}],
            "unreadable_rows": 1,
            "needs_review": 0,
            "yielded": false,
        });
        write_sync_result(&state_dir, "acct", &result).unwrap();
        let written: Value = serde_json::from_str(
            &fs::read_to_string(state_dir.join("contacts-sync-result.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(written["id"], "req_1");
        assert_eq!(written["complete"], false);
        assert_eq!(written["per_category"][0]["expected"], 17);
        assert_eq!(written["yielded"], false);
        assert_eq!(written["account_id"], "acct");
        let reasons: Vec<&str> = written["incomplete_reasons"]
            .as_array()
            .expect("reasons")
            .iter()
            .map(|r| r.as_str().unwrap())
            .collect();
        assert!(
            reasons
                .iter()
                .any(|r| *r == "企业微信联系人 16/17，1 行读不到"),
            "{reasons:?}"
        );

        // 机器错误码翻成人话
        write_sync_result(
            &state_dir,
            "acct",
            &json!({
                "complete": false,
                "error": "private visual operation failed: invalid(\"user_input_detected\")"
            }),
        )
        .unwrap();
        let written: Value = serde_json::from_str(
            &fs::read_to_string(state_dir.join("contacts-sync-result.json")).unwrap(),
        )
        .unwrap();
        let text = serde_json::to_string(&written["incomplete_reasons"]).unwrap();
        assert!(text.contains("桌面被别的操作占用"), "{text}");

        // 成功结果不带原因
        write_sync_result(
            &state_dir,
            "acct",
            &json!({"complete": true, "per_category": [{"category": "personal", "expected": 2, "synced": 2}]}),
        )
        .unwrap();
        let written: Value = serde_json::from_str(
            &fs::read_to_string(state_dir.join("contacts-sync-result.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(written["incomplete_reasons"], json!([]));
    }

    /// 展开分组是「切换」操作：被瞬时中断时不能补点（补点会把已展开的分组切回收起，
    /// 实机 2026-11-18 重试点击导致 work 0/17、personal 0/737），应重新读屏后按实际状态继续
    #[tokio::test]
    async fn test_interrupted_toggle_click_is_not_retried() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");
        let personal = letter_group("personal", "联系人", "人", &[("A", 2)]);
        let mut ui = VirtualContactsUi::new(vec![personal]);
        ui.interrupt_op = Some("contacts_click_list".to_string());
        ui.interrupt_left = 1;

        let report = run_sync_with(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &checkpoint,
            &|| false,
            1000,
            RetryBudget::instant(),
        )
        .await
        .unwrap();
        assert!(report.complete, "{report:?}");
        assert_eq!(report.per_category, vec![("personal".to_string(), 2, 2)]);
        let clicks = ui
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(op, _)| op == "contacts_click_list")
            .count();
        assert_eq!(clicks, 3, "被打断1次+补展开1次+结束复位收起1次");
        // 读屏被重试过（中断后重新读一次状态），证明走的是「重读状态」而不是「补点」
        let headers = ui
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(op, _)| op == "contacts_headers")
            .count();
        assert!(headers >= 2, "{headers}");
    }

    #[tokio::test]
    async fn test_reset_from_sticky_deep_personal_group() {
        let personal = letter_group("personal", "联系人", "人", &[("A", 30), ("B", 30)]);
        let mut ui = VirtualContactsUi::new(vec![personal]);
        ui.counts_always = true;
        ui.groups[0].expanded = true;
        ui.scroll_offset = 2000.0;

        let mut budget = RetryBudget::instant();
        let lines = reset_list_to_top(&mut ui, &mut budget).await.unwrap();

        assert!(
            lines.iter().any(is_manager_button),
            "返回的屏幕应有通讯录管理"
        );
        assert!(ui.groups.iter().all(|g| !g.expanded), "所有分组都应收起");
        assert_eq!(ui.scroll_offset, 0.0);

        let has_sticky_click = ui.list_clicks.iter().any(|(_, y)| *y >= 50.0 && *y <= 80.0);
        assert!(
            has_sticky_click,
            "应发生过一次吸顶区域 (50-80) 的点击: {:?}",
            ui.list_clicks
        );
    }

    #[tokio::test]
    async fn test_reset_collapses_misread_expanded_header() {
        let official = letter_group("official", "公众号、服务号", "号", &[("G", 4)]);
        let mut work = letter_group("work", "企业微信联系人", "企", &[("Q", 20)]);
        work.expanded = true;
        work.expanded_misread = Some("企业微信联秋".to_string());
        let personal = letter_group("personal", "联系人", "人", &[("A", 10)]);

        let mut ui = VirtualContactsUi::new(vec![official, work, personal]);
        ui.counts_always = true;
        ui.scroll_offset = 0.0;

        let mut budget = RetryBudget::instant();
        let lines = reset_list_to_top(&mut ui, &mut budget).await.unwrap();
        let headers = find_group_headers(&lines);

        let cats: Vec<&str> = headers.iter().map(|h| h.category).collect();
        assert!(cats.contains(&"official"));
        assert!(cats.contains(&"work"));
        assert!(cats.contains(&"personal"));
        assert!(ui.groups.iter().all(|g| !g.expanded));
    }

    #[tokio::test]
    async fn test_reset_collapses_new_friends() {
        let work = letter_group("work", "企业微信联系人", "企", &[("Q", 2)]);
        let mut ui = VirtualContactsUi::new(vec![work]);
        ui.counts_always = true;
        ui.new_friends = vec!["申请人1".into(), "申请人2".into(), "申请人3".into()];
        ui.new_friends_expanded = true;

        let mut budget = RetryBudget::instant();
        let lines = reset_list_to_top(&mut ui, &mut budget).await.unwrap();
        assert!(!ui.new_friends_expanded, "新的朋友应收起");

        let headers = find_group_headers(&lines);
        assert!(headers.iter().any(|h| h.category == "new_friends"));
        assert!(headers.iter().any(|h| h.category == "work"));
    }

    #[tokio::test]
    async fn test_reset_scroll_failure_fails_sync_with_error() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");

        let personal = letter_group("personal", "联系人", "人", &[("A", 4)]);
        let mut ui = VirtualContactsUi::new(vec![personal]);
        ui.counts_always = true;
        ui.scroll_offset = 40.0;
        ui.scroll_fail = true;

        let no_yield = || false;
        let res = run_sync(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await;

        assert!(res.is_err(), "滚动失败应导致 run_sync 返回错误");
        let result_file = state_dir.join("contacts-sync-result.json");
        if result_file.exists() {
            let val: Value =
                serde_json::from_str(&fs::read_to_string(&result_file).unwrap()).unwrap();
            assert_eq!(val["complete"], false);
            assert!(val.get("error").is_some(), "结果应带 error: {val:?}");
        }

        let calls = ui.calls.lock().unwrap();
        assert!(
            calls.iter().any(|(op, _)| op == "contacts_leave"),
            "无论成败都应调用 contacts_leave: {calls:?}"
        );
    }

    #[tokio::test]
    async fn test_reset_does_not_toggle_collapsed_header_near_sticky_band() {
        let work = letter_group("work", "企业微信联系人", "企", &[("Q", 5)]);
        let mut personal = letter_group("personal", "联系人", "人", &[("A", 10)]);
        personal.expanded = true;

        let mut ui = VirtualContactsUi::new(vec![work, personal]);
        ui.counts_always = true;
        // 98.0 - scroll_offset = 62.0 -> scroll_offset = 36.0
        // 此时 work 标题的 y 正好是 62.0（处于 50-80 的吸顶带中，但它是收起的普通标题）
        ui.scroll_offset = 36.0;

        let mut budget = RetryBudget::instant();
        let lines = reset_list_to_top(&mut ui, &mut budget).await.unwrap();

        assert!(
            lines.iter().any(is_manager_button),
            "复位成功，应看到通讯录管理"
        );
        assert_eq!(ui.scroll_offset, 0.0);
        assert!(!ui.groups[0].expanded, "企业微信联系人最终应收起");
        assert!(!ui.groups[1].expanded, "联系人最终应收起");

        // 断言没有对同一标题连续点击超过 2 次
        let mut last_y: Option<f64> = None;
        let mut consecutive = 0;
        for &(_x, y) in &ui.list_clicks {
            if let Some(ly) = last_y {
                if (ly - y).abs() <= 3.0 {
                    consecutive += 1;
                } else {
                    last_y = Some(y);
                    consecutive = 1;
                }
            } else {
                last_y = Some(y);
                consecutive = 1;
            }
            assert!(
                consecutive <= 2,
                "不能对同一标题连续点击超过 2 次: clicks={:?}",
                ui.list_clicks
            );
        }
    }

    #[tokio::test]
    async fn test_reset_treats_unchanged_screen_as_top_when_manager_misread() {
        let personal = letter_group("personal", "联系人", "人", &[("A", 4)]);
        let mut ui = VirtualContactsUi::new(vec![personal]);
        ui.counts_always = true;
        ui.manager_misread = true;
        ui.scroll_offset = 40.0;

        let mut budget = RetryBudget::instant();
        let lines = reset_list_to_top(&mut ui, &mut budget).await.unwrap();
        assert_eq!(ui.scroll_offset, 0.0);
        assert!(!lines.is_empty());
    }

    #[tokio::test]
    async fn test_switch_account_start_state_syncs_every_group() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");

        let official = letter_group("official", "公众号、服务号", "号", &[("G", 4)]);
        let mut work = letter_group("work", "企业微信联系人", "企", &[("Q", 15)]);
        work.expanded = true;
        work.expanded_misread = Some("企业微信联秋".to_string());
        let personal = letter_group("personal", "联系人", "人", &[("A", 10), ("B", 10)]);

        let mut ui = VirtualContactsUi::new(vec![official, work, personal]);
        ui.counts_always = true;
        ui.scroll_offset = 0.0;

        let no_yield = || false;
        let report = run_sync(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();

        assert!(report.complete, "应该完整同步: {report:?}");
        assert_eq!(
            report.per_category,
            vec![
                ("work".to_string(), 15, 15),
                ("personal".to_string(), 20, 20)
            ]
        );
    }

    #[tokio::test]
    async fn test_previous_sync_leftover_state_syncs_every_group() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");

        let official = letter_group("official", "公众号、服务号", "号", &[("G", 4)]);
        let mut work = letter_group("work", "企业微信联系人", "企", &[("Q", 20)]);
        work.expanded = true;
        work.expanded_misread = Some("企业微信联秋".to_string());
        let personal = letter_group("personal", "联系人", "人", &[("A", 10)]);

        let mut ui = VirtualContactsUi::new(vec![official, work, personal]);
        ui.counts_always = true;
        ui.scroll_offset = 1500.0;

        let no_yield = || false;
        let report = run_sync(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();

        assert!(report.complete, "应该完整同步: {report:?}");
        assert_eq!(
            report.per_category,
            vec![
                ("work".to_string(), 20, 20),
                ("personal".to_string(), 10, 10)
            ]
        );
    }

    #[tokio::test]
    async fn test_missing_group_header_retried_then_reported() {
        // (a) work 的标题 hide_header_reads=1 → 重试后恢复，complete=true；
        {
            let temp = TestTempDir::new();
            let state_dir = temp.path().join("state");
            let store = HistoryStore::open(&state_dir).unwrap();
            let checkpoint = state_dir.join("contacts-sync-checkpoint.json");

            let work = letter_group("work", "企业微信联系人", "企", &[("Q", 5)]);
            let personal = letter_group("personal", "联系人", "人", &[("A", 5)]);

            let mut ui = VirtualContactsUi::new(vec![work, personal]);
            ui.counts_always = true;
            ui.hide_delay = 1;
            ui.hide_header_reads.insert("work", 1);

            let no_yield = || false;
            let report = run_sync(
                &mut ui,
                &store,
                "acct",
                SyncMode::Full,
                &checkpoint,
                &no_yield,
                1000,
            )
            .await
            .unwrap();

            assert!(report.complete, "重试后应恢复成功: {report:?}");
            assert_eq!(
                report.per_category,
                vec![("work".to_string(), 5, 5), ("personal".to_string(), 5, 5)]
            );
        }

        // (b) usize::MAX → 结果里 work 为 expected/0，missing_groups 含 work，incomplete_reasons 含“分组标题没找到”，personal 仍然全量同步。
        {
            let temp = TestTempDir::new();
            let state_dir = temp.path().join("state");
            let store = HistoryStore::open(&state_dir).unwrap();
            let checkpoint = state_dir.join("contacts-sync-checkpoint.json");

            let work = letter_group("work", "企业微信联系人", "企", &[("Q", 5)]);
            let personal = letter_group("personal", "联系人", "人", &[("A", 5)]);

            let mut ui = VirtualContactsUi::new(vec![work, personal]);
            ui.counts_always = true;
            ui.hide_delay = 1;
            ui.hide_header_reads.insert("work", usize::MAX);

            let no_yield = || false;
            let report = run_sync(
                &mut ui,
                &store,
                "acct",
                SyncMode::Full,
                &checkpoint,
                &no_yield,
                1000,
            )
            .await
            .unwrap();

            assert!(
                !report.complete,
                "work 缺失时 complete 应为 false: {report:?}"
            );
            assert_eq!(
                report.per_category,
                vec![("work".to_string(), 5, 0), ("personal".to_string(), 5, 5)]
            );

            let result_file = state_dir.join("contacts-sync-result.json");
            let val: Value =
                serde_json::from_str(&fs::read_to_string(&result_file).unwrap()).unwrap();
            let missing = val
                .get("missing_groups")
                .and_then(|v| v.as_array())
                .unwrap();
            assert!(missing.iter().any(|m| m.as_str() == Some("work")));

            let reasons = val
                .get("incomplete_reasons")
                .and_then(|v| v.as_array())
                .unwrap();
            let has_reason = reasons.iter().any(|r| {
                let s = r.as_str().unwrap_or("");
                s.contains("分组标题没找到")
            });
            assert!(
                has_reason,
                "incomplete_reasons 应含'分组标题没找到': {reasons:?}"
            );
        }
    }

    #[tokio::test]
    async fn test_sync_leaves_list_collapsed_at_top() {
        let temp = TestTempDir::new();
        let state_dir = temp.path().join("state");
        let store = HistoryStore::open(&state_dir).unwrap();
        let checkpoint = state_dir.join("contacts-sync-checkpoint.json");

        let work = letter_group("work", "企业微信联系人", "企", &[("Q", 5)]);
        let personal = letter_group("personal", "联系人", "人", &[("A", 10)]);

        let mut ui = VirtualContactsUi::new(vec![work, personal]);
        ui.counts_always = true;
        ui.new_friends = vec!["朋友1".into()];

        let no_yield = || false;
        let report = run_sync(
            &mut ui,
            &store,
            "acct",
            SyncMode::Full,
            &checkpoint,
            &no_yield,
            1000,
        )
        .await
        .unwrap();

        assert!(report.complete);
        assert_eq!(ui.scroll_offset, 0.0);
        assert!(!ui.new_friends_expanded, "新的朋友应收起");
        assert!(ui.groups.iter().all(|g| !g.expanded), "所有分组都应收起");
    }
}
