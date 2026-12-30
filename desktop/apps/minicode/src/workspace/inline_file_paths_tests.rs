use super::*;

const ROOT: &str = "/synthetic/w9-inline-file-actions";
const NAME: &str = "__missing_inline_action_map__.html";

fn copy_path_is_offered(cx: &mut VisualTestContext) -> bool {
    minicode_launch::testing::render_frame(cx);
    cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
        .is_some_and(|tree| {
            tree.controls()
                .iter()
                .any(|control| control.role == "Button" && control.name == "Copy path")
        })
}

fn with_reference(
    text: String,
    cx: &mut TestAppContext,
) -> (Fixture, Entity<SessionView>, &mut VisualTestContext) {
    let (fixture, view, cx) = mounted(cx);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    view.update(cx, |view, cx| {
        let mut host = view.live().value().expect("loaded session").clone();
        host.session.cwd = ROOT.into();
        host.session.worktree_cwd = None;
        host.session.pending_question = None;
        host.session.busy = false;
        host.session.blocks = serde_json::from_value(serde_json::json!([
            {"id":"w9-user", "role":"user", "text":"Show the report", "durationMs":9000,
             "turn":{"runId":"w9-run", "state":"settled", "dispatchedAt":1}},
            {"id":"w9-answer", "role":"assistant", "text":text}
        ]))
        .expect("inline reference fixture");
        view.seed(host, cx);
    });
    (fixture, view, cx)
}

#[gpui::test]
fn an_unavailable_inline_html_chip_keeps_its_conversation_and_offers_copy_path(
    cx: &mut TestAppContext,
) {
    let (fixture, _view, cx) = with_reference(format!("`{NAME}`"), cx);
    let workspace = fixture.workspace().clone();
    minicode_launch::testing::render_frame(cx);
    let tab = workspace.read_with(cx, |workspace, _| {
        workspace.decks.active_id().map(str::to_owned)
    });
    assert!(!copy_path_is_offered(cx));
    let paragraph = cx
        .debug_bounds("markdown-block-0")
        .expect("the inline HTML chip");
    cx.simulate_click(
        gpui::point(paragraph.left() + px(8.), paragraph.center().y),
        gpui::Modifiers::none(),
    );
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, _| {
        assert_eq!(
            workspace.decks.active_id(),
            tab.as_deref(),
            "a default-app file reference does not open an editor tab"
        );
    });
    assert!(
        copy_path_is_offered(cx),
        "the missing default-app file exposes its action notice"
    );
    click(cx, "Copy path");
    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())),
        Some(format!("{ROOT}/{NAME}"))
    );
    assert!(
        !copy_path_is_offered(cx),
        "copying the recovery path dismisses its notice"
    );
}

#[gpui::test]
fn an_existing_inline_html_chip_opens_in_source_editor_and_menu_opens_default_browser(
    cx: &mut TestAppContext,
) {
    use std::sync::{Arc, Mutex};

    let dir = tempfile::tempdir().expect("temp html dir");
    let file = dir.path().join("report.html");
    let path = file.to_string_lossy().into_owned();
    std::fs::write(&file, "<h1>Inline Report</h1><script>alert(1)</script>").expect("write html");
    let opened = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = opened.clone();
    cx.update(|cx| {
        cx.set_global(minicode_files::file_actions::DefaultBrowserOverride(
            Arc::new(move |url| {
                sink.lock().expect("opened").push(url.to_owned());
                Ok(())
            }),
        ));
    });

    let (fixture, view, cx) = mounted(cx);
    cx.update(|_, cx| cx.set_reduce_motion(true));
    view.update(cx, |view, cx| {
        let mut host = view.live().value().expect("loaded session").clone();
        host.session.cwd = dir.path().to_string_lossy().into_owned();
        host.session.worktree_cwd = None;
        host.session.pending_question = None;
        host.session.busy = false;
        host.session.blocks = serde_json::from_value(serde_json::json!([
            {"id":"w9-user", "role":"user", "text":"Show the report", "durationMs":9000,
             "turn":{"runId":"w9-run", "state":"settled", "dispatchedAt":1}},
            {"id":"w9-answer", "role":"assistant", "text":"`report.html`"}
        ]))
        .expect("inline reference fixture");
        view.seed(host, cx);
    });
    let workspace = fixture.workspace().clone();
    minicode_launch::testing::render_frame(cx);
    let paragraph = cx
        .debug_bounds("markdown-block-0")
        .expect("the inline HTML chip");
    cx.simulate_mouse_down(
        gpui::point(paragraph.left() + px(8.), paragraph.center().y),
        gpui::MouseButton::Right,
        gpui::Modifiers::none(),
    );
    click(cx, minicode_files::file_actions::OPEN_IN_BROWSER_LABEL);
    assert_eq!(
        opened.lock().expect("opened").as_slice(),
        [minicode_app_client::rules::file_preview::local_file_url(&file).expect("encoded url")]
    );

    cx.simulate_click(
        gpui::point(paragraph.left() + px(8.), paragraph.center().y),
        gpui::Modifiers::none(),
    );
    cx.run_until_parked();
    workspace.read_with(cx, |workspace, cx| {
        let tab = workspace
            .decks
            .active_file()
            .expect("existing local HTML opens an in-app source tab");
        assert_eq!(tab.path, path);
        let (pane, _) = workspace.editors.get(&tab.id).expect("HTML editor pane");
        let pane = pane.read(cx);
        assert_eq!(pane.preview_kind(), None);
        assert_eq!(
            pane.mode(),
            minicode_files::document_preview::ViewMode::Source
        );
        assert!(pane.preview().is_none());
        assert!(
            workspace.cards.action_keys(cx).is_empty(),
            "an existing local HTML file opens in source editor without an action notice"
        );
    });
    assert_eq!(
        opened.lock().expect("opened").len(),
        1,
        "left-clicking an HTML chip opens the editor without launching the browser"
    );
}

