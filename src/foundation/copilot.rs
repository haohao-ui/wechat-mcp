//! 销售助手运行时编排器与受控工具环：
//! 串联连接器探测、知识检索插件、有限步受控工具调用、仅填充发送与在线反馈闭环。

use std::{
    fs,
    future::Future,
    io::Write,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{accounts::AccountKey, brain::Turn, storage::Store};

use super::{
    AgentOutcome, ExecutionMode, ToolContext,
    connector::{ConnectorAction, ConnectorRegistry},
    knowledge::{DailyTokenUsage, record_pending_fill_case, record_token_usage},
    plugin::PluginHost,
    tools::{AgentTool, ToolFuture, ToolRegistry, ToolSafetyLevel, ToolSpec},
};

const MAX_TOOL_ROUNDS: usize = 4;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCallRequest {
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CopilotBrainStep {
    pub input_tokens: i64,
    pub output_tokens: i64,
    #[serde(default)]
    pub tool_calls: Vec<ToolCallRequest>,
    pub outcome: Option<AgentOutcome>,
}

pub type CopilotBrainFn = Arc<
    dyn Fn(
            Turn,
            Vec<ToolSpec>,
            Vec<Value>,
        ) -> Pin<Box<dyn Future<Output = Result<CopilotBrainStep>> + Send>>
        + Send
        + Sync,
>;

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum PanelInboundEvent {
    FillWechat {
        recipient: String,
        text: String,
        #[serde(default)]
        customer_prompt: String,
    },
    QuickAction {
        recipient: String,
        action: String,
    },
    CustomTask {
        recipient: String,
        text: String,
    },
}

/// 导出订单/报价单 CSV 表格工具（仅限 Copilot 模式，限定在安全导出目录）
pub struct ExportOrderTableTool {
    spec: ToolSpec,
    export_root: PathBuf,
    resolver: Option<Arc<dyn Fn() -> PathBuf + Send + Sync>>,
}

impl ExportOrderTableTool {
    pub fn new(export_root: PathBuf) -> Self {
        Self {
            resolver: None,
            spec: ToolSpec {
                name: "export_order_table".into(),
                description: "将客户订单或报价信息导出为本地 CSV 表格文件（可用 Excel 打开）"
                    .into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "filename": { "type": "string" },
                        "headers": { "type": "array", "items": { "type": "string" } },
                        "rows": { "type": "array", "items": { "type": "array", "items": { "type": "string" } } }
                    },
                    "required": ["filename", "headers", "rows"]
                }),
                safety: ToolSafetyLevel::WorkspaceWrite,
                allowed_modes: vec![ExecutionMode::Copilot],
            },
            export_root,
        }
    }

    /// 每次导出时解析当前绑定智能体的可写输出目录。
    pub fn with_resolver(resolver: Arc<dyn Fn() -> PathBuf + Send + Sync>) -> Self {
        Self {
            resolver: Some(resolver),
            spec: ToolSpec {
                name: "export_order_table".into(),
                description: "将客户订单或报价信息导出为本地 CSV 表格文件（可用 Excel 打开）"
                    .into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "filename": { "type": "string" },
                        "headers": { "type": "array", "items": { "type": "string" } },
                        "rows": { "type": "array", "items": { "type": "array", "items": { "type": "string" } } }
                    },
                    "required": ["filename", "headers", "rows"]
                }),
                safety: ToolSafetyLevel::WorkspaceWrite,
                allowed_modes: vec![ExecutionMode::Copilot],
            },
            export_root: PathBuf::new(),
        }
    }

    fn target_root(&self) -> PathBuf {
        match &self.resolver {
            Some(resolve) => resolve(),
            None => self.export_root.clone(),
        }
    }
}

