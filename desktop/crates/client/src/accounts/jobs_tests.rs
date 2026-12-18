use super::*;
use minicode_protocol::accounts::{AccountRotationSetParams, AccountsForgetParams};

fn forget(account: &str) -> AccountCall {
    AccountCall::Forget(AccountsForgetParams {
        provider: AccountProvider::Claude,
        account_id: account.into(),
    })
}

fn refused(message: &str, uncertain: Option<&str>) -> JobError {
    JobError::command(
        "Forget failed",
        &CommandFailure {
            message: message.into(),
            reason: None,
            uncertain: uncertain.map(str::to_owned),
        },
        forget("one"),
    )
}

#[test]
fn a_running_op_refuses_a_second_start_and_clears_the_logins_old_failure() {
    let mut book = JobBook::default();
    let op = Op::Forget("one".into());
    assert!(book.begin(AccountProvider::Claude, op.clone(), Pending::default()));
    book.finish(AccountProvider::Claude, &op, &Err(refused("refused", None)));
    assert!(book.failure(AccountProvider::Claude, "one").is_some());
    assert!(book.begin(
        AccountProvider::Claude,
        op.clone(),
        Pending {
            live: true,
            ..Pending::default()
        }
    ));
    assert!(!book.begin(AccountProvider::Claude, op.clone(), Pending::default()));
    assert!(book.failure(AccountProvider::Claude, "one").is_none());
}

#[test]
fn a_failure_keeps_the_uncertain_command_for_retry() {
    let mut book = JobBook::default();
    let op = Op::Forget("one".into());
    book.begin(AccountProvider::Claude, op.clone(), Pending::default());
    book.finish(
        AccountProvider::Claude,
        &op,
        &Err(refused("dropped", Some("command-7"))),
    );
    let retry = book
        .failure(AccountProvider::Claude, "one")
        .and_then(|failure| failure.retry.clone())
        .expect("a retry");
    assert_eq!(retry.command_id.as_deref(), Some("command-7"));
    assert!(retry.call == forget("one"));
}

#[test]
fn an_optimistic_value_and_label_stay_until_the_topic_settles_them() {
    let mut book = JobBook::default();
    let toggle = AccountCall::Rotation(AccountRotationSetParams::Provider {
        provider: AccountProvider::Claude,
        enabled: true,
    });
    let rename = AccountCall::Rename {
        provider: AccountProvider::Claude,
        account: "one".into(),
        label: "Work".into(),
    };
    for call in [&toggle, &rename] {
        book.begin(AccountProvider::Claude, call.op(None), call.shown(None));
        book.finish(
            AccountProvider::Claude,
            &call.op(None),
            &Ok(CallOutput::Done),
        );
    }
    assert!(book.shown_value(AccountProvider::Claude, &Op::Rotation, false));
    let labels = book.shown_labels(AccountProvider::Claude, &Default::default());
    assert_eq!(labels.values().next().map(String::as_str), Some("Work"));
    book.settle(AccountProvider::Claude, |op| matches!(op, Op::Rotation));
    assert!(!book.shown_value(AccountProvider::Claude, &Op::Rotation, false));
    assert!(
        !book
            .shown_labels(AccountProvider::Claude, &Default::default())
            .is_empty()
    );
}

#[test]
fn a_named_token_is_renamed_after_it_is_stored() {
    let mut book = JobBook::default();
    let op = Op::Token(None);
    book.begin(AccountProvider::Claude, op.clone(), Pending::default());
    book.name_when_stored(AccountProvider::Claude, &op, "Spare".into());
    assert_eq!(
        book.finish(
            AccountProvider::Claude,
            &op,
            &Ok(CallOutput::Login("new".into()))
        ),
        Some(("new".into(), "Spare".into()))
    );
}

#[test]
fn every_reset_outcome_but_success_is_a_warning_with_the_shared_wording() {
    assert!(reset_failure(ResetOutcome::Reset).is_none());
    let spent = reset_failure(ResetOutcome::AlreadyRedeemed).expect("a refusal");
    assert!(spent.warning);
    assert_eq!(spent.word, "Spent");
    let warnings = [
        ResetOutcome::NoCredit,
        ResetOutcome::AlreadyRedeemed,
        ResetOutcome::NothingToReset,
        ResetOutcome::Cooldown,
        ResetOutcome::Paused,
        ResetOutcome::Expired,
        ResetOutcome::Ineligible,
    ]
    .map(|outcome| reset_failure(outcome).expect("a warning"));
    assert!(
        warnings
            .iter()
            .all(|failure| failure.warning && failure.word != rules::FAILURE_BADGE),
        "{warnings:?}"
    );
    let messages: std::collections::HashSet<_> =
        warnings.iter().map(|failure| &failure.message).collect();
    assert_eq!(messages.len(), warnings.len(), "each outcome is named");
    let unknown = reset_failure(ResetOutcome::Unknown).expect("unknown");
    assert!(!unknown.warning);
    assert_eq!(unknown.word, rules::FAILURE_BADGE);
}

#[test]
fn the_same_login_id_in_two_providers_keeps_separate_failures() {
    let mut book = JobBook::default();
    let op = Op::Forget("same-id".into());
    book.begin(AccountProvider::Claude, op.clone(), Pending::default());
    book.finish(AccountProvider::Claude, &op, &Err(refused("refused", None)));
    assert!(book.failure(AccountProvider::Claude, "same-id").is_some());
    assert!(book.failure(AccountProvider::Codex, "same-id").is_none());
}
