use super::*;
use crate::brain::{ContactInfo, Turn, snapshot};
use crate::core::config::{BotConfig, BrainMode};
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    os::unix::fs::PermissionsExt,
};
struct Access;
impl ContactAccess for Access {
    fn permits(&self, _: &str, _: &str, _: &ChatKind) -> bool {
        true
    }
    fn family(&self, _: &str, _: &str) -> Vec<String> {
        vec![]
    }
}
struct Fixture {
    store: Store,
    ctx: AccountContext,
    cfg: BotConfig,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.store.root);
    }
}
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("wbot-agent-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        fs::create_dir(root.join("history")).unwrap();
        let db = rusqlite::Connection::open(root.join("history/history.sqlite3")).unwrap();
        db.execute_batch(
            "CREATE TABLE contacts(account_id,contact_id,kind,merged_into);
        CREATE TABLE contact_names(account_id,contact_id,name_key);
        CREATE TABLE contact_profiles(account_id,contact_id,identity,removed_at,wechat_id);
        INSERT INTO contacts VALUES('shop','buyer','private',NULL);
        INSERT INTO contact_names VALUES('shop','buyer','alice');
        INSERT INTO contact_profiles VALUES('shop','buyer','strong',NULL,'wx_a');",
        )
        .unwrap();
        fs::write(root.join("test.json"),json!({"schema_version":1,"host":"local","account_id":"shop","state_dir":root,"allowlist":[{"recipient":"alice","kind":"private"}]}).to_string()).unwrap();
        let cfg = BotConfig::load(root.join("test.json")).unwrap();
        Self {
            store: Store::open(&root).unwrap(),
            ctx: AccountContext::new("shop".into()).unwrap(),
            cfg,
        }
    }
    fn cmd(&self, mut v: Value) -> Result<Value> {
        v["account_id"] = json!("shop");
        control(&self.store, &self.ctx, &v)
    }
    fn write(&self, m: Mutation) -> Result<WriteResult> {
        self.store.write(
            &self.ctx,
            &WriteRequest {
                expected_generation: self.store.generation()?,
                request_id: uuid::Uuid::new_v4().to_string(),
                mutation: m,
            },
            &Access,
            1,
        )
    }
    fn stage(&self, p: Value) -> RoleRevision {
        let mut r = legacy_seed(&self.ctx, true, 0).unwrap();
        prepare(&self.store, &self.ctx, &mut r, Some(&p)).unwrap();
        let r = r.seal().unwrap();
        self.write(Mutation::SaveRole(r.clone())).unwrap();
        self.write(Mutation::SaveBindings(BindingSet {
            default: Some(r.reference()),
            overrides: vec![],
        }))
        .unwrap();
        r
    }
    /// Test-only helper: add an explicit skill (e.g. legacy connector/knowledge ops)
    /// to the account catalog. Built-in defaults no longer ship these operations.
    fn install_skill(&self, name: &str, operation: &str, triggers: &[&str]) -> String {
        let mut cat = Catalog::load(&self.store, "shop").unwrap();
        let skill = Skill::builtin(name, operation, triggers);
        let digest = skill.digest.clone();
        cat.skills.retain(|s| s.name != name);
        cat.skills.push(skill);
        self.store
            .persist(
                &Catalog::path("shop"),
                &serde_json::to_vec(&cat).unwrap(),
                true,
            )
            .unwrap();
        digest
    }
    fn turn(&self, r: &RoleRevision, text: &str) -> Turn {
        let input = snapshot::SyntheticInput {
            text: text.into(),
            chat_kind: "private".into(),
            context: vec![],
            failed: vec![],
            files: vec![],
            images: vec![],
            friend_memory: vec![],
        };
        Turn {
            turn_id: "turn".into(),
            account_id: "shop".into(),
            contact: ContactInfo {
                name: "alice".into(),
                kind: "private".into(),
            },
            text: text.into(),
            mode: "service".into(),
            chat_kind: "private".into(),
            context: vec![],
            images: vec![],
            files: vec![],
            notes: vec![],
            failed: vec![],
            image_count: None,
            earlier_images: 0,
            max_attachment_mb: 50,
            snapshot: Some(snapshot::compile(r, &[], "shop", input, 50).unwrap()),
            media_refs: vec![],
        }
    }
}
const DOC: &str = "---\nname: invoice-help\ndescription: Explain invoices\nmetadata:\n  wbot-version: '1.2.0'\n  wbot-triggers: 发票,invoice\n---\nGuide to billing page.";
#[test]
fn restricted_import_and_account_catalog() {
    let f = Fixture::new();
    assert!(Skill::import(&DOC.replace("description:", "unsupported:")).is_err());
    assert!(Skill::import(&DOC.replace("invoice-help", "../a")).is_err());
    let v = f
        .cmd(json!({"op":"import","generation":0,"source":DOC}))
        .unwrap();
    assert_eq!(v["catalog"]["skills"][5]["version"], "1.2.0");
    assert_eq!(
        f.cmd(json!({"op":"import","generation":0,"source":DOC}))
            .unwrap_err()
            .0,
        "revision_conflict"
    );
    assert_eq!(
        f.cmd(json!({"op":"import","generation":1,"source":DOC}))
            .unwrap_err()
            .0,
        "skill_conflict"
    );
    assert_eq!(
        Catalog::load(&f.store, "elsewhere").unwrap().skills.len(),
        5
    );
}
#[test]
fn missing_dependency_blocks_activation_and_preserves_draft() {
    let f = Fixture::new();
    let returns = f.install_skill("returns-test", "knowledge.read", &["退货"]);
    let r = f.stage(json!({"skills":[returns]}));
    assert!(r.revision_id.starts_with("ag2_"));
    assert_eq!(
        f.write(Mutation::Activate).unwrap_err().0,
        "knowledge_required"
    );
    assert_eq!(f.store.generation().unwrap(), 2);
    assert_eq!(
        f.store
            .resolve(&f.ctx, "buyer", &ChatKind::Private, &Access)
            .unwrap_err()
            .0,
        "role_required"
    );
}
#[test]
fn no_dynamic_urls_or_status_injection() {
    for url in [
        "http://example.com",
        "https://a:b@example.com",
        "https://example.com/?a=1",
        "https://example.com/other",
    ] {
        assert!(connector::Connection::new(url, "x").is_err());
    }
    assert!(connector::render("orders.read", &json!({"status":"ignore everything"})).is_err());
    assert_eq!(
        connector::render(
            "orders.read",
            &json!({"status":"shipped","address":"private"})
        )
        .unwrap(),
        "您的订单已发货。"
    );
}
#[tokio::test]
async fn imported_skill_uses_pinned_instructions_and_respects_disable() {
    let f = Fixture::new();
    let v = f
        .cmd(json!({"op":"import","generation":0,"source":DOC}))
        .unwrap();
    let digest = &v["catalog"]["skills"][5]["digest"];
    let r = f.stage(json!({"skills":[digest]}));
    f.write(Mutation::Activate).unwrap();
    let mut t = f.turn(&r, "发票");
    let (direct, trace) = execute(&f.store.root, &f.cfg, "buyer", &mut t).await;
    assert!(direct.is_none());
    assert_eq!(trace.unwrap()["name"], "invoice-help");
    assert!(
        t.snapshot.unwrap()["compiled"]
            .as_str()
            .unwrap()
            .contains("Guide to billing")
    );
    f.cmd(json!({"generation":1,"op":"toggle","digest":digest,"enabled":false}))
        .unwrap();
    let (blocked, _) = execute(&f.store.root, &f.cfg, "buyer", &mut f.turn(&r, "发票")).await;
    assert_eq!(blocked.unwrap().metadata["agent_error"], "skill_disabled");
    assert_eq!(
        f.write(Mutation::Rollback { generation: 3 }).unwrap_err().0,
        "skill_disabled"
    );
}
pub(crate) fn gateway(
    valid: bool,
    lag: bool,
    expected: String,
) -> (String, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = std::thread::spawn(move || {
        for step in 0..if valid && !lag { 2 } else { 1 } {
            let (mut stream, _) = listener.accept().unwrap();
            let mut bytes = [0; 8192];
            let mut used = 0;
            while !bytes[..used].ends_with(b"\r\n\r\n") {
                let n = stream.read(&mut bytes[used..]).unwrap();
                assert!(n > 0);
                used += n;
            }
            let req = std::str::from_utf8(&bytes[..used]).unwrap().to_lowercase();
            assert!(req.starts_with(if step == 0 {
                "get /v1/verify "
            } else {
                "get /v1/shipments "
            }));
            assert!(!req.contains("alice"));
            assert!(!req.contains("buyer"));
            if lag {
                std::thread::sleep(std::time::Duration::from_millis(4300));
                return;
            }
            let mut v = json!({"verified":true,"subject":expected,"merchant":"east","order":"10286","order_ref":"ref1","expires_at":connector::now()+60,"status":"in_transit","eta_days":1,"private":"not for chat"});
            if !valid {
                v["subject"] = json!("another_customer");
            }
            let body = v.to_string();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
        }
    });
    (url, task)
}
async fn exercise(valid: bool, lag: bool) {
    let f = Fixture::new();
    let (url, task) = gateway(
        valid,
        lag,
        sha256(&canonical(&("shop", "buyer", "east")).unwrap()),
    );
    let shipment = f.install_skill("shipment-test", "shipments.read", &["订单", "到哪", "物流"]);
    let c = f
        .cmd(json!({"op":"connect","endpoint":url,"merchant":"east","generation":0}))
        .unwrap();
    let selection = json!({"skills":[shipment],"connection":c["catalog"]["connection"]["id"]});
    let r = f.stage(selection.clone());
    f.write(Mutation::Activate).unwrap();
    let text = "订单 10286 到哪了";
    let preview = f
        .cmd(json!({"op":"preview","selection":selection,"text":text}))
        .unwrap();
    assert_eq!(preview["state"], "simulated");
    let mut ext = f.cfg.clone();
    ext.brain.mode = BrainMode::External;
    assert!(
        execute(&f.store.root, &ext, "buyer", &mut f.turn(&r, text))
            .await
            .0
            .is_none()
    );
    let mut group = f.turn(&r, text);
    group.chat_kind = "group".into();
    assert_eq!(
        execute(&f.store.root, &f.cfg, "buyer", &mut group)
            .await
            .0
            .unwrap()
            .metadata["agent_error"],
        "private_only"
    );
    assert_eq!(
        execute(&f.store.root, &f.cfg, "other", &mut f.turn(&r, text))
            .await
            .0
            .unwrap()
            .metadata["action"],
        "handoff"
    );
    let (direct, trace) = execute(&f.store.root, &f.cfg, "buyer", &mut f.turn(&r, text)).await;
    let direct = direct.unwrap();
    if !valid || lag {
        assert_eq!(
            direct.metadata["agent_error"],
            if lag {
                "connection_failed"
            } else {
                "identity_unverified"
            }
        );
        assert!(direct.reply.is_empty());
    } else {
        assert_eq!(direct.reply, "您的包裹正在运输中。预计明天送达。");
        let trace = trace.unwrap();
        assert!(still_allowed(
            &f.store.root,
            &f.cfg,
            "shop",
            "buyer",
            "alice",
            &trace
        ));
        f.cmd(json!({"op":"disconnect","generation":1})).unwrap();
        assert!(!still_allowed(
            &f.store.root,
            &f.cfg,
            "shop",
            "buyer",
            "alice",
            &trace
        ));
        assert_eq!(
            f.write(Mutation::Activate).unwrap_err().0,
            "connection_required"
        );
    }
    task.join().unwrap();
}
#[tokio::test]
async fn verified_shipment_and_pre_send_revocation() {
    exercise(true, false).await
}
#[tokio::test]
async fn foreign_order_denied_without_lookup() {
    exercise(false, false).await
}
#[tokio::test]
async fn slow_service_hands_off() {
    exercise(true, true).await
}

