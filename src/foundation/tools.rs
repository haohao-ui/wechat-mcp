//! 标准化共享工具注册表：支持按运行模式与安全等级统一声明、过滤与执行工具。

use std::{collections::BTreeMap, future::Future, pin::Pin, sync::Arc};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{ExecutionMode, ToolContext};

pub type ToolFuture<'a> = Pin<Box<dyn Future<Output = Result<Value>> + Send + 'a>>;

/// 工具安全等级，用于护栏策略控制
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolSafetyLevel {
    /// 只读查询（检索知识库、读取历史、探测当前窗口）
    ReadOnly,
    /// 受控本地写入（写入客户记忆、导出报价单/表格到指定工作目录）
    WorkspaceWrite,
    /// 外部动作（填充微信输入框、触发发送）
    ExternalAction,
}

/// 工具元数据规范
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    pub safety: ToolSafetyLevel,
    pub allowed_modes: Vec<ExecutionMode>,
}

/// 标准化工具特征
pub trait AgentTool: Send + Sync {
    fn spec(&self) -> &ToolSpec;
    fn execute<'a>(&'a self, ctx: &'a ToolContext, args: Value) -> ToolFuture<'a>;
}

/// 共享工具注册表
#[derive(Default)]
pub struct ToolRegistry {
    tools: BTreeMap<String, Arc<dyn AgentTool>>,
}

impl ToolRegistry {
    pub fn register(&mut self, tool: Arc<dyn AgentTool>) -> Result<()> {
        let name = tool.spec().name.trim();
        if name.is_empty() {
            bail!("工具名称不能为空");
        }
        if self.tools.contains_key(name) {
            bail!("重复注册共享工具: {name}");
        }
        self.tools.insert(name.to_string(), tool);
        Ok(())
    }

    /// 按当前运行模式返回允许暴露给模型/外部协议的工具声明列表
    pub fn list_for_mode(&self, mode: ExecutionMode) -> Vec<ToolSpec> {
        self.tools
            .values()
            .map(|t| t.spec())
            .filter(|spec| spec.allowed_modes.contains(&mode))
            .cloned()
            .collect()
    }

    /// 按当前运行模式校验并执行指定工具
    pub async fn execute(&self, ctx: &ToolContext, name: &str, args: Value) -> Result<Value> {
        let tool = self
            .tools
            .get(name)
            .ok_or_else(|| anyhow::anyhow!("未注册工具: {name}"))?;
        let spec = tool.spec();
        if !spec.allowed_modes.contains(&ctx.mode) {
            bail!("工具 {name} 不允许在当前运行模式 {:?} 下执行", ctx.mode);
        }
        tool.execute(ctx, args).await
    }
}
