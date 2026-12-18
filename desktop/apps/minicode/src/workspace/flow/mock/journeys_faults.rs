use gpui::Modifiers;
use minicode_connection::minicode_protocol::sessions::{
    ProjectsOpen, ProjectsOpenParams, SessionDraftParams, SessionsDraft,
};
use serde_json::json;

use super::journeys::{SAVED, click, restored, transcript_has, until_drawn};
use super::*;
use crate::support::mock_fault::{FaultControl, wire_error};

mod delivery_remaining;

fn shown(workspace: &Workspace, cx: &App, session_id: &str) -> bool {
    workspace
        .open
        .as_ref()
        .is_some_and(|view| view.read(cx).key().session_id == session_id)
}

#[gpui::test]
fn keeps_the_conversation_picked_last_when_an_earlier_pick_finishes_loading_after_it(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let control = FaultControl::open(runtime.handle(), &server);
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    restored(&mut flow);
    control.send(
        json!({ "action": "hold", "topic": "session", "match": { "sessionId": "session-3" } }),
    );
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.select_card("session-3", Modifiers::none(), window, cx)
    });
    flow.cx.run_until_parked();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.select_card("session-9", Modifiers::none(), window, cx)
    });
    flow.until("session-9's transcript shows", |workspace, cx| {
        (shown(workspace, cx, "session-9")
            && transcript_has(workspace, cx, "Review minicode change 9"))
        .then_some(())
    });
    control.send(json!({ "action": "release", "topic": "session" }));
    flow.until("the earlier pick still loads", |workspace, cx| {
        workspace
            .views
            .get("session-3")
            .and_then(|(view, _)| view.read(cx).live().value())
            .map(|_| ())
    });
    assert!(
        flow.workspace
            .read_with(flow.cx, |workspace, cx| shown(workspace, cx, "session-9")
                && transcript_has(workspace, cx, "Review minicode change 9")),
        "the pick made last keeps the focus"
    );
}

const ALWAYS: u32 = 1_000;

#[gpui::test]
fn shows_the_daemons_own_words_for_a_refused_session_list_and_an_unreadable_project_catalog(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let control = FaultControl::open(runtime.handle(), &server);
    let work = control.call::<ProjectsOpen>(ProjectsOpenParams {
        cwd: "/tmp/agent-work".into(),
        app: None,
    });
    let membership = "cannot decode setting projects.unlisted, so no project's membership is known; restore the database from a backup or reset it (DEV.md, Data folders)";
    let limit = "too many subscriptions subscriptions=1024, asked for 1025";
    let mut refusal = wire_error("internal", membership);
    refusal["reason"] = json!("project_membership_unreadable");
    control.send(
        json!({ "action": "fail", "method": "projects.list", "error": refusal, "times": ALWAYS }),
    );
    control.send(json!({
        "action": "fail", "topic": "sessions.list", "match": { "projectId": work.id },
        "error": wire_error("limit_exceeded", limit), "end": "limit_exceeded", "times": ALWAYS,
    }));
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.until("the machine's projects load", |workspace, _| {
        workspace
            .sessions
            .projects()
            .iter()
            .any(|project| project.id == work.id)
            .then_some(())
    });
    control
        .send(json!({ "action": "end", "topic": "projects", "error": refusal, "end": "failed" }));
    let expected = vec![
        format!("Couldn\u{2019}t load projects: {membership}"),
        format!("Couldn\u{2019}t load sessions for agent-work: {limit}"),
    ];
    flow.until(
        "both refusals show in the daemon's words",
        |workspace, _| {
            (workspace.load_failures.lines(workspace.sessions.projects()) == expected).then_some(())
        },
    );
    until_drawn(&mut flow, "rail-load-failure-1");
    let problems = flow
        .workspace
        .read_with(flow.cx, |workspace, _| workspace.problems.clone());
    assert!(
        problems
            .iter()
            .all(|problem| !problem.contains("projects") && !problem.contains("sessions")),
        "the refusals are not reported a second time: {problems:?}"
    );
}

const MINICODE_CWD: &str = "/Users/demo/code/minicode";

