use std::{fs, path::PathBuf, sync::Arc};

use anyhow::Result;
use serde_json::{Value, json};

use crate::{accounts::AccountKey, brain::Turn, storage::Store};

use super::{
    AgentOutcome, DraftSuggestion, ExecutionMode, ToolContext,
    connector::{
        Connector, ConnectorAction, ConnectorCapabilities, ConnectorDescriptor, ConnectorFuture,
        ConnectorRegistry,
    },
    knowledge::{
        ExtractedCase, KnowledgeIngestor, StyleProfile, record_human_feedback_case, sanitize_pii,
        search_dialogue_cases, search_knowledge, upsert_style_profile,
    },
    plugin::{AgentPlugin, PluginFuture, PluginHost, PluginMetadata},
    rag_plugin::KnowledgeRagPlugin,
    skills::SkillLoader,
    tools::{AgentTool, ToolFuture, ToolRegistry, ToolSafetyLevel, ToolSpec},
};

struct MockTool {
    spec: ToolSpec,
}

impl AgentTool for MockTool {
    fn spec(&self) -> &ToolSpec {
        &self.spec
    }

    fn execute<'a>(&'a self, ctx: &'a ToolContext, args: Value) -> ToolFuture<'a> {
        Box::pin(async move {
            Ok(json!({
                "tool": self.spec.name,
                "mode": ctx.mode,
                "args": args,
            }))
        })
    }
}

struct MockConnector {
    desc: ConnectorDescriptor,
}

impl Connector for MockConnector {
    fn descriptor(&self) -> &ConnectorDescriptor {
        &self.desc
    }

    fn perform(&self, action: ConnectorAction) -> ConnectorFuture<'_> {
        Box::pin(async move {
            if matches!(action, ConnectorAction::InspectActiveChat) {
                return Ok(json!({
                    "data": {
                        "recipient": "客户091802-shelly",
                        "text_lines": ["报价单做好了吗"]
                    }
                }));
            }
            Ok(json!({"performed": action}))
        })
    }
}

struct MockPlugin {
    meta: PluginMetadata,
}

impl AgentPlugin for MockPlugin {
    fn metadata(&self) -> &PluginMetadata {
        &self.meta
    }

    fn register_tools(&self, registry: &mut ToolRegistry) -> Result<()> {
        registry.register(Arc::new(MockTool {
            spec: ToolSpec {
                name: "search_knowledge".into(),
                description: "检索业务知识与历史沟通案例".into(),
                input_schema: json!({"type": "object"}),
                safety: ToolSafetyLevel::ReadOnly,
                allowed_modes: vec![ExecutionMode::Autonomous, ExecutionMode::Copilot],
            },
        }))
    }

    fn before_turn<'a>(&'a self, _ctx: &'a ToolContext, mut turn: Turn) -> PluginFuture<'a, Turn> {
        Box::pin(async move {
            turn.notes.push(json!({"plugin": self.meta.id}));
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
                    suggestions.push(DraftSuggestion {
                        label: "插件追加".into(),
                        scenario: None,
                        reply_text: "已附加风控检查".into(),
                        risk_warning: None,
                    });
                    Ok(AgentOutcome::CopilotCard {
                        next_steps,
                        suggestions,
                        task_result,
                    })
                }
                other => Ok(other),
            }
        })
    }
}

