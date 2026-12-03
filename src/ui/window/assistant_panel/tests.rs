use super::*;
use ai::fake::{FakeServer, Reply};

#[test]
fn approval_paints_the_full_literal_payload_and_waits_for_the_reply() {
    let payload = format!("To: review@example.test\n\n<strong>plain & exact</strong>\n{}\n  ending  ",
        "line after line\n".repeat(44));
    let (event, reply) = approval_event("Send the review update", tools::Approve {
        name: "send_message", details: Some(payload.clone()), confirm_label: Some("Send email".into()),
        always: true, danger: true,
    });
    let reply = reply.unwrap();
    let mut panel = Panel::default();
    panel.event(event);
    let index = panel.log.pending.unwrap();
    let mut bitmap = mdshared_text::Bitmap::new(430, 430);
    let mut gfx = mdshared_ui::gfx::Gfx::new();
    let mut painter = Painter::new(&mut bitmap, &mut gfx, 1.0);
    let pal = mdshared_ui::theme::LIGHT;
    let card = render::row(&mut painter, pal, index, &panel.log.rows[index].row, 356.0, 13.0, false, None);
    use render::Shape;
    let (viewport, extent, payload_text) = card.items.iter().find_map(|item| {
        if let Shape::Scroll { children, extent, horizontal: false } = &item.shape {
            return children.iter().find_map(|child| {
                if let Shape::Text(text) = &child.shape { Some((item.rect.h, *extent, &text.text)) } else { None }
            });
        }
        None
    }).unwrap();
    assert_eq!(payload_text, &payload);
    assert_eq!(viewport, 240.0);
    assert!(extent > viewport);
    assert!(card.items.iter().any(|item| matches!(&item.shape,
        Shape::Control { hit: Hit::Approve(i), label, kind: button::Kind::Destructive, .. } if *i == index && label == "Send email")));
    assert!(matches!(reply.try_recv(), Err(mpsc::TryRecvError::Empty)));
    panel.log.answer(index, true);
    assert_eq!(reply.try_recv(), Ok(true));
    let clicked = render::row(&mut painter, pal, index, &panel.log.rows[index].row, 356.0, 13.0, false, None);
    assert!(clicked.items.iter().any(|item| matches!(&item.shape, Shape::Text(text) if text.text == "Approved")));
    assert!(!clicked.items.iter().any(|item| matches!(&item.shape, Shape::Control { .. })));
}

#[test]
fn stopping_skips_pending_approval_without_rewriting_it() {
    let (event, reply) = approval_event("Delete message", tools::Approve {
        name: "delete_messages", details: Some("The exact message".into()), confirm_label: None,
        always: true, danger: true,
    });
    let mut panel = Panel::default();
    panel.event(event);
    let (next, next_reply) = approval_event("Delete another message", tools::Approve {
        name: "delete_messages", details: None, confirm_label: None, always: true, danger: true,
    });
    panel.event(next);
    assert_eq!(panel.log.pending, Some(0));
    assert!(matches!(next_reply.as_ref().unwrap().try_recv(), Err(mpsc::TryRecvError::Empty)));
    panel.stop();
    assert_eq!(reply.unwrap().try_recv(), Ok(false));
    assert_eq!(next_reply.unwrap().try_recv(), Ok(false));
    assert!(panel.log.pending.is_none());
    assert!(matches!(&panel.log.rows[0].row, Row::Approval { approved: Some(false), card, .. }
        if card.details.as_deref() == Some("The exact message")));

    let (event, reply) = approval_event("Create tag", tools::Approve {
        name: "create_tag", details: None, confirm_label: None, always: false, danger: false,
    });
    assert!(reply.is_none());
    panel.event(event);
    assert!(panel.log.pending.is_none());
    assert!(matches!(panel.log.rows[2].row, Row::Approval { automatic: true, .. }));
}

