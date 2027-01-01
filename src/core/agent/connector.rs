//! Connector instances:
//! - built-in single-merchant read-only gateway (existing /v1 contract);
//! - remote MCP server (MCP 2025-11-25 Streamable HTTP, see mcp.rs).
//! The gateway owns identity mapping. Neither the model nor a customer chooses the account or endpoint.
use super::*;
use reqwest::{Client, Url, redirect::Policy};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Kind {
    #[default]
    ReadonlyGateway,
    Mcp,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum AuthMode {
    #[default]
    None,
    Bearer,
}

fn default_status() -> String {
    "unverified".into()
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Connection {
    pub id: String,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default)]
    pub name: String,
    pub endpoint: String,
    #[serde(default)]
    pub merchant: Option<String>,
    #[serde(default)]
    pub auth: Option<AuthMode>,
    #[serde(default)]
    pub keychain_service: Option<String>,
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default)]
    pub status_message: String,
    #[serde(default)]
    pub last_checked_at: Option<u64>,
    #[serde(default)]
    pub protocol_version: Option<String>,
    #[serde(default)]
    pub server_name: Option<String>,
    #[serde(default)]
    pub tools: Vec<super::mcp::McpTool>,
}

fn safe_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
fn origin(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| Error("invalid_endpoint"))?;
    require(
        raw.len() <= 512
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && (url.scheme() == "https"
                || (url.scheme() == "http"
                    && url.host_str() == Some("127.0.0.1")
                    && url.port().is_some())),
        "invalid_endpoint",
    )?;
    Ok(url)
}
/// MCP endpoint: fixed remote HTTPS URL (path allowed, e.g. /mcp), or loopback
/// HTTP with explicit port for local testing. No userinfo, query or fragment.
fn mcp_endpoint(raw: &str) -> Result<Url> {
    let url = Url::parse(raw).map_err(|_| Error("invalid_endpoint"))?;
    let loopback =
        url.scheme() == "http" && url.host_str() == Some("127.0.0.1") && url.port().is_some();
    require(
        raw.len() <= 512
            && raw.trim() == raw
            && url.query().is_none()
            && url.fragment().is_none()
            && url.username().is_empty()
            && url.password().is_none()
            && (url.scheme() == "https" || loopback),
        "invalid_endpoint",
    )?;
    Ok(url)
}
pub(super) fn gateway_endpoint(raw: &str) -> Result<String> {
    Ok(origin(raw)?.to_string())
}
pub(super) fn mcp_endpoint_url(raw: &str) -> Result<String> {
    Ok(mcp_endpoint(raw)?.to_string())
}
pub(super) fn gateway_merchant(merchant: &str) -> Result<String> {
    require(safe_id(merchant), "invalid_merchant")?;
    Ok(merchant.to_string())
}
pub(super) fn connection_name(name: &str) -> Result<String> {
    let name = name.trim();
    require(
        !name.is_empty() && name.chars().count() <= 64 && !name.chars().any(char::is_control),
        "invalid_name",
    )?;
    Ok(name.to_string())
}

pub(super) fn keychain_service(kind: Kind) -> &'static str {
    match kind {
        Kind::ReadonlyGateway => "Wbot.ReadOnly",
        Kind::Mcp => "Wbot.MCP",
    }
}

pub(super) async fn read_keychain_optional(service: &str, account: &str) -> Option<String> {
    let out = tokio::process::Command::new("/usr/bin/security")
        .args(["find-generic-password", "-s", service, "-a", account, "-w"])
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let token = std::str::from_utf8(&out.stdout).ok()?.trim().to_string();
    (!token.is_empty()).then_some(token)
}

pub(super) fn delete_keychain(service: &str, account: &str) {
    let _ = std::process::Command::new("/usr/bin/security")
        .args(["delete-generic-password", "-s", service, "-a", account])
        .output();
}

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
impl Connection {
    /// Legacy constructor kept for the built-in gateway and existing tests.
    #[cfg(test)]
    pub fn new(endpoint: &str, merchant: &str) -> Result<Self> {
        Self::gateway(endpoint, merchant, None)
    }

