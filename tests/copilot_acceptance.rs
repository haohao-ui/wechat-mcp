//! Isolated regression checks. No live WeChat, real customer data or model API.
use serde_json::{Value, json};
use std::{fs, path::PathBuf, sync::Arc};
use wechat_mcp::{
    accounts::AccountKey,
    foundation::{
        AgentOutcome, ExecutionMode, ToolContext, bridge::card_from_outcome, connector::*,
        copilot::*, knowledge::*, plugin::*, rag_plugin::KnowledgeRagPlugin, tools::*,
    },
    storage::Store,
};
struct Demo(PathBuf);
impl Demo {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!("wbot-qa-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&p).unwrap();
        Self(p)
    }
    fn db(&self) -> Arc<Store> {
        Store::open(&self.0.join("db.sqlite")).unwrap()
    }
    fn folder(&self, s: &str) -> PathBuf {
        let p = self.0.join(s);
        fs::create_dir_all(&p).unwrap();
        p
    }
}
impl Drop for Demo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn context(who: &str) -> ToolContext {
    ToolContext {
        platform: "wechat".into(),
        account_id: "mock".into(),
        workspace_id: "default".into(),
        active_recipient: Some(who.into()),
        mode: ExecutionMode::Copilot,
    }
}
struct Probe(ConnectorDescriptor);
impl Connector for Probe {
    fn descriptor(&self) -> &ConnectorDescriptor {
        &self.0
    }
    fn perform(&self, a: ConnectorAction) -> ConnectorFuture<'_> {
        Box::pin(async move {
            assert!(matches!(a, ConnectorAction::InspectActiveChat));
            Ok(json!({"data":{"recipient":"乙","text_lines":["乙的独立询价"]}}))
        })
    }
}
#[tokio::test]
async fn stale_recipient_must_stop_before_model() {
    let demo = Demo::new();
    let mut c = ConnectorRegistry::default();
    c.register(Arc::new(Probe(ConnectorDescriptor {
        key: AccountKey {
            platform: "wechat".into(),
            account_id: "mock".into(),
        },
        connector_type: "wechat_desktop".into(),
        binding_id: "test".into(),
        identity_verified: true,
        capabilities: ConnectorCapabilities {
            send_text: false,
            fill_input_only: true,
            send_file: false,
            active_chat_probe: true,
            visible_conversations: true,
            visible_messages: true,
            full_history: false,
            delivery_receipts: false,
            source: "mock".into(),
        },
    })))
    .unwrap();
    let rt = CopilotRuntime {
        store: demo.db(),
        connectors: Arc::new(c),
        tools: Arc::new(ToolRegistry::default()),
        plugins: Arc::new(PluginHost::default()),
        brain: Arc::new(|turn, _, _| {
            Box::pin(async move {
                panic!(
                    "Unexpected model input: contact={} text={}",
                    turn.contact.name, turn.text
                )
            })
        }),
    };
    let outcome = rt
        .handle_panel_event(
            &context("甲"),
            PanelInboundEvent::QuickAction {
                recipient: "甲".into(),
                action: "summarize".into(),
            },
            "2026-12-31",
        )
        .await;
    assert!(outcome.is_err());
}
#[tokio::test]
async fn deleted_price_must_disappear_after_sync() {
    let d = Demo::new();
    let s = d.db();
    let p = d.folder("prices");
    let file = p.join("p.md");
    fs::write(&file, "LX842 13.80 CNY").unwrap();
    let ing = KnowledgeIngestor::new(s.clone(), "default");
    ing.ingest_directory(&p).await.unwrap();
    assert_eq!(
        search_knowledge(&s, "default", "LX842", 5)
            .await
            .unwrap()
            .len(),
        1
    );
    fs::remove_file(file).unwrap();
    ing.ingest_directory(&p).await.unwrap();
    assert!(
        search_knowledge(&s, "default", "LX842", 5)
            .await
            .unwrap()
            .is_empty(),
        "Removed price remains retrievable"
    );
}
#[tokio::test]
async fn distinct_price_roots_must_not_overwrite() {
    let d = Demo::new();
    let s = d.db();
    let ing = KnowledgeIngestor::new(s.clone(), "default");
    for sku in ["LX842", "MX731"] {
        let p = d.folder(sku);
        fs::write(p.join("prices.md"), format!("{sku} 12.47 CNY")).unwrap();
        ing.ingest_directory(&p).await.unwrap();
    }
    let hits = search_knowledge(&s, "default", "LX842", 5).await.unwrap();
    assert!(
        hits.iter().any(|x| x.content.contains("LX842")),
        "Second prices.md replaced the first price table"
    );
}
#[tokio::test]
async fn local_only_file_must_stay_out_of_model_notes() {
    use std::os::unix::fs::MetadataExt;
    if std::env::var_os("WBOT_QA_ISOLATED").is_none() {
        let home = Demo::new();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .env("HOME", &home.0)
            .env("WBOT_QA_ISOLATED", &home.0)
            .args([
                "--exact",
                "local_only_file_must_stay_out_of_model_notes",
                "--nocapture",
            ])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert_eq!(
        Some(home.clone()),
        std::env::var_os("WBOT_QA_ISOLATED").map(PathBuf::from)
    );
    assert!(
        home.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("wbot-qa-")
    );
    assert!(!home.join("Wbot").exists());
    let d = Demo::new();
    let s = d.db();
    let p = d.folder("library");
    fs::write(p.join("public.md"), "LX842 product").unwrap();
    fs::write(p.join("internal.md"), "LX842 PRIVATE_COST").unwrap();
    let cfg = d.0.join("cfg.json");
    let state = d.folder("state");
    let meta = p.metadata().unwrap();
    let mount = json!({"path":p,"inode":meta.ino(),"device":meta.dev()});
    let config_value = json!({"schema_version":1,"host":"local","account_id":"mock","allowlist":[{"recipient":"甲","kind":"private"}],"state_dir":state,"execution_mode":"copilot"});
    fs::write(&cfg, config_value.to_string()).unwrap();
    let settings = json!({"folder":"test","generation":1,"templates":[],"output":null,"sources":[mount],"library":{"enabled":true,"roots":[mount],"grants":{"0/public.md":{"contacts":["甲"]}}}});
    fs::write(
        d.folder("state/agent-workspaces").join("fixture.json"),
        settings.to_string(),
    )
    .unwrap();
    let config = wechat_mcp::core::config::BotConfig::load(cfg).unwrap();
    let roots = wechat_mcp::foundation::bridge::discover_agent_knowledge_roots(&config);
    assert_eq!(roots, vec![p.clone()]);
    wechat_mcp::foundation::bridge::sync_agent_knowledge(&config, &s).await;
    let mut registry = ToolRegistry::default();
    KnowledgeRagPlugin::new(s)
        .register_tools(&mut registry)
        .unwrap();
    let res = registry
        .execute(&context("甲"), "search_knowledge", json!({"query":"LX842"}))
        .await
        .unwrap();
    assert!(res.to_string().contains("product"));
    assert!(
        !res.to_string().contains("PRIVATE_COST"),
        "Unshared document exposed by model tool"
    );
}
#[tokio::test]
async fn export_must_preserve_existing_file() {
    let d = Demo::new();
    let p = d.folder("out");
    let file = p.join("order.csv");
    fs::write(&file, "previous").unwrap();
    let _ = ExportOrderTableTool::new(p)
        .execute(
            &context("甲"),
            json!({"filename":"order","headers":["sku"],"rows":[["LX842"]]}),
        )
        .await;
    assert_eq!(fs::read_to_string(file).unwrap(), "previous");
}
#[tokio::test]
async fn direct_reply_must_also_warn_on_commitments() {
    let d = Demo::new();
    let p = KnowledgeRagPlugin::new(d.db());
    let checked = p
        .after_outcome(
            &context("甲"),
            AgentOutcome::DirectReply {
                text: "保证今天全额退款".into(),
            },
        )
        .await
        .unwrap();
    let card: Value = card_from_outcome("甲", "test", &checked);
    assert!(
        card["suggestions"][0]["risk_warning"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "No risk warning for direct reply"
    );
}