#[test]
fn fake_provider_streams_through_the_panel_and_waits_at_a_real_tool_gate() {
    struct TestHost(mpsc::Sender<AnswerEvent>);
    impl tools::Host for TestHost {
        fn approve(&self, name: &str, opts: tools::Approve<'_>, _signal: &Cancel) -> bool {
            let (event, reply) = approval_event(name, opts);
            self.0.send(event).unwrap();
            reply.is_none_or(|rx| rx.recv_timeout(Duration::from_secs(5)).unwrap_or(false))
        }
    }

    fn stream(deltas: &[Value], reason: &str) -> Reply {
        let mut pieces = deltas.iter().map(|delta| format!("data: {}\r\n\r\n", json!({
            "choices": [{"index": 0, "delta": delta}]
        })).into_bytes()).collect::<Vec<_>>();
        pieces.push(format!("data: {}\r\n\r\ndata: [DONE]\r\n\r\n", json!({
            "choices": [{"index": 0, "delta": {}, "finish_reason": reason}]
        })).into_bytes());
        Reply::stream(200, pieces)
    }

    let server = FakeServer::start(vec![
        stream(&[
            json!({"content": "I can "}), json!({"content": "**create** the review tag."}),
            json!({"tool_calls": [{"index": 0, "id": "tag", "type": "function", "function": {
                "name": "create_tag", "arguments": "{\"name\":\"Project review\"}"
            }}]}),
        ], "tool_calls"),
        stream(&[json!({"content": "The tag is ready."})], "stop"),
    ]);
    let settings = config::Settings {
        openai_base_url: format!("{}/v1", server.base), openai_model: "demo".into(),
        actions: config::Actions::Ask, ..Default::default()
    };
    let provider = config::pick_provider(&settings, None).unwrap();
    let (tx, rx) = mpsc::channel();
    let store = Arc::new(tools::mail::MailStore::new(vec![], vec![]));
    let ctx = tools::Ctx::new(&settings, Arc::new(TestHost(tx.clone())), store.clone(), Cancel::new());
    let worker = std::thread::spawn(move || {
        Conversation::new(settings, "Demo").send(&provider, &ctx, "Add a tag", None, "", |event| tx.send(event).unwrap()).unwrap();
    });
    let mut panel = Panel::default();
    panel.log.push(Row::User { text: "Add a tag".into(), passage: String::new() });
    while panel.log.pending.is_none() {
        panel.event(rx.recv_timeout(Duration::from_secs(5)).unwrap());
    }
    assert!(matches!(&panel.log.rows[1].row, Row::Answer { text, .. } if text == "I can **create** the review tag."));
    let approval = panel.log.pending.unwrap();
    assert!(matches!(&panel.log.rows[approval].row, Row::Approval { card, .. } if card.description == "Create tag “Project review”"));
    assert!(matches!(rx.recv_timeout(Duration::from_millis(75)), Err(mpsc::RecvTimeoutError::Timeout)));
    assert!(Mail::tags(store.as_ref()).is_empty());
    assert_eq!(server.requests().len(), 1);
    panel.log.answer(approval, true);
    loop {
        let event = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let done = matches!(event, AnswerEvent::Done);
        panel.event(event);
        if done { break; }
    }
    worker.join().unwrap();
    assert_eq!(Mail::tags(store.as_ref())[0].label, "Project review");
    assert_eq!(server.requests().len(), 2);
    assert!(matches!(&panel.log.rows[3].row, Row::Step { result, expanded: false, .. } if !result.is_error));
    assert!(matches!(&panel.log.rows[4].row, Row::Answer { text, .. } if text == "The tag is ready."));
}

#[test]
fn answer_tags_are_restored_as_literal_text() {
    use ai::markdown::{Block, Inline};
    let blocks = render::blocks(r"<\/text> <\/ATTACHMENT> < \/ all-headers> <b>hello</b>");
    let [Block::Paragraph(inlines)] = blocks.as_slice() else { panic!("expected a paragraph"); };
    assert!(matches!(inlines.as_slice(), [Inline::Text(s)] if s == "</text> </ATTACHMENT> < / all-headers> <b>hello</b>"));
}
