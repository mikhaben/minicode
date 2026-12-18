use super::journeys::{SAVED, demo_flow, project_of, restored};
use super::journeys::{click, until_drawn};
use super::*;
use crate::composer::ComposerEvent;
use crate::scope::host_path;
use crate::workspace::Restore;
use minicode_connection::minicode_protocol::sessions::{RuntimeMode, SessionsCreate};

#[gpui::test]
fn undoing_the_first_send_after_retarget_returns_the_draft_to_its_current_project(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::{ProjectsAdd, ProjectsOpenParams};
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let first = flow.call::<ProjectsAdd>(ProjectsOpenParams {
        cwd: "/work/hold-one".into(),
        app: None,
    });
    let target = flow.call::<ProjectsAdd>(ProjectsOpenParams {
        cwd: "/work/hold-two".into(),
        app: None,
    });
    flow.until("both hold projects arrive", |workspace, _| {
        workspace
            .sessions
            .projects()
            .iter()
            .any(|p| p.cwd == target.cwd)
            .then_some(())
    });
    let draft = flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace
            .open_draft(None, Some(&first.id), first.cwd.clone(), None, window, cx)
            .expect("first draft")
    });
    flow.until("first model choice", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.select_project(&target.cwd, window, cx)
    });
    let draft = flow.until("retargeted draft loads", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        (draft.read(cx).cwd() == target.cwd && draft.read(cx).start().is_some())
            .then(|| draft.clone())
    });
    draft.update(flow.cx, |draft, _| draft.set_undo_ms(Some(2500)));
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update(flow.cx, |composer, cx| {
        composer.type_and_send("Undo in the selected project", false, cx)
    });
    until_drawn(&mut flow, "composer-undo");
    click(&mut flow, "composer-undo");
    let composer = flow.until("Undo restores the retargeted project", |workspace, cx| {
        let draft = workspace.new_session_draft()?.read(cx);
        (draft.cwd() == target.cwd).then(|| draft.composer().clone())
    });
    assert_eq!(
        composer.read_with(flow.cx, |composer, cx| composer
            .draft(cx)
            .expect("restored draft")
            .text),
        "Undo in the selected project"
    );
}

#[gpui::test]
fn a_home_draft_selects_a_remote_project_through_its_platforms_project_menu(
    cx: &mut TestAppContext,
) {
    remote_project_pick(cx, cfg!(target_os = "macos"));
}

#[gpui::test]
fn the_plain_heading_follows_remote_projects_and_the_saved_pin_order(cx: &mut TestAppContext) {
    remote_project_pick(cx, true);
}

fn remote_project_pick(cx: &mut TestAppContext, heading: bool) {
    crate::workspace::narrow::tests::explorer_layout(cx);
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let (path, name) = flow.until("remote choices arrive", |workspace, _| {
        let project = workspace
            .sessions
            .projects()
            .iter()
            .find(|p| p.env.as_deref() == Some("mock-remote"))?;
        let machine = workspace
            .machine_rows
            .iter()
            .find(|m| m.environment_id == "mock-remote")?;
        Some((project.cwd.clone(), machine.name.clone()))
    });
    let draft = flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.projects.pinned = vec![path.clone()];
        let draft = workspace
            .open_draft(None, None, "~".into(), None, window, cx)
            .expect("home draft");
        workspace.layout.rail_open = false;
        cx.notify();
        draft
    });
    flow.until("home choice loads", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    draft
        .read_with(flow.cx, |draft, _| draft.composer().clone())
        .update(flow.cx, |composer, cx| {
            composer.set_text("Move this draft to the remote project", cx)
        });
    if heading {
        click(&mut flow, "project-picker");
        let mark: &'static str = format!("project-menu-mark-{path}").leak();
        assert!(
            flow.cx.debug_bounds(mark).is_some(),
            "the plain heading offers the same remote projects as React's rail choices"
        );
        click(&mut flow, "project-picker-menu-item-0");
    } else {
        click(&mut flow, "projectless-picker");
        click(&mut flow, "projectless-menu-item-4");
    }
    let fresh = flow.until("selected project loads", |workspace, cx| {
        let draft = workspace.new_session_draft()?;
        (draft.read(cx).cwd() == path && draft.read(cx).start().is_some()).then(|| draft.clone())
    });
    let composer = fresh.read_with(flow.cx, |draft, _| draft.composer().clone());
    assert_eq!(
        composer.read_with(flow.cx, |composer, cx| composer
            .draft(cx)
            .expect("moved text")
            .text),
        "Move this draft to the remote project"
    );
    flow.cx.simulate_a11y_activation();
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    let controls = flow
        .cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("reader tree")
        .controls();
    assert!(
        controls
            .iter()
            .any(|control| control.name == format!("Machine: {name}")),
        "selecting a remote project changes the draft's machine"
    );
    composer.update(flow.cx, |composer, cx| {
        composer.type_and_send("Send from the selected remote project", false, cx)
    });
    flow.until_sent_with(
        "\"method\":\"sessions.create\"",
        &["Send from the selected remote project", "mock-remote"],
    );
}

