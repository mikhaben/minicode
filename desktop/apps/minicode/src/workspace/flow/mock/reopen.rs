use super::*;
use minicode_app_client::rules::workspace_tabs::files_in_workspace_tabs;

#[gpui::test]
fn an_initial_file_stat_reconciles_a_write_after_the_editor_read(cx: &mut TestAppContext) {
    use crate::support::mock_fault::FaultControl;
    use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};
    let Some((mut flow, server, runtime)) = super::journeys::demo_flow(cx, "demo") else {
        return;
    };
    flow.open(super::journeys::SAVED);
    let root = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.tree_root(cx).expect("project")
    });
    let path = format!("{root}/stat-race.txt");
    flow.call::<FilesWriteText>(WriteTextParams {
        path: path.clone(),
        content: "first read".into(),
        expected: None,
    });
    let control = FaultControl::open(runtime.handle(), &server);
    control.send(serde_json::json!({ "action": "hold", "method": "files.stat" }));
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &minicode_files::tree::TreeEvent::Open {
                path: path.clone(),
                pin: true,
            },
            window,
            cx,
        )
    });
    let text = |workspace: &Workspace, cx: &App| {
        let file = workspace.decks.active_file()?;
        let (pane, _) = workspace.editors.get(&file.id)?;
        Some(pane.read(cx).editor()?.read(cx).model().text())
    };
    flow.until("the editor holds its first read", |workspace, cx| {
        (text(workspace, cx).as_deref() == Some("first read")).then_some(())
    });
    flow.call::<FilesWriteText>(WriteTextParams {
        path,
        content: "changed before first stat".into(),
        expected: None,
    });
    control.send(serde_json::json!({ "action": "release", "method": "files.stat" }));
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        flow.cx
            .executor()
            .advance_clock(minicode_files::saver::DISK_RELOAD_DELAY);
        flow.cx.run_until_parked();
        if flow.workspace.read_with(flow.cx, |workspace, cx| {
            text(workspace, cx).as_deref() == Some("changed before first stat")
        }) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the first stat reconciles the read/stat race"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn a_worktree_hold_refuses_a_new_file_and_release_allows_it(cx: &mut TestAppContext) {
    use crate::support::mock_fault::FaultControl;
    use minicode_connection::minicode_protocol::worktrees::{
        WorktreesCreate, WorktreesCreateParams, WorktreesRemove, WorktreesRemoveParams,
    };
    let Some((mut flow, server, runtime)) = super::journeys::demo_flow(cx, "demo") else {
        return;
    };
    flow.open(super::journeys::SAVED);
    let (project_id, _) = flow.workspace.read_with(flow.cx, |workspace, _| {
        super::journeys::project_of(workspace, super::journeys::SAVED)
    });
    let root = flow
        .call::<WorktreesCreate>(WorktreesCreateParams {
            project_id: project_id.clone(),
            branch: "mc/held-removal".into(),
            base: Some("HEAD".into()),
            existing: None,
            cwd: None,
            app: None,
        })
        .worktree
        .path;
    let control = FaultControl::open(runtime.handle(), &server);
    control.send(serde_json::json!({ "action": "hold", "method": "client.respond" }));
    let request = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace
            .machine_of(None)
            .expect("local machine")
            .request::<WorktreesRemove>(
                WorktreesRemoveParams {
                    project_id,
                    path: root.clone(),
                    force: Some(true),
                    keep_sessions: Some(true),
                    app: None,
                },
                cx,
            )
    });
    let result: Answer<_> = Arc::default();
    let answer = result.clone();
    flow.cx
        .spawn(async move |_| {
            *answer.lock().expect("removal result") = Some(request.await);
        })
        .detach();
    let sent = flow.sent.clone();
    flow.until(
        "removal holds the checkout until editor preflight answers",
        |_, _| (!super::journeys_deck::requests(&sent, "client.respond").is_empty()).then_some(()),
    );
    let path = format!("{root}/src/main.ts");
    flow.until("the reservation reaches the workspace", |workspace, _| {
        workspace.worktree_reservation(&path).map(|_| ())
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        assert!(
            workspace.worktree_held(&path, cx),
            "the published removal reservation reached the app"
        );
        workspace.tree_event(
            &minicode_files::tree::TreeEvent::Open {
                path: path.clone(),
                pin: true,
            },
            window,
            cx,
        );
        assert!(
            !files_in_workspace_tabs(workspace.decks.tabs())
                .iter()
                .any(|file| file.path == path)
        );
    });
    control.send(serde_json::json!({ "action": "release", "method": "client.respond" }));
    let removed = flow.until("worktree removal answers", |_, _| {
        result.lock().expect("removal result").take()
    });
    assert!(removed.expect("removal responds").removed);
    flow.until(
        "the reservation release reaches the workspace",
        |workspace, _| {
            workspace
                .worktree_reservation(&path)
                .is_none()
                .then_some(())
        },
    );
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        assert!(
            !workspace.worktree_held(&path, cx),
            "the release reached the app"
        );
        workspace.tree_event(
            &minicode_files::tree::TreeEvent::Open {
                path: path.clone(),
                pin: true,
            },
            window,
            cx,
        );
        assert!(
            files_in_workspace_tabs(workspace.decks.tabs())
                .iter()
                .any(|file| file.path == path)
        );
    });
}

