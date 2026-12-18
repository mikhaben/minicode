use super::*;
use crate::settings::appearance::Preferences;
use crate::settings::flow_tests::{Fixture, until};
use minicode_app_client::rules::workspace_tabs::BackendTerminal;

#[gpui::test]
fn a_pending_terminal_close_others_keeps_its_original_project_and_machine(
    cx: &mut gpui::TestAppContext,
) {
    let fixture = Fixture::new(cx);
    cx.update(|cx| Preferences::default().apply(cx));
    let faults = fixture.faults();
    faults.send(serde_json::json!({ "action": "hold", "topic": "terminals" }));
    let remote = cx
        .update(|cx| fixture.machine.bridged("mock-remote", cx))
        .expect("an SSH machine");
    let first = Project {
        path: "/synthetic/n12-first".into(),
        env: None,
        machine: fixture.machine.clone(),
        connected: true,
    };
    let second = Project {
        path: crate::scope::Scope {
            env: Some("mock-remote".into()),
        }
        .path("/synthetic/n12-second"),
        env: Some("mock-remote".into()),
        machine: remote,
        connected: true,
    };
    let file = |id: &str, terminal: Option<&str>| {
        let mut file = new_terminal_file(id.into(), &first.path, None, Some(&first.path));
        file.backend_terminal = terminal.map(|id| BackendTerminal {
            terminal_id: id.into(),
            env: None,
        });
        file
    };
    let kept = file("n12-kept", None);
    let mut running = file("n12-running", Some("n12-running-backend"));
    running.foreground = Some("vim".into());
    let unopened = file("n12-unopened", Some("n12-unopened-backend"));
    let original = add_terminal(
        &add_terminal(
            &create_dock(&first.path, kept, DockSide::Bottom),
            running.clone(),
        ),
        unopened,
    );
    let other = create_dock(
        &second.path,
        new_terminal_file("n12-other".into(), &second.path, None, Some(&second.path)),
        DockSide::Right,
    );
    let terminals = cx.new(|_| Terminals::new(vec![original, other.clone()], None));
    let (_, cx) = cx.add_window_view(|_, _| DockSash);
    cx.update(|window, cx| {
        terminals.update(cx, |terminals, cx| {
            terminals.set_project(Some(first.clone()), cx);
            terminals.pane_for(&running, cx);
            terminals.close_others("n12-kept", window, cx);
        });
    });
    assert!(
        cx.has_pending_prompt(),
        "the running terminal requires confirmation"
    );
    assert!(fixture.calls("terminals.kill").is_empty());
    terminals.update(cx, |terminals, cx| terminals.set_project(Some(second), cx));
    cx.simulate_prompt_answer("Close");
    until(cx, "both captured terminals are killed", |_| {
        fixture.calls("terminals.kill").len() == 2
    });
    let calls = fixture.calls("terminals.kill");
    assert!(
        calls
            .iter()
            .all(|call| call.get("env").is_none_or(serde_json::Value::is_null)),
        "both kills must use the captured local machine: {calls:?}"
    );
    until(
        cx,
        "the original dock loses only the captured terminals",
        |cx| {
            find_dock(terminals.read(cx).docks(), &first.path)
                .is_some_and(|dock| dock.pane.files.len() == 1)
        },
    );
    terminals.read_with(cx, |terminals, _| {
        let original = find_dock(terminals.docks(), &first.path).expect("original dock remains");
        assert_eq!(original.pane.files[0].id, "n12-kept");
        assert_eq!(original.pane.active_file_id, "n12-kept");
        assert_eq!(
            find_dock(terminals.docks(), &other.project_path),
            Some(&other)
        );
    });
}
