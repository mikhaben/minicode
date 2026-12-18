use gpui::Focusable;
use serde_json::Value;

use super::journeys::demo_flow;
use super::journeys_deck::frames;
use super::*;
use crate::composer::Composer;
use crate::support::mock_fault::{FaultControl, wire_error};

const TARGET: &str = "auto-release";
const TWO: &str = "Ask [@@Nightly triage](automation:nightly-triage) and [@@Build watch](automation:build-watch) to check";

fn grants(flow: &Flow) -> Vec<Value> {
    frames(&flow.sent)
        .into_iter()
        .filter(|frame| frame["t"] == "req" && frame["method"] == "automations.grant")
        .map(|frame| frame["params"].clone())
        .collect()
}

fn granted(flow: &Flow) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = grants(flow)
        .iter()
        .map(|grant| {
            (
                grant["id"].as_str().unwrap_or_default().to_owned(),
                grant["sessionId"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    pairs.sort();
    pairs
}

fn send_picked(flow: &mut Flow, composer: &Entity<Composer>, text: &str) {
    composer.update_in(flow.cx, |composer, window, cx| {
        composer.set_text(text, cx);
        window.focus(&composer.focus_handle(cx), cx);
    });
    flow.cx.run_until_parked();
    flow.cx.simulate_keystrokes("enter");
}

fn session_composer(flow: &mut Flow, session: &str) -> Entity<Composer> {
    flow.open(session);
    flow.view()
        .read_with(flow.cx, |view, _| view.composer().clone())
}

fn both_for(session: &str) -> Vec<(String, String)> {
    vec![
        ("build-watch".to_owned(), session.to_owned()),
        ("nightly-triage".to_owned(), session.to_owned()),
    ]
}

#[gpui::test]
fn a_message_naming_two_automations_grants_each_once_to_its_session(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    let composer = session_composer(&mut flow, TARGET);
    send_picked(&mut flow, &composer, TWO);
    flow.until_sent_with("\"method\":\"sessions.send\"", &["automation:build-watch"]);
    let sent = flow.sent.clone();
    flow.until("both automations are granted", |_, _| {
        (frames(&sent)
            .iter()
            .filter(|frame| frame["method"] == "automations.grant")
            .count()
            >= 2)
            .then_some(())
    });
    flow.cx.run_until_parked();
    assert_eq!(granted(&flow), both_for(TARGET));
}

#[gpui::test]
fn a_new_chat_grants_what_its_first_message_names_to_the_session_it_creates(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    flow.open(TARGET);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let draft = flow.until("the new chat is ready", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        draft.read(cx).start().map(|_| draft.clone())
    });
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    send_picked(&mut flow, &composer, TWO);
    flow.until_sent_with(
        "\"method\":\"sessions.create\"",
        &["automation:build-watch"],
    );
    let sent = flow.sent.clone();
    flow.until("both automations are granted", |_, _| {
        (frames(&sent)
            .iter()
            .filter(|frame| frame["method"] == "automations.grant")
            .count()
            >= 2)
            .then_some(())
    });
    flow.cx.run_until_parked();
    let created = grants(&flow)[0]["sessionId"]
        .as_str()
        .expect("the grant names a session")
        .to_owned();
    assert_ne!(created, TARGET, "the grant goes to the new chat");
    assert_eq!(granted(&flow), both_for(&created));
    let listed = created.clone();
    flow.until("the new chat is listed", |workspace, _| {
        workspace
            .sessions
            .rows()
            .any(|row| row.id == listed)
            .then_some(())
    });
}

#[gpui::test]
fn text_that_only_looks_like_a_mention_grants_nothing(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    let composer = session_composer(&mut flow, TARGET);
    send_picked(&mut flow, &composer, "Ask @@Nightly triage about it");
    flow.until_sent_with(
        "\"method\":\"sessions.send\"",
        &["Ask @@Nightly triage about it"],
    );
    flow.cx.run_until_parked();
    assert!(
        grants(&flow).is_empty(),
        "nothing was picked, so nothing is granted"
    );
}

#[gpui::test]
fn a_failed_grant_says_so_and_the_message_is_still_sent(cx: &mut TestAppContext) {
    let Some((mut flow, server, runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    let composer = session_composer(&mut flow, TARGET);
    FaultControl::open(runtime.handle(), &server).send(serde_json::json!({
        "action": "fail",
        "method": "automations.grant",
        "error": wire_error("conflict", "synthetic grant refusal"),
        "times": 2,
    }));
    send_picked(&mut flow, &composer, TWO);
    flow.until_sent_with("\"method\":\"sessions.send\"", &["automation:build-watch"]);
    flow.until("the failure is shown", |workspace, cx| {
        let view = workspace.open.as_ref()?.read(cx);
        view.error()
            .filter(|error| error.starts_with("Giving this chat its named automation failed"))
            .map(|_| ())
    });
}

#[gpui::test]
fn an_attached_session_sends_its_mentions_without_asking_for_a_grant(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    let composer = session_composer(&mut flow, "auto-release-notes");
    send_picked(&mut flow, &composer, TWO);
    flow.until_sent_with("\"method\":\"sessions.send\"", &["automation:build-watch"]);
    flow.cx.run_until_parked();
    assert!(
        grants(&flow).is_empty(),
        "a session another session started cannot be granted"
    );
    let error = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .open
            .as_ref()
            .and_then(|view| view.read(cx).error().map(str::to_owned))
    });
    assert_eq!(error, None);
}
