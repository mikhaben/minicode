use super::*;

const RICH_REPLY: &str = "The sidebar keeps every worktree";

#[gpui::test]
fn an_open_sessions_reply_is_drawn_and_its_copy_and_path_reach_the_app(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    flow.open("session-rich");
    let reply = flow.until("the reply is in the transcript", |workspace, cx| {
        open_view(workspace)
            .read(cx)
            .transcript()
            .turns()
            .iter()
            .find_map(|turn| match turn {
                Turn::Agent(agent) => agent.parts.iter().find_map(|part| match part {
                    ReplyPart::Markdown { id, text, .. } if text.starts_with(RICH_REPLY) => {
                        Some(id.clone())
                    }
                    _ => None,
                }),
                Turn::User(_) => None,
            })
    });
    flow.view().update(flow.cx, |view, _| {
        let row = view
            .transcript()
            .row_of_block(&reply)
            .expect("the reply has a row");
        view.transcript()
            .feed()
            .state()
            .scroll_to(gpui::ListOffset {
                item_ix: row,
                offset_in_item: gpui::px(0.),
            });
    });
    flow.cx.run_until_parked();
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    assert!(
        flow.cx.debug_bounds("markdown-block-0").is_some(),
        "the transcript draws its replies"
    );
    let root = flow.workspace.read_with(flow.cx, |workspace, cx| {
        workspace.tree_root(cx).expect("the session's project")
    });
    flow.call::<minicode_connection::minicode_protocol::workspace::FilesWriteText>(
        minicode_connection::minicode_protocol::workspace::WriteTextParams {
            path: format!("{root}/src/main.rs"),
            content: "fn a() {}\nfn b() {}\nfn main() {}\n".into(),
            expected: None,
        },
    );
    let view = flow.view();
    let actions = view.update(flow.cx, |view, cx| view.reply_actions(cx));
    flow.cx.update(|window, cx| {
        (actions.copy)("fn main() {}", window, cx);
        let path = CodePath {
            path: "src/main.rs".into(),
            line: Some(3),
        };
        (actions.open_path)(&path, window, cx);
    });
    let copied = flow.cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("fn main() {}"));
    let main = format!("{root}/src/main.rs");
    let caret = flow.until("the file opens at its line", |workspace, cx| {
        let file = workspace
            .decks
            .active_file()
            .filter(|file| file.path == main)?;
        let (pane, _) = workspace.editors.get(&file.id)?;
        let editor = pane.read(cx).editor()?.read(cx);
        let head = editor.model().selection().head;
        Some(editor.doc().text()[..head].matches('\n').count() + 1)
    });
    assert_eq!(caret, 3);
}

#[gpui::test]
fn an_open_sessions_composer_names_its_project_and_working_copy(cx: &mut TestAppContext) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let idle = flow.first_idle();
    flow.open(&idle);
    let (expected, shown) = flow.workspace.read_with(flow.cx, |workspace, cx| {
        let cwd = live_value(workspace, cx)
            .expect("the open session")
            .session
            .cwd
            .clone();
        let expected = workspace
            .picker_projects(None)
            .into_iter()
            .find(|project| project.path == cwd)
            .map(|project| project.label);
        let shown = open_view(workspace)
            .read(cx)
            .composer()
            .read(cx)
            .project()
            .map(|project| project.label.clone());
        (expected, shown)
    });
    assert!(expected.is_some(), "the demo lists the session's project");
    assert_eq!(shown, expected);
    flow.cx.run_until_parked();
    for id in [
        "composer-workspace-bubble",
        "branch-picker",
        "workspace-mode",
    ] {
        assert!(
            flow.cx.debug_bounds(id).is_none(),
            "{id}: a started session shows no workspace bubble"
        );
    }
}

