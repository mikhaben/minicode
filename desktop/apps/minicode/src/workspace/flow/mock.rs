#[cfg(target_os = "macos")]
mod archive_buttons;
mod archive_unsaved;
mod close_unsaved;
mod composer_bar;
mod conversation;
mod delivery;
mod draft_scope;
mod editor_files;
mod folders;
mod fork;
mod home_draft;
mod inbox;
mod inbox_activity;
mod inbox_mute;
mod inbox_sessions;
mod journeys;
mod journeys_agents;
mod journeys_composer;
mod journeys_continued;
mod journeys_deck;
mod journeys_escape;
mod journeys_faults;
mod journeys_inbox_pick;
mod journeys_keys;
mod journeys_offline;
mod journeys_placement;
mod journeys_projects;
mod journeys_remote;
mod journeys_tab_menus;
mod journeys_uncertain;
mod journeys_views;
mod link_drop;
mod machine_rail;
mod mention_clicks;
mod mention_grants;
mod pr_activity;
mod project_models;
mod projects_final;
mod question_files;
mod queue_drag;
mod rail_click_focus;
mod rail_clicks;
mod redraws;
mod reminders;
mod reopen;
mod reservations;
mod run_sessions;
mod search_open;
mod seen;
mod selection_actions;
#[cfg(test)]
mod shared_controls;
mod shell_routing;
mod tabs;
mod titlebar_drag;
mod usage_popover;
mod workspace_selection;

use minicode_connection::link::ConnectInfo;
use minicode_connection::loopback_port;

use super::*;
use crate::support::proxy::Proxy;
use crate::support::serve;

#[gpui::test]
fn a_new_terminal_answers_echo_through_the_daemon_and_keeps_its_binding(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let session = flow.first_idle();
    flow.open(&session);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_terminal(None, window, cx)
    });
    flow.until("the new shell prints its banner", |workspace, cx| {
        dock_text(workspace, cx)?
            .contains("Minicode mock shell")
            .then_some(())
    });
    let pane = flow.workspace.read_with(flow.cx, |workspace, cx| {
        let terminals = workspace.terminals().read(cx);
        let dock = terminals.dock().expect("the dock is open");
        terminals
            .pane(&dock.pane.active_file_id)
            .expect("the active terminal")
            .clone()
    });
    pane.update(flow.cx, |pane, cx| pane.write(b"echo ok\r", cx));
    flow.until("echo answers ok on its own line", |workspace, cx| {
        dock_text(workspace, cx)?
            .lines()
            .any(|line| line.trim_end() == "ok")
            .then_some(())
    });
    flow.until(
        "the dock tab keeps the backend terminal",
        |workspace, cx| {
            let terminals = workspace.terminals().read(cx);
            let dock = terminals.dock()?;
            dock.pane.files[0].backend_terminal.as_ref().map(|_| ())
        },
    );
}

