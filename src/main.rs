mod accounts;
mod adapters;
mod article;
pub mod brain;
mod clipboard;
pub mod core;
mod crm;
mod desktop;
mod domain;
pub mod foundation;
mod gateway;
mod interaction;
mod listeners;
mod mcp;
mod messaging;
mod resource_lock;
#[cfg(test)]
mod service_tests;
mod service_tools;
mod storage;
mod tools;
pub mod updater;
mod wechat;

use std::{collections::HashMap, sync::Arc};

use anyhow::{Context, Result};
use gateway::Gateway;
use mcp::{JsonRpcRequest, JsonRpcResponse};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    task::{AbortHandle, Id, JoinSet},
};
use tracing::info;

pub fn exit_code_for_serve_error(err: &anyhow::Error) -> i32 {
    let err_str = format!("{:#}", err);
    if err_str.contains("configuration error") || err_str.contains("failed to load config") {
        2
    } else {
        1
    }
}

fn main() -> Result<()> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--build-revision")) {
        println!("{}", option_env!("WBOT_RELEASE_COMMIT").unwrap_or("development"));
        return Ok(());
    }
    // Environment changes must happen before the multi-threaded runtime starts its worker threads.
    core::serve::ensure_locale();
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async_main())
}

async fn async_main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();

    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 {
        match args[1].as_str() {
            "--desktop-diagnostics" => {
                let result = desktop::runtime::shared().diagnostics().await;
                desktop::runtime::shared().shutdown().await;
                println!("{}", serde_json::to_string(&result?)?);
                return Ok(());
            }
            "serve-core" => {
                let mut config_path: Option<std::path::PathBuf> = None;
                let mut i = 2;
                while i < args.len() {
                    if args[i] == "--config" && i + 1 < args.len() {
                        config_path = Some(std::path::PathBuf::from(&args[i + 1]));
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                let Some(cfg_path) = config_path else {
                    eprintln!("error: serve-core requires --config <path>");
                    std::process::exit(2);
                };
                match core::serve::run_serve_core_with(
                    &cfg_path,
                    None,
                    core::serve::AccountSource::WeChat,
                )
                .await
                {
                    Ok(code) => std::process::exit(code),
                    Err(err) => {
                        eprintln!("{}", err);
                        let code = exit_code_for_serve_error(&err);
                        std::process::exit(code);
                    }
                }
            }
            "control" => {
                let code = core::control::run_control(&args[2..])?;
                std::process::exit(code);
            }
            "backup" => {
                let mut config_path: Option<std::path::PathBuf> = None;
                let mut out_dir: Option<std::path::PathBuf> = None;
                let mut i = 2;
                while i < args.len() {
                    if args[i] == "--config" && i + 1 < args.len() {
                        config_path = Some(std::path::PathBuf::from(&args[i + 1]));
                        i += 2;
                    } else if args[i] == "--out" && i + 1 < args.len() {
                        out_dir = Some(std::path::PathBuf::from(&args[i + 1]));
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                let Some(cfg_path) = config_path else {
                    eprintln!("error: backup requires --config <path>");
                    std::process::exit(2);
                };
                let config = match core::config::BotConfig::load(&cfg_path) {
                    Ok(cfg) => cfg,
                    Err(err) => {
                        eprintln!("configuration error in {}: {}", cfg_path.display(), err);
                        std::process::exit(2);
                    }
                };
                match core::backup::run_backup(&config, out_dir.as_deref()) {
                    Ok(out) => {
                        println!("Backup completed: {}", out.display());
                        std::process::exit(0);
                    }
                    Err(err) => {
                        eprintln!("Backup failed: {}", err);
                        std::process::exit(1);
                    }
                }
            }
            "restore" => {
                let mut config_path: Option<std::path::PathBuf> = None;
                let mut from_dir: Option<std::path::PathBuf> = None;
                let mut i = 2;
                while i < args.len() {
                    if args[i] == "--from" && i + 1 < args.len() {
                        from_dir = Some(std::path::PathBuf::from(&args[i + 1]));
                        i += 2;
                    } else if args[i] == "--config" && i + 1 < args.len() {
                        config_path = Some(std::path::PathBuf::from(&args[i + 1]));
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                let Some(from_path) = from_dir else {
                    eprintln!("error: restore requires --from <backup_dir>");
                    std::process::exit(2);
                };
                let cfg_path = match config_path {
                    Some(p) => p,
                    None => {
                        let (_, default_config, _) = core::control::locations();
                        default_config
                    }
                };
                let config = match core::config::BotConfig::load(&cfg_path) {
                    Ok(cfg) => cfg,
                    Err(err) => {
                        eprintln!("configuration error in {}: {}", cfg_path.display(), err);
                        std::process::exit(2);
                    }
                };
                match core::backup::run_restore(&from_path, &config) {
                    Ok(()) => {
                        println!(
                            "Restore completed successfully from {}",
                            from_path.display()
                        );
                        std::process::exit(0);
                    }
                    Err(err) => {
                        eprintln!("Restore failed: {}", err);
                        std::process::exit(1);
                    }
                }
            }
            "replay" => match core::replay::run_replay_cli(&args[2..]).await {
                Ok(code) => std::process::exit(code),
                Err(err) => {
                    eprintln!("{}", err);
                    std::process::exit(2);
                }
            },
            "ingest-knowledge" => {
                let mut dir: Option<std::path::PathBuf> = None;
                let mut db_path: Option<std::path::PathBuf> = None;
                let mut workspace: Option<String> = None;
                let mut i = 2;
                while i < args.len() {
                    if args[i] == "--dir" && i + 1 < args.len() {
                        dir = Some(std::path::PathBuf::from(&args[i + 1]));
                        i += 2;
                    } else if args[i] == "--db" && i + 1 < args.len() {
                        db_path = Some(std::path::PathBuf::from(&args[i + 1]));
                        i += 2;
                    } else if args[i] == "--workspace" && i + 1 < args.len() {
                        workspace = Some(args[i + 1].clone());
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                let Some(dir_path) = dir else {
                    eprintln!("error: ingest-knowledge requires --dir <path>");
                    std::process::exit(2);
                };
                let resolved_db = db_path
                    .or_else(|| {
                        std::env::var_os("MESSAGE_GATEWAY_DB").map(std::path::PathBuf::from)
                    })
                    .unwrap_or_else(|| {
                        std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                            .join("Library/Application Support/message-gateway/service.sqlite3")
                    });
                let store = storage::Store::open(&resolved_db)?;
                // 未显式指定 --workspace 时默认导入到当前激活账号+智能体对应的工作区，
                // 否则手工导入的资料不会出现在销售助手按智能体隔离后的检索范围内。
                let workspace = match workspace {
                    Some(explicit) => explicit,
                    None => {
                        let cfg_path = core::control::locations().1;
                        match core::config::BotConfig::load(&cfg_path) {
                            Ok(config) => {
                                foundation::bridge::active_copilot_workspace(&config.state_dir)
                            }
                            Err(_) => "default".to_string(),
                        }
                    }
                };
                let ingestor = foundation::knowledge::KnowledgeIngestor::new(store, workspace);
                let report = ingestor.ingest_directory(&dir_path).await?;
                println!("{}", serde_json::to_string_pretty(&report)?);
                return Ok(());
            }
            "copilot-status" => {
                let mut db_path: Option<std::path::PathBuf> = None;
                let mut i = 2;
                while i < args.len() {
                    if args[i] == "--db" && i + 1 < args.len() {
                        db_path = Some(std::path::PathBuf::from(&args[i + 1]));
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                let resolved_db = db_path
                    .or_else(|| {
                        std::env::var_os("MESSAGE_GATEWAY_DB").map(std::path::PathBuf::from)
                    })
                    .unwrap_or_else(|| {
                        std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                            .join("Library/Application Support/message-gateway/service.sqlite3")
                    });
                let store = storage::Store::open(&resolved_db)?;
                let mut tools = foundation::tools::ToolRegistry::default();
                let mut plugins = foundation::plugin::PluginHost::default();
                plugins.register(
                    Arc::new(foundation::rag_plugin::KnowledgeRagPlugin::new(store)),
                    &mut tools,
                )?;
                let export_root =
                    std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                        .join("Documents/微信销售助手导出");
                tools.register(Arc::new(foundation::copilot::ExportOrderTableTool::new(
                    export_root,
                )))?;
                let skill_roots = vec![
                    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("skills"),
                    std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                        .join(".wechat-mcp/skills"),
                    std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                        .join(".wechat-rpa/src/skills"),
                ];
                let skills = foundation::skills::SkillLoader::new(skill_roots).discover()?;
                let summary = json!({
                    "mode": foundation::ExecutionMode::Copilot,
                    "plugins": plugins.list(),
                    "tools": tools.list_for_mode(foundation::ExecutionMode::Copilot),
                    "skills": skills,
                });
                println!("{}", serde_json::to_string_pretty(&summary)?);
                return Ok(());
            }
            "copilot-check" => {
                let mut config_path: Option<std::path::PathBuf> = None;
                let mut db_path: Option<std::path::PathBuf> = None;
                let mut action = "suggest".to_string();
                let mut directive: Option<String> = None;
                let mut recipient: Option<String> = None;
                let mut i = 2;
                while i < args.len() {
                    match args[i].as_str() {
                        "--config" if i + 1 < args.len() => {
                            config_path = Some(std::path::PathBuf::from(&args[i + 1]));
                            i += 2;
                        }
                        "--db" if i + 1 < args.len() => {
                            db_path = Some(std::path::PathBuf::from(&args[i + 1]));
                            i += 2;
                        }
                        "--action" if i + 1 < args.len() => {
                            action = args[i + 1].clone();
                            i += 2;
                        }
                        "--text" if i + 1 < args.len() => {
                            directive = Some(args[i + 1].clone());
                            i += 2;
                        }
                        "--recipient" if i + 1 < args.len() => {
                            recipient = Some(args[i + 1].clone());
                            i += 2;
                        }
                        _ => i += 1,
                    }
                }
                let cfg_path = config_path.unwrap_or_else(|| core::control::locations().1);
                let config = core::config::BotConfig::load(&cfg_path)
                    .with_context(|| format!("configuration error in {}", cfg_path.display()))?;
                let gateway_db = db_path
                    .or_else(|| {
                        std::env::var_os("MESSAGE_GATEWAY_DB").map(std::path::PathBuf::from)
                    })
                    .unwrap_or_else(foundation::bridge::resolve_gateway_db);
                let runtime = foundation::bridge::build_copilot_runtime(&config, &gateway_db)?;
                let synced =
                    foundation::bridge::sync_agent_knowledge(&config, &runtime.store).await;
                eprintln!("knowledge_roots_synced={}", synced.len());
                let key = accounts::AccountKey {
                    platform: "wechat".into(),
                    account_id: config.account_id.clone(),
                };
                let connector = runtime.connectors.get(&key)?;
                let active = connector
                    .perform(foundation::connector::ConnectorAction::InspectActiveChat)
                    .await?;
                let active_data = active.get("data").cloned().unwrap_or(active);
                let resolved_recipient = recipient
                    .or_else(|| {
                        active_data
                            .get("recipient")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .unwrap_or_default();
                let ctx = foundation::ToolContext {
                    mode: foundation::ExecutionMode::Copilot,
                    workspace_id: foundation::bridge::active_copilot_workspace(&config.state_dir),
                    platform: "wechat".into(),
                    account_id: config.account_id.clone(),
                    active_recipient: (!resolved_recipient.is_empty())
                        .then_some(resolved_recipient.clone()),
                };
                let event = if let Some(text) = directive {
                    foundation::copilot::PanelInboundEvent::CustomTask {
                        recipient: resolved_recipient,
                        text,
                    }
                } else {
                    foundation::copilot::PanelInboundEvent::QuickAction {
                        recipient: resolved_recipient,
                        action,
                    }
                };
                let date = foundation::bridge::current_usage_date();
                let result = runtime.handle_panel_event(&ctx, event, &date).await?;
                let output = json!({
                    "active_chat": {
                        "recipient": active_data.get("recipient"),
                        "title": active_data.get("title"),
                        "window": active_data.get("window"),
                        "text_lines": active_data.get("text_lines"),
                    },
                    "result": result,
                });
                println!("{}", serde_json::to_string_pretty(&output)?);
                return Ok(());
            }
            _ => {}
        }
    }
    let gateway = Arc::new(Gateway::load()?);
    gateway
        .listeners
        .restore(&gateway.accounts, gateway.store.clone())
        .await?;
    info!(
        "消息网关启动，已注册 {} 个账号绑定",
        gateway.accounts.list().len()
    );
    let mut reader = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    let mut tasks = JoinSet::new();
    let mut task_keys: HashMap<Id, String> = HashMap::new();
    let mut pending: HashMap<String, Option<AbortHandle>> = HashMap::new();
    let mut input_open = true;
    let mut structured_content = false;

    while input_open || !tasks.is_empty() {
        tokio::select! {
            completed = tasks.join_next_with_id(), if !tasks.is_empty() => {
                match completed {
                    Some(Ok((task_id, (key, response)))) => {
                        task_keys.remove(&task_id);
                        if pending.remove(&key).is_some() {
                            send_response(&mut stdout, &response).await?;
                        }
                    }
                    Some(Err(error)) if error.is_cancelled() => {
                        task_keys.remove(&error.id());
                    }
                    Some(Err(error)) => {
                        let key = task_keys.remove(&error.id());
                        if error.is_panic() {
                            tracing::error!("isolated panicking MCP request task: {error}");
                            if let Some(key) = key {
                                let was_pending = pending.remove(&key).is_some();
                                if was_pending {
                                    if let Some(response) = task_panic_response(&key) {
                                        send_response(&mut stdout, &response).await?;
                                    } else {
                                        tracing::error!(
                                            "panicking task had an unparseable request id: {key:?}"
                                        );
                                    }
                                }
                            }
                            continue;
                        }
                        return Err(error.into());
                    }
                    None => {}
                }
            }
            line = reader.next_line(), if input_open => {
                let Some(line) = line? else {
                    input_open = false;
                    for handle in pending.values().flatten() { handle.abort(); }
                    pending.retain(|_, handle| handle.is_none());
                    gateway.listeners.shutdown().await;
                    continue;
                };
                if line.trim().is_empty() { continue; }
                let value: Value = match serde_json::from_str(&line) {
                    Ok(value) => value,
                    Err(_) => {
                        send_response(&mut stdout, &JsonRpcResponse::error(None, -32700, "Parse error")).await?;
                        continue;
                    }
                };
                let id = value.get("id").cloned();
                let valid_id = id.as_ref().is_none_or(|id| id.is_string() || id.as_i64().is_some() || id.as_u64().is_some());
                let request: JsonRpcRequest = match serde_json::from_value::<JsonRpcRequest>(value) {
                    Ok(request) if valid_id && request.jsonrpc == "2.0" => request,
                    _ => {
                        send_response(&mut stdout, &JsonRpcResponse::error(id.filter(|_| valid_id), -32600, "Invalid Request")).await?;
                        continue;
                    }
                };
                let Some(id) = request.id.clone() else {
                    if request.method == "notifications/cancelled"
                        && let Some(request_id) = request.params.as_ref().and_then(|params| params.get("requestId"))
                    {
                        let key = request_id.to_string();
                        if let Some(Some(handle)) = pending.get(&key) {
                            handle.abort();
                            pending.remove(&key);
                        }
                        // A send already admitted to the UI must finish clipboard cleanup.
                    }
                    continue;
                };
                let key = id.to_string();
                if pending.contains_key(&key) {
                    send_response(&mut stdout, &JsonRpcResponse::error(Some(id), -32600, "请求 ID 正在使用")).await?;
                    continue;
                }
                if tasks.len() >= 64 {
                    send_response(&mut stdout, &JsonRpcResponse::error(Some(id), -32000, "请求队列已满")).await?;
                    continue;
                }
                if request.method == "initialize" {
                    let client_version = request
                        .params
                        .as_ref()
                        .and_then(|params| params.get("protocolVersion"))
                        .and_then(Value::as_str);
                    let (_, enabled) = negotiate_protocol_version(client_version);
                    structured_content = enabled;
                }
                let can_cancel = is_cancellable(&request);
                let gateway = gateway.clone();
                let response_key = key.clone();
                let abort = tasks.spawn(async move {
                    let response = handle_request(request, &gateway, structured_content).await;
                    (response_key, response)
                });
                task_keys.insert(abort.id(), key.clone());
                pending.insert(key, can_cancel.then_some(abort));
            }
        }
    }
    gateway.listeners.shutdown().await;
    desktop::runtime::shared().shutdown().await;
    Ok(())
}

const SUPPORTED_PROTOCOL_VERSION: &str = "2025-06-18";
const FALLBACK_PROTOCOL_VERSION: &str = "2024-11-05";

fn is_valid_date(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() != 10 {
        return false;
    }
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return false;
    }
    let digits_valid = bytes[0..4].iter().all(|b| b.is_ascii_digit())
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
        && bytes[8..10].iter().all(|b| b.is_ascii_digit());
    if !digits_valid {
        return false;
    }
    let month: u32 = match s[5..7].parse() {
        Ok(m) => m,
        Err(_) => return false,
    };
    let day: u32 = match s[8..10].parse() {
        Ok(d) => d,
        Err(_) => return false,
    };
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

pub(crate) fn negotiate_protocol_version(client_version: Option<&str>) -> (&'static str, bool) {
    match client_version {
        Some(v) if is_valid_date(v) && v >= SUPPORTED_PROTOCOL_VERSION => {
            (SUPPORTED_PROTOCOL_VERSION, true)
        }
        _ => (FALLBACK_PROTOCOL_VERSION, false),
    }
}

fn is_cancellable(request: &JsonRpcRequest) -> bool {
    if request.method != "tools/call" {
        return false;
    }
    let Some(params) = request.params.as_ref() else {
        return false;
    };
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return false;
    };
    if matches!(
        name,
        "list_conversations" | "get_recent_sessions" | "wait_for_events" | article::TOOL
    ) {
        return true;
    }
    let navigates = params
        .get("arguments")
        .and_then(|args| args.get("recipient"))
        .and_then(Value::as_str)
        .is_some_and(|recipient| !recipient.trim().is_empty());
    // Contact search temporarily changes the clipboard and must reach cleanup.
    !navigates
        && matches!(
            name,
            "wait_for_message" | "wait_for_new_message" | "get_messages" | "read_chat_messages"
        )
}

fn task_panic_response(key: &str) -> Option<JsonRpcResponse> {
    let id = serde_json::from_str(key).ok()?;
    Some(JsonRpcResponse::error(Some(id), -32603, "Internal error"))
}

async fn send_response<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    response: &JsonRpcResponse,
) -> Result<()> {
    let body = serde_json::to_vec(response)?;
    writer.write_all(&body).await?;
    writer.write_all(b"\n").await?;
    writer.flush().await?;
    Ok(())
}

async fn handle_request(
    request: JsonRpcRequest,
    gateway: &Gateway,
    structured_content: bool,
) -> JsonRpcResponse {
    let id = request.id;
    let result = match request.method.as_str() {
        "initialize" => {
            let client_version = request
                .params
                .as_ref()
                .and_then(|params| params.get("protocolVersion"))
                .and_then(Value::as_str);
            let (protocol_version, _) = negotiate_protocol_version(client_version);
            json!({
                "protocolVersion": protocol_version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "wechat-mcp", "version": env!("CARGO_PKG_VERSION")},
            })
        }
        "ping" => json!({}),
        "tools/list" => tools::list_tools_with_legacy(gateway.legacy_tools),
        "tools/call" => {
            let Some(params) = request.params.as_ref().and_then(Value::as_object) else {
                return JsonRpcResponse::error(id, -32602, "tools/call params 必须是对象");
            };
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return JsonRpcResponse::error(id, -32602, "必须提供工具名称");
            };
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let mut result = gateway.call(name, args).await;
            if !structured_content {
                result.as_object_mut().unwrap().remove("structuredContent");
            }
            result
        }
        _ => return JsonRpcResponse::error(id, -32601, "Method not found"),
    };
    JsonRpcResponse::success(id, result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_does_not_interrupt_clipboard_search_or_send() {
        for (name, args, cancellable) in [
            ("wait_for_message", json!({}), true),
            ("wait_for_message", json!({"recipient":"someone"}), false),
            ("get_messages", json!({}), true),
            ("get_messages", json!({"recipient":"someone"}), false),
            ("list_conversations", json!({}), true),
            ("fetch_article", json!({"url":"x"}), true),
            ("send_message", json!({}), false),
            ("focus_wechat", json!({}), false),
        ] {
            let request = JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "tools/call".into(),
                params: Some(json!({"name":name,"arguments":args})),
            };
            assert_eq!(is_cancellable(&request), cancellable, "{name}");
        }
    }

    #[test]
    fn protocol_version_negotiation_handles_versions_and_invalid_strings() {
        // >= "2025-06-18" 返回 ("2025-06-18", true)
        assert_eq!(
            negotiate_protocol_version(Some("2025-11-25")),
            ("2025-06-18", true)
        );
        assert_eq!(
            negotiate_protocol_version(Some("2025-06-18")),
            ("2025-06-18", true)
        );

        // < "2025-06-18" 返回 ("2024-11-05", false)
        assert_eq!(
            negotiate_protocol_version(Some("2024-11-05")),
            ("2024-11-05", false)
        );
        assert_eq!(
            negotiate_protocol_version(Some("2025-01-01")),
            ("2024-11-05", false)
        );

        // 非法字符串校验
        for invalid in [
            "",
            "invalid",
            "2025-6-18",
            "2025-13-01",
            "2025-00-10",
            "2025-06-00",
            "2025-06-32",
            "2025/06/18",
            "latest",
            "2026-99-99",
            "2025-06-18-extra",
            "prefix-2025-06-18",
        ] {
            assert_eq!(
                negotiate_protocol_version(Some(invalid)),
                ("2024-11-05", false),
                "testing invalid: {invalid}"
            );
        }

        // None
        assert_eq!(negotiate_protocol_version(None), ("2024-11-05", false));
    }

    #[test]
    fn panicking_task_response_keeps_request_id() {
        let response = task_panic_response("\"req-1\"").expect("string id parses");
        assert_eq!(response.id, Some(json!("req-1")));
        assert_eq!(
            response.error.as_ref().map(|error| error.code),
            Some(-32603)
        );

        let numeric = task_panic_response("42").expect("numeric id parses");
        assert_eq!(numeric.id, Some(json!(42)));

        assert!(task_panic_response("not-json").is_none());
    }

    #[test]
    fn test_exit_code_distinguishes_config_and_runtime_errors() {
        use anyhow::anyhow;

        // 配置错误：必须返回退出码 2
        let cfg_err = anyhow!("configuration error in /path/to/config.json: missing account_id");
        assert_eq!(exit_code_for_serve_error(&cfg_err), 2);

        let load_err = anyhow!("failed to load config from /path/to/config.json");
        assert_eq!(exit_code_for_serve_error(&load_err), 2);

        // 运行时临时错误（文件锁、端口绑定、socket 争用、数据库 IO）：必须返回退出码 1
        let lock_err =
            anyhow!("state lock error in /path/to/state: Resource temporarily unavailable");
        assert_eq!(exit_code_for_serve_error(&lock_err), 1);

        let bind_err = anyhow!("failed to bind core.sock: Address already in use");
        assert_eq!(exit_code_for_serve_error(&bind_err), 1);

        let io_err = anyhow!("database io error: disk full");
        assert_eq!(exit_code_for_serve_error(&io_err), 1);
    }
}
