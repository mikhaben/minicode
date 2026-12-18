use minicode_connection::link::ConnectInfo;
use minicode_connection::minicode_protocol::sessions::RuntimeMode;
use serde_json::Value;

use super::*;
use crate::access_picker::{ACCESS_MENU, ACCESS_PICKER};
use crate::composer::operator::{OPERATOR_CONFIRM, OPERATOR_PILL, OPERATOR_ROW};
use crate::support::serve;

fn frames(flow: &Flow, method: &str) -> Vec<Value> {
    flow.sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter_map(|frame| serde_json::from_str::<Value>(frame).ok())
        .filter(|frame| frame["method"] == method)
        .collect()
}

fn press(flow: &mut Flow, selector: &'static str) {
    let started = Instant::now();
    let bounds = loop {
        flow.cx.update(|window, _| window.refresh());
        flow.cx.run_until_parked();
        if let Some(bounds) = flow.cx.debug_bounds(selector) {
            break bounds;
        }
        assert!(started.elapsed() < WAIT, "{selector} is not drawn");
        std::thread::sleep(POLL);
    };
    flow.cx
        .simulate_click(bounds.center(), gpui::Modifiers::none());
    flow.cx.run_until_parked();
}

#[gpui::test]
fn a_new_chat_picks_its_access_without_a_session_and_starts_with_it(cx: &mut TestAppContext) {
    cx.update(minicode_ui::field::bind_keys);
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.open("session-6");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let draft = flow.until("the new chat is ready", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    });
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    assert!(
        flow.cx.debug_bounds("composer-model").is_some(),
        "the new chat shows its model"
    );
    press(&mut flow, ACCESS_PICKER);
    assert!(flow.cx.debug_bounds(ACCESS_MENU).is_some());
    press(&mut flow, "access-mode-Full access");
    flow.until("the draft starts with full access", |_, cx| {
        (draft.read(cx).start()?.access == RuntimeMode::FullAccess).then_some(())
    });
    let sent = flow.sent.clone();
    flow.until("the pick is remembered", |_, _| {
        sent.frames
            .lock()
            .expect("sent frames")
            .iter()
            .filter_map(|frame| serde_json::from_str::<Value>(frame).ok())
            .any(|frame| {
                frame["method"] == "settings.set"
                    && frame["params"]["value"]["runtimeMode"] == "full-access"
            })
            .then_some(())
    });
    assert!(
        frames(&flow, "sessions.configure").is_empty(),
        "a chat not created yet has no session to configure"
    );
    let input = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    input.update(flow.cx, |input, cx| {
        input.type_and_send("Start with full access", false, cx)
    });
    flow.until_sent_as("sessions.create", "Start with full access");
    assert_eq!(
        frames(&flow, "sessions.create")[0]["params"]["runtimeMode"],
        "full-access"
    );
}

fn press_button(flow: &mut Flow, id: &'static str) {
    flow.cx.update(|window, cx| {
        minicode_ui::locator::start_locating(cx);
        minicode_ui::locator::begin_frame(cx);
        window.refresh();
    });
    flow.cx.run_until_parked();
    flow.cx.update(|window, cx| {
        let located = minicode_ui::locator::located(cx).to_vec();
        let button =
            minicode_ui::locator::find(&located, &minicode_ui::locator::Find::Id(id.into()), None)
                .unwrap_or_else(|| panic!("{id} is not drawn"))
                .clone();
        minicode_ui::locator::press(&button, window, cx);
    });
    flow.cx.run_until_parked();
}

#[gpui::test]
fn a_new_chat_turns_operator_on_after_asking_and_creates_its_session_with_it(
    cx: &mut TestAppContext,
) {
    cx.update(minicode_ui::field::bind_keys);
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.open("session-6");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let draft = flow.until("the new chat is ready", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    });
    press(&mut flow, "composer-plus");
    press(&mut flow, OPERATOR_ROW);
    assert!(flow.cx.debug_bounds(OPERATOR_CONFIRM).is_some());
    press_button(&mut flow, "operator-confirm-confirm");
    assert!(flow.cx.debug_bounds(OPERATOR_PILL).is_some());
    assert!(
        frames(&flow, "sessions.setAgentMode").is_empty(),
        "a chat not created yet keeps Operator until its create"
    );
    let input = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    input.update(flow.cx, |input, cx| {
        input.type_and_send("Look across the machine", false, cx)
    });
    flow.until_sent_as("sessions.create", "Look across the machine");
    assert_eq!(
        frames(&flow, "sessions.create")[0]["params"]["agentMode"],
        "operator"
    );
}

#[gpui::test]
fn a_new_chat_creates_its_session_with_the_objectives_it_kept(cx: &mut TestAppContext) {
    cx.update(minicode_ui::field::bind_keys);
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.open("session-6");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let draft = flow.until("the new chat is ready", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    });
    let input = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    input.update(flow.cx, |input, cx| {
        input.type_and_send("/objective Keep the tests green", false, cx)
    });
    flow.cx.run_until_parked();
    assert!(
        frames(&flow, "sessions.addObjective").is_empty(),
        "a chat not created yet keeps its objective"
    );
    input.update(flow.cx, |input, cx| {
        input.type_and_send("Refactor the rail", false, cx)
    });
    flow.until_sent_as("sessions.create", "Refactor the rail");
    assert_eq!(
        frames(&flow, "sessions.create")[0]["params"]["objectives"],
        serde_json::json!(["Keep the tests green"])
    );
}