#[gpui::test]
fn markdown_images_keep_loading_and_refusal_states_in_the_document(cx: &mut TestAppContext) {
    use crate::support::mock_fault::{FaultControl, wire_error};
    use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};
    let Some((mut flow, server, runtime)) = super::journeys::demo_flow(cx, "demo") else {
        return;
    };
    flow.open(super::journeys::SAVED);
    let root = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.tree_root(cx).expect("project")
    });
    let path = format!("{root}/image-errors.md");
    flow.call::<FilesWriteText>(WriteTextParams {
        path: path.clone(),
        content: "Before ![Logo](assets/logo.png) after".into(),
        expected: None,
    });
    let control = FaultControl::open(runtime.handle(), &server);
    control.send(serde_json::json!({ "action": "hold", "method": "files.readBytes" }));
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &minicode_files::tree::TreeEvent::Open { path, pin: true },
            window,
            cx,
        )
    });
    super::journeys::until_drawn(&mut flow, "document-image-loading");
    let sent = flow.sent.clone();
    flow.until("the pending image is being read", |_, _| {
        (!super::journeys_deck::requests(&sent, "files.readBytes").is_empty()).then_some(())
    });
    control.send(serde_json::json!({ "action": "fail", "method": "files.readBytes", "times": 1, "error": wire_error("limit_exceeded", "max_preview_bytes: 26214401 exceeds 26214400") }));
    control.send(serde_json::json!({ "action": "release", "method": "files.readBytes" }));
    super::journeys::until_drawn(&mut flow, "document-image-ready");
    let preview = flow.workspace.read_with(flow.cx, |workspace, cx| {
        let file = workspace.decks.active_file().expect("document file");
        workspace
            .editors
            .get(&file.id)
            .expect("editor pane")
            .0
            .read(cx)
            .preview()
            .expect("document preview")
            .clone()
    });
    preview.update_in(flow.cx, |preview, window, cx| preview.open_find(window, cx));
    flow.cx.simulate_input("Logo");
    flow.cx.run_until_parked();
    assert_eq!(
        preview.read_with(flow.cx, |preview, _| preview.find_label()),
        "No results",
        "a ready image's alt is not visible document text"
    );
    flow.cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-a"
    } else {
        "ctrl-a"
    });
    flow.cx.simulate_input("Before  after");
    flow.cx.run_until_parked();
    assert_eq!(
        preview.read_with(flow.cx, |preview, _| preview.find_label()),
        "1 of 1",
        "visible paragraph text remains one find run across its image"
    );
    let path = format!("{root}/image-limit.md");
    flow.call::<FilesWriteText>(WriteTextParams {
        path: path.clone(),
        content: "![Logo](assets/logo.png)".into(),
        expected: None,
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &minicode_files::tree::TreeEvent::Open { path, pin: true },
            window,
            cx,
        )
    });
    super::journeys::until_drawn(&mut flow, "document-image-failed");
}

