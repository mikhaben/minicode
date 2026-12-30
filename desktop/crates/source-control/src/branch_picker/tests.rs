#[gpui::test]
fn revalidation_failure_keeps_the_last_branch_listing(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;
    use minicode_connection::link::{ConnectInfo, MachineStatus};
    use minicode_connection::machines::Machines;
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("runtime");
    let server = minicode_app_core::testing::support::serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let machines = cx.new(|_| {
        Machines::new(
            runtime.handle().clone(),
            minicode_app_core::client_options::client_options(),
        )
    });
    let machine = cx.update(|cx| super::Machine::local(machines, source, cx));
    let deadline = Instant::now() + Duration::from_secs(20);
    while !cx.update(|cx| matches!(machine.status(cx), Some(MachineStatus::Open { .. }))) {
        cx.run_until_parked();
        assert!(Instant::now() < deadline, "machine opens");
        std::thread::sleep(Duration::from_millis(10));
    }
    let picker =
        cx.new(|cx| super::BranchPicker::new(machine, "/Users/demo/code/minicode".into(), cx));
    for failure in [false, true] {
        if failure {
            let control = minicode_app_core::testing::support::mock_fault::FaultControl::open(
                runtime.handle(),
                &server,
            );
            control.send(serde_json::json!({ "action": "fail", "method": "git.branches", "times": 1, "error": minicode_app_core::testing::support::mock_fault::wire_error("unavailable", "branch read offline") }));
            picker.update(cx, |picker, cx| picker.reload(cx));
        }
        while !picker.read_with(cx, |picker, cx| {
            if failure {
                picker
                    ._load
                    .as_ref()
                    .is_some_and(|binding| binding.source.read(cx).snapshot.error.is_some())
            } else {
                picker.settled
            }
        }) {
            cx.run_until_parked();
            assert!(Instant::now() < deadline, "branch read settles");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            picker.read_with(cx, |picker, _| picker.branches.is_some()),
            "cached branches survive a failed revalidation"
        );
    }
}

use serde_json::json;

use super::*;

fn branches() -> GitBranches {
    serde_json::from_value(json!({ "current": "main", "detached": false, "branches": [
        { "name": "main", "current": true },
        { "name": "feature/login", "current": false },
        { "name": "main", "current": false, "remote": "origin" },
        { "name": "release", "current": false, "remote": "upstream" }
    ] }))
    .expect("synthetic branches")
}

#[test]
fn search_matches_a_branch_or_its_remote_and_marks_only_the_local_current() {
    let all = branches();
    let rows = branch_rows(Some(&all), None, "");
    assert_eq!(rows.len(), 4);
    assert_eq!(
        rows.iter().filter(|row| row.current).count(),
        1,
        "origin/main is not the checked-out branch"
    );
    let upstream: Vec<String> = branch_rows(Some(&all), None, "UPSTREAM")
        .into_iter()
        .map(|row| row.name)
        .collect();
    assert_eq!(upstream, ["release"]);
    let chosen = branch_rows(Some(&all), Some("feature/login"), "");
    assert!(
        chosen[1].current,
        "the session's own branch wins over git's"
    );
}

#[test]
fn a_branch_checked_out_in_another_worktree_is_marked_with_that_worktrees_name() {
    let all: GitBranches =
        serde_json::from_value(json!({ "current": "main", "detached": false, "branches": [
            { "name": "main", "current": true },
            { "name": "feature/login", "current": false,
              "worktree": "/Users/demo/.minicode/worktrees/minicode-login" },
            { "name": "release", "current": false }
        ] }))
        .expect("synthetic branches");
    let marks: Vec<Option<String>> = branch_rows(Some(&all), None, "")
        .into_iter()
        .map(|row| row.worktree)
        .collect();
    assert_eq!(
        marks,
        [None, Some("in worktree minicode-login".to_owned()), None]
    );
}

#[test]
fn create_offers_a_new_name_but_never_a_taken_local_one() {
    let all = branches();
    assert_eq!(create_row(Some(&all), "main"), None);
    assert_eq!(
        create_row(Some(&all), "release").as_deref(),
        Some("release"),
        "a remote-only name can still be created locally"
    );
    assert_eq!(create_row(Some(&all), "  ").as_deref(), Some(""));
    assert_eq!(create_label(""), "New branch");
    assert_eq!(create_label("fix"), "Create and checkout fix");
}

#[test]
fn the_trigger_names_the_branch_waits_while_loading_and_says_no_repo() {
    let all = branches();
    assert_eq!(
        trigger_state(true, None, Some(&all), true),
        TriggerState::Branch("main".into())
    );
    let mut detached = all.clone();
    detached.detached = true;
    detached.current = Some("a1b2c3d".into());
    assert_eq!(
        trigger_state(true, None, Some(&detached), true),
        TriggerState::Branch("detached a1b2c3d".into())
    );
    assert_eq!(
        trigger_state(true, None, None, false),
        TriggerState::Loading
    );
    assert_eq!(trigger_state(true, None, None, true), TriggerState::NoRepo);
    assert_eq!(trigger_state(false, None, None, true), TriggerState::NoRepo);
}

