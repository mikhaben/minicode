use gpui::{Modifiers, point, px};
use minicode_ui::locator::{Find, find, located, start_locating};

use super::*;
use crate::composer::ComposerEvent;
use crate::workspace::tabs::present;

pub(super) type Served<'a> = (
    Flow<'a>,
    crate::support::MockServer,
    tokio::runtime::Runtime,
);

pub(super) fn demo_flow<'a>(cx: &'a mut TestAppContext, scenario: &str) -> Option<Served<'a>> {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve(scenario);
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let flow = start(cx, runtime.handle().clone(), source);
    Some((flow, server, runtime))
}

pub(super) fn project_of(workspace: &Workspace, session_id: &str) -> (String, String) {
    let row = workspace
        .sessions
        .rows()
        .find(|row| row.id == session_id)
        .unwrap_or_else(|| panic!("{session_id} is listed"));
    let project = workspace
        .sessions
        .projects()
        .iter()
        .find(|project| project.id == row.project_id)
        .expect("its project");
    (unscoped(&project.id).1, project.cwd.clone())
}

pub(super) fn until_drawn(flow: &mut Flow, selector: &str) -> gpui::Bounds<gpui::Pixels> {
    let selector: &'static str = selector.to_owned().leak();
    let started = Instant::now();
    loop {
        flow.cx.update(|window, _| window.refresh());
        flow.cx.run_until_parked();
        if let Some(bounds) = flow.cx.debug_bounds(selector) {
            return bounds;
        }
        assert!(
            started.elapsed() < WAIT,
            "{selector} is not drawn within {WAIT:?}"
        );
        std::thread::sleep(POLL);
    }
}

pub(super) fn press_found(flow: &mut Flow, target: Find) {
    flow.cx.update(|_, cx| start_locating(cx));
    let found = minicode_launch::testing::wait_for(flow.cx, &target, None, WAIT);
    flow.cx
        .simulate_click(found.bounds.center(), Modifiers::none());
    flow.cx.run_until_parked();
}

pub(super) fn click(flow: &mut Flow, selector: &str) {
    let bounds = until_drawn(flow, selector);
    flow.cx.simulate_click(bounds.center(), Modifiers::none());
    flow.cx.run_until_parked();
}

pub(super) fn shown_ids(workspace: &Workspace) -> Vec<String> {
    workspace
        .rail_items
        .iter()
        .filter_map(|item| match &item.item {
            Item::Session(card) => Some(card.id.clone()),
            _ => None,
        })
        .collect()
}

pub(super) fn title_tabs(workspace: &Workspace) -> Vec<(String, bool)> {
    let active = workspace.decks.active_id();
    workspace
        .strip_tabs()
        .into_iter()
        .map(|tab| {
            let row = workspace
                .sessions
                .rows()
                .find(|row| row.id == tab.content_id);
            (
                present(tab, row, false).label,
                active == Some(tab.id.as_str()),
            )
        })
        .collect()
}

pub(super) fn transcript_has(workspace: &Workspace, cx: &App, text: &str) -> bool {
    workspace
        .open
        .as_ref()
        .and_then(|view| view.read(cx).live().value())
        .is_some_and(|value| {
            user_texts(value)
                .iter()
                .chain(assistant_texts(value).iter())
                .any(|shown| shown.contains(text))
        })
}

pub(super) const SAVED: &str = "session-6";

pub(super) fn restored(flow: &mut Flow) {
    flow.open(SAVED);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        let others = workspace
            .decks
            .tabs()
            .iter()
            .filter(|tab| tab.content_id != SAVED)
            .map(|tab| tab.id.clone())
            .collect();
        workspace.close_tabs(others, window, cx);
    });
    flow.until("the saved conversation is the one tab", |workspace, cx| {
        (workspace.decks.tabs().len() == 1
            && workspace.decks.active_session() == Some(SAVED)
            && transcript_has(workspace, cx, "Review minicode change 6"))
        .then_some(())
    });
}