#[gpui::test]
fn a_session_whose_worktree_was_removed_switches_to_the_checkout_from_its_composer(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::{SessionCreateParams, SessionsCreate};
    use minicode_connection::minicode_protocol::worktrees::{
        WorktreesCreate, WorktreesCreateParams, WorktreesRemove, WorktreesRemoveParams,
    };
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let idle = flow.first_idle();
    flow.open(&idle);
    let (project_id, checkout) = flow.workspace.read_with(flow.cx, |workspace, cx| {
        let value = live_value(workspace, cx).expect("the open session");
        (value.project_id.clone(), value.session.cwd.clone())
    });
    let created = flow.call::<WorktreesCreate>(WorktreesCreateParams {
        project_id: project_id.clone(),
        branch: "mc/composer-gone".into(),
        base: Some("HEAD".into()),
        existing: None,
        cwd: None,
        app: None,
    });
    let params = serde_json::from_value::<SessionCreateParams>(serde_json::json!({
        "projectId": project_id, "worktreeCwd": created.worktree.path,
        "harness": "claude", "model": "claude:opus-5-5", "runtimeMode": "supervised",
    }))
    .expect("create params");
    let session = flow.call::<SessionsCreate>(params).session_id;
    flow.call::<WorktreesRemove>(WorktreesRemoveParams {
        project_id,
        path: created.worktree.path.clone(),
        force: Some(true),
        keep_sessions: Some(true),
        app: None,
    });
    flow.open(&session);
    flow.until("the session says its worktree is gone", |workspace, cx| {
        live_value(workspace, cx)?
            .session
            .worktree_removed
            .then_some(())
    });
    flow.cx.run_until_parked();
    assert!(flow.cx.debug_bounds("working-copy-picker").is_some());
    assert!(flow.cx.debug_bounds("composer-workspace-bubble").is_none());
    let composer = flow.workspace.read_with(flow.cx, |workspace, cx| {
        open_view(workspace).read(cx).composer().clone()
    });
    let main: minicode_connection::minicode_protocol::worktrees::Worktree =
        serde_json::from_value(serde_json::json!({
            "path": checkout, "head": "HEAD", "isMain": true, "locked": false,
            "prunable": false, "missing": false, "dirty": null, "unpushed": null,
            "sessionIds": []
        }))
        .expect("the main checkout");
    composer.update(flow.cx, |composer, cx| composer.select_worktree(&main, cx));
    flow.until(
        "the session works in the checkout again",
        |workspace, cx| {
            let value = live_value(workspace, cx)?;
            (!value.session.worktree_removed).then_some(())
        },
    );
    flow.cx.run_until_parked();
    assert!(flow.cx.debug_bounds("working-copy-picker").is_none());
    assert!(flow.cx.debug_bounds("workspace-mode").is_some());
    assert!(composer.read_with(flow.cx, |composer, cx| {
        composer.draft_workspace(cx).is_some_and(|choice| {
            choice.mode == minicode_connection::minicode_protocol::sessions::WorkspaceMode::Current
        })
    }));
    assert_eq!(
        composer.read_with(flow.cx, |composer, _| composer
            .file_notice()
            .map(str::to_owned)),
        None
    );
}