    pub fn gateway(endpoint: &str, merchant: &str, name: Option<&str>) -> Result<Self> {
        let merchant = gateway_merchant(merchant)?;
        let name = connection_name(name.unwrap_or(&merchant))?;
        Ok(Self {
            id: uuid::Uuid::new_v4().to_string(),
            kind: Kind::ReadonlyGateway,
            name,
            endpoint: origin(endpoint)?.to_string(),
            merchant: Some(merchant),
            auth: if endpoint.starts_with("http://127.0.0.1:") {
                Some(AuthMode::None)
            } else {
                Some(AuthMode::Bearer)
            },
            keychain_service: Some("Wbot.ReadOnly".into()),
            status: "unverified".into(),
            status_message: String::new(),
            last_checked_at: None,
            protocol_version: None,
            server_name: None,
            tools: Vec::new(),
        })
    }

    pub fn mcp(endpoint: &str, name: &str) -> Result<Self> {
        let name = connection_name(name)?;
        let endpoint = mcp_endpoint_url(endpoint)?;
        let loopback = endpoint.starts_with("http://127.0.0.1:");
        Ok(Self {
            id: uuid::Uuid::new_v4().to_string(),
            kind: Kind::Mcp,
            name,
            endpoint,
            merchant: None,
            auth: Some(if loopback {
                AuthMode::None
            } else {
                AuthMode::Bearer
            }),
            keychain_service: Some("Wbot.MCP".into()),
            status: "unverified".into(),
            status_message: String::new(),
            last_checked_at: None,
            protocol_version: None,
            server_name: None,
            tools: Vec::new(),
        })
    }

    /// Normalize legacy records loaded from the account catalog.
    pub fn normalize(&mut self) {
        let endpoint = match self.kind {
            Kind::ReadonlyGateway => gateway_endpoint(&self.endpoint),
            Kind::Mcp => mcp_endpoint_url(&self.endpoint),
        };
        if let Ok(endpoint) = endpoint {
            self.endpoint = endpoint;
        }
        if self.name.trim().is_empty() {
            self.name = self
                .merchant
                .clone()
                .unwrap_or_else(|| "连接器".to_string());
        }
        if self.merchant.as_deref() == Some("") {
            self.merchant = None;
        }
        if self.auth.is_none() {
            let loopback = self.endpoint.starts_with("http://127.0.0.1:");
            self.auth = Some(if loopback {
                AuthMode::None
            } else {
                AuthMode::Bearer
            });
        }
        if self.keychain_service.is_none() {
            self.keychain_service = Some(keychain_service(self.kind).to_string());
        }
        if self.status.is_empty() {
            self.status = "unverified".into();
        }
    }

    pub fn auth_mode(&self) -> AuthMode {
        self.auth.unwrap_or(AuthMode::None)
    }

    pub fn keychain_service_name(&self) -> &str {
        self.keychain_service
            .as_deref()
            .unwrap_or_else(|| keychain_service(self.kind))
    }

