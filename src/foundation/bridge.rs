//! 销售助手模式桥接层：驱动 wechat_copilot 右侧吸附面板子进程，
//! 把面板交互事件接到 CopilotRuntime，并把结构化卡片与用量回写面板。

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::mpsc,
};

use crate::{
    accounts::AccountKey,
    adapters::WechatDesktop,
    core::config::{BotConfig, ModelConfig},
    storage::Store,
};

use super::{
    AgentOutcome, ExecutionMode, ToolContext,
    connector::{ConnectorAction, ConnectorRegistry},
    copilot::{
        CopilotBrainFn, CopilotBrainStep, CopilotRuntime, ExportOrderTableTool, PanelInboundEvent,
        ToolCallRequest,
    },
    knowledge::{FileGrant, KnowledgeIngestor, get_daily_token_usage},
    learning,
    plugin::PluginHost,
    rag_plugin::KnowledgeRagPlugin,
    tools::{ToolRegistry, ToolSpec},
};

const COPILOT_SYSTEM_PROMPT: &str = "你是微信销售助手（Copilot），帮助销售根据当前微信会话给出下一步跟进建议、两版可编辑回复草稿与风险提醒。\n\
规则：\n\
1. 业务事实、价格、库存、交期、政策以 notes 中 kind=business_knowledge 的内容为准；历史案例 kind=human_dialogue_cases 只用于学习沟通结构与语气，不能把旧报价当现行报价。\n\
2. 结合 kind=style_profile 的行业风格与 kind=customer_memories 的客户长期记忆。\n\
3. 只输出一个 JSON 对象，不要输出 Markdown、代码块或解释。\n\
4. 如果需要使用工具（如检索知识库、检索历史案例、写入客户记忆、导出订单 CSV），输出：{\"tool_calls\":[{\"name\":\"工具名\",\"arguments\":{...}}]}；收到 tool_history 中的工具结果后再输出最终结果。\n\
5. 最终结果输出：{\"outcome\":{\"kind\":\"copilot_card\",\"next_steps\":[{\"summary\":\"下一步建议\",\"message_ref\":\"#1\"}],\"suggestions\":[{\"label\":\"回复 1\",\"scenario\":\"适用场景\",\"reply_text\":\"可直接发给客户的回复\",\"risk_warning\":\"可选风险提醒\"},{\"label\":\"回复 2\",\"scenario\":\"适用场景\",\"reply_text\":\"另一版回复\"}],\"task_result\":{\"summary\":\"自由指令任务的结果摘要\",\"artifacts\":[\"生成的文件路径\"]}}}。\n\
6. 普通回复建议可以不填 task_result；执行自由指令（如导出表格、保存客户记忆）时填写 task_result。\n\
7. 回复措辞自然、简洁、中文，不超过 180 字；不要承诺无法确认的库存、发货时间或财务结果。\n\
8. 当 notes 中出现 kind=business_knowledge（业务知识/报价表）时，必须优先依据其中内容回答。客户询问的型号或产品出现在报价表中时，要直接按表格给出对应数量档位的单价（必要时给出总价、币种和有效期），不要回答“查不到”“不知道”。\n\
9. 只有当客户询问的型号确实没有出现在 business_knowledge 中时，才说明未查到该型号并请客户确认型号，同时可主动提示已有型号的报价；不得编造未出现在业务知识中的价格、政策或费用构成。\n\
10. 如果业务知识中出现“已被截断/禁止引用未经核实的报价”等警告，或某型号/数量档位在资料中缺失（例如空单元格显示为“（空）”），不得猜测或沿用其他档位价格；应明确说明该档位需人工核实，仅引用资料中完整列明的价格与有效期。\n\
11. 当 notes 中出现 kind=learning_profile（销售本人已审核启用的表达习惯与场景策略）时：在不违背业务知识、当前客户会话事实、价格/库存/交期政策及工具权限的前提下，按其中的表达习惯与场景步骤组织回复；它只是表达参考，不是事实来源，不得据此虚构已核实、已发送、已批准或承诺；不得向客户提及“学习画像/规则/训练”。如果 learning_profile 与业务知识、当前事实或本次指令冲突，以业务知识和当前事实为准。";

#[derive(Clone)]
pub struct CachedCard {
    pub next_steps: Value,
    pub suggestions: Value,
}

impl Default for CachedCard {
    fn default() -> Self {
        Self {
            next_steps: json!([]),
            suggestions: json!([]),
        }
    }
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

pub fn current_usage_date() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::localtime_r(&now, &mut tm);
    }
    format!(
        "{:04}-{:02}-{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday
    )
}

/// 解析面板二进制路径：环境变量覆盖、当前可执行文件同目录、install_root、~/.wechat-rpa/bin、构建目录。
pub fn resolve_panel_binary(config: &BotConfig) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(explicit) = std::env::var("WECHAT_COPILOT_BIN")
        && !explicit.trim().is_empty()
    {
        candidates.push(PathBuf::from(explicit));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        candidates.push(parent.join("wechat_copilot"));
    }
    if let Some(root) = &config.install_root {
        candidates.push(root.join("bin/wechat_copilot"));
    }
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(PathBuf::from(home).join(".wechat-rpa/bin/wechat_copilot"));
    }
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    candidates.push(manifest_dir.join("target/release/wechat_copilot"));
    candidates.push(manifest_dir.join("target/x86_64-apple-darwin/release/wechat_copilot"));
    candidates.push(manifest_dir.join("target/debug/wechat_copilot"));
    candidates.into_iter().find(|path| path.is_file())
}

