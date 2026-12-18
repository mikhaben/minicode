use gpui::TestAppContext;
use minicode_connection::minicode_protocol::sessions::{
    HostSession, LatestTurn, SessionsListEvent, TurnQuota, TurnQuotaReason, TurnState,
};
use minicode_ui::a11y::Tree;
use minicode_ui::locator::{Find, start_locating};

use super::narrow::tests::open;

fn host_session(usage_limit: serde_json::Value) -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "p",
        "app": "minicode",
        "revision": 2,
        "status": "idle",
        "createdAt": 1,
        "updatedAt": 100,
        "session": {
            "id": "Plan the trip",
            "harness": "claude",
            "model": "",
            "modelSettings": {},
            "runtimeMode": "supervised",
            "title": "Plan the trip",
            "cwd": "/work/p",
            "blocks": [{ "id": "u1", "role": "user", "text": "Go" }],
            "usageLimit": usage_limit
        }
    }))
    .expect("host session")
}

fn orb_label(cx: &mut gpui::VisualTestContext, id: &str) -> Option<String> {
    minicode_launch::testing::locate(cx, &Find::Id(format!("rail-orb-{id}")), None)
        .map(|located| located.label.to_string())
}

fn status_names(cx: &mut gpui::VisualTestContext) -> Vec<String> {
    cx.update(|window, _| {
        Tree::read(window)
            .map(|tree| {
                tree.controls()
                    .into_iter()
                    .filter(|control| control.role.to_lowercase().contains("status"))
                    .map(|control| control.name.clone())
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn set_vivid(cx: &mut gpui::VisualTestContext, vivid: bool) {
    cx.update(|window, cx| {
        cx.set_global(crate::settings::appearance::Preferences {
            vivid_status: vivid,
            ..Default::default()
        });
        window.refresh();
    });
    cx.run_until_parked();
}

#[gpui::test]
fn unscheduled_usage_limit_takes_precedence_over_done_on_rail_and_clears_without_stale_state(
    cx: &mut TestAppContext,
) {
    let (workspace, cx, _data) = open(cx);
    let resets_at = crate::usage_limit::unix_ms() + 3_600_000;
    cx.update(|_, cx| start_locating(cx));
    cx.simulate_a11y_activation();
    set_vivid(cx, true);

    workspace.update_in(cx, |workspace, _, cx| {
        let mut row = workspace
            .summary_of("Plan the trip")
            .expect("listed session");
        row.updated_at = 200;
        row.seen_at = Some(100);
        row.scheduled_resume_at = None;
        row.latest_turn = Some(LatestTurn {
            run_id: "run-limit-1".into(),
            state: TurnState::Settled,
            quota: Some(TurnQuota {
                reason: TurnQuotaReason::UsageLimit,
                account_id: None,
                window: None,
                resets_at: Some(resets_at),
                resume_at_reset: Some(false),
                account_block: None,
            }),
            ..LatestTurn::default()
        });
        workspace
            .sessions
            .apply_event(
                "p",
                SessionsListEvent::Upsert {
                    session: Box::new(row),
                },
            )
            .expect("synthetic limit update");
        workspace.refresh_rail(cx);
        cx.notify();
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();

    assert_eq!(
        orb_label(cx, "Plan the trip").as_deref(),
        Some("Limit"),
        "unscheduled active usage limit must render Limit orb instead of Done"
    );
    let statuses = status_names(cx);
    assert!(
        statuses.iter().any(|name| name == "Limit reached"),
        "unscheduled active usage limit should show Limit reached when vivid is on: {statuses:?}"
    );
    assert!(
        !statuses.iter().any(|name| name.starts_with("Resumes ")),
        "unscheduled limit must not show Resumes: {statuses:?}"
    );

    let machine = super::tests::unconnected_machine(cx);
    let view = workspace.update_in(cx, |workspace, window, cx| {
        workspace.machine = Some(machine);
        workspace.open_id("Plan the trip", window, cx);
        workspace.open.clone().expect("opened session view")
    });
    view.update(cx, |view, cx| {
        view.seed(
            host_session(serde_json::json!({
                "resetsAt": resets_at,
                "resumeAtReset": false
            })),
            cx,
        );
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();

    assert_eq!(
        orb_label(cx, "Plan the trip").as_deref(),
        Some("Limit"),
        "selected row with active unscheduled usage limit must show Limit, not Done"
    );

    view.update(cx, |view, cx| {
        view.seed(host_session(serde_json::Value::Null), cx);
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();

    assert_ne!(
        orb_label(cx, "Plan the trip").as_deref(),
        Some("Limit"),
        "dismissing usage limit must clear Limit from the rail immediately"
    );
    let cleared_statuses = status_names(cx);
    assert!(
        !cleared_statuses.iter().any(|name| name == "Limit reached"),
        "dismissed limit must not leave Limit reached on the rail: {cleared_statuses:?}"
    );

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.close_session_tabs("Plan the trip", window, cx);
        workspace.refresh_rail(cx);
        cx.notify();
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();

    assert_ne!(
        orb_label(cx, "Plan the trip").as_deref(),
        Some("Limit"),
        "releasing a dismissed view must not resurrect a stale Limit from latest_turn.quota"
    );

    workspace.update_in(cx, |workspace, _, cx| {
        let mut row = workspace.summary_of("Weekly sync").expect("listed session");
        row.scheduled_resume_at = Some(resets_at);
        workspace
            .sessions
            .apply_event(
                "p",
                SessionsListEvent::Upsert {
                    session: Box::new(row),
                },
            )
            .expect("synthetic scheduled update");
        workspace.refresh_rail(cx);
        cx.notify();
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(
        orb_label(cx, "Weekly sync").as_deref(),
        Some("Limit"),
        "scheduled resume retains Limit orb"
    );
    assert!(
        status_names(cx)
            .iter()
            .any(|name| name.starts_with("Resumes ")),
        "scheduled resume retains Resumes <time> wording"
    );

    set_vivid(cx, false);
    assert_eq!(
        orb_label(cx, "Weekly sync").as_deref(),
        Some("Limit"),
        "non-vivid scheduled row keeps Limit orb"
    );
}

#[gpui::test]
fn a_limited_parent_with_working_agents_draws_both_orbs_and_the_count_on_rail_and_tab(
    cx: &mut TestAppContext,
) {
    use super::tabs::TabActivity;
    use minicode_ui::OrbState;
    let (workspace, cx, _data) = open(cx);
    let resets_at = crate::usage_limit::unix_ms() + 3_600_000;
    cx.update(|_, cx| start_locating(cx));
    cx.simulate_a11y_activation();
    set_vivid(cx, false);
    let agents = |running: u32, cx: &mut gpui::VisualTestContext| {
        workspace.update(cx, |workspace, cx| {
            let mut row = workspace
                .summary_of("Plan the trip")
                .expect("listed session");
            row.scheduled_resume_at = Some(resets_at);
            row.running_subagents = Some(running);
            let session = Box::new(row);
            workspace
                .sessions
                .apply_event("p", SessionsListEvent::Upsert { session })
                .expect("synthetic limited parent");
            workspace.refresh_rail(cx);
            cx.notify();
        });
        cx.run_until_parked();
        cx.executor()
            .advance_clock(minicode_ui::orb::hold::STATUS_HOLD);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let tab = workspace.read_with(cx, |workspace, _| {
            let statuses = workspace.tab_statuses();
            statuses.session("Plan the trip", false).expect("a tab").1
        });
        (
            orb_label(cx, "Plan the trip"),
            orb_label(cx, "Plan the trip-work"),
            tab,
        )
    };
    let limit = || Some("Limit".to_owned());
    assert_eq!(
        agents(2, cx),
        (
            limit(),
            Some("Working".to_owned()),
            TabActivity::Limit {
                work: Some(OrbState::Working)
            }
        )
    );
    let statuses = status_names(cx);
    assert!(
        statuses
            .iter()
            .any(|name| name.starts_with("Resumes ") && name.ends_with(", 2 working")),
        "both states are spoken: {statuses:?}"
    );
    assert_eq!(
        agents(0, cx),
        (limit(), None, TabActivity::Limit { work: None })
    );
}