#[gpui::test]
fn a_file_anchor_menu_routes_failure_to_the_global_notice_not_the_conversation_error(
    cx: &mut TestAppContext,
) {
    let (fixture, view, cx) = with_reference(format!("[Open file]({ROOT}/{NAME})"), cx);
    let workspace = fixture.workspace().clone();
    minicode_launch::testing::render_frame(cx);
    let tab = workspace.read_with(cx, |workspace, _| {
        workspace.decks.active_id().map(str::to_owned)
    });
    let paragraph = cx.debug_bounds("markdown-block-0").expect("file anchor");
    cx.simulate_mouse_down(
        gpui::point(paragraph.left() + px(8.), paragraph.center().y),
        gpui::MouseButton::Right,
        gpui::Modifiers::none(),
    );
    click(cx, "Open in Default App");
    assert!(copy_path_is_offered(cx));
    assert!(view.read_with(cx, |view, _| view.error().is_none()));
    assert_eq!(
        workspace.read_with(cx, |workspace, _| workspace
            .decks
            .active_id()
            .map(str::to_owned)),
        tab
    );
    click(cx, "Copy path");
    assert!(!copy_path_is_offered(cx));
}

#[gpui::test]
fn an_inline_file_keyboard_menu_restores_its_link_focus_on_escape(cx: &mut TestAppContext) {
    let (fixture, _view, cx) = with_reference(format!("`{NAME}`"), cx);
    let workspace = fixture.workspace().clone();
    click(cx, "Hide Terminal (⌘J)");
    workspace.update_in(cx, |workspace, window, cx| {
        window.focus(&workspace.focus, cx)
    });
    minicode_launch::testing::render_frame(cx);
    let stops = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("frame")
        .tab_stop_count();
    let mut reached = false;
    for _ in 0..=stops {
        cx.simulate_keystrokes("tab");
        minicode_launch::testing::render_frame(cx);
        if cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .and_then(|tree| tree.focused())
            .is_some_and(|control| control.role == "Link" && control.name == NAME)
        {
            reached = true;
            break;
        }
    }
    assert!(reached, "Tab reaches the actual file chip");
    cx.simulate_keystrokes("shift-f10");
    minicode_launch::testing::render_frame(cx);
    assert!(
        cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
            .expect("menu frame")
            .controls()
            .iter()
            .any(|control| control.role == "Menu" && control.name == "File actions")
    );
    cx.simulate_keystrokes("escape");
    minicode_launch::testing::render_frame(cx);
    assert_eq!(
        cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
            .and_then(|tree| tree.focused())
            .map(|control| (control.role, control.name)),
        Some(("Link".into(), NAME.into()))
    );
    assert!(workspace.read_with(cx, |workspace, _| workspace.decks.active_file().is_none()));
}

#[gpui::test]
fn a_subagent_file_link_opens_its_editor_at_the_referenced_line(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};
    let (fixture, view, cx) = mounted(cx);
    let workspace = fixture.workspace().clone();
    let mut host = view.read_with(cx, |view, _| view.live().value().expect("session").clone());
    let root = workspace.read_with(cx, |workspace, cx| {
        workspace.tree_root(cx).expect("project")
    });
    let path = format!("{root}/w9-subagent.rs");
    fixture.faults().call::<FilesWriteText>(WriteTextParams {
        path: path.clone(),
        content: "first\nsecond\nthird\n".into(),
        expected: None,
    });
    host.session.cwd = root;
    host.session.worktree_cwd = None;
    host.session.blocks = serde_json::from_value(serde_json::json!([
        {"role":"user", "id":"w9-u", "text":"Check this file"},
        {"role":"tool", "id":"w9-report", "title":"Task: review", "kind":"task", "status":"completed", "detail":"`w9-subagent.rs:3`"}
    ])).expect("subagent file report");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_subagent(
            &crate::subagent_tab::OpenSubagent {
                block_id: "w9-report".into(),
                agent_id: None,
                title: "File report".into(),
            },
            window,
            cx,
        )
    });
    let tab = workspace.read_with(cx, |workspace, _| {
        workspace.subagent_tab_view().expect("subagent tab")
    });
    cx.update(|_, cx| crate::subagent_tab::tests::seed(&tab, host, cx));
    minicode_launch::testing::render_frame(cx);
    click(cx, "w9-subagent.rs:3");
    until(cx, "file editor loads", |cx| {
        workspace
            .read(cx)
            .decks
            .active_file()
            .filter(|file| file.path == path)
            .and_then(|file| workspace.read(cx).editors.get(&file.id))
            .and_then(|(pane, _)| pane.read(cx).editor())
            .is_some()
    });
    let line = workspace.read_with(cx, |workspace, cx| {
        let file = workspace.decks.active_file().expect("file tab");
        let editor = workspace.editors[&file.id]
            .0
            .read(cx)
            .editor()
            .expect("editor")
            .read(cx);
        editor.doc().text()[..editor.model().selection().head]
            .matches('\n')
            .count()
            + 1
    });
    assert_eq!(
        line, 3,
        "the child report's location survives the workspace event route"
    );
}
