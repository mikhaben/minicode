use std::collections::HashMap;

use minicode_protocol::accounts::{
    AccountProvider, LimitWindow, SignInProgress, UsageFailureReason, UsageReport, UsageResult,
};

fn observed(window: &LimitWindow, report: &UsageReport) -> Option<i64> {
    window.observed_at.or(report.fetched_at)
}

pub fn merge_usage(previous: Option<&UsageReport>, incoming: UsageReport) -> UsageReport {
    let Some(previous) = previous.filter(|previous| previous.identity_key == incoming.identity_key)
    else {
        return incoming;
    };
    if incoming.windows.is_empty()
        && incoming.fetched_at.is_none()
        && incoming.failure.as_ref().is_some_and(|failure| {
            matches!(
                failure.reason,
                UsageFailureReason::NotSignedIn
                    | UsageFailureReason::SignInExpired
                    | UsageFailureReason::NoSubscription
                    | UsageFailureReason::CreditsExhausted
                    | UsageFailureReason::NotReported
                    | UsageFailureReason::CliNotInstalled
            )
        })
    {
        return incoming;
    }
    let same = |a: &LimitWindow, b: &LimitWindow| a.kind == b.kind && a.model == b.model;
    let mut windows: Vec<LimitWindow> = incoming
        .windows
        .iter()
        .map(|window| {
            previous
                .windows
                .iter()
                .find(|old| same(old, window))
                .filter(|old| observed(old, previous) > observed(window, &incoming))
                .unwrap_or(window)
                .clone()
        })
        .collect();
    for old in &previous.windows {
        if !windows.iter().any(|window| same(window, old))
            && observed(old, previous) > incoming.fetched_at
        {
            windows.push(old.clone());
        }
    }
    let mut report = if previous.fetched_at > incoming.fetched_at {
        previous.clone()
    } else {
        incoming
    };
    report.windows = windows;
    report
}

pub fn receive_usage(
    reports: &mut HashMap<String, UsageReport>,
    key: String,
    result: Option<UsageResult>,
) {
    match result {
        Some(UsageResult::Fetch(fetch)) => {
            let report = merge_usage(reports.get(&key), fetch.usage);
            reports.insert(key, report);
        }
        Some(UsageResult::Unknown) | None => {
            reports.remove(&key);
        }
    }
}

pub fn receive_sign_in(
    progress: &mut HashMap<AccountProvider, SignInProgress>,
    provider: AccountProvider,
    next: Option<SignInProgress>,
) {
    match next {
        Some(next) => {
            progress.insert(provider, next);
        }
        None => {
            progress.remove(&provider);
        }
    }
}
