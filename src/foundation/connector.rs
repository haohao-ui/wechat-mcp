//! 标准化连接器抽象：统一封装桌面自动化与外部消息通道的能力声明与执行原语。

use std::{collections::BTreeMap, future::Future, pin::Pin, sync::Arc};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::accounts::AccountKey;

pub type ConnectorFuture<'a> = Pin<Box<dyn Future<Output = Result<Value>> + Send + 'a>>;

/// 连接器能力声明（诚实边界）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorCapabilities {
    pub send_text: bool,
    /// 销售助手模式核心能力：仅将话术填充到输入框，不自动回车发送
    pub fill_input_only: bool,
    pub send_file: bool,
    /// 实时探测当前活动窗口坐标及选中的聊天标题
    pub active_chat_probe: bool,
    pub visible_conversations: bool,
    pub visible_messages: bool,
    pub full_history: bool,
    pub delivery_receipts: bool,
    pub source: String,
}

/// 连接器描述信息
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConnectorDescriptor {
    pub key: AccountKey,
    pub connector_type: String,
    pub binding_id: String,
    pub identity_verified: bool,
    pub capabilities: ConnectorCapabilities,
}

/// 标准化连接器动作原语
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ConnectorAction {
    InspectActiveChat,
    ListConversations,
    ReadMessages { recipient: Option<String> },
    FillInputOnly { recipient: String, message: String },
    SendMessage { recipient: String, message: String },
}

/// 标准化连接器特征
pub trait Connector: Send + Sync {
    fn descriptor(&self) -> &ConnectorDescriptor;
    fn perform(&self, action: ConnectorAction) -> ConnectorFuture<'_>;
}

/// 统一连接器注册表（强制账号键与物理绑定去重）
#[derive(Default)]
pub struct ConnectorRegistry {
    connectors: BTreeMap<AccountKey, Arc<dyn Connector>>,
}

impl ConnectorRegistry {
    pub fn register(&mut self, connector: Arc<dyn Connector>) -> Result<()> {
        let desc = connector.descriptor();
        desc.key.validate()?;
        if self.connectors.contains_key(&desc.key) {
            bail!(
                "连接器账号重复: {}/{}",
                desc.key.platform,
                desc.key.account_id
            );
        }
        if self
            .connectors
            .values()
            .any(|existing| existing.descriptor().binding_id == desc.binding_id)
        {
            bail!(
                "物理绑定 {} 已被占用，禁止重复包装同一会话",
                desc.binding_id
            );
        }
        self.connectors.insert(desc.key.clone(), connector);
        Ok(())
    }

    pub fn get(&self, key: &AccountKey) -> Result<Arc<dyn Connector>> {
        self.connectors
            .get(key)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("未注册连接器: {}/{}", key.platform, key.account_id))
    }

    pub fn list(&self) -> Vec<&ConnectorDescriptor> {
        self.connectors.values().map(|c| c.descriptor()).collect()
    }
}
