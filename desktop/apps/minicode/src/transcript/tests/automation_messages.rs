use super::*;

#[gpui::test]
fn a_deleted_automations_message_keeps_its_name_without_opening(cx: &mut TestAppContext) {
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([
        { "role": "user", "id": "u1", "text": "Daily triage", "agentMessages": [{ "version": 1, "kind": "message", "from": "s", "to": "s", "body": "Daily triage", "automation": { "id": "gone", "name": "Deleted routine" } }] },
        { "role": "assistant", "id": "a1", "text": "On it." }
    ])));
    let (host, cx) = mount_host(transcript, cx);
    let sender = cx
        .debug_bounds("user:u1-sender")
        .expect("sender remains visible");
    cx.simulate_click(sender.center(), Modifiers::none());
    assert!(host.read_with(cx, |host, _| host.opened.is_empty()));
}

#[gpui::test]
fn a_message_an_automation_sent_opens_that_automation(cx: &mut TestAppContext) {
    let asked = session(json!([
        { "role": "user", "id": "u1", "text": "Daily triage", "turn": { "runId": "r1", "state": "settled" },
          "agentMessages": [{ "version": 1, "kind": "message", "from": "s",
            "to": "s", "body": "Daily triage", "automation": { "id": "nightly", "name": "Nightly" } }] },
        { "role": "assistant", "id": "a1", "text": "On it." },
    ]));
    let mut transcript = Transcript::default();
    transcript.sync(&asked);
    transcript.automation_ids.insert("nightly".into());
    let (host, cx) = mount_host(transcript, cx);
    let sender = cx.debug_bounds("user:u1-sender").expect("its sender");
    cx.simulate_click(sender.center(), Modifiers::none());
    assert_eq!(
        host.read_with(cx, |host, _| host.opened.clone()),
        vec!["automation:nightly".to_owned()]
    );
}

fn run_result(transcript: &mut Transcript) {
    transcript.sync(&session(json!([
        { "role": "user", "id": "u1", "text": "Two flaky tests", "turn": { "runId": "r1", "state": "settled" },
          "agentMessages": [{ "version": 1, "kind": "outcome", "status": "settled", "from": "run-1",
            "to": "s", "body": "Two flaky tests", "automation": { "id": "nightly", "name": "Nightly" } }] },
        { "role": "assistant", "id": "a1", "text": "Noted." },
    ])));
    transcript.automation_ids.insert("nightly".into());
}

#[gpui::test]
fn f1_a_runs_result_names_its_automation_and_opens_the_run_session(cx: &mut TestAppContext) {
    let mut transcript = Transcript::default();
    run_result(&mut transcript);
    transcript.set_senders(HashMap::from([(
        "run-1".to_owned(),
        AgentSender {
            title: "Nightly".to_owned(),
            harness: "claude".parse().expect("a harness"),
            row_id: "run-1".to_owned(),
            running: false,
        },
    )]));
    let (host, cx) = mount_host(transcript, cx);
    let sender = cx.debug_bounds("user:u1-sender").expect("its sender");
    cx.simulate_click(sender.center(), Modifiers::none());
    assert_eq!(
        host.read_with(cx, |host, _| host.opened.clone()),
        vec!["run-1".to_owned()],
        "the result opens its run session, not the automation's page"
    );
}

#[gpui::test]
fn f3_a_result_whose_run_session_is_gone_keeps_its_name_as_plain_text(cx: &mut TestAppContext) {
    let mut transcript = Transcript::default();
    run_result(&mut transcript);
    let (host, cx) = mount_host(transcript, cx);
    let sender = cx.debug_bounds("user:u1-sender").expect("its sender");
    cx.simulate_click(sender.center(), Modifiers::none());
    assert!(host.read_with(cx, |host, _| host.opened.is_empty()));
}
