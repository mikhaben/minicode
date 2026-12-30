use minicode_connection::leases::{Leases, ReadState};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::agent::{AgentsActive, AgentsWatching};
use minicode_connection::minicode_protocol::jobs::JobsActiveTopic;

use super::*;

#[derive(Debug, PartialEq)]
enum Read {
    Live,
    Other,
}

fn read<T>(state: ReadState<T>) -> Read {
    match state {
        ReadState::Live(_) => Read::Live,
        ReadState::Stale(_) | ReadState::Loading | ReadState::Error(_) => Read::Other,
    }
}

#[gpui::test]
fn an_open_remote_chat_follows_its_agents_and_jobs_again_after_its_machine_reconnects(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, server, runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    let control = FaultControl::open(runtime.handle(), &server);
    let watching = flow.cx.update(|_, cx| Leases::<AgentsWatching>::shared(cx));
    let active = flow.cx.update(|_, cx| Leases::<AgentsActive>::shared(cx));
    let jobs = flow
        .cx
        .update(|_, cx| Leases::<JobsActiveTopic>::shared(cx));
    let remote = MachineId(REMOTE.into());
    let feeds = move |want: Read| {
        let (watching, active, jobs, remote) = (
            watching.clone(),
            active.clone(),
            jobs.clone(),
            remote.clone(),
        );
        move |_: &Workspace, cx: &App| {
            let watched = read(watching.read(cx).state(&remote, SAVED));
            let listed = read(active.read(cx).state(&remote, ""));
            let jobs = read(jobs.read(cx).state(&remote, ""));
            (watched == want && listed == want && jobs == want).then_some(())
        }
    };
    bridged(&mut flow);
    flow.open(&remote_id(SAVED));
    flow.until("the remote chat's feeds go live", feeds(Read::Live));
    control.call::<MachinesDisconnect>(MachineIdParams { id: GATEWAY.into() });
    flow.until(
        "the removed machine's feeds are forgotten",
        feeds(Read::Other),
    );
    control.call::<MachinesConnect>(MachineIdParams { id: GATEWAY.into() });
    flow.until(
        "the agent and Jobs feeds follow the machine again",
        feeds(Read::Live),
    );
}

const DOCS: &str = "agent-docs-updater";
const GRANDCHILD: &str = "agent-fixture-builder";

#[gpui::test]
fn a_listed_operator_lifts_its_watched_conversations_status_without_opening_the_operator(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, server, runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    let control = FaultControl::open(runtime.handle(), &server);
    super::super::journeys::open_agent_parent(&mut flow);
    flow.until("the separate Operator needs attention", |workspace, _| {
        let operator = workspace
            .rail_items
            .iter()
            .find_map(|item| match &item.item {
                Item::Session(card) if card.id == "agent-operator" => Some(card),
                _ => None,
            });
        operator.filter(|card| card.needs_approval).map(|_| ())
    });
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert_eq!(open_view(workspace).read(cx).row_id(), "agent-parent");
        assert_eq!(workspace.counts.needs, 5);
    });
    use minicode_connection::minicode_protocol::sessions::{
        AgentModeSetting, SessionSetAgentModeParams, SessionsSetAgentMode,
    };
    control.call::<SessionsSetAgentMode>(SessionSetAgentModeParams {
        session_id: "agent-operator".into(),
        mode: AgentModeSetting::Off,
        app: None,
    });
    flow.until(
        "turning Operator off releases its watch and lifted status",
        |workspace, _| {
            (workspace.operator_watches.is_empty()
                && workspace.sessions.operator_extras().is_empty()
                && crate::listing::live_priorities(&workspace.sessions, Some("agent-parent"))["agent-operator"]
                    != minicode_app_client::rules::session_list::SESSION_PRIORITY.needs)
                .then_some(())
        },
    );
    control.call::<SessionsSetAgentMode>(SessionSetAgentModeParams {
        session_id: "agent-operator".into(),
        mode: AgentModeSetting::Operator,
        app: None,
    });
    flow.until(
        "turning Operator on reacquires its listed watch",
        |workspace, _| {
            (workspace.operator_watches.len() == 1
                && workspace.sessions.operator_extras().get("agent-operator")
                    .is_some_and(|rows| rows.iter().any(|row| row.fields.needs_input))
                && crate::listing::live_priorities(&workspace.sessions, Some("agent-parent"))["agent-operator"]
                    == minicode_app_client::rules::session_list::SESSION_PRIORITY.needs)
                .then_some(())
        },
    );
}