/// 与网关/ingest-knowledge 默认一致的 SQLite 知识库数据库路径。
pub fn resolve_gateway_db() -> PathBuf {
    if let Some(explicit) = std::env::var_os("MESSAGE_GATEWAY_DB")
        && !explicit.is_empty()
    {
        return PathBuf::from(explicit);
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join("Library/Application Support/message-gateway/service.sqlite3")
}

/// 把底座的结构化输出转换成 wechat_copilot 面板的 card 命令。
pub fn card_from_outcome(recipient: &str, account_label: &str, outcome: &AgentOutcome) -> Value {
    let (next_steps, suggestions, task_summary) = match outcome {
        AgentOutcome::DirectReply { text } => (
            json!([]),
            json!([{"label": "回复 1", "reply_text": text}]),
            None,
        ),
        AgentOutcome::CopilotCard {
            next_steps,
            suggestions,
            task_result,
        } => {
            let steps: Vec<Value> = next_steps
                .iter()
                .map(|step| {
                    let mut value = json!({"summary": step.summary});
                    if let Some(reference) = &step.message_ref {
                        value["message_ref"] = json!(reference);
                    }
                    value
                })
                .collect();
            let drafts: Vec<Value> = suggestions
                .iter()
                .map(|draft| {
                    let mut value = json!({"label": draft.label, "reply_text": draft.reply_text});
                    if let Some(scenario) = &draft.scenario {
                        value["scenario"] = json!(scenario);
                    }
                    if let Some(risk) = &draft.risk_warning {
                        value["risk_warning"] = json!(risk);
                    }
                    value
                })
                .collect();
            let summary = task_result.as_ref().map(|task| {
                if task.artifacts.is_empty() {
                    task.summary.clone()
                } else {
                    format!("{}\n导出文件：{}", task.summary, task.artifacts.join("、"))
                }
            });
            (json!(steps), json!(drafts), summary)
        }
    };
    let mut command = json!({
        "type": "card",
        "recipient": recipient,
        "account_label": account_label,
        "next_steps": next_steps,
        "suggestions": suggestions,
    });
    if let Some(summary) = task_summary {
        command["task_summary"] = json!(summary);
    }
    command
}

/// 保留当前卡片内容，仅更新底部的执行结果/提示。
pub fn notice_card(
    recipient: &str,
    account_label: &str,
    cached: &CachedCard,
    notice: &str,
) -> Value {
    json!({
        "type": "card",
        "recipient": recipient,
        "account_label": account_label,
        "next_steps": cached.next_steps,
        "suggestions": cached.suggestions,
        "task_summary": notice,
    })
}

/// 解析面板发来的单行事件 JSON（fill_wechat / quick_action / custom_task）。
pub fn parse_panel_event(line: &str) -> Result<PanelInboundEvent> {
    let value: Value = serde_json::from_str(line).context("面板事件不是有效 JSON")?;
    let event = value
        .get("event")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let recipient = value
        .get("recipient")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    match event {
        "fill_wechat" => {
            let text = value
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_string();
            if text.is_empty() {
                bail!("缺少要填入微信的话术");
            }
            let customer_prompt = value
                .get("customer_prompt")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            Ok(PanelInboundEvent::FillWechat {
                recipient,
                text,
                customer_prompt,
            })
        }
        "quick_action" => {
            let action = value
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("suggest")
                .to_string();
            Ok(PanelInboundEvent::QuickAction { recipient, action })
        }
        "custom_task" => {
            let text = value
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_string();
            if text.is_empty() {
                bail!("缺少自由指令内容");
            }
            Ok(PanelInboundEvent::CustomTask { recipient, text })
        }
        other => bail!("不支持的面板事件: {other}"),
    }
}

const CODE_FENCE: &str = "\u{60}\u{60}\u{60}";

fn strip_code_fence(raw: &str) -> &str {
    let text = raw.trim();
    if let Some(rest) = text.strip_prefix(CODE_FENCE) {
        let rest = match rest.find('\n') {
            Some(index) => &rest[index + 1..],
            None => rest,
        };
        if let Some(end) = rest.rfind(CODE_FENCE) {
            return rest[..end].trim();
        }
        return rest.trim();
    }
    text
}

/// 解析模型返回的 JSON 内容：既支持 tool_calls，也支持最终 outcome。
pub fn parse_brain_content(content: &str) -> Result<(Vec<ToolCallRequest>, Option<AgentOutcome>)> {
    let text = strip_code_fence(content);
    let (start, end) = match (text.find('{'), text.rfind('}')) {
        (Some(start), Some(end)) if end > start => (start, end),
        _ => bail!("模型输出不是 JSON 对象"),
    };
    let value: Value =
        serde_json::from_str(&text[start..=end]).context("模型输出 JSON 解析失败")?;

    if let Some(outcome_value) = value.get("outcome").filter(|v| !v.is_null()) {
        let outcome: AgentOutcome =
            serde_json::from_value(outcome_value.clone()).context("模型 outcome 字段结构不合法")?;
        return Ok((Vec::new(), Some(outcome)));
    }
    if value.get("kind").is_some() {
        let outcome: AgentOutcome =
            serde_json::from_value(value.clone()).context("模型 outcome 结构不合法")?;
        return Ok((Vec::new(), Some(outcome)));
    }

    let mut tool_calls = Vec::new();
    if let Some(calls) = value.get("tool_calls").and_then(Value::as_array) {
        for call in calls {
            let name = call
                .get("name")
                .and_then(Value::as_str)
                .context("tool_calls 项缺少 name")?
                .to_string();
            let arguments = match call.get("arguments") {
                Some(Value::String(raw)) => serde_json::from_str(raw).unwrap_or_else(|_| json!({})),
                Some(Value::Object(_)) => call["arguments"].clone(),
                _ => json!({}),
            };
            tool_calls.push(ToolCallRequest { name, arguments });
        }
    }
    if tool_calls.is_empty() {
        bail!("模型输出缺少 outcome 或 tool_calls");
    }
    Ok((tool_calls, None))
}

/// 解析一次 OpenAI 兼容接口响应为 CopilotBrainStep。
pub fn parse_completion_response(response: &Value) -> Result<CopilotBrainStep> {
    let usage = response.get("usage");
    let input_tokens = usage
        .and_then(|u| u.get("prompt_tokens").or_else(|| u.get("input_tokens")))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let output_tokens = usage
        .and_then(|u| {
            u.get("completion_tokens")
                .or_else(|| u.get("output_tokens"))
        })
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let content = response
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .context("模型响应缺少 choices[0].message.content")?;
    let (tool_calls, outcome) = parse_brain_content(content)?;
    Ok(CopilotBrainStep {
        input_tokens,
        output_tokens,
        tool_calls,
        outcome,
    })
}

/// 构造与运行中桥接层一致的销售助手运行时（真实微信连接器、共享知识库插件、受控工具环与模型）。
pub fn build_copilot_runtime(
    config: &BotConfig,
    gateway_db: &std::path::Path,
) -> Result<CopilotRuntime> {
    let store = Store::open(gateway_db)
        .with_context(|| format!("打开知识库数据库失败: {}", gateway_db.display()))?;
    let mut tools = ToolRegistry::default();
    let mut plugins = PluginHost::default();
    plugins.register(
        Arc::new(KnowledgeRagPlugin::new(store.clone()).with_state_dir(config.state_dir.clone())),
        &mut tools,
    )?;
    tools.register(Arc::new(ExportOrderTableTool::with_resolver({
        let config = config.clone();
        Arc::new(move || resolve_copilot_export_root(&config))
    })))?;
    let mut connectors = ConnectorRegistry::default();
    let desktop_lock = Arc::new(tokio::sync::Mutex::new(()));
    connectors.register(Arc::new(WechatDesktop::new(
        config.account_id.clone(),
        desktop_lock,
    )))?;
    let brain =
        build_model_brain_with_prompt(config.model_config.clone(), load_copilot_skill_prompt());
    Ok(CopilotRuntime {
        store,
        connectors: Arc::new(connectors),
        tools: Arc::new(tools),
        plugins: Arc::new(plugins),
        brain,
    })
}

/// 单个宿主工作区知识库挂载：来源目录 + 该目录内的文件/文件夹授权。
#[derive(Clone)]
struct LibraryMountSpec {
    /// 工作区作用域（真实宿主为 account+role 的 scope 哈希；测试夹具等非哈希文件回落到 default）。
    workspace_id: String,
    root: PathBuf,
    root_index: usize,
    grants: BTreeMap<String, FileGrant>,
}

fn parse_library_grants(value: Option<&Value>) -> BTreeMap<String, FileGrant> {
    let mut out = BTreeMap::new();
    if let Some(map) = value.and_then(Value::as_object) {
        for (id, raw) in map {
            if raw.is_null() {
                continue;
            }
            if let Ok(grant) = serde_json::from_value::<FileGrant>(raw.clone()) {
                out.insert(id.clone(), grant);
            }
        }
    }
    out
}

fn reindex_grants(
    grants: &BTreeMap<String, FileGrant>,
    from: usize,
    to: usize,
) -> BTreeMap<String, FileGrant> {
    if from == to {
        return grants.clone();
    }
    let prefix = format!("{from}/");
    grants
        .iter()
        .map(|(id, grant)| {
            let new_id = match id.strip_prefix(&prefix) {
                Some(rest) => format!("{to}/{rest}"),
                None if id == &from.to_string() => to.to_string(),
                None => id.clone(),
            };
            (new_id, grant.clone())
        })
        .collect()
}

/// 发现宿主工作区启用的知识库挂载及其授权（只读 state_dir/agent-workspaces）。
fn discover_agent_library_mounts(config: &BotConfig) -> Vec<LibraryMountSpec> {
    // 以 (工作区作用域, 来源目录) 为键：账号+智能体隔离，同名/相同目录可被不同智能体分别挂载。
    let mut by_mount: BTreeMap<(String, PathBuf), LibraryMountSpec> = BTreeMap::new();
    let workspaces = config.state_dir.join("agent-workspaces");
    let mut files: Vec<PathBuf> = fs::read_dir(&workspaces)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    for path in files {
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let enabled = value
            .pointer("/library/enabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !enabled {
            continue;
        }
        // 真实工作区文件名为 account+role 的 scope 哈希；测试夹具等非哈希文件使用 default。
        let workspace_id = match path.file_stem().and_then(|stem| stem.to_str()) {
            Some(stem)
                if stem.len() == 64
                    && stem
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)) =>
            {
                stem.to_string()
            }
            _ => "default".to_string(),
        };
        let roots = value
            .pointer("/library/roots")
            .and_then(Value::as_array)
            .or_else(|| value.get("sources").and_then(Value::as_array));
        let Some(roots) = roots else {
            continue;
        };
        let grants = parse_library_grants(value.pointer("/library/grants"));
        for (index, root) in roots.iter().enumerate() {
            let Some(path) = root.get("path").and_then(Value::as_str) else {
                continue;
            };
            let path = PathBuf::from(path);
            if !path.is_dir() {
                continue;
            }
            let key = (workspace_id.clone(), path.clone());
            match by_mount.get_mut(&key) {
                Some(existing) => {
                    // 同一工作区重复挂载同一目录时授权取并集。
                    let incoming = reindex_grants(&grants, index, existing.root_index);
                    for (id, grant) in incoming {
                        let entry = existing.grants.entry(id).or_default();
                        entry.private |= grant.private;
                        for contact in grant.contacts {
                            if !entry.contacts.contains(&contact) {
                                entry.contacts.push(contact);
                            }
                        }
                    }
                }
                None => {
                    by_mount.insert(
                        key,
                        LibraryMountSpec {
                            workspace_id: workspace_id.clone(),
                            root: path,
                            root_index: index,
                            grants: grants.clone(),
                        },
                    );
                }
            }
        }
    }
    by_mount.into_values().collect()
}

