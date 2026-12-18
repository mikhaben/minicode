use super::*;

fn install_shell(flow: &mut Flow<'_>) {
    flow.cx
        .update(|_, cx| crate::settings::runtime::init(flow.data.path(), cx));
    let workspace = flow.workspace.clone();
    flow.cx.update(move |window, cx| {
        let machine = workspace.read(cx).machine.clone();
        window.replace_root(cx, move |_, cx| {
            crate::offline::Shell::new(machine, workspace, cx)
        });
        window.activate_window();
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.attach_window(window, cx)
    });
}

#[gpui::test]
fn opening_a_conversation_from_search_does_not_reenter_the_workspace(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = super::journeys::demo_flow(cx, "demo") else {
        return;
    };
    install_shell(&mut flow);
    flow.open("session-rich");
    let query = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.id == "session-6")
            .expect("the fixture's other conversation")
            .title
            .clone()
    });
    flow.cx.simulate_keystrokes("cmd-k");
    flow.cx.run_until_parked();
    flow.cx.simulate_input(&query);
    super::journeys::until_drawn(&mut flow, "minicode-palette-row-0");
    flow.cx.simulate_keystrokes("enter");
    flow.until("the search pick opens its conversation", |workspace, cx| {
        live_value(workspace, cx)
            .filter(|value| value.session.id == "session-6")
            .map(|_| ())
    });
    assert!(flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.overlays.read(cx).top().is_none()
    }));
}

#[gpui::test]
fn search_can_open_an_older_parent_with_agents(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = super::journeys::demo_flow(cx, "agents") else {
        return;
    };
    install_shell(&mut flow);
    flow.open("session-rich");
    flow.cx
        .update(|_, cx| minicode_ui::locator::start_locating(cx));
    flow.cx.simulate_keystrokes("cmd-k");
    flow.cx.run_until_parked();
    flow.cx.update(|window, cx| {
        use minicode_ui::locator::{self, Find, Target};
        let frame = locator::fresh_frame(window, cx);
        let field = locator::find(
            &frame,
            &Find::Id("minicode-palette-search".into()),
            Some(Target::Field),
        )
        .expect("the global search field needs an unambiguous replay ID");
        assert!(
            !frame
                .iter()
                .any(|entry| entry.label == "Search conversations"),
            "the session list has no search field of its own"
        );
        locator::press(field, window, cx);
    });
    flow.cx.run_until_parked();
    flow.cx.update(|window, cx| {
        minicode_ui::locator::type_text("Harden token refresh", window, cx)
            .expect("type into global search")
    });
    super::journeys::until_drawn(&mut flow, "minicode-palette-row-0");
    flow.cx.simulate_keystrokes("enter");
    flow.until("search opens the parent conversation", |workspace, cx| {
        live_value(workspace, cx)
            .filter(|value| value.session.id == "agent-parent")
            .map(|_| ())
    });
}

#[gpui::test]
fn staged_search_releases_the_workspace_before_dispatching_its_first_key(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = super::journeys::demo_flow(cx, "demo") else {
        return;
    };
    install_shell(&mut flow);
    flow.open("session-rich");
    let finished = std::rc::Rc::new(std::cell::Cell::new(false));
    let done = finished.clone();
    let out = flow.data.path().join("unused-staged-search.png");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.when_staged(move |_, _| done.set(true));
        workspace.capture = Some(minicode_launch::Screenshot {
            state: "minicode-overlay-go-to-file".into(),
            out,
            actions: vec![minicode_launch::parity::Action::Key(
                gpui::Keystroke::parse("cmd-k").expect("search shortcut"),
            )],
        });
        workspace.capture_when_ready(window, cx);
    });
    let started = Instant::now();
    while !finished.get() {
        flow.cx.executor().advance_clock(Duration::from_millis(100));
        flow.cx.run_until_parked();
        assert!(
            started.elapsed() < WAIT,
            "the staged search key is dispatched"
        );
    }
    flow.cx.simulate_input("Review minicode");
    super::journeys::until_drawn(&mut flow, "minicode-palette-row-0");
    flow.cx.simulate_keystrokes("enter");
    flow.until(
        "staged search opens another conversation",
        |workspace, cx| {
            live_value(workspace, cx)
                .filter(|value| value.session.id != "session-rich")
                .map(|_| ())
        },
    );
}