#[test]
fn a_blocked_switch_says_whether_it_creates_or_switches() {
    assert!(blocked_detail(&Pending::Create("x".into())).starts_with("Creating \u{201c}x\u{201d}"));
    assert!(
        blocked_detail(&Pending::Checkout {
            name: "y".into(),
            remote: None
        })
        .starts_with("Switching to \u{201c}y\u{201d}")
    );
}

#[gpui::test]
fn branch_choices_have_a_two_point_gap_and_keep_their_icon_before_a_trailing_check(
    cx: &mut gpui::TestAppContext,
) {
    use minicode_app_core::testing::{MachineFixture as Fixture, until};
    let fixture = Fixture::new(cx);
    let (picker, cx) = cx.add_window_view(|_, cx| {
        BranchPicker::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            cx,
        )
    });
    until(cx, "branches load", |cx| picker.read(cx).settled);
    picker.update_in(cx, |picker, window, cx| picker.toggle(window, cx));
    cx.run_until_parked();
    let first = cx.debug_bounds("branch-row-0").expect("current branch");
    let second = cx.debug_bounds("branch-row-1").expect("next branch");
    assert_eq!(second.top() - first.bottom(), px(2.), "branch row gap");
    let icon = cx.debug_bounds("branch-row-0-icon").expect("branch icon");
    let title = cx.debug_bounds("branch-row-0-title").expect("branch name");
    let check = cx
        .debug_bounds("branch-row-0-check")
        .expect("trailing check");
    assert!(icon.right() < title.left());
    assert!(check.left() > title.right());
    assert_eq!(first.right() - check.right(), px(8.));
}

#[gpui::test]
fn the_new_branch_and_blocked_switch_dialogs_work_from_the_keyboard(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;
    use minicode_app_core::testing::keyboard::{press, tab_to};
    use minicode_app_core::testing::until;
    use minicode_connection::link::{ConnectInfo, MachineStatus};
    use minicode_connection::machines::Machines;
    use std::sync::Arc;
    cx.executor().allow_parking();
    cx.update(|cx| {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
        minicode_ui::field::bind_keys(cx);
    });
    let runtime = minicode_connection::runtime().expect("runtime");
    let server = minicode_app_core::testing::support::serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let machines = cx.new(|_| {
        Machines::new(
            runtime.handle().clone(),
            minicode_app_core::client_options::client_options(),
        )
    });
    let machine = cx.update(|cx| super::Machine::local(machines, source, cx));
    until(cx, "machine opens", |cx| {
        matches!(machine.status(cx), Some(MachineStatus::Open { .. }))
    });
    let (picker, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        super::BranchPicker::new(machine, "/Users/demo/code/minicode".into(), cx)
    });
    cx.simulate_a11y_activation();
    let current = |cx: &mut gpui::VisualTestContext, label: &str, want: &str| {
        until(cx, label, |cx| {
            let picker = picker.read(cx);
            picker.blocked.is_none()
                && picker.creating.is_none()
                && picker
                    .branches
                    .as_ref()
                    .and_then(|branches| branches.current.as_deref())
                    == Some(want)
        })
    };
    until(cx, "branches load", |cx| picker.read(cx).settled);

    picker.update_in(cx, |picker, window, cx| {
        picker.pick_create(String::new(), window, cx)
    });
    press(cx, "Button", "Cancel");
    assert!(picker.read_with(cx, |picker, _| picker.creating.is_none()));
    picker.update_in(cx, |picker, window, cx| {
        picker.pick_create(String::new(), window, cx)
    });
    cx.simulate_input("mc/keys");
    press(cx, "Button", "Create branch");
    current(cx, "Create branch creates the typed branch", "mc/keys");

    picker.update(cx, |picker, cx| {
        picker.block(Pending::Create("mc/stashed".into()), cx)
    });
    press(cx, "Button", "Cancel");
    assert!(picker.read_with(cx, |picker, _| picker.blocked.is_none()));
    picker.update(cx, |picker, cx| {
        picker.block(Pending::Create("mc/committed".into()), cx)
    });
    tab_to(cx, "MultilineTextInput", "Commit message");
    cx.simulate_input("Keyboard commit");
    press(cx, "Button", "Commit & switch");
    current(cx, "Commit & switch commits then switches", "mc/committed");

    picker.update(cx, |picker, cx| {
        picker.block(Pending::Create("mc/stashed".into()), cx)
    });
    press(cx, "Button", "Stash & switch");
    current(cx, "Stash & switch stashes then switches", "mc/stashed");
}