#[gpui::test]
fn the_projectless_menu_preserves_nested_actions(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    for n in 0..7 {
        flow.call::<minicode_connection::minicode_protocol::sessions::ProjectsAdd>(
            minicode_connection::minicode_protocol::sessions::ProjectsOpenParams {
                cwd: format!("/work/menu-{n}"),
                app: None,
            },
        );
    }
    flow.until("listed projects arrive", |workspace, _| {
        (workspace
            .sessions
            .projects()
            .iter()
            .filter(|p| p.cwd.starts_with("/work/menu-"))
            .count()
            == 7)
            .then_some(())
    });
    let target = flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        let target = workspace
            .sessions
            .projects()
            .iter()
            .filter(|p| p.listed)
            .nth(5)
            .expect("overflow project")
            .cwd
            .clone();
        workspace.open_draft(None, None, "~".into(), None, window, cx);
        workspace.layout.rail_open = false;
        cx.notify();
        target
    });
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    click(&mut flow, "projectless-picker");
    let root = "projectless-menu-item-6";
    click(&mut flow, root);
    until_drawn(&mut flow, "projectless-menu-submenu-6-items");
    click(&mut flow, "projectless-menu-submenu-6-item-0");
    flow.until("nested project is selected", |workspace, cx| {
        (workspace.new_session_draft()?.read(cx).cwd() == target).then_some(())
    });
    assert!(
        flow.cx.debug_bounds("projectless-menu-items").is_none(),
        "selection closes both menu levels"
    );
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_draft(None, None, "~".into(), None, window, cx);
        cx.notify();
    });
    click(&mut flow, "projectless-picker");
    click(&mut flow, "projectless-menu-item-8");
    flow.until_sent_with("\"method\":\"terminals.create\"", &[]);
}

