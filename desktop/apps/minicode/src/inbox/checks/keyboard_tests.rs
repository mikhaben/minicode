use super::*;
use crate::inbox::control_tests::tab_activate;
use gpui::{Entity, TestAppContext, VisualTestContext};
use minicode_app_core::testing::{MachineFixture as Fixture, until};
use minicode_connection::minicode_protocol::inbox::{GithubAnnotation, GithubCheckStep};

fn mount(cx: &mut TestAppContext) -> (Entity<PrChecks>, &mut VisualTestContext, Fixture) {
    let (detail, cx, fixture) = crate::inbox::keyboard_detail_tests::pr(cx);
    let checks = detail.read_with(cx, |detail, _| {
        detail.pr().expect("PR").checks.clone().expect("checks")
    });
    until(cx, "checks loaded", |cx| {
        !checks.read(cx).loading && !checks.read(cx).refreshing
    });
    tab_activate(cx, "Tab", "Checks", "enter");
    cx.simulate_resize(gpui::size(px(1440.), px(2400.)));
    (checks, cx, fixture)
}

fn seed(checks: &Entity<PrChecks>, cx: &mut VisualTestContext) -> (String, String) {
    checks.update(cx, |checks, cx| {
        let log = format!("https://github.com/{}/actions/runs/1/job/42", checks.repo);
        checks.checks = Some(GithubChecks {
            head_oid: "a".repeat(40),
            checks: vec![
                GithubCheck {
                    name: "Synthetic job".into(),
                    workflow: "Test".into(),
                    state: CheckState::Fail,
                    url: Some(log.clone()),
                    started_at: None,
                    completed_at: None,
                },
                GithubCheck {
                    name: "Hosted check".into(),
                    workflow: "External".into(),
                    state: CheckState::Pass,
                    url: Some("https://ci.example.com/keyboard-check".into()),
                    started_at: None,
                    completed_at: None,
                },
            ],
        });
        checks.rows.clear();
        checks.filter = Filter::Attention;
        let key = checks
            .rows()
            .into_iter()
            .find(|(_, check)| check.name == "Synthetic job")
            .expect("job")
            .0;
        checks.rows.insert(
            key.clone(),
            Row {
                details_key: details_key(&checks.checks.as_ref().expect("checks").checks[0]),
                details: Some(GithubCheckDetails {
                    steps: vec![GithubCheckStep {
                        name: "Compile".into(),
                        state: CheckState::Fail,
                        started_at: None,
                        completed_at: None,
                    }],
                    annotations: (1..=6)
                        .map(|line| GithubAnnotation {
                            path: "src/file.rs".into(),
                            line,
                            message: format!("Synthetic diagnostic {line}"),
                            level: "failure".into(),
                        })
                        .collect(),
                    notice: None,
                }),
                ..Row::default()
            },
        );
        cx.notify();
        (key, log)
    })
}

#[gpui::test]
fn tab_refreshes_retries_filters_and_opens_a_hosted_check(cx: &mut TestAppContext) {
    let (checks, cx, fixture) = mount(cx);
    let before = fixture.calls("inbox.github.prChecks").len();
    tab_activate(cx, "Button", "Refresh checks", "space");
    until(cx, "refresh sent", |_| {
        fixture.calls("inbox.github.prChecks").len() > before
    });
    until(cx, "refresh settled", |cx| !checks.read(cx).refreshing);
    checks.update(cx, |checks, cx| {
        checks.checks = None;
        checks.error = Some("Synthetic read failure".into());
        checks.loading = false;
        cx.notify();
    });
    let before = fixture.calls("inbox.github.prChecks").len();
    tab_activate(cx, "Button", "Retry loading checks", "enter");
    until(cx, "retry sent", |_| {
        fixture.calls("inbox.github.prChecks").len() > before
    });
    until(cx, "retry settled", |cx| {
        checks.read(cx).checks.is_some() && !checks.read(cx).loading
    });
    seed(&checks, cx);
    tab_activate(cx, "Button", "All checks: 2", "space");
    assert_eq!(checks.read_with(cx, |checks, _| checks.filter), Filter::All);
    tab_activate(cx, "Button", "Hosted check", "enter");
    assert_eq!(
        cx.cx.opened_url().as_deref(),
        Some("https://ci.example.com/keyboard-check")
    );
    tab_activate(cx, "Button", "Needs attention: 1", "space");
    assert_eq!(
        checks.read_with(cx, |checks, _| checks.filter),
        Filter::Attention
    );
    tab_activate(cx, "Button", "1 passed", "enter");
    assert!(checks.read_with(cx, |checks, _| checks.show_others));
}

#[gpui::test]
fn tab_discloses_job_evidence_steps_annotations_and_retries_details(cx: &mut TestAppContext) {
    let (checks, cx, fixture) = mount(cx);
    let (key, log) = seed(&checks, cx);
    tab_activate(cx, "Button", "View full log on GitHub", "space");
    assert_eq!(cx.cx.opened_url(), Some(log));
    tab_activate(cx, "Button", "View src/file.rs:1 on GitHub", "enter");
    let repo = checks.read_with(cx, |checks, _| checks.repo.clone());
    assert_eq!(
        cx.cx.opened_url(),
        Some(format!(
            "https://github.com/{repo}/blob/{}/src/file.rs#L1",
            "a".repeat(40)
        ))
    );
    tab_activate(cx, "Button", "View run steps", "space");
    assert!(checks.read_with(cx, |checks, _| checks.rows[&key].steps_open));
    tab_activate(cx, "Button", "Show 1 more annotations", "enter");
    assert!(checks.read_with(cx, |checks, _| checks.rows[&key].all_annotations));
    tab_activate(cx, "Button", "Synthetic job details", "space");
    assert_eq!(
        checks.read_with(cx, |checks, _| checks.rows[&key].expanded),
        Some(false)
    );
    tab_activate(cx, "Button", "Synthetic job details", "enter");
    assert_eq!(
        checks.read_with(cx, |checks, _| checks.rows[&key].expanded),
        Some(true)
    );
    checks.update(cx, |checks, cx| {
        let row = checks.rows.get_mut(&key).expect("job");
        row.error = Some("Synthetic details failure".into());
        cx.notify();
    });
    let before = fixture.calls("inbox.github.checkDetails").len();
    tab_activate(cx, "Button", "Retry details", "space");
    until(cx, "job details retry", |_| {
        fixture.calls("inbox.github.checkDetails").len() > before
    });
    assert_eq!(
        fixture
            .calls("inbox.github.checkDetails")
            .last()
            .expect("details")["params"]["jobId"],
        "42"
    );
}
