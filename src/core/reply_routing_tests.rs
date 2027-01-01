struct QuoteCapture {
    scene: Frame,
    attempts: Vec<Value>,
    reject: bool,
    reject_y: Option<i64>,
}

impl Capture for QuoteCapture {
    async fn frame(&mut self) -> Result<Frame> {
        Ok(self.scene.clone())
    }
    async fn prepare_quote(&mut self, request: Value) -> Result<()> {
        self.attempts.push(request);
        let target_y = self
            .attempts
            .last()
            .and_then(|request| request["target"]["y"].as_i64());
        if self.reject || (self.reject_y.is_some() && self.reject_y == target_y) {
            bail!("target moved")
        }
        Ok(())
    }
}

#[tokio::test]
async fn native_quote_distinct_targets_and_background_preparation() {
    let td = TestDir::new();
    let (history, cid) = pending_history(&td);
    let mut svc = BotService::new(
        fixture_config(td.path()),
        None,
        Some(history.clone()),
        Some(cid.clone()),
        None,
        None,
    )
    .unwrap();
    svc.sleep = Arc::new(|_| Box::pin(async {}));
    svc.model_pool = Some(ModelPool::new(2));
    svc.brain = Some(Arc::new(move |turn| {
        let reply = format!("收到{}", turn.text);
        Box::pin(async move {
            Ok(BrainReply {
                reply,
                metadata: HashMap::new(),
            })
        })
    }));
    let client = MockToolClient::new_default();
    let mut scene = test_frame(vec![], "示例联系人甲");
    scene.snapshot_id = Some("snapshot".into());
    scene.window_id = Some(18);
    let mut cap = QuoteCapture {
        scene,
        attempts: vec![],
        reject: false,
        reject_y: None,
    };
    svc.cycle(&client, &mut cap).await.unwrap();
    for (index, text) in ["甲61", "甲61", "甲62"].iter().enumerate() {
        let mut b = test_bubble(text, "inbound_visual");
        b.kind = Some("text".into());
        b.y = Some(50 + index as i64 * 50);
        cap.scene.bubbles.push(b);
    }
    svc.config.turn_quiet_seconds = 5;
    svc.cycle(&client, &mut cap).await.unwrap();
    assert_eq!(history.open_pending(&cid, 20).unwrap().len(), 3);
    svc.config.turn_quiet_seconds = 0;
    for i in 0..3 {
        svc.start_ready_text().await.unwrap();
        wait_generation(&svc).await;
        assert_eq!(cap.attempts.len(), i);
        svc.cycle(&client, &mut cap).await.unwrap();
        assert_eq!(cap.attempts.len(), i + 1);
        assert_eq!(cap.attempts[i]["target"]["y"], 50 + i * 50);
        assert_eq!(history.open_pending(&cid, 20).unwrap().len(), 2 - i);
        let sent = client
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(n, _)| n == "send_message")
            .last()
            .unwrap()
            .1
            .clone();
        assert_eq!(sent["recipient"], "示例联系人甲");
        cap.scene.bubbles.push(test_bubble(
            sent["message"].as_str().unwrap(),
            "outbound_visual",
        ));
    }
    for _ in 0..3 {
        svc.cycle(&client, &mut cap).await.unwrap();
    }
    let calls = client.calls.lock().unwrap();
    let keys: Vec<_> = calls
        .iter()
        .filter(|(n, _)| n == "send_message")
        .map(|(_, a)| a["idempotency_key"].as_str().unwrap())
        .collect();
    assert_eq!(keys.len(), 3);
    assert_ne!(keys[0], keys[1]);
    assert!(keys.iter().all(|k| k.starts_with("bot-quote-")));
}

