//! Loopback MCP protocol, approval, failure and multi-connection tests.
use super::*;
use std::collections::HashMap;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone)]
struct Reply {
    status: u16,
    content_type: String,
    body: Vec<u8>,
    headers: Vec<(String, String)>,
    hold_ms: Option<u64>,
}
impl Reply {
    fn json(value: &Value) -> Self {
        Self {
            status: 200,
            content_type: "application/json".into(),
            body: serde_json::to_vec(value).unwrap(),
            headers: vec![],
            hold_ms: None,
        }
    }
    fn sse(value: &Value) -> Self {
        Self {
            status: 200,
            content_type: "text/event-stream".into(),
            body: format!("event: message\ndata: {}\n\n", value).into_bytes(),
            headers: vec![],
            hold_ms: None,
        }
    }
    fn raw(text: &str) -> Self {
        Self {
            status: 200,
            content_type: "application/json".into(),
            body: text.as_bytes().to_vec(),
            headers: vec![],
            hold_ms: None,
        }
    }
    fn status(status: u16) -> Self {
        Self {
            status,
            content_type: "application/json".into(),
            body: vec![],
            headers: vec![],
            hold_ms: None,
        }
    }
    fn header(mut self, key: &str, value: &str) -> Self {
        self.headers.push((key.into(), value.into()));
        self
    }
    fn held(mut self, ms: u64) -> Self {
        self.hold_ms = Some(ms);
        self
    }
}

#[derive(Clone)]
struct Hit {
    headers: HashMap<String, String>,
    body: Value,
}

struct MockServer {
    url: String,
    addr: SocketAddr,
    hits: Arc<Mutex<Vec<Hit>>>,
    stop: Arc<AtomicBool>,
}
impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
    }
}
impl MockServer {
    fn start<F>(handler: F) -> Self
    where
        F: Fn(&Hit) -> Reply + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let hits = Arc::new(Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let handler = Arc::new(handler);
        let (h2, s2, stop2) = (hits.clone(), listener.try_clone().unwrap(), stop.clone());
        std::thread::spawn(move || {
            while !stop2.load(Ordering::SeqCst) {
                match s2.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                        let hits = h2.clone();
                        let handler = handler.clone();
                        std::thread::spawn(move || {
                            if let Some((headers, body)) = read_request(&mut stream) {
                                let hit = Hit { headers, body };
                                hits.lock().unwrap().push(hit.clone());
                                let reply = handler(&hit);
                                write_reply(stream, reply);
                            }
                        });
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(2))
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            url: format!("http://{}", addr),
            addr,
            hits,
            stop,
        }
    }
    fn hits(&self) -> Vec<Hit> {
        self.hits.lock().unwrap().clone()
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn read_request(stream: &mut TcpStream) -> Option<(HashMap<String, String>, Value)> {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = find(&buf, b"\r\n\r\n") {
            break pos;
        }
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 || buf.len() > 512 * 1024 {
            return None;
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = head.split("\r\n");
    let _request_line = lines.next()?;
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let len: usize = headers
        .get("content-length")
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let mut body = buf[header_end + 4..].to_vec();
    while body.len() < len {
        let n = stream.read(&mut tmp).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&tmp[..n]);
    }
    let body = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body).ok()?
    };
    Some((headers, body))
}

fn write_reply(mut stream: TcpStream, reply: Reply) {
    let reason = match reply.status {
        200 => "OK",
        202 => "Accepted",
        302 => "Found",
        307 => "Temporary Redirect",
        401 => "Unauthorized",
        403 => "Forbidden",
        500 => "Internal Server Error",
        _ => "Status",
    };
    if let Some(ms) = reply.hold_ms {
        let head = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
            reply.status, reason, reply.content_type
        );
        let _ = stream.write_all(head.as_bytes());
        if !reply.body.is_empty() {
            let chunk = format!("{:x}\r\n", reply.body.len());
            let _ = stream.write_all(chunk.as_bytes());
            let _ = stream.write_all(&reply.body);
            let _ = stream.write_all(b"\r\n");
            let _ = stream.flush();
        }
        std::thread::sleep(Duration::from_millis(ms));
        let _ = stream.write_all(b"0\r\n\r\n");
        let _ = stream.flush();
        return;
    }
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        reply.status,
        reason,
        reply.content_type,
        reply.body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    for (key, value) in &reply.headers {
        let _ = stream.write_all(format!("{}: {}\r\n", key, value).as_bytes());
    }
    let _ = stream.write_all(b"\r\n");
    let _ = stream.write_all(&reply.body);
    let _ = stream.flush();
}
#[derive(Clone)]
struct MockMcp {
    protocol: String,
    tools: Vec<Value>,
    sse: bool,
    hold_ms: u64,
    force_status: u16,
    cursor_loop: bool,
    oversized: bool,
    rpc_error: Option<(String, i64)>,
    raw_initialize: Option<String>,
    delay_ms: u64,
}
impl Default for MockMcp {
    fn default() -> Self {
        Self {
            protocol: "2025-11-25".into(),
            tools: standard_tools(),
            sse: false,
            hold_ms: 0,
            force_status: 0,
            cursor_loop: false,
            oversized: false,
            rpc_error: None,
            raw_initialize: None,
            delay_ms: 0,
        }
    }
}