#[gpui::test]
fn worktree_reservations_are_followed_on_local_and_remote_machines(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = super::journeys::demo_flow(cx, "demo") else {
        return;
    };
    flow.open(super::journeys::SAVED);
    let sent = flow.sent.clone();
    flow.until(
        "both machines follow worktree removal reservations",
        move |_, _| {
            let frames = sent.frames.lock().expect("wire frames");
            let subscribed = |env: Option<&str>| {
                frames
                    .iter()
                    .filter_map(|frame| serde_json::from_str::<serde_json::Value>(frame).ok())
                    .any(|frame| {
                        frame["topic"] == "worktrees.reservations" && frame["env"].as_str() == env
                    })
            };
            (subscribed(None) && subscribed(Some("mock-remote"))).then_some(())
        },
    );
}

#[gpui::test]
fn a_markdown_document_loads_its_local_image_through_the_daemon(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};
    let Some((mut flow, _server, _runtime)) = super::journeys::demo_flow(cx, "demo") else {
        return;
    };
    flow.open(super::journeys::SAVED);
    let root = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.tree_root(cx).expect("project")
    });
    let path = format!("{root}/document-images.md");
    flow.call::<FilesWriteText>(WriteTextParams {
        path: path.clone(),
        content: "<img src=\"assets/logo.png\" alt=\"Logo\" width=\"2rem\" height=\"1in\">".into(),
        expected: None,
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &minicode_files::tree::TreeEvent::Open { path, pin: true },
            window,
            cx,
        );
    });
    let image = super::journeys::until_drawn(&mut flow, "document-image-ready");
    assert_eq!(image.size.width, gpui::px(32.));
    assert_eq!(image.size.height, gpui::px(96.));
    let requests = super::journeys_deck::requests(&flow.sent, "files.readBytes");
    assert!(
        requests.iter().any(
            |frame| frame["params"]["path"] == format!("{root}/assets/logo.png")
                && frame["params"]["within"] == root
        ),
        "image reads must be confined to the document's project: {requests:?}"
    );
}

