fn memory_cycle_fixture(td: &TestDir) -> (BotConfig, Arc<HistoryStore>, String) {
    let mut cfg = fixture_config(td.path());
    cfg.context_messages = 0;
    let state_dir = cfg.state_dir.clone();
    fs::create_dir_all(&state_dir).unwrap();
    fs::set_permissions(&state_dir, fs::Permissions::from_mode(0o700)).unwrap();

    let history = Arc::new(HistoryStore::open(&state_dir).unwrap());
    history.migrate().unwrap();

    let entry = json!({"recipient": "示例联系人甲", "kind": "private"});
    let cid = history.ensure_contact("fixture", &entry, false).unwrap();

    // 1. 初始化 Store 并激活一个角色
    let store = crate::core::brain_profiles::Store::open(&state_dir).unwrap();
    let ctx = crate::core::brain_profiles::AccountContext::new("fixture".into()).unwrap();
    let mut r = crate::core::brain_profiles::legacy_seed(&ctx, true, 1).unwrap();
    r.role_id = "role_turn".into();
    r.revision_id = "rev_t1".into();
    r.persona = "运行测试角色".into();
    let sealed = r.seal().unwrap();

    let access = crate::core::control::ControlContactAccess {
        account_id: "fixture".into(),
        brain_access: None,
        conn: None,
    };

    let write_req = crate::core::brain_profiles::WriteRequest {
        expected_generation: 0,
        request_id: uuid::Uuid::new_v4().to_string(),
        mutation: crate::core::brain_profiles::Mutation::SaveRole(sealed),
    };
    store.write(&ctx, &write_req, &access, 100).unwrap();

    let bindings = crate::core::brain_profiles::BindingSet {
        default: Some(crate::core::brain_profiles::RoleRef {
            role_id: "role_turn".into(),
            revision_id: "rev_t1".into(),
        }),
        overrides: vec![],
    };
    let write_bind = crate::core::brain_profiles::WriteRequest {
        expected_generation: 1,
        request_id: uuid::Uuid::new_v4().to_string(),
        mutation: crate::core::brain_profiles::Mutation::SaveBindings(bindings),
    };
    store.write(&ctx, &write_bind, &access, 101).unwrap();

    let write_act = crate::core::brain_profiles::WriteRequest {
        expected_generation: 2,
        request_id: uuid::Uuid::new_v4().to_string(),
        mutation: crate::core::brain_profiles::Mutation::Activate,
    };
    store.write(&ctx, &write_act, &access, 102).unwrap();

    (cfg, history, cid)
}
#[tokio::test]
async fn qa_two_turns_memory() {
    let td = TestDir::new();
    let (mut cfg, history, cid) = memory_cycle_fixture(&td);
    let state_dir = cfg.state_dir.clone();
    use crate::core::friend_memory as fm;
    let global_cfg = cfg.clone();
    fm::set_auto(&history, "fixture", "role_turn", true, fm::now_ms()).unwrap();
    cfg.state_dir = state_dir.join("sessions").join(&cid);
    let mut svc = BotService::new(
        cfg,
        None,
        Some(history.clone()),
        Some(cid.clone()),
        None,
        None,
    )
    .unwrap();
    svc.sleep = Arc::new(|_| Box::pin(async {}));
    let name = "示例联系人甲";
    let client = MockToolClient::new_default();
    let mut inputs = vec![test_bubble("old", "inbound_visual")];
    let baseline = test_frame(inputs.clone(), name);
    svc.advance(baseline.clone()).unwrap();
    history
        .record_frame(
            &cid,
            &serde_json::to_value(&baseline).unwrap(),
            None,
            None,
            false,
        )
        .unwrap();
    for (i, text) in ["请记住，我偏好傍晚收货", "下次何时配送合适"]
        .iter()
        .enumerate()
    {
        svc.brain = Some(Arc::new(move |turn| {
            let prompt = turn.snapshot.as_ref().unwrap()["compiled"]
                .as_str()
                .unwrap()
                .to_string();
            let parsed: Value = serde_json::from_str(&prompt).unwrap();
            assert_eq!(parsed["role"]["role_id"], "role_turn");
            assert_eq!(
                parsed["friend_memory"]
                    .to_string()
                    .contains("优先傍晚安排配送"),
                i == 1
            );
            Box::pin(async {
                Ok(BrainReply {
                    reply: "收到测试消息".into(),
                    metadata: HashMap::new(),
                })
            })
        }));
        inputs.push(test_bubble(text, "inbound_visual"));
        let frame = test_frame(inputs.clone(), name);
        let mut cap = MockCapture::new(vec![frame.clone(), frame.clone(), frame]);
        svc.cycle(&client, &mut cap).await.unwrap();
        assert_eq!(
            client
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(x, _)| x == "send_message")
                .count(),
            i + 1
        );
        if i == 0 {
            let n=fm::process_due_jobs_with(&global_cfg,&history,fm::now_ms()+70000,|_,_,prompt|async move{
                    let data:Value=serde_json::from_str(&prompt).unwrap();
                    let item=data["messages"].as_array().unwrap().iter().find(|m|m["text"].as_str().unwrap().contains("傍晚收货")).unwrap();
                    Ok(json!({"operations":[{"op":"add","category":"preference","content":"优先傍晚安排配送","evidence_message_ids":[item["message_id"]],"confidence":"high","reason":"客户说明"}]}).to_string())
                }).await.unwrap();
            assert_eq!(n, 1);
            assert_eq!(
                fm::context_entries(&history, "fixture", "role_turn", &cid).len(),
                1
            );
            assert!(fm::context_entries(&history, "fixture", "role_other", &cid).is_empty());
            inputs.push(test_bubble("收到测试消息", "outbound_visual"));
        }
    }
}
#[tokio::test]
async fn qa_loopback() {
    let td = TestDir::new();
    let (mut cfg, history, cid) = memory_cycle_fixture(&td);
    let state_dir = cfg.state_dir.clone();
    use crate::core::friend_memory as fm;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let key = td.path().join("fixture.key");
    fs::write(&key, "test-only-fixture").unwrap();
    fs::set_permissions(&key, fs::Permissions::from_mode(0o600)).unwrap();
    cfg.model_config.backend = "openai-compatible".into();
    cfg.model_config.model = Some("test-model".into());
    cfg.model_config.base_url = Some(format!("http://{}/v1", listener.local_addr().unwrap()));
    cfg.model_config.api_key_file = Some(key.to_string_lossy().to_string());
    cfg.model_config.timeout_seconds = Some(4);
    let global_cfg = cfg.clone();
    let server = tokio::spawn(async move {
        for i in 0..3 {
            let (mut stream, _) =
                tokio::time::timeout(std::time::Duration::from_secs(8), listener.accept())
                    .await
                    .unwrap()
                    .unwrap();
            let mut bytes = vec![];
            let payload = loop {
                let mut buf = [0; 4096];
                let n = stream.read(&mut buf).await.unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buf[..n]);
                let data = String::from_utf8_lossy(&bytes);
                if let Some((headers, body)) = data.split_once("\r\n\r\n") {
                    if let Ok(v) = serde_json::from_str::<Value>(body) {
                        assert!(headers.starts_with("POST /v1/chat/completions "));
                        assert!(
                            headers
                                .to_lowercase()
                                .contains("authorization: bearer test-only-fixture")
                        );
                        assert_eq!(v["model"], "test-model");
                        assert!(!body.contains("test-only-fixture"));
                        break v;
                    }
                }
            };
            let answer = if i == 1 {
                assert!(
                    payload["messages"][0]["content"]
                        .as_str()
                        .unwrap()
                        .contains("记忆整理器")
                );
                let data: Value =
                    serde_json::from_str(payload["messages"][1]["content"].as_str().unwrap())
                        .unwrap();
                let item = data["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|m| m["text"].as_str().unwrap().contains("傍晚收货"))
                    .unwrap();
                json!({"operations":[{"op":"add","category":"preference","content":"优先傍晚安排配送","evidence_message_ids":[item["message_id"]],"confidence":"high","reason":"客户说明"}]})
            } else {
                let body = payload.to_string();
                assert!(body.contains("role_turn") && body.contains("运行测试角色"));
                assert_eq!(body.contains("优先傍晚安排配送"), i == 2);
                json!({"reply":if i==0 {"收到测试消息"}else{"可优先安排傍晚配送"}})
            };
            let body=json!({"model":"test-model","choices":[{"finish_reason":"stop","message":{"content":answer.to_string()}}]}).to_string();
            stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
        }
    });

    fm::set_auto(&history, "fixture", "role_turn", true, fm::now_ms()).unwrap();
    cfg.state_dir = state_dir.join("sessions").join(&cid);
    let mut svc = BotService::new(
        cfg,
        None,
        Some(history.clone()),
        Some(cid.clone()),
        None,
        None,
    )
    .unwrap();
    svc.sleep = Arc::new(|_| Box::pin(async {}));
    let name = "示例联系人甲";
    let client = MockToolClient::new_default();
    let mut inputs = vec![test_bubble("old", "inbound_visual")];
    let baseline = test_frame(inputs.clone(), name);
    svc.advance(baseline.clone()).unwrap();
    history
        .record_frame(
            &cid,
            &serde_json::to_value(&baseline).unwrap(),
            None,
            None,
            false,
        )
        .unwrap();
    for (i, text) in ["请记住，我偏好傍晚收货", "下次何时配送合适"]
        .iter()
        .enumerate()
    {
        svc.brain = None;
        inputs.push(test_bubble(text, "inbound_visual"));
        let frame = test_frame(inputs.clone(), name);
        let mut cap = MockCapture::new(vec![frame.clone(), frame.clone(), frame]);
        svc.cycle(&client, &mut cap).await.unwrap();
        assert_eq!(
            client
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(x, _)| x == "send_message")
                .count(),
            i + 1
        );
        if i == 0 {
            let n = fm::process_due_jobs(&global_cfg, &history, fm::now_ms() + 70000)
                .await
                .unwrap();
            assert_eq!(n, 1);
            assert_eq!(
                fm::context_entries(&history, "fixture", "role_turn", &cid).len(),
                1
            );
            assert!(fm::context_entries(&history, "fixture", "role_other", &cid).is_empty());
            inputs.push(test_bubble("收到测试消息", "outbound_visual"));
        }
    }
    server.await.unwrap();
    let calls = client.calls.lock().unwrap();
    assert_eq!(
        calls
            .iter()
            .filter(|(t, _)| t == "send_message")
            .last()
            .unwrap()
            .1["message"],
        "可优先安排傍晚配送"
    );
}

