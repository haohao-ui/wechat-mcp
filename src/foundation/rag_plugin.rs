//! 共享知识检索与风险护栏插件：
//! 挂载到 PluginHost，同时服务于全自动化模式与销售助手模式。

use std::{path::PathBuf, sync::Arc};

use anyhow::{Result, bail};
use serde_json::{Value, json};

use crate::{brain::Turn, storage::Store};

use super::{
    AgentOutcome, DraftSuggestion, ExecutionMode, ToolContext,
    knowledge::{
        get_style_profile, list_customer_memories, search_dialogue_cases_for_contact,
        search_knowledge_for_contact, upsert_customer_memory,
    },
    plugin::{AgentPlugin, PluginFuture, PluginMetadata},
    tools::{AgentTool, ToolFuture, ToolRegistry, ToolSafetyLevel, ToolSpec},
};

const PROMISE_KEYWORDS: &[&str] = &["今天", "一定", "保证", "绝对", "免费", "全额退款", "马上发"];

pub struct KnowledgeRagPlugin {
    meta: PluginMetadata,
    store: Arc<Store>,
    state_dir: Option<PathBuf>,
}

impl KnowledgeRagPlugin {
    pub fn new(store: Arc<Store>) -> Self {
        Self {
            meta: PluginMetadata {
                id: "shared-knowledge-rag".into(),
                version: "0.1.0".into(),
                description: "共享业务知识检索、真实案例学习、客户记忆与红线风险提示插件".into(),
            },
            store,
            state_dir: None,
        }
    }

    /// 提供宿主 state_dir 以便把面板会话名解析为稳定好友 ID 后再做授权校验。
    pub fn with_state_dir(mut self, state_dir: impl Into<PathBuf>) -> Self {
        self.state_dir = Some(state_dir.into());
        self
    }
}

fn promise_warning(text: &str) -> Option<String> {
    PROMISE_KEYWORDS
        .iter()
        .find(|kw| text.contains(*kw))
        .map(|hit| format!("注意：回复中包含「{hit}」类承诺表述，发送前请确认业务实际可执行。"))
}

impl AgentPlugin for KnowledgeRagPlugin {
    fn metadata(&self) -> &PluginMetadata {
        &self.meta
    }

    fn register_tools(&self, registry: &mut ToolRegistry) -> Result<()> {
        registry.register(Arc::new(SearchKnowledgeTool::new(
            self.store.clone(),
            self.state_dir.clone(),
        )))?;
        registry.register(Arc::new(SearchCasesTool::new(
            self.store.clone(),
            self.state_dir.clone(),
        )))?;
        registry.register(Arc::new(SaveMemoryTool::new(self.store.clone())))?;
        Ok(())
    }

