//! 共享智能体基座：统一支撑全自动化模式与销售助手模式。
//! 提供标准化的共享工具、连接器、技能加载与插件扩展点抽象。

pub mod bridge;
pub mod connector;
pub mod copilot;
pub mod knowledge;
pub mod learning;
pub mod plugin;
pub mod rag_plugin;
pub mod skills;
pub mod tools;
#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};

/// 智能体运行模式：两种模式共享同一套感知、知识库、风格与推理底座，
/// 仅在触发策略、输出契约与执行控制权上分流。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    /// 全自动化模式：后台白名单轮询、禁用工具环、校验后自动发送
    #[default]
    Autonomous,
    /// 销售助手模式：吸附微信右侧、跟随当前窗口、仅填充不代发、支持受控工具环
    Copilot,
}

/// 下一步跟进建议条目（销售助手卡片使用）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextStepItem {
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_ref: Option<String>,
}

/// 多版本候选回复草稿（销售助手卡片使用）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftSuggestion {
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scenario: Option<String>,
    pub reply_text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub risk_warning: Option<String>,
}

/// 自由指令（“让它干活”）执行结果
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskResult {
    pub summary: String,
    #[serde(default)]
    pub artifacts: Vec<String>,
}

/// 统一智能体输出契约：向后兼容全自动纯文本回复与销售助手结构化卡片
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentOutcome {
    DirectReply {
        text: String,
    },
    CopilotCard {
        #[serde(default)]
        next_steps: Vec<NextStepItem>,
        #[serde(default)]
        suggestions: Vec<DraftSuggestion>,
        #[serde(skip_serializing_if = "Option::is_none")]
        task_result: Option<TaskResult>,
    },
}

/// 共享上下文元信息
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolContext {
    pub mode: ExecutionMode,
    pub workspace_id: String,
    pub platform: String,
    pub account_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_recipient: Option<String>,
}
