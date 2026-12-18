use super::*;
use minicode_protocol::accounts::{
    AccountIdentity, AccountProvider, LimitWindow, UsageFailure, UsageFailureReason,
};

fn account(id: &str) -> AccountView {
    AccountView {
        id: id.into(),
        provider: AccountProvider::Codex,
        kind: AccountKind::Oauth,
        identity_key: id.into(),
        identity: Some(AccountIdentity {
            plan: Some("Pro".into()),
            ..Default::default()
        }),
        place_ids: Vec::new(),
        parked_at: Some(0),
        expires_at: None,
        created_at: 0,
        pooled: true,
        status: AccountStatus::Ok,
        refreshed_at: None,
        key_hint: None,
    }
}
fn usage(id: &str, used: f64, hours: i64) -> UsageReport {
    UsageReport {
        windows: vec![LimitWindow {
            observed_at: None,
            kind: LimitWindowKind::Weekly,
            model: None,
            label: "Weekly".into(),
            used_percent: used,
            window_minutes: 10080,
            resets_at: Some(hours * 3_600_000),
        }],
        resets: Vec::new(),
        failure: None,
        fetched_at: Some(0),
        retry_at: None,
        identity_key: Some(id.into()),
    }
}

#[test]
fn unrelated_provider_controls_do_not_realign_claude_after_startup() {
    let mut config = Settings::default();
    config.accounts_auto_rotate.claude = true;
    let mut memory = RotationMemory::default();
    memory.observe_config(&config);
    assert!(
        memory.realign.remove(&Provider::Claude),
        "startup alignment is separate"
    );
    memory.last_change.insert(Provider::Claude, 0);
    let mut a = account("A");
    a.provider = AccountProvider::Claude;
    let mut b = account("B");
    b.provider = AccountProvider::Claude;
    for excluded in [false, true] {
        config.accounts_auto_rotate.opencode = true;
        if excluded {
            config
                .accounts_rotation_excluded
                .push("opencode-account".into());
        }
        memory.realign.insert(Provider::Opencode);
        memory.observe_config(&config);
        assert!(!memory.realign.contains(&Provider::Claude));
        assert!(memory.realign.contains(&Provider::Opencode));
        for hours in [5, 20] {
            assert!(
                choose(
                    &a,
                    &usage("A", 80.0, 10),
                    false,
                    [(&b, &usage("B", 0.0, hours))].into_iter(),
                    &config.accounts_rotation_excluded,
                    0,
                    memory.last_change.get(&Provider::Claude).copied(),
                    memory.realign.contains(&Provider::Claude)
                )
                .is_none(),
                "unrelated control bypassed manual cooldown or earlier-reset requirement"
            );
        }
        assert!(
            choose(
                &a,
                &usage("A", 80.0, 10),
                false,
                [(&b, &usage("B", 0.0, 20))].into_iter(),
                &config.accounts_rotation_excluded,
                0,
                None,
                memory.realign.contains(&Provider::Claude)
            )
            .is_none(),
            "later reset is not proactive merely because another provider was edited"
        );
    }
    memory.realign.insert(Provider::Claude);
    assert!(
        choose(
            &a,
            &usage("A", 80.0, 10),
            false,
            [(&b, &usage("B", 0.0, 20))].into_iter(),
            &[],
            0,
            Some(0),
            memory.realign.contains(&Provider::Claude)
        )
        .is_some(),
        "an edit to Claude itself may deliberately realign it"
    );
}

#[test]
fn headroom_per_longest_reset_hour_ignores_model_caps() {
    let current = account("A");
    let b = account("B");
    let c = account("C");
    let a_usage = usage("A", 75.0, 10);
    let b_usage = usage("B", 99.0, 1);
    let mut c_usage = usage("C", 50.0, 5);
    c_usage.windows.push(LimitWindow {
        observed_at: None,
        kind: LimitWindowKind::ModelWeekly,
        model: Some("limited-model".into()),
        label: "model".into(),
        used_percent: 100.0,
        window_minutes: 10080,
        resets_at: Some(1000),
    });
    assert_eq!(
        choose(
            &current,
            &a_usage,
            false,
            [(&b, &b_usage), (&c, &c_usage)].into_iter(),
            &[],
            0,
            None,
            false
        )
        .map(|a| a.id.as_str()),
        Some("C")
    );
}