#[gpui::test]
fn the_history_tab_opens_commits_and_mounts_each_review_tabs_diff(cx: &mut TestAppContext) {
    use crate::rail::Sidebar;
    use minicode_app_client::rules::git_rules::working_tree::DiffSide;
    use minicode_connection::minicode_protocol::git::GitCommit;
    use minicode_source_control::changes::ChangesEvent;
    use minicode_source_control::history::HistoryEvent;
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let session = flow.first_idle();
    flow.open(&session);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.show_sidebar(Sidebar::History, window, cx)
    });
    let (root, panel, graph) = flow.workspace.read_with(flow.cx, |workspace, cx| {
        let changes = workspace.changes.as_ref().expect("the History tab");
        (
            workspace.tree_root(cx).expect("the session's project"),
            changes.view.clone(),
            changes.graph.clone(),
        )
    });
    let seeded = flow.until("the graph lists the demo history", |_, cx| {
        graph.read(cx).rows().first().map(|row| row.commit.clone())
    });

    graph.update(flow.cx, |_, cx| {
        cx.emit(HistoryEvent::OpenCommit {
            commit: seeded.clone(),
            pin: true,
        })
    });
    let active_commit = |workspace: &Workspace| {
        workspace
            .decks
            .active_file()
            .and_then(|file| file.commit.clone())
            .map(|commit| commit.sha)
    };
    assert_eq!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| active_commit(workspace)),
        Some(seeded.sha.clone()),
        "a graph row opens its commit as a tab"
    );
    assert_eq!(
        flow.workspace.read_with(flow.cx, |workspace, _| {
            workspace.decks.active_file().map(|file| file.cwd.clone())
        }),
        Some(root),
        "the commit tab belongs to the History tab's project"
    );
    let commit_diff = |workspace: &Workspace| {
        let file = workspace.decks.active_file()?;
        match workspace.reviews.get(&file.id)? {
            crate::workspace::Review::Commit { diff, .. } => Some(diff.clone()),
            crate::workspace::Review::Working { .. } => None,
        }
    };
    let loaded = flow.until("the commit's file diffs load", |workspace, cx| {
        let diff = commit_diff(workspace)?;
        let diff = diff.read(cx);
        let files = diff.files()?;
        files
            .iter()
            .all(|file| diff.loaded(&file.relative).is_some())
            .then(|| {
                files
                    .iter()
                    .filter_map(|file| diff.loaded(&file.relative)?.unified.clone())
                    .map(|unified| unified.additions + unified.deletions)
                    .sum::<u64>()
            })
    });
    assert!(loaded > 0, "the commit shows its changed lines");

    let unknown = GitCommit {
        sha: "0123456789abcdef0123456789abcdef01234567".into(),
        short_sha: "0123456".into(),
        ..seeded.clone()
    };
    graph.update(flow.cx, |_, cx| {
        cx.emit(HistoryEvent::OpenCommit {
            commit: unknown,
            pin: true,
        })
    });
    let missing = flow.until("an unknown commit fails to load", |workspace, cx| {
        commit_diff(workspace)?.read(cx).error().map(str::to_owned)
    });
    assert!(missing.contains("not found"), "{missing}");

    panel.update(flow.cx, |_, cx| {
        cx.emit(ChangesEvent::OpenAllChanges(DiffSide::Unstaged))
    });
    let focus = flow.workspace.read_with(flow.cx, |workspace, _| {
        let file = workspace.decks.active_file().expect("a changes tab");
        match workspace.reviews.get(&file.id) {
            Some(crate::workspace::Review::Working { focus, .. }) => Some(focus.clone()),
            _ => None,
        }
    });
    assert_eq!(
        focus,
        Some((None, Some(DiffSide::Unstaged))),
        "the changes tab mounts the working-tree diff"
    );
    assert_eq!(
        flow.workspace
            .read_with(flow.cx, |workspace, _| active_commit(workspace)),
        None
    );
}

#[gpui::test]
fn the_composers_model_picker_sets_effort_and_switches_model_on_the_session(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let idle = flow.first_idle();
    flow.open(&idle);
    let press = |flow: &mut Flow, selector: &'static str| {
        let started = Instant::now();
        let bounds = loop {
            flow.cx.run_until_parked();
            if let Some(bounds) = flow.cx.debug_bounds(selector) {
                break bounds;
            }
            assert!(started.elapsed() < WAIT, "{selector} is not drawn");
            std::thread::sleep(POLL);
        };
        flow.cx
            .simulate_click(bounds.center(), gpui::Modifiers::none());
        flow.cx.run_until_parked();
    };
    flow.until("the session runs Claude Opus", |workspace, cx| {
        (live_value(workspace, cx)?.session.model == "claude:opus-5-5").then_some(())
    });
    flow.until(
        "the composer's picker knows the session's model",
        |workspace, cx| {
            let composer = open_view(workspace).read(cx).composer().read(cx);
            let picker = composer.model_picker()?.read(cx);
            (!picker.current(cx).settings.is_empty()).then_some(())
        },
    );
    flow.cx.simulate_click(
        gpui::point(gpui::px(1200.), gpui::px(200.)),
        gpui::Modifiers::none(),
    );
    flow.cx.run_until_parked();
    press(&mut flow, "composer-model");
    let rail = flow
        .cx
        .debug_bounds("composer-effort-rail")
        .expect("the card's effort rail");
    flow.cx.simulate_click(
        gpui::point(rail.left() + gpui::px(16.), rail.center().y),
        gpui::Modifiers::none(),
    );
    flow.cx.run_until_parked();
    flow.until("the session takes the low effort", |workspace, cx| {
        let session = &live_value(workspace, cx)?.session;
        (session.model_settings.get("effort").map(String::as_str) == Some("low")).then_some(())
    });
    assert!(
        flow.cx.debug_bounds("composer-model-card").is_some(),
        "the card stays open while the effort changes"
    );
    press(&mut flow, "composer-card-model");
    press(&mut flow, "model-tab-codex");
    press(&mut flow, "model-row-codex:gpt-5.4");
    flow.until("the session runs Codex GPT-5.4", |workspace, cx| {
        let session = &live_value(workspace, cx)?.session;
        (session.harness.as_str() == "codex" && session.model == "codex:gpt-5.4").then_some(())
    });
    assert!(flow.cx.debug_bounds("model-flyout").is_none());
    let recents = flow
        .workspace
        .read_with(flow.cx, |workspace, _| workspace.settings.recent_models());
    assert_eq!(
        recents.first().map(|choice| choice.model.as_str()),
        Some("codex:gpt-5.4")
    );
}