type DualSessions = Vec<(BotService, Vec<Bubble>, MockToolClient)>;

fn dual_agent_fixture(td: &TestDir) -> (BotConfig, Arc<HistoryStore>, [String; 2], DualSessions) {
    use crate::core::{brain_profiles as bp, friend_memory as fm};
    let (mut cfg, history, first) = memory_cycle_fixture(td);
    let names = ["示例联系人甲", "示例联系人乙"];
    let roles = ["role_turn", "role_second"];
    let second = history
        .ensure_contact(
            "fixture",
            &json!({"recipient":names[1],"kind":"private"}),
            false,
        )
        .unwrap();
    cfg.allowlist.push(AllowlistEntry {
        recipient: names[1].into(),
        kind: "private".into(),
        aliases: None,
    });
    let store = bp::Store::open(&cfg.state_dir).unwrap();
    let ctx = bp::AccountContext::new("fixture".into()).unwrap();
    let mut role = bp::legacy_seed(&ctx, true, 1).unwrap();
    role.role_id = roles[1].into();
    role.revision_id = "rev_t2".into();
    role.persona = "第二个智能体".into();
    role.name = "第二个智能体".into();
    let conn = rusqlite::Connection::open(history.root_dir().join("history.sqlite3")).unwrap();
    let access = crate::core::control::ControlContactAccess {
        account_id: "fixture".into(),
        brain_access: Some(crate::core::open_api::access::BrainAccess::load(&cfg, &conn).unwrap()),
        conn: Some(conn),
    };
    let bindings = bp::BindingSet {
        default: Some(bp::RoleRef {
            role_id: roles[0].into(),
            revision_id: "rev_t1".into(),
        }),
        overrides: vec![bp::Override {
            contact_id: second.clone(),
            chat_kind: bp::ChatKind::Private,
            role_id: roles[1].into(),
            revision_id: "rev_t2".into(),
        }],
    };
    for mutation in [
        bp::Mutation::SaveRole(role.seal().unwrap()),
        bp::Mutation::SaveBindings(bindings),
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
                200,
            )
            .unwrap();
    }
    let ids = [first, second];
    let mut sessions = vec![];
    for i in 0..2 {
        fm::set_auto(&history, "fixture", roles[i], true, fm::now_ms()).unwrap();
        let mut local = cfg.clone();
        local.allowlist = vec![cfg.allowlist[i].clone()];
        local.state_dir = cfg.state_dir.join("sessions").join(&ids[i]);
        let mut svc = BotService::new(
            local,
            None,
            Some(history.clone()),
            Some(ids[i].clone()),
            None,
            None,
        )
        .unwrap();
        svc.sleep = Arc::new(|_| Box::pin(async {}));
        let bubbles = vec![test_bubble("只作历史背景", "inbound_visual")];
        let baseline = test_frame(bubbles.clone(), names[i]);
        svc.advance(baseline.clone()).unwrap();
        history
            .record_frame(
                &ids[i],
                &serde_json::to_value(baseline).unwrap(),
                None,
                None,
                false,
            )
            .unwrap();
        sessions.push((svc, bubbles, MockToolClient::new_default()));
    }
    (cfg, history, ids, sessions)
}