#[gpui::test]
fn find_in_files_opens_the_explorer_search_instead_of_the_global_palette(cx: &mut TestAppContext) {
    use minicode_launch::testing::{locate, wait_for};
    use minicode_ui::locator::{Find, Target, press, start_locating, type_text};
    let Some((mut flow, _server, _runtime)) = super::journeys::demo_flow(cx, "demo") else {
        return;
    };
    flow.open(super::journeys::SAVED);
    flow.cx.update(|window, cx| {
        window.activate_window();
        start_locating(cx);
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.layout.sessions_open = false;
        workspace.invoke(
            &crate::shortcuts::Invoke {
                command: "App: Find in Files".into(),
            },
            window,
            cx,
        );
    });
    flow.cx.run_until_parked();
    assert!(
        flow.cx.debug_bounds("file-tree-project-search").is_some(),
        "Find in Files must replace Explorer's tree with project search"
    );
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert_eq!(workspace.sidebar, crate::rail::Sidebar::Explorer);
        assert!(workspace.overlays.read(cx).layers().is_empty());
    });
    let field = wait_for(
        flow.cx,
        &Find::Label("files to include".into()),
        Some(Target::Field),
        WAIT,
    );
    flow.cx.update(|window, cx| {
        press(&field, window, cx);
        type_text("src/main.ts", window, cx).expect("include filter accepts typing");
    });
    let field = wait_for(
        flow.cx,
        &Find::Label("Search".into()),
        Some(Target::Field),
        WAIT,
    );
    flow.cx.update(|window, cx| {
        press(&field, window, cx);
        type_text("greet", window, cx).expect("query accepts typing");
    });
    flow.cx.executor().advance_clock(Duration::from_millis(200));
    let result = wait_for(
        flow.cx,
        &Find::Label("src/main.ts:1:".into()),
        Some(Target::Press),
        WAIT,
    );
    flow.cx.update(|window, cx| press(&result, window, cx));
    flow.until(
        "search match opens the exact source file",
        |workspace, _| {
            workspace
                .decks
                .active_file()
                .filter(|file| file.path.ends_with("/src/main.ts"))
                .map(|_| ())
        },
    );
    let back = locate(
        flow.cx,
        &Find::Label("Back to files".into()),
        Some(Target::Press),
    )
    .expect("search stays open beside the file");
    flow.cx.update(|window, cx| press(&back, window, cx));
    flow.cx.run_until_parked();
    assert!(flow.cx.debug_bounds("file-tree-project-search").is_none());
    assert!(flow.cx.debug_bounds("file-tree-root").is_some());
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        let tree = workspace.tree.as_ref().expect("Explorer tree").view.clone();
        tree.update(cx, |tree, cx| {
            tree.start_search(window, cx);
            tree.set_root("~", None, cx);
        });
    });
    flow.cx.run_until_parked();
    assert!(
        flow.cx.debug_bounds("file-tree-project-search").is_none(),
        "a search whose project went away must show No project folder, not stale fields"
    );
}

#[gpui::test]
fn the_daemons_running_terminal_reopens_in_its_projects_dock(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let session = flow.first_idle();
    flow.open(&session);
    flow.until("terminal-demo has a dock tab", |workspace, cx| {
        workspace
            .terminals()
            .read(cx)
            .docks()
            .iter()
            .flat_map(|dock| &dock.pane.files)
            .any(|file| {
                file.backend_terminal
                    .as_ref()
                    .is_some_and(|binding| binding.terminal_id == "terminal-demo")
            })
            .then_some(())
    });
}

#[gpui::test]
fn a_new_terminal_uses_the_live_sessions_worktree_instead_of_its_project_root(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::{SessionCreateParams, SessionsCreate};
    use minicode_connection::minicode_protocol::worktrees::{WorktreesList, WorktreesListParams};
    let Some((mut flow, _server, _runtime)) = super::journeys::demo_flow(cx, "demo") else {
        return;
    };
    flow.open(super::journeys::SAVED);
    let project_id = flow.workspace.read_with(flow.cx, |workspace, cx| {
        live_value(workspace, cx)
            .expect("live session")
            .project_id
            .clone()
    });
    let trees = flow.call::<WorktreesList>(WorktreesListParams {
        project_id: project_id.clone(),
        app: None,
    });
    let worktree = trees
        .worktrees
        .iter()
        .find(|tree| !tree.is_main)
        .expect("an existing worktree")
        .path
        .clone();
    let params: SessionCreateParams = serde_json::from_value(serde_json::json!({
        "projectId": project_id, "worktreeCwd": worktree,
        "harness": "claude", "model": "claude:opus-5-5", "runtimeMode": "supervised",
    }))
    .expect("synthetic session params");
    let session = flow.call::<SessionsCreate>(params).session_id;
    flow.open(&session);
    flow.workspace.update(flow.cx, |workspace, cx| {
        let project = workspace
            .sessions
            .projects()
            .iter()
            .find(|project| project.id == project_id)
            .expect("session project")
            .cwd
            .clone();
        let rows = workspace
            .sessions
            .rows()
            .filter(|row| row.project_id == project_id)
            .cloned()
            .map(|mut row| {
                if row.id == session {
                    row.cwd = project.clone();
                }
                row
            })
            .collect();
        workspace
            .sessions
            .apply_snapshot(
                &project_id,
                minicode_connection::minicode_protocol::sessions::SessionsListSnapshot::List(rows),
            )
            .expect("daemon summary keeps the project folder");
        let view = workspace.open.as_ref().expect("open conversation").clone();
        view.update(cx, |view, cx| {
            let mut host = view.live().value().expect("live conversation").clone();
            host.session.cwd = project;
            host.session.worktree_cwd = Some(worktree.clone());
            view.seed(host, cx);
        });
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_terminal(None, window, cx)
    });
    let sent = flow.sent.clone();
    let cwd = flow.until("the terminal create reaches the daemon", move |_, _| {
        super::journeys_deck::requests(&sent, "terminals.create")
            .last()
            .and_then(|frame| frame["params"]["cwd"].as_str().map(str::to_owned))
    });
    assert_eq!(
        cwd, worktree,
        "New Terminal must use the live conversation's checkout"
    );
}