#[gpui::test]
fn a_child_edit_approval_shows_the_proposed_diff_before_its_decision_buttons(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    super::super::journeys::open_agent_parent(&mut flow);
    until_drawn(&mut flow, &format!("agent-request-{DOCS}"));
    let preview = until_drawn(&mut flow, &format!("approval-preview-{DOCS}/approval"));
    let removed = until_drawn(
        &mut flow,
        &format!("approval-preview-{DOCS}/approval-line-0"),
    );
    let added = until_drawn(
        &mut flow,
        &format!("approval-preview-{DOCS}/approval-line-1"),
    );
    let allow = until_drawn(&mut flow, &format!("{DOCS}/approval-request-allow"));
    assert!(preview.contains(&removed.center()) && preview.contains(&added.center()));
    assert!(removed.top() < added.top() && added.bottom() < allow.top());
}

fn sent_since(
    flow: &Flow,
    from: usize,
    method: &'static str,
    session: &'static str,
) -> impl FnMut(&Workspace, &App) -> Option<serde_json::Value> + use<> {
    let sent = flow.sent.clone();
    move |_, _| {
        super::super::journeys_deck::frames(&sent)
            .into_iter()
            .skip(from)
            .find(|frame| {
                frame["t"] == "req"
                    && frame["method"] == method
                    && frame["params"]["sessionId"] == session
            })
            .map(|frame| frame["params"].clone())
    }
}

#[gpui::test]
fn a_parent_answers_its_waiting_childs_approval_and_grandchilds_question_with_their_own_ids(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    super::super::journeys::open_agent_parent(&mut flow);
    until_drawn(&mut flow, &format!("agent-request-{DOCS}"));
    flow.until(
        "the waiting grandchild is listed and followed",
        |workspace, cx| {
            let view = open_view(workspace).read(cx);
            let listed = view
                .agents()
                .tree
                .iter()
                .any(|row| row.id == GRANDCHILD && row.fields.needs_input);
            (listed && view.follows_agent(GRANDCHILD)).then_some(())
        },
    );
    until_drawn(&mut flow, &format!("agent-request-{GRANDCHILD}"));
    let from = super::super::journeys_deck::frames(&flow.sent).len();
    click(&mut flow, &format!("{DOCS}/approval-request-allow"));
    let approved = flow.until(
        "the approval goes to the waiting child",
        sent_since(&flow, from, "sessions.approve", DOCS),
    );
    assert_eq!(
        (approved["runId"].as_str(), approved["decision"].as_str()),
        (Some("run-agent-docs-updater"), Some("allow"))
    );
    click(&mut flow, "question-option-json");
    if flow
        .cx
        .debug_bounds(crate::question_form::QUESTION_CONTINUE)
        .is_some()
    {
        click(&mut flow, crate::question_form::QUESTION_CONTINUE);
    }
    let answered = flow.until(
        "the answer goes to the grandchild",
        sent_since(&flow, from, "sessions.answer", GRANDCHILD),
    );
    assert_eq!(answered["runId"], "run-agent-fixture-builder");
    let parent = flow.cx.read(|cx| {
        flow.workspace
            .read(cx)
            .open
            .as_ref()
            .map(|view| view.read(cx).row_id().to_owned())
    });
    assert_eq!(parent.as_deref(), Some("agent-parent"));
    flow.until("both askers stop waiting", |workspace, cx| {
        let tree = &open_view(workspace).read(cx).agents().tree;
        tree.iter()
            .filter(|row| row.id == DOCS || row.id == GRANDCHILD)
            .all(|row| !row.fields.needs_input)
            .then_some(())
    });
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    assert!(
        flow.cx.debug_bounds("agent-requests").is_none(),
        "answered requests leave the parent's feed"
    );
}