#[gpui::test]
fn the_blocked_switch_generates_and_cancels_a_message_without_switching_the_branch(
    cx: &mut gpui::TestAppContext,
) {
    use minicode_app_core::testing::keyboard::press;
    use minicode_app_core::testing::{MachineFixture as Fixture, until};
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let (picker, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        BranchPicker::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            cx,
        )
    });
    cx.simulate_a11y_activation();
    until(cx, "branches load", |cx| picker.read(cx).settled);
    picker.update(cx, |picker, cx| {
        picker.block(Pending::Create("mc/generated".into()), cx)
    });
    let faults = fixture.faults();
    faults.send(json!({ "action": "hold", "topic": "text.run" }));
    press(cx, "Button", "Generate commit message");
    until(cx, "the dialog starts its text run", |_| {
        !fixture.calls("text.run").is_empty()
    });
    press(cx, "Button", "Cancel commit message generation");
    until(cx, "cancellation reaches the admitted run", |_| {
        fixture.calls("text.cancel").len() == 1
    });
    cx.simulate_input("My own message");
    picker.read_with(cx, |picker, cx| {
        let blocked = picker.blocked.as_ref().expect("the dialog stays open");
        assert_eq!(blocked.message.read(cx).text(), "My own message");
    });
    assert_eq!(fixture.calls("git.stagedContext").len(), 1);
    let run = fixture.calls("text.run");
    assert_eq!(run.len(), 1);
    assert_eq!(run[0]["params"]["cwd"], "/Users/demo/code/minicode");
    assert_eq!(run[0]["params"]["purpose"], "commit");
    assert!(fixture.calls("git.createBranch").is_empty());
    assert!(fixture.calls("git.stash").is_empty());
    press(cx, "Button", "Cancel");
    assert!(picker.read_with(cx, |picker, _| picker.blocked.is_none()));
    faults.send(json!({ "action": "clear", "topic": "text.run" }));
}

#[gpui::test]
fn a_refused_branch_creation_returns_typing_to_its_name_field(cx: &mut gpui::TestAppContext) {
    use minicode_app_core::testing::keyboard::press;
    use minicode_app_core::testing::{MachineFixture as Fixture, until};
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let (picker, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        BranchPicker::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            cx,
        )
    });
    cx.simulate_a11y_activation();
    until(cx, "branches load", |cx| picker.read(cx).settled);
    picker.update_in(cx, |picker, window, cx| {
        picker.pick_create(String::new(), window, cx)
    });
    cx.simulate_input("bad-name");
    fixture.faults().send(json!({
        "action": "fail", "method": "git.createBranch", "times": 1,
        "error": minicode_app_core::testing::support::mock_fault::wire_error("invalid", "Choose another branch name")
    }));
    press(cx, "Button", "Create branch");
    until(cx, "the refusal is shown", |cx| {
        picker.read(cx).error.is_some()
    });
    cx.simulate_input("-corrected");
    picker.read_with(cx, |picker, cx| {
        let creating = picker.creating.as_ref().expect("the dialog stays open");
        assert_eq!(creating.name.read(cx).text(), "bad-name-corrected");
        assert!(!picker.busy);
    });
    assert_eq!(fixture.calls("git.createBranch").len(), 1);
    assert_eq!(
        fixture.calls("git.createBranch")[0]["params"]["name"],
        "bad-name"
    );
}

#[gpui::test]
fn a_refused_picker_create_returns_typing_to_search(cx: &mut gpui::TestAppContext) {
    use minicode_app_core::testing::keyboard::press;
    use minicode_app_core::testing::{MachineFixture as Fixture, until};
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let (picker, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        BranchPicker::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            cx,
        )
    });
    cx.simulate_a11y_activation();
    until(cx, "branches load", |cx| picker.read(cx).settled);
    picker.update(cx, |picker, cx| {
        let mut branches = vec![json!({"name":"main","current":true})];
        branches.extend(
            (0..20).map(|index| json!({"name":format!("feature-{index}"),"current":false})),
        );
        picker.branches = Some(
            serde_json::from_value(json!({"current":"main","detached":false,"branches":branches}))
                .expect("a branch list long enough for search"),
        );
        cx.notify();
    });
    picker.update_in(cx, |picker, window, cx| picker.open_inline(window, cx));
    cx.simulate_input("mc/will-fail");
    fixture.faults().send(json!({
        "action": "fail", "method": "git.createBranch", "times": 1,
        "error": minicode_app_core::testing::support::mock_fault::wire_error("invalid", "Choose another branch name")
    }));
    press(cx, "Button", "Create and checkout mc/will-fail");
    until(cx, "the refusal is shown", |cx| {
        picker.read(cx).error.is_some()
    });
    cx.simulate_input("-corrected");
    picker.read_with(cx, |picker, cx| {
        assert!(picker.open);
        assert_eq!(picker.query.read(cx).text(), "mc/will-fail-corrected");
        assert!(picker.creating.is_none());
    });
    assert_eq!(fixture.calls("git.createBranch").len(), 1);
}

