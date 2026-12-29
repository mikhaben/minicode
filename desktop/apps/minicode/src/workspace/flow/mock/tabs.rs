use super::*;

fn open_image(flow: &mut Flow, path: &str) -> Entity<minicode_files::preview::ImageFile> {
    let path = path.to_owned();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &minicode_files::tree::TreeEvent::Open { path, pin: true },
            window,
            cx,
        )
    });
    flow.workspace.read_with(flow.cx, |workspace, _| {
        let file = workspace
            .decks
            .active_file()
            .expect("the image tab is active");
        workspace
            .previews
            .get(&file.id)
            .expect("an image tab gets a viewer")
            .clone()
    })
}

#[gpui::test]
fn an_image_tab_decodes_its_bytes_and_names_what_it_cannot_show(cx: &mut TestAppContext) {
    use minicode_files::preview::Load;
    use minicode_connection::minicode_protocol::workspace::{
        FilesCopy, FilesRename, FilesWriteText, RenameParams, TransferParams, WriteTextParams,
    };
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

    let logo = open_image(&mut flow, &format!("{root}/assets/logo.png"));
    flow.until("the 1×1 logo decodes", |_, cx| {
        match logo.read(cx).load() {
            Load::Ready { image, mime, .. } => Some((image.width, image.height, *mime)),
            _ => None,
        }
    });
    let ready = logo.read_with(flow.cx, |file, _| match file.load() {
        Load::Ready { image, mime, size } => (image.width, image.height, *mime, *size),
        _ => unreachable!(),
    });
    assert_eq!(ready, (1., 1., "image/png", 68));

    flow.call::<FilesWriteText>(WriteTextParams {
        path: format!("{root}/assets/fake.png"),
        content: "<html>not a picture</html>".into(),
        expected: None,
    });
    let fake = open_image(&mut flow, &format!("{root}/assets/fake.png"));
    flow.until("markup named .png is not shown as an image", |_, cx| {
        matches!(fake.read(cx).load(), Load::Unsupported { size: 26 }).then_some(())
    });

    flow.call::<FilesCopy>(TransferParams {
        from: format!("{root}/assets/over-preview-limit.bin"),
        dest_parent: format!("{root}/src"),
    });
    flow.call::<FilesRename>(RenameParams {
        path: format!("{root}/src/over-preview-limit.bin"),
        name: "huge.png".into(),
    });
    let huge = open_image(&mut flow, &format!("{root}/src/huge.png"));
    let problem = flow.until("a file past the preview limit fails", |_, cx| {
        match huge.read(cx).load() {
            Load::Failed(problem) => Some(problem.clone()),
            _ => None,
        }
    });
    assert!(
        problem.contains("max_preview_bytes") || problem.contains("26214400"),
        "{problem}"
    );
}

#[gpui::test]
fn the_changes_tab_lists_the_dirty_tree_and_opens_review_tabs(cx: &mut TestAppContext) {
    use crate::rail::Sidebar;
    use crate::source_control::changes::ChangesEvent;
    use minicode_app_client::rules::git_rules::working_tree::DiffSide;
    use minicode_app_client::rules::workspace_tabs::{ChangeKind, is_changes_tab};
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
        workspace.show_sidebar(Sidebar::Changes, window, cx)
    });
    let (root, panel) = flow.workspace.read_with(flow.cx, |workspace, cx| {
        let changes = workspace
            .changes
            .as_ref()
            .expect("the Changes tab hosts a panel");
        (
            workspace.tree_root(cx).expect("the session's project"),
            changes.view.clone(),
        )
    });
    let path = flow.until("the panel lists the dirty demo tree", |_, cx| {
        let index = panel.read(cx).index()?;
        index
            .files
            .iter()
            .find(|file| file.unstaged)
            .map(|file| file.path.clone())
    });
    assert!(
        path.starts_with(&root),
        "{path} is a host path inside {root}"
    );

    panel.update(flow.cx, |_, cx| {
        cx.emit(ChangesEvent::OpenFile {
            path: path.clone(),
            side: DiffSide::Unstaged,
            pin: true,
        })
    });
    let opened = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace.decks.active_file().cloned().expect("a file tab")
    });
    assert_eq!(
        (
            opened.path.as_str(),
            opened.cwd.as_str(),
            opened.review,
            opened.change_kind
        ),
        (
            path.as_str(),
            root.as_str(),
            true,
            Some(ChangeKind::Unstaged)
        )
    );

    panel.update(flow.cx, |_, cx| {
        cx.emit(ChangesEvent::OpenAllChanges(DiffSide::Staged))
    });
    let all = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .decks
            .active_file()
            .cloned()
            .expect("a changes tab")
    });
    assert!(is_changes_tab(&all), "{all:?}");
    assert_eq!(
        (all.cwd.as_str(), all.change_kind),
        (root.as_str(), Some(ChangeKind::Staged))
    );
}