#[tokio::test]
async fn qa_dual_friend_multi_agent_cycles() {
    use crate::core::friend_memory as fm;
    let td = TestDir::new();
    let (cfg, history, ids, mut sessions) = dual_agent_fixture(&td);
    let names = ["示例联系人甲", "示例联系人乙"];
    let roles = ["role_turn", "role_second"];
    let wishes = ["优先傍晚安排配送", "优先周六安排配送"];
    for round in 0..2 {
        for i in [round, 1 - round] {
            let (svc, bubbles, client) = &mut sessions[i];
            svc.brain = Some(Arc::new(move |turn| {
                let snap = turn.snapshot.as_ref().unwrap();
                let compiled: Value =
                    serde_json::from_str(snap["compiled"].as_str().unwrap()).unwrap();
                assert_eq!(snap["role"]["role_id"], roles[i]);
                let mem = compiled["friend_memory"].to_string();
                assert_eq!(mem.contains(wishes[i]), round == 1);
                assert!(!mem.contains(wishes[1 - i]));
                Box::pin(async move {
                    Ok(BrainReply {
                        reply: format!("本轮确认{}{}", i, round),
                        metadata: HashMap::new(),
                    })
                })
            }));
            bubbles.push(test_bubble(
                if round == 0 {
                    wishes[i]
                } else {
                    "请确认配送时间"
                },
                "inbound_visual",
            ));
            let frame = test_frame(bubbles.clone(), names[i]);
            let mut cap = MockCapture::new(vec![frame.clone(), frame.clone(), frame]);
            svc.cycle(client, &mut cap).await.unwrap();
            let sends = client
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(k, _)| k == "send_message")
                .count();
            assert_eq!(sends, round + 1);
            bubbles.push(test_bubble(
                &format!("本轮确认{}{}", i, round),
                "outbound_visual",
            ));
        }
        if round == 0 {
            let calls=fm::process_due_jobs_with(&cfg,&history,fm::now_ms()+70000,|_,_,prompt|async move{
                let data:Value=serde_json::from_str(&prompt).unwrap();
                let msgs=data["messages"].as_array().unwrap();
                assert_eq!(msgs.len(),1);
                let one=&msgs[0];
                assert!(wishes.iter().any(|v|one["text"]==*v));
                Ok(json!({"operations":[{"op":"add","category":"preference","content":one["text"],"evidence_message_ids":[one["message_id"]],"confidence":"high"}]}).to_string())
            }).await.unwrap();
            assert_eq!(calls, 2);
            for i in 0..2 {
                assert_eq!(
                    fm::context_entries(&history, "fixture", roles[i], &ids[i])[0].content,
                    wishes[i]
                );
                assert!(fm::context_entries(&history, "fixture", roles[i], &ids[1 - i]).is_empty());
            }
        }
    }
    let guard = history.connection();
    let conn = guard.lock().unwrap();
    let totals:(i64,i64,i64)=conn.query_row("SELECT count(*),count(DISTINCT send_key),count(DISTINCT json_extract(snapshot_json,'$.role.role_id')) FROM brain_turns WHERE json_extract(execution_json,'$.phase')='triggered'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(totals, (4, 4, 2));
}

