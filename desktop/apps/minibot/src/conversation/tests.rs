use minicode_app_client::rules::held_ticker::{WORK_HOLD_MS, WORK_TICK_MS};
use minicode_connection::minicode_protocol::sessions::HostSession;

use super::messages::request_title;
use super::*;

mod file_previews;
mod incremental;
pub(crate) mod keyboard;
mod message_foot;
pub(crate) mod notes;
mod placement;
mod queued;
mod turns;

pub(crate) fn session(turn_two: serde_json::Value, question_title: Option<&str>) -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "running",
        "createdAt": 1, "updatedAt": 3, "runId": "run-2",
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": true,
            "blocks": [
                {"role": "user", "id": "u1", "text": "u1", "turn": {"runId": "run-1", "state": "settled"}},
                {"role": "approval", "id": "a1", "text": "Allow a1", "requestId": "r1", "decided": "allow"},
                {"role": "approval", "id": "a0", "text": "Allow a0", "requestId": "r0"},
                {"role": "user", "id": "u2", "text": "u2", "turn": {"runId": "run-2", "state": "running"}},
                turn_two,
            ],
            "pendingQuestion": {
                "requestId": "q", "title": question_title,
                "questions": [{"id": "pick", "prompt": "Which?", "multiSelect": false, "allowCustom": true,
                    "options": [{"id": "a", "label": "Yes"}, {"id": "b", "label": "No"}]}],
            },
        },
    }))
    .expect("a host session")
}

fn shown(cx: &mut gpui::TestAppContext, value: HostSession) -> (Vec<String>, Vec<Shown>) {
    shown_with(cx, value, &[])
}

fn shown_with(
    cx: &mut gpui::TestAppContext,
    value: HostSession,
    outcomes: &[(&str, RequestOutcome)],
) -> (Vec<String>, Vec<Shown>) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| {
        live.status = Status::Open {
            generation: 1,
            environment: "atlas".into(),
        };
        live.home = Some(value);
        for (id, outcome) in outcomes {
            live.requests.insert((*id).to_owned(), outcome.clone());
        }
    });
    live.read_with(cx, |live, _| {
        let mut blocks = Vec::new();
        let mut requests = Vec::new();
        for item in items(live, &None, None, None, None).items {
            match item {
                Item::Block(block, _) => blocks.push(block.id().to_owned()),
                Item::Request(request) => requests.push(request),
                Item::Reply { id, .. } => blocks.push(id),
                _ => {}
            }
        }
        (blocks, requests)
    })
}

fn tail(
    cx: &mut gpui::TestAppContext,
    home: Option<HostSession>,
    previews: Previews,
) -> Vec<String> {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| live.home = home);
    live.read_with(cx, |live, _| {
        items(live, &previews, None, None, None)
            .items
            .iter()
            .rev()
            .take(4)
            .map(|item| match item {
                Item::Card(kind) => format!("{kind:?}"),
                Item::Note(text) | Item::TurnNote { text, .. } => text.to_string(),
                Item::Block(block, _) => block.id().to_owned(),
                Item::Bottom => "bottom".into(),
                Item::Top => "top".into(),
                Item::Request(_) => "request".into(),
                Item::Failed(failed) => format!("failed:{}", failed.title),
                Item::Notice { text, .. } => format!("notice:{text}"),
                Item::Reply { id, .. } => id.clone(),
                Item::Foot(foot) => format!("foot:{}", foot.turn),
                other => format!("{other:?}"),
            })
            .collect()
    })
}

#[gpui::test]
fn the_preview_cards_follow_the_home_conversation_only_in_mock_runs(cx: &mut gpui::TestAppContext) {
    let cards = Some(Ok(Rc::new(
        crate::cards::load("populated").expect("populated"),
    )));
    let home = session(
        serde_json::json!({"role": "system", "id": "s1", "text": "Hello"}),
        None,
    );
    assert_eq!(
        tail(cx, Some(home.clone()), cards.clone()),
        ["bottom", "Flights", "Brief", "Usage"]
    );
    assert_eq!(
        tail(cx, Some(home.clone()), None)[..2],
        ["bottom", "request"]
    );
    assert_eq!(tail(cx, None, cards), ["bottom", "top"]);
    assert_eq!(
        tail(
            cx,
            Some(home),
            Some(Err("preview card data has no scenario x".into()))
        )[..2],
        ["bottom", "preview card data has no scenario x"]
    );
}

