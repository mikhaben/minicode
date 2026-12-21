use super::round5_tests::two_projects;
use crate::sessions::Feed;
use gpui::TestAppContext;
use minicode_connection::minicode_client::Step;
use serde_json::json;

const COUNTS: &str = "rail-project-counts-project:/work/q";

#[gpui::test]
fn a_working_project_counts_its_work_only_while_folded(cx: &mut TestAppContext) {
    let (workspace, cx, _data) = two_projects(cx);
    workspace.update(cx, |workspace, cx| {
        workspace.apply(
            Feed::Sessions {
                project_id: "q".into(),
                step: Ok(Step::Snapshot {
                    data: serde_json::from_value(json!([{
                        "id": "Ship the docs", "projectId": "q", "revision": 2, "status": "running",
                        "createdAt": 0, "updatedAt": 4, "title": "Ship the docs", "harness": "claude",
                        "cwd": "/work/q", "model": "", "runtimeMode": "supervised"
                    }]))
                    .expect("a working session"),
                    cursor: "3".into(),
                }),
            },
            cx,
        );
    });
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(COUNTS).is_none(),
        "an open project shows no count: its working row shows the work"
    );
    workspace.update(cx, |workspace, cx| {
        workspace.toggle_section("project:/work/q", cx)
    });
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(COUNTS).is_some(),
        "a folded project with a working session counts it"
    );
    workspace.update(cx, |workspace, cx| {
        workspace.toggle_section("project:/work/q", cx)
    });
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(COUNTS).is_none(),
        "opening the project again drops the count"
    );
}

#[gpui::test]
fn a_folded_pinned_group_shows_one_count_square_for_working_and_needs_you_and_an_open_one_none(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::organization::PinsView;
    const PINNED: &str = "rail-project-counts-pinned";
    let (workspace, cx, _data) = two_projects(cx);
    cx.simulate_a11y_activation();
    workspace.update(cx, |workspace, cx| {
        workspace.apply(
            Feed::Sessions {
                project_id: "q".into(),
                step: Ok(Step::Snapshot {
                    data: serde_json::from_value(json!([
                        {
                            "id": "Ship the docs", "projectId": "q", "revision": 2,
                            "status": "running", "createdAt": 0, "updatedAt": 4,
                            "title": "Ship the docs", "harness": "claude", "cwd": "/work/q",
                            "model": "", "runtimeMode": "supervised"
                        },
                        {
                            "id": "Answer me", "projectId": "q", "revision": 2,
                            "status": "idle", "needsInput": true, "createdAt": 0,
                            "updatedAt": 5, "title": "Answer me", "harness": "claude",
                            "cwd": "/work/q", "model": "", "runtimeMode": "supervised"
                        }
                    ]))
                    .expect("a working and a waiting session"),
                    cursor: "3".into(),
                }),
            },
            cx,
        );
        workspace.apply(
            Feed::Pins {
                project_id: "q".into(),
                step: Ok(Step::Snapshot {
                    data: PinsView {
                        project_id: "q".into(),
                        session_ids: vec!["Ship the docs".into(), "Answer me".into()],
                    },
                    cursor: "3".into(),
                }),
            },
            cx,
        );
    });
    let redraw = |cx: &mut gpui::VisualTestContext| {
        cx.run_until_parked();
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    };
    let controls = |cx: &mut gpui::VisualTestContext| {
        cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("the accessibility tree")
                .controls()
                .into_iter()
                .map(|control| (control.role.to_lowercase(), control.name))
                .collect::<Vec<_>>()
        })
    };
    redraw(cx);
    assert!(
        cx.debug_bounds("rail-header-pinned").is_some(),
        "both sessions are pinned"
    );
    assert!(
        cx.debug_bounds(PINNED).is_none(),
        "an open Pinned group shows no count"
    );
    workspace.update(cx, |workspace, cx| workspace.toggle_section("pinned", cx));
    redraw(cx);
    assert!(
        cx.debug_bounds(PINNED).is_some(),
        "a folded Pinned group draws the project count square"
    );
    let said = controls(cx);
    assert!(
        said.iter().any(|(role, name)| role.contains("status")
            && name == "2 need attention: 1 needs you, 1 working"),
        "{said:?}"
    );
    assert!(
        said.iter()
            .any(|(role, name)| role.contains("button") && name == "Pinned"),
        "the header names no total of its own: {said:?}"
    );
}