#[gpui::test]
fn a_new_project_is_added_and_opens_a_draft_session_in_it(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let session = flow.first_idle();
    flow.open(&session);
    let root = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.tree_root(cx).expect("the session's project")
    });
    let folder = format!("{root}/src");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.add_projects(vec![folder.clone()], None, window, cx)
    });
    let cwd = flow.until("a draft opens in the added project", |workspace, cx| {
        Some(workspace.new_session_draft()?.read(cx).cwd().to_owned())
    });
    assert_eq!(cwd, folder);
    flow.until("the project list has it", |workspace, _| {
        workspace
            .sessions
            .projects()
            .iter()
            .any(|project| project.cwd == folder)
            .then_some(())
    });
}

#[gpui::test]
fn the_drafts_project_picker_moves_it_to_another_or_a_newly_added_project(cx: &mut TestAppContext) {
    use crate::project_picker::ProjectPickerEvent;
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let session = flow.first_idle();
    flow.open(&session);
    let (root, other) = flow.workspace.read_with(flow.cx, |workspace, cx| {
        let root = workspace.tree_root(cx).expect("the session's project");
        let other = workspace
            .sessions
            .projects()
            .iter()
            .find(|project| project.env.is_none() && project.cwd != root)
            .map(|project| project.cwd.clone())
            .expect("a second local project");
        (root, other)
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    let (draft, shell) = flow.workspace.read_with(flow.cx, |workspace, _| {
        (
            workspace.new_session_draft().cloned().expect("a draft"),
            workspace
                .decks
                .active_session()
                .expect("its tab")
                .to_owned(),
        )
    });
    let picker = draft.read_with(flow.cx, |draft, _| draft.picker().clone());
    picker.update(flow.cx, |_, cx| {
        cx.emit(ProjectPickerEvent::Selected(other.clone()))
    });
    assert_eq!(
        draft.read_with(flow.cx, |draft, _| draft.cwd().to_owned()),
        other
    );
    flow.until("the moved draft loads its defaults", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });

    let folder = format!("{root}/src");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.add_projects(vec![folder.clone()], Some(shell.clone()), window, cx)
    });
    flow.until("the added project takes over the draft", |_, cx| {
        (draft.read(cx).cwd() == folder).then_some(())
    });
    assert_eq!(
        flow.workspace.read_with(flow.cx, |workspace, _| (
            workspace.decks.active_session().map(str::to_owned),
            workspace.new_sessions.len()
        )),
        (Some(shell), 1),
        "the same draft tab moved; no second draft opened"
    );
}

