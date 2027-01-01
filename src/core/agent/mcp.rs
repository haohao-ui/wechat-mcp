//! Standard remote MCP client (MCP 2025-11-25 Streamable HTTP):
//! initialize → notifications/initialized → paginated tools/list → tools/call.
//! Only read-only tools explicitly approved by the operator can be called, and
//! only for a bounded read-only test; tokens stay in macOS Keychain.
use super::connector::{AuthMode, Connection, read_keychain_optional};
use super::*;
use crate::core::brain_profiles::{canonical, require, sha256};
use reqwest::{
    Client,
    header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE},
    redirect::Policy,
};
use std::time::Duration;

const PROTOCOL_VERSION: &str = "2025-11-25";
const SUPPORTED_PROTOCOLS: &[&str] = &["2025-11-25", "2025-06-18"];
const MAX_RESPONSE: usize = 256 * 1024;
const MAX_TOOLS: usize = 100;
const MAX_PAGES: usize = 10;
const MAX_DESCRIPTION: usize = 1024;
const MAX_TITLE: usize = 256;
const MAX_TOOL_NAME: usize = 128;
const MAX_SCHEMA: usize = 4096;
const MAX_CALL_ARGS: usize = 8 * 1024;
const MAX_CALL_TEXT: usize = 16 * 1024;
const TOTAL_TIMEOUT: Duration = Duration::from_secs(12);

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct McpTool {
    pub name: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub digest: String,
    #[serde(default)]
    pub input_schema: Value,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default)]
    pub destructive: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub reason: String,
}

impl McpTool {
    pub fn eligible(&self) -> bool {
        self.read_only && !self.destructive
    }
    pub fn approved(&self) -> bool {
        self.eligible() && self.status == "approved"
    }
}

#[derive(Clone, Debug)]
pub(super) struct DiscoveredTool {
    pub name: String,
    pub title: String,
    pub description: String,
    pub digest: String,
    pub input_schema: Value,
    pub read_only: bool,
    pub destructive: bool,
}

pub(super) struct Discovery {
    pub protocol_version: String,
    pub server_name: String,
    pub tools: Vec<DiscoveredTool>,
}

pub(super) struct CallResult {
    pub text: String,
    pub is_error: bool,
}

fn tool_digest(
    name: &str,
    title: &str,
    description: &str,
    schema: &Value,
    read_only: bool,
    destructive: bool,
) -> Result<String> {
    let canonical_value = canonical(&json!({
        "name": name,
        "title": title,
        "description": description,
        "inputSchema": schema,
        "annotations": {"readOnlyHint": read_only, "destructiveHint": destructive},
    }))?;
    Ok(sha256(&canonical_value))
}

fn validate_tool(
    raw: &Value,
    seen: &mut std::collections::HashSet<String>,
) -> Result<DiscoveredTool> {
    let name = raw["name"]
        .as_str()
        .ok_or(Error("response_invalid"))?
        .trim()
        .to_string();
    require(
        !name.is_empty()
            && name.len() <= MAX_TOOL_NAME
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')),
        "response_invalid",
    )?;
    require(seen.insert(name.clone()), "response_invalid")?;
    let title = raw["title"].as_str().unwrap_or("").trim().to_string();
    require(title.chars().count() <= MAX_TITLE, "response_invalid")?;
    let description = raw["description"].as_str().unwrap_or("").trim().to_string();
    require(
        description.chars().count() <= MAX_DESCRIPTION,
        "response_invalid",
    )?;
    let schema = raw
        .get("inputSchema")
        .cloned()
        .unwrap_or_else(|| json!({"type":"object"}));
    require(schema.is_object(), "response_invalid")?;
    if let Some(kind) = schema.get("type") {
        require(kind.as_str() == Some("object"), "response_invalid")?;
    }
    require(
        serde_json::to_vec(&schema)
            .map(|v| v.len())
            .unwrap_or(usize::MAX)
            <= MAX_SCHEMA,
        "response_invalid",
    )?;
    let annotations = raw.get("annotations").cloned().unwrap_or_else(|| json!({}));
    require(annotations.is_object(), "response_invalid")?;
    let read_only = annotations["readOnlyHint"].as_bool().unwrap_or(false);
    let destructive = annotations["destructiveHint"].as_bool().unwrap_or(false);
    let digest = tool_digest(&name, &title, &description, &schema, read_only, destructive)?;
    Ok(DiscoveredTool {
        name,
        title,
        description,
        digest,
        input_schema: schema,
        read_only,
        destructive,
    })
}

