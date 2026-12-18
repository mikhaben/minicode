use super::*;
use crate::accounts::{AccountCall, JobError};
use minicode_protocol::accounts::AccountsRevealTokenParams;
use serde_json::json;

fn progress(id: &str, provider: &str, state: &str) -> SignInProgress {
    serde_json::from_value(
        json!({"signinId": id, "provider": provider, "flow": "code", "state": state}),
    )
    .expect("a synthetic sign-in")
}

fn failure(reason: Option<&str>) -> CommandFailure {
    CommandFailure {
        message: "refused".into(),
        reason: reason.map(str::to_owned),
        uncertain: None,
    }
}

#[test]
fn a_sign_in_that_starts_after_its_dialog_closed_is_cancelled() {
    let mut flow = AccountFlow::default();
    let attempt = flow.begin_sign_in(None).expect("not busy");
    flow.close();
    assert_eq!(
        flow.sign_in_started(
            attempt,
            LoginProvider::Claude,
            SignInFlow::Code,
            Ok(progress("late", "claude", "waiting")),
            None,
            false
        ),
        StartOutcome::CancelLate("late".into())
    );
    assert!(flow.dialog.is_none());
}

#[test]
fn a_busy_flow_starts_no_second_sign_in() {
    let mut flow = AccountFlow::default();
    assert!(flow.begin_sign_in(None).is_some());
    assert!(flow.begin_sign_in(None).is_none());
}

#[test]
fn a_started_sign_in_opens_its_dialog_with_the_topics_newer_progress() {
    let mut flow = AccountFlow::default();
    let attempt = flow.begin_sign_in(Some("again".into())).expect("not busy");
    let known = progress("one", "claude", "exchanging");
    let outcome = flow.sign_in_started(
        attempt,
        LoginProvider::Claude,
        SignInFlow::Code,
        Ok(progress("one", "claude", "waiting")),
        Some(&known),
        false,
    );
    assert_eq!(outcome, StartOutcome::Shown { open: None });
    assert_eq!(flow.dialog, Some(Dialog::SignIn(known)));
    assert!(!flow.busy);
    assert_eq!(flow.signing_account.as_deref(), Some("again"));
}

#[test]
fn a_refused_loopback_falls_back_and_a_late_google_error_after_success_is_dropped() {
    let mut flow = AccountFlow::default();
    let attempt = flow.begin_sign_in(None).expect("not busy");
    assert_eq!(
        flow.sign_in_started(
            attempt,
            LoginProvider::Claude,
            SignInFlow::Loopback,
            Err(failure(Some("loopback_not_local"))),
            None,
            false
        ),
        StartOutcome::Fallback(SignInFlow::Code)
    );
    let attempt = flow.begin_sign_in(None).expect("not busy");
    assert_eq!(
        flow.sign_in_started(
            attempt,
            LoginProvider::Antigravity,
            SignInFlow::Code,
            Err(failure(None)),
            None,
            true
        ),
        StartOutcome::Superseded
    );
    assert!(flow.error.is_none());
    let attempt = flow.begin_sign_in(None).expect("not busy");
    flow.sign_in_started(
        attempt,
        LoginProvider::Claude,
        SignInFlow::Code,
        Err(failure(None)),
        None,
        false,
    );
    assert_eq!(flow.error.as_deref(), Some("refused"));
}

#[test]
fn a_landed_sign_in_closes_its_dialog_and_names_a_refused_activation_until_placed() {
    let mut flow = AccountFlow::default();
    flow.open(Dialog::SignIn(progress("one", "claude", "waiting")));
    let mut landed = progress("one", "claude", "succeeded");
    landed.account_id = Some("login".into());
    landed.error = Some("account_in_use".into());
    flow.receive_sign_in(AccountProvider::Claude, Some(&landed), None);
    assert!(flow.dialog.is_none());
    assert_eq!(flow.fresh_login.as_deref(), Some("login"));
    assert_eq!(
        flow.not_activated,
        Some((
            "login".into(),
            "Signed in, but not activated: account_in_use".into()
        ))
    );
    let snapshot = |places: &[&str]| -> AccountsSnapshot {
        serde_json::from_value(json!({"accounts": [{"id": "login", "provider": "claude", "kind": "oauth", "identityKey": "i", "placeIds": places, "createdAt": 0, "pooled": true, "status": "ok"}], "places": [], "manager": {"status": "managing"}})).expect("a snapshot")
    };
    flow.accounts_changed(&snapshot(&[]));
    assert!(
        flow.not_activated.is_some(),
        "a parked login keeps the line"
    );
    flow.accounts_changed(&snapshot(&["default"]));
    assert!(flow.not_activated.is_none());
}

#[test]
fn a_landed_sign_in_leaves_another_open_dialog_and_its_fields_alone() {
    let mut flow = AccountFlow::default();
    flow.receive_sign_in(
        AccountProvider::Claude,
        Some(&progress("one", "claude", "waiting")),
        None,
    );
    flow.open(Dialog::Secret {
        provider: AccountProvider::Claude,
        account: None,
    });
    let generation = flow.generation;
    flow.receive_sign_in(
        AccountProvider::Claude,
        Some(&progress("one", "claude", "succeeded")),
        Some(&progress("one", "claude", "waiting")),
    );
    assert!(matches!(
        flow.dialog,
        Some(Dialog::Secret { account: None, .. })
    ));
    assert_eq!(
        flow.generation, generation,
        "the app keeps the typed secret"
    );
}