#[gpui::test]
fn selecting_another_project_retargets_a_loaded_local_blank_without_deleting_its_backend(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let (project, cwd) = flow
        .workspace
        .read_with(flow.cx, |workspace, _| project_of(workspace, SAVED));
    let id = flow.call::<SessionsCreate>(serde_json::from_value(serde_json::json!({
        "projectId": project, "harness": "claude", "model": "claude:opus-5-5", "runtimeMode": "full-access"
    })).expect("blank create")).session_id;
    flow.open(&id);
    let composer = flow
        .view()
        .read_with(flow.cx, |view, _| view.composer().clone());
    composer.update(flow.cx, |composer, cx| {
        composer.set_text("Keep this unsent text", cx)
    });
    let (target, target_id, tab) = flow.workspace.read_with(flow.cx, |workspace, _| {
        let target = workspace
            .sessions
            .projects()
            .iter()
            .find(|project| project.env.is_none() && project.cwd != cwd)
            .expect("other project");
        (
            target.cwd.clone(),
            unscoped(&target.id).1,
            workspace.decks.active_id().expect("tab").to_owned(),
        )
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.select_project(&target, window, cx)
    });
    let draft = flow.workspace.read_with(flow.cx, |workspace, _| {
        assert_eq!(
            workspace.decks.active_id(),
            Some(tab.as_str()),
            "the existing draft's tab is retargeted"
        );
        workspace
            .new_session_draft()
            .cloned()
            .expect("unbound draft")
    });
    flow.until("retargeted choice loads", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    assert_eq!(
        composer.read_with(flow.cx, |composer, cx| composer
            .draft(cx)
            .expect("kept text")
            .text),
        "Keep this unsent text"
    );
    assert_eq!(
        draft.read_with(flow.cx, |draft, _| draft.start().expect("choice").access),
        RuntimeMode::FullAccess
    );
    let frames = super::journeys_deck::requests(&flow.sent, "sessions.delete");
    assert!(
        frames.is_empty(),
        "the original backend conversation is retained"
    );
    composer.update(flow.cx, |composer, cx| {
        composer.type_and_send("First in the other project", false, cx)
    });
    flow.until_sent_with(
        "\"method\":\"sessions.create\"",
        &[
            &format!("\"projectId\":\"{target_id}\""),
            "\"model\":\"claude:opus-5-5\"",
            "First in the other project",
        ],
    );
    flow.until("retargeted conversation opens", |workspace, cx| {
        let view = workspace.open.as_ref()?.read(cx);
        (view.live().value()?.project_id == target_id).then_some(())
    });
    flow.open(&id);
    assert!(
        flow.view()
            .read_with(flow.cx, |view, cx| view.draft(cx).is_none()),
        "the unsent draft moved to the new project instead of staying on the retained backend conversation too"
    );
}

#[gpui::test]
fn a_restored_remote_draft_keeps_its_shell_while_its_machine_catalog_is_delayed(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, server, runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    let remote = flow.until("remote project arrives", |workspace, _| {
        workspace
            .sessions
            .projects()
            .iter()
            .find(|p| p.env.as_deref() == Some("mock-remote"))
            .map(|p| (p.id.clone(), p.cwd.clone()))
    });
    let draft = flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace
            .start_draft(
                Some("mock-remote".into()),
                &remote.0,
                remote.1.clone(),
                None,
                window,
                cx,
            )
            .expect("remote draft")
    });
    flow.until("remote draft choice loads", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });
    let (machine, shell) = flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.persist_decks(cx).expect("saved remote shell");
        (
            workspace.machine.clone(),
            workspace.decks.active_session().expect("shell").to_owned(),
        )
    });
    let faults = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
    faults.send(serde_json::json!({"action":"hold", "topic":"machines"}));
    let data = flow.data.path().to_owned();
    flow.workspace = flow.cx.update(|window, cx| {
        window.replace_root(cx, |_, cx| {
            Workspace::new(machine, DeviceSettings::load(&data), None, None, false, cx)
        })
    });
    flow.until(
        "local restore applies before the remote machine topic",
        |workspace, _| (workspace.restore == Restore::Applied).then_some(()),
    );
    let draft = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .new_sessions
            .get(&shell)
            .map(|(draft, _)| draft.clone())
            .expect("the remote draft shell survives the delayed machine catalog")
    });
    faults.send(serde_json::json!({"action":"release", "topic":"machines"}));
    flow.until("remote route returns", |workspace, _| {
        workspace.remotes.contains_key("mock-remote").then_some(())
    });
    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update(flow.cx, |composer, cx| {
        composer.type_and_send("Resume the restored remote project", false, cx)
    });
    let host_cwd = host_path(&remote.1).1;
    flow.until_sent_with(
        "\"method\":\"projects.open\"",
        &[&format!("\"cwd\":\"{host_cwd}\""), "mock-remote"],
    );
    flow.until_sent_with(
        "\"method\":\"sessions.create\"",
        &["Resume the restored remote project", "mock-remote"],
    );
}