/// Merge a fresh tools/list snapshot with previous review decisions:
/// unchanged digest keeps approval/rejection; changed or new tools become pending;
/// tools that are not read-only are unavailable; removed tools disappear.
pub(super) fn merge_tools(previous: &[McpTool], discovered: Vec<DiscoveredTool>) -> Vec<McpTool> {
    let old = |name: &str| previous.iter().find(|tool| tool.name == name);
    discovered
        .into_iter()
        .map(|tool| {
            let eligible = tool.read_only && !tool.destructive;
            let (status, reason) = if !eligible {
                (
                    "unavailable".to_string(),
                    if tool.destructive {
                        "服务端标记为破坏性操作，首版不开放".to_string()
                    } else {
                        "服务端未声明为只读工具，首版不开放".to_string()
                    },
                )
            } else {
                match old(&tool.name) {
                    Some(old) if old.digest == tool.digest && old.status == "approved" => {
                        ("approved".into(), String::new())
                    }
                    Some(old) if old.digest == tool.digest && old.status == "rejected" => {
                        ("rejected".into(), "已忽略".into())
                    }
                    Some(old) if old.digest != tool.digest => {
                        ("pending".into(), "工具定义已变化，请重新审核".into())
                    }
                    _ => ("pending".into(), String::new()),
                }
            };
            McpTool {
                name: tool.name,
                title: tool.title,
                description: tool.description,
                digest: tool.digest,
                input_schema: tool.input_schema,
                read_only: tool.read_only,
                destructive: tool.destructive,
                status,
                reason,
            }
        })
        .collect()
}

struct Session {
    client: Client,
    endpoint: String,
    token: Option<String>,
    session_id: Option<String>,
    protocol: String,
    next_id: i64,
    server_name: String,
}

fn map_transport_error(error: reqwest::Error) -> Error {
    if error.is_timeout() {
        Error("connection_timeout")
    } else {
        Error("connection_failed")
    }
}