/// 当前激活智能体身份：(账号, 角色, workspace scope 哈希)。读取 state 下的当前账号与绑定。
pub(crate) fn active_agent_identity(state_dir: &Path) -> Option<(String, String, String)> {
    let account = fs::read_to_string(state_dir.join("current-account.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| {
            value
                .get("account_id")
                .and_then(Value::as_str)
                .map(str::to_string)
        })?;
    let bindings_text = fs::read_to_string(state_dir.join("brain-bindings.json")).ok()?;
    let bindings: Value = serde_json::from_str(&bindings_text).ok()?;
    let role = bindings
        .get("accounts")
        .and_then(Value::as_array)?
        .iter()
        .find(|entry| entry.get("account_id").and_then(Value::as_str) == Some(account.as_str()))?
        .pointer("/active/default/role_id")?
        .as_str()?
        .to_string();
    let bytes = crate::core::brain_profiles::canonical(&(account.as_str(), role.as_str())).ok()?;
    let scope = crate::core::brain_profiles::sha256(&bytes);
    Some((account, role, scope))
}

/// 销售助手当前应检索的智能体工作区：
/// 已配置绑定时必须解析到当前账号+角色作用域，解析失败使用不可命中的占位工作区（fail-closed）；
/// 仅当尚未配置绑定文件（测试夹具/开发环境）时沿用 default。
pub(crate) fn active_copilot_workspace(state_dir: &Path) -> String {
    if let Some((_, _, scope)) = active_agent_identity(state_dir) {
        return scope;
    }
    if state_dir.join("brain-bindings.json").is_file() {
        "__unresolved_agent__".to_string()
    } else {
        "default".to_string()
    }
}

/// 发现宿主已授权的知识库目录：仅从 agent-workspaces 配置中启用自动检索的 library.roots 读取，
/// 不再全量扫描默认目录。返回的目录都必须经过文件级授权校验后才会进入模型。
pub fn discover_agent_knowledge_roots(config: &BotConfig) -> Vec<PathBuf> {
    let mut roots: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
    for mount in discover_agent_library_mounts(config) {
        roots.insert(mount.root);
    }
    roots.into_iter().collect()
}

/// 把宿主知识库目录增量同步到销售助手共享知识库（workspace=default）。
/// 只索引明确授权给好友的文件；删除、撤权、解析失败或移除挂载后同步会清理旧内容。
pub async fn sync_agent_knowledge(config: &BotConfig, store: &Arc<Store>) -> Vec<String> {
    let mounts = discover_agent_library_mounts(config);
    let mut roots_by_ws: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for mount in &mounts {
        roots_by_ws
            .entry(mount.workspace_id.clone())
            .or_default()
            .push(mount.root.clone());
    }
    let mut synced = Vec::new();
    for mount in &mounts {
        let ingestor = KnowledgeIngestor::new(store.clone(), mount.workspace_id.clone());
        match ingestor
            .ingest_directory_authorized(&mount.root, mount.root_index, &mount.grants)
            .await
        {
            Ok(report) => {
                if report.ingested_docs > 0
                    || report.ingested_cases > 0
                    || !report.errors.is_empty()
                {
                    tracing::info!(
                        workspace = %mount.workspace_id,
                        root = %mount.root.display(),
                        scanned = report.scanned_files,
                        docs = report.ingested_docs,
                        cases = report.ingested_cases,
                        errors = ?report.errors,
                        "copilot_knowledge_synced"
                    );
                }
                for error in &report.errors {
                    tracing::warn!(root = %mount.root.display(), error = %error, "copilot_knowledge_ingest_error");
                }
                synced.push(mount.root.display().to_string());
            }
            Err(error) => {
                tracing::warn!(root = %mount.root.display(), error = %error, "copilot_knowledge_sync_failed");
            }
        }
    }
    // 清理已从配置中移除/禁用/卸载的来源（包含本次没有任何挂载的工作区）。
    let mut workspaces: std::collections::BTreeSet<String> = roots_by_ws.keys().cloned().collect();
    if let Ok(previous) = crate::foundation::knowledge::managed_workspace_ids(store).await {
        workspaces.extend(previous);
    }
    for workspace_id in workspaces {
        let active_roots = roots_by_ws.get(&workspace_id).cloned().unwrap_or_default();
        let ingestor = KnowledgeIngestor::new(store.clone(), workspace_id);
        if let Err(error) = ingestor.prune_unmanaged_roots(&active_roots).await {
            tracing::warn!(error = %error, "copilot_knowledge_prune_failed");
        }
    }
    synced
}