#[tokio::test]
async fn group_ignores_nonmentions_and_quoted_mentions() {
    let td = TestDir::new();
    let mut cfg = fixture_config(td.path());
    cfg.allowlist[0].kind = "group".into();
    let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
    svc.sleep = Arc::new(|_| Box::pin(async {}));
    svc.brain = Some(Arc::new(|_| panic!("nonmention must not wake a model")));
    let client = MockToolClient::new_default();
    let mut scene = test_frame(vec![], "示例联系人甲 (3)");
    svc.advance(scene.clone()).unwrap();
    let file = svc.root.join("group-member.json");
    let mention = test_bubble("@小李 请问", "inbound_visual");
    assert!(!svc.addressed(&mention));
    write_private(
        &file,
        &json!({"account_id":"other","contact_id":svc.contact_id,"name":"小李"}),
    )
    .unwrap();
    assert!(!svc.addressed(&mention));
    write_private(
        &file,
        &json!({"account_id":svc.account,"contact_id":svc.contact_id,"name":"小李"}),
    )
    .unwrap();
    assert!(svc.addressed(&mention));
    for s in ["你好", "@所有人 hello", "@小李子", "@别人", "好的"] {
        let mut b = test_bubble(s, "inbound_visual");
        b.extra
            .insert("quoted_text".into(), json!("甲：@小李 你好"));
        scene.bubbles.push(b);
        svc.cycle(&client, &mut MockCapture::new(vec![scene.clone(); 2]))
            .await
            .unwrap();
        assert!(svc.turn.is_none());
    }
    assert!(client.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn group_restored_separator_only_replies_to_new_addressed_instance() {
    let td = TestDir::new();
    let mut cfg = fixture_config(td.path());
    cfg.allowlist[0].kind = "group".into();
    let mut svc = BotService::new(cfg, None, None, None, None, None).unwrap();
    svc.sleep = Arc::new(|_| Box::pin(async {}));
    svc.brain = Some(default_brain("收到"));
    write_private(
        svc.root.join("group-member.json"),
        &json!({
            "account_id":svc.account,"contact_id":svc.contact_id,"name":"示例甲"
        }),
    )
    .unwrap();
    let mut old = test_bubble("@示例甲你好", "inbound_visual");
    old.sender = Some("甲成员".into());
    let mut scene = test_frame(vec![old], "示例联系人甲 (3)");
    scene.window_id = Some(7);
    svc.advance(scene.clone()).unwrap();
    // The restored space does not change the pixel digest or requeue history.
    scene.bubbles[0].text = "@示例甲 你好".into();
    let client = MockToolClient::new_default();
    for text in ["普通发言", "@示例甲乙 你好", "@所有人 你好"] {
        scene.bubbles.push(test_bubble(text, "inbound_visual"));
        svc.cycle(&client, &mut MockCapture::new(vec![scene.clone(); 3]))
            .await
            .unwrap();
    }
    assert!(client.calls.lock().unwrap().is_empty());
    let mut new = test_bubble("@示例甲 你好", "inbound_visual");
    new.sender = Some("乙成员".into());
    scene.bubbles.push(new);
    let mut after = scene.clone();
    after.bubbles.push(test_bubble("收到", "outbound_visual"));
    let mut frames = MockCapture::new(vec![scene.clone(), scene.clone(), scene, after]);
    for _ in 0..3 {
        svc.cycle(&client, &mut frames).await.unwrap();
    }
    let calls = client.calls.lock().unwrap();
    let sent: Vec<_> = calls
        .iter()
        .filter(|(name, _)| name == "send_message")
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].1["recipient"], "示例联系人甲");
    assert!(
        sent[0].1["idempotency_key"]
            .as_str()
            .unwrap()
            .starts_with("bot-group-")
    );
}

#[test]
fn acknowledgement_preserves_only_current_short_code() {
    for (body, ack, want) in [
        ("丙42", "丙已收", "丙已收 丙42"),
        ("P23", "收到", "收到 P23"),
        ("丙42", "丙已收 丙42", "丙已收 丙42"),
        ("包裹123456", "收到", "收到"),
        ("你好", "收到", "收到"),
    ] {
        assert_eq!(
            reply_routing::preserve_ack_code(&[test_bubble(body, "inbound_visual")], ack.into()),
            want
        );
    }
}