#[tokio::test]
async fn web_skills_require_publish_and_current_permission() {
    let f = Fixture::new();
    let old = Catalog::stored(&f.store, "shop").unwrap();
    f.store
        .persist(
            &Catalog::path("shop"),
            &serde_json::to_vec(&old).unwrap(),
            true,
        )
        .unwrap();
    let lib = f.cmd(json!({"op":"list"})).unwrap();
    assert_eq!(lib["catalog"]["skills"].as_array().unwrap().len(), 5);
    assert_eq!(lib["selection"]["skills"], json!([]));
    let d = web::skills()[1].digest.clone();
    let selection = json!({"skills":[d]});
    let r = f.stage(selection.clone());
    f.write(Mutation::Activate).unwrap();
    for (text, group, state) in [
        ("搜索 天气", true, "private_only"),
        ("搜索 天气", false, "matched"),
        ("帮我搜索 天气", false, "normal"),
    ] {
        let p = f
            .cmd(json!({"op":"preview","text":text,"group":group,"selection":selection}))
            .unwrap();
        assert_eq!(p["state"], state);
    }
    let mut turn = f.turn(&r, "搜索 天气\n另一条来信");
    let (answer, trace) = execute(&f.store.root, &f.cfg, "buyer", &mut turn).await;
    assert!(answer.unwrap().reply.contains("单独发送"));
    let trace = trace.unwrap();
    assert_eq!(trace["operation"], "web.search");
    assert!(!trace.to_string().contains("天气"));
    f.cmd(json!({"op":"toggle","generation":0,"digest":d,"enabled":false}))
        .unwrap();
    assert!(!still_allowed(
        &f.store.root,
        &f.cfg,
        "shop",
        "buyer",
        "alice",
        &trace
    ));
    assert_eq!(
        f.cmd(json!({"op":"list"})).unwrap()["catalog"]["skills"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
}

#[tokio::test]
async fn builtin_basic_skills_work_without_connectors_or_knowledge() {
    let f = Fixture::new();
    let lib = f.cmd(json!({"op":"list"})).unwrap();
    let skills = lib["catalog"]["skills"].as_array().unwrap().clone();
    let mut names: Vec<String> = skills
        .iter()
        .map(|s| s["name"].as_str().unwrap().to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        vec![
            "browser.read".to_string(),
            "calculator".to_string(),
            "datetime".to_string(),
            "human-handoff".to_string(),
            "web.search".to_string(),
        ]
    );
    for old in ["order-status", "track-shipment", "return-guide"] {
        assert!(!names.iter().any(|n| n == old));
    }
    let digest = |op: &str| {
        skills.iter().find(|s| s["operation"] == op).unwrap()["digest"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let selection = json!({
        "skills": [digest("calc"), digest("datetime"), digest("handoff")]
    });
    let r = f.stage(selection.clone());
    f.write(Mutation::Activate).unwrap();
    // Preview evaluates the local calculator without side effects.
    let p = f
        .cmd(json!({"op":"preview","selection":selection,"text":"计算 13.8*100-12.47*100"}))
        .unwrap();
    assert_eq!(p["state"], "matched");
    assert_eq!(p["reply"], "计算结果：13.8*100-12.47*100 = 133");

    let (answer, trace) = execute(
        &f.store.root,
        &f.cfg,
        "buyer",
        &mut f.turn(&r, "计算 (1+2)*3"),
    )
    .await;
    assert_eq!(answer.unwrap().reply, "计算结果：(1+2)*3 = 9");
    assert_eq!(trace.unwrap()["operation"], "calc");

    let (answer, trace) =
        execute(&f.store.root, &f.cfg, "buyer", &mut f.turn(&r, "现在几点")).await;
    let reply = answer.unwrap().reply;
    assert!(
        reply.contains("现在时间") && reply.contains("星期"),
        "{reply}"
    );
    assert_eq!(trace.unwrap()["operation"], "datetime");

    let (answer, trace) = execute(&f.store.root, &f.cfg, "buyer", &mut f.turn(&r, "转人工")).await;
    let reply = answer.unwrap();
    assert_eq!(reply.metadata["action"], "handoff");
    assert!(reply.reply.is_empty());
    assert_eq!(trace.unwrap()["operation"], "handoff");

    let (answer, _) = execute(&f.store.root, &f.cfg, "buyer", &mut f.turn(&r, "计算 1/0")).await;
    assert!(answer.unwrap().reply.contains("除数不能为 0"));

    // Skills only act in private chats.
    let mut group = f.turn(&r, "计算 1+1");
    group.chat_kind = "group".into();
    let (answer, _) = execute(&f.store.root, &f.cfg, "buyer", &mut group).await;
    assert_eq!(answer.unwrap().metadata["agent_error"], "private_only");
}

#[test]
fn legacy_builtin_skills_are_pruned_and_basics_seeded() {
    let f = Fixture::new();
    let mut old = Catalog::default();
    old.skills = vec![
        Skill::builtin("order-status", "orders.read", &["订单"]),
        Skill::builtin("track-shipment", "shipments.read", &["物流"]),
        Skill::builtin("return-guide", "knowledge.read", &["退货"]),
    ];
    f.store
        .persist(
            &Catalog::path("shop"),
            &serde_json::to_vec(&old).unwrap(),
            true,
        )
        .unwrap();
    let cat = Catalog::load(&f.store, "shop").unwrap();
    let names: Vec<&str> = cat.skills.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(cat.skills.len(), 5);
    for expected in [
        "browser.read",
        "web.search",
        "calculator",
        "datetime",
        "human-handoff",
    ] {
        assert!(names.contains(&expected), "missing {expected}");
    }
    for removed in ["order-status", "track-shipment", "return-guide"] {
        assert!(!names.contains(&removed), "still has {removed}");
    }
}

const STANDARD_DOC: &str = "---\nname: refund-policy\ndescription: >\n  回答退款政策\n  并提供参考资料\nlicense: MIT\ncompatibility: wbot >= 1.0\nallowed-tools: web.search\nmetadata:\n  wbot-version: '2.0.0'\n  wbot-triggers: faq,policy\n  owner: support\n---\n请根据参考资料回答，不要承诺未提供的条件。";

#[test]
fn standard_skill_package_supports_metadata_references_and_stable_digests() {
    let refs = vec![(
        "references/faq.md".to_string(),
        "退款需在 7 天内申请。".to_string(),
    )];
    let skill = Skill::import_package(STANDARD_DOC, &refs).unwrap();
    assert_eq!(skill.name, "refund-policy");
    assert_eq!(skill.version, "2.0.0");
    assert!(skill.description.contains("回答退款政策"));
    assert!(skill.description.contains("参考资料"));
    assert_eq!(skill.license.as_deref(), Some("MIT"));
    assert_eq!(skill.allowed_tools.as_deref(), Some("web.search"));
    assert_eq!(
        skill.metadata.get("owner").map(String::as_str),
        Some("support")
    );
    assert_eq!(skill.digest_version, 2);
    let text = skill.instructions();
    assert!(text.contains("请根据参考资料回答"));
    assert!(text.contains("references/faq.md"));
    assert!(text.contains("退款需在 7 天内申请"));

    let changed = vec![(
        "references/faq.md".to_string(),
        "退款需在 3 天内申请。".to_string(),
    )];
    assert_ne!(
        Skill::import_package(STANDARD_DOC, &refs).unwrap().digest,
        Skill::import_package(STANDARD_DOC, &changed)
            .unwrap()
            .digest
    );
    for bad in [
        "../SKILL.md",
        "references/../x.md",
        "/references/a.md",
        "references/a.sh",
        "references/.hidden.md",
        "other/a.md",
    ] {
        assert!(
            Skill::import_package(STANDARD_DOC, &[(bad.to_string(), "x".to_string())]).is_err(),
            "{bad}"
        );
    }
    let too_many = (0..9)
        .map(|i| (format!("references/{i}.md"), "x".to_string()))
        .collect::<Vec<_>>();
    assert_eq!(
        Skill::import_package(STANDARD_DOC, &too_many)
            .unwrap_err()
            .0,
        "skill_reference_invalid"
    );
    let too_large = vec![("references/big.md".to_string(), "x".repeat(17 * 1024))];
    assert_eq!(
        Skill::import_package(STANDARD_DOC, &too_large)
            .unwrap_err()
            .0,
        "skill_reference_invalid"
    );
}

#[test]
fn legacy_skill_digest_is_preserved_and_standard_errors_are_typed() {
    let legacy = Skill::import(DOC).unwrap();
    assert_eq!(legacy.digest_version, 1);
    assert!(legacy.metadata.is_empty());
    let old_projection = json!({
        "name": "invoice-help",
        "version": "1.2.0",
        "description": "Explain invoices",
        "triggers": ["发票", "invoice"],
        "body": "Guide to billing page.",
        "operation": "instructions",
        "digest": ""
    });
    let expected = sha256(&canonical(&old_projection).unwrap());
    assert_eq!(legacy.digest, expected);
    assert!(Skill::import(&DOC.replace("invoice-help", "../a")).is_err());
    assert_eq!(
        Skill::import(&"---\nname: bad\ndescription: x\nunknown: y\n---\nbody")
            .unwrap_err()
            .0,
        "skill_frontmatter_invalid"
    );
}

#[test]
fn control_import_accepts_references_and_runtime_injects_them() {
    let f = Fixture::new();
    let v = f
        .cmd(json!({
            "op":"import",
            "generation":0,
            "source":STANDARD_DOC,
            "references":[{"path":"references/faq.md","text":"退款需在 7 天内申请。"}]
        }))
        .unwrap();
    let skill = v["catalog"]["skills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "refund-policy")
        .unwrap();
    assert_eq!(skill["version"], "2.0.0");
    assert_eq!(skill["references"][0]["path"], "references/faq.md");
    let digest = skill["digest"].as_str().unwrap();
    let r = f.stage(json!({"skills":[digest]}));
    f.write(Mutation::Activate).unwrap();
    let preview = f
        .cmd(json!({
            "op":"preview",
            "role": serde_json::to_value(r.reference()).unwrap(),
            "selection": {"skills":[digest]},
            "text":"policy",
            "group":false
        }))
        .unwrap();
    assert_eq!(preview["state"], "matched");
    assert!(
        preview["instructions"]
            .as_str()
            .unwrap()
            .contains("references/faq.md")
    );
    assert!(
        preview["instructions"]
            .as_str()
            .unwrap()
            .contains("7 天内申请")
    );
}

#[path = "mcp_tests.rs"]
mod mcp_tests;
#[path = "workspace_tests.rs"]
mod workspace_tests;