struct Shell {
    conversation: Entity<Conversation>,
    sides: crate::side_column::Sides,
    _expand: gpui::Subscription,
}

impl Shell {
    fn sync(&mut self, cx: &mut gpui::Context<Shell>) {
        let open = self
            .sides
            .views()
            .iter()
            .filter_map(|view| match view {
                crate::side_column::SideView::Card(kind) => Some(*kind),
                crate::side_column::SideView::Session(_) => None,
            })
            .collect();
        self.conversation
            .update(cx, |conversation, cx| conversation.set_open_cards(open, cx));
        cx.notify();
    }
}

impl gpui::Render for Shell {
    fn render(&mut self, _: &mut Window, _: &mut gpui::Context<Shell>) -> impl gpui::IntoElement {
        match self.sides.active() {
            Some(_) => div().size_full().into_any_element(),
            None => div()
                .size_full()
                .child(self.conversation.clone())
                .into_any_element(),
        }
    }
}

#[gpui::test]
fn expanding_a_card_opens_it_once_and_closing_it_returns_the_feed_where_it_was(
    cx: &mut gpui::TestAppContext,
) {
    use crate::side_column::{SideView, Sides};
    use minibot_native::settings::appearance::SideChats;
    use minibot_native::side_chats::SideKey;
    cx.update(|cx| crate::app::apply_theme(minicode_theme::MiniMode::Night, cx));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| {
        live.home = Some(session(
            serde_json::json!({"role": "system", "id": "s1", "text": "Hello"}),
            None,
        ))
    });
    let cards = Some(Ok(Rc::new(
        crate::cards::load("populated").expect("populated"),
    )));
    let (shell, cx) = cx.add_window_view(|_, cx| {
        let conversation = cx.new(|cx| Conversation::new(live.clone(), cards, cx));
        let expand = cx.subscribe(
            &conversation,
            |shell: &mut Shell, _, ExpandCard(kind), cx| {
                shell.sides.show(SideView::Card(*kind), SideChats::Tabs);
                shell.sync(cx);
            },
        );
        Shell {
            conversation,
            sides: Sides::default(),
            _expand: expand,
        }
    });
    cx.run_until_parked();
    let conversation = shell.read_with(cx, |shell, _| shell.conversation.clone());
    conversation.update(cx, |conversation, cx| {
        conversation.feed.state().scroll_by(px(-120.));
        cx.notify();
    });
    cx.run_until_parked();
    let before = conversation.read_with(cx, |conversation, _| {
        conversation.feed.state().logical_scroll_top()
    });
    let open = cx
        .debug_bounds("card-open-usage")
        .expect("the expand button");
    cx.simulate_click(open.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        shell.read_with(cx, |shell, _| shell.sides.active().cloned()),
        Some(SideView::Card(CardKind::Usage))
    );
    shell.update(cx, |shell, cx| {
        shell.sides.close(&SideView::Card(CardKind::Usage).key());
        shell.sync(cx);
    });
    cx.run_until_parked();
    let after = conversation.read_with(cx, |conversation, _| {
        conversation.feed.state().logical_scroll_top()
    });
    assert_eq!(
        (after.item_ix, after.offset_in_item),
        (before.item_ix, before.offset_in_item)
    );
    assert!(cx.debug_bounds("card-open-usage").is_some());
    shell.update(cx, |shell, cx| {
        shell
            .sides
            .show(SideView::Card(CardKind::Brief), SideChats::Tabs);
        shell.sides.select(None);
        shell.sync(cx);
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("card-open-brief").is_none(),
        "an open card still offers Expand"
    );
}

fn approval_id(shown: &Shown) -> Option<&str> {
    match &shown.request {
        TurnRequest::Approval(approval) => Some(approval.request_id.0.as_str()),
        TurnRequest::Question { .. } => None,
    }
}

