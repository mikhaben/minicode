use super::super::items::{Inputs, feed_items};
use super::*;
use minicode_connection::minicode_protocol::sessions::{QueueStatus, QueuedMessage, SessionStatus};
use minicode_ui::photos::Decoded;

fn block(value: serde_json::Value) -> Arc<Block> {
    Arc::new(serde_json::from_value(value).expect("synthetic block"))
}

fn session() -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "running", "runId": "r3",
        "createdAt": 1, "updatedAt": 3,
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": true,
            "blocks": [
                {"role": "user", "id": "u1", "text": "One", "turn": {"runId": "r1", "state": "settled"}},
                {"role": "tool", "id": "t1", "kind": "read", "title": "Read", "status": "completed", "detail": "src/one.rs"},
                {"role": "assistant", "id": "a1", "text": "First **reply**."},
                {"role": "user", "id": "u2", "text": "Two", "turn": {"runId": "r2", "state": "settled"}},
                {"role": "image", "id": "i2", "image": {"blobId": "pic", "name": "pic.png", "mimeType": "image/png", "size": 10}},
                {"role": "assistant", "id": "a2", "text": "Second reply."},
                {"role": "user", "id": "u3", "text": "Three", "turn": {"runId": "r3", "state": "running"}},
                {"role": "assistant", "id": "a3", "text": "Streaming", "streaming": true},
                {"role": "approval", "id": "ask", "text": "Allow?", "requestId": "ask-1"},
            ],
        },
    }))
    .expect("a synthetic working home")
}

fn drawn_home(cx: &mut gpui::TestAppContext) -> (Entity<Live>, &mut gpui::VisualTestContext) {
    let (live, cx) = drawn(cx, session());
    live.update(cx, |live, cx| {
        live.profile = Some(home_profile("home-1"));
        cx.notify();
    });
    cx.run_until_parked();
    (live, cx)
}

fn edit(
    live: &Entity<Live>,
    cx: &mut gpui::VisualTestContext,
    change: impl FnOnce(&mut HostSession),
) {
    live.update(cx, |live, cx| {
        let host = live.home.as_mut().expect("a synthetic home");
        host.revision += 1;
        change(host);
        cx.notify();
    });
    cx.run_until_parked();
}

fn conversation(cx: &mut gpui::VisualTestContext) -> Entity<Conversation> {
    cx.update(|window, _| window.root::<Conversation>().flatten())
        .expect("drawn conversation")
}

fn agrees_with_a_full_build(cx: &mut gpui::VisualTestContext, step: &str) {
    let conversation = conversation(cx);
    cx.update(|_, cx| {
        let conversation = conversation.read(cx);
        let live = conversation.live.read(cx);
        let full = feed_items(
            &Inputs {
                live,
                previews: &conversation.previews,
                shown_output: conversation.shown_output.as_deref(),
                subagents: conversation.subagents.as_deref(),
                asker: conversation.asker.as_ref(),
                brief: conversation.brief,
            },
            &mut SourceTurns::default(),
        );
        assert_eq!(
            format!("{:#?}", conversation.items),
            format!("{:#?}", full.items),
            "{step}: items"
        );
        assert_eq!(conversation.starts, full.starts, "{step}: turn starts");
        assert_eq!(conversation.tight, full.tight, "{step}: spacing");
        let available = matches!(live.status, Status::Open { .. });
        let keys: Vec<RowKey> = full
            .items
            .iter()
            .zip(full.row_sources)
            .map(|(item, source)| source_row(item, &conversation.folds, source, available).key)
            .collect();
        let drawn: Vec<RowKey> = conversation
            .feed
            .rows()
            .iter()
            .map(|row| row.key.clone())
            .collect();
        assert_eq!(drawn, keys, "{step}: feed rows");
        let replies: HashMap<&str, &str> = full
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Reply { id, text } => Some((id.as_str(), text.as_str())),
                _ => None,
            })
            .collect();
        let documents: HashMap<&str, &str> = conversation
            .documents
            .iter()
            .map(|(id, document)| (id.as_str(), document.text()))
            .collect();
        assert_eq!(documents, replies, "{step}: prepared documents");
        let records = &conversation
            .prepared
            .as_ref()
            .expect("prepared home")
            .records;
        assert_eq!(records, &full.records, "{step}: turn records");
    });
}

