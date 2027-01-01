use crate::core::brain_profiles as bp;
impl Fx {
    fn publish(&self, role: &str, model: &str) {
        let store = Store::open(&self.dir).unwrap();
        let ctx = AccountContext::new("acct".into()).unwrap();
        let mut r = bp::legacy_seed(&ctx, true, 1).unwrap();
        r.role_id = role.into();
        r.revision_id = format!("rev_{role}");
        r.model_ref = model.into();
        let live = r.seal().unwrap();
        let access = crate::core::control::ControlContactAccess {
            account_id: "acct".into(),
            brain_access: None,
            conn: None,
        };
        for mutation in [
            bp::Mutation::SaveRole(live.clone()),
            bp::Mutation::SaveBindings(bp::BindingSet {
                default: Some(live.reference()),
                overrides: vec![],
            }),
            bp::Mutation::Activate,
        ] {
            store
                .write(
                    &ctx,
                    &bp::WriteRequest {
                        mutation,
                        expected_generation: store.generation().unwrap(),
                        request_id: uuid::Uuid::new_v4().to_string(),
                    },
                    &access,
                    1,
                )
                .unwrap();
        }
    }
    fn record(&self, role: &str, cid: &str, mid: &str) {
        let cfg = qa_config(self);
        let job = MemoryJob {
            job_id: "test".into(),
            account_id: "acct".into(),
            role_id: role.into(),
            contact_id: cid.into(),
            epoch: 1,
            attempts: 1,
            from_seq: 0,
            to_seq: 10,
        };
        let (live, _) = resolve_job_model(&cfg, &self.history, &job).unwrap();
        let snapshot = json!({"account_id":"acct","role":{"role_id":role,"revision_id":live.revision_id,"content_sha256":live.content_sha256},"model_ref":live.model_ref});
        self.history
            .record_brain_turn_snapshot("acct", mid, cid, mid, &snapshot, &[mid.into()], &json!({}))
            .unwrap();
        self.history
            .update_brain_turn_decision(
                "acct",
                mid,
                &json!({"action":"send"}),
                &json!({}),
                Some(mid),
            )
            .unwrap();
        self.history
            .update_brain_turn_execution("acct", mid, &json!({"phase":"triggered"}))
            .unwrap();
    }
}
fn qa_config(fx: &Fx) -> BotConfig {
    let path = fx.dir.join("qa.json");
    std::fs::write(&path,json!({"schema_version":1,"host":"local","account_id":"acct","allowlist":[{"recipient":"林小满","kind":"private"},{"recipient":"阿哲","kind":"private"}],"state_dir":fx.dir}).to_string()).unwrap();
    BotConfig::load(path).unwrap()
}
fn qa_job(fx: &Fx, role: &str) {
    fx.publish(role, "config.model_config");
    fx.record(role, "c1", "m1");
    set_auto(&fx.history, "acct", role, true, 1).unwrap();
    assert!(enqueue_after_turn(&fx.history, "acct", role, "c1", false, 60_000, 2).unwrap());
}
fn qa_result() -> String {
    json!({"operations":[{"op":"add","category":"preference","content":"工作日傍晚方便收货","evidence_message_ids":["m1"],"confidence":"high","reason":"偏好"}]}).to_string()
}
#[tokio::test]
async fn qa_pending_agent_off() {
    let f = Fx::new();
    qa_job(&f, "a");
    set_auto(&f.history, "acct", "a", false, 3).unwrap();
    let count = process_due_jobs_with(&qa_config(&f), &f.history, 70000, |_, _, _| async {
        Ok(qa_result())
    })
    .await
    .unwrap();
    let after = context_entries(&f.history, "acct", "a", "c1").len();
    assert_eq!((count, after), (0, 0), "queued and saved after auto off");
}
#[tokio::test]
async fn qa_paused_friend() {
    let f = Fx::new();
    qa_job(&f, "a");
    set_paused(&f.history, "acct", "a", "c1", true, 3).unwrap();
    process_due_jobs_with(&qa_config(&f), &f.history, 70000, |_, _, _| async {
        Ok(qa_result())
    })
    .await
    .unwrap();
    assert_eq!(
        context_entries(&f.history, "acct", "a", "c1").len(),
        0,
        "queued after friend pause"
    );
}
#[tokio::test]
async fn qa_role_switch() {
    let f = Fx::new();
    qa_job(&f, "a");
    process_due_jobs_with(&qa_config(&f), &f.history, 70000, |_, _, _| async {
        Ok(qa_result())
    })
    .await
    .unwrap();
    assert_eq!(context_entries(&f.history, "acct", "b", "c1").len(), 0);
    f.history.connection().lock().unwrap().execute("INSERT INTO messages(message_id,contact_id,account_id,seq,direction,sender,kind,text,observed_at,capture,meta) VALUES('m4','c1','acct',3,'inbound','customer','text','只想咨询价格',3,'live','{}')",[]).unwrap();
    f.publish("b", "config.model_config");
    f.record("b", "c1", "m4");
    set_auto(&f.history, "acct", "b", true, 70001).unwrap();
    enqueue_after_turn(&f.history, "acct", "b", "c1", false, 0, 70002).unwrap();
    let calls = process_due_jobs_with(
        &qa_config(&f),
        &f.history,
        70005,
        |_, _, prompt| async move {
            assert!(prompt.contains("只想咨询价格"));
            assert!(!prompt.contains("微信文字沟通") && !prompt.contains("傍晚收货"));
            Ok(qa_result())
        },
    )
    .await
    .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(
        context_entries(&f.history, "acct", "b", "c1").len(),
        0,
        "role B learned role A prior message m1"
    );
}
#[tokio::test]
async fn qa_deleted_paraphrase() {
    let f = Fx::new();
    qa_job(&f, "a");
    let data = add_manual(
        &f.history,
        "acct",
        "a",
        "c1",
        "preference",
        "偏好工作日傍晚收货",
        3,
    )
    .unwrap();
    delete_entry(
        &f.history,
        "acct",
        "a",
        "c1",
        data["entry"]["entry_id"].as_str().unwrap(),
        4,
    )
    .unwrap();
    process_due_jobs_with(&qa_config(&f), &f.history, 70000, |_, _, _| async {
        Ok(qa_result())
    })
    .await
    .unwrap();
    assert_eq!(
        context_entries(&f.history, "acct", "a", "c1").len(),
        0,
        "deleted preference paraphrased from old m1"
    );
}
#[tokio::test]
async fn qa_clear_discards_inflight() {
    let f = Fx::new();
    qa_job(&f, "a");
    process_due_jobs_with(&qa_config(&f), &f.history, 70000, |_, _, _| {
        clear_friend(&f.history, "acct", "a", "c1", 70001).unwrap();
        async { Ok(qa_result()) }
    })
    .await
    .unwrap();
    assert_eq!(context_entries(&f.history, "acct", "a", "c1").len(), 0);
}
#[test]
fn qa_sensitive_address() {
    let f = Fx::new();
    assert!(
        add_manual(
            &f.history,
            "acct",
            "a",
            "c1",
            "fact",
            "收货地址是示例市测试区示例路88号2幢305室",
            4
        )
        .is_err(),
        "complete synthetic address accepted"
    );
}
#[test]
fn qa_sensitive_order() {
    let f = Fx::new();
    assert!(
        add_manual(
            &f.history,
            "acct",
            "a",
            "c1",
            "fact",
            "顾客订单号为QA-7826354",
            4
        )
        .is_err(),
        "synthetic order number accepted"
    );
}
#[test]
fn qa_published_model_only() {
    use crate::core::brain_profiles as bp;
    use std::os::unix::fs::PermissionsExt;
    let f = Fx::new();
    std::fs::set_permissions(&f.dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cfg_path = f.dir.join("qa.json");
    let id = uuid::Uuid::new_v4().to_string();
    std::fs::write(&cfg_path,json!({"schema_version":1,"host":"local","account_id":"acct","allowlist":[{"recipient":"林小满","kind":"private"},{"recipient":"阿哲","kind":"private"}],"state_dir":f.dir,"model_providers":{(id.clone()):{"model_config":{"backend":"openai-compatible","base_url":"https://example.com/v1","model":"unpublished","api_key_env":"QA_FAKE_KEY"},"images_per_model_call":1}}}).to_string()).unwrap();
    let cfg = BotConfig::load(&cfg_path).unwrap();
    let store = Store::open(&f.dir).unwrap();
    let ctx = AccountContext::new("acct".into()).unwrap();
    let mut r = bp::legacy_seed(&ctx, true, 1).unwrap();
    r.role_id = "role_qa".into();
    r.revision_id = "rev_1".into();
    r.model_ref = "config.model_config".into();
    let live = r.seal().unwrap();
    let mut draft = live.clone();
    draft.revision_id = "rev_2".into();
    draft.parent_revision_id = Some("rev_1".into());
    draft.model_ref = format!("provider:{id}:draft_only");
    draft.origin = "user".into();
    let access = crate::core::control::ControlContactAccess {
        account_id: "acct".into(),
        brain_access: None,
        conn: None,
    };
    for mutation in [
        bp::Mutation::SaveRole(live.clone()),
        bp::Mutation::SaveBindings(bp::BindingSet {
            default: Some(live.reference()),
            overrides: vec![],
        }),
        bp::Mutation::Activate,
        bp::Mutation::SaveRole(draft.seal().unwrap()),
    ] {
        store
            .write(
                &ctx,
                &bp::WriteRequest {
                    mutation,
                    expected_generation: store.generation().unwrap(),
                    request_id: uuid::Uuid::new_v4().to_string(),
                },
                &access,
                1,
            )
            .unwrap();
    }
    f.record("role_qa", "c1", "m1");
    enqueue_manual(&f.history, "acct", "role_qa", "c1", 3).unwrap();
    let job = claim_due_jobs(&f.history, "acct", 10, 1)
        .unwrap()
        .pop()
        .unwrap();
    let (active, selected) = resolve_job_model(&cfg, &f.history, &job).unwrap();
    assert_eq!(active.revision_id, "rev_1");
    assert_eq!(
        selected.model, cfg.model_config.model,
        "summary picked unpublished draft"
    );
}

#[tokio::test]
async fn qa_inflight_switches_and_late_failure() {
    for action in ["pause", "off", "delete", "rebind", "failure"] {
        let f = Fx::new();
        qa_job(&f, "a");
        let entry = add_manual(&f.history, "acct", "a", "c1", "fact", "喜欢周末配送", 3).unwrap();
        let cfg = qa_config(&f);
        let n = process_due_jobs_with(&cfg, &f.history, 70000, |_, _, _| {
            match action {
                "pause" => {
                    set_paused(&f.history, "acct", "a", "c1", true, 70001).unwrap();
                }
                "off" | "failure" => {
                    set_auto(&f.history, "acct", "a", false, 70001).unwrap();
                }
                "delete" => {
                    delete_entry(
                        &f.history,
                        "acct",
                        "a",
                        "c1",
                        entry["entry"]["entry_id"].as_str().unwrap(),
                        70001,
                    )
                    .unwrap();
                }
                _ => f.publish("b", "config.model_config"),
            }
            async {
                if action == "failure" {
                    bail!("temporary")
                }
                Ok(qa_result())
            }
        })
        .await
        .unwrap();
        assert_eq!(n, 1);
        assert_eq!(
            context_entries(&f.history, "acct", "a", "c1").len(),
            usize::from(action != "delete")
        );
        let state: String = f
            .history
            .connection()
            .lock()
            .unwrap()
            .query_row("SELECT state FROM friend_memory_jobs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(state, "discarded", "{action}");
    }
}

#[tokio::test]
async fn qa_manual_while_paused_and_auto_off() {
    let f = Fx::new();
    qa_job(&f, "a");
    set_paused(&f.history, "acct", "a", "c1", true, 5).unwrap();
    set_auto(&f.history, "acct", "a", false, 6).unwrap();
    enqueue_manual(&f.history, "acct", "a", "c1", 7).unwrap();
    let cfg = qa_config(&f);
    let reopened = HistoryStore::open(&f.dir).unwrap();
    let n = process_due_jobs_with(&cfg, &reopened, 10, |_, _, _| async { Ok(qa_result()) })
        .await
        .unwrap();
    assert_eq!(n, 1);
    assert_eq!(context_entries(&f.history, "acct", "a", "c1").len(), 1);
}

#[tokio::test]
async fn qa_unauthorized_and_unattributed_inputs() {
    let f = Fx::new();
    qa_job(&f, "a");
    let mut cfg = qa_config(&f);
    cfg.account_id = "other".into();
    assert_eq!(
        process_due_jobs_with(&cfg, &f.history, 70000, |_, _, _| async {
            panic!("wrong account")
        })
        .await
        .unwrap(),
        0
    );
    cfg.account_id = "acct".into();
    cfg.allowlist.clear();
    assert_eq!(
        process_due_jobs_with(&cfg, &f.history, 70001, |_, _, _| async {
            panic!("revoked contact")
        })
        .await
        .unwrap(),
        0
    );
    for capture in ["baseline", "imported", "ambiguous"] {
        let f = Fx::new();
        qa_job(&f, "a");
        f.history
            .connection()
            .lock()
            .unwrap()
            .execute(
                "UPDATE messages SET capture=? WHERE message_id='m1'",
                [capture],
            )
            .unwrap();
        let n = process_due_jobs_with(&qa_config(&f), &f.history, 70000, |_, _, _| async {
            panic!("not live")
        })
        .await
        .unwrap();
        assert_eq!(n, 0);
    }
}

#[tokio::test]
async fn qa_missing_provider_no_fallback() {
    let f = Fx::new();
    f.publish("a", &format!("provider:{}:example", uuid::Uuid::new_v4()));
    enqueue_manual(&f.history, "acct", "a", "c1", 2).unwrap();
    let job = claim_due_jobs(&f.history, "acct", 5, 1)
        .unwrap()
        .pop()
        .unwrap();
    assert!(resolve_job_model(&qa_config(&f), &f.history, &job).is_err());
}

fn new_evidence(f: &Fx) {
    f.history.connection().lock().unwrap().execute("INSERT INTO messages(message_id,contact_id,account_id,seq,direction,sender,kind,text,observed_at,capture,meta) VALUES('m4','c1','acct',3,'inbound','customer','text','请改成周六配送',5,'live','{}')",[]).unwrap();
    f.record("a", "c1", "m4");
}

#[tokio::test]
async fn qa_new_evidence_after_deletion_pause_or_running_job() {
    for action in ["delete", "resume", "running"] {
        let f = Fx::new();
        qa_job(&f, "a");
        let cfg = qa_config(&f);
        let receive = || {
            new_evidence(&f);
            assert!(enqueue_after_turn(&f.history, "acct", "a", "c1", false, 0, 70002).unwrap());
        };
        match action {
            "delete" => {
                let e =
                    add_manual(&f.history, "acct", "a", "c1", "fact", "喜欢傍晚收货", 3).unwrap();
                delete_entry(
                    &f.history,
                    "acct",
                    "a",
                    "c1",
                    e["entry"]["entry_id"].as_str().unwrap(),
                    4,
                )
                .unwrap();
                receive();
            }
            "resume" => {
                set_paused(&f.history, "acct", "a", "c1", true, 5).unwrap();
                set_paused(&f.history, "acct", "a", "c1", false, 6).unwrap();
                receive();
            }
            _ => {
                let n = process_due_jobs_with(&cfg, &f.history, 70000, |_, _, _| {
                    receive();
                    async { Ok(json!({"operations":[]}).to_string()) }
                })
                .await
                .unwrap();
                assert_eq!(n, 1);
            }
        }
        let n=process_due_jobs_with(&cfg,&f.history,900000,|_,_,prompt|async move {
            assert!(!prompt.contains("傍晚"));
            assert!(prompt.contains("周六"));
            Ok(json!({"operations":[
                {"op":"add","category":"preference","content":"偏好周六配送","evidence_message_ids":["m4"]},
                {"op":"add","category":"fact","content":"混合证据不能保存","evidence_message_ids":["m1","m4"]},
                {"op":"add","category":"fact","content":"订单编号是QY-867","evidence_message_ids":["m4"]},
                {"op":"add","category":"fact","content":"虚构区新风路35号","evidence_message_ids":["m4"]}
            ]}).to_string())
        }).await.unwrap();
        assert_eq!(n, 1, "{action}");
        let entries = context_entries(&f.history, "acct", "a", "c1");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].content, "偏好周六配送");
    }
}

#[test]
fn qa_normalized_sensitive_patterns() {
    for s in [
        "示例路八十八号",
        "Order ID: XY-123",
        "订单编号：Ｘ－８９",
        "Order # A-3",
        "运单号 SF 67 89",
        "Shipping address: 24 Park Lane",
        "123 Example Street",
    ] {
        assert!(validate_content(s).is_err(), "{s}");
    }
    for s in [
        "订单状态有变化请告知",
        "喜欢微信文字沟通",
        "偏好工作日傍晚收货",
    ] {
        assert!(validate_content(s).is_ok(), "{s}");
    }
}