#[gpui::test]
fn each_turn_ends_with_its_waiting_approval_and_only_the_running_turns_can_be_answered(
    cx: &mut gpui::TestAppContext,
) {
    let tool = serde_json::json!({"role": "tool", "id": "t1", "title": "Bash", "kind": "execute",
        "detail": "pnpm test", "approval": {"requestId": "r2"}});
    let (blocks, requests) = shown(cx, session(tool, None));
    assert_eq!(blocks, ["u1", "u2"]);
    let ids: Vec<_> = requests.iter().map(approval_id).collect();
    assert_eq!(ids, [Some("r0"), Some("r2")]);
    let blocked: Vec<_> = requests.iter().map(|shown| shown.blocked).collect();
    assert_eq!(blocked, [true, false]);
    assert_eq!(request_title(&requests[1].request), "Shell");
    assert!(matches!(&requests[1].request,
        TurnRequest::Approval(approval) if approval.command.as_deref() == Some("pnpm test")));
}

pub(crate) fn attached_session() -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "idle",
        "createdAt": 1, "updatedAt": 3,
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": false,
            "blocks": [
                {"role": "user", "id": "u1", "text": "Sample photo and file",
                    "turn": {"runId": "run-1", "state": "settled"},
                    "attachments": [
                        {"blobId": "blob-photo", "name": "sample.svg", "mimeType": "image/svg+xml",
                            "kind": "image", "size": 120},
                        {"blobId": "blob-text", "name": "phone-upload.txt", "mimeType": "text/plain",
                            "kind": "file", "size": 22, "origin": {"kind": "mobile"}},
                        {"path": "/p/notes.md", "name": "notes.md", "mimeType": "text/markdown",
                            "kind": "file", "size": 9},
                    ]},
            ],
        },
    }))
    .expect("a host session with sent attachments")
}

pub(crate) fn imaged_session(images: &[(&str, &str, u64)]) -> HostSession {
    let mut blocks = vec![serde_json::json!(
        {"role": "user", "id": "u1", "text": "draw it", "turn": {"runId": "run-1", "state": "settled"}}
    )];
    blocks.extend(images.iter().map(|(blob, name, size)| {
        serde_json::json!({
            "role": "image", "id": format!("i-{blob}"),
            "image": {"blobId": blob, "name": name, "mimeType": "image/svg+xml", "size": size},
        })
    }));
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "idle",
        "createdAt": 1, "updatedAt": 3,
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": false,
            "blocks": blocks,
        },
    }))
    .expect("a host session with reply images")
}

pub(crate) fn failed_session(busy: bool) -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1,
        "status": if busy { "running" } else { "idle" },
        "createdAt": 1, "updatedAt": 3,
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": busy,
            "blocks": [
                {"role": "user", "id": "error-user", "text": "try again", "startedAt": 10,
                    "turn": {"runId": "failed-run", "state": "failed", "error": "No access"}},
                {"role": "system", "id": "stop", "notice": "interrupt", "text": "Interrupted"},
                {"role": "system", "id": "error-notice", "notice": "error", "text": "No access"},
            ],
        },
    }))
    .expect("a failed host session")
}

fn worked_session() -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "idle",
        "createdAt": 1, "updatedAt": 3,
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": false,
            "blocks": [
                {"role": "user", "id": "u1", "text": "list it",
                    "turn": {"runId": "run-1", "state": "settled"}},
                {"role": "tool", "id": "t1", "title": "ls -la", "kind": "execute",
                    "status": "completed", "detail": "total 0"},
                {"role": "assistant", "id": "b1", "text": "Empty."},
            ],
        },
    }))
    .expect("a worked host session")
}

fn working_session() -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "running",
        "createdAt": 1, "updatedAt": 3,
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": true,
            "blocks": [
                {"role": "user", "id": "u1", "text": "list it",
                    "turn": {"runId": "run-1", "state": "running"}},
                {"role": "tool", "id": "t1", "title": "ls -la", "kind": "execute",
                    "status": "in_progress"},
                {"role": "tool", "id": "bg1", "title": "npm run dev", "kind": "execute",
                    "status": "in_progress", "background": true},
            ],
        },
    }))
    .expect("a working host session")
}