    fn before_turn<'a>(&'a self, ctx: &'a ToolContext, mut turn: Turn) -> PluginFuture<'a, Turn> {
        Box::pin(async move {
            if let Some(profile) = get_style_profile(&self.store, &ctx.workspace_id).await? {
                turn.notes.push(json!({
                    "kind": "style_profile",
                    "industry": profile.industry,
                    "style_guide": profile.style_guide,
                    "terminology": profile.terminology,
                }));
            }

            let recipient = ctx
                .active_recipient
                .as_deref()
                .unwrap_or(&turn.contact.name);
            // 首版群聊不读取个人销售画像与好友案例；已有群聊仍按原有 @ 等规则处理。
            let personal = self.state_dir.as_deref().and_then(|root| {
                crate::core::friend_memory::copilot_entries(root, &ctx.workspace_id, recipient)
            });
            let unknown = self
                .state_dir
                .as_deref()
                .is_some_and(|root| root.join("brain-bindings.json").exists())
                && personal.is_none();
            let is_group = unknown
                || recipient.trim().is_empty()
                || self.state_dir.as_deref().is_some_and(|state_dir| {
                    super::learning::history_contact_is_group(state_dir, &ctx.account_id, recipient)
                });

            // 已发布、人工确认的销售学习画像；未确认/停用/无发布版本/群聊不注入。
            if !is_group
                && let Some(note) =
                    super::learning::learning_note(&self.store, &ctx.workspace_id).await?
            {
                tracing::info!(
                    profile_version = note["profile_version"].as_i64().unwrap_or(0),
                    items = note["items"]
                        .as_array()
                        .map(|items| items.len())
                        .unwrap_or(0),
                    "copilot_learning_profile_injected"
                );
                turn.notes.push(note);
            }

            if !is_group
                && let Some(entries) = personal
                && !entries.is_empty()
            {
                turn.notes.push(json!({"kind":"friend_memory","items":entries,"contract":"仅限本次私聊。好友要求优先于通用表达习惯，不可改变授权、事实或安全规则。"}));
            }
            let customer_key = ctx
                .active_recipient
                .as_deref()
                .unwrap_or(&turn.contact.name);
            if !is_group && !customer_key.trim().is_empty() {
                let memories = list_customer_memories(
                    &self.store,
                    &ctx.platform,
                    &ctx.account_id,
                    customer_key,
                )
                .await?;
                if !memories.is_empty() {
                    turn.notes.push(json!({
                        "kind": "customer_memories",
                        "items": memories,
                    }));
                }
            }

            let query = turn.text.trim();
            if !query.is_empty() {
                let docs = search_knowledge_for_contact(
                    &self.store,
                    &ctx.workspace_id,
                    &ctx.platform,
                    &ctx.account_id,
                    recipient,
                    self.state_dir.as_deref(),
                    query,
                    5,
                )
                .await?;
                if !docs.is_empty() {
                    turn.notes.push(json!({
                        "kind": "business_knowledge",
                        "priority": "strict_truth_over_cases",
                        "items": docs,
                    }));
                }

                let cases = if is_group {
                    Vec::new()
                } else {
                    search_dialogue_cases_for_contact(
                        &self.store,
                        &ctx.workspace_id,
                        &ctx.platform,
                        &ctx.account_id,
                        recipient,
                        self.state_dir.as_deref(),
                        query,
                        3,
                    )
                    .await?
                };
                if !cases.is_empty() {
                    turn.notes.push(json!({
                        "kind": "human_dialogue_cases",
                        "priority": "tone_and_strategy_reference",
                        "items": cases,
                    }));
                }
            }

            Ok(turn)
        })
    }

    fn after_outcome<'a>(
        &'a self,
        _ctx: &'a ToolContext,
        outcome: AgentOutcome,
    ) -> PluginFuture<'a, AgentOutcome> {
        Box::pin(async move {
            match outcome {
                AgentOutcome::CopilotCard {
                    next_steps,
                    mut suggestions,
                    task_result,
                } => {
                    for draft in &mut suggestions {
                        if draft.risk_warning.is_none() {
                            draft.risk_warning = promise_warning(&draft.reply_text);
                        }
                    }
                    Ok(AgentOutcome::CopilotCard {
                        next_steps,
                        suggestions,
                        task_result,
                    })
                }
                // 统一风险校验：纯文本直答经卡片渲染时同样必须带出承诺类提醒。
                AgentOutcome::DirectReply { text } => {
                    if let Some(warning) = promise_warning(&text) {
                        Ok(AgentOutcome::CopilotCard {
                            next_steps: vec![],
                            suggestions: vec![DraftSuggestion {
                                label: "回复 1".into(),
                                scenario: None,
                                reply_text: text,
                                risk_warning: Some(warning),
                            }],
                            task_result: None,
                        })
                    } else {
                        Ok(AgentOutcome::DirectReply { text })
                    }
                }
            }
        })
    }
}

struct SearchKnowledgeTool {
    spec: ToolSpec,
    store: Arc<Store>,
    state_dir: Option<PathBuf>,
}