fn tool(name: &str, read_only: bool, destructive: bool, description: &str) -> Value {
    json!({
        "name": name,
        "title": name,
        "description": description,
        "inputSchema": {"type":"object","properties":{"order":{"type":"string"}},"additionalProperties":false},
        "annotations": {"readOnlyHint": read_only, "destructiveHint": destructive}
    })
}

fn standard_tools() -> Vec<Value> {
    vec![
        tool("read_order", true, false, "读取订单状态"),
        tool("delete_order", false, false, "删除订单"),
        tool("track_shipment", true, false, "查询物流"),
        tool("purge_customers", true, true, "清空客户数据"),
    ]
}

fn mcp_server(state: Arc<Mutex<MockMcp>>) -> MockServer {
    MockServer::start(move |hit| {
        let s = state.lock().unwrap().clone();
        if s.delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(s.delay_ms));
        }
        if s.force_status != 0 {
            return Reply::status(s.force_status);
        }
        let req = &hit.body;
        let method = req["method"].as_str().unwrap_or("");
        if let Some((blocked, code)) = &s.rpc_error {
            if blocked == method {
                return Reply::json(&json!({
                    "jsonrpc":"2.0","id":req["id"],
                    "error":{"code":code,"message":"blocked"}
                }));
            }
        }
        match method {
            "initialize" => {
                if let Some(raw) = &s.raw_initialize {
                    return Reply::raw(raw);
                }
                Reply::json(&json!({
                    "jsonrpc":"2.0","id":req["id"],
                    "result":{
                        "protocolVersion": s.protocol,
                        "capabilities": {"tools": {}},
                        "serverInfo": {"name": "mock-server", "version": "1.0.0"}
                    }
                }))
                .header("Mcp-Session-Id", "sess-1")
            }
            "notifications/initialized" => Reply::status(202),
            "tools/list" => {
                if s.oversized {
                    return Reply::json(&json!({
                        "jsonrpc":"2.0","id":req["id"],
                        "result":{"tools":[],"junk":"x".repeat(300 * 1024)}
                    }));
                }
                let start = req["params"]["cursor"]
                    .as_str()
                    .and_then(|c| c.strip_prefix('p'))
                    .and_then(|n| n.parse::<usize>().ok())
                    .unwrap_or(0);
                let page: Vec<Value> = s.tools.iter().skip(start).take(2).cloned().collect();
                let mut result = json!({"tools": page});
                if s.cursor_loop {
                    result["nextCursor"] = json!("p0");
                } else if start + 2 < s.tools.len() {
                    result["nextCursor"] = json!(format!("p{}", start + 2));
                }
                let response = json!({"jsonrpc":"2.0","id":req["id"],"result":result});
                let reply = if s.sse {
                    Reply::sse(&response)
                } else {
                    Reply::json(&response)
                };
                if s.hold_ms > 0 {
                    reply.held(s.hold_ms)
                } else {
                    reply
                }
            }
            "tools/call" => {
                let name = req["params"]["name"].as_str().unwrap_or("");
                let result = if name == "track_shipment" {
                    json!({"content":[{"type":"text","text":"下游返回错误"}],"isError": true})
                } else {
                    json!({
                        "content":[
                            {"type":"text","text":"订单 10286 已发货"},
                            {"type":"image","data":"ignored"}
                        ],
                        "isError": false
                    })
                };
                let response = json!({"jsonrpc":"2.0","id":req["id"],"result":result});
                let reply = if s.sse {
                    Reply::sse(&response)
                } else {
                    Reply::json(&response)
                };
                if s.hold_ms > 0 {
                    reply.held(s.hold_ms)
                } else {
                    reply
                }
            }
            _ => Reply::json(&json!({
                "jsonrpc":"2.0","id":req["id"],
                "error":{"code":-32601,"message":"unknown method"}
            })),
        }
    })
}