fn background_session(output: Option<&str>) -> HostSession {
    let mut command = serde_json::json!({
        "role": "tool", "id": "bg1", "title": "pnpm build", "kind": "execute",
        "status": "in_progress", "background": true,
    });
    if let Some(output) = output {
        command["detail"] = output.into();
    }
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "idle",
        "createdAt": 1, "updatedAt": 3,
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": false,
            "blocks": [
                {"role": "user", "id": "u1", "text": "build it",
                    "turn": {"runId": "run-1", "state": "settled"}},
                {"role": "assistant", "id": "b1", "text": "The build is running."},
                command,
            ],
        },
    }))
    .expect("a host session with a background command")
}

fn panel_parts(cx: &mut gpui::VisualTestContext) -> Vec<&'static str> {
    [
        "output-panel",
        "output-detail",
        "output-empty",
        "output-gone",
        "output-reconnecting",
        "output-offline",
        "output-failed",
    ]
    .into_iter()
    .filter(|selector| cx.debug_bounds(selector).is_some())
    .collect()
}

#[gpui::test]
fn a_background_row_opens_its_recorded_output_after_the_turns_and_closes(
    cx: &mut gpui::TestAppContext,
) {
    let (live, cx) = drawn(cx, background_session(Some("built in 4s")));
    assert!(cx.debug_bounds("output-panel").is_none());
    click(cx, "background-bg1");
    let panel = cx.debug_bounds("output-panel").expect("the panel opens");
    let row = cx.debug_bounds("background-bg1").expect("the row stays");
    assert!(panel.origin.y > row.origin.y + row.size.height);
    assert_eq!(panel_parts(cx), ["output-panel", "output-detail"]);

    live.update(cx, |live, cx| {
        live.home = Some(background_session(None));
        live.status = Status::Connecting;
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(
        panel_parts(cx),
        ["output-panel", "output-empty", "output-offline"]
    );

    live.update(cx, |live, cx| {
        live.home = Some(worked_session());
        live.resyncing = true;
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(
        panel_parts(cx),
        ["output-panel", "output-gone", "output-reconnecting"]
    );

    live.update(cx, |live, cx| {
        live.ended = Some("environment_offline".into());
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(
        panel_parts(cx),
        ["output-panel", "output-gone", "output-failed"]
    );
    click(cx, "output-retry");
    assert_eq!(live.read_with(cx, |live, _| live.ended.clone()), None);

    click(cx, "output-close");
    assert!(cx.debug_bounds("output-panel").is_none());
}

fn reported_session() -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "idle",
        "createdAt": 1, "updatedAt": 3,
        "session": {
            "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": false,
            "blocks": [
                {"role": "user", "id": "u1", "text": "check the licenses",
                    "turn": {"runId": "run-1", "state": "settled"}},
                {"role": "assistant", "id": "b1", "text": "Two checks are running."},
                {"role": "user", "id": "r1",
                    "text": "<minicode>{\"raw\":\"envelope\"}</minicode>",
                    "turn": {"runId": "run-2", "state": "settled"},
                    "agentMessages": [
                        {"version": 1, "kind": "outcome", "status": "settled",
                            "from": "child-1", "to": "home-1", "body": "Both repos are fine."},
                        {"version": 1, "kind": "attention", "status": "question",
                            "from": "child-2", "to": "home-1", "body": "Which branch?"},
                    ]},
                {"role": "assistant", "id": "b2", "text": "The license check is back."},
            ],
        },
    }))
    .expect("a reported host session")
}

#[gpui::test]
fn a_report_draws_one_receipt_per_sender_never_its_envelope_and_opens_its_body(
    cx: &mut gpui::TestAppContext,
) {
    let (live, cx) = drawn(cx, reported_session());
    let rows: Vec<String> = live.read_with(cx, |live, _| {
        items(live, &None, None, None, None)
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Block(block, _) => Some(block.id().to_owned()),
                Item::Receipts(Group { id, receipts, .. }) => Some(format!(
                    "{id}: {}",
                    receipts
                        .iter()
                        .map(|receipt| format!("{} {}", receipt.title, receipt.view.work.label))
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
                _ => None,
            })
            .collect()
    });
    assert_eq!(
        rows,
        [
            "u1",
            "r1: Another session Done, Another session Has a question"
        ]
    );
    let title = cx
        .debug_bounds("receipt:r1:child-2-title")
        .expect("the second receipt's title");
    let words = cx.update(|window, cx| {
        let t = minibot_tokens(cx);
        let mut font = gpui::font(t.font_ui);
        font.weight = gpui::FontWeight::SEMIBOLD;
        let text = "Another session";
        let run = gpui::TextRun {
            len: text.len(),
            font,
            color: t.ink,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window
            .text_system()
            .shape_line(text.into(), px(13.), &[run], None)
            .width
    });
    let scale = cx.update(|window, _| window.scale_factor());
    assert!(
        title.size.width + px(0.5 / scale) >= words,
        "the title shrank below its words: {title:?} < {words:?}"
    );
    assert!(cx.debug_bounds("receipt:r1:child-1-body").is_none());
    click(cx, "receipt:r1:child-1");
    let line = cx
        .debug_bounds("receipt:r1:child-1")
        .expect("the line stays");
    let body = cx
        .debug_bounds("receipt:r1:child-1-body")
        .expect("the body opens");
    assert!(body.origin.y >= line.origin.y + line.size.height);
    click(cx, "receipt:r1:child-2");
    assert!(cx.debug_bounds("receipt:r1:child-2-body").is_none());
    click(cx, "receipt:r1:child-1");
    assert!(cx.debug_bounds("receipt:r1:child-1-body").is_none());
}

fn live_dots(cx: &mut gpui::VisualTestContext) -> Vec<String> {
    cx.update(|window, _| {
        let side = px(3.5).scale(window.scale_factor());
        window
            .painted_quads()
            .iter()
            .filter(|quad| quad.bounds.size.width == side && quad.bounds.size.height == side)
            .map(|quad| format!("{:?} {:?}", quad.bounds.origin.y, quad.background))
            .collect()
    })
}

#[gpui::test]
fn a_working_turn_keeps_the_motion_clock_and_its_dots_move(cx: &mut gpui::TestAppContext) {
    let (_, cx) = drawn(cx, working_session());
    assert!(cx.update(|_, cx| minicode_ui::motion::running(cx)));
    let before = live_dots(cx);
    assert_eq!(before.len(), 3, "the background command's live dots");
    cx.executor().advance_clock(minicode_ui::motion::TICK * 8);
    cx.run_until_parked();
    assert_ne!(live_dots(cx), before);
}

#[gpui::test]
fn a_resolved_request_hides_its_card_and_a_pending_one_holds_its_actions(
    cx: &mut gpui::TestAppContext,
) {
    let tool = serde_json::json!({"role": "tool", "id": "t1", "title": "Bash", "kind": "execute",
        "detail": "pnpm test", "approval": {"requestId": "r2"}});
    let (_, gone) = shown_with(
        cx,
        session(tool.clone(), None),
        &[("r2", RequestOutcome::Gone)],
    );
    let ids: Vec<_> = gone.iter().map(approval_id).collect();
    assert_eq!(ids, [Some("r0")]);
    let (_, pending) = shown_with(cx, session(tool, None), &[("r2", RequestOutcome::Pending)]);
    let last = pending.last().expect("the running turn's card");
    assert_eq!(approval_id(last), Some("r2"));
    assert!(last.blocked);
    assert_eq!(last.outcome, Some(RequestOutcome::Pending));
}

pub(super) fn drawn(
    cx: &mut gpui::TestAppContext,
    value: HostSession,
) -> (Entity<Live>, &mut gpui::VisualTestContext) {
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        crate::app::apply_theme(minicode_theme::MiniMode::Night, cx);
    });
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| {
        live.status = Status::Open {
            generation: 1,
            environment: "atlas".into(),
        };
        live.home = Some(value);
    });
    let shown = live.clone();
    let (_, cx) = cx.add_window_view(move |_, cx| Conversation::new(shown, None, cx));
    cx.run_until_parked();
    (live, cx)
}