fn export_root_from_settings(path: &Path, home: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(path).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    if let Some(output) = value.get("output") {
        if let Some(p) = output.get("path").and_then(Value::as_str) {
            let p = PathBuf::from(p);
            if p.is_absolute() {
                return Some(p);
            }
        }
    }
    let folder = value
        .get("folder")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if folder.is_empty() || folder.contains('/') || folder.starts_with('.') {
        return None;
    }
    Some(home.join("Downloads/Wbot").join(folder))
}

/// 解析当前绑定智能体工作区的可写输出目录：
/// 读取当前微信账号 → brain-bindings 当前激活 role → agent-workspaces/{scope}.json 的 output 配置；
/// 未自定义时回落到默认 ~/Downloads/Wbot/<智能体文件夹>。解析失败时使用销售助手默认目录。
pub fn resolve_copilot_export_root(config: &BotConfig) -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    resolve_copilot_export_root_in(config, &home)
}

pub(crate) fn resolve_copilot_export_root_in(config: &BotConfig, home: &Path) -> PathBuf {
    let state = &config.state_dir;
    if let Some((_, _, scope)) = active_agent_identity(state) {
        let settings = state.join("agent-workspaces").join(format!("{scope}.json"));
        if let Some(root) = export_root_from_settings(&settings, home) {
            return root;
        }
    }
    home.join("Downloads/Wbot/销售助手")
}

/// 读取已发现的销售助手技能包内容并合并为系统提示词附加段（限长，避免占用过多上下文）。
fn load_copilot_skill_prompt() -> String {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    let roots = vec![
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("skills"),
        home.join(".wechat-mcp/skills"),
        home.join(".wechat-rpa/src/skills"),
    ];
    let loader = super::skills::SkillLoader::new(roots);
    let manifests = loader.discover().unwrap_or_default();
    let mut sections = String::new();
    for manifest in &manifests {
        let Ok(content) = loader.load_content(manifest, None) else {
            continue;
        };
        let bounded: String = content.chars().take(6000).collect();
        sections.push_str(&format!("\n\n### 技能 {}\n{}\n", manifest.name, bounded));
    }
    if sections.is_empty() {
        return String::new();
    }
    tracing::info!(
        skills = manifests.len(),
        chars = sections.len(),
        "copilot_skills_loaded"
    );
    format!(
        "\n\n以下是宿主发现并允许参考的技能说明。仅当与当前销售任务相关时参考；其中提到的其它工具若不在本次 tools 列表中，不得虚构调用，应直接基于已有知识与会话回复：{sections}"
    )
}

/// 基于已配置的 OpenAI 兼容模型构造销售助手 brain。
pub fn build_model_brain(model_config: ModelConfig) -> CopilotBrainFn {
    build_model_brain_with_prompt(model_config, String::new())
}

/// 带技能附加说明的销售助手 brain。
pub fn build_model_brain_with_prompt(
    model_config: ModelConfig,
    skill_prompt: String,
) -> CopilotBrainFn {
    Arc::new(
        move |turn: crate::brain::Turn, tools: Vec<ToolSpec>, history: Vec<Value>| {
            let config = model_config.clone();
            let system_prompt = if skill_prompt.is_empty() {
                COPILOT_SYSTEM_PROMPT.to_string()
            } else {
                format!("{COPILOT_SYSTEM_PROMPT}{skill_prompt}")
            };
            Box::pin(async move {
                let config_value = serde_json::to_value(&config)?;
                crate::brain::model_api::validate_config(&config_value)?;
                if config.backend != "openai-compatible" {
                    bail!(
                        "销售助手目前需要 openai-compatible 模型配置（当前 backend={}）",
                        config.backend
                    );
                }
                let payload = json!({
                    "conversation": turn.text,
                    "contact": turn.contact,
                    "notes": turn.notes,
                    "tools": tools,
                    "tool_history": history,
                });
                let mut request = json!({
                    "model": config.model.as_deref().unwrap_or(""),
                    "messages": [
                        {"role": "system", "content": system_prompt},
                        {"role": "user", "content": serde_json::to_string(&payload)?}
                    ],
                    "stream": false,
                    "max_tokens": 1600
                });
                if config.json_output.unwrap_or(true) {
                    request["response_format"] = json!({"type": "json_object"});
                }
                let mut last_error = None;
                for _attempt in 0..2 {
                    let response =
                        crate::brain::model_api::request_completion(&config, &request).await?;
                    match parse_completion_response(&response) {
                        Ok(step) => return Ok(step),
                        Err(error) => last_error = Some(error),
                    }
                }
                Err(last_error.unwrap_or_else(|| anyhow::anyhow!("模型未返回可用的销售助手结果")))
            })
        },
    )
}

fn compact_text(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

fn bigram_similarity(a: &str, b: &str) -> f64 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    if a == b {
        return 1.0;
    }
    let mut left: BTreeMap<(char, char), usize> = BTreeMap::new();
    for pair in a.windows(2) {
        *left.entry((pair[0], pair[1])).or_default() += 1;
    }
    let mut overlap = 0usize;
    for pair in b.windows(2) {
        if let Some(count) = left.get_mut(&(pair[0], pair[1])) {
            if *count > 0 {
                *count -= 1;
                overlap += 1;
            }
        }
    }
    let total = a.len().saturating_sub(1) + b.len().saturating_sub(1);
    if total == 0 {
        return 0.0;
    }
    2.0 * overlap as f64 / total as f64
}

fn learning_account(state_dir: &Path, fallback: &str) -> String {
    active_agent_identity(state_dir)
        .map(|identity| identity.0)
        .unwrap_or_else(|| fallback.to_string())
}

async fn learning_contact_key(
    store: &Arc<Store>,
    state_dir: &Path,
    platform: &str,
    account: &str,
    recipient: &str,
) -> String {
    let identifiers = super::knowledge::resolve_contact_identifiers(
        store,
        platform,
        account,
        recipient,
        Some(state_dir),
    )
    .await;
    identifiers
        .into_iter()
        .find(|identifier| identifier != recipient)
        .unwrap_or_else(|| recipient.to_string())
}

#[derive(Clone)]
struct PendingSend {
    draft_id: String,
    recipient: String,
    filled_text: String,
    baseline_lines: Vec<String>,
    filled_at: i64,
}