impl Session {
    async fn open(conn: &Connection) -> Result<Self> {
        require(conn.kind == connector::Kind::Mcp, "invalid_kind")?;
        let endpoint = connector::mcp_endpoint_url(&conn.endpoint)?;
        let token = if conn.auth_mode() == AuthMode::Bearer {
            read_keychain_optional(conn.keychain_service_name(), &conn.id).await
        } else {
            None
        };
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| Error("connection_failed"))?;
        Ok(Self {
            client,
            endpoint,
            token,
            session_id: None,
            protocol: String::new(),
            next_id: 0,
            server_name: String::new(),
        })
    }

    fn headers(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let mut request = request
            .header(ACCEPT, "application/json, text/event-stream")
            .header(CONTENT_TYPE, "application/json")
            .header("Cache-Control", "no-store");
        if !self.protocol.is_empty() {
            request = request.header("MCP-Protocol-Version", &self.protocol);
        }
        if let Some(session) = &self.session_id {
            request = request.header("Mcp-Session-Id", session);
        }
        if let Some(token) = &self.token {
            request = request.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        request
    }

    async fn post(&mut self, body: Value) -> Result<Option<Value>> {
        let request = self.headers(self.client.post(&self.endpoint)).json(&body);
        let mut response = request.send().await.map_err(map_transport_error)?;
        let status = response.status();
        if let Some(session) = response
            .headers()
            .get("mcp-session-id")
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            self.session_id = Some(session.to_string());
        }
        if status.as_u16() == 401 || status.as_u16() == 403 {
            return Err(Error("authorization_required"));
        }
        if !status.is_success() {
            return Err(Error("connection_denied"));
        }
        if body.get("id").is_none() {
            return Ok(None);
        }
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let expected = body["id"].clone();
        if content_type.starts_with("text/event-stream") {
            // Parse SSE incrementally: a server may keep the stream open after
            // sending the JSON-RPC response, so return as soon as the matching
            // response event arrives.
            let mut pending: Vec<u8> = Vec::new();
            let mut data_lines: Vec<Vec<u8>> = Vec::new();
            let mut total = 0usize;
            loop {
                let chunk = response.chunk().await.map_err(map_transport_error)?;
                let Some(chunk) = chunk else { break };
                total += chunk.len();
                require(total <= MAX_RESPONSE, "response_invalid")?;
                pending.extend_from_slice(&chunk);
                while let Some(payload) = take_sse_event(&mut pending, &mut data_lines) {
                    if let Ok(value) = serde_json::from_slice::<Value>(&payload) {
                        if value.get("id") == Some(&expected) {
                            return Ok(Some(rpc_result(value, &expected)?));
                        }
                    }
                }
            }
            pending.push(b'\n');
            pending.push(b'\n');
            while let Some(payload) = take_sse_event(&mut pending, &mut data_lines) {
                if let Ok(value) = serde_json::from_slice::<Value>(&payload) {
                    if value.get("id") == Some(&expected) {
                        return Ok(Some(rpc_result(value, &expected)?));
                    }
                }
            }
            return Err(Error("response_invalid"));
        }
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(map_transport_error)? {
            require(data.len() + chunk.len() <= MAX_RESPONSE, "response_invalid")?;
            data.extend_from_slice(&chunk);
        }
        require(!data.is_empty(), "response_invalid")?;
        let value: Value = serde_json::from_slice(&data).map_err(|_| Error("response_invalid"))?;
        Ok(Some(rpc_result(value, &expected)?))
    }

    async fn notify(&mut self, method: &str) -> Result<()> {
        let body = json!({"jsonrpc":"2.0","method":method});
        self.post(body).await?;
        Ok(())
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        self.next_id += 1;
        let id = json!(self.next_id);
        let body = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        self.post(body).await?.ok_or(Error("response_invalid"))
    }

    async fn initialize(&mut self) -> Result<()> {
        let result = self
            .request(
                "initialize",
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": {},
                    "clientInfo": {"name": "Wbot", "version": env!("CARGO_PKG_VERSION")}
                }),
            )
            .await?;
        let protocol = result["protocolVersion"].as_str().unwrap_or("");
        require(
            SUPPORTED_PROTOCOLS.contains(&protocol),
            "protocol_unsupported",
        )?;
        require(
            result.get("capabilities").is_some_and(|v| v.is_object()),
            "response_invalid",
        )?;
        self.protocol = protocol.to_string();
        if let Some(name) = result["serverInfo"]["name"].as_str() {
            self.server_name = name.chars().take(128).collect();
        }
        self.notify("notifications/initialized").await?;
        Ok(())
    }

    async fn list_tools(&mut self) -> Result<Vec<DiscoveredTool>> {
        let mut tools = Vec::new();
        let mut seen_names = std::collections::HashSet::new();
        let mut seen_cursors = std::collections::HashSet::new();
        let mut cursor: Option<String> = None;
        for _page in 0..MAX_PAGES {
            let params = match &cursor {
                Some(value) => json!({"cursor": value}),
                None => json!({}),
            };
            let result = self.request("tools/list", params).await?;
            let list = result["tools"]
                .as_array()
                .ok_or(Error("response_invalid"))?;
            for raw in list {
                let tool = validate_tool(raw, &mut seen_names)?;
                tools.push(tool);
                require(tools.len() <= MAX_TOOLS, "response_invalid")?;
            }
            match result.get("nextCursor").and_then(Value::as_str) {
                Some(next) if !next.is_empty() => {
                    require(seen_cursors.insert(next.to_string()), "response_invalid")?;
                    cursor = Some(next.to_string());
                }
                _ => return Ok(tools),
            }
        }
        Err(Error("response_invalid"))
    }
}