#[test]
fn a_waiting_sign_in_is_stored_and_leaves_an_open_add_dialog_alone() {
    let mut flow = AccountFlow::default();
    let mut store = crate::accounts::AccountStore::default();
    flow.open(Dialog::Add(AccountProvider::Codex));
    let generation = flow.generation;
    let waiting = progress("elsewhere", "codex", "waiting");
    flow.receive_sign_in(AccountProvider::Codex, Some(&waiting), None);
    store.receive_sign_in(AccountProvider::Codex, Some(waiting.clone()));
    assert_eq!(store.sign_ins.get(&AccountProvider::Codex), Some(&waiting));
    assert!(matches!(
        flow.dialog,
        Some(Dialog::Add(AccountProvider::Codex))
    ));
    assert_eq!(flow.generation, generation);
}

#[test]
fn a_background_sign_in_the_flow_followed_also_reports_a_refused_activation() {
    let mut flow = AccountFlow::default();
    let mut landed = progress("one", "codex", "succeeded");
    landed.account_id = Some("login".into());
    landed.error = Some("busy".into());
    flow.receive_sign_in(
        AccountProvider::Codex,
        Some(&landed),
        Some(&progress("one", "codex", "waiting")),
    );
    assert!(flow.not_activated.is_some());
}

#[test]
fn an_empty_topic_closes_only_a_waiting_google_dialog() {
    let mut flow = AccountFlow::default();
    flow.open(Dialog::SignIn(progress("one", "claude", "waiting")));
    flow.receive_sign_in(AccountProvider::Claude, None, None);
    assert!(flow.dialog.is_some());
    flow.open(Dialog::SignIn(progress("two", "antigravity", "waiting")));
    flow.receive_sign_in(AccountProvider::Antigravity, None, None);
    assert!(flow.dialog.is_none());
}

#[test]
fn a_dismissed_sign_in_is_ignored() {
    let mut flow = AccountFlow::default();
    flow.dismissed.insert("one".into());
    let mut landed = progress("one", "claude", "succeeded");
    landed.account_id = Some("login".into());
    flow.receive_sign_in(AccountProvider::Claude, Some(&landed), None);
    assert!(flow.fresh_login.is_none());
    assert!(!flow.shows_sign_in(&landed));
}

#[test]
fn a_submitted_code_marks_the_flow_busy_until_the_daemon_answers() {
    let mut flow = AccountFlow::default();
    flow.open(Dialog::SignIn(progress("one", "claude", "waiting")));
    assert_eq!(flow.begin_code("  "), Some(Err(())));
    assert_eq!(
        flow.error.as_deref(),
        Some("Enter the code from the sign-in page")
    );
    let Some(Ok((id, code, generation))) = flow.begin_code(" 1234 ") else {
        panic!("a code to send");
    };
    assert_eq!((id.as_str(), code.as_str()), ("one", "1234"));
    assert!(flow.busy);
    flow.answered(generation, Err("wrong code".into()), false);
    assert!(!flow.busy);
    assert_eq!(flow.error.as_deref(), Some("wrong code"));
    flow.open(Dialog::SignIn(progress("one", "claude", "exchanging")));
    assert_eq!(flow.begin_code("1234"), None);
}

#[test]
fn no_cancel_is_offered_while_a_sign_in_finishes() {
    assert!(pending_cancel_offered(&progress(
        "one", "claude", "waiting"
    )));
    assert!(!pending_cancel_offered(&progress(
        "one",
        "claude",
        "exchanging"
    )));
    assert!(!pending_cancel_offered(&progress(
        "one", "claude", "adopting"
    )));
    assert!(!pending_cancel_offered(&progress(
        "one", "claude", "failed"
    )));
}

#[test]
fn a_revealed_token_fills_its_open_dialog_and_a_refused_place_change_asks_to_force() {
    let mut flow = AccountFlow::default();
    let reveal = AccountCall::Reveal(AccountsRevealTokenParams {
        provider: AccountProvider::Claude,
        account_id: "one".into(),
    });
    flow.open(Dialog::Reveal {
        provider: AccountProvider::Claude,
        account: "one".into(),
        value: None,
    });
    flow.job_finished(&Finished {
        provider: AccountProvider::Claude,
        op: reveal.op(None),
        call: reveal,
        result: Ok(CallOutput::Token("secret".into())),
    });
    assert!(
        matches!(&flow.dialog, Some(Dialog::Reveal { value: Some(value), .. }) if value == "secret")
    );
    flow.open(Dialog::Reveal {
        provider: AccountProvider::Claude,
        account: "two".into(),
        value: None,
    });
    let late = AccountCall::Reveal(AccountsRevealTokenParams {
        provider: AccountProvider::Claude,
        account_id: "one".into(),
    });
    flow.job_finished(&Finished {
        provider: AccountProvider::Claude,
        op: late.op(None),
        call: late,
        result: Ok(CallOutput::Token("stale".into())),
    });
    assert!(
        matches!(&flow.dialog, Some(Dialog::Reveal { value: None, .. })),
        "a reopened dialog rejects the previous dialog's late result"
    );
    let draft = PlaceDraft {
        provider: AccountProvider::Claude,
        account: "one".into(),
        action: crate::rules::accounts::PlaceAction::Activate,
        from: String::new(),
        to: "default".into(),
        keep: false,
        force: false,
    };
    flow.open(Dialog::Place(draft.clone()));
    let call = AccountCall::Reveal(AccountsRevealTokenParams {
        provider: AccountProvider::Claude,
        account_id: "one".into(),
    });
    let refusal = JobError::command(
        "Activation failed",
        &failure(Some("account_in_use")),
        call.clone(),
    );
    let reaction = flow.job_finished(&Finished {
        provider: AccountProvider::Claude,
        op: Op::Place("one".into()),
        call,
        result: Err(refusal),
    });
    assert_eq!(
        reaction,
        Reaction::PlaceRefused {
            draft,
            message: "refused".into()
        }
    );
}