fn rail_paths(workspace: &Workspace, cx: &App) -> (Vec<String>, bool) {
    let model = workspace.rail_model(cx);
    let paths = model
        .pinned
        .iter()
        .chain(model.groups.iter().flat_map(|group| &group.projects))
        .chain(model.projects.iter())
        .map(|project| project.path.clone())
        .collect();
    (paths, model.empty)
}

fn faulted_flow<'a>(
    cx: &'a mut TestAppContext,
    faults: &[serde_json::Value],
) -> Option<(
    Flow<'a>,
    FaultControl,
    crate::support::MockServer,
    tokio::runtime::Runtime,
)> {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let control = FaultControl::open(runtime.handle(), &server);
    for fault in faults {
        control.send(fault.clone());
    }
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let flow = start(cx, runtime.handle().clone(), source);
    Some((flow, control, server, runtime))
}

#[gpui::test]
fn keeps_the_project_rail_from_claiming_no_projects_while_the_project_read_is_pending(
    cx: &mut TestAppContext,
) {
    let hold = json!({ "action": "hold", "topic": "projects" });
    let Some((mut flow, control, _server, _runtime)) = faulted_flow(cx, &[hold]) else {
        return;
    };
    flow.until_sent_with("\"topic\":\"projects\"", &[]);
    flow.cx.run_until_parked();
    let (paths, empty) = flow.workspace.read_with(flow.cx, rail_paths);
    assert!(
        !empty,
        "the rail says No projects yet before the machine answered, with {paths:?}"
    );
    control.send(json!({ "action": "release", "topic": "projects" }));
    flow.until("the machine's projects fill the rail", |workspace, cx| {
        let (paths, empty) = rail_paths(workspace, cx);
        (!empty && paths.iter().any(|path| path == MINICODE_CWD)).then_some(())
    });
}

#[gpui::test]
fn keeps_listed_project_rail_entries_when_the_project_read_later_fails(cx: &mut TestAppContext) {
    let Some((mut flow, control, _server, _runtime)) = faulted_flow(cx, &[]) else {
        return;
    };
    flow.until("the machine's projects fill the rail", |workspace, cx| {
        rail_paths(workspace, cx)
            .0
            .iter()
            .any(|path| path == MINICODE_CWD)
            .then_some(())
    });
    control.send(json!({
        "action": "end", "topic": "projects",
        "error": wire_error("unavailable", "post-mount projects unavailable"), "end": "failed",
    }));
    flow.until("the refusal shows", |workspace, _| {
        (!workspace
            .load_failures
            .lines(workspace.sessions.projects())
            .is_empty())
        .then_some(())
    });
    let (paths, empty) = flow.workspace.read_with(flow.cx, rail_paths);
    assert!(
        !empty && paths.iter().any(|path| path == MINICODE_CWD),
        "the listed projects stay after the read fails: {paths:?}, empty {empty}"
    );
}

const RESTORED_DRAFT: &str = "Restored draft";

fn restored_draft(flow: &mut Flow) -> String {
    restored(flow);
    flow.until("the restored draft shows", |workspace, cx| {
        let value = workspace.open.as_ref()?.read(cx).live().value()?;
        value
            .session
            .blocks
            .iter()
            .find_map(|block| match block.as_ref() {
                Block::User(user) if user.draft && user.text == RESTORED_DRAFT => {
                    Some(user.id.clone())
                }
                _ => None,
            })
    })
}

fn sends(flow: &Flow) -> usize {
    flow.sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter(|frame| frame.contains("\"method\":\"sessions.send\""))
        .count()
}

fn refused_while_models_load(flow: &mut Flow, draft: &str) {
    let send = format!("user:{draft}-send-draft");
    click(flow, &send);
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    flow.send("Typed while models load");
    flow.until_action(
        "the composer holds its text unsent",
        ComposerPrimaryAction::DisabledSend,
    );
    assert_eq!(sends(flow), 0, "nothing sends while the models load");
}

