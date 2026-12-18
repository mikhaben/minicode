use super::*;
use crate::drafts::DraftStart;
use minicode_connection::minicode_protocol::sessions::RuntimeMode;

#[gpui::test]
fn choosing_a_new_chats_remote_project_keeps_its_operator_and_objectives(cx: &mut TestAppContext) {
    switch_machine(false, true, cx);
}

#[gpui::test]
fn choosing_a_new_chats_machine_keeps_its_model_access_operator_and_objectives(
    cx: &mut TestAppContext,
) {
    switch_machine(true, true, cx);
}

#[gpui::test]
fn choosing_a_new_chats_machine_preserves_a_typed_draft_command(cx: &mut TestAppContext) {
    switch_machine(true, false, cx);
}

fn switch_machine(machine_picker: bool, selected_mode: bool, cx: &mut TestAppContext) {
    let (fixture, _view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    until(cx, "a remote project is listed", |cx| {
        workspace
            .read(cx)
            .sessions
            .projects()
            .iter()
            .any(|project| project.env.as_deref() == Some("mock-remote"))
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let (draft, tab, count, target, machine_name) = workspace.read_with(cx, |workspace, _| {
        (
            workspace.new_session_draft().expect("draft").clone(),
            workspace.decks.active_id().expect("draft tab").to_owned(),
            workspace.decks.tabs().len(),
            workspace
                .sessions
                .projects()
                .iter()
                .find(|project| project.env.as_deref() == Some("mock-remote"))
                .expect("remote project")
                .cwd
                .clone(),
            workspace
                .machine_rows
                .iter()
                .find(|machine| machine.environment_id == "mock-remote")
                .expect("remote machine")
                .name
                .clone(),
        )
    });
    until(cx, "the draft loads", |cx| draft.read(cx).start().is_some());
    let start = DraftStart {
        objectives: vec!["Keep the launch objective".into()],
        operator: true,
    };
    let composer = draft.read_with(cx, |draft, _| draft.composer().clone());
    let choice = draft.read_with(cx, |draft, _| draft.start().expect("start").choice.clone());
    let input = if selected_mode {
        "Keep this question"
    } else {
        "/draft Keep this question"
    };
    composer.update(cx, |composer, cx| {
        composer.restore_draft_start(start.clone(), cx);
        composer.set_text(input, cx);
        cx.emit(crate::composer::ComposerEvent::DraftStart(
            choice.clone(),
            RuntimeMode::FullAccess,
        ));
    });
    assert_eq!(
        composer.read_with(cx, |composer, _| composer.draft_start()),
        start
    );
    if selected_mode {
        press_debug(cx, "composer-plus");
        crate::settings::view::control_tests::click_role(cx, "MenuItem", "Draft");
    }
    assert!(composer.read_with(cx, |composer, cx| composer.draft_active(cx)));
    let creates = fixture.calls("sessions.create").len();
    if machine_picker {
        press_debug(cx, "composer-machine");
        click(cx, &machine_name);
    } else {
        press_debug(cx, "project-picker");
        crate::settings::view::control_tests::click_role(
            cx,
            "MenuItem",
            target.rsplit('/').next().expect("remote project label"),
        );
    }
    let moved = workspace.read_with(cx, |workspace, _| {
        assert_eq!(workspace.decks.active_id(), Some(tab.as_str()));
        assert_eq!(workspace.decks.tabs().len(), count);
        workspace
            .new_session_draft()
            .expect("retargeted draft")
            .clone()
    });
    until(cx, "the remote draft loads", |cx| {
        moved.read(cx).start().is_some()
    });
    moved.read_with(cx, |draft, cx| {
        assert_eq!(draft.cwd(), target);
        let composer = draft.composer().read(cx);
        assert!(
            composer.draft_active(cx),
            "Draft mode survives changing the new chat's machine"
        );
        assert_eq!(
            composer.draft_start(),
            start,
            "launch intent survives switching the new chat's machine"
        );
        assert_eq!(composer.draft(cx).expect("draft").text, input);
        let launch = draft.start().expect("loaded launch settings");
        assert_eq!(launch.access, RuntimeMode::FullAccess);
        assert_eq!(launch.choice.harness, choice.harness);
        assert_eq!(launch.choice.model, choice.model);
        assert_eq!(launch.choice.model_settings, choice.model_settings);
    });
    if !selected_mode {
        let composer = moved.read_with(cx, |draft, _| draft.composer().clone());
        composer.update_in(cx, |composer, window, cx| {
            window.focus(&composer.focus_handle(cx), cx);
        });
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("Keep this question");
        assert!(
            !composer.read_with(cx, |composer, cx| composer.draft_active(cx)),
            "removing the typed command leaves Draft mode off"
        );
    }
    assert_eq!(fixture.calls("sessions.create").len(), creates);
}