pub(super) fn fresh_conversation(flow: &mut Flow, text: &str) -> String {
    restored(flow);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let (draft, shell) = flow.workspace.read_with(flow.cx, |workspace, _| {
        (
            workspace.new_session_draft().cloned().expect("a draft"),
            workspace.decks.active_session().map(str::to_owned),
        )
    });
    flow.until("the new-chat defaults load", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update(flow.cx, |_, cx| {
        cx.emit(ComposerEvent::Send {
            text: text.into(),
            opposite: false,
            attachments: Vec::new(),
        })
    });
    flow.until("the created session opens in the tab", |workspace, _| {
        let active = workspace.decks.active_session()?;
        (Some(active) != shell.as_deref()
            && workspace.new_session_draft().is_none()
            && workspace.open.is_some())
        .then(|| active.to_owned())
    })
}

#[gpui::test]
fn deleting_an_open_conversation_from_its_history_row_closes_it_without_a_dialog(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    flow.cx.update(|_, cx| start_locating(cx));
    let created = fresh_conversation(&mut flow, "Conversation to delete");
    flow.until("the created row lists", |workspace, _| {
        shown_ids(workspace).contains(&created).then_some(())
    });
    flow.until("the transcript shows it", |workspace, cx| {
        transcript_has(workspace, cx, "Conversation to delete").then_some(())
    });
    flow.call::<minicode_connection::minicode_protocol::sessions::SessionsCancel>(
        minicode_connection::minicode_protocol::sessions::SessionCancelParams {
            session_id: unscoped(&created).1.to_string(),
            run_id: None,
            agents: Some(true),
            app: None,
        },
    );
    flow.until(
        "the conversation is idle, so Delete asks nothing",
        |workspace, _| {
            let row = workspace.summary_of(&created)?;
            (!minicode_app_client::rules::session_list::is_session_busy(&row, false)).then_some(())
        },
    );
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.open_session_menu(&created, point(px(80.), px(80.)), cx)
    });
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    minicode_launch::testing::render_frame(flow.cx);
    let delete = flow.cx.read(|cx| {
        find(located(cx), &Find::Label("Delete".into()), None)
            .expect("the row's Delete action")
            .bounds
    });
    flow.cx.simulate_click(delete.center(), Modifiers::none());
    flow.cx.run_until_parked();
    assert!(
        !flow.cx.has_pending_prompt(),
        "an idle conversation is deleted without a dialog"
    );
    flow.until_sent_with(
        "\"method\":\"sessions.delete\"",
        &[&format!("\"sessionId\":\"{}\"", unscoped(&created).1)],
    );
    flow.until("the row leaves the history", |workspace, _| {
        (!shown_ids(workspace).contains(&created)).then_some(())
    });
    flow.until("the conversation closes", |workspace, cx| {
        (!transcript_has(workspace, cx, "Conversation to delete")
            && !workspace
                .decks
                .tabs()
                .iter()
                .any(|tab| tab.content_id == created))
        .then_some(())
    });
    assert!(
        !flow.cx.has_pending_prompt(),
        "a single delete asks nothing"
    );
}

#[gpui::test]
fn keeps_a_busy_conversation_the_deck_moved_away_from(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let busy = SAVED.to_owned();
    flow.send("Keep running while parked");
    flow.until_action("the turn runs", ComposerPrimaryAction::Stop);
    let other = flow.until("another listed session", |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.id == "session-9")
            .map(|row| row.id.clone())
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_id(&other, window, cx)
    });
    flow.until("session-9's transcript shows", |workspace, cx| {
        let view = workspace.open.as_ref()?.read(cx);
        (view.key().session_id == other
            && transcript_has(workspace, cx, "Review minicode change 9"))
        .then_some(())
    });
    assert!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| workspace.decks.tabs().len())
            == 1,
        "the deck moved; no second tab opened"
    );
    flow.until(
        "the parked conversation follows its turn to the approval it waits on",
        |workspace, cx| {
            let (view, _) = workspace.views.get(&busy)?;
            let value = view.read(cx).live().value()?;
            value
                .session
                .blocks
                .iter()
                .any(|block| {
                    matches!(block.as_ref(), Block::Tool(tool)
                        if tool.approval.as_ref().is_some_and(|approval| approval.decided.is_none()))
                })
                .then_some(())
        },
    );
    let frames = flow.sent.frames.lock().expect("sent frames").clone();
    let subscribed = session_subscriptions(&frames, &busy);
    assert!(
        !subscribed.is_empty(),
        "the parked conversation was subscribed"
    );
    assert!(
        unsubscribed(&frames)
            .iter()
            .all(|id| !subscribed.contains(id)),
        "moving the deck never unsubscribed the busy conversation"
    );
}