#[tokio::test]
async fn broken_pipe_before_dispatch_preserves_draft_and_revalidates() {
    let td = TestDir::new();
    let (history, cid) = pending_history(&td);
    let mut svc = paced_service(&td, history.clone(), &cid);
    let (now, clock) = settable_clock(1000.);
    svc.clock = clock;
    let (old, new, _) = paced_frames();
    let client = MockToolClient::new_default();
    svc.cycle(&client, &mut MockCapture::new(vec![old]))
        .await
        .unwrap();
    svc.cycle(&client, &mut MockCapture::new(vec![new.clone(); 2]))
        .await
        .unwrap();
    wait_generation(&svc).await;
    let mut cap = MockCapture::new(vec![new.clone()]);
    cap.frame_sequence
        .push(MockFrameItem::Err("Broken pipe (os error 32)".into()));
    svc.cycle(&client, &mut cap).await.unwrap();
    assert!(!svc.paused && client.calls.lock().unwrap().is_empty());
    assert_eq!(history.open_pending(&cid, 20).unwrap().len(), 1);
    set_clock(&now, 1004.);
    svc.brain = Some(Arc::new(|_| panic!("must retry the draft")));
    svc.cycle(&client, &mut MockCapture::new(vec![new; 2]))
        .await
        .unwrap();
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
    assert!(history.open_pending(&cid, 20).unwrap().is_empty());
}

#[tokio::test]
async fn stale_native_quote_is_handed_off_instead_of_blocking_newer_messages() {
    let td = TestDir::new();
    let (history, cid) = pending_history(&td);
    let mut svc = BotService::new(
        fixture_config(td.path()),
        None,
        Some(history.clone()),
        Some(cid.clone()),
        None,
        None,
    )
    .unwrap();
    svc.sleep = Arc::new(|_| Box::pin(async {}));
    svc.model_pool = Some(ModelPool::new(2));
    svc.brain = Some(Arc::new(|_| {
        Box::pin(async {
            Ok(BrainReply {
                reply: "收到".to_string(),
                metadata: HashMap::new(),
            })
        })
    }));
    let client = MockToolClient::new_default();
    let mut scene = test_frame(vec![], "示例联系人甲");
    scene.snapshot_id = Some("snapshot".into());
    scene.window_id = Some(18);
    let mut cap = QuoteCapture {
        scene,
        attempts: vec![],
        reject: false,
        reject_y: Some(50),
    };
    svc.cycle(&client, &mut cap).await.unwrap();
    for (index, text) in ["甲61", "甲62"].iter().enumerate() {
        let mut b = test_bubble(text, "inbound_visual");
        b.kind = Some("text".into());
        b.y = Some(50 + index as i64 * 50);
        cap.scene.bubbles.push(b);
    }
    svc.config.turn_quiet_seconds = 5;
    svc.cycle(&client, &mut cap).await.unwrap();
    assert_eq!(history.open_pending(&cid, 20).unwrap().len(), 2);
    svc.cycle(&client, &mut cap).await.unwrap();
    svc.config.turn_quiet_seconds = 0;
    for attempt in 1..=3 {
        if let Some(turn) = svc.turn.as_mut() {
            turn.retry_at = 0.0;
        }
        if attempt == 1 {
            svc.start_ready_text().await.unwrap();
            wait_generation(&svc).await;
        }
        svc.cycle(&client, &mut cap).await.unwrap();
        assert_eq!(cap.attempts.len(), attempt);
    }
    assert!(
        !svc.root.join("handoff.json").exists(),
        "one stale quote must not take the whole conversation out of automatic mode"
    );
    let open = history.open_pending(&cid, 20).unwrap();
    assert_eq!(open.len(), 1, "only the newer message stays queued");
    assert_eq!(open[0]["bubble_text"], "甲62");
    assert!(svc.turn.is_some(), "newer queued message is rebuilt immediately");
    // The newer message is answered normally in the same automatic mode.
    if let Some(turn) = svc.turn.as_mut() {
        turn.retry_at = 0.0;
    }
    svc.start_ready_text().await.unwrap();
    wait_generation(&svc).await;
    svc.cycle(&client, &mut cap).await.unwrap();
    let sends: Vec<_> = client
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(name, _)| name == "send_message")
        .cloned()
        .collect();
    assert_eq!(sends.len(), 1);
    assert!(
        sends[0].1["message"]
            .as_str()
            .is_some_and(|text| text.contains("收到"))
    );
    assert!(history.open_pending(&cid, 20).unwrap().is_empty());
}