#[gpui::test]
fn a_new_session_starts_as_a_draft_and_its_first_message_creates_it(cx: &mut TestAppContext) {
    use crate::composer::ComposerEvent;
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
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        let new_session = crate::shortcuts::Invoke {
            command: "App: New Session".into(),
        };
        workspace.invoke(&new_session, window, cx)
    });
    let (draft, shell) = flow.workspace.read_with(flow.cx, |workspace, _| {
        (
            workspace
                .new_session_draft()
                .cloned()
                .expect("⌘N opens a draft"),
            workspace.decks.active_session().map(str::to_owned),
        )
    });
    assert_eq!(
        draft.read_with(flow.cx, |draft, _| draft.cwd().to_owned()),
        root
    );
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    assert!(
        flow.cx.debug_bounds("new-session").is_some(),
        "the draft draws in the tab"
    );
    flow.until("the new-chat defaults load", |_, cx| {
        draft.read(cx).start().map(|_| ())
    });

    let composer = draft.read_with(flow.cx, |draft, _| draft.composer().clone());
    composer.update(flow.cx, |_, cx| {
        cx.emit(ComposerEvent::Send {
            text: "Start the release notes".into(),
            opposite: false,
            attachments: Vec::new(),
        })
    });
    let created = flow.until("the created session opens in the tab", |workspace, _| {
        let active = workspace.decks.active_session()?;
        (Some(active) != shell.as_deref()
            && workspace.new_session_draft().is_none()
            && workspace.open.is_some())
        .then(|| active.to_owned())
    });
    let row = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .sessions
            .rows()
            .find(|row| row.id == created)
            .cloned()
            .expect("the created row")
    });
    assert!(
        minicode_app_client::rules::workspace_tabs::same_project_path(&row.cwd, &root),
        "{} in {root}",
        row.cwd
    );
}

#[gpui::test]
fn the_clock_preference_reaches_the_open_conversation(cx: &mut TestAppContext) {
    use crate::settings::appearance::Preferences;
    use minicode_app_client::rules::time::ClockFormat;
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let session = flow.first_idle();
    flow.open(&session);
    let view = flow.view();
    for (pref, format) in [
        ("24h", ClockFormat::TwentyFourHour),
        ("12h", ClockFormat::TwelveHour),
    ] {
        flow.cx.update(|_, cx| {
            cx.set_global(Preferences {
                clock: pref.into(),
                ..Preferences::default()
            })
        });
        flow.cx.run_until_parked();
        let (workspace_format, view_format) = flow.workspace.read_with(flow.cx, |workspace, cx| {
            (workspace.clock.format, view.read(cx).clock().format)
        });
        assert_eq!((workspace_format, view_format), (format, format), "{pref}");
    }
}

pub(super) fn revealed_in_view(flow: &mut Flow, view: &Entity<SessionView>, block: &str) -> bool {
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    view.read_with(flow.cx, |view, _| {
        let transcript = view.transcript();
        let state = transcript.feed().state();
        let viewport = state.viewport_bounds();
        transcript
            .row_of_block(block)
            .and_then(|row| state.bounds_for_item(row))
            .is_some_and(|row| row.top() < viewport.bottom() && row.bottom() > viewport.top())
    })
}

#[gpui::test]
fn a_message_picked_in_search_is_scrolled_into_view_in_a_conversation_that_follows_its_end(
    cx: &mut TestAppContext,
) {
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let settings = tempfile::tempdir().expect("a settings root");
    flow.cx
        .update(|_, cx| crate::settings::runtime::init(settings.path(), cx));
    flow.open("session-rich");
    let view = flow.view();
    let first = flow.until("the turns load", |_, cx| {
        view.read(cx)
            .transcript()
            .turns()
            .iter()
            .find_map(|turn| match turn {
                Turn::User(user) => Some(user.block.id.clone()),
                Turn::Agent(_) => None,
            })
    });
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    assert!(
        view.read_with(flow.cx, |view, _| view.transcript().feed().is_following()),
        "the open conversation follows its end"
    );
    flow.cx.simulate_keystrokes("cmd-k");
    flow.cx.run_until_parked();
    let palette = flow
        .workspace
        .read_with(flow.cx, |workspace, cx| {
            workspace
                .overlays
                .read(cx)
                .top()
                .and_then(|layer| layer.clone().downcast::<crate::palette::PaletteView>().ok())
        })
        .expect("the search shortcut opens the palette");
    palette.update(flow.cx, |_, cx| {
        cx.emit(crate::palette::PalettePicked::Picked(
            crate::palette::Picked::Message {
                session_id: "session-rich".into(),
                block_id: first.clone(),
            },
        ))
    });
    flow.cx.run_until_parked();
    assert!(
        revealed_in_view(&mut flow, &view, &first),
        "the picked message is in the feed's viewport"
    );
}
