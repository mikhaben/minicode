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