#[gpui::test]
fn a_text_tab_edits_saves_and_sends_its_selection_to_the_session(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::workspace::{
        FileParams, FilesReadText, FilesWriteText, WriteTextParams,
    };
    use minicode_editor::{EditKind, Selection};
    use minicode_files::editor_pane::EditorPaneEvent;
    use minicode_files::saver::SaveStatus;
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let session = flow.first_idle();
    flow.open(&session);
    let root = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.tree_root(cx).expect("the session's project")
    });
    let path = format!("{root}/notes.md");
    flow.call::<FilesWriteText>(WriteTextParams {
        path: path.clone(),
        content: "first\r\n".into(),
        expected: None,
    });
    let opened = path.clone();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &minicode_files::tree::TreeEvent::Open {
                path: opened,
                pin: true,
            },
            window,
            cx,
        )
    });
    let (file_id, pane) = flow.until("the editor opens the file", |workspace, cx| {
        let file = workspace.decks.active_file()?;
        let (pane, _) = workspace.editors.get(&file.id)?;
        pane.read(cx).editor()?;
        Some((file.id.clone(), pane.clone()))
    });
    let editor = pane.read_with(flow.cx, |pane, _| pane.editor().cloned().expect("ready"));
    assert_eq!(
        editor.read_with(flow.cx, |editor, _| editor.model().text()),
        "first\n"
    );
    editor.update(flow.cx, |editor, cx| {
        editor.update_model(cx, |model| {
            let end = model.len();
            model.edit(
                vec![(end..end, "second\n".to_owned())],
                Selection::new(end + 7, end + 7),
                EditKind::Input,
            )
        })
    });
    flow.until("the tab is dirty", |workspace, cx| {
        workspace.file_dirty(&file_id, cx).then_some(())
    });
    let saver = pane.read_with(flow.cx, |pane, _| pane.saver().cloned().expect("ready"));
    saver.update(flow.cx, |saver, cx| saver.save(false, cx));
    flow.until("the save lands and the tab is clean", |workspace, cx| {
        (saver.read(cx).status() == &SaveStatus::Saved && !workspace.file_dirty(&file_id, cx))
            .then_some(())
    });
    let disk = flow.call::<FilesReadText>(FileParams { path: path.clone() });
    assert_eq!(
        disk.content, "first\r\nsecond\r\n",
        "the file keeps its CRLF endings"
    );

    let session_tab = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .decks
            .tabs()
            .iter()
            .find(|tab| tab.content_id == session)
            .map(|tab| tab.id.clone())
            .expect("the session's tab")
    });
    let file_tab = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .decks
            .active_id()
            .map(str::to_owned)
            .expect("the file tab")
    });
    assert_ne!(session_tab, file_tab);
    pane.update(flow.cx, |_, cx| {
        cx.emit(EditorPaneEvent::ToChat("@notes.md line 2".into()))
    });
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert_eq!(workspace.decks.active_session(), Some(session.as_str()));
    });
    let text = flow.view().read_with(flow.cx, |view, cx| {
        view.composer()
            .read(cx)
            .draft(cx)
            .map(|draft| draft.text)
            .unwrap_or_default()
    });
    assert!(text.ends_with("@notes.md line 2\n\n"), "{text:?}");
}

#[gpui::test]
fn a_found_message_is_revealed_by_its_block_and_an_unloaded_one_waits(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.open("session-rich");
    let view = flow.view();
    let (user_block, agent_block) = flow.until("the turns load", |_, cx| {
        let turns = view.read(cx).transcript().turns();
        let user = turns.iter().find_map(|turn| match turn {
            Turn::User(user) => Some(user.block.id.clone()),
            Turn::Agent(_) => None,
        })?;
        let agent = turns.iter().find_map(|turn| match turn {
            Turn::Agent(agent) => agent.blocks.last().map(|block| block.id().to_owned()),
            Turn::User(_) => None,
        })?;
        Some((user, agent))
    });
    for block in [&user_block, &agent_block] {
        view.update(flow.cx, |view, cx| view.reveal_block(block, cx));
        let pending = view.read_with(flow.cx, |view, _| {
            view.transcript().pending_reveal().map(str::to_owned)
        });
        assert_eq!(pending, None, "{block} is in a loaded turn");
        assert!(
            conversation::revealed_in_view(&mut flow, &view, block),
            "{block} is in the feed's viewport after a layout"
        );
    }
    view.update(flow.cx, |view, cx| view.reveal_block("block-later", cx));
    let pending = view.read_with(flow.cx, |view, _| {
        view.transcript().pending_reveal().map(str::to_owned)
    });
    assert_eq!(pending.as_deref(), Some("block-later"));
}

