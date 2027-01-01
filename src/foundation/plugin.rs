//! 标准化插件扩展点：支持将知识检索、风格注入、红线风控与用量统计等能力
//! 以插件形式挂载到共享底座，双模共用。

use std::{future::Future, pin::Pin, sync::Arc};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::brain::Turn;

use super::{AgentOutcome, ToolContext, tools::ToolRegistry};

pub type PluginFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// 插件元数据
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PluginMetadata {
    pub id: String,
    pub version: String,
    pub description: String,
}

/// 标准化智能体插件特征
pub trait AgentPlugin: Send + Sync {
    fn metadata(&self) -> &PluginMetadata;

    /// 向共享工具注册表挂载该插件提供的工具
    fn register_tools(&self, _registry: &mut ToolRegistry) -> Result<()> {
        Ok(())
    }

    /// 推理前钩子：可用于向 Turn 注入召回的知识、真实沟通案例、客户记忆或风格画像
    fn before_turn<'a>(&'a self, _ctx: &'a ToolContext, turn: Turn) -> PluginFuture<'a, Turn> {
        Box::pin(async move { Ok(turn) })
    }

    /// 推理后钩子：可用于风险红线标注、输出合规检查或反馈日志记录
    fn after_outcome<'a>(
        &'a self,
        _ctx: &'a ToolContext,
        outcome: AgentOutcome,
    ) -> PluginFuture<'a, AgentOutcome> {
        Box::pin(async move { Ok(outcome) })
    }
}

/// 插件宿主：按注册顺序串联插件生命周期
#[derive(Default)]
pub struct PluginHost {
    plugins: Vec<Arc<dyn AgentPlugin>>,
}

impl PluginHost {
    pub fn register(
        &mut self,
        plugin: Arc<dyn AgentPlugin>,
        tools: &mut ToolRegistry,
    ) -> Result<()> {
        let id = plugin.metadata().id.as_str();
        if self.plugins.iter().any(|p| p.metadata().id == id) {
            anyhow::bail!("重复注册插件: {id}");
        }
        plugin.register_tools(tools)?;
        self.plugins.push(plugin);
        Ok(())
    }

    pub fn list(&self) -> Vec<&PluginMetadata> {
        self.plugins.iter().map(|p| p.metadata()).collect()
    }

    pub async fn run_before_turn(&self, ctx: &ToolContext, mut turn: Turn) -> Result<Turn> {
        for plugin in &self.plugins {
            turn = plugin.before_turn(ctx, turn).await?;
        }
        Ok(turn)
    }

    pub async fn run_after_outcome(
        &self,
        ctx: &ToolContext,
        mut outcome: AgentOutcome,
    ) -> Result<AgentOutcome> {
        for plugin in &self.plugins {
            outcome = plugin.after_outcome(ctx, outcome).await?;
        }
        Ok(outcome)
    }
}