    async fn client(&self) -> Result<Client> {
        let mut headers = reqwest::header::HeaderMap::new();
        if self.auth_mode() == AuthMode::Bearer {
            let token = read_keychain_optional(self.keychain_service_name(), &self.id)
                .await
                .ok_or(Error("credential_required"))?;
            let mut value = reqwest::header::HeaderValue::from_str(&format!("Bearer {token}"))
                .map_err(|_| Error("credential_required"))?;
            value.set_sensitive(true);
            headers.insert(reqwest::header::AUTHORIZATION, value);
        }
        Client::builder()
            .default_headers(headers)
            .no_proxy()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(4))
            .build()
            .map_err(|_| Error("connection_failed"))
    }
    async fn get(&self, client: &Client, route: &str, fields: &[(&str, &str)]) -> Result<Value> {
        require(self.kind == Kind::ReadonlyGateway, "invalid_kind")?;
        let merchant = self.merchant.as_deref().ok_or(Error("invalid_merchant"))?;
        let mut url = origin(&self.endpoint)?;
        url.set_path(route);
        let mut request = client
            .get(url)
            .header("X-Wbot-Merchant", merchant)
            .header("Cache-Control", "no-store");
        for (k, v) in fields {
            request = request.header(*k, *v);
        }
        let mut res = request
            .send()
            .await
            .map_err(|_| Error("connection_failed"))?;
        require(res.status().as_u16() == 200, "connection_denied")?;
        let mut data = Vec::new();
        while let Some(b) = res.chunk().await.map_err(|_| Error("connection_failed"))? {
            require(data.len() + b.len() <= 16384, "response_invalid")?;
            data.extend(b);
        }
        let v: Value = serde_json::from_slice(&data).map_err(|_| Error("response_invalid"))?;
        require(
            v["merchant"].as_str() == Some(merchant),
            "merchant_mismatch",
        )?;
        Ok(v)
    }
}
pub(super) fn probe(c: &Connection) -> Result<Value> {
    require(c.kind == Kind::ReadonlyGateway, "invalid_kind")?;
    let c = c.clone();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(5), async {
                    let res = c.get(&c.client().await?, "/v1/health", &[]).await?;
                    require(res["ok"] == true, "connection_failed")?;
                    Ok(json!({"ok":true}))
                })
                .await
                .map_err(|_| Error("connection_timeout"))?
            })
    })
    .join()
    .map_err(|_| Error("connection_failed"))?
}
pub(super) fn render(operation: &str, res: &Value) -> Result<String> {
    let status = res["status"].as_str().unwrap_or_default();
    let text = match (operation, status) {
        ("orders.read", "processing") => "您的订单正在处理中。",
        ("orders.read", "shipped") => "您的订单已发货。",
        ("orders.read", "completed") => "您的订单已完成。",
        ("orders.read", "cancelled") => "您的订单已取消。",
        ("shipments.read", "pending") => "您的包裹正在等待揽收。",
        ("shipments.read", "in_transit") => "您的包裹正在运输中。",
        ("shipments.read", "out_for_delivery") => "您的包裹正在派送中。",
        ("shipments.read", "delivered") => "您的包裹已签收。",
        _ => return Err(Error("response_invalid")),
    };
    let mut reply = text.to_string();
    if operation == "shipments.read" && matches!(status, "in_transit" | "out_for_delivery") {
        if let Some(days) = res["eta_days"].as_u64().filter(|n| *n <= 30) {
            reply.push_str(&match days {
                0 => "预计今天送达。".into(),
                1 => "预计明天送达。".into(),
                n => format!("预计{n}天后送达。"),
            });
        }
    }
    Ok(reply)
}
pub(super) async fn lookup(
    c: &Connection,
    subject: &str,
    order: &str,
    op: &str,
    allowed: impl Fn() -> bool,
) -> Result<(String, u64)> {
    require(c.kind == Kind::ReadonlyGateway, "invalid_kind")?;
    let route = match op {
        "orders.read" => "/v1/orders",
        "shipments.read" => "/v1/shipments",
        _ => return Err(Error("invalid_operation")),
    };
    require(safe_id(order) && safe_id(subject), "invalid_arguments")?;
    tokio::time::timeout(Duration::from_secs(9), async {
        let client = c.client().await?;
        require(allowed(), "revoked")?;
        let binding = c
            .get(
                &client,
                "/v1/verify",
                &[("X-Wbot-Subject", subject), ("X-Wbot-Order", order)],
            )
            .await?;
        let expires = binding["expires_at"].as_u64().unwrap_or(0);
        let reference = binding["order_ref"].as_str().unwrap_or_default();
        require(
            binding["verified"] == true
                && binding["subject"] == subject
                && binding["order"] == order
                && safe_id(reference)
                && expires > now()
                && expires <= now() + 300,
            "identity_unverified",
        )?;
        require(allowed(), "revoked")?;
        let result = c
            .get(
                &client,
                route,
                &[("X-Wbot-Subject", subject), ("X-Wbot-Reference", reference)],
            )
            .await?;
        require(
            result["subject"] == subject && result["order_ref"] == reference && expires > now(),
            "identity_unverified",
        )?;
        Ok((render(op, &result)?, expires))
    })
    .await
    .map_err(|_| Error("connection_timeout"))?
}