#[gpui::test]
fn the_demo_remote_machine_lists_opens_and_folds_through_its_bridge(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let remote_prefix = format!("remote://{MOCK_REMOTE}/");
    let (remote_row, twin) = flow.until(
        "the remote machine's sessions are listed",
        |workspace, _| {
            let remote = workspace
                .sessions
                .rows()
                .find(|row| row.cwd.starts_with(&remote_prefix))?;
            let (env, raw) = unscoped(&remote.id);
            assert_eq!(env.as_deref(), Some(MOCK_REMOTE));
            let twin = workspace.sessions.rows().any(|row| row.id == raw);
            Some((remote.id.clone(), twin))
        },
    );
    assert!(
        twin,
        "a remote session whose id a local one shares is listed twice"
    );
    let label = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.scope_trigger(cx).map(|trigger| trigger.label)
    });
    assert_eq!(label.as_deref(), Some("All machines"));
    let listed_on = |flow: &mut Flow<'_>, scope: MachineScope| {
        flow.workspace.update(flow.cx, |workspace, cx| {
            workspace.pick_scope(scope, cx);
            let mut ids = workspace
                .rail_items
                .iter()
                .filter_map(|item| match &item.item {
                    Item::Session(card) => Some(unscoped(&card.id).0),
                    _ => None,
                });
            let first = ids.next().expect("the scope lists sessions");
            (first.clone(), ids.all(|env| env == first))
        })
    };
    assert_eq!(
        listed_on(&mut flow, MachineScope::One(Some(MOCK_REMOTE.into()))),
        (Some(MOCK_REMOTE.to_owned()), true)
    );
    let saved = |flow: &Flow<'_>| {
        let text = std::fs::read_to_string(flow.data.path().join(device::FILE))
            .expect("the scope is saved under the data root");
        let values: HashMap<String, String> =
            serde_json::from_str(&text).expect("device settings are JSON");
        values.get(device::NAVIGATOR_MACHINE).cloned()
    };
    assert_eq!(saved(&flow).as_deref(), Some(MOCK_REMOTE));
    let ticked = |flow: &mut Flow<'_>| {
        flow.workspace.update_in(flow.cx, |workspace, window, cx| {
            workspace.toggle_scope_menu(window, cx)
        });
        flow.cx.run_until_parked();
        flow.cx.update(|window, _| window.refresh());
        flow.cx.run_until_parked();
        let shown = [
            ("machine-scope-menu-item-1-check", "All machines"),
            ("machine-scope-menu-item-2-check", "this Mac"),
            ("machine-scope-menu-item-3-check", MOCK_REMOTE),
        ]
        .into_iter()
        .filter(|(check, _)| flow.cx.debug_bounds(check).is_some())
        .map(|(_, row)| row)
        .collect::<Vec<_>>();
        let badge = flow
            .cx
            .debug_bounds("machine-scope-menu-item-2-badge")
            .is_some();
        flow.workspace.update_in(flow.cx, |workspace, window, cx| {
            workspace.toggle_scope_menu(window, cx)
        });
        (shown, badge)
    };
    assert_eq!(ticked(&mut flow), (vec![MOCK_REMOTE], true));
    assert_eq!(listed_on(&mut flow, MachineScope::One(None)), (None, true));
    assert_eq!(saved(&flow).as_deref(), Some("mock-local"));
    assert_eq!(ticked(&mut flow), (vec!["this Mac"], true));
    assert!(
        !listed_on(&mut flow, MachineScope::All).1,
        "every machine shows both machines' sessions"
    );

    flow.open(&remote_row);
    let key = flow.view().read_with(flow.cx, |view, _| view.key().clone());
    assert_eq!(key.environment_id, MOCK_REMOTE);
    assert_eq!(key.session_id, unscoped(&remote_row).1);
    let env_field = format!("\"env\":\"{MOCK_REMOTE}\"");
    flow.until_sent_with("\"session\"", &[&env_field, &key.session_id]);

    let (key, place, project_id) = flow.folder_header_on(&remote_prefix, REVIEW);
    assert!(project_id.starts_with('['), "{project_id}");
    flow.workspace
        .update(flow.cx, |workspace, cx| workspace.toggle_section(&key, cx));
    let raw_project = format!("\"projectId\":\"{}\"", unscoped(&project_id).1);
    flow.until_sent_with(
        "\"folders.upsert\"",
        &[&env_field, &raw_project, "\"collapsed\":true"],
    );
    let folded = flow.daemon_folders(&project_id);
    assert!(
        folded
            .iter()
            .any(|folder| folder.id == REVIEW && folder.collapsed)
    );
    let local = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .sessions
            .projects()
            .iter()
            .filter(|project| project.env.is_none())
            .flat_map(|project| &project.folders)
            .any(|folder| folder.id == REVIEW && folder.collapsed)
    });
    assert!(
        !local,
        "folding the remote folder left this machine's Review open"
    );
    assert!(place.starts_with(&remote_prefix));
    assert_eq!(flow.problems(), Vec::<String>::new());
}