#[test]
fn each_login_that_cannot_take_over_says_why() {
    let report = usage("B", 39.0, 5);
    let reason = |change: &dyn Fn(&mut AccountView), report: Option<&UsageReport>| {
        let mut b = account("B");
        change(&mut b);
        not_a_target(&b, report, &["X".to_owned()], 0).map(Unfit::as_str)
    };
    assert_eq!(reason(&|_| {}, Some(&report)), None);
    assert_eq!(
        reason(&|b| b.place_ids = vec!["@pi".into()], Some(&report)),
        Some("active_elsewhere")
    );
    assert_eq!(
        reason(&|b| b.id = "X".into(), Some(&report)),
        Some("excluded")
    );
    assert_eq!(
        reason(
            &|b| {
                b.id = "X".into();
                b.place_ids = vec!["@pi".into()];
            },
            Some(&report)
        ),
        Some("excluded"),
        "a login the user didn't select reads as not selected, wherever it is"
    );
    assert_eq!(
        reason(
            &|b| {
                b.pooled = false;
                b.place_ids = vec!["@pi".into()];
            },
            Some(&report)
        ),
        Some("active_elsewhere"),
        "a login another place holds isn't pooled, and is in use there"
    );
    assert_eq!(
        reason(&|b| b.status = AccountStatus::Uncertain, Some(&report)),
        Some("refresh_uncertain")
    );
    assert_eq!(
        reason(&|b| b.status = AccountStatus::Reconnect, Some(&report)),
        Some("reconnect")
    );
    assert_eq!(
        reason(&|b| b.pooled = false, Some(&report)),
        Some("not_pooled")
    );
    assert_eq!(
        reason(&|b| b.expires_at = Some(0), Some(&report)),
        Some("expired")
    );
    assert_eq!(reason(&|_| {}, None), Some("no_usage"));
    assert_eq!(
        reason(&|_| {}, Some(&usage("other", 39.0, 5))),
        Some("usage_not_fresh")
    );
    assert_eq!(
        reason(&|_| {}, Some(&usage("B", 100.0, 5))),
        Some("no_headroom")
    );
}

#[test]
fn a_stall_reason_names_the_one_selected_login_and_why() {
    let stall = |logins: &[(&str, Unfit, &[&str])]| Stall {
        from_account_id: "A".into(),
        refused: true,
        logins: logins
            .iter()
            .map(|(id, unfit, held)| {
                (
                    (*id).to_owned(),
                    *unfit,
                    held.iter().map(|place| (*place).to_owned()).collect(),
                )
            })
            .collect(),
    };
    let name = |id: &str| {
        if id == "B" {
            "Developer".to_owned()
        } else {
            format!("login {id}")
        }
    };
    let holder = |place: &str| (place == "@pi").then(|| "Pi".to_owned());
    let reason = |logins: &[(&str, Unfit, &[&str])]| stall_reason(&stall(logins), name, holder);
    assert_eq!(
        reason(&[("B", Unfit::ActiveElsewhere, &["@pi"])]),
        "Couldn't switch account: Developer is in use by Pi"
    );
    assert_eq!(
        reason(&[
            ("B", Unfit::UsageNotFresh, &[]),
            ("C", Unfit::Excluded, &[])
        ]),
        "Couldn't switch account: Developer has no recent usage reading"
    );
    assert_eq!(
        reason(&[]),
        "Couldn't switch account: no other login is selected"
    );
    assert_eq!(
        reason(&[("B", Unfit::Excluded, &[])]),
        "Couldn't switch account: no other login is selected"
    );
    assert_eq!(
        reason(&[("B", Unfit::NoHeadroom, &[]), ("C", Unfit::Reconnect, &[])]),
        "Couldn't switch account: no other login can take over"
    );
    for (unfit, says) in [
        (
            Unfit::RefreshUncertain,
            "Developer's sign-in couldn't be confirmed yet",
        ),
        (Unfit::Reconnect, "Developer needs to sign in again"),
        (Unfit::Expired, "Developer's login expired"),
        (Unfit::NoUsage, "Developer has no recent usage reading"),
        (Unfit::NoHeadroom, "Developer is out of usage too"),
        (
            Unfit::SubscriptionPaused,
            "Developer's subscription is paused",
        ),
        (Unfit::CreditsExhausted, "Developer is out of credits"),
        (Unfit::PlanExcluded, "Developer's plan doesn't include it"),
        (Unfit::AccessDenied, "Developer was refused by its provider"),
    ] {
        assert_eq!(
            reason(&[("B", unfit, &[])]),
            format!("Couldn't switch account: {says}")
        );
    }
}