fn sanitize_csv_filename(raw: &str) -> Result<String> {
    let name = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim();
    if name.is_empty() || name.contains('/') || name.contains('\\') || name == "." || name == ".." {
        bail!("非法导出文件名");
    }
    let clean: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric()
                || matches!(c, '_' | '-' | '.')
                || ('\u{4E00}'..='\u{9FFF}').contains(&c)
            {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.ends_with(".csv") {
        Ok(clean)
    } else {
        Ok(format!("{clean}.csv"))
    }
}

fn csv_escape(cell: &str) -> String {
    if cell.contains(',') || cell.contains('"') || cell.contains('\n') {
        format!("\"{}\"", cell.replace('"', "\"\""))
    } else {
        cell.to_string()
    }
}

impl AgentTool for ExportOrderTableTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn execute<'a>(&'a self, _ctx: &'a ToolContext, args: Value) -> ToolFuture<'a> {
        Box::pin(async move {
            let filename = args
                .get("filename")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("缺少 filename"))?;
            let safe_name = sanitize_csv_filename(filename)?;
            let headers = args
                .get("headers")
                .and_then(Value::as_array)
                .ok_or_else(|| anyhow::anyhow!("缺少 headers"))?;
            let rows = args
                .get("rows")
                .and_then(Value::as_array)
                .ok_or_else(|| anyhow::anyhow!("缺少 rows"))?;

            let export_root = self.target_root();
            if export_root.as_os_str().is_empty() {
                bail!("未配置导出目录");
            }
            fs::create_dir_all(&export_root)?;

            let mut lines = Vec::new();
            let header_line: Vec<String> = headers
                .iter()
                .map(|v| csv_escape(v.as_str().unwrap_or_default()))
                .collect();
            lines.push(header_line.join(","));

            for row in rows {
                let cells = row
                    .as_array()
                    .ok_or_else(|| anyhow::anyhow!("rows 元素必须是数组"))?;
                let line: Vec<String> = cells
                    .iter()
                    .map(|v| csv_escape(v.as_str().unwrap_or_default()))
                    .collect();
                lines.push(line.join(","));
            }

            // 写入 UTF-8 BOM，确保 macOS / Windows Excel 打开中文不乱码
            let mut content = Vec::from(b"\xEF\xBB\xBF".as_slice());
            content.extend_from_slice(lines.join("\n").as_bytes());

            // 不覆盖已有文件：同名导出自动另存为 name-2.csv、name-3.csv…，并返回实际路径。
            let (stem, ext) = match safe_name.rsplit_once('.') {
                Some((stem, ext)) if !stem.is_empty() => (stem.to_string(), ext.to_string()),
                _ => (safe_name.clone(), "csv".to_string()),
            };
            let mut attempt: u32 = 1;
            let out_path = loop {
                let candidate = if attempt == 1 {
                    safe_name.clone()
                } else {
                    format!("{stem}-{attempt}.{ext}")
                };
                let path = export_root.join(&candidate);
                match fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
                {
                    Ok(mut file) => {
                        file.write_all(&content)?;
                        file.flush().ok();
                        break path;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                        attempt += 1;
                        if attempt > 9999 {
                            bail!("同名导出文件过多，请更换文件名后重试");
                        }
                    }
                    Err(error) => return Err(error.into()),
                }
            };

            Ok(json!({
                "path": out_path.to_string_lossy(),
                "row_count": rows.len()
            }))
        })
    }
}

/// 一次请求实际观测到的活动会话快照，用于生成结果与请求/填入前的一致性校验。
#[derive(Debug, Clone, Default)]
pub struct ActiveChatSnapshot {
    pub recipient: String,
    pub lines: Vec<String>,
}