#[gpui::test]
fn a_project_added_in_a_folder_browsed_on_the_remote_machine_lists_under_it(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.until("the remote machine is bridged", |workspace, _| {
        workspace.remotes.contains_key(MOCK_REMOTE).then_some(())
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_remote_project(window, cx)
    });
    let dialog = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .remote_project
            .as_ref()
            .expect("the dialog is open")
            .0
            .clone()
    });
    let home = flow.until("the remote home folder is listed", |_, cx| {
        let dialog = dialog.read(cx);
        let directory = dialog.directory.as_ref()?;
        Some((
            dialog.path.read(cx).text().to_owned(),
            directory.folders.clone(),
        ))
    });
    let env_field = format!("\"env\":\"{MOCK_REMOTE}\"");
    flow.until_sent_with("\"files.listDir\"", &[&env_field, &home.0]);
    let folder = home
        .1
        .first()
        .expect("the remote home has a folder")
        .path
        .clone();

    dialog.update(flow.cx, |dialog, cx| {
        dialog.browse(Some(folder.clone()), cx)
    });
    flow.until("the browsed folder fills the path", |_, cx| {
        let dialog = dialog.read(cx);
        (dialog.directory.is_some() && dialog.path.read(cx).text() == folder).then_some(())
    });
    dialog.update(flow.cx, |dialog, cx| dialog.open(cx));
    let cwd = format!("\"cwd\":\"{folder}\"");
    flow.until_sent_with("\"projects.add\"", &[&env_field, &cwd]);
    let listed = format!("remote://{MOCK_REMOTE}{folder}");
    flow.until(
        "the added project lists under the remote machine",
        |workspace, _| {
            workspace.remote_project.is_none().then_some(())?;
            workspace
                .sessions
                .projects()
                .iter()
                .any(|project| project.env.as_deref() == Some(MOCK_REMOTE) && project.cwd == listed)
                .then_some(())
        },
    );
    assert_eq!(flow.problems(), Vec::<String>::new());
}

#[gpui::test]
fn picking_a_rail_project_narrows_the_list_and_archiving_one_drops_it_on_the_daemon(
    cx: &mut TestAppContext,
) {
    crate::workspace::narrow::tests::explorer_layout(cx);
    use minicode_app_client::rules::navigator::SessionSort;
    use minicode_app_client::rules::paths::path_key;

    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.set_session_sort(SessionSort::Project, cx)
    });
    let projects = flow.until("two local projects in the rail", |workspace, cx| {
        let model = workspace.rail_model(cx);
        let paths = model
            .projects
            .iter()
            .chain(model.groups.iter().flat_map(|group| &group.projects))
            .filter(|project| !project.path.starts_with("remote://"))
            .map(|project| project.path.clone())
            .collect::<Vec<_>>();
        (paths.len() >= 2).then_some(paths)
    });
    let (kept, archived) = (projects[0].clone(), projects[1].clone());
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.navigate_project(Some(&kept), window, cx)
    });
    flow.until(
        "only the picked project's sessions are listed",
        |workspace, _| {
            let ids = workspace
                .rail_items
                .iter()
                .filter_map(|item| match &item.item {
                    Item::Session(card) => Some(card.id.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>();
            (!ids.is_empty()
                && ids.iter().all(|id| {
                    workspace.sessions.projects().iter().any(|project| {
                        path_key(&project.cwd) == path_key(&kept)
                            && project.rows.iter().any(|row| row.id == *id)
                    })
                }))
            .then_some(())
        },
    );
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.archive_project(&archived, window, cx)
    });
    flow.until_sent_with("\"projects.update\"", &["\"archived\":true"]);
    flow.until("the archived project leaves the rail", |workspace, cx| {
        let model = workspace.rail_model(cx);
        (!model
            .projects
            .iter()
            .chain(model.groups.iter().flat_map(|group| &group.projects))
            .any(|project| project.path == archived))
        .then_some(())
    });
    assert_eq!(flow.problems(), Vec::<String>::new());
}