#[tokio::test]
async fn migration_v3_creates_knowledge_and_fts_tables() {
    let store = Store::memory();
    let count: i64 = store
        .run(|conn| {
            conn.execute(
                "INSERT INTO knowledge_docs(doc_id, workspace_id, source_path, content_hash, category, title, content, active, updated_at) VALUES('d1', 'default', 'docs/price.md', 'abc', 'fact', '报价单', '标准版 2万', 1, 100)",
                [],
            )?;
            conn.execute(
                "INSERT INTO knowledge_docs_fts(doc_id, title, content) VALUES('d1', '报价单', '标准版 2万')",
                [],
            )?;
            let found: i64 = conn.query_row(
                "SELECT count(*) FROM knowledge_docs_fts WHERE knowledge_docs_fts MATCH '报价单'",
                [],
                |row| row.get(0),
            )?;
            Ok(found)
        })
        .await
        .unwrap();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn tool_registry_filters_and_enforces_execution_mode() {
    let mut registry = ToolRegistry::default();
    registry
        .register(Arc::new(MockTool {
            spec: ToolSpec {
                name: "export_quote_excel".into(),
                description: "按模板生成报价单表格".into(),
                input_schema: json!({"type": "object"}),
                safety: ToolSafetyLevel::WorkspaceWrite,
                allowed_modes: vec![ExecutionMode::Copilot],
            },
        }))
        .unwrap();

    assert!(registry.list_for_mode(ExecutionMode::Autonomous).is_empty());
    assert_eq!(registry.list_for_mode(ExecutionMode::Copilot).len(), 1);

    let auto_ctx = ToolContext {
        mode: ExecutionMode::Autonomous,
        workspace_id: "default".into(),
        platform: "wechat".into(),
        account_id: "work".into(),
        active_recipient: None,
    };
    let err = registry
        .execute(&auto_ctx, "export_quote_excel", json!({}))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("不允许在当前运行模式"));

    let copilot_ctx = ToolContext {
        mode: ExecutionMode::Copilot,
        ..auto_ctx
    };
    let res = registry
        .execute(&copilot_ctx, "export_quote_excel", json!({"client": "A"}))
        .await
        .unwrap();
    assert_eq!(res["tool"], "export_quote_excel");
}

#[test]
fn connector_registry_deduplicates_binding_and_account() {
    let mut registry = ConnectorRegistry::default();
    let caps = ConnectorCapabilities {
        send_text: true,
        fill_input_only: true,
        send_file: true,
        active_chat_probe: true,
        visible_conversations: true,
        visible_messages: true,
        full_history: false,
        delivery_receipts: false,
        source: "desktop_ocr".into(),
    };
    registry
        .register(Arc::new(MockConnector {
            desc: ConnectorDescriptor {
                key: AccountKey {
                    platform: "wechat".into(),
                    account_id: "work_a".into(),
                },
                connector_type: "wechat_desktop".into(),
                binding_id: "local-desktop:WeChat".into(),
                identity_verified: false,
                capabilities: caps.clone(),
            },
        }))
        .unwrap();

    let dup = registry.register(Arc::new(MockConnector {
        desc: ConnectorDescriptor {
            key: AccountKey {
                platform: "wechat".into(),
                account_id: "work_b".into(),
            },
            connector_type: "wechat_desktop".into(),
            binding_id: "local-desktop:WeChat".into(),
            identity_verified: false,
            capabilities: caps,
        },
    }));
    assert!(dup.is_err());
    assert_eq!(registry.list().len(), 1);
}

#[test]
fn skill_loader_discovers_repo_skills_and_blocks_traversal() {
    let repo_skills = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("skills");
    let loader = SkillLoader::new(vec![repo_skills]);
    let manifests = loader.discover().unwrap();
    let names: Vec<_> = manifests.iter().map(|m| m.name.as_str()).collect();
    assert!(names.contains(&"wechat-operator"));
    assert!(names.contains(&"wechat-article"));

    let operator = manifests
        .iter()
        .find(|m| m.name == "wechat-operator")
        .unwrap();
    let content = loader.load_content(operator, None).unwrap();
    assert!(content.contains("个人微信操作"));

    let traversal = loader.load_content(operator, Some("../../Cargo.toml"));
    assert!(traversal.is_err());
}