// A burst is a single conversational turn. Audit occurrences, not just distinct
// strings: each turn contains two identical messages also seen in the other chat.
#[tokio::test]
async fn qa_dual_agent_burst_routing_and_repeated_scans() {
    let td = TestDir::new();
    let (_cfg, history, ids, mut sessions) = dual_agent_fixture(&td);
    let names = ["示例联系人甲", "示例联系人乙"];
    let roles = ["role_turn", "role_second"];
    let rounds = 12;
    let mut keys = std::collections::HashSet::new();
    for round in 0..rounds {
        for i in [round % 2, 1 - round % 2] {
            let (svc, bubbles, client) = &mut sessions[i];
            let tag = format!("通道{}轮次{:02}", i, round);
            let expected = [
                format!("{tag}开始"),
                "请确认".into(),
                "请确认".into(),
                format!("{tag}结束"),
            ];
            let expected_input = expected.join("\n");
            let answer = format!("通道{}确认{:02}", i, round);
            let reply = answer.clone();
            svc.brain = Some(Arc::new(move |turn| {
                let snap = turn.snapshot.as_ref().unwrap();
                assert_eq!(snap["role"]["role_id"], roles[i]);
                assert_eq!(turn.text, expected_input);
                let reply = reply.clone();
                Box::pin(async move {
                    Ok(BrainReply {
                        reply,
                        metadata: HashMap::new(),
                    })
                })
            }));
            for body in expected {
                bubbles.push(test_bubble(&body, "inbound_visual"));
            }
            let frame = test_frame(bubbles.clone(), names[i]);
            let mut cap = MockCapture::new(vec![frame.clone(); 4]);
            svc.cycle(client, &mut cap).await.unwrap();
            bubbles.push(test_bubble(&answer, "outbound_visual"));
            let echo = test_frame(bubbles.clone(), names[i]);
            for _ in 0..2 {
                let mut cap = MockCapture::new(vec![echo.clone(); 3]);
                svc.cycle(client, &mut cap).await.unwrap();
            }
            assert!(!svc.paused);
            let calls = client.calls.lock().unwrap();
            let sends: Vec<_> = calls
                .iter()
                .filter(|(op, _)| op == "send_message")
                .collect();
            assert_eq!(sends.len(), round + 1);
            let payload = &sends.last().unwrap().1;
            assert_eq!(payload["recipient"], names[i]);
            assert_eq!(payload["message"], answer);
            assert!(keys.insert(payload["idempotency_key"].as_str().unwrap().to_owned()));
        }
    }
    let guard = history.connection();
    let conn = guard.lock().unwrap();
    for i in 0..2 {
        let counts:(i64,i64,i64,i64)=conn.query_row(
            "SELECT COUNT(DISTINCT t.send_key),COUNT(*),COUNT(DISTINCT m.message_id),
             SUM(CASE WHEN m.contact_id=t.contact_id AND s.contact_id=t.contact_id AND s.status='triggered' THEN 1 ELSE 0 END)
             FROM brain_turns t, json_each(t.input_message_ids) j
             JOIN messages m ON m.message_id=j.value JOIN sends s ON s.send_key=t.send_key
             WHERE t.contact_id=?1 AND json_extract(t.snapshot_json,'$.role.role_id')=?2",
            rusqlite::params![ids[i],roles[i]],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
        let n = rounds as i64;
        assert_eq!(counts, (n, 4 * n, 4 * n, 4 * n));
    }
}

// Two overlapping turns, one bubble per second. The second chat keeps receiving
// while the first becomes eligible. Neither timer may reset the other.
#[tokio::test]
async fn qa_dual_interleaved_quiet_windows() {
    let td = TestDir::new();
    let (_, _history, _, mut sessions) = dual_agent_fixture(&td);
    let names = ["示例联系人甲", "示例联系人乙"];
    let roles = ["role_turn", "role_second"];
    let last = [3, 9];
    let clock = Arc::new(Mutex::new(1000.0f64));
    for (i, (svc, _, _)) in sessions.iter_mut().enumerate() {
        svc.config.turn_quiet_seconds = 5;
        svc.config.cooldown_seconds = 3;
        let now = clock.clone();
        svc.clock = Arc::new(move || *now.lock().unwrap());
        svc.brain = Some(Arc::new(move |turn| {
            assert_eq!(turn.snapshot.as_ref().unwrap()["role"]["role_id"], roles[i]);
            let expected = (0..=last[i])
                .map(|n| format!("消息{i}-{}", n / 2))
                .collect::<Vec<_>>()
                .join("\n");
            assert_eq!(turn.text, expected);
            Box::pin(async move {
                Ok(BrainReply {
                    reply: format!("确认{i}"),
                    metadata: HashMap::new(),
                })
            })
        }));
    }
    for tick in 0..=17 {
        *clock.lock().unwrap() = 1000.0 + tick as f64;
        for i in [0, 1] {
            let (svc, bubbles, client) = &mut sessions[i];
            if tick <= last[i] {
                bubbles.push(test_bubble(
                    &format!("消息{i}-{}", tick / 2),
                    "inbound_visual",
                ));
            }
            let frame = test_frame(bubbles.clone(), names[i]);
            let mut cap = MockCapture::new(vec![frame; 4]);
            svc.cycle(client, &mut cap).await.unwrap();
            assert!(!svc.paused);
            let calls = client.calls.lock().unwrap();
            let sends: Vec<_> = calls
                .iter()
                .filter(|(op, _)| op == "send_message")
                .collect();
            assert_eq!(
                sends.len(),
                usize::from(tick >= last[i] + 5),
                "chat {i} at {tick}"
            );
            if tick == last[i] + 5 {
                let answer = format!("确认{i}");
                assert_eq!(sends[0].1["recipient"], names[i]);
                assert_eq!(sends[0].1["message"], answer);
                bubbles.push(test_bubble(&answer, "outbound_visual"));
            }
        }
    }
}