fn click(cx: &mut gpui::VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn the_cards_allow_reaches_the_machine(cx: &mut gpui::TestAppContext) {
    let tool = serde_json::json!({"role": "tool", "id": "t1", "title": "Bash", "kind": "execute",
        "detail": "pnpm test", "approval": {"requestId": "r2"}});
    let (live, cx) = drawn(cx, session(tool, None));
    let older = cx
        .debug_bounds("r0-request-allow")
        .expect("the older approval remains drawn");
    let current = cx
        .debug_bounds("r2-request-allow")
        .expect("the current approval remains drawn");
    assert_ne!(older, current);
    click(cx, "r0-request-allow");
    click(cx, "r0-request-deny");
    assert!(
        !live.read_with(cx, |live, _| live.requests.contains_key("r0")),
        "historical approval controls cannot send answers"
    );
    click(cx, "r2-request-allow");
    assert_eq!(
        live.read_with(cx, |live, _| live.requests.get("r2").cloned()),
        Some(RequestOutcome::Pending)
    );
}

#[gpui::test]
fn control_audit_deny_answers_the_current_request_with_a_deny_decision(
    cx: &mut gpui::TestAppContext,
) {
    let tool = serde_json::json!({"role": "tool", "id": "t1", "title": "Bash", "kind": "execute",
        "detail": "pnpm test", "approval": {"requestId": "r2"}});
    let (live, cx) = drawn(cx, session(tool, None));
    let actions = cx.update(|window, cx| {
        window
            .root::<Conversation>()
            .flatten()
            .expect("conversation")
            .read(cx)
            .actions
            .get("r2")
            .expect("current request")
            .0
            .clone()
    });
    let decisions = Rc::new(std::cell::RefCell::new(Vec::new()));
    let received = decisions.clone();
    cx.update(|_, cx| {
        cx.subscribe(&actions, move |_, event: &RequestActionsEvent, _| {
            if let RequestActionsEvent::Approve(decision) = event {
                received.borrow_mut().push(*decision);
            }
        })
        .detach()
    });
    click(cx, "r2-request-deny");
    assert_eq!(
        *decisions.borrow(),
        [minicode_connection::minicode_protocol::sessions::ApprovalDecision::Deny]
    );
    assert_eq!(
        live.read_with(cx, |live, _| live.requests.get("r2").cloned()),
        Some(RequestOutcome::Pending)
    );
}

#[gpui::test]
fn a_chosen_answer_reaches_the_machine(cx: &mut gpui::TestAppContext) {
    let reply = serde_json::json!({"role": "assistant", "id": "b1", "text": "Which one?"});
    let (live, cx) = drawn(cx, session(reply, None));
    click(cx, "q-request-option-a");
    click(cx, "q-request-continue");
    assert_eq!(
        live.read_with(cx, |live, _| live.requests.get("q").cloned()),
        Some(RequestOutcome::Pending)
    );
}

pub(crate) fn queued_session(
    busy: bool,
    queue: serde_json::Value,
    messages: &[&str],
) -> HostSession {
    let mut session = serde_json::json!({
        "id": "home-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
        "runtimeMode": "supervised", "title": "Mini", "cwd": "/p", "busy": busy,
        "blocks": [{"role": "user", "id": "u1", "text": "hi",
            "turn": {"runId": "run-1", "state": "settled"}}],
        "queuedMessages": messages
            .iter()
            .map(|message| serde_json::from_str(message).expect("a queued message"))
            .collect::<Vec<serde_json::Value>>(),
    });
    for (key, value) in queue.as_object().expect("queue fields") {
        session[key] = value.clone();
    }
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "idle",
        "createdAt": 1, "updatedAt": 3, "session": session,
    }))
    .expect("a queued host session")
}