#[tokio::test]
async fn plugin_host_registers_tools_and_runs_lifecycle_hooks() {
    let mut tools = ToolRegistry::default();
    let mut host = PluginHost::default();
    host.register(
        Arc::new(MockPlugin {
            meta: PluginMetadata {
                id: "knowledge-rag".into(),
                version: "0.1.0".into(),
                description: "共享知识库与案例检索插件".into(),
            },
        }),
        &mut tools,
    )
    .unwrap();

    assert_eq!(tools.list_for_mode(ExecutionMode::Autonomous).len(), 1);
    assert_eq!(host.list().len(), 1);

    let ctx = ToolContext {
        mode: ExecutionMode::Copilot,
        workspace_id: "default".into(),
        platform: "wechat".into(),
        account_id: "work".into(),
        active_recipient: Some("客户091802-shelly".into()),
    };

    let turn = Turn {
        turn_id: "t1".into(),
        account_id: "work".into(),
        contact: Default::default(),
        text: "报价是多少".into(),
        mode: "copilot".into(),
        chat_kind: "private".into(),
        context: vec![],
        images: vec![],
        files: vec![],
        notes: vec![],
        failed: vec![],
        image_count: None,
        earlier_images: 0,
        max_attachment_mb: 50,
        snapshot: None,
        media_refs: vec![],
    };
    let turn = host.run_before_turn(&ctx, turn).await.unwrap();
    assert_eq!(turn.notes.len(), 1);

    let outcome = AgentOutcome::CopilotCard {
        next_steps: vec![],
        suggestions: vec![],
        task_result: None,
    };
    let outcome = host.run_after_outcome(&ctx, outcome).await.unwrap();
    match outcome {
        AgentOutcome::CopilotCard { suggestions, .. } => assert_eq!(suggestions.len(), 1),
        _ => panic!("expected CopilotCard"),
    }
}

#[test]
fn sanitize_pii_masks_phone_email_and_long_ids() {
    let phone = format!("13{:09}", 0);
    let raw = format!("联系示例用户 {phone}，邮箱 test.user@example.com，账号 6222021234567890123");
    let clean = sanitize_pii(&raw);
    assert!(!clean.contains(&phone));
    assert!(!clean.contains("test.user@example.com"));
    assert!(!clean.contains("6222021234567890123"));
    assert!(clean.contains("[手机号]"));
    assert!(clean.contains("[邮箱]"));
    assert!(clean.contains("[敏感编号]"));
}