#[gpui::test]
fn uncreated_project_drafts_restore_from_the_existing_workspace_snapshot_without_creating_sessions(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "demo") else {
        return;
    };
    restored(&mut flow);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx);
        workspace.add_projects(
            vec!["/work/one".into(), "/work/two".into()],
            None,
            window,
            cx,
        )
    });
    flow.until("two configured drafts", |workspace, cx| {
        let ready = workspace
            .new_sessions
            .values()
            .filter(|(draft, _)| {
                draft.read(cx).cwd().starts_with("/work/") && draft.read(cx).start().is_some()
            })
            .count();
        (ready == 2).then_some(())
    });
    let draft = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace.new_session_draft().cloned().expect("draft")
    });
    let (composer, start) = draft.read_with(flow.cx, |draft, _| {
        (
            draft.composer().clone(),
            draft.start().expect("choice").clone(),
        )
    });
    composer.update(flow.cx, |_, cx| {
        cx.emit(ComposerEvent::DraftStart(
            start.choice,
            RuntimeMode::FullAccess,
        ))
    });
    let (machine, active, stubs) =
        flow.workspace.update(flow.cx, |workspace, cx| {
            workspace.persist_decks(cx).expect("snapshot saves");
            let saved = crate::workspace::snapshot::parse(
                workspace
                    .settings
                    .get(crate::workspace::snapshot::KEY)
                    .expect("snapshot"),
            )
            .expect("parsed snapshot");
            let stubs = saved
                .sessions
                .iter()
                .filter(|stub| stub.backend.is_none() && stub.cwd.starts_with("/work/"))
                .cloned()
                .collect::<Vec<_>>();
            assert_eq!(
                stubs.len(),
                2,
                "uncreated drafts are represented by existing session stubs"
            );
            assert_eq!(
                stubs
                    .iter()
                    .filter(|stub| stub.pending_model_choice)
                    .count(),
                1
            );
            assert!(
                stubs.iter().any(|stub| !stub.pending_model_choice
                    && stub.runtime_mode == RuntimeMode::FullAccess)
            );
            (workspace.machine.clone(), saved.active_tab_id, stubs)
        });
    let data = flow.data.path().to_owned();
    flow.workspace = flow.cx.update(|window, cx| {
        window.replace_root(cx, |_, cx| {
            Workspace::new(machine, DeviceSettings::load(&data), None, None, false, cx)
        })
    });
    flow.until("saved draft shells restore", |workspace, cx| {
        (workspace.decks.active_id() == Some(active.as_str())
            && stubs.iter().all(|stub| {
                workspace
                    .new_sessions
                    .get(&stub.id)
                    .is_some_and(|(draft, _)| draft.read(cx).start().is_some())
            }))
        .then_some(())
    });
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        for stub in &stubs {
            let draft = workspace
                .new_sessions
                .get(&stub.id)
                .expect("restored identity")
                .0
                .read(cx);
            assert_eq!(draft.cwd(), stub.cwd);
            let start = draft.start().expect("choice");
            if stub.pending_model_choice {
                assert!(draft.preferred_start().is_none());
                assert_eq!(start.choice.model, "claude:opus-5-5");
                assert_eq!(
                    start
                        .choice
                        .model_settings
                        .get("effort")
                        .map(String::as_str),
                    Some("high")
                );
                assert_eq!(start.access, RuntimeMode::Supervised);
            } else {
                assert_eq!(
                    (
                        &start.choice.model,
                        &start.choice.model_settings,
                        start.access
                    ),
                    (&stub.model, &stub.model_settings, stub.runtime_mode)
                );
            }
        }
    });
    assert!(
        super::journeys_deck::requests(&flow.sent, "sessions.create").is_empty(),
        "restore does not bind a draft"
    );
}