fn frames_of<'a>(
    frames: &'a [String],
    kind: &'a str,
) -> impl Iterator<Item = serde_json::Value> + 'a {
    frames
        .iter()
        .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
        .filter(move |frame| frame["t"] == kind)
}

fn session_subscriptions(frames: &[String], session_id: &str) -> Vec<u64> {
    frames_of(frames, "sub")
        .filter(|frame| frame["topic"] == "session" && frame["params"]["sessionId"] == session_id)
        .filter_map(|frame| frame["id"].as_u64())
        .collect()
}

fn unsubscribed(frames: &[String]) -> Vec<u64> {
    frames_of(frames, "unsub")
        .filter_map(|frame| frame["id"].as_u64())
        .collect()
}

pub(super) fn open_agent_parent(flow: &mut Flow) {
    restored(flow);
    flow.open("agent-parent");
    flow.until("the parent's transcript shows", |workspace, cx| {
        transcript_has(workspace, cx, "Fix the token refresh race").then_some(())
    });
    click(flow, "overview-toggle");
}

#[gpui::test]
fn agents_opens_an_agent_from_the_overview_in_a_new_active_title_tab(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    open_agent_parent(&mut flow);
    click(&mut flow, "overview-agent-agent-token-fixer");
    flow.until("the agent's own session opens", |workspace, cx| {
        (workspace
            .open
            .as_ref()
            .is_some_and(|view| view.read(cx).row_id() == "agent-token-fixer")
            && transcript_has(workspace, cx, "the race is fixed"))
        .then_some(())
    });
    let tabs = flow
        .workspace
        .read_with(flow.cx, |workspace, _| title_tabs(workspace));
    assert_eq!(
        tabs,
        vec![
            ("Harden token refresh".to_owned(), false),
            ("Token fixer".to_owned(), true),
        ]
    );
    until_drawn(&mut flow, "title-tabs-tab-1");
    assert!(
        flow.cx.debug_bounds("title-tabs-tab-2").is_none(),
        "the strip draws only the atlas project's two tabs"
    );
}

#[gpui::test]
fn agents_opens_an_agents_report_from_the_overview_in_its_own_tab(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    open_agent_parent(&mut flow);
    click(&mut flow, "overview-tab-artifacts");
    click(&mut flow, "overview-artifact-token-race-report");
    flow.until("the report's tab opens", |workspace, _| {
        title_tabs(workspace)
            .iter()
            .any(|(title, active)| *active && title == "Token refresh race")
            .then_some(())
    });
    flow.until("the report is the active tab's file", |workspace, _| {
        workspace
            .decks
            .active_file()
            .and_then(|file| file.artifact.as_ref())
            .filter(|artifact| artifact.id == "token-race-report")
            .map(|_| ())
    });
    until_drawn(&mut flow, "artifact-view-token-race-report");
    let started = Instant::now();
    while flow.cx.debug_bounds("artifact-state").is_some() {
        assert!(
            started.elapsed() < WAIT,
            "the report never left its loading or error state"
        );
        std::thread::sleep(POLL);
        flow.cx.update(|window, _| window.refresh());
        flow.cx.run_until_parked();
    }
}