#[test]
fn a_refused_login_is_exhausted_whatever_its_reading_says() {
    let a = account("A");
    let b = account("B");
    let later = usage("B", 50.0, 20);
    let refused = |target: &UsageReport| {
        choose(
            &a,
            &usage("A", 10.0, 10),
            true,
            [(&b, target)].into_iter(),
            &[],
            0,
            Some(0),
            false,
        )
        .map(|chosen| chosen.id.clone())
    };
    assert_eq!(refused(&later), Some("B".to_owned()));
    assert_eq!(refused(&usage("B", 100.0, 20)), None);
    assert!(
        choose(
            &a,
            &usage("A", 10.0, 10),
            false,
            [(&b, &later)].into_iter(),
            &[],
            0,
            Some(0),
            false
        )
        .is_none()
    );
}

#[test]
fn proactive_cooldown_and_deadline_do_not_hold_an_exhausted_account() {
    let a = account("A");
    let b = account("B");
    let b_usage = usage("B", 0.0, 20);
    assert!(
        choose(
            &a,
            &usage("A", 80.0, 10),
            false,
            [(&b, &b_usage)].into_iter(),
            &[],
            0,
            None,
            false
        )
        .is_none()
    );
    let earlier = usage("B", 0.0, 5);
    assert!(
        choose(
            &a,
            &usage("A", 80.0, 10),
            false,
            [(&b, &earlier)].into_iter(),
            &[],
            0,
            Some(0),
            false
        )
        .is_none()
    );
    assert!(
        choose(
            &a,
            &usage("A", 80.0, 10),
            false,
            [(&b, &earlier)].into_iter(),
            &[],
            0,
            Some(0),
            true
        )
        .is_some()
    );
    assert!(
        choose(
            &a,
            &usage("A", 100.0, 10),
            false,
            [(&b, &b_usage)].into_iter(),
            &[],
            0,
            Some(0),
            false
        )
        .is_some()
    );
}

#[test]
fn stale_failed_wrong_identity_and_elapsed_windows_are_ineligible() {
    let good = usage("B", 10.0, 5);
    assert!(fresh(&good, "B", FRESH_MS));
    assert!(!fresh(&good, "B", FRESH_MS + 1));
    assert!(!fresh(&good, "A", 0));
    let mut failed = good.clone();
    failed.failure = Some(UsageFailure {
        reason: UsageFailureReason::Unreachable,
        message: "offline".into(),
    });
    assert!(!fresh(&failed, "B", 0));
    let mut elapsed = good.clone();
    elapsed.windows[0].resets_at = Some(0);
    assert!(!fresh(&elapsed, "B", 0));
    let mut invalid = good;
    invalid.windows[0].used_percent = f64::NAN;
    assert!(!fresh(&invalid, "B", 0));
}

#[test]
fn excluded_and_other_place_accounts_are_not_targets() {
    let a = account("A");
    let b = account("B");
    let mut c = account("C");
    c.place_ids.push("@pi".into());
    assert!(
        choose(
            &a,
            &usage("A", 100.0, 10),
            false,
            [(&b, &usage("B", 0.0, 5)), (&c, &usage("C", 0.0, 1))].into_iter(),
            &["B".into()],
            0,
            None,
            true
        )
        .is_none()
    );
}

#[test]
fn equal_rank_uses_stable_account_id() {
    let a = account("A");
    let b = account("B");
    let c = account("C");
    assert_eq!(
        choose(
            &a,
            &usage("A", 100.0, 10),
            false,
            [(&c, &usage("C", 0.0, 5)), (&b, &usage("B", 0.0, 5))].into_iter(),
            &[],
            0,
            None,
            false
        )
        .map(|a| a.id.as_str()),
        Some("B")
    );
}

mod service;

#[test]
fn a_paused_subscription_is_never_chosen_even_when_its_last_reading_looked_empty() {
    let current = account("A");
    let spent = usage("A", 100.0, 5);
    let b = account("B");
    let mut paused = usage("B", 0.0, 5);
    paused.failure = Some(UsageFailure {
        reason: UsageFailureReason::SubscriptionPaused,
        message: "Subscription paused until its unpaid invoice is paid".into(),
    });
    assert_eq!(
        not_a_target(&b, Some(&paused), &[], 0).map(Unfit::as_str),
        Some("subscription_paused")
    );
    assert_eq!(
        choose(
            &current,
            &spent,
            true,
            [(&b, &paused)].into_iter(),
            &[],
            0,
            None,
            false
        )
        .map(|a| a.id.as_str()),
        None
    );
}

