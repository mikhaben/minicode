use super::*;
use crate::composer::workspace::WORKSPACE_BUBBLE;

pub(super) fn two_machines() -> Vec<ChoiceMachine> {
    [
        ("local", "Studio", true, Some("rocket")),
        ("remote", "Build server", false, None),
    ]
    .into_iter()
    .map(|(id, name, local, icon)| ChoiceMachine {
        environment_id: id.into(),
        name: name.into(),
        local,
        icon: icon.map(str::to_owned),
        state: minicode_app_client::rules::machine_status::ConnectionState::Connected,
        line: None,
        trouble: false,
    })
    .collect()
}

fn click(id: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx
        .debug_bounds(id)
        .unwrap_or_else(|| panic!("{id} is drawn"));
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

fn assert_pill_fill(id: &'static str, cx: &mut VisualTestContext) {
    let bounds = cx.debug_bounds(id).expect("filled segment");
    let rounded = cx.update(|window, _| {
        let scale = window.scale_factor();
        window.painted_quads().iter().any(|quad| {
            (quad.bounds.origin.x.0 / scale - f32::from(bounds.left())).abs() < 0.5
                && (quad.bounds.origin.y.0 / scale - f32::from(bounds.top())).abs() < 0.5
                && (quad.bounds.size.width.0 / scale - f32::from(bounds.size.width)).abs() < 0.5
                && (quad.bounds.size.height.0 / scale - f32::from(bounds.size.height)).abs() < 0.5
                && quad.corner_radii.top_left.0 / scale >= f32::from(bounds.size.height) / 2.
        })
    });
    assert!(rounded, "{id} fill follows its inset pill");
}

fn inside(outer: &'static str, inner: &'static str, cx: &mut VisualTestContext) -> bool {
    let outer = cx.debug_bounds(outer).expect("outer drawn");
    cx.debug_bounds(inner)
        .is_some_and(|bounds| outer.contains(&bounds.center()))
}

#[gpui::test]
fn a_blank_conversation_draws_one_workspace_bubble_above_the_pill_whose_mode_segment_opens_its_menu(
    cx: &mut TestAppContext,
) {
    let (host, cx) = open(None, cx);
    follow(
        &host,
        false,
        serde_json::json!({ "cwd": "/work", "branch": "main", "worktreeBase": "main", "blocks": [] }),
        cx,
    );
    assert!(cx.debug_bounds(WORKSPACE_BUBBLE).is_some());
    assert!(inside(WORKSPACE_BUBBLE, "workspace-mode", cx));
    assert!(inside(WORKSPACE_BUBBLE, "branch-picker", cx));
    let bubble = cx.debug_bounds(WORKSPACE_BUBBLE).expect("bubble");
    let pill = cx.debug_bounds(crate::composer::pill::PILL).expect("pill");
    assert!(
        bubble.bottom() <= pill.top(),
        "the bubble sits above the pill"
    );
    assert!(
        bubble.left() >= pill.left(),
        "the bubble starts at the pill's left"
    );
    let checkout = cx.debug_bounds("workspace-mode").expect("checkout");
    let branch = cx.debug_bounds("branch-picker").expect("branch");
    assert!(
        checkout.left() >= bubble.left() + px(2.),
        "checkout stays inside the pill inset"
    );
    assert!(
        branch.left() >= checkout.right() + px(2.),
        "segments keep their gap without a negative pull"
    );
    assert!(
        branch.right() <= bubble.right() - px(2.),
        "branch stays inside the pill inset"
    );
    click("workspace-mode", cx);
    assert!(cx.debug_bounds("workspace-mode-menu").is_some());
    assert_pill_fill("workspace-mode", cx);
}

#[gpui::test]
fn a_started_conversation_shows_no_bubble_and_no_project_or_branch_label(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    follow(
        &host,
        false,
        serde_json::json!({
            "cwd": "/work", "branch": "main",
            "blocks": [{ "id": "u", "role": "user", "text": "Started" }]
        }),
        cx,
    );
    for id in [WORKSPACE_BUBBLE, "branch-picker", "workspace-mode"] {
        assert!(
            cx.debug_bounds(id).is_none(),
            "{id} is gone once the chat started"
        );
    }
}

#[gpui::test]
fn a_new_sessions_machine_leads_matching_project_segments_and_long_projects_truncate(
    cx: &mut TestAppContext,
) {
    use crate::new_session::NewSession;
    use crate::project_picker::{PickerProject, plain_mark};
    let (host, cx) = open(None, cx);
    let machine = composer(&host, cx).read_with(cx, |composer, _| composer.machine.clone());
    let session = cx.new(|cx| {
        NewSession::new(
            machine,
            "Synthetic".into(),
            Some("p".into()),
            "/work/atlas".into(),
            cx,
        )
    });
    session.update(cx, |session, cx| {
        session.set_projects(
            vec![PickerProject {
                path: "/work/atlas".into(),
                label: "Atlas".into(),
                mark: plain_mark("/work/atlas"),
                listed: true,
            }],
            cx,
        )
    });
    let input = session.read_with(cx, |session, _| session.composer().clone());
    host.update(cx, |host, cx| {
        host.composer = input;
        cx.notify();
    });
    let input = composer(&host, cx);
    input.update(cx, |composer, cx| {
        composer.follow_draft(Some("p".into()), "/work/atlas".into(), "claude".into(), cx);
        composer.set_machines(two_machines(), cx);
    });
    cx.run_until_parked();
    let machine = cx.debug_bounds(MACHINE_CHIP).expect("machine segment");
    let project = cx.debug_bounds("project-picker").expect("project segment");
    assert!(inside(WORKSPACE_BUBBLE, MACHINE_CHIP, cx));
    assert!(machine.right() < project.left(), "machine comes first");
    assert_eq!(machine.size.height, project.size.height);
    assert_eq!(machine.center().y, project.center().y);
    click(MACHINE_CHIP, cx);
    assert_pill_fill(MACHINE_CHIP, cx);
    assert!(cx.debug_bounds("composer-machine-menu-items").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    input.update(cx, |composer, cx| {
        composer.set_machines(two_machines().into_iter().take(1).collect(), cx)
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(MACHINE_CHIP).is_none(),
        "one machine needs no picker"
    );
    follow(
        &host,
        false,
        serde_json::json!({ "cwd": "/work/atlas", "branch": "main", "blocks": [] }),
        cx,
    );
    assert!(
        inside(WORKSPACE_BUBBLE, "project-picker-label-Atlas", cx),
        "the project name is drawn inside the bubble"
    );
    assert!(inside(WORKSPACE_BUBBLE, "project-picker-mark", cx));
    let project = cx.debug_bounds("project-picker").expect("project segment");
    let checkout = cx.debug_bounds("workspace-mode").expect("checkout segment");
    let branch = cx.debug_bounds("branch-picker").expect("branch segment");
    assert_eq!(project.size.height, checkout.size.height);
    assert_eq!(project.size.height, branch.size.height);
    click("project-picker", cx);
    let picker = session.read_with(cx, |session, _| session.picker().clone());
    assert!(picker.read_with(cx, |picker, _| picker.is_open()));
    assert_pill_fill("project-picker", cx);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!picker.read_with(cx, |picker, _| picker.is_open()));
    session.update(cx, |session, cx| {
        session.retarget("folder".into(), "/plain/folder".into(), cx)
    });
    cx.run_until_parked();
    assert!(inside(WORKSPACE_BUBBLE, "project-picker-label-folder", cx));
    session.update(cx, |session, cx| {
        session.retarget("p".into(), "/work/atlas".into(), cx);
        session.set_projects(
            vec![PickerProject {
                path: "/work/atlas".into(),
                label:
                    "An exceptionally long project name that cannot fit beside checkout and branch"
                        .into(),
                mark: plain_mark("/work/atlas"),
                listed: true,
            }],
            cx,
        );
    });
    cx.run_until_parked();
    let project = cx
        .debug_bounds("project-picker")
        .expect("long project segment");
    assert!(
        project.size.width <= px(176.),
        "project segment maximum width"
    );
    assert_eq!(
        cx.debug_bounds("workspace-mode")
            .expect("checkout")
            .size
            .width,
        checkout.size.width,
        "checkout does not shrink for a long project name"
    );
    assert_eq!(
        cx.debug_bounds("branch-picker").expect("branch").size.width,
        branch.size.width,
        "branch does not shrink for a long project name"
    );
}