#[gpui::test]
fn the_terminal_demo_keeps_the_running_shell_instead_of_creating_another(cx: &mut TestAppContext) {
    let Some((mut flow, _server, _runtime)) = super::journeys::demo_flow(cx, "demo") else {
        return;
    };
    flow.open(super::journeys::SAVED);
    flow.until("the running demo shell is restored", |workspace, cx| {
        (workspace.terminals().read(cx).open_files().len() == 1).then_some(())
    });
    let staged = std::rc::Rc::new(std::cell::Cell::new(false));
    let finished = staged.clone();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.when_staged(move |_, _| finished.set(true));
        workspace.capture = Some(minicode_launch::Screenshot {
            state: "minicode-view-terminal-demo".into(),
            out: std::path::PathBuf::new(),
            actions: Vec::new(),
        });
        workspace.capture_when_ready(window, cx);
    });
    flow.until("the terminal scene has finished staging", |_, _| {
        staged.get().then_some(())
    });
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        let files = workspace.terminals().read(cx).open_files();
        assert_eq!(files.len(), 1, "the demo must not create a second shell");
        assert_eq!(
            files[0]
                .backend_terminal
                .as_ref()
                .map(|binding| binding.terminal_id.as_str()),
            Some("terminal-demo")
        );
    });
}

#[gpui::test]
fn a_failed_restore_holds_the_workspace_until_retry_reads_it_again(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.first_idle();
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.apply(
            crate::workspace::Feed::Restore(Err("document store offline".into())),
            cx,
        )
    });
    flow.cx.run_until_parked();
    assert_eq!(
        flow.workspace.read_with(flow.cx, |workspace, _| workspace
            .restore_failed()
            .map(str::to_owned)),
        Some("document store offline".to_owned())
    );
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    assert!(
        flow.cx.debug_bounds("restore-retry").is_some(),
        "the boot footer offers Retry"
    );
    flow.workspace
        .update(flow.cx, |workspace, cx| workspace.retry_restore(cx));
    flow.until("the retried restore applies", |workspace, _| {
        (workspace.restore == crate::workspace::Restore::Applied).then_some(())
    });
}

#[gpui::test]
fn a_failed_restore_is_read_again_when_the_machine_reconnects(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let control = crate::support::mock_fault::FaultControl::open(runtime.handle(), &server);
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.first_idle();
    control.drop_link();
    flow.until(
        "the dropped link leaves the connected state",
        |workspace, _| (!workspace.link_open()).then_some(()),
    );
    flow.workspace.update(flow.cx, |workspace, cx| {
        workspace.apply(
            crate::workspace::Feed::Restore(Err(
                "the machine is not connected (protocol_mismatch)".into(),
            )),
            cx,
        )
    });
    control.release_link();
    flow.until("the machine reconnects", |workspace, _| {
        workspace.link_open().then_some(())
    });
    flow.until("the restore is read again without Retry", |workspace, _| {
        (workspace.restore == crate::workspace::Restore::Applied).then_some(())
    });
}