#[gpui::test]
fn an_outside_edit_reaches_the_open_editor_through_the_visible_windows_index_poll(
    cx: &mut TestAppContext,
) {
    use crate::rail::Sidebar;
    use crate::source_control::resource::INDEX_POLL;
    use gpui::WindowVisibility;
    use minicode_app_client::rules::workspace_tabs::new_file_tab;
    use minicode_connection::minicode_protocol::git::GitDiffIndexMethod;
    use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};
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
        workspace.show_sidebar(Sidebar::Changes, window, cx)
    });
    let (root, panel) = flow.workspace.read_with(flow.cx, |workspace, cx| {
        let changes = workspace.changes.as_ref().expect("the Changes tab");
        (
            workspace.tree_root(cx).expect("the session's project"),
            changes.view.clone(),
        )
    });
    let path = flow.until("the panel lists a changed text file", |_, cx| {
        panel
            .read(cx)
            .index()?
            .files
            .iter()
            .find(|file| file.unstaged && !file.relative.starts_with("assets/"))
            .map(|file| file.path.clone())
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        let file = new_file_tab(
            crate::workspace::decks::new_id(),
            &path,
            &root,
            false,
            None,
            None,
        );
        workspace.decks.open_file(file, true);
        workspace.show_active(window, cx);
    });
    let editor_text = |workspace: &Workspace, cx: &App| {
        let file = workspace.decks.active_file()?;
        let (pane, _) = workspace.editors.get(&file.id)?;
        Some(pane.read(cx).editor()?.read(cx).model().text())
    };
    flow.until("the file opens in the editor", |workspace, cx| {
        editor_text(workspace, cx)
    });

    flow.call::<FilesWriteText>(WriteTextParams {
        path: path.clone(),
        content: "Rewritten outside\n".into(),
        expected: None,
    });
    let before = panel.read_with(flow.cx, |panel, _| panel.index().cloned());
    let index_reads = |flow: &Flow| {
        flow.sent
            .frames
            .lock()
            .expect("sent frames")
            .iter()
            .filter(|frame| frame.contains(GitDiffIndexMethod::NAME))
            .count()
    };
    flow.cx.simulate_visibility_change(WindowVisibility::Hidden);
    let hidden_reads = index_reads(&flow);
    flow.cx.executor().advance_clock(INDEX_POLL * 3);
    flow.cx.run_until_parked();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        index_reads(&flow),
        hidden_reads,
        "a hidden window does not poll the index"
    );
    flow.cx
        .simulate_visibility_change(WindowVisibility::Visible);
    flow.cx.executor().advance_clock(INDEX_POLL);
    flow.until("the poll reports the edit", |_, cx| {
        (panel.read(cx).index() != before.as_ref()).then_some(())
    });
    flow.cx.executor().advance_clock(Duration::from_millis(100));
    flow.until("the editor shows the outside edit", |workspace, cx| {
        (editor_text(workspace, cx)? == "Rewritten outside\n").then_some(())
    });
}

#[gpui::test]
fn add_to_chat_from_a_review_tab_appends_to_the_session_in_that_checkout_or_starts_a_chat_there(
    cx: &mut TestAppContext,
) {
    use minicode_app_client::rules::workspace_tabs::new_changes_tab;
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let session = flow.first_idle();
    flow.open(&session);
    let composer = flow
        .view()
        .read_with(flow.cx, |view, _| view.composer().clone());
    composer.update(flow.cx, |composer, cx| composer.set_text("hi", cx));
    let review = |flow: &mut Flow, cwd: &str, project: Option<&str>| {
        let (cwd, project) = (cwd.to_owned(), project.map(str::to_owned));
        flow.workspace.update_in(flow.cx, |workspace, window, cx| {
            let tab = new_changes_tab(
                crate::workspace::decks::new_id(),
                &cwd,
                None,
                None,
                project.as_deref(),
            );
            workspace.decks.open_file(tab, true);
            workspace.show_active(window, cx);
            workspace.add_to_chat("src/a.ts:3\r\nfix this  ", window, cx);
        });
    };
    let root = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.tree_root(cx).expect("the session's project")
    });

    review(&mut flow, &root, None);
    flow.workspace.read_with(flow.cx, |workspace, _| {
        assert_eq!(workspace.decks.active_session(), Some(session.as_str()));
    });
    let text = composer.read_with(flow.cx, |composer, cx| {
        composer
            .draft(cx)
            .map(|draft| draft.text)
            .unwrap_or_default()
    });
    assert_eq!(text, "hi\n\nsrc/a.ts:3\nfix this\n\n");

    let worktree = format!("{root}-other-checkout");
    review(&mut flow, &worktree, Some(&root));
    let draft = flow.workspace.read_with(flow.cx, |workspace, _| {
        assert_ne!(
            workspace.decks.active().map(|tab| tab.content_id.as_str()),
            Some(session.as_str()),
            "the root checkout's session never takes another checkout's context"
        );
        workspace
            .new_session_draft()
            .expect("a new chat for the other checkout")
            .clone()
    });
    let (cwd, seeded) = draft.read_with(flow.cx, |draft, cx| {
        (
            draft.cwd().to_owned(),
            draft
                .composer()
                .read(cx)
                .draft(cx)
                .map(|draft| draft.text)
                .unwrap_or_default(),
        )
    });
    assert!(
        minicode_app_client::rules::workspace_tabs::same_project_path(&cwd, &root),
        "the new chat is in the file's project"
    );
    assert_eq!(seeded, "src/a.ts:3\nfix this\n\n");
    assert!(
        !flow
            .problems()
            .iter()
            .any(|problem| problem.contains("not in this build"))
    );
}

#[gpui::test]
fn a_new_chat_keeps_its_projects_changes_counts_on_the_changes_tab(cx: &mut TestAppContext) {
    crate::workspace::narrow::tests::explorer_layout(cx);
    let Some((mut flow, _server, _runtime)) = super::journeys::demo_flow(cx, "demo") else {
        return;
    };
    super::journeys::restored(&mut flow);
    let counts = flow.until("the session's project shows its changes", |workspace, _| {
        workspace.changes_counts()
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.new_session(None, window, cx)
    });
    flow.until(
        "the new chat keeps the project's counts",
        |workspace, cx| {
            let draft = workspace.new_session_draft()?;
            (draft.read(cx).cwd()
                == workspace
                    .sessions
                    .rows()
                    .find(|row| row.id == super::journeys::SAVED)?
                    .cwd
                && workspace.changes_counts() == Some(counts))
            .then_some(())
        },
    );
}