#[tokio::test]
async fn knowledge_search_matches_quote_table_by_model_and_chinese_terms() {
    let store = Store::memory();
    let dir = std::env::temp_dir().join(format!("wechat-mcp-kb-quote-{}", uuid::Uuid::new_v4()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("追问报价-LX842.md"),
        "型号 | 产品名称 | 100个 | 500个 | 1000个 | 币种 | 有效期至\n\
         LX843 | 枫露随行杯 | 15 | 14.5 | 13.8 | CNY | 2099-12-31\n\
         LX842 | 暮杉随行杯 | 13.8 | 12.47 | 10.21 | CNY | 2099-12-31\n",
    )
    .unwrap();
    let report = KnowledgeIngestor::new(store.clone(), "default")
        .ingest_directory(&dir)
        .await
        .unwrap();
    assert_eq!(report.ingested_docs, 1);

    // 真实会话上下文是中文长句 + 型号 + 数量，旧版整句匹配会漏召回。
    let chat_query = "为什么100 单价高了，这个增加是什么费用\n\
        请确认一个产品型号和采购数量（例如500个），我再为您核实单价和总价。\n\
        数量100 个的话，型号 LX842 的单价是13.80元，合计1380.00元。\n\
        关于为什么比600个的12.47元贵，先按100个确认还是等核实？";
    let docs = search_knowledge(&store, "default", chat_query, 5)
        .await
        .unwrap();
    assert!(!docs.is_empty(), "报价文档必须被召回");
    assert!(docs[0].title.contains("追问报价"));
    assert!(
        docs.iter()
            .any(|doc| doc.content.contains("LX842") && doc.content.contains("13.8"))
    );

    let docs = search_knowledge(&store, "default", "LX843 报价 500个", 5)
        .await
        .unwrap();
    assert!(docs[0].content.contains("LX843") && docs[0].content.contains("14.5"));

    // 仅泛泛问候不应召回业务文档
    let docs = search_knowledge(&store, "default", "您好", 5)
        .await
        .unwrap();
    assert!(docs.is_empty());

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn knowledge_ingestor_handles_docs_screenshots_and_incremental_skip() {
    let store = Store::memory();
    let dir = std::env::temp_dir().join(format!("wechat-mcp-kb-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("redline")).unwrap();
    fs::create_dir_all(dir.join("聊天案例")).unwrap();
    fs::create_dir_all(dir.join("截图")).unwrap();

    fs::write(
        dir.join("redline/承诺红线.md"),
        "涉及今天发货、财务今天开票等时效承诺必须先内部确认，不可随意答应。",
    )
    .unwrap();
    fs::write(
        dir.join("聊天案例/微信导出.txt"),
        format!("客户：能便宜点吗？我手机 13{:09}\n我方：老客户这边按阶梯价给您申请优惠，确认后发您报价单。", 0),
    )
    .unwrap();
    fs::write(dir.join("截图/成交1.png"), b"fake-png-bytes").unwrap();

    let ingestor =
        KnowledgeIngestor::new(store.clone(), "default").with_image_extractor(Arc::new(|_path| {
            Box::pin(async move {
                Ok(vec![ExtractedCase {
                    scene_tag: "截图成交".into(),
                    customer_text: "测试应该都没问题的吧".into(),
                    agent_reply: "测试流程我们已经跑通，具体排期我帮您拉群确认一下。".into(),
                    outcome: "推进中".into(),
                    tone: "专业稳重".into(),
                }])
            })
        }));

    let first = ingestor.ingest_directory(&dir).await.unwrap();
    assert_eq!(first.scanned_files, 3);
    assert_eq!(first.ingested_docs, 1);
    assert_eq!(first.ingested_cases, 2);
    assert!(first.errors.is_empty());

    // 二次扫描应全部命中哈希跳过
    let second = ingestor.ingest_directory(&dir).await.unwrap();
    assert_eq!(second.skipped_unchanged, 3);
    assert_eq!(second.ingested_docs, 0);
    assert_eq!(second.ingested_cases, 0);

    let docs = search_knowledge(&store, "default", "发货 开票", 5)
        .await
        .unwrap();
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0].category, "redline");

    let cases = search_dialogue_cases(&store, "default", "测试", 5)
        .await
        .unwrap();
    assert_eq!(cases.len(), 1);
    assert_eq!(cases[0].scene_tag, "截图成交");

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn rag_plugin_enriches_turn_and_flags_promise_risk_in_copilot_mode() {
    let store = Store::memory();
    upsert_style_profile(
        &store,
        &StyleProfile {
            workspace_id: "default".into(),
            industry: "企业 SaaS 交付".into(),
            style_guide: "称呼尊称您，先给明确结论再补充下一步确认事项".into(),
            terminology: vec!["AWB".into(), "阶梯报价".into()],
        },
    )
    .await
    .unwrap();

    record_human_feedback_case(
        &store,
        "default",
        "发票与开票",
        "发票还能开吗",
        "可以的，请核对一下开票抬头和税号还是之前那版吗？",
        "亲切专业",
    )
    .await
    .unwrap();

    let mut tools = ToolRegistry::default();
    let mut host = PluginHost::default();
    host.register(Arc::new(KnowledgeRagPlugin::new(store.clone())), &mut tools)
        .unwrap();

    let ctx = ToolContext {
        mode: ExecutionMode::Copilot,
        workspace_id: "default".into(),
        platform: "wechat".into(),
        account_id: "work_a".into(),
        active_recipient: Some("客户091802-shelly".into()),
    };

    // 写入长期记忆（仅 Copilot 模式允许）
    tools
        .execute(
            &ctx,
            "save_customer_memory",
            json!({ "fact_type": "payment", "content": "月结30天，需专票" }),
        )
        .await
        .unwrap();

    let turn = Turn {
        turn_id: "t2".into(),
        account_id: "work_a".into(),
        contact: Default::default(),
        text: "发票还能开吗".into(),
        mode: "copilot".into(),
        chat_kind: "private".into(),
        context: vec![],
        images: vec![],
        files: vec![],
        notes: vec![],
        failed: vec![],
        image_count: None,
        earlier_images: 0,
        max_attachment_mb: 50,
        snapshot: None,
        media_refs: vec![],
    };

    let enriched = host.run_before_turn(&ctx, turn).await.unwrap();
    let kinds: Vec<_> = enriched
        .notes
        .iter()
        .filter_map(|n| n.get("kind").and_then(Value::as_str))
        .collect();
    assert!(kinds.contains(&"style_profile"));
    assert!(kinds.contains(&"customer_memories"));
    assert!(kinds.contains(&"human_dialogue_cases"));

    let outcome = AgentOutcome::CopilotCard {
        next_steps: vec![],
        suggestions: vec![DraftSuggestion {
            label: "回复 1".into(),
            scenario: None,
            reply_text: "好的，财务今天给您安排开票。".into(),
            risk_warning: None,
        }],
        task_result: None,
    };

    let checked = host.run_after_outcome(&ctx, outcome).await.unwrap();
    match checked {
        AgentOutcome::CopilotCard { suggestions, .. } => {
            assert!(suggestions[0].risk_warning.is_some());
        }
        _ => panic!("expected CopilotCard"),
    }
}

#[tokio::test]
async fn copilot_runtime_executes_tool_loop_fills_input_and_learns_feedback() {
    use super::copilot::{
        CopilotBrainStep, CopilotRuntime, ExportOrderTableTool, PanelInboundEvent, ToolCallRequest,
    };
    use super::knowledge::get_daily_token_usage;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let store = Store::memory();
    let mut tools = ToolRegistry::default();
    let mut plugins = PluginHost::default();
    plugins
        .register(Arc::new(KnowledgeRagPlugin::new(store.clone())), &mut tools)
        .unwrap();

    let export_dir = std::env::temp_dir().join(format!("wechat-mcp-export-{}", std::process::id()));
    let _ = fs::remove_dir_all(&export_dir);
    tools
        .register(Arc::new(ExportOrderTableTool::new(export_dir.clone())))
        .unwrap();

    let mut connectors = ConnectorRegistry::default();
    connectors
        .register(Arc::new(MockConnector {
            desc: ConnectorDescriptor {
                key: AccountKey {
                    platform: "wechat".into(),
                    account_id: "work_a".into(),
                },
                connector_type: "wechat_desktop".into(),
                binding_id: "local-desktop:WeChat".into(),
                identity_verified: false,
                capabilities: ConnectorCapabilities {
                    send_text: true,
                    fill_input_only: true,
                    send_file: true,
                    active_chat_probe: true,
                    visible_conversations: true,
                    visible_messages: true,
                    full_history: false,
                    delivery_receipts: false,
                    source: "desktop_ocr".into(),
                },
            },
        }))
        .unwrap();

    let round_counter = Arc::new(AtomicUsize::new(0));
    let brain: super::copilot::CopilotBrainFn = {
        let round_counter = round_counter.clone();
        Arc::new(
            move |_turn: Turn, _tools: Vec<ToolSpec>, history: Vec<Value>| {
                let rc = round_counter.clone();
                Box::pin(async move {
                    let step_no = rc.fetch_add(1, Ordering::SeqCst);
                    if step_no == 0 {
                        Ok(CopilotBrainStep {
                            input_tokens: 1200,
                            output_tokens: 300,
                            tool_calls: vec![ToolCallRequest {
                                name: "export_order_table".into(),
                                arguments: json!({
                                    "filename": "shelly报价单",
                                    "headers": ["项目", "金额"],
                                    "rows": [["AWB课程", "20000"]]
                                }),
                            }],
                            outcome: None,
                        })
                    } else {
                        let exported_path =
                            history[0]["result"]["path"].as_str().unwrap().to_string();
                        Ok(CopilotBrainStep {
                            input_tokens: 800,
                            output_tokens: 250,
                            tool_calls: vec![],
                            outcome: Some(AgentOutcome::CopilotCard {
                                next_steps: vec![],
                                suggestions: vec![DraftSuggestion {
                                    label: "回复 1".into(),
                                    scenario: Some("发送报价".into()),
                                    reply_text: "报价单已整理好，今天给您发过去。".into(),
                                    risk_warning: None,
                                }],
                                task_result: Some(super::TaskResult {
                                    summary: "已导出报价单表格".into(),
                                    artifacts: vec![exported_path],
                                }),
                            }),
                        })
                    }
                })
            },
        )
    };

    let runtime = CopilotRuntime {
        store: store.clone(),
        connectors: Arc::new(connectors),
        tools: Arc::new(tools),
        plugins: Arc::new(plugins),
        brain,
    };

    let ctx = ToolContext {
        mode: ExecutionMode::Copilot,
        workspace_id: "default".into(),
        platform: "wechat".into(),
        account_id: "work_a".into(),
        active_recipient: Some("客户091802-shelly".into()),
    };

    let res = runtime
        .handle_panel_event(
            &ctx,
            PanelInboundEvent::CustomTask {
                recipient: "客户091802-shelly".into(),
                text: "把订单做成表格".into(),
            },
            "2026-12-31",
        )
        .await
        .unwrap();

    assert_eq!(res["usage"]["total_tokens"], 2550);
    assert!(
        res["outcome"]["suggestions"][0]["risk_warning"]
            .as_str()
            .unwrap()
            .contains("今天")
    );
    assert!(export_dir.join("shelly报价单.csv").is_file());

    let fill_res = runtime
        .handle_panel_event(
            &ctx,
            PanelInboundEvent::FillWechat {
                recipient: "客户091802-shelly".into(),
                text: "报价单已整理好，我马上发您。".into(),
                customer_prompt: "报价单做好了吗".into(),
            },
            "2026-12-31",
        )
        .await
        .unwrap();
    assert_eq!(fill_res["status"], "filled");

    // 仅填入输入框不等于人工确认发送：待确认草稿与已发布案例隔离，不进入案例检索。
    let cases = search_dialogue_cases(&store, "default", "报价单", 5)
        .await
        .unwrap();
    assert!(
        cases.is_empty(),
        "仅填入未实际发送的草稿不应进入案例检索或模型注入"
    );

    let daily = get_daily_token_usage(&store, "default", "2026-12-31")
        .await
        .unwrap();
    assert_eq!(daily.total_tokens, 2550);

    let _ = fs::remove_dir_all(&export_dir);
}

#[tokio::test]
async fn copilot_knowledge_sync_enforces_contact_grants_and_revocation() {
    use std::os::unix::fs::MetadataExt;
    let root = std::env::temp_dir().join(format!("wechat-mcp-kb-auth-{}", uuid::Uuid::new_v4()));
    let library = root.join("library");
    let state = root.join("state");
    fs::create_dir_all(&library).unwrap();
    fs::create_dir_all(state.join("agent-workspaces")).unwrap();
    fs::write(library.join("public.md"), "LX842 product").unwrap();
    fs::write(library.join("internal.md"), "LX842 PRIVATE_COST").unwrap();
    let meta = library.metadata().unwrap();
    let mount = json!({"path": library, "inode": meta.ino(), "device": meta.dev()});
    let cfg_path = root.join("cfg.json");
    fs::write(
        &cfg_path,
        json!({
            "schema_version": 1,
            "host": "local",
            "account_id": "mock",
            "allowlist": [{"recipient": "甲", "kind": "private"}],
            "state_dir": state,
            "execution_mode": "copilot"
        })
        .to_string(),
    )
    .unwrap();
    let settings_path = state.join("agent-workspaces/fixture.json");
    let write_settings = |grants: Value| {
        fs::write(
            &settings_path,
            json!({
                "folder": "test",
                "generation": 1,
                "templates": [],
                "output": null,
                "sources": [mount.clone()],
                "library": {"enabled": true, "roots": [mount.clone()], "grants": grants}
            })
            .to_string(),
        )
        .unwrap();
    };
    write_settings(json!({"0/public.md": {"contacts": ["甲"]}}));
    let config = crate::core::config::BotConfig::load(&cfg_path).unwrap();
    let store = Store::open(&root.join("db.sqlite")).unwrap();
    crate::foundation::bridge::sync_agent_knowledge(&config, &store).await;
    let allowed = super::knowledge::search_knowledge_for_contact(
        &store,
        "default",
        "wechat",
        "mock",
        "甲",
        Some(&config.state_dir),
        "LX842",
        5,
    )
    .await
    .unwrap();
    assert!(allowed.iter().any(|doc| doc.content.contains("product")));
    assert!(
        allowed
            .iter()
            .all(|doc| !doc.content.contains("PRIVATE_COST"))
    );
    let denied = super::knowledge::search_knowledge_for_contact(
        &store,
        "default",
        "wechat",
        "mock",
        "乙",
        Some(&config.state_dir),
        "LX842",
        5,
    )
    .await
    .unwrap();
    assert!(
        denied.is_empty(),
        "未授权联系人不应看到授权给其他好友的文件"
    );

    // 撤权后再次同步，旧内容必须从模型检索中消失。
    write_settings(json!({}));
    crate::foundation::bridge::sync_agent_knowledge(&config, &store).await;
    let revoked = super::knowledge::search_knowledge_for_contact(
        &store,
        "default",
        "wechat",
        "mock",
        "甲",
        Some(&config.state_dir),
        "LX842",
        5,
    )
    .await
    .unwrap();
    assert!(revoked.is_empty(), "撤权文件仍可检索");
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn copilot_export_root_follows_active_agent_workspace() {
    use crate::core::brain_profiles::{canonical, sha256};
    let root =
        std::env::temp_dir().join(format!("wechat-mcp-export-root-{}", uuid::Uuid::new_v4()));
    let state = root.join("state");
    let home = root.join("home");
    fs::create_dir_all(state.join("agent-workspaces")).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::write(
        state.join("current-account.json"),
        json!({"account_id": "acct"}).to_string(),
    )
    .unwrap();
    fs::write(
        state.join("brain-bindings.json"),
        json!({"accounts": [{"account_id": "acct", "active": {"default": {"role_id": "role_test"}}}]})
            .to_string(),
    )
    .unwrap();
    let scope = sha256(&canonical(&("acct", "role_test")).unwrap());
    let settings = state.join("agent-workspaces").join(format!("{scope}.json"));
    fs::write(
        &settings,
        json!({
            "folder": "客服助手-abc",
            "generation": 1,
            "templates": [],
            "output": {"path": "/tmp/wbot-custom-out"},
            "sources": [],
            "library": {"enabled": false}
        })
        .to_string(),
    )
    .unwrap();
    let cfg_path = root.join("cfg.json");
    fs::write(
        &cfg_path,
        json!({
            "schema_version": 1,
            "host": "local",
            "account_id": "mock",
            "allowlist": [{"recipient": "甲", "kind": "private"}],
            "state_dir": state,
            "execution_mode": "copilot"
        })
        .to_string(),
    )
    .unwrap();
    let config = crate::core::config::BotConfig::load(&cfg_path).unwrap();
    assert_eq!(
        super::bridge::resolve_copilot_export_root_in(&config, &home),
        PathBuf::from("/tmp/wbot-custom-out")
    );
    fs::write(
        &settings,
        json!({
            "folder": "客服助手-abc",
            "generation": 1,
            "templates": [],
            "output": null,
            "sources": [],
            "library": {"enabled": false}
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(
        super::bridge::resolve_copilot_export_root_in(&config, &home),
        home.join("Downloads/Wbot/客服助手-abc")
    );
    let _ = fs::remove_dir_all(&root);
}

#[tokio::test]
async fn export_order_table_never_overwrites_existing_file() {
    use super::copilot::ExportOrderTableTool;
    use super::tools::AgentTool;
    let dir = std::env::temp_dir().join(format!("wechat-mcp-export-dup-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("order.csv"), "previous").unwrap();
    let tool = ExportOrderTableTool::new(dir.clone());
    let ctx = ToolContext {
        mode: ExecutionMode::Copilot,
        workspace_id: "default".into(),
        platform: "wechat".into(),
        account_id: "mock".into(),
        active_recipient: Some("甲".into()),
    };
    let args = json!({"filename": "order", "headers": ["sku"], "rows": [["LX842"]]});
    let first = tool.execute(&ctx, args.clone()).await.unwrap();
    assert_eq!(
        fs::read_to_string(dir.join("order.csv")).unwrap(),
        "previous"
    );
    assert!(first["path"].as_str().unwrap().ends_with("order-2.csv"));
    let second = tool.execute(&ctx, args).await.unwrap();
    assert!(second["path"].as_str().unwrap().ends_with("order-3.csv"));
    assert_eq!(
        fs::read_to_string(dir.join("order.csv")).unwrap(),
        "previous"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn copilot_knowledge_is_isolated_between_agent_workspaces() {
    use std::os::unix::fs::MetadataExt;
    let root = std::env::temp_dir().join(format!("wechat-mcp-kb-agent-{}", uuid::Uuid::new_v4()));
    let state = root.join("state");
    fs::create_dir_all(state.join("agent-workspaces")).unwrap();
    let workspace_a = "a".repeat(64);
    let workspace_b = "b".repeat(64);
    for (scope, body) in [
        (&workspace_a, "LX842 alpha 13.80 CNY"),
        (&workspace_b, "LX842 beta 99.00 CNY"),
    ] {
        let library = root.join(scope).join("library");
        fs::create_dir_all(&library).unwrap();
        fs::write(library.join("prices.md"), body).unwrap();
        let meta = library.metadata().unwrap();
        let mount = json!({"path": library, "inode": meta.ino(), "device": meta.dev()});
        fs::write(
            state.join("agent-workspaces").join(format!("{scope}.json")),
            json!({
                "folder": format!("role-{}", &scope[..4]),
                "generation": 1,
                "templates": [],
                "output": null,
                "sources": [mount.clone()],
                "library": {"enabled": true, "roots": [mount], "grants": {"0/prices.md": {"contacts": ["甲"]}}}
            })
            .to_string(),
        )
        .unwrap();
    }
    let cfg_path = root.join("cfg.json");
    fs::write(
        &cfg_path,
        json!({
            "schema_version": 1,
            "host": "local",
            "account_id": "mock",
            "allowlist": [{"recipient": "甲", "kind": "private"}],
            "state_dir": state,
            "execution_mode": "copilot"
        })
        .to_string(),
    )
    .unwrap();
    let config = crate::core::config::BotConfig::load(&cfg_path).unwrap();
    let store = Store::open(&root.join("db.sqlite")).unwrap();
    crate::foundation::bridge::sync_agent_knowledge(&config, &store).await;
    let a = super::knowledge::search_knowledge_for_contact(
        &store,
        &workspace_a,
        "wechat",
        "mock",
        "甲",
        Some(&config.state_dir),
        "LX842",
        5,
    )
    .await
    .unwrap();
    assert!(a.iter().any(|doc| doc.content.contains("alpha")));
    assert!(a.iter().all(|doc| !doc.content.contains("beta")));
    let b = super::knowledge::search_knowledge_for_contact(
        &store,
        &workspace_b,
        "wechat",
        "mock",
        "甲",
        Some(&config.state_dir),
        "LX842",
        5,
    )
    .await
    .unwrap();
    assert!(b.iter().any(|doc| doc.content.contains("beta")));
    assert!(b.iter().all(|doc| !doc.content.contains("alpha")));
    let _ = fs::remove_dir_all(&root);
}