#[gpui::test]
fn every_incremental_preparation_matches_a_full_rebuild(cx: &mut gpui::TestAppContext) {
    let (live, cx) = drawn_home(cx);
    agrees_with_a_full_build(cx, "open");
    edit(&live, cx, |host| {
        let Block::Assistant(reply) = Arc::make_mut(&mut host.session.blocks[7]) else {
            panic!("the streamed reply")
        };
        reply.text.push_str(" more text");
    });
    agrees_with_a_full_build(cx, "append");
    live.update(cx, |live, cx| {
        live.simulate_profile(home_profile("home-1"), cx)
    });
    cx.run_until_parked();
    agrees_with_a_full_build(cx, "profile");
    live.update(cx, |live, cx| {
        live.simulate_image(
            "pic".into(),
            Decoded::new(Arc::new(gpui::RenderImage::new(Vec::new())), 4., 3.),
            cx,
        )
    });
    cx.run_until_parked();
    agrees_with_a_full_build(cx, "image");
    live.update(cx, |live, cx| {
        live.requests
            .insert("ask-1".into(), RequestOutcome::Pending);
        cx.notify();
    });
    cx.run_until_parked();
    agrees_with_a_full_build(cx, "request outcome");
    edit(&live, cx, |host| {
        host.session.queued_messages.push(QueuedMessage {
            id: "q1".into(),
            text: "Later".into(),
            ..Default::default()
        });
    });
    agrees_with_a_full_build(cx, "queued");
    conversation(cx).update(cx, |conversation, cx| conversation.show_brief(true, cx));
    cx.run_until_parked();
    agrees_with_a_full_build(cx, "brief");
    edit(&live, cx, |host| {
        host.status = SessionStatus::Idle;
        host.session.busy = false;
        host.session.queued_messages.clear();
        host.session.blocks.truncate(8);
        let Block::User(user) = Arc::make_mut(&mut host.session.blocks[6]) else {
            panic!("the third prompt")
        };
        user.turn = Some(
            serde_json::from_value(serde_json::json!({
                "runId": "r3", "state": "failed", "error": "Synthetic failure", "dispatchedAt": 2
            }))
            .expect("a failed turn"),
        );
    });
    agrees_with_a_full_build(cx, "failed turn");
    edit(&live, cx, |host| {
        host.session.blocks.extend([
            block(
                serde_json::json!({"role": "user", "id": "u4", "text": "Four",
                "turn": {"runId": "r4", "state": "settled"}}),
            ),
            block(serde_json::json!({"role": "assistant", "id": "a4", "text": "Fourth."})),
        ]);
    });
    agrees_with_a_full_build(cx, "new turn moves the retry");
    edit(&live, cx, |host| {
        host.session.blocks.drain(3..6);
    });
    agrees_with_a_full_build(cx, "removed middle turn");
    live.update(cx, |live, cx| {
        live.status = Status::Reconnecting {
            attempt: 1,
            message: "Synthetic".into(),
        };
        cx.notify();
    });
    cx.run_until_parked();
    agrees_with_a_full_build(cx, "offline");
}

#[gpui::test]
fn a_queue_metadata_change_alone_redraws_the_queued_automation(cx: &mut gpui::TestAppContext) {
    let (live, cx) = drawn_home(cx);
    edit(&live, cx, |host| {
        host.session.queued_messages.push(
            serde_json::from_str(
                r#"{"id": "q-auto", "text": "<minicode>raw</minicode>", "agentMessages": [
                    {"version": 1, "kind": "task", "from": "home-1", "to": "home-1", "body": "Check the build.",
                        "automation": {"id": "nightly", "name": "Nightly build"}}]}"#,
            )
            .expect("a queued automation"),
        );
    });
    agrees_with_a_full_build(cx, "queued automation");
    edit(&live, cx, |host| {
        host.session.uncertain_queue_ids = vec!["q-auto".into()];
    });
    agrees_with_a_full_build(cx, "uncertain delivery");
    edit(&live, cx, |host| {
        host.session.uncertain_queue_ids.clear();
        host.session.queue_status = Some(QueueStatus::Paused);
    });
    agrees_with_a_full_build(cx, "paused queue");
    edit(&live, cx, |host| {
        host.session.busy = false;
    });
    agrees_with_a_full_build(cx, "idle session");
}

fn visited(stats: &gpui::frame_stats::FrameStats) -> u32 {
    stats
        .counters
        .iter()
        .find(|(name, _)| *name == "conversation items visited")
        .map_or(0, |(_, count)| *count)
}

#[gpui::test]
fn a_delta_visits_its_turn_and_a_repeated_profile_visits_nothing(cx: &mut gpui::TestAppContext) {
    let (live, cx) = drawn_home(cx);
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    edit(&live, cx, |host| {
        let Block::Assistant(reply) = Arc::make_mut(&mut host.session.blocks[7]) else {
            panic!("the streamed reply")
        };
        reply.text.push_str(" more text");
    });
    let appended = visited(&gpui::frame_stats::take());
    let (head, last_turn_and_tail, all) = conversation(cx).read_with(cx, |conversation, _| {
        let (_, first) = conversation.starts.first().expect("turns");
        let (_, last) = conversation.starts.last().expect("turns");
        (
            *first,
            conversation.items.len() - last,
            conversation.items.len(),
        )
    });
    assert_eq!(
        appended as usize,
        head + last_turn_and_tail,
        "an append visits its own turn and the feed's ends, of {all} items"
    );
    let mut renamed = home_profile("home-1");
    renamed.name = "Renamed".into();
    live.update(cx, |live, cx| live.simulate_profile(renamed, cx));
    cx.run_until_parked();
    let stats = gpui::frame_stats::take();
    assert_eq!(visited(&stats), 0, "a profile arrival changes no row");
    assert_eq!(
        stats
            .counters
            .iter()
            .find(|(name, _)| *name == "conversation preparations")
            .map(|(_, count)| *count),
        Some(1)
    );
}