const MOCK_REMOTE: &str = "mock-remote";
const REVIEW: &str = "folder-review";
const ACTIVE: &str = "folder-active";

#[gpui::test]
fn the_first_flow_lists_sends_answers_stops_and_retries_an_uncertain_send(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let control = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
    let proxy = runtime.block_on(Proxy::start(loopback_port(&server.url).expect("mock port")));
    let source = Arc::new(ConnectInfo {
        url: proxy.url(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.workspace.update(flow.cx, |workspace, _| {
        workspace
            .settings
            .set(device::FOLLOW_UP, "queue")
            .expect("the follow-up is saved")
    });
    let session = flow.first_idle();
    flow.open(&session);
    flow.until_action("an idle session offers Send", ComposerPrimaryAction::Send);
    let models_ready = |workspace: &Workspace, cx: &App| {
        (open_view(workspace)
            .read(cx)
            .composer()
            .read(cx)
            .models_phase(cx)
            == Some(minicode_app_client::rules::models::CatalogPhase::Ready))
        .then_some(())
    };
    flow.until("the session's model catalog is ready", models_ready);

    flow.send("Make the focused change");
    let approval = flow.approval();
    flow.until_action("a running turn offers Stop", ComposerPrimaryAction::Stop);
    flow.allow(approval);
    flow.until("the turn settles after the approval", |workspace, cx| {
        let value = live_value(workspace, cx)?;
        (value.status == SessionStatus::Idle
            && open_view(workspace).read(cx).live().requests().is_empty()
            && assistant_texts(value)
                .iter()
                .any(|text| text == "The focused change is complete."))
        .then_some(())
    });
    flow.until_action(
        "the settled session offers Send",
        ComposerPrimaryAction::Send,
    );

    flow.send("Start another change");
    flow.until_action("the second turn offers Stop", ComposerPrimaryAction::Stop);
    flow.send("Wait for the turn");
    flow.until_sent_as("sessions.queue", "Wait for the turn");
    flow.send_with("Join the running turn", true);
    flow.until_sent_as("sessions.steer", "Join the running turn");
    flow.stop();
    flow.until("Stop ends the turn", |workspace, cx| {
        let value = live_value(workspace, cx)?;
        (value.status == SessionStatus::Idle
            && primary(workspace, cx) == ComposerPrimaryAction::Send)
            .then_some(())
    });

    flow.until(
        "the model catalog is ready before the uncertain send",
        models_ready,
    );
    control.send(serde_json::json!({
        "action": "hold", "method": "sessions.send", "match": { "text": "Did this arrive?" }
    }));
    flow.send("Did this arrive?");
    flow.until_sent("Did this arrive?", 1);
    runtime.block_on(proxy.sever());
    let local = flow.uncertain();
    flow.until("the connection reopens", |workspace, _| {
        workspace.link_open().then_some(())
    });
    flow.view().update(flow.cx, |view, cx| {
        assert!(
            view.outgoing().iter().any(|item| {
                item.local == local && matches!(item.delivery, Delivery::Uncertain { .. })
            }),
            "the held send stays uncertain through reconnection"
        );
        view.retry(local, cx);
    });
    flow.until_sent("Did this arrive?", 2);
    let attempts: Vec<serde_json::Value> = flow
        .sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
        .filter(|frame| {
            frame["method"] == "sessions.send" && frame["params"]["text"] == "Did this arrive?"
        })
        .collect();
    assert_eq!(attempts.len(), 2, "the uncertain send is actually retried");
    assert!(attempts[0]["commandId"].as_str().is_some());
    assert_eq!(attempts[0]["commandId"], attempts[1]["commandId"]);
    assert_eq!(attempts[0]["params"], attempts[1]["params"]);
    control.send(serde_json::json!({ "action": "release", "method": "sessions.send" }));
    flow.until(
        "the retried message is in the session once",
        |workspace, cx| {
            let value = live_value(workspace, cx)?;
            (open_view(workspace).read(cx).outgoing().is_empty()
                && user_texts(value)
                    .iter()
                    .filter(|text| *text == "Did this arrive?")
                    .count()
                    == 1)
                .then_some(())
        },
    );
    assert_eq!(flow.problems(), Vec::<String>::new());
}