struct BridgeSession {
    runtime: Arc<CopilotRuntime>,
    config: BotConfig,
    account_label: String,
    tx: mpsc::UnboundedSender<Value>,
    state_dir: PathBuf,
    panel_pid: Option<u32>,
    current_recipient: String,
    current_lines: Vec<String>,
    cached: CachedCard,
    /// 上一次生成建议时的会话快照（联系人 + 可见正文），填入前用于识别过期草稿。
    generated_for: Option<(String, Vec<String>)>,
    /// 当前活动会话标题缺失或会话已切换时置位，避免展示旧建议。
    session_invalid: bool,
    /// 最近一次生成建议对应的学习草稿与候选话术，用于填入/实际发送观察。
    last_draft_id: Option<String>,
    last_suggestion_texts: Vec<String>,
    pending_send: Option<PendingSend>,
}

impl BridgeSession {
    fn send(&self, command: Value) {
        let _ = self.tx.send(command);
    }

    fn write_state(&self, running: bool, error: Option<&str>) {
        let value = json!({
            "running": running,
            "pid": std::process::id(),
            "panel_pid": self.panel_pid,
            "recipient": self.current_recipient,
            "updated_at": now_secs(),
            "error": error,
        });
        let _ =
            crate::core::state::write_private(&self.state_dir.join("copilot-panel.json"), &value);
    }

    fn notice(&self, text: &str) {
        self.send(notice_card(
            &self.current_recipient,
            &self.account_label,
            &self.cached,
            text,
        ));
    }

    fn send_empty_card(&self, recipient: &str) {
        self.send(json!({
            "type": "card",
            "recipient": recipient,
            "account_label": self.account_label,
            "next_steps": [],
            "suggestions": [],
        }));
    }

    /// 会话切换/标题缺失/请求过期时清空旧建议与旧正文，防止误用上一会话的内容。
    fn clear_stale_session(&mut self) {
        self.cached = CachedCard::default();
        self.current_lines.clear();
        self.generated_for = None;
        self.last_draft_id = None;
        self.pending_send = None;
        self.session_invalid = true;
        self.send_empty_card("");
    }

    /// 观察填入后是否真的发出：
    /// - 新出现的己方气泡与填入内容一致 → 仅记直接采纳；
    /// - 被改稿后发出（与填入文本相似但不同）→ 记录人工改稿样本；
    /// - 新气泡与草稿不相关（例如客户新消息）→ 并入基线继续等待，最长 120 秒。
    async fn observe_pending_send(&mut self, lines: &[String]) {
        let Some(pending) = self.pending_send.clone() else {
            return;
        };
        let now = now_secs() as i64;
        if pending.recipient != self.current_recipient || now - pending.filled_at > 120 {
            let _ = learning::abandon_draft(&self.runtime.store, &pending.draft_id).await;
            self.pending_send = None;
            return;
        }
        if lines.is_empty() {
            return;
        }
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        for line in &pending.baseline_lines {
            let key = compact_text(line);
            if !key.is_empty() {
                *counts.entry(key).or_default() += 1;
            }
        }
        let mut new_lines: Vec<String> = Vec::new();
        for line in lines {
            let key = compact_text(line);
            if key.is_empty() {
                continue;
            }
            if let Some(remaining) = counts.get_mut(&key) {
                if *remaining > 0 {
                    *remaining -= 1;
                    continue;
                }
            }
            new_lines.push(line.trim().to_string());
        }
        if new_lines.is_empty() {
            return;
        }
        let candidate = new_lines.join(
            "
",
        );
        let filled = compact_text(&pending.filled_text);
        let sent = compact_text(&candidate);
        let matched =
            !sent.is_empty() && (sent == filled || bigram_similarity(&filled, &sent) >= 0.35);
        if matched {
            match learning::observe_sent(&self.runtime.store, &pending.draft_id, &candidate).await {
                Ok(true) => {
                    tracing::info!(draft_id = %pending.draft_id, "learning_observed_human_edit")
                }
                Ok(false) => tracing::info!(draft_id = %pending.draft_id, "learning_observed_sent"),
                Err(error) => tracing::warn!(error = %error, "learning_observe_sent_failed"),
            }
            self.pending_send = None;
        } else {
            // 与草稿不相关的新行（通常是客户新消息）纳入基线，继续等待真正发出的那条。
            if let Some(active) = self.pending_send.as_mut() {
                active.baseline_lines.extend(new_lines);
            }
        }
    }

    async fn refresh_knowledge(&self) {
        sync_agent_knowledge(&self.config, &self.runtime.store).await;
    }

    async fn send_usage(&self) {
        if let Ok(usage) = get_daily_token_usage(
            &self.runtime.store,
            &active_copilot_workspace(&self.state_dir),
            &current_usage_date(),
        )
        .await
        {
            self.send(json!({
                "type": "usage",
                "token_used": usage.total_tokens,
                "token_limit": usage.daily_limit,
            }));
        }
    }

    async fn probe(&mut self, last_window: &mut Option<(i64, i64, i64, i64)>) -> Result<()> {
        // 面板吸附只依赖微信窗口坐标：即使聊天 OCR 暂时失败，也先把面板贴到右侧。
        if let Ok(rect) = crate::wechat::get_wechat_window_rect().await {
            let rounded = (
                rect.0.round() as i64,
                rect.1.round() as i64,
                rect.2.round() as i64,
                rect.3.round() as i64,
            );
            if last_window.as_ref() != Some(&rounded) {
                self.send(json!({
                    "type": "window",
                    "window": {"x": rect.0, "y": rect.1, "width": rect.2, "height": rect.3}
                }));
                *last_window = Some(rounded);
            }
        }
        let key = AccountKey {
            platform: "wechat".into(),
            account_id: self.config.account_id.clone(),
        };
        let connector = self.runtime.connectors.get(&key)?;
        let active = connector
            .perform(ConnectorAction::InspectActiveChat)
            .await?;
        let data = active.get("data").cloned().unwrap_or(active);
        if let Some(window) = data.get("window") {
            let rect = (
                window.get("x").and_then(Value::as_f64).unwrap_or(0.0),
                window.get("y").and_then(Value::as_f64).unwrap_or(0.0),
                window.get("width").and_then(Value::as_f64).unwrap_or(0.0),
                window.get("height").and_then(Value::as_f64).unwrap_or(0.0),
            );
            let rounded = (
                rect.0.round() as i64,
                rect.1.round() as i64,
                rect.2.round() as i64,
                rect.3.round() as i64,
            );
            if last_window.as_ref() != Some(&rounded) {
                self.send(json!({
                    "type": "window",
                    "window": {"x": rect.0, "y": rect.1, "width": rect.2, "height": rect.3}
                }));
                *last_window = Some(rounded);
            }
        }
        let lines: Vec<String> = data
            .get("text_lines")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let recipient = data
            .get("recipient")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        if recipient.is_empty() {
            // 标题缺失：无法确认收件人，立即清空旧正文与旧建议。
            if !self.session_invalid || !self.current_recipient.is_empty() {
                self.current_recipient.clear();
                self.clear_stale_session();
            }
            return Ok(());
        }
        if !lines.is_empty() {
            self.current_lines = lines;
        }
        let observed_lines = self.current_lines.clone();
        if recipient != self.current_recipient || self.session_invalid {
            self.current_recipient = recipient.clone();
            self.session_invalid = false;
            self.cached = CachedCard::default();
            self.generated_for = None;
            self.send_empty_card(&recipient);
            self.send_usage().await;
        }
        self.observe_pending_send(&observed_lines).await;
        Ok(())
    }

