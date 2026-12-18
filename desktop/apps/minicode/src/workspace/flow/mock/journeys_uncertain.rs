use minicode_connection::loopback_port;
use minicode_connection::minicode_protocol::sessions::{
    SessionAddObjectiveParams, SessionsAddObjective,
};

use super::journeys::{SAVED, click, restored, until_drawn};
use super::*;
use crate::support::proxy::Proxy;

fn objective_commands(flow: &Flow, method: &str) -> Vec<String> {
    flow.sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
        .filter(|frame| frame["method"] == method)
        .filter_map(|frame| frame["commandId"].as_str().map(str::to_owned))
        .collect()
}

fn objective_texts(workspace: &Workspace, cx: &App) -> Option<Vec<String>> {
    let value = workspace.open.as_ref()?.read(cx).live().value()?;
    Some(
        value
            .objectives
            .iter()
            .map(|objective| objective.text.clone())
            .collect(),
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Opening {
    OverviewAdd,
    OverviewEdit,
    ComposerAdd,
}

fn retries_with_the_original_command_id(cx: &mut TestAppContext, opening: Opening) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let proxy = runtime.block_on(Proxy::start(loopback_port(&server.url).expect("mock port")));
    let source = Arc::new(ConnectInfo {
        url: proxy.url(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    restored(&mut flow);
    let edit = opening == Opening::OverviewEdit;
    let before = if edit {
        flow.call::<SessionsAddObjective>(SessionAddObjectiveParams {
            session_id: SAVED.into(),
            text: "Original goal".into(),
            app: None,
        });
        flow.until("the original goal shows", |workspace, cx| {
            objective_texts(workspace, cx).filter(|texts| texts == &["Original goal"])
        })
    } else {
        flow.until("the objectives read", |workspace, cx| {
            objective_texts(workspace, cx)
        })
    };
    let (method, text) = match opening {
        Opening::OverviewEdit => ("sessions.updateObjective", "Keep this goal".to_owned()),
        Opening::OverviewAdd => ("sessions.addObjective", "x".repeat(8000)),
        Opening::ComposerAdd => ("sessions.addObjective", "Composer goal".to_owned()),
    };
    if opening == Opening::ComposerAdd {
        let composer = flow
            .view()
            .read_with(flow.cx, |view, _| view.composer().clone());
        composer.update(flow.cx, |composer, cx| {
            composer.type_and_send("/objective", false, cx)
        });
        until_drawn(&mut flow, "objective-editor-modal");
        flow.cx.simulate_input(&text);
        flow.cx.run_until_parked();
    } else {
        click(&mut flow, "overview-toggle");
        click(&mut flow, "overview-tab-objectives");
        if edit {
            let row = until_drawn(&mut flow, "overview-objective-0");
            flow.cx
                .simulate_mouse_move(row.center(), None, gpui::Modifiers::none());
            click(&mut flow, "overview-objective-0-edit");
        } else {
            click(&mut flow, "overview-new-objective");
        }
        until_drawn(&mut flow, "objective-editor-modal");
        let field = flow.workspace.read_with(flow.cx, |workspace, cx| {
            workspace
                .overview
                .read(cx)
                .editor_field(cx)
                .expect("the editor's field")
        });
        field.update(flow.cx, |field, cx| field.set_text("  \n\t ", cx));
        flow.cx.run_until_parked();
        assert!(
            flow.cx.debug_bounds("objective-editor-error").is_none(),
            "a blank objective shows no alert"
        );
        field.update(flow.cx, |field, cx| field.set_text(text.clone(), cx));
        flow.cx.run_until_parked();
    }
    proxy.hold_answers(true);
    flow.cx.simulate_keystrokes("cmd-enter");
    flow.until_sent_with(&format!("\"method\":\"{method}\""), &[]);
    runtime.block_on(proxy.sever());
    proxy.hold_answers(false);
    until_drawn(&mut flow, "objective-editor-error");
    flow.until("the connection reopens", |workspace, _| {
        workspace.link_open().then_some(())
    });
    flow.cx.simulate_keystrokes("cmd-enter");
    let started = Instant::now();
    while flow.cx.debug_bounds("objective-editor-modal").is_some() {
        assert!(started.elapsed() < WAIT, "the dialog stays open");
        std::thread::sleep(POLL);
        flow.cx.update(|window, _| window.refresh());
        flow.cx.run_until_parked();
    }
    let ids = objective_commands(&flow, method);
    assert_eq!(ids.len(), 2, "{ids:?}");
    assert_eq!(ids[0], ids[1], "the retry reuses the original command id");
    let mut expected = if edit { Vec::new() } else { before };
    expected.push(text);
    flow.until("the objective lands once", |workspace, cx| {
        objective_texts(workspace, cx).filter(|texts| texts == &expected)
    });
}

#[gpui::test]
fn objective_dialog_retries_an_uncertain_add_with_its_original_command_id(cx: &mut TestAppContext) {
    retries_with_the_original_command_id(cx, Opening::OverviewAdd);
}

#[gpui::test]
fn objective_dialog_retries_an_uncertain_edit_with_its_original_command_id(
    cx: &mut TestAppContext,
) {
    retries_with_the_original_command_id(cx, Opening::OverviewEdit);
}

#[gpui::test]
fn composer_objective_dialog_retries_an_uncertain_add_with_its_original_command_id(
    cx: &mut TestAppContext,
) {
    retries_with_the_original_command_id(cx, Opening::ComposerAdd);
}