#[gpui::test]
fn a_new_chat_in_draft_mode_creates_its_session_without_starting_and_saves_the_draft(
    cx: &mut TestAppContext,
) {
    cx.update(minicode_ui::field::bind_keys);
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.open("session-6");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let draft = flow.until("the new chat is ready", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    });
    press(&mut flow, "composer-plus");
    press(&mut flow, crate::composer::DRAFT_ROW);
    let input = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    input.update(flow.cx, |input, cx| input.restore_new_worktree(cx));
    flow.until("the draft's worktree base is main", |_, cx| {
        input
            .read(cx)
            .draft_workspace(cx)
            .filter(|choice| choice.base.as_deref() == Some("main"))
    });
    input.update(flow.cx, |input, cx| {
        input.type_and_send("Plan the rail later", false, cx)
    });
    flow.until_sent_as("sessions.draft", "Plan the rail later");
    let created = frames(&flow, "sessions.create");
    assert!(
        created[0]["params"]
            .get("initialMessage")
            .is_none_or(Value::is_null),
        "the agent does not start: {created:?}"
    );
    flow.until("the created session opens", |workspace, _| {
        (workspace.new_session_draft().is_none() && workspace.open.is_some()).then_some(())
    });
    assert!(frames(&flow, "sessions.send").is_empty());
    assert!(
        frames(&flow, "worktrees.create").is_empty(),
        "saving a Draft must not create a worktree"
    );
    let selected = frames(&flow, "sessions.selectWorktree");
    assert!(selected.iter().any(|frame| frame["params"]["mode"] == "worktree" && frame["params"]["base"] == "main"), "the saved Draft carries its chosen mode and base: {selected:?}");
    let block = flow.until("the saved Draft is visible", |workspace, cx| {
        live_value(workspace, cx)?
            .session
            .blocks
            .iter()
            .find_map(|block| match block.as_ref() {
                Block::User(user) if user.draft => Some(user.id.clone()),
                _ => None,
            })
    });
    let choice = flow.view().read_with(flow.cx, |view, cx| {
        view.composer().read(cx).draft_workspace(cx)
    });
    assert!(
        choice.is_some_and(|choice| choice.mode
            == minicode_connection::minicode_protocol::sessions::WorkspaceMode::Worktree
            && choice.base.as_deref() == Some("main")),
        "the saved Draft still presents its pending worktree and base"
    );
    press(
        &mut flow,
        Box::leak(format!("user:{block}-send-draft").into_boxed_str()),
    );
    flow.until_sent_as("sessions.send", "Plan the rail later");
    let created_trees = frames(&flow, "worktrees.create");
    assert_eq!(
        created_trees.len(),
        1,
        "the first send creates exactly one worktree: {created_trees:?}"
    );
    assert_eq!(created_trees[0]["params"]["base"], "main");
}

#[gpui::test]
fn a_new_chat_whose_draft_save_fails_retries_into_the_session_it_created(cx: &mut TestAppContext) {
    cx.update(minicode_ui::field::bind_keys);
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let control = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.open("session-6");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let draft = flow.until("the new chat is ready", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    });
    let sessions_before = flow
        .workspace
        .read_with(flow.cx, |workspace, _| workspace.sessions.rows().count());
    control.send(serde_json::json!({
        "action": "fail", "method": "sessions.draft", "times": 1,
        "error": crate::support::mock_fault::wire_error("internal", "the disk is full"),
    }));
    press(&mut flow, "composer-plus");
    press(&mut flow, crate::composer::DRAFT_ROW);
    let input = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    input.update(flow.cx, |input, cx| input.restore_new_worktree(cx));
    input.update(flow.cx, |input, cx| {
        input.type_and_send("Plan the rail later", false, cx)
    });
    flow.until("the refusal shows on the new chat", |_, cx| {
        draft
            .read(cx)
            .error()
            .filter(|error| error.starts_with(crate::composer::DRAFT_FAILED))
            .map(|_| ())
    });
    let kept = input.read_with(flow.cx, |input, cx| input.draft(cx).map(|draft| draft.text));
    assert_eq!(
        kept.as_deref(),
        Some("Plan the rail later"),
        "the text stays"
    );
    assert!(
        flow.workspace.read_with(flow.cx, |workspace, _| workspace
            .new_session_draft()
            .is_some()),
        "the tab is still the new chat"
    );
    input.update(flow.cx, |input, cx| {
        input.toggle_draft_workspace(cx);
        input.type_and_send("Plan the rail later", false, cx)
    });
    flow.until("the created session opens", |workspace, _| {
        (workspace.new_session_draft().is_none() && workspace.open.is_some()).then_some(())
    });
    assert_eq!(
        frames(&flow, "sessions.create").len(),
        1,
        "the retry creates nothing"
    );
    let saves = frames(&flow, "sessions.draft");
    assert_eq!(
        frames(&flow, "sessions.selectWorktree")
            .last()
            .expect("workspace selection")["params"]["mode"],
        "current",
        "a retry can replace the pending worktree with Current checkout"
    );
    assert_eq!(saves.len(), 2);
    assert_eq!(
        saves[0]["params"]["sessionId"], saves[1]["params"]["sessionId"],
        "the retry saves into the session the first try created"
    );
    flow.until("one new session holds the draft", |workspace, _| {
        let rows: Vec<_> = workspace.sessions.rows().collect();
        (rows.len() == sessions_before + 1
            && rows
                .iter()
                .any(|row| row.draft && saves[1]["params"]["sessionId"] == row.id.as_str()))
        .then_some(())
    });
}