fn setup_mcp(f: &Fixture, url: &str) -> (String, u64) {
    let c = f
        .cmd(json!({"op":"connect","kind":"mcp","name":"测试 MCP","endpoint":url,"generation":0}))
        .unwrap();
    let id = c["catalog"]["connections"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let revision = c["catalog"]["generation"].as_u64().unwrap();
    (id, revision)
}

fn list(f: &Fixture) -> Value {
    f.cmd(json!({"op":"list"})).unwrap()
}

fn gen_of(f: &Fixture) -> u64 {
    list(f)["catalog"]["generation"].as_u64().unwrap()
}

fn get_conn(f: &Fixture, id: &str) -> Value {
    list(f)["catalog"]["connections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == id)
        .unwrap()
        .clone()
}

fn find_tool<'a>(conn: &'a Value, name: &str) -> &'a Value {
    conn["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == name)
        .unwrap()
}
#[test]
fn mcp_validate_connect_discovery_review_and_readonly_call() {
    let state = Arc::new(Mutex::new(MockMcp::default()));
    let server = mcp_server(state);
    let f = Fixture::new();
    let url = format!("{}/mcp", server.url);

    let v = f
        .cmd(json!({"op":"validate","kind":"mcp","name":"库存","endpoint":url}))
        .unwrap();
    assert_eq!(v["valid"], true);
    assert_eq!(v["normalized"]["endpoint"], url);
    assert_eq!(v["normalized"]["merchant"], Value::Null);
    for (body, field, code) in [
        (
            json!({"op":"validate","kind":"mcp","name":"","endpoint":url}),
            "name",
            "invalid_name",
        ),
        (
            json!({"op":"validate","kind":"mcp","name":"x","endpoint":"http://example.com/mcp"}),
            "endpoint",
            "invalid_endpoint",
        ),
        (
            json!({"op":"validate","kind":"mcp","name":"x","endpoint":"https://a:b@example.com/mcp"}),
            "endpoint",
            "invalid_endpoint",
        ),
        (
            json!({"op":"validate","kind":"mcp","name":"x","endpoint":"https://example.com/mcp?x=1"}),
            "endpoint",
            "invalid_endpoint",
        ),
        (
            json!({"op":"validate","kind":"mcp","name":"x","endpoint":"https://example.com/mcp#f"}),
            "endpoint",
            "invalid_endpoint",
        ),
        (
            json!({"op":"validate","kind":"checkout","name":"x","endpoint":"https://example.com","merchant":"m"}),
            "kind",
            "invalid_kind",
        ),
    ] {
        let r = f.cmd(body).unwrap();
        assert_eq!(r["valid"], false, "{r}");
        assert!(
            r["errors"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["field"] == field && e["code"] == code),
            "expected {field}/{code} in {r}"
        );
    }
    // Gateway empty name defaults to merchant.
    let gw = f
        .cmd(json!({"op":"validate","kind":"readonly_gateway","name":"","endpoint":"https://example.com","merchant":"m-1"}))
        .unwrap();
    assert_eq!(gw["valid"], true);
    assert_eq!(gw["normalized"]["name"], "m-1");

    let c = f
        .cmd(json!({"op":"connect","kind":"mcp","name":"库存中心","endpoint":url,"generation":0}))
        .unwrap();
    let id = c["catalog"]["connections"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(c["catalog"]["connections"][0]["kind"], "mcp");
    assert_eq!(c["catalog"]["connections"][0]["auth"], "none");
    assert_eq!(
        c["catalog"]["connections"][0]["keychain_service"],
        "Wbot.MCP"
    );
    assert_eq!(c["catalog"]["connections"][0]["status"], "unverified");
    assert_eq!(c["catalog"]["connection"]["id"], id);

    let revision = gen_of(&f);
    let p = f
        .cmd(json!({"op":"probe","id":id,"generation":revision}))
        .unwrap();
    let conn = p["catalog"]["connections"][0].clone();
    let names: Vec<&str> = conn["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "read_order",
            "delete_order",
            "track_shipment",
            "purge_customers"
        ]
    );
    assert_eq!(conn["status"], "connected");
    assert_eq!(conn["protocol_version"], "2025-11-25");
    assert_eq!(conn["server_name"], "mock-server");
    assert_eq!(find_tool(&conn, "read_order")["status"], "pending");
    assert_eq!(find_tool(&conn, "delete_order")["status"], "unavailable");
    assert_eq!(find_tool(&conn, "track_shipment")["status"], "pending");
    assert_eq!(find_tool(&conn, "purge_customers")["status"], "unavailable");

    let hits = server.hits();
    let methods: Vec<&str> = hits
        .iter()
        .map(|h| h.body["method"].as_str().unwrap())
        .collect();
    assert_eq!(
        methods,
        vec![
            "initialize",
            "notifications/initialized",
            "tools/list",
            "tools/list"
        ]
    );
    let init = &hits[0];
    assert_eq!(init.body["jsonrpc"], "2.0");
    assert_eq!(init.body["params"]["protocolVersion"], "2025-11-25");
    assert_eq!(init.body["params"]["clientInfo"]["name"], "Wbot");
    assert_eq!(
        init.headers.get("accept").unwrap(),
        "application/json, text/event-stream"
    );
    assert_eq!(
        init.headers.get("content-type").unwrap(),
        "application/json"
    );
    assert!(init.headers.get("mcp-protocol-version").is_none());
    assert!(init.headers.get("authorization").is_none());
    let note = &hits[1];
    assert!(note.body.get("id").is_none());
    assert_eq!(
        note.headers.get("mcp-protocol-version").unwrap(),
        "2025-11-25"
    );
    assert_eq!(note.headers.get("mcp-session-id").unwrap(), "sess-1");
    assert_eq!(hits[2].body["params"], json!({}));
    assert_eq!(hits[3].body["params"], json!({"cursor":"p2"}));
    assert_eq!(
        hits[3].headers.get("mcp-protocol-version").unwrap(),
        "2025-11-25"
    );

    assert_eq!(
        f.cmd(json!({"op":"mcp-call","id":id,"tool":"read_order","arguments":{}}))
            .unwrap_err()
            .0,
        "tool_not_approved"
    );

    let revision = gen_of(&f);
    let read_digest = find_tool(&conn, "read_order")["digest"]
        .as_str()
        .unwrap()
        .to_string();
    let delete_digest = find_tool(&conn, "delete_order")["digest"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        f.cmd(json!({"op":"mcp-approve","id":id,"generation":revision,
            "approve":[{"name":"read_order","digest":read_digest},{"name":"delete_order","digest":delete_digest}]}))
            .unwrap_err().0,
        "tool_not_readonly"
    );
    let purge_digest = find_tool(&conn, "purge_customers")["digest"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        f.cmd(json!({"op":"mcp-approve","id":id,"generation":revision,
            "approve":[{"name":"purge_customers","digest":purge_digest}]}))
            .unwrap_err()
            .0,
        "tool_not_readonly"
    );
    assert_eq!(
        f.cmd(json!({"op":"mcp-approve","id":id,"generation":revision,
            "approve":[{"name":"read_order","digest":"deadbeef"}]}))
            .unwrap_err()
            .0,
        "stale_tool"
    );
    assert_eq!(get_conn(&f, &id)["tools"][0]["status"], "pending");
    assert_eq!(
        f.cmd(json!({"op":"mcp-approve","id":id,"generation":revision - 1,
            "approve":[{"name":"read_order","digest":read_digest}]}))
            .unwrap_err()
            .0,
        "revision_conflict"
    );

    let approved = f
        .cmd(json!({"op":"mcp-approve","id":id,"generation":revision,
            "approve":[{"name":"read_order","digest":read_digest}]}))
        .unwrap();
    let conn = approved["catalog"]["connections"][0].clone();
    assert_eq!(find_tool(&conn, "read_order")["status"], "approved");
    assert_eq!(find_tool(&conn, "track_shipment")["status"], "pending");
    assert_eq!(find_tool(&conn, "delete_order")["status"], "unavailable");

    let call = f
        .cmd(json!({"op":"mcp-call","id":id,"tool":"read_order","arguments":{"order":"10286"}}))
        .unwrap();
    assert_eq!(
        call,
        json!({"ok":true,"text":"订单 10286 已发货","is_error":false})
    );
    let hits = server.hits();
    let last = hits.last().unwrap();
    assert_eq!(last.body["method"], "tools/call");
    assert_eq!(last.body["params"]["name"], "read_order");
    assert_eq!(last.body["params"]["arguments"], json!({"order":"10286"}));
    assert_eq!(last.headers.get("mcp-session-id").unwrap(), "sess-1");
    assert_eq!(hits[hits.len() - 3].body["method"], "initialize");
    assert_eq!(
        hits[hits.len() - 2].body["method"],
        "notifications/initialized"
    );

    assert_eq!(
        f.cmd(json!({"op":"mcp-call","id":id,"tool":"delete_order","arguments":{}}))
            .unwrap_err()
            .0,
        "tool_not_approved"
    );
    assert_eq!(
        f.cmd(json!({"op":"mcp-call","id":id,"tool":"read_order","arguments":["x"]}))
            .unwrap_err()
            .0,
        "tool_input_invalid"
    );
    assert_eq!(
        f.cmd(
            json!({"op":"mcp-call","id":id,"tool":"read_order","arguments":{"x":"a".repeat(9000)}})
        )
        .unwrap_err()
        .0,
        "tool_input_invalid"
    );

    let revision = gen_of(&f);
    let track_digest = find_tool(&get_conn(&f, &id), "track_shipment")["digest"]
        .as_str()
        .unwrap()
        .to_string();
    f.cmd(json!({"op":"mcp-approve","id":id,"generation":revision,
        "approve":[{"name":"read_order","digest":read_digest},{"name":"track_shipment","digest":track_digest}]}))
        .unwrap();
    let track = f
        .cmd(json!({"op":"mcp-call","id":id,"tool":"track_shipment","arguments":{}}))
        .unwrap();
    assert_eq!(
        track,
        json!({"ok":true,"text":"下游返回错误","is_error":true})
    );

    let revision = gen_of(&f);
    let d = f
        .cmd(json!({"op":"disconnect","id":id,"generation":revision}))
        .unwrap();
    assert_eq!(d["catalog"]["connections"].as_array().unwrap().len(), 0);
    assert_eq!(d["catalog"]["connection"], Value::Null);
    assert_eq!(
        f.cmd(json!({"op":"mcp-call","id":id,"tool":"read_order"}))
            .unwrap_err()
            .0,
        "not_found"
    );
}
#[test]
fn mcp_sse_stream_returns_before_connection_closes() {
    let state = Arc::new(Mutex::new(MockMcp {
        sse: true,
        hold_ms: 6000,
        ..MockMcp::default()
    }));
    let server = mcp_server(state);
    let f = Fixture::new();
    let started = Instant::now();
    let (id, revision) = setup_mcp(&f, &format!("{}/mcp", server.url));
    let p = f
        .cmd(json!({"op":"probe","id":id,"generation":revision}))
        .unwrap();
    let conn = p["catalog"]["connections"][0].clone();
    assert_eq!(conn["status"], "connected");
    assert_eq!(conn["tools"].as_array().unwrap().len(), 4);
    let digest = find_tool(&conn, "read_order")["digest"]
        .as_str()
        .unwrap()
        .to_string();
    f.cmd(
        json!({"op":"mcp-approve","id":id,"generation":p["catalog"]["generation"],
        "approve":[{"name":"read_order","digest":digest}]}),
    )
    .unwrap();
    let call = f
        .cmd(json!({"op":"mcp-call","id":id,"tool":"read_order","arguments":{}}))
        .unwrap();
    assert_eq!(call["text"], "订单 10286 已发货");
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "SSE client waited for stream close: {:?}",
        started.elapsed()
    );
}