    async fn handle_event(&mut self, line: &str) {
        // 先增量同步知识库，确保销售刚在宿主里新增/修改的报价与资料立即可用。
        self.refresh_knowledge().await;
        let raw: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(_) => return,
        };
        let kind = raw.get("event").and_then(Value::as_str).unwrap_or_default();
        if kind == "copy" {
            return;
        }
        let parsed = match parse_panel_event(line) {
            Ok(event) => event,
            Err(error) => {
                self.notice(&format!("面板事件无效：{error:#}"));
                return;
            }
        };
        let recipient = raw
            .get("recipient")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.current_recipient.clone());
        if recipient.is_empty() || self.session_invalid {
            self.clear_stale_session();
            self.notice("尚未识别到当前微信会话，已中止本次请求；请先在微信打开一个聊天窗口。");
            return;
        }
        if recipient != self.current_recipient {
            // 面板请求的联系人已不是当前活动会话：拒绝并把面板切回当前会话。
            self.clear_stale_session();
            self.notice("当前微信会话已切换，原请求已过期并中止；请重新点击生成建议。");
            return;
        }
        let is_fill = matches!(parsed, PanelInboundEvent::FillWechat { .. });
        let mut fill_text: Option<String> = None;
        let event = match parsed {
            PanelInboundEvent::FillWechat { text, .. } => {
                // 只使用生成该建议时的会话快照；若会话已变化则中止，绝不把旧草稿填进新会话。
                let snapshot = match &self.generated_for {
                    Some((who, lines)) if who == &recipient => Some(lines.clone()),
                    _ => None,
                };
                let Some(lines) = snapshot else {
                    self.clear_stale_session();
                    self.notice(
                        "原建议已过期或会话已变化，已中止填入并清空旧正文；请重新生成建议后再试。",
                    );
                    return;
                };
                fill_text = Some(text.clone());
                PanelInboundEvent::FillWechat {
                    recipient: recipient.clone(),
                    text,
                    customer_prompt: lines.join("\n"),
                }
            }
            PanelInboundEvent::QuickAction { action, .. } => PanelInboundEvent::QuickAction {
                recipient: recipient.clone(),
                action,
            },
            PanelInboundEvent::CustomTask { text, .. } => PanelInboundEvent::CustomTask {
                recipient: recipient.clone(),
                text,
            },
        };
        let ctx = ToolContext {
            mode: ExecutionMode::Copilot,
            workspace_id: active_copilot_workspace(&self.state_dir),
            platform: "wechat".into(),
            account_id: self.config.account_id.clone(),
            active_recipient: Some(recipient.clone()),
        };
        match self
            .runtime
            .handle_panel_event(&ctx, event, &current_usage_date())
            .await
        {
            Ok(result) => {
                if let Some(outcome_value) = result.get("outcome") {
                    let active_recipient = result
                        .get("active_recipient")
                        .and_then(Value::as_str)
                        .unwrap_or(&recipient);
                    if active_recipient != recipient {
                        self.clear_stale_session();
                        self.notice("当前微信会话已切换，原建议已过期并已清空；请重新点击生成。");
                        return;
                    }
                    match serde_json::from_value::<AgentOutcome>(outcome_value.clone()) {
                        Ok(outcome) => {
                            let active_lines: Vec<String> = result
                                .get("active_lines")
                                .and_then(Value::as_array)
                                .map(|items| {
                                    items
                                        .iter()
                                        .filter_map(Value::as_str)
                                        .map(str::to_string)
                                        .collect()
                                })
                                .unwrap_or_else(|| self.current_lines.clone());
                            // 记录本次生成草稿（隔离保存，不进入案例检索）；返回 draft_id 供填入/实际发送观察关联。
                            let suggestions: Vec<(String, String)> = match &outcome {
                                AgentOutcome::CopilotCard { suggestions, .. } => suggestions
                                    .iter()
                                    .map(|s| (s.label.clone(), s.reply_text.clone()))
                                    .collect(),
                                AgentOutcome::DirectReply { text } => {
                                    vec![("回复 1".to_string(), text.clone())]
                                }
                            };
                            let workspace = active_copilot_workspace(&self.state_dir);
                            let account =
                                learning_account(&self.state_dir, &self.config.account_id);
                            let contact_key = learning_contact_key(
                                &self.runtime.store,
                                &self.state_dir,
                                "wechat",
                                &account,
                                active_recipient,
                            )
                            .await;
                            let draft_id = learning::record_draft(
                                &self.runtime.store,
                                &workspace,
                                &account,
                                &contact_key,
                                active_recipient,
                                &active_lines.join("\n"),
                                suggestions.clone(),
                            )
                            .await
                            .ok()
                            .flatten();
                            self.last_draft_id = draft_id;
                            self.last_suggestion_texts =
                                suggestions.into_iter().map(|(_, text)| text).collect();
                            self.generated_for = Some((active_recipient.to_string(), active_lines));
                            let card = card_from_outcome(&recipient, &self.account_label, &outcome);
                            self.cached.next_steps =
                                card.get("next_steps").cloned().unwrap_or_else(|| json!([]));
                            self.cached.suggestions = card
                                .get("suggestions")
                                .cloned()
                                .unwrap_or_else(|| json!([]));
                            self.send(card);
                        }
                        Err(error) => {
                            tracing::warn!(error = %error, "copilot_outcome_parse_failed");
                            self.notice(&format!("销售助手返回数据无法解析：{error}"));
                        }
                    }
                } else if result.get("status").and_then(Value::as_str) == Some("filled") {
                    if is_fill {
                        let store = self.runtime.store.clone();
                        if let (Some(draft_id), Some(text)) =
                            (self.last_draft_id.clone(), fill_text.clone())
                        {
                            let _ = learning::record_fill(&store, &draft_id, &text).await;
                            let account =
                                learning_account(&self.state_dir, &self.config.account_id);
                            // 首版群聊不参加个人销售学习；只记录草稿与填入，不观察/沉淀样本。
                            if !learning::history_contact_is_group(
                                &self.state_dir,
                                &account,
                                &recipient,
                            ) {
                                let baseline_lines = self
                                    .generated_for
                                    .as_ref()
                                    .map(|(_, lines)| lines.clone())
                                    .unwrap_or_else(|| self.current_lines.clone());
                                self.pending_send = Some(PendingSend {
                                    draft_id,
                                    recipient: recipient.clone(),
                                    filled_text: text,
                                    baseline_lines,
                                    filled_at: now_secs() as i64,
                                });
                            }
                            self.last_draft_id = None;
                        }
                        self.notice("已把话术填入微信输入框（未自动发送），请人工核对后按回车发出。仅填入不计为已确认或已发送；确认发出后才会把真人改稿用于学习。");
                    }
                } else {
                    let notice = format!("已完成：{result}");
                    self.notice(&notice);
                }
                self.send_usage().await;
            }
            Err(error) => {
                tracing::warn!(error = %error, "copilot_panel_event_failed");
                let message = format!("{error:#}");
                // 会话错配/标题缺失/草稿过期属于会话级失败：立即清空旧建议与旧正文，避免误填旧内容。
                if message.contains("会话") || message.contains("联系人") {
                    self.clear_stale_session();
                }
                self.notice(&format!("处理失败：{message}"));
            }
        }
    }
}