pub(super) fn quiet_session(archived: bool) -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "p1", "app": "minibot", "revision": 1, "status": "idle",
        "createdAt": 1, "updatedAt": 3, "archived": archived,
        "session": {
            "id": "side-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": "Side", "cwd": "/p", "busy": false,
            "blocks": [],
        },
    }))
    .expect("a host session")
}

fn home_profile(home: &str) -> minicode_connection::minicode_protocol::minibot::MinibotProfile {
    serde_json::from_value(serde_json::json!({
        "name": "Mini", "shape": "round", "color": "green", "tone": "brief",
        "onboarded": true, "updatedAt": 1,
        "home": { "sessionId": home, "projectId": "home", "cwd": "/tmp/home" }
    }))
    .expect("a profile")
}

fn read_items(cx: &mut gpui::TestAppContext, set: impl FnOnce(&mut Live)) -> Vec<String> {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    live.update(cx, |live, _| {
        live.status = Status::Open {
            generation: 1,
            environment: "atlas".into(),
        };
        set(live);
    });
    live.read_with(cx, |live, _| {
        items(live, &None, None, None, None)
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Skeleton => Some("skeleton".to_owned()),
                Item::ReadFailed { reason, loaded } => Some(format!("failed:{reason}:{loaded}")),
                Item::Archived => Some("archived".to_owned()),
                Item::Empty => Some("empty".to_owned()),
                Item::Operation(key, _) => Some(format!("operation:{key}")),
                Item::Block(block, _) => Some(block.id().to_owned()),
                _ => None,
            })
            .collect()
    })
}