fn normalize_chat_text(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// 销售助手运行时：统一协调连接器、共享工具、插件与大模型受控工具环
pub struct CopilotRuntime {
    pub store: Arc<Store>,
    pub connectors: Arc<ConnectorRegistry>,
    pub tools: Arc<ToolRegistry>,
    pub plugins: Arc<PluginHost>,
    pub brain: CopilotBrainFn,
}

impl CopilotRuntime {
    /// 读取当前活动会话，并校验标题存在；标题缺失或与请求联系人不一致时必须中止。
    pub async fn inspect_active(&self, ctx: &ToolContext) -> Result<ActiveChatSnapshot> {
        let key = AccountKey {
            platform: ctx.platform.clone(),
            account_id: ctx.account_id.clone(),
        };
        let connector = self.connectors.get(&key)?;
        let active = connector
            .perform(ConnectorAction::InspectActiveChat)
            .await?;
        let data = active.get("data").cloned().unwrap_or(active);
        let recipient = data
            .get("recipient")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        if recipient.is_empty() {
            bail!(
                "当前微信会话标题缺失，无法确认收件人，已中止本次操作并清空旧建议；请重新打开聊天窗口后再试。"
            );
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
        Ok(ActiveChatSnapshot { recipient, lines })
    }

    pub async fn run_turn(
        &self,
        ctx: &ToolContext,
        user_directive: &str,
        usage_date: &str,
    ) -> Result<(AgentOutcome, DailyTokenUsage, ActiveChatSnapshot)> {
        if ctx.mode != ExecutionMode::Copilot {
            bail!("CopilotRuntime 仅可在销售助手模式下运行");
        }

        let snapshot = self.inspect_active(ctx).await?;
        if let Some(expected) = ctx
            .active_recipient
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            if expected != snapshot.recipient {
                bail!(
                    "当前微信会话已切换为「{}」，与请求的联系人「{}」不一致，已中止生成并清空旧建议；请在当前会话重新点击。",
                    snapshot.recipient,
                    expected
                );
            }
        }
        let visible_lines: Vec<String> = snapshot.lines.clone();

        let prompt_text = if user_directive.trim().is_empty() {
            visible_lines.join("\n")
        } else {
            format!(
                "{}\n[助手指令] {}",
                visible_lines.join("\n"),
                user_directive
            )
        };

        let mut turn = Turn {
            turn_id: format!("copilot-{}", crate::storage::new_id()),
            account_id: ctx.account_id.clone(),
            contact: crate::brain::ContactInfo {
                name: snapshot.recipient.clone(),
                kind: "private".into(),
            },
            text: prompt_text,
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

        turn = self.plugins.run_before_turn(ctx, turn).await?;

        let available_tools = self.tools.list_for_mode(ExecutionMode::Copilot);
        let mut tool_history: Vec<Value> = Vec::new();
        let mut total_in = 0i64;
        let mut total_out = 0i64;
        let mut final_outcome: Option<AgentOutcome> = None;

        for _round in 0..MAX_TOOL_ROUNDS {
            let step =
                (self.brain)(turn.clone(), available_tools.clone(), tool_history.clone()).await?;
            total_in += step.input_tokens.max(0);
            total_out += step.output_tokens.max(0);

            if let Some(outcome) = step.outcome {
                final_outcome = Some(outcome);
                break;
            }
            if step.tool_calls.is_empty() {
                break;
            }
            for call in step.tool_calls {
                let result = self
                    .tools
                    .execute(ctx, &call.name, call.arguments.clone())
                    .await
                    .unwrap_or_else(|e| json!({ "error": format!("{e:#}") }));
                tool_history.push(json!({
                    "tool": call.name,
                    "arguments": call.arguments,
                    "result": result,
                }));
            }
        }

        let outcome =
            final_outcome.ok_or_else(|| anyhow::anyhow!("销售助手未在限定步数内产出结构化结果"))?;
        // 渲染前再次核对同一账号与会话：生成期间会话切换或正文变化时，丢弃过期结果，避免旧建议出现在新会话。
        let after = self.inspect_active(ctx).await?;
        if after.recipient != snapshot.recipient {
            bail!(
                "当前微信会话已切换为「{}」，原请求「{}」生成期间会话已变化，已中止并丢弃旧建议；请在当前会话重新点击。",
                after.recipient,
                snapshot.recipient
            );
        }
        if normalize_chat_text(&after.lines.join("\n"))
            != normalize_chat_text(&snapshot.lines.join("\n"))
        {
            bail!("当前微信会话内容在生成期间发生变化，原建议已过期并已丢弃；请重新点击生成。");
        }
        let checked = self.plugins.run_after_outcome(ctx, outcome).await?;
        let usage = record_token_usage(
            &self.store,
            &ctx.workspace_id,
            usage_date,
            total_in,
            total_out,
        )
        .await?;
        Ok((checked, usage, snapshot))
    }

    /// 处理侧边栏发来的交互事件：请求、识别结果、填入前都核对同一账号与会话。
    pub async fn handle_panel_event(
        &self,
        ctx: &ToolContext,
        event: PanelInboundEvent,
        usage_date: &str,
    ) -> Result<Value> {
        let key = AccountKey {
            platform: ctx.platform.clone(),
            account_id: ctx.account_id.clone(),
        };
        let connector = self.connectors.get(&key)?;

        let event_recipient = match &event {
            PanelInboundEvent::FillWechat { recipient, .. }
            | PanelInboundEvent::QuickAction { recipient, .. }
            | PanelInboundEvent::CustomTask { recipient, .. } => recipient.trim().to_string(),
        };
        if event_recipient.is_empty() {
            bail!("面板请求缺少当前会话联系人，已中止并清空旧建议；请重新打开微信聊天后再试。");
        }
        if let Some(expected) = ctx
            .active_recipient
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            if expected != event_recipient {
                bail!(
                    "面板请求的联系人「{}」与当前上下文「{}」不一致，已中止并清空旧建议。",
                    event_recipient,
                    expected
                );
            }
        }
        let active = self.inspect_active(ctx).await?;
        if active.recipient != event_recipient {
            bail!(
                "当前微信会话已切换为「{}」，与面板请求的「{}」不一致，已中止并清空旧建议；请在当前会话重新点击。",
                active.recipient,
                event_recipient
            );
        }

        match event {
            PanelInboundEvent::FillWechat {
                recipient: _,
                text,
                customer_prompt,
            } => {
                // 过期草稿保护：生成建议时的会话正文必须仍与当前会话一致，否则不得写入输入框。
                if !customer_prompt.trim().is_empty() {
                    let prompt_text = normalize_chat_text(&customer_prompt);
                    let active_text = normalize_chat_text(&active.lines.join("\n"));
                    if prompt_text != active_text {
                        bail!(
                            "当前微信会话内容已变化，原建议已过期；已中止填入并保留原输入框，请重新生成建议后再试。"
                        );
                    }
                }
                let res = connector
                    .perform(ConnectorAction::FillInputOnly {
                        recipient: active.recipient.clone(),
                        message: text.clone(),
                    })
                    .await?;
                // 仅填入输入框不等于人工确认发送：记录为“待确认草稿”，限定到当前联系人，不标记为人类确认。
                let case_id = record_pending_fill_case(
                    &self.store,
                    &ctx.workspace_id,
                    "销售助手草稿",
                    &customer_prompt,
                    &text,
                    &active.recipient,
                )
                .await?;
                Ok(json!({
                    "status": "filled",
                    "connector_result": res,
                    "learned_case_id": case_id,
                    "pending_confirmation": true,
                }))
            }
            PanelInboundEvent::QuickAction {
                recipient: _,
                action,
            } => {
                let mut sub_ctx = ctx.clone();
                sub_ctx.active_recipient = Some(active.recipient.clone());
                let directive = match action.as_str() {
                    "summarize" => "请总结当前对话重点与待跟进事项",
                    "extract_order" => "请从对话中提取订单/报价要素",
                    _ => "请结合知识库与历史风格给出最佳回复建议",
                };
                let (outcome, usage, snapshot) =
                    self.run_turn(&sub_ctx, directive, usage_date).await?;
                Ok(json!({
                    "outcome": outcome,
                    "usage": usage,
                    "active_recipient": snapshot.recipient,
                    "active_lines": snapshot.lines,
                }))
            }
            PanelInboundEvent::CustomTask { recipient: _, text } => {
                let mut sub_ctx = ctx.clone();
                sub_ctx.active_recipient = Some(active.recipient.clone());
                let (outcome, usage, snapshot) = self.run_turn(&sub_ctx, &text, usage_date).await?;
                Ok(json!({
                    "outcome": outcome,
                    "usage": usage,
                    "active_recipient": snapshot.recipient,
                    "active_lines": snapshot.lines,
                }))
            }
        }
    }
}