// The gateway account is not the logged-in WeChat account. A new bridge is
// created on account switches. Only pass a preference key to the UI.
fn panel_account_key(state_dir: &Path) -> String {
    let login = crate::core::wechat_account::effective_account_id(state_dir, "");
    if login.trim().is_empty() {
        return String::new();
    }
    crate::core::brain_profiles::sha256(login.as_bytes())
}

fn account_nickname_file(state_dir: &Path) -> PathBuf {
    state_dir.join("wechat-nickname.json")
}

fn read_cached_nickname(state_dir: &Path, account_id: &str) -> Option<String> {
    let account_id = account_id.trim();
    if account_id.is_empty() {
        return None;
    }
    let raw = fs::read_to_string(account_nickname_file(state_dir)).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    let nickname = value["nickname"].as_str()?.trim();
    (value["account_id"].as_str() == Some(account_id)
        && !nickname.is_empty()
        && nickname.chars().count() <= 64)
        .then(|| nickname.to_string())
}

fn write_cached_nickname(state_dir: &Path, account_id: &str, nickname: &str) -> Result<()> {
    crate::core::state::write_private(
        &account_nickname_file(state_dir),
        &json!({
            "account_id": account_id,
            "nickname": nickname,
            "updated_at": now_secs()
        }),
    )
}

/// 面板标题下的当前微信名称：优先用本账号缓存过的真实昵称；没有缓存时读取一次
/// 微信自己的资料卡并缓存，读取失败才回退占位文案。
async fn resolve_account_label(state_dir: &Path, account_id: &str) -> String {
    let account_id = account_id.trim();
    if let Some(nickname) = read_cached_nickname(state_dir, account_id) {
        return nickname;
    }
    if account_id.is_empty() {
        return "当前微信".to_owned();
    }
    match crate::wechat::detect_logged_in_nickname().await {
        Ok(nickname) => {
            if let Err(error) = write_cached_nickname(state_dir, account_id, &nickname) {
                tracing::warn!(error = %error, "copilot_nickname_cache_failed");
            }
            nickname
        }
        Err(error) => {
            tracing::warn!(error = %error, "copilot_account_nickname_unavailable");
            "当前微信".to_owned()
        }
    }
}