#[gpui::test]
fn the_current_branch_row_is_keyboard_reachable_and_closes_without_checkout(
    cx: &mut gpui::TestAppContext,
) {
    use minicode_app_core::testing::keyboard::press;
    use minicode_app_core::testing::{MachineFixture as Fixture, until};
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let (picker, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        BranchPicker::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            cx,
        )
    });
    cx.simulate_a11y_activation();
    until(cx, "branches load", |cx| picker.read(cx).settled);
    let current = picker.read_with(cx, |picker, _| {
        picker
            .branches
            .as_ref()
            .and_then(|branches| branches.current.clone())
            .expect("current branch")
    });
    picker.update_in(cx, |picker, window, cx| picker.open_inline(window, cx));
    press(cx, "Button", &current);
    assert!(!picker.read_with(cx, |picker, _| picker.open));
    assert!(fixture.calls("git.checkout").is_empty());
    assert!(fixture.calls("git.createBranch").is_empty());
}

#[gpui::test]
fn a_refused_checkout_names_the_session_the_daemon_says_holds_the_checkout(
    cx: &mut gpui::TestAppContext,
) {
    use minicode_app_core::testing::{MachineFixture as Fixture, until};
    let fixture = Fixture::new(cx);
    cx.update(minicode_ui::field::bind_keys);
    let (picker, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        BranchPicker::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            cx,
        )
    });
    until(cx, "branches load", |cx| picker.read(cx).settled);
    let other = picker.read_with(cx, |picker, _| {
        let branches = picker.branches.as_ref().expect("branches");
        branches
            .branches
            .iter()
            .find(|branch| !branch.current && branch.remote.is_none())
            .expect("another local branch")
            .name
            .clone()
    });
    let held = "“Fix the theme” is running a turn in this checkout; stop it or wait for it first";
    fixture.faults().send(json!({
        "action": "fail", "method": "git.checkout", "times": 1,
        "error": { "code": "busy", "reason": "sessions_running", "message": held,
                   "retryable": false, "uncertain": false }
    }));
    picker.update_in(cx, |picker, window, cx| picker.open_inline(window, cx));
    picker.update(cx, |picker, cx| {
        picker.pick_branch(
            BranchRow {
                name: other.clone(),
                remote: None,
                current: false,
                worktree: None,
            },
            cx,
        )
    });
    until(cx, "the refusal is shown", |cx| {
        picker.read(cx).error.is_some()
    });
    assert_eq!(
        picker.read_with(cx, |picker, _| picker.error.clone()),
        Some(held.to_owned())
    );
    assert_eq!(fixture.calls("git.checkout").len(), 1);
}

#[gpui::test]
fn new_branch_stays_pinned_at_the_bottom_when_the_branch_list_scrolls(
    cx: &mut gpui::TestAppContext,
) {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let fixture = minicode_app_core::testing::MachineFixture::new(cx);
    let many = serde_json::from_value(json!({
        "current": "main",
        "detached": false,
        "branches": (0..25).map(|index| {
            json!({
                "name": if index == 0 { "main".to_owned() } else { format!("feature/branch-{index:02}") },
                "current": index == 0
            })
        }).collect::<Vec<_>>()
    }))
    .expect("synthetic many branches");
    let (picker, cx) = cx.add_window_view(|_, cx| {
        BranchPicker::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode".into(),
            cx,
        )
    });
    minicode_app_core::testing::until(cx, "branches load", |cx| picker.read(cx).settled);
    picker.update(cx, |picker, cx| {
        picker.branches = Some(many);
        cx.notify();
    });
    cx.update(|window, cx| picker.update(cx, |picker, cx| picker.set_open(true, window, cx)));
    cx.run_until_parked();
    let popover = cx
        .debug_bounds("branch-picker-popover")
        .expect("the branch popover");
    let create_before = cx
        .debug_bounds("branch-picker-create")
        .expect("New branch visible without scrolling");
    assert!(
        create_before.bottom() <= popover.bottom() + px(1.),
        "New branch stays inside the branch popover bounds: {create_before:?} {popover:?}"
    );
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: popover.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-240.))),
        ..Default::default()
    });
    cx.run_until_parked();
    let create_after = cx
        .debug_bounds("branch-picker-create")
        .expect("New branch stays visible after scrolling");
    assert_eq!(
        create_after, create_before,
        "New branch stays pinned while the branch list scrolls"
    );
}
