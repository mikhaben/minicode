use minicode_app_client::rules::automations::{
    AutomationDestination, automation_destination_label, automation_event_label,
    format_run_duration, run_fallback_line,
};
use minicode_protocol::automations::{AutomationRun, AutomationTriggerKind};
use serde_json::{Value, json};

const MINUTE: i64 = 60_000;

fn run(extra: Value) -> AutomationRun {
    let mut base = json!({
        "id": "r", "automationId": "a", "trigger": "scheduled", "scheduledFor": 0,
        "createdAt": 1_000_000, "status": "succeeded"
    });
    base.as_object_mut()
        .expect("an object")
        .extend(extra.as_object().expect("an object").clone());
    serde_json::from_value(base).expect("a synthetic run")
}

#[test]
fn a_runs_duration_counts_from_its_start_and_a_live_run_counts_to_now() {
    let start = 1_000_000;
    let done =
        |minutes: i64| run(json!({ "startedAt": start, "completedAt": start + minutes * MINUTE }));
    assert_eq!(format_run_duration(&done(0), 0), "< 1m");
    assert_eq!(format_run_duration(&done(42), 0), "42m");
    assert_eq!(format_run_duration(&done(120), 0), "2h");
    assert_eq!(format_run_duration(&done(135), 0), "2h 15m");
    let live = run(json!({ "status": "running", "startedAt": start }));
    assert_eq!(format_run_duration(&live, start + 5 * MINUTE), "5m");
    let pending = run(json!({ "status": "pending" }));
    assert_eq!(
        format_run_duration(&pending, start + 5 * MINUTE),
        "\u{2014}",
        "a pending run has not started, whatever its creation time"
    );
    let backwards = run(json!({ "startedAt": start, "completedAt": start - MINUTE }));
    assert_eq!(format_run_duration(&backwards, 0), "\u{2014}");
}

#[test]
fn a_run_on_a_fallback_names_the_model_it_ran_on_and_why_the_first_could_not() {
    assert_eq!(run_fallback_line(&run(json!({}))), None);
    let fell_back = run(json!({ "fallbacks": [{
        "reason": "usageLimit",
        "from": { "harness": "claude", "id": "opus", "name": "Opus" },
        "to": { "harness": "codex", "id": "gpt", "name": "GPT-5" },
        "continuedAs": "b1"
    }] }));
    assert_eq!(
        run_fallback_line(&fell_back).as_deref(),
        Some("Ran on GPT-5 · Opus out of usage")
    );
    let from = |harness: &str| {
        run(json!({ "fallbacks": [{
            "reason": "unreachable",
            "from": { "harness": harness, "id": "gpt", "name": "GPT-5" },
            "to": { "harness": "codex", "id": "gpt", "name": "GPT-5" },
            "continuedAs": "b1"
        }] }))
    };
    assert_eq!(
        run_fallback_line(&from("codex")).as_deref(),
        Some("Retried on GPT-5 after a connection timeout")
    );
    assert_eq!(
        run_fallback_line(&from("pi")).as_deref(),
        Some("Ran on GPT-5 · GPT-5 unreachable")
    );
}

#[test]
fn runs_in_never_calls_an_unreadable_session_deleted() {
    let label = |destination| automation_destination_label(&destination);
    assert_eq!(label(AutomationDestination::New), "New session");
    assert_eq!(label(AutomationDestination::Deleted), "Deleted session");
    assert_eq!(label(AutomationDestination::Unavailable), "A session");
    assert_eq!(label(AutomationDestination::Loading), "A session");
    assert_eq!(
        label(AutomationDestination::Session("Fix CI".into())),
        "Fix CI"
    );
    assert_eq!(
        automation_event_label(AutomationTriggerKind::Gitlab, "merge_request_opened"),
        Some("Merge request opened")
    );
    assert_eq!(
        automation_event_label(AutomationTriggerKind::Time, "daily"),
        None
    );
}