/// Consume one complete SSE event (terminated by a blank line) from the byte
/// buffer. Returns the joined data payload, ignoring comments and other fields.
fn take_sse_event(pending: &mut Vec<u8>, data_lines: &mut Vec<Vec<u8>>) -> Option<Vec<u8>> {
    loop {
        let pos = pending.iter().position(|b| *b == b'\n')?;
        let mut line: Vec<u8> = pending.drain(..=pos).collect();
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        if line.is_empty() {
            if !data_lines.is_empty() {
                let join = data_lines.join(&b'\n');
                data_lines.clear();
                return Some(join);
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix(b"data:") {
            data_lines.push(rest.strip_prefix(b" ").unwrap_or(rest).to_vec());
        }
    }
}

fn rpc_result(value: Value, expected: &Value) -> Result<Value> {
    require(
        value.get("jsonrpc").and_then(Value::as_str) == Some("2.0")
            && value.get("id") == Some(expected),
        "response_invalid",
    )?;
    if let Some(error) = value.get("error") {
        let code = error["code"].as_i64().unwrap_or(0);
        if code == -32601 {
            return Err(Error("protocol_unsupported"));
        }
        return Err(Error("mcp_error"));
    }
    value
        .get("result")
        .cloned()
        .ok_or(Error("response_invalid"))
}

fn run_blocking<F, T>(future: F) -> Result<T>
where
    F: std::future::Future<Output = Result<T>> + Send + 'static,
    T: Send + 'static,
{
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                tokio::time::timeout(TOTAL_TIMEOUT, future)
                    .await
                    .map_err(|_| Error("connection_timeout"))?
            })
    })
    .join()
    .map_err(|_| Error("connection_failed"))?
}

/// Probe an MCP endpoint using a fresh standard session and list all tools (paginated).
pub(super) fn probe(conn: &Connection) -> Result<Discovery> {
    let conn = conn.clone();
    run_blocking(async move {
        let mut session = Session::open(&conn).await?;
        session.initialize().await?;
        let tools = session.list_tools().await?;
        Ok(Discovery {
            protocol_version: session.protocol.clone(),
            server_name: session.server_name.clone(),
            tools,
        })
    })
}

/// Read-only test call for an explicitly approved tool. Each control invocation
/// establishes a fresh MCP session (control commands are stateless processes).
pub(super) fn call_tool(
    conn: &Connection,
    tool: &McpTool,
    arguments: &Value,
) -> Result<CallResult> {
    require(conn.kind == connector::Kind::Mcp, "invalid_kind")?;
    require(
        tool.eligible() && tool.status == "approved",
        "tool_not_approved",
    )?;
    require(arguments.is_object(), "tool_input_invalid")?;
    let arg_size = serde_json::to_vec(arguments)
        .map(|v| v.len())
        .unwrap_or(usize::MAX);
    require(arg_size <= MAX_CALL_ARGS, "tool_input_invalid")?;
    let conn = conn.clone();
    let tool = tool.clone();
    let arguments = arguments.clone();
    run_blocking(async move {
        let mut session = Session::open(&conn).await?;
        session.initialize().await?;
        let result = session
            .request(
                "tools/call",
                json!({"name": tool.name, "arguments": arguments}),
            )
            .await?;
        let is_error = result["isError"].as_bool().unwrap_or(false);
        let content = result["content"]
            .as_array()
            .ok_or(Error("response_invalid"))?;
        let mut text = String::new();
        for item in content {
            if item.get("type").and_then(Value::as_str) != Some("text") {
                continue;
            }
            let Some(part) = item.get("text").and_then(Value::as_str) else {
                continue;
            };
            require(text.len() + part.len() <= MAX_CALL_TEXT, "response_invalid")?;
            text.push_str(part);
            if !text.ends_with('\n') {
                text.push('\n');
            }
        }
        Ok(CallResult {
            text: text.trim_end().to_string(),
            is_error,
        })
    })
}