fn draft_sends(flow: &mut Flow, draft: &str) {
    let started = Instant::now();
    loop {
        flow.cx.update(|window, _| window.refresh());
        flow.cx.run_until_parked();
        if flow.cx.debug_bounds("session-notice").is_none() {
            break;
        }
        assert!(
            started.elapsed() < WAIT,
            "the models notice stays within {WAIT:?}"
        );
        std::thread::sleep(POLL);
    }
    click(flow, &format!("user:{draft}-send-draft"));
    flow.until_sent_with(
        "\"method\":\"sessions.send\"",
        &[&format!("\"draftBlockId\":\"{draft}\"")],
    );
    assert_eq!(sends(flow), 1, "one click sends the draft once");
}

fn draft_flow<'a>(
    cx: &'a mut TestAppContext,
    fault: serde_json::Value,
) -> Option<(
    Flow<'a>,
    FaultControl,
    crate::support::MockServer,
    tokio::runtime::Runtime,
)> {
    let (flow, control, server, runtime) = faulted_flow(cx, &[fault])?;
    control.call::<SessionsDraft>(SessionDraftParams {
        session_id: SAVED.into(),
        text: RESTORED_DRAFT.into(),
        attachments: Vec::new(),
        app: None,
    });
    Some((flow, control, server, runtime))
}

#[gpui::test]
fn blocks_a_restored_draft_at_the_local_submission_boundary_while_its_project_provider_is_pending(
    cx: &mut TestAppContext,
) {
    let hold = json!({ "action": "hold", "method": "models.list" });
    let Some((mut flow, control, _server, _runtime)) = draft_flow(cx, hold) else {
        return;
    };
    let draft = restored_draft(&mut flow);
    until_drawn(&mut flow, "session-notice");
    assert!(flow.cx.debug_bounds("session-notice-retry").is_none());
    refused_while_models_load(&mut flow, &draft);
    control.send(json!({ "action": "release", "method": "models.list" }));
    draft_sends(&mut flow, &draft);
}

#[gpui::test]
fn blocks_a_restored_draft_at_the_local_submission_boundary_while_its_project_provider_is_failed(
    cx: &mut TestAppContext,
) {
    let fail = json!({
        "action": "fail", "method": "models.list",
        "error": wire_error("unavailable", "unavailable"), "times": ALWAYS,
    });
    let Some((mut flow, control, _server, _runtime)) = draft_flow(cx, fail) else {
        return;
    };
    let draft = restored_draft(&mut flow);
    until_drawn(&mut flow, "session-notice-retry");
    refused_while_models_load(&mut flow, &draft);
    control.send(json!({ "action": "clear", "method": "models.list" }));
    click(&mut flow, "session-notice-retry");
    draft_sends(&mut flow, &draft);
}

#[gpui::test]
fn holds_a_new_chat_send_until_its_model_choice_lands(cx: &mut TestAppContext) {
    let hold = json!({ "action": "hold", "method": "models.list" });
    let Some((mut flow, control, _server, _runtime)) = faulted_flow(cx, &[hold]) else {
        return;
    };
    restored(&mut flow);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let draft = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace.new_session_draft().cloned().expect("a draft")
    });
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    let text = "Typed before the model choice";
    composer.update(flow.cx, |composer, cx| {
        composer.type_and_send(text, false, cx)
    });
    flow.cx.run_until_parked();
    assert!(draft.read_with(flow.cx, |draft, _| draft.start().is_none()));
    assert_eq!(
        composer.read_with(flow.cx, |composer, cx| composer.primary_action(cx)),
        ComposerPrimaryAction::DisabledSend
    );
    let created = |flow: &Flow| {
        flow.sent
            .frames
            .lock()
            .expect("sent frames")
            .iter()
            .any(|frame| frame.contains("\"method\":\"sessions.create\""))
    };
    assert!(
        !created(&flow),
        "nothing is created before the model choice"
    );
    control.send(json!({ "action": "release", "method": "models.list" }));
    flow.until("the model choice lands", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    assert_eq!(
        composer.read_with(flow.cx, |composer, cx| composer.primary_action(cx)),
        ComposerPrimaryAction::Send,
        "the typed text waits in the composer"
    );
    assert!(
        !created(&flow),
        "landing the choice sends nothing by itself"
    );
    composer.update(flow.cx, |composer, cx| {
        composer.type_and_send(text, false, cx)
    });
    flow.until_sent_with("\"method\":\"sessions.create\"", &[text]);
}