fn unread<'a>(
    cx: &'a mut gpui::TestAppContext,
    ended: &str,
) -> (Entity<Live>, &'a mut gpui::VisualTestContext) {
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        crate::app::apply_theme(minicode_theme::MiniMode::Night, cx);
    });
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let handle = runtime.handle().clone();
    let live = cx.new(|cx| Live::new(None, &handle, cx));
    let ended = ended.to_owned();
    live.update(cx, |live, _| {
        live.profile = Some(home_profile("home-1"));
        live.ended = Some(ended);
    });
    let shown = live.clone();
    let (_, cx) = cx.add_window_view(move |_, cx| Conversation::new(shown, None, cx));
    cx.run_until_parked();
    (live, cx)
}

#[gpui::test]
fn a_read_conversation_whose_feed_ends_keeps_its_turns_under_a_note(cx: &mut gpui::TestAppContext) {
    let shown = read_items(cx, |live| {
        live.home = Some(session(
            serde_json::json!({"role": "system", "id": "s1", "text": "Hello"}),
            None,
        ));
        live.ended = Some("gap".into());
    });
    assert_eq!(shown.first().map(String::as_str), Some("failed:gap:true"));
    assert!(shown.contains(&"u1".to_owned()));
}

#[gpui::test]
fn archive_asks_then_asks_to_stop_working_first_and_closes_once_archived(
    cx: &mut gpui::TestAppContext,
) {
    let (live, cx) = drawn(cx, quiet_session(false));
    let closed = Rc::new(std::cell::Cell::new(false));
    let seen = closed.clone();
    cx.update(|window, cx| {
        let conversation = window
            .root::<Conversation>()
            .flatten()
            .expect("the conversation is the root");
        conversation.update(cx, |conversation, cx| {
            conversation.set_on_close(
                Rc::new(move |_: &mut Window, _: &mut gpui::App| seen.set(true)),
                cx,
            );
            conversation.ask_archive(window, cx);
        });
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("archive-dialog").is_some());
    click(cx, "archive-confirm");
    assert_eq!(
        live.read_with(cx, |live, _| live.requests.get(ARCHIVE).cloned()),
        Some(RequestOutcome::Pending)
    );
    let settle = |cx: &mut gpui::VisualTestContext, outcome: RequestOutcome| {
        live.update(cx, |live, cx| {
            live.requests.insert(ARCHIVE.to_owned(), outcome);
            cx.notify();
        });
        cx.run_until_parked();
    };
    settle(cx, RequestOutcome::Refused(SESSION_WORKING.to_owned()));
    assert!(
        cx.debug_bounds("archive-dialog").is_some(),
        "Stop and archive?"
    );
    click(cx, "archive-confirm");
    assert_eq!(
        live.read_with(cx, |live, _| live.requests.get(ARCHIVE).cloned()),
        Some(RequestOutcome::Pending)
    );
    assert!(!closed.get());
    settle(cx, RequestOutcome::Accepted);
    assert!(closed.get());
}