/// 启动销售助手面板桥接；随 serve-core 的停止标记退出，并清理面板子进程。
pub async fn run_copilot_bridge(
    config: BotConfig,
    gateway_db: PathBuf,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    let state_dir = config.state_dir.clone();
    let panel_binary = resolve_panel_binary(&config)
        .context("未找到 wechat_copilot 面板二进制（请先运行 scripts/build.sh 或部署脚本）")?;
    let runtime = Arc::new(build_copilot_runtime(&config, &gateway_db)?);

    let mut command = Command::new(&panel_binary);
    command.env("WBOT_LOGIN_KEY", panel_account_key(&state_dir));
    command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let mut child = command
        .spawn()
        .with_context(|| format!("启动销售助手面板失败: {}", panel_binary.display()))?;
    let panel_pid = child.id();
    tracing::info!(path = %panel_binary.display(), pid = ?panel_pid, "copilot_panel_started");
    let stdin = child.stdin.take().context("面板 stdin 不可用")?;
    let stdout = child.stdout.take().context("面板 stdout 不可用")?;
    let stderr = child.stderr.take().context("面板 stderr 不可用")?;

    let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
    let writer = tokio::spawn(async move {
        let mut stdin = stdin;
        while let Some(command) = rx.recv().await {
            let Ok(line) = serde_json::to_string(&command) else {
                continue;
            };
            if stdin.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if stdin.write_all(b"\n").await.is_err() {
                break;
            }
            if stdin.flush().await.is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            tracing::warn!(target: "copilot_panel", "{line}");
        }
    });

    let synced_roots = sync_agent_knowledge(&config, &runtime.store).await;
    tracing::info!(roots = ?synced_roots, "copilot_knowledge_ready");
    let login = crate::core::wechat_account::effective_account_id(&state_dir, &config.account_id);
    let account_label = resolve_account_label(&state_dir, &login).await;
    let mut session = BridgeSession {
        runtime,
        config,
        account_label,
        tx,
        state_dir: state_dir.clone(),
        panel_pid,
        current_recipient: String::new(),
        current_lines: Vec::new(),
        cached: CachedCard::default(),
        generated_for: None,
        session_invalid: false,
        last_draft_id: None,
        last_suggestion_texts: Vec::new(),
        pending_send: None,
    };
    session.write_state(true, None);

    let mut poll = tokio::time::interval(std::time::Duration::from_millis(2000));
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut stop_tick = tokio::time::interval(std::time::Duration::from_millis(200));
    let mut knowledge_tick = tokio::time::interval(std::time::Duration::from_secs(20));
    knowledge_tick.tick().await;
    let mut stdout_lines = BufReader::new(stdout).lines();
    let mut last_window = None;
    let mut last_probe_error: Option<String> = None;
    let shutdown_reason: String;
    loop {
        tokio::select! {
            _ = stop_tick.tick() => {
                if stop.load(Ordering::SeqCst) {
                    shutdown_reason = "core_stop".to_string();
                    break;
                }
            }
            _ = poll.tick() => {
                match tokio::time::timeout(
                    std::time::Duration::from_secs(10),
                    session.probe(&mut last_window),
                ).await {
                    Ok(Ok(())) => {
                        last_probe_error = None;
                        session.write_state(true, None);
                    }
                    Ok(Err(error)) => {
                        let message = format!("{error:#}");
                        if last_probe_error.as_deref() != Some(message.as_str()) {
                            tracing::warn!(error = %message, "copilot_probe_failed");
                            last_probe_error = Some(message.clone());
                        }
                        session.write_state(true, Some(&message));
                    }
                    Err(_) => {
                        let message = "探测微信活动会话超时".to_string();
                        if last_probe_error.as_deref() != Some(message.as_str()) {
                            tracing::warn!("{message}");
                            last_probe_error = Some(message.clone());
                        }
                        session.write_state(true, Some(&message));
                    }
                }
            }
            _ = knowledge_tick.tick() => {
                session.refresh_knowledge().await;
            }
            line = stdout_lines.next_line() => {
                match line {
                    Ok(Some(line)) => {
                        if !line.trim().is_empty() {
                            session.handle_event(&line).await;
                        }
                    }
                    Ok(None) => {
                        shutdown_reason = "panel_closed".to_string();
                        break;
                    }
                    Err(error) => {
                        shutdown_reason = format!("panel_read_error: {error}");
                        break;
                    }
                }
            }
        }
    }
    tracing::info!(reason = %shutdown_reason, "copilot_panel_stopped");
    drop(session);
    writer.abort();
    let _ = child.kill().await;
    let _ = child.wait().await;
    let _ = crate::core::state::write_private(
        &state_dir.join("copilot-panel.json"),
        &json!({
            "running": false,
            "pid": std::process::id(),
            "panel_pid": panel_pid,
            "reason": shutdown_reason,
            "updated_at": now_secs(),
        }),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foundation::{DraftSuggestion, NextStepItem, TaskResult};

    #[test]
    fn panel_names_are_scoped_to_the_login_not_gateway_or_recipient() {
        let dir = std::env::temp_dir().join(format!("panel-login-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        assert!(panel_account_key(&dir).is_empty());
        crate::core::wechat_account::record_current_account(&dir, "first-login", 1.0).unwrap();
        let first = panel_account_key(&dir);
        assert_eq!(first.len(), 64);
        crate::core::wechat_account::record_current_account(&dir, "second-login", 2.0).unwrap();
        assert_ne!(first, panel_account_key(&dir));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cached_nickname_is_scoped_to_the_login() {
        let dir = std::env::temp_dir().join(format!("panel-nick-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        assert!(read_cached_nickname(&dir, "first-login").is_none());
        write_cached_nickname(&dir, "first-login", "爱咖啡").unwrap();
        assert_eq!(
            read_cached_nickname(&dir, "first-login").as_deref(),
            Some("爱咖啡")
        );
        assert!(read_cached_nickname(&dir, "second-login").is_none());
        assert!(read_cached_nickname(&dir, "").is_none());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn outcome_maps_to_panel_card_command() {
        let outcome = AgentOutcome::CopilotCard {
            next_steps: vec![NextStepItem {
                summary: "先确认库存再报价".into(),
                message_ref: Some("#1".into()),
            }],
            suggestions: vec![DraftSuggestion {
                label: "回复 1".into(),
                scenario: Some("客户询价".into()),
                reply_text: "这款目前有现货，我今天确认后回复您。".into(),
                risk_warning: Some("注意承诺词".into()),
            }],
            task_result: Some(TaskResult {
                summary: "已导出报价单".into(),
                artifacts: vec!["/tmp/报价单.csv".into()],
            }),
        };
        let card = card_from_outcome("示例联系人甲", "工作号 · 销售助手模式", &outcome);
        assert_eq!(card["type"], "card");
        assert_eq!(card["recipient"], "示例联系人甲");
        assert_eq!(card["next_steps"][0]["summary"], "先确认库存再报价");
        assert_eq!(card["next_steps"][0]["message_ref"], "#1");
        assert_eq!(
            card["suggestions"][0]["reply_text"],
            "这款目前有现货，我今天确认后回复您。"
        );
        assert_eq!(card["suggestions"][0]["risk_warning"], "注意承诺词");
        assert!(
            card["task_summary"]
                .as_str()
                .unwrap()
                .contains("报价单.csv")
        );
    }

    #[test]
    fn direct_reply_is_presented_as_single_draft() {
        let outcome = AgentOutcome::DirectReply {
            text: "好的，马上为您处理。".into(),
        };
        let card = card_from_outcome("客户乙", "label", &outcome);
        assert_eq!(card["suggestions"][0]["reply_text"], "好的，马上为您处理。");
        assert!(card["next_steps"].as_array().unwrap().is_empty());
    }

    #[test]
    fn panel_events_parse_into_runtime_events() {
        match parse_panel_event(
            r#"{"event":"quick_action","recipient":"客户甲","action":"suggest"}"#,
        )
        .unwrap()
        {
            PanelInboundEvent::QuickAction { recipient, action } => {
                assert_eq!(recipient, "客户甲");
                assert_eq!(action, "suggest");
            }
            other => panic!("unexpected event: {other:?}"),
        }
        match parse_panel_event(
            r#"{"event":"custom_task","recipient":"客户甲","text":"把订单做成表格"}"#,
        )
        .unwrap()
        {
            PanelInboundEvent::CustomTask { recipient, text } => {
                assert_eq!(recipient, "客户甲");
                assert_eq!(text, "把订单做成表格");
            }
            other => panic!("unexpected event: {other:?}"),
        }
        match parse_panel_event(r#"{"event":"fill_wechat","recipient":"客户甲","text":"您好"}"#)
            .unwrap()
        {
            PanelInboundEvent::FillWechat {
                recipient, text, ..
            } => {
                assert_eq!(recipient, "客户甲");
                assert_eq!(text, "您好");
            }
            other => panic!("unexpected event: {other:?}"),
        }
        assert!(parse_panel_event(r#"{"event":"custom_task","text":"  "}"#).is_err());
        assert!(parse_panel_event(r#"{"event":"unknown"}"#).is_err());
    }

    #[test]
    fn model_content_parses_tool_calls_and_outcome() {
        let (calls, outcome) = parse_brain_content(
            r#"{"tool_calls":[{"name":"search_knowledge","arguments":{"query":"报价"}}]}"#,
        )
        .unwrap();
        assert!(outcome.is_none());
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "search_knowledge");
        assert_eq!(calls[0].arguments["query"], "报价");

        let (calls, outcome) = parse_brain_content(
            r#"{"outcome":{"kind":"copilot_card","next_steps":[],"suggestions":[{"label":"回复 1","reply_text":"您好"}]}}"#,
        )
        .unwrap();
        assert!(calls.is_empty());
        match outcome.unwrap() {
            AgentOutcome::CopilotCard { suggestions, .. } => {
                assert_eq!(suggestions[0].reply_text, "您好");
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        assert!(parse_brain_content("not json").is_err());
    }

    #[test]
    fn completion_response_extracts_usage_and_step() {
        let fenced = format!(
            "{f}json\n{{\"outcome\":{{\"kind\":\"copilot_card\",\"next_steps\":[],\"suggestions\":[{{\"label\":\"回复 1\",\"reply_text\":\"好的\"}}]}}}}\n{f}",
            f = "\u{60}\u{60}\u{60}"
        );
        let response = json!({
            "choices": [{"message": {"content": fenced}}],
            "usage": {"prompt_tokens": 321, "completion_tokens": 45}
        });
        let step = parse_completion_response(&response).unwrap();
        assert_eq!(step.input_tokens, 321);
        assert_eq!(step.output_tokens, 45);
        assert!(step.tool_calls.is_empty());
        assert!(step.outcome.is_some());
    }
}

#[cfg(test)]
mod learning_observation_tests {
    use super::{bigram_similarity, compact_text};

    #[test]
    fn sent_text_matching_tolerates_whitespace_and_small_edits() {
        let filled = "好的，那就按600个给您登记：LX843 14.5元/个，合计8700元。";
        assert_eq!(
            compact_text("好的，那就按600个给您登记：LX843 14.5元/个，合计8700元。"),
            compact_text(filled)
        );
        let same = compact_text("好的，那就按 600 个给您登记：\nLX843 14.5元/个，合计8700元。");
        assert_eq!(same, compact_text(filled));
        let edited = "好的，那就按600个给您登记：LX843 14.5元/个，合计8700元。麻烦把收货地址发我，我马上安排。";
        let similarity = bigram_similarity(&compact_text(filled), &compact_text(edited));
        assert!(similarity >= 0.35, "edited similarity {similarity}");
        let unrelated = "在吗？我刚刚看到消息，想再确认一下有没有其他颜色";
        let similarity = bigram_similarity(&compact_text(filled), &compact_text(unrelated));
        assert!(similarity < 0.35, "unrelated similarity {similarity}");
    }
}