#[test]
fn an_idle_login_whose_session_has_not_started_is_still_a_target() {
    let current = account("A");
    let spent = usage("A", 100.0, 5);
    let b = account("B");
    let mut idle = usage("B", 10.0, 100);
    idle.windows.insert(
        0,
        LimitWindow {
            observed_at: None,
            kind: LimitWindowKind::Session,
            model: None,
            label: "5-hour".into(),
            used_percent: 0.0,
            window_minutes: 300,
            resets_at: None,
        },
    );
    assert_eq!(
        not_a_target(&b, Some(&idle), &[], 0).map(Unfit::as_str),
        None
    );
    assert_eq!(
        choose(
            &current,
            &spent,
            true,
            [(&b, &idle)].into_iter(),
            &[],
            0,
            None,
            false
        )
        .map(|a| a.id.as_str()),
        Some("B")
    );
    let mut elapsed = idle.clone();
    elapsed.windows[0].resets_at = Some(0);
    assert_eq!(
        not_a_target(&b, Some(&elapsed), &[], 0).map(Unfit::as_str),
        Some("usage_not_fresh")
    );
}

fn failed_with(id: &str, used: f64, reason: UsageFailureReason) -> UsageReport {
    let mut report = usage(id, used, 5);
    report.failure = Some(UsageFailure {
        reason,
        message: "synthetic provider answer".into(),
    });
    report
}

#[test]
fn a_login_whose_account_is_blocked_or_capped_is_never_a_target() {
    let b = account("B");
    for (reason, unfit) in [
        (UsageFailureReason::CreditsExhausted, "credits_exhausted"),
        (UsageFailureReason::NoSubscription, "plan_excluded"),
        (UsageFailureReason::AccountRestricted, "access_denied"),
        (UsageFailureReason::UsageLimited, "no_headroom"),
    ] {
        assert_eq!(
            not_a_target(&b, Some(&failed_with("B", 10.0, reason)), &[], 0).map(Unfit::as_str),
            Some(unfit),
            "{reason:?}"
        );
    }
}

#[test]
fn rotation_moves_away_from_a_refused_login_whose_credits_ran_out_and_only_then() {
    let current = account("A");
    let exhausted = failed_with("A", 20.0, UsageFailureReason::CreditsExhausted);
    let b = account("B");
    let fresh = usage("B", 10.0, 5);
    let pick = |report: &UsageReport, refused: bool| {
        choose(
            &current,
            report,
            refused,
            [(&b, &fresh)].into_iter(),
            &[],
            0,
            None,
            false,
        )
        .map(|a| a.id.clone())
    };
    assert_eq!(pick(&exhausted, true).as_deref(), Some("B"));
    assert_eq!(
        pick(&exhausted, false),
        None,
        "without a refused session rotation does not act on a blocked login"
    );
    let unread = failed_with("A", 20.0, UsageFailureReason::Unreachable);
    assert_eq!(
        choose(
            &current,
            &unread,
            true,
            [(&b, &fresh)].into_iter(),
            &[],
            0,
            None,
            false
        )
        .map(|a| a.id.as_str()),
        None
    );
}

#[test]
fn each_provider_reads_only_its_own_rotation_flag() {
    let google_only = minicode_protocol::settings::AutoRotate {
        antigravity: true,
        ..Default::default()
    };
    assert!(google_only.enabled(AccountProvider::Antigravity));
    assert!(!google_only.enabled(AccountProvider::Claude));
    assert!(!google_only.enabled(AccountProvider::Unknown));
}

fn google_usage(id: &str, groups: &[(&str, f64)]) -> UsageReport {
    UsageReport {
        windows: groups
            .iter()
            .map(|(group, used)| LimitWindow {
                observed_at: None,
                kind: LimitWindowKind::Weekly,
                model: Some((*group).into()),
                label: (*group).into(),
                used_percent: *used,
                window_minutes: 10080,
                resets_at: Some(10 * 3_600_000),
            })
            .collect(),
        ..usage(id, 0.0, 10)
    }
}

