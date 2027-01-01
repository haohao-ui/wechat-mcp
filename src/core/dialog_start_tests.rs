fn dialog_stamp() -> (i64, String) {
    let sec: libc::time_t = 1_798_553_340;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::localtime_r(&sec, &mut tm);
    }
    (sec * 1000, format!("{:02}:{:02}", tm.tm_hour, tm.tm_min))
}

fn private_frame(at: i64, bubbles: Vec<Bubble>) -> Frame {
    let mut f = test_frame(bubbles, "示例联系人甲");
    f.captured_at_ms = Some(at);
    f.window_id = Some(56);
    f.observed_title = Some("示例联系人甲".into());
    f
}

#[tokio::test]
async fn dialog_start_gap_after_clear_same_minute_restarts_and_repeated_messages() {
    let td = TestDir::new();
    let (history, cid) = pending_history(&td);
    let (at, label) = dialog_stamp();
    let create = || {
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
        svc.brain = Some(Arc::new(|turn| {
            assert_eq!(turn.text, "新的问题\n再确认\n再确认");
            // Clearing WeChat removes the screen anchor, not the conversation.
            let context: Vec<_> = turn.context.iter().map(|c| c.text.as_str()).collect();
            assert_eq!(
                context,
                ["先前来信", "上次回复", "新的问题", "再确认", "再确认"]
            );
            Box::pin(async {
                Ok(BrainReply {
                    reply: "已收到".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));
        svc
    };
    let client = MockToolClient::new_default();
    let mut svc = create();
    let old = private_frame(
        at + 4000,
        vec![
            test_bubble("先前来信", "inbound_visual"),
            test_bubble("上次回复", "outbound_visual"),
        ],
    );
    svc.cycle(&client, &mut MockCapture::new(vec![old]))
        .await
        .unwrap();
    svc.save_gap(GapRetry {
        attempts: 9,
        retry_at: 0.,
        restore_bottom: false,
    })
    .unwrap();
    drop(svc);
    let fresh = private_frame(
        at + 44000,
        vec![
            timed("新的问题", "inbound_visual", Some(&label)),
            test_bubble("再确认", "inbound_visual"),
            test_bubble("再确认", "inbound_visual"),
        ],
    );
    let mut svc = create();
    let mut echo = fresh.clone();
    echo.bubbles.push(test_bubble("已收到", "outbound_visual"));
    let mut frames = vec![fresh.clone(); 7];
    frames.push(echo.clone());
    svc.cycle(&client, &mut MockCapture::new(frames))
        .await
        .unwrap();
    assert!(!svc.waiting_for_gap() && !svc.root.join("gap-recovery.json").exists());
    drop(svc);
    let mut svc = create();
    for _ in 0..3 {
        svc.cycle(&client, &mut MockCapture::new(vec![echo.clone(); 4]))
            .await
            .unwrap();
    }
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
    let records = history.connection();
    let conn = records.lock().unwrap();
    let (ids, answered): (i64, i64) = conn
        .query_row(
            "SELECT count(DISTINCT m.message_id), sum(p.status='replied')
               FROM pending_replies p JOIN messages m
                 ON m.message_id=json_extract(p.bubbles_json,'$[0]._local_message_id')
              WHERE p.contact_id=?1",
            [&cid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((ids, answered), (3, 3));
}

#[tokio::test]
async fn dialog_start_first_unread_requires_authorized_fresh_evidence() {
    let (at, label) = dialog_stamp();
    for (badge, stale, disabled, manual) in [
        (true, false, false, false),
        (false, false, false, false),
        (true, true, false, false),
        (true, false, true, false),
        (true, false, false, true),
    ] {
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
        svc.brain = Some(Arc::new(|turn| {
            assert_eq!(turn.text, "第一次来信");
            Box::pin(async {
                Ok(BrainReply {
                    reply: "欢迎".to_string(),
                    metadata: HashMap::new(),
                })
            })
        }));
        if badge {
            svc.note_unread(
                at as f64 / 1000.,
                Some("第一次来信".into()),
                Some(label.clone()),
            );
        }
        if disabled {
            write_private(svc.root.join("routing-disabled.json"), &json!({})).unwrap();
        }
        if manual {
            write_private(svc.root.join("handoff.json"), &json!({})).unwrap();
        }
        let client = MockToolClient::new_default();
        let current = private_frame(
            at + 4000,
            vec![timed(
                "第一次来信",
                "inbound_visual",
                Some(if stale { "昨天 16:00" } else { &label }),
            )],
        );
        for _ in 0..2 {
            svc.cycle(&client, &mut MockCapture::new(vec![current.clone(); 5]))
                .await
                .unwrap();
        }
        assert_eq!(
            client
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|(n, _)| n == "send_message")
                .count(),
            usize::from(badge && !stale && !disabled && !manual)
        );
    }
}

#[tokio::test]
async fn dialog_start_stale_unstable_and_outbound_never_send() {
    let (at, label) = dialog_stamp();
    for kind in ["stale", "unstable", "outbound", "replayed"] {
        let td = TestDir::new();
        let mut svc =
            BotService::new(fixture_config(td.path()), None, None, None, None, None).unwrap();
        let old_label = if kind == "replayed" {
            Some(label.as_str())
        } else {
            None
        };
        let old = private_frame(
            at,
            vec![
                timed("消息", "inbound_visual", old_label),
                test_bubble("回复", "outbound_visual"),
            ],
        );
        svc.advance(old.clone()).unwrap();
        let current = private_frame(
            at + 10000,
            vec![timed(
                "消息",
                if kind == "outbound" {
                    "outbound_visual"
                } else {
                    "inbound_visual"
                },
                Some(if kind == "stale" {
                    "昨天 17:30"
                } else {
                    &label
                }),
            )],
        );
        let mut changed = current.clone();
        if kind == "unstable" {
            changed.window_id = Some(300);
        }
        let mut cap = MockCapture::new(vec![
            current.clone(),
            current.clone(),
            current.clone(),
            current.clone(),
            changed,
        ]);
        let client = MockToolClient::new_default();
        svc.cycle(&client, &mut cap).await.unwrap();
        assert!(client.calls.lock().unwrap().is_empty());
        assert_eq!(svc.cursor.unwrap().bubbles, old.bubbles);
    }
}

#[test]
fn dialog_start_missing_separator_requires_fresh_matching_preview() {
    let td = TestDir::new();
    let (at, label) = dialog_stamp();
    let mut svc = BotService::new(fixture_config(td.path()), None, None, None, None, None).unwrap();
    let old = private_frame(at, vec![test_bubble("上次回答", "outbound_visual")]);
    let current = private_frame(
        at + 4000,
        vec![
            test_bubble("更早的内容", "inbound_visual"),
            test_bubble("最新的问题", "inbound_visual"),
        ],
    );
    for prior in [None, Some(&old)] {
        for (age, preview, time, expected) in [
            (130., "最新的问题", label.as_str(), None),
            (1., "无关的内容", label.as_str(), None),
            (1., "最新的问题", "昨天 12:00", None),
            (1., "最新的问题", label.as_str(), Some(1)),
        ] {
            svc.note_unread(
                at as f64 / 1000. - age,
                Some(preview.into()),
                Some(time.into()),
            );
            assert_eq!(svc.dialog_start(&current, prior), expected);
        }
    }
}