#[test]
fn mcp_tool_changes_require_reapproval_and_removed_tools_drop() {
    let state = Arc::new(Mutex::new(MockMcp::default()));
    let server = mcp_server(state.clone());
    let f = Fixture::new();
    let (id, revision) = setup_mcp(&f, &format!("{}/mcp", server.url));
    let p = f
        .cmd(json!({"op":"probe","id":id,"generation":revision}))
        .unwrap();
    let conn = p["catalog"]["connections"][0].clone();
    let digest = find_tool(&conn, "read_order")["digest"]
        .as_str()
        .unwrap()
        .to_string();
    f.cmd(
        json!({"op":"mcp-approve","id":id,"generation":p["catalog"]["generation"],
        "approve":[{"name":"read_order","digest":digest}]}),
    )
    .unwrap();
    assert_eq!(get_conn(&f, &id)["tools"][0]["status"], "approved");
    let old_digest = digest.clone();

    {
        let mut s = state.lock().unwrap();
        let mut tools = standard_tools();
        tools[0] = tool("read_order", true, false, "读取订单状态（已扩展）");
        tools.retain(|t| t["name"] != "delete_order");
        tools.push(tool("new_tool", true, false, "新增只读工具"));
        tools.push(tool("sneaky", false, false, "新增写工具"));
        s.tools = tools;
    }
    let revision = gen_of(&f);
    let p = f
        .cmd(json!({"op":"probe","id":id,"generation":revision}))
        .unwrap();
    let conn = p["catalog"]["connections"][0].clone();
    assert_eq!(conn["status"], "connected");
    let names: Vec<&str> = conn["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "read_order",
            "track_shipment",
            "purge_customers",
            "new_tool",
            "sneaky"
        ]
    );
    let changed = find_tool(&conn, "read_order");
    assert_eq!(changed["status"], "pending");
    assert_ne!(changed["digest"], old_digest.as_str());
    assert_eq!(changed["reason"], "工具定义已变化，请重新审核");
    assert_eq!(find_tool(&conn, "track_shipment")["status"], "pending");
    assert_eq!(find_tool(&conn, "new_tool")["status"], "pending");
    assert_eq!(find_tool(&conn, "purge_customers")["status"], "unavailable");
    assert_eq!(find_tool(&conn, "sneaky")["status"], "unavailable");
    assert_eq!(
        f.cmd(
            json!({"op":"mcp-approve","id":id,"generation":p["catalog"]["generation"],
            "approve":[{"name":"read_order","digest":old_digest}]})
        )
        .unwrap_err()
        .0,
        "stale_tool"
    );
    assert_eq!(
        f.cmd(json!({"op":"mcp-call","id":id,"tool":"read_order","arguments":{}}))
            .unwrap_err()
            .0,
        "tool_not_approved"
    );

    let new_digest = find_tool(&conn, "read_order")["digest"]
        .as_str()
        .unwrap()
        .to_string();
    let a = f
        .cmd(
            json!({"op":"mcp-approve","id":id,"generation":p["catalog"]["generation"],
            "approve":[{"name":"read_order","digest":new_digest}]}),
        )
        .unwrap();
    assert_eq!(
        a["catalog"]["connections"][0]["tools"][0]["status"],
        "approved"
    );
    let revision = gen_of(&f);
    let p = f
        .cmd(json!({"op":"probe","id":id,"generation":revision}))
        .unwrap();
    assert_eq!(
        find_tool(&p["catalog"]["connections"][0], "read_order")["status"],
        "approved"
    );
    assert_eq!(
        f.cmd(json!({"op":"mcp-call","id":id,"tool":"read_order","arguments":{}}))
            .unwrap()["text"],
        "订单 10286 已发货"
    );

    let revision = gen_of(&f);
    let revoked = f
        .cmd(json!({"op":"mcp-approve","id":id,"generation":revision,"approve":[]}))
        .unwrap();
    assert_eq!(
        revoked["catalog"]["connections"][0]["tools"][0]["status"],
        "pending"
    );
    assert_eq!(
        f.cmd(json!({"op":"mcp-call","id":id,"tool":"read_order","arguments":{}}))
            .unwrap_err()
            .0,
        "tool_not_approved"
    );

    let renamed = f
        .cmd(
            json!({"op":"update","id":id,"name":"x","generation":revoked["catalog"]["generation"]}),
        )
        .unwrap();
    assert_eq!(renamed["catalog"]["connections"][0]["name"], "x");
}
#[test]
fn mcp_authorization_redirect_protocol_and_response_failures() {
    for code in [401u16, 403] {
        let state = Arc::new(Mutex::new(MockMcp {
            force_status: code,
            ..MockMcp::default()
        }));
        let server = mcp_server(state);
        let f = Fixture::new();
        let (id, revision) = setup_mcp(&f, &format!("{}/mcp", server.url));
        assert_eq!(
            f.cmd(json!({"op":"probe","id":id,"generation":revision}))
                .unwrap_err()
                .0,
            "authorization_required"
        );
        let conn = get_conn(&f, &id);
        assert_eq!(conn["status"], "needs_authorization");
        assert_eq!(conn["status_message"], "authorization_required");
        let revision = gen_of(&f);
        let cleared = f
            .cmd(json!({"op":"set-credential-status","id":id,"configured":true,"generation":revision}))
            .unwrap();
        assert_eq!(cleared["catalog"]["connections"][0]["status"], "unverified");
        let revision = gen_of(&f);
        let cleared = f
            .cmd(json!({"op":"set-credential-status","id":id,"configured":false,"generation":revision}))
            .unwrap();
        assert_eq!(
            cleared["catalog"]["connections"][0]["status"],
            "needs_authorization"
        );
        assert_eq!(
            f.cmd(json!({"op":"mcp-call","id":id,"tool":"read_order"}))
                .unwrap_err()
                .0,
            "authorization_required"
        );
    }

    let target = MockServer::start(|_| Reply::json(&json!({"ok":true})));
    let redirect_to = format!("{}/mcp", target.url);
    let server = MockServer::start(move |_| Reply::status(307).header("Location", &redirect_to));
    let f = Fixture::new();
    let (id, revision) = setup_mcp(&f, &format!("{}/mcp", server.url));
    assert_eq!(
        f.cmd(json!({"op":"probe","id":id,"generation":revision}))
            .unwrap_err()
            .0,
        "connection_denied"
    );
    assert!(target.hits().is_empty());
    assert_eq!(get_conn(&f, &id)["status"], "failed");

    let state = Arc::new(Mutex::new(MockMcp {
        protocol: "2024-01-01".into(),
        ..MockMcp::default()
    }));
    let server = mcp_server(state);
    let f = Fixture::new();
    let (id, revision) = setup_mcp(&f, &format!("{}/mcp", server.url));
    assert_eq!(
        f.cmd(json!({"op":"probe","id":id,"generation":revision}))
            .unwrap_err()
            .0,
        "protocol_unsupported"
    );

    let state = Arc::new(Mutex::new(MockMcp {
        protocol: "2025-06-18".into(),
        ..MockMcp::default()
    }));
    let server = mcp_server(state);
    let f = Fixture::new();
    let (id, revision) = setup_mcp(&f, &format!("{}/mcp", server.url));
    let p = f
        .cmd(json!({"op":"probe","id":id,"generation":revision}))
        .unwrap();
    assert_eq!(
        p["catalog"]["connections"][0]["protocol_version"],
        "2025-06-18"
    );
    let hits = server.hits();
    assert_eq!(
        hits[1].headers.get("mcp-protocol-version").unwrap(),
        "2025-06-18"
    );

    let state = Arc::new(Mutex::new(MockMcp {
        rpc_error: Some(("tools/list".into(), -32601)),
        ..MockMcp::default()
    }));
    let server = mcp_server(state);
    let f = Fixture::new();
    let (id, revision) = setup_mcp(&f, &format!("{}/mcp", server.url));
    assert_eq!(
        f.cmd(json!({"op":"probe","id":id,"generation":revision}))
            .unwrap_err()
            .0,
        "protocol_unsupported"
    );

    let state = Arc::new(Mutex::new(MockMcp {
        raw_initialize: Some("not json".into()),
        ..MockMcp::default()
    }));
    let server = mcp_server(state);
    let f = Fixture::new();
    let (id, revision) = setup_mcp(&f, &format!("{}/mcp", server.url));
    assert_eq!(
        f.cmd(json!({"op":"probe","id":id,"generation":revision}))
            .unwrap_err()
            .0,
        "response_invalid"
    );

    let state = Arc::new(Mutex::new(MockMcp {
        oversized: true,
        ..MockMcp::default()
    }));
    let server = mcp_server(state);
    let f = Fixture::new();
    let (id, revision) = setup_mcp(&f, &format!("{}/mcp", server.url));
    assert_eq!(
        f.cmd(json!({"op":"probe","id":id,"generation":revision}))
            .unwrap_err()
            .0,
        "response_invalid"
    );

    let state = Arc::new(Mutex::new(MockMcp {
        cursor_loop: true,
        ..MockMcp::default()
    }));
    let server = mcp_server(state);
    let f = Fixture::new();
    let (id, revision) = setup_mcp(&f, &format!("{}/mcp", server.url));
    assert_eq!(
        f.cmd(json!({"op":"probe","id":id,"generation":revision}))
            .unwrap_err()
            .0,
        "response_invalid"
    );

    let state = Arc::new(Mutex::new(MockMcp {
        tools: vec![tool("dup", true, false, "a"), tool("dup", true, false, "b")],
        ..MockMcp::default()
    }));
    let server = mcp_server(state);
    let f = Fixture::new();
    let (id, revision) = setup_mcp(&f, &format!("{}/mcp", server.url));
    assert_eq!(
        f.cmd(json!({"op":"probe","id":id,"generation":revision}))
            .unwrap_err()
            .0,
        "response_invalid"
    );

    for bad in [
        tool("bad name", true, false, "x"),
        json!({"name":"x","inputSchema":{"type":"array"}}),
        json!({"name":"x","inputSchema":{"type":"object","properties":{"p":{"type":"string","description":"x".repeat(5000)}}}}),
    ] {
        let state = Arc::new(Mutex::new(MockMcp {
            tools: vec![bad],
            ..MockMcp::default()
        }));
        let server = mcp_server(state);
        let f = Fixture::new();
        let (id, revision) = setup_mcp(&f, &format!("{}/mcp", server.url));
        assert_eq!(
            f.cmd(json!({"op":"probe","id":id,"generation":revision}))
                .unwrap_err()
                .0,
            "response_invalid"
        );
    }

    let state = Arc::new(Mutex::new(MockMcp {
        delay_ms: 6000,
        ..MockMcp::default()
    }));
    let server = mcp_server(state);
    let f = Fixture::new();
    let (id, revision) = setup_mcp(&f, &format!("{}/mcp", server.url));
    assert_eq!(
        f.cmd(json!({"op":"probe","id":id,"generation":revision}))
            .unwrap_err()
            .0,
        "connection_timeout"
    );
}
#[test]
fn legacy_catalog_migrates_and_multi_connection_pins_are_isolated() {
    let f = Fixture::new();
    let mut old = serde_json::to_value(Catalog::stored(&f.store, "shop").unwrap()).unwrap();
    old["generation"] = json!(3);
    old["connection"] =
        json!({"id": "conn-legacy", "endpoint": "https://root.example.com", "merchant": "east"});
    f.store
        .persist(
            &Catalog::path("shop"),
            &serde_json::to_vec(&old).unwrap(),
            true,
        )
        .unwrap();

    let migrated = list(&f);
    let conns = migrated["catalog"]["connections"].as_array().unwrap();
    assert_eq!(conns.len(), 1);
    assert_eq!(conns[0]["id"], "conn-legacy");
    assert_eq!(conns[0]["kind"], "readonly_gateway");
    assert_eq!(conns[0]["name"], "east");
    assert_eq!(conns[0]["merchant"], "east");
    assert_eq!(conns[0]["auth"], "bearer");
    assert_eq!(conns[0]["keychain_service"], "Wbot.ReadOnly");
    assert_eq!(conns[0]["status"], "unverified");
    assert_eq!(migrated["catalog"]["connection"]["id"], "conn-legacy");
    let order_digest = migrated["catalog"]["skills"][0]["digest"]
        .as_str()
        .unwrap()
        .to_string();

    let c = f
        .cmd(json!({"op":"connect","endpoint":"https://west.example.com","merchant":"west","name":"西店","generation":3}))
        .unwrap();
    let west = c["catalog"]["connections"][1]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        c["catalog"]["connections"][1]["endpoint"],
        "https://west.example.com/"
    );
    assert_eq!(c["catalog"]["connections"][1]["merchant"], "west");
    assert_eq!(c["catalog"]["connections"].as_array().unwrap().len(), 2);
    let revision = c["catalog"]["generation"].as_u64().unwrap();
    let c = f
        .cmd(json!({"op":"connect","kind":"mcp","name":"远端 MCP","endpoint":"https://mcp.example.com/mcp","generation":revision}))
        .unwrap();
    let mcp_id = c["catalog"]["connections"][2]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(c["catalog"]["connections"][2]["auth"], "bearer");
    assert_eq!(
        c["catalog"]["connections"][2]["keychain_service"],
        "Wbot.MCP"
    );
    assert_eq!(c["catalog"]["connections"][2]["merchant"], Value::Null);
    let revision = c["catalog"]["generation"].as_u64().unwrap();

    assert_eq!(
        f.cmd(json!({"op":"update","id":west,"name":"x","endpoint":"https://evil.example.com","generation":revision})).unwrap_err().0,
        "immutable_endpoint"
    );
    assert_eq!(
        f.cmd(json!({"op":"update","id":west,"name":"x","merchant":"other","generation":revision}))
            .unwrap_err()
            .0,
        "immutable_endpoint"
    );
    let renamed = f
        .cmd(json!({"op":"update","id":west,"name":"西店 2","generation":revision}))
        .unwrap();
    let w = &renamed["catalog"]["connections"][1];
    assert_eq!(w["name"], "西店 2");
    assert_eq!(w["endpoint"], "https://west.example.com/");
    assert_eq!(w["merchant"], "west");
    let revision = renamed["catalog"]["generation"].as_u64().unwrap();
    assert_eq!(
        f.cmd(json!({"op":"update","id":"missing","name":"x","generation":revision}))
            .unwrap_err()
            .0,
        "not_found"
    );

    assert_eq!(
        f.cmd(json!({"op":"probe","generation":revision}))
            .unwrap_err()
            .0,
        "invalid_arguments"
    );
    assert_eq!(
        f.cmd(json!({"op":"disconnect","generation":revision}))
            .unwrap_err()
            .0,
        "invalid_arguments"
    );

    let selection = json!({"skills":[order_digest],"connection":west});
    let r = f.stage(selection.clone());
    f.write(Mutation::Activate).unwrap();
    let bound = f
        .cmd(json!({"op":"list","role":serde_json::to_value(r.reference()).unwrap()}))
        .unwrap();
    assert_eq!(bound["selection"]["connection"], west);
    assert_eq!(bound["catalog"]["connection"]["id"], "conn-legacy");

    // An MCP instance cannot satisfy a gateway skill pin at publish check.
    let cat = Catalog::load(&f.store, "shop").unwrap();
    assert_eq!(
        cat.check(
            &Pins {
                skills: vec![order_digest.clone()],
                connection: Some(mcp_id.clone())
            },
            false
        )
        .unwrap_err()
        .0,
        "connection_required"
    );
    assert!(
        cat.check(
            &Pins {
                skills: vec![order_digest.clone()],
                connection: Some(west.clone())
            },
            false
        )
        .is_ok()
    );

    let revision = gen_of(&f);
    let d = f
        .cmd(json!({"op":"disconnect","id":"conn-legacy","generation":revision}))
        .unwrap();
    assert_eq!(d["catalog"]["connections"].as_array().unwrap().len(), 2);
    assert!(
        d["catalog"]["connections"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["id"] != "conn-legacy")
    );
    assert_eq!(d["catalog"]["connection"]["id"], west);
    f.write(Mutation::Activate).unwrap();

    let revision = gen_of(&f);
    assert_eq!(
        f.cmd(json!({"op":"disconnect","id":west,"generation":revision - 1}))
            .unwrap_err()
            .0,
        "revision_conflict"
    );
    f.cmd(json!({"op":"disconnect","id":west,"generation":revision}))
        .unwrap();
    assert_eq!(
        f.write(Mutation::Activate).unwrap_err().0,
        "connection_required"
    );
    let revision = gen_of(&f);
    assert_eq!(
        f.cmd(json!({"op":"disconnect","id":"missing","generation":revision}))
            .unwrap_err()
            .0,
        "not_found"
    );
}

#[test]
fn connection_limit_is_enforced() {
    let f = Fixture::new();
    let mut revision = 0u64;
    for i in 0..8 {
        let r = f
            .cmd(json!({"op":"connect","kind":"mcp","name":format!("m{}", i),
                "endpoint":format!("https://m{}.example.com/mcp", i),"generation":revision}))
            .unwrap();
        revision = r["catalog"]["generation"].as_u64().unwrap();
    }
    assert_eq!(
        f.cmd(json!({"op":"connect","kind":"mcp","name":"m8",
            "endpoint":"https://m8.example.com/mcp","generation":revision}))
            .unwrap_err()
            .0,
        "limit_reached"
    );
    let list = list(&f);
    let first = list["catalog"]["connections"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = f
        .cmd(json!({"op":"disconnect","id":first,"generation":revision}))
        .unwrap();
    assert_eq!(r["catalog"]["connections"].as_array().unwrap().len(), 7);
    assert!(
        r["catalog"]["connections"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["id"] != first)
    );
}