#[test]
fn a_session_model_maps_to_its_most_specific_google_group_or_to_none() {
    let report = google_usage(
        "A",
        &[("Gemini", 0.0), ("Gemini 3.5 Flash", 0.0), ("Claude", 0.0)],
    );
    let models = |ids: &[&str]| ids.iter().map(|id| (*id).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        model_groups(&models(&["antigravity:gemini-3.5-flash"]), &report),
        Some(vec!["Gemini 3.5 Flash".to_owned()])
    );
    assert_eq!(
        model_groups(
            &models(&["antigravity:gemini-3-pro", "antigravity:claude-sonnet-4-5"]),
            &report
        ),
        Some(vec!["Claude".to_owned(), "Gemini".to_owned()])
    );
    assert_eq!(
        model_groups(&models(&["antigravity:gpt-oss-120b"]), &report),
        None
    );
    assert_eq!(model_groups(&[], &report), None, "no session, no scope");
    let tied = google_usage("A", &[("Gemini Pro", 0.0), ("Gemini 3", 0.0)]);
    assert_eq!(
        model_groups(&models(&["antigravity:gemini-3-pro"]), &tied),
        None,
        "two equally specific groups are not guessed between"
    );
}

#[test]
fn a_google_login_without_the_sessions_group_has_no_rank() {
    let groups = vec!["Gemini".to_owned()];
    let covered = scoped(
        google_usage("B", &[("Gemini", 10.0), ("Claude", 100.0)]),
        Some(&groups),
    );
    assert_eq!(covered.windows.len(), 1);
    assert!(covered.windows[0].model.is_none());
    assert!(rank(&covered, "B", 0).is_some_and(|rank| (rank.headroom - 90.0).abs() < 1e-9));
    let missing = scoped(google_usage("C", &[("Claude", 0.0)]), Some(&groups));
    assert!(rank(&missing, "C", 0).is_none());
    let unscoped = google_usage("B", &[("Gemini", 10.0)]);
    assert!(
        rank(&unscoped, "B", 0).is_none(),
        "group windows never count as a whole-account limit"
    );
    assert_eq!(scoped(usage("D", 50.0, 10), None), usage("D", 50.0, 10));
}

#[test]
fn google_rotation_requires_rankable_reset_evidence_from_every_model_group() {
    let groups = ["Gemini".to_owned(), "Claude".to_owned()];
    let complete = google_usage("B", &[("Gemini", 5.0), ("Claude", 40.0)]);
    let ready = |report| fresh(&scoped(report, Some(&groups)), "B", 0);
    assert!(ready(complete.clone()));

    let mut unknown = complete.clone();
    unknown.windows[1].kind = LimitWindowKind::Unknown;
    unknown.windows[1].used_percent = 100.0;
    assert!(
        !ready(unknown),
        "an unrecognized Claude window cannot cover Claude"
    );

    let mut missing = complete.clone();
    missing.windows[1].resets_at = None;
    assert!(
        !ready(missing),
        "a Claude reset cannot be estimated from its duration"
    );

    let mut expired = complete;
    expired.windows[1].resets_at = Some(0);
    assert!(!ready(expired), "a Claude window that has elapsed is stale");
}

#[test]
fn google_rotation_moves_to_a_login_with_headroom_in_the_sessions_group_only() {
    let groups = vec!["Gemini".to_owned()];
    let mut current = account("A");
    current.provider = AccountProvider::Antigravity;
    let current_usage = scoped(
        google_usage("A", &[("Gemini", 100.0), ("Claude", 0.0)]),
        Some(&groups),
    );
    let mut other_group = account("B");
    other_group.provider = AccountProvider::Antigravity;
    let other_group_usage = scoped(google_usage("B", &[("Claude", 0.0)]), Some(&groups));
    let mut key_only = account("K");
    key_only.provider = AccountProvider::Antigravity;
    key_only.kind = AccountKind::Key;
    let key_usage = scoped(
        failed_with("K", 0.0, UsageFailureReason::NotReported),
        Some(&groups),
    );
    let mut same_group = account("C");
    same_group.provider = AccountProvider::Antigravity;
    let same_group_usage = scoped(
        google_usage("C", &[("Gemini", 20.0), ("Claude", 100.0)]),
        Some(&groups),
    );
    let candidates = [
        (&other_group, &other_group_usage),
        (&key_only, &key_usage),
        (&same_group, &same_group_usage),
    ];
    let chosen = choose(
        &current,
        &current_usage,
        true,
        candidates.into_iter(),
        &[],
        0,
        None,
        false,
    );
    assert_eq!(chosen.map(|account| account.id.as_str()), Some("C"));
    let without_target = choose(
        &current,
        &current_usage,
        true,
        candidates[..2].iter().copied(),
        &[],
        0,
        None,
        false,
    );
    assert!(
        without_target.is_none(),
        "no login is chosen for unknown or key-only quota"
    );
}