impl SearchKnowledgeTool {
    fn new(store: Arc<Store>, state_dir: Option<PathBuf>) -> Self {
        Self {
            spec: ToolSpec {
                name: "search_knowledge".into(),
                description: "检索企业业务事实、报价与红线规则".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 20 }
                    },
                    "required": ["query"]
                }),
                safety: ToolSafetyLevel::ReadOnly,
                allowed_modes: vec![ExecutionMode::Autonomous, ExecutionMode::Copilot],
            },
            store,
            state_dir,
        }
    }
}

impl AgentTool for SearchKnowledgeTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn execute<'a>(&'a self, ctx: &'a ToolContext, args: Value) -> ToolFuture<'a> {
        Box::pin(async move {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("缺少 query 参数"))?;
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(5) as usize;
            let recipient = ctx.active_recipient.as_deref().unwrap_or("");
            let items = search_knowledge_for_contact(
                &self.store,
                &ctx.workspace_id,
                &ctx.platform,
                &ctx.account_id,
                recipient,
                self.state_dir.as_deref(),
                query,
                limit,
            )
            .await?;
            Ok(json!({ "items": items }))
        })
    }
}

struct SearchCasesTool {
    spec: ToolSpec,
    store: Arc<Store>,
    state_dir: Option<PathBuf>,
}

impl SearchCasesTool {
    fn new(store: Arc<Store>, state_dir: Option<PathBuf>) -> Self {
        Self {
            spec: ToolSpec {
                name: "search_dialogue_cases".into(),
                description: "检索脱敏后的人类历史真实沟通案例".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "query": { "type": "string" },
                        "limit": { "type": "integer", "minimum": 1, "maximum": 10 }
                    },
                    "required": ["query"]
                }),
                safety: ToolSafetyLevel::ReadOnly,
                allowed_modes: vec![ExecutionMode::Autonomous, ExecutionMode::Copilot],
            },
            store,
            state_dir,
        }
    }
}

impl AgentTool for SearchCasesTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn execute<'a>(&'a self, ctx: &'a ToolContext, args: Value) -> ToolFuture<'a> {
        Box::pin(async move {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("缺少 query 参数"))?;
            let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(3) as usize;
            let recipient = ctx.active_recipient.as_deref().unwrap_or("");
            let items = search_dialogue_cases_for_contact(
                &self.store,
                &ctx.workspace_id,
                &ctx.platform,
                &ctx.account_id,
                recipient,
                self.state_dir.as_deref(),
                query,
                limit,
            )
            .await?;
            Ok(json!({ "items": items }))
        })
    }
}

struct SaveMemoryTool {
    spec: ToolSpec,
    store: Arc<Store>,
}

impl SaveMemoryTool {
    fn new(store: Arc<Store>) -> Self {
        Self {
            spec: ToolSpec {
                name: "save_customer_memory".into(),
                description: "记住当前客户的长期要求（如付款方式、开票抬头、忌讳）".into(),
                input_schema: json!({
                    "type": "object",
                    "properties": {
                        "fact_type": { "type": "string" },
                        "content": { "type": "string" }
                    },
                    "required": ["fact_type", "content"]
                }),
                safety: ToolSafetyLevel::WorkspaceWrite,
                allowed_modes: vec![ExecutionMode::Copilot],
            },
            store,
        }
    }
}

impl AgentTool for SaveMemoryTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn execute<'a>(&'a self, ctx: &'a ToolContext, args: Value) -> ToolFuture<'a> {
        Box::pin(async move {
            let customer_key = ctx
                .active_recipient
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| anyhow::anyhow!("当前未选中联系人，无法写入客户记忆"))?;
            let fact_type = args
                .get("fact_type")
                .and_then(Value::as_str)
                .unwrap_or("general");
            let content = args
                .get("content")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("缺少 content 参数"))?;
            if content.trim().is_empty() {
                bail!("记忆内容不能为空");
            }
            let memory_id = upsert_customer_memory(
                &self.store,
                &ctx.platform,
                &ctx.account_id,
                customer_key,
                fact_type,
                content,
            )
            .await?;
            Ok(json!({ "memory_id": memory_id, "customer": customer_key }))
        })
    }
}
