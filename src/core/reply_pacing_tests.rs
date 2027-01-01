fn paced_service(td: &TestDir, history: Arc<HistoryStore>, cid: &str) -> BotService {
    let mut svc = BotService::new(
        fixture_config(td.path()),
        None,
        Some(history),
        Some(cid.into()),
        None,
        None,
    )
    .unwrap();
    svc.model_pool = Some(ModelPool::new(2));
    svc.brain = Some(default_brain("自动回复"));
    svc.sleep = Arc::new(|_| panic!("live delivery must release the desktop"));
    svc
}

fn paced_frames() -> (Frame, Frame, Frame) {
    let old = test_frame(vec![test_bubble("基线", "outbound_visual")], "示例联系人甲");
    let mut new = old.clone();
    new.bubbles.push(test_bubble("问题", "inbound_visual"));
    let mut echo = new.clone();
    echo.bubbles
        .push(test_bubble("自动回复", "outbound_visual"));
    (old, new, echo)
}

#[tokio::test]
async fn departing_echo_checks_once_and_keeps_interleaved_inbound() {
    let td = TestDir::new();
    let (history, cid) = pending_history(&td);
    let mut svc = paced_service(&td, history.clone(), &cid);
    let (_, clock) = settable_clock(1000.);
    svc.clock = clock;
    let (mut old, mut new, mut echo) = paced_frames();
    for frame in [&mut old, &mut new, &mut echo] {
        frame.window_id = Some(42);
    }
    let client = MockToolClient::new_default();
    svc.cycle(&client, &mut MockCapture::new(vec![old]))
        .await
        .unwrap();
    svc.cycle(&client, &mut MockCapture::new(vec![new.clone(); 2]))
        .await
        .unwrap();
    wait_generation(&svc).await;
    svc.cycle(&client, &mut MockCapture::new(vec![new; 2]))
        .await
        .unwrap();
    assert_eq!(svc.echo_checks.len(), 1);
    let key = client
        .calls
        .lock()
        .unwrap()
        .iter()
        .find(|(n, _)| n == "send_message")
        .unwrap()
        .1["idempotency_key"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut wrong = echo.clone();
    wrong.title_lines = vec!["示例联系人乙".into()];
    let mut moved = echo.clone();
    moved.window_id = Some(43);
    let mut mixed = echo.clone();
    mixed.bubbles.push(test_bubble("追问", "inbound_visual"));
    let mut cap = MockCapture::new(vec![wrong, moved, mixed, echo]);
    for expected in [false, false, true] {
        assert_eq!(svc.check_departing_echo(&mut cap).await.unwrap(), expected);
        assert_eq!(svc.echo_checks.len(), 1);
        assert_eq!(svc.cursor.as_ref().unwrap().bubbles.len(), 2);
    }
    assert!(!svc.check_departing_echo(&mut cap).await.unwrap());
    assert!(svc.echo_checks.is_empty());
    assert_eq!(history.send(&key).unwrap().unwrap()["echo_observed"], true);
    assert!(!svc.check_departing_echo(&mut cap).await.unwrap());
    assert_eq!(cap.frame_idx, 4);
    assert_eq!(
        client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .count(),
        1
    );
}

#[tokio::test]
async fn pacing_single_text_burst_and_deadline() {
    let td = TestDir::new();
    let (history, cid) = pending_history(&td);
    let mut svc = paced_service(&td, history, &cid);
    let (now, clock) = settable_clock(1000.);
    svc.clock = clock;
    svc.config.turn_quiet_seconds = 5;
    let (old, mut new, _) = paced_frames();
    let client = MockToolClient::new_default();
    svc.cycle(&client, &mut MockCapture::new(vec![old]))
        .await
        .unwrap();
    svc.cycle(&client, &mut MockCapture::new(vec![new.clone(); 2]))
        .await
        .unwrap();
    assert_eq!(svc.next_turn_in(), Some(1.5));
    assert!(svc.waiting_offscreen());
    set_clock(&now, 1001.);
    new.bubbles.push(test_bubble("问题二", "inbound_visual"));
    svc.cycle(&client, &mut MockCapture::new(vec![new; 2]))
        .await
        .unwrap();
    assert_eq!(svc.next_turn_in(), Some(2.));
    set_clock(&now, 1002.9);
    assert!(!svc.turn_due());
    set_clock(&now, 1003.);
    assert!(svc.turn_due() && !svc.waiting_offscreen());
    let mut t = svc.turn.clone().unwrap();
    t.bubbles = vec![t.bubbles[0].clone(); 20];
    assert_eq!(svc.quiet_seconds(&t), 5.);
    t.last_inbound_at = 1059.9;
    svc.turn = Some(t);
    set_clock(&now, 1060.);
    assert!(svc.turn_due());
}

#[test]
fn pacing_attempts_do_not_consume_quota_but_unknown_stays_reserved() {
    let td = TestDir::new();
    let (history, cid) = pending_history(&td);
    let mut svc = paced_service(&td, history, &cid);
    svc.config.max_replies_per_hour = 1;
    svc.config.cooldown_seconds = 3;
    for status in [
        "not_sent",
        "stopped_before_send",
        "generated",
        "handoff",
        "unknown",
        "triggered",
        "attempting",
    ] {
        write_private(
            svc.root.join("send-limit.json"),
            &json!({"attempted_at":(svc.clock)(),"status":status}),
        )
        .unwrap();
        assert_eq!(
            svc.limited(),
            matches!(status, "unknown" | "triggered" | "attempting"),
            "{status}"
        );
    }
    assert!(!reply_pacing::definitely_unsent(
        &json!({"status":"unknown"}),
        None
    ));
    assert!(!reply_pacing::definitely_unsent(
        &json!({"delivery":"not_sent"}),
        Some(&json!({"status":"triggered"}))
    ));
}

#[tokio::test]
async fn pacing_search_retry_survives_restart_reuses_draft_once_and_yields_desktop() {
    let td = TestDir::new();
    let (history, cid) = pending_history(&td);
    let (now, clock) = settable_clock(1000.);
    let mut svc = paced_service(&td, history.clone(), &cid);
    svc.clock = clock.clone();
    let (old, new, echo) = paced_frames();
    let blocked = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let busy = blocked.clone();
    let client = MockToolClient {
        calls: Default::default(),
        handler: Arc::new(move |name, _| {
            if busy.load(Ordering::SeqCst) {
                if name == "send_message" {
                    bail!("搜索框正在使用，未触发发送")
                }
                Ok(json!({"status":"unknown","delivery":"not_sent"}))
            } else {
                Ok(json!({"status":"triggered"}))
            }
        }),
    };
    svc.cycle(&client, &mut MockCapture::new(vec![old]))
        .await
        .unwrap();
    svc.cycle(&client, &mut MockCapture::new(vec![new.clone(); 2]))
        .await
        .unwrap();
    wait_generation(&svc).await;
    svc.cycle(&client, &mut MockCapture::new(vec![new.clone(); 2]))
        .await
        .unwrap();
    assert!(!svc.paused);
    assert_eq!(svc.next_turn_in(), Some(2.));
    assert_eq!(history.open_pending(&cid, 50).unwrap().len(), 1);
    drop(svc);
    let mut svc = paced_service(&td, history.clone(), &cid);
    svc.clock = clock;
    svc.brain = Some(Arc::new(|_| panic!("retry must not regenerate")));
    blocked.store(false, Ordering::SeqCst);
    set_clock(&now, 1001.);
    svc.cycle(&client, &mut MockCapture::new(vec![new.clone()]))
        .await
        .unwrap();
    assert_eq!(client.calls.lock().unwrap().len(), 2);
    set_clock(&now, 1002.);
    svc.cycle(&client, &mut MockCapture::new(vec![new; 2]))
        .await
        .unwrap();
    assert!(svc.turn.is_none() && !svc.paused);
    assert!(history.open_pending(&cid, 50).unwrap().is_empty());
    set_clock(&now, 1003.);
    assert!(svc.echo_due());
    for _ in 0..3 {
        svc.cycle(&client, &mut MockCapture::new(vec![echo.clone(); 3]))
            .await
            .unwrap();
    }
    assert!(svc.echo_checks.is_empty());
    let calls = client.calls.lock().unwrap();
    assert_eq!(calls.len(), 4);
    assert_eq!(calls[0].1, calls[2].1);
    assert_eq!(calls[2].1["recipient"], "示例联系人甲");
    let key = calls[2].1["idempotency_key"].as_str().unwrap();
    let journal: Value = read_json(svc.root.join(format!("send-{key}.json"))).unwrap();
    assert!(journal.get("error").is_none());
    assert!(
        journal["previous_error"]
            .as_str()
            .unwrap()
            .contains("搜索框")
    );
    assert_eq!(history.send(key).unwrap().unwrap()["echo_observed"], true);
}

#[tokio::test]
async fn pacing_delayed_unknown_echo_never_resends_or_crosses_chats() {
    let td = TestDir::new();
    let (history, cid) = pending_history(&td);
    let mut svc = paced_service(&td, history.clone(), &cid);
    let (old, new, echo) = paced_frames();
    let client = MockToolClient {
        calls: Default::default(),
        handler: Arc::new(|name, _| {
            if name == "send_message" {
                bail!("transport closed after Return")
            }
            Ok(json!({"status":"unknown"}))
        }),
    };
    svc.cycle(&client, &mut MockCapture::new(vec![old]))
        .await
        .unwrap();
    svc.cycle(&client, &mut MockCapture::new(vec![new.clone(); 2]))
        .await
        .unwrap();
    wait_generation(&svc).await;
    svc.cycle(&client, &mut MockCapture::new(vec![new.clone(); 2]))
        .await
        .unwrap();
    assert_eq!(
        history.pending_summary(Some(&cid)).unwrap()["by_status"]["unresolved"],
        1
    );
    drop(svc);
    let mut svc = paced_service(&td, history.clone(), &cid);
    let mut wrong = echo.clone();
    wrong.title_lines = vec!["示例联系人乙".into()];
    assert!(
        svc.cycle(&client, &mut MockCapture::new(vec![wrong]))
            .await
            .is_err()
    );
    for f in [new.clone(), new, echo.clone(), echo] {
        svc.cycle(&client, &mut MockCapture::new(vec![f; 3]))
            .await
            .unwrap();
    }
    assert_eq!(
        history.pending_summary(Some(&cid)).unwrap()["by_status"]["replied"],
        1
    );
    assert_eq!(client.calls.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn pacing_dual_friend_reverse_completion_bursts_and_echoes() {
    let td = TestDir::new();
    let (history, _) = pending_history(&td);
    let pool = ModelPool::new(2);
    let client = MockToolClient::new_default();
    let mut sessions = Vec::new();
    let (ready, mut started) = tokio::sync::mpsc::unbounded_channel();
    for name in ["甲店", "乙店"] {
        let cid = history
            .ensure_contact(
                "fixture",
                &json!({"recipient":name,"kind":"private"}),
                false,
            )
            .unwrap();
        let mut cfg = fixture_config(&td.path().join(name));
        cfg.allowlist[0].recipient = name.to_string();
        let mut svc = BotService::new(
            cfg,
            None,
            Some(history.clone()),
            Some(cid.clone()),
            None,
            None,
        )
        .unwrap();
        svc.model_pool = Some(pool.clone());
        let gate = Arc::new(tokio::sync::Notify::new());
        let wait = gate.clone();
        let tx = ready.clone();
        svc.brain = Some(Arc::new(move |turn| {
            assert_eq!(turn.contact.name, name);
            assert_eq!(turn.text.lines().count(), 6);
            assert!(turn.text.lines().all(|line| line.starts_with(name)));
            let wait = wait.clone();
            tx.send(name).unwrap();
            Box::pin(async move {
                wait.notified().await;
                Ok(BrainReply {
                    reply: format!("{name}已收到"),
                    metadata: HashMap::new(),
                })
            })
        }));
        let mut frame = test_frame(vec![test_bubble("旧消息", "outbound_visual")], name);
        svc.cycle(&client, &mut MockCapture::new(vec![frame.clone()]))
            .await
            .unwrap();
        for i in [1, 2, 2, 3, 4, 5] {
            frame
                .bubbles
                .push(test_bubble(&format!("{name}{i}"), "inbound_visual"));
        }
        svc.cycle(&client, &mut MockCapture::new(vec![frame.clone(); 3]))
            .await
            .unwrap();
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(2), started.recv())
                .await
                .unwrap(),
            Some(name)
        );
        assert_eq!(history.open_pending(&cid, 50).unwrap().len(), 6);
        sessions.push((svc, gate, frame, name, cid));
    }
    assert!(client.calls.lock().unwrap().is_empty());
    for (svc, gate, frame, _, _) in sessions.iter_mut().rev() {
        gate.notify_one();
        wait_generation(svc).await;
        svc.cycle(&client, &mut MockCapture::new(vec![frame.clone(); 2]))
            .await
            .unwrap();
    }
    for (svc, _, frame, name, cid) in &mut sessions {
        frame
            .bubbles
            .push(test_bubble(&format!("{name}已收到"), "outbound_visual"));
        for _ in 0..4 {
            svc.cycle(&client, &mut MockCapture::new(vec![frame.clone(); 2]))
                .await
                .unwrap();
        }
        assert_eq!(
            history.pending_summary(Some(cid)).unwrap()["by_status"]["replied"],
            6
        );
        assert!(svc.echo_checks.is_empty());
    }
    let calls = client.calls.lock().unwrap();
    let sends: Vec<_> = calls.iter().filter(|(k, _)| k == "send_message").collect();
    assert_eq!(sends.len(), 2);
    for (send, expected) in sends.iter().zip(["乙店", "甲店"]) {
        assert_eq!(send.1["recipient"], expected);
        assert_eq!(send.1["message"], format!("{expected}已收到"));
    }
}
