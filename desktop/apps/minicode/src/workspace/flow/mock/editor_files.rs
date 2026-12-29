use minicode_connection::minicode_protocol::workspace::{
    FilesRename, FilesWriteText, RenameParams, WriteTextParams,
};

use super::*;
use gpui::Focusable;
use minicode_app_client::rules::workspace_tabs::files_in_workspace_tabs;
use minicode_files::tree::TreeEvent;

struct Served {
    _server: crate::support::MockServer,
    _runtime: tokio::runtime::Runtime,
}

fn project(cx: &mut TestAppContext) -> Option<(Flow<'_>, String, Served)> {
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
    Some((
        flow,
        root,
        Served {
            _server: server,
            _runtime: runtime,
        },
    ))
}

fn write(flow: &mut Flow, path: &str, content: &str) {
    flow.call::<FilesWriteText>(WriteTextParams {
        path: path.to_owned(),
        content: content.to_owned(),
        expected: None,
    });
}

fn click_file(flow: &mut Flow, path: &str) -> Entity<minicode_files::editor_pane::EditorPane> {
    let path = path.to_owned();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &TreeEvent::Open {
                path: path.clone(),
                pin: false,
            },
            window,
            cx,
        )
    });
    flow.until("the clicked file opens in an editor", |workspace, cx| {
        let file = workspace.decks.active_file()?;
        let (pane, _) = workspace.editors.get(&file.id)?;
        pane.read(cx).editor()?;
        (pane.read(cx).path() == path).then(|| pane.clone())
    })
}

fn type_at_end(
    flow: &mut Flow,
    pane: &Entity<minicode_files::editor_pane::EditorPane>,
    text: &str,
) {
    let editor = pane.read_with(flow.cx, |pane, _| pane.editor().cloned().expect("loaded"));
    editor.update(flow.cx, |editor, cx| {
        editor.update_model(cx, |model| {
            let end = model.len();
            model.edit(
                vec![(end..end, text.into())],
                minicode_editor::Selection::new(end, end),
                minicode_editor::EditKind::Input,
            )
        })
    });
    flow.cx.run_until_parked();
}

fn editor_text(flow: &mut Flow, pane: &Entity<minicode_files::editor_pane::EditorPane>) -> String {
    pane.read_with(flow.cx, |pane, cx| {
        pane.editor().expect("loaded").read(cx).model().text()
    })
}

#[gpui::test]
fn an_edited_preview_stays_open_when_another_file_is_clicked(cx: &mut TestAppContext) {
    let Some((mut flow, root, _served)) = project(cx) else {
        return;
    };
    let (first, second) = (format!("{root}/notes-a.txt"), format!("{root}/notes-b.txt"));
    write(&mut flow, &first, "first\n");
    write(&mut flow, &second, "second\n");

    let edited = click_file(&mut flow, &first);
    type_at_end(&mut flow, &edited, "unsaved\n");
    click_file(&mut flow, &second);

    let kept = flow.workspace.read_with(flow.cx, |workspace, _| {
        files_in_workspace_tabs(workspace.decks.tabs())
            .into_iter()
            .filter(|file| file.path == first)
            .map(|file| (file.preview, workspace.editors.contains_key(&file.id)))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        kept,
        vec![(false, true)],
        "an edit pins the preview, as React's onFileDirtyChange does, so the next click opens beside it"
    );
    assert_eq!(editor_text(&mut flow, &edited), "first\nunsaved\n");
}

#[gpui::test]
fn renaming_an_open_file_moves_its_editor_and_saves_to_the_new_path(cx: &mut TestAppContext) {
    let Some((mut flow, root, _served)) = project(cx) else {
        return;
    };
    let (from, to) = (format!("{root}/draft.txt"), format!("{root}/draft.rs"));
    write(&mut flow, &from, "draft\n");
    let pane = click_file(&mut flow, &from);
    type_at_end(&mut flow, &pane, "kept\n");

    flow.call::<FilesRename>(RenameParams {
        path: from.clone(),
        name: "draft.rs".into(),
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &TreeEvent::Moved {
                from: from.clone(),
                to: to.clone(),
            },
            window,
            cx,
        )
    });
    flow.cx.run_until_parked();

    let (path, saver, language, same) = flow.workspace.read_with(flow.cx, |workspace, cx| {
        let file = workspace
            .decks
            .active_file()
            .expect("the renamed tab stays");
        let (open, _) = workspace.editors.get(&file.id).expect("its editor stays");
        let open = open.read(cx);
        (
            open.path().to_owned(),
            open.saver().expect("loaded").read(cx).path().to_owned(),
            open.editor().expect("loaded").read(cx).language(),
            workspace
                .editors
                .get(&file.id)
                .is_some_and(|(open, _)| open == &pane),
        )
    });
    assert!(same, "the live editor survives the rename");
    assert_eq!((path.as_str(), saver.as_str()), (to.as_str(), to.as_str()));
    assert_eq!(language, minicode_syntax::editor::language_for_path(&to));
    assert_eq!(editor_text(&mut flow, &pane), "draft\nkept\n");

    let saver = pane.read_with(flow.cx, |pane, _| pane.saver().cloned().expect("loaded"));
    saver.update(flow.cx, |saver, cx| saver.save(false, cx));
    let target = format!("\"path\":{}", serde_json::to_string(&to).expect("json"));
    flow.until_sent_with("\"method\":\"files.writeText\"", &[&target, "kept"]);
    flow.until("the save lands at the new path", |_, cx| {
        (saver.read(cx).status() == &minicode_files::saver::SaveStatus::Saved).then_some(())
    });
}

#[gpui::test]
fn the_changes_panel_marks_the_diff_open_in_the_active_tab(cx: &mut TestAppContext) {
    use crate::rail::Sidebar;
    use minicode_app_client::rules::git_rules::working_tree::DiffSide;
    use minicode_source_control::changes::ChangesEvent;
    let Some((mut flow, root, _served)) = project(cx) else {
        return;
    };
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.show_sidebar(Sidebar::Changes, window, cx)
    });
    let panel = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .changes
            .as_ref()
            .expect("the Changes tab")
            .view
            .clone()
    });
    let (path, relative) = flow.until("the panel lists an unstaged file", |_, cx| {
        let file = panel
            .read(cx)
            .index()?
            .files
            .iter()
            .find(|file| file.unstaged)?
            .clone();
        Some((file.path, file.relative))
    });
    assert_eq!(
        panel.read_with(flow.cx, |panel, _| panel.selected().cloned()),
        None
    );

    panel.update(flow.cx, |_, cx| {
        cx.emit(ChangesEvent::OpenFile {
            path,
            side: DiffSide::Unstaged,
            pin: false,
        })
    });
    flow.cx.run_until_parked();
    assert_eq!(
        panel.read_with(flow.cx, |panel, _| panel.selected().cloned()),
        Some((relative, Some(DiffSide::Unstaged))),
        "React passes the active review tab's path and side as selectedPath/selectedKind"
    );

    let plain = format!("{root}/plain.txt");
    write(&mut flow, &plain, "plain\n");
    click_file(&mut flow, &plain);
    assert_eq!(
        panel.read_with(flow.cx, |panel, _| panel.selected().cloned()),
        None,
        "opening a plain file clears the mark"
    );
}

#[gpui::test]
fn quick_open_reuses_one_preview_tab_like_react_does(cx: &mut TestAppContext) {
    use crate::palette::{PalettePicked, PaletteView, Picked};
    let Some((mut flow, root, _served)) = project(cx) else {
        return;
    };
    let pick = |flow: &mut Flow, relative: &str| {
        flow.workspace.update_in(flow.cx, |workspace, window, cx| {
            workspace.open_palette(crate::palette::Mode::Files, window, cx)
        });
        let palette = flow.workspace.read_with(flow.cx, |workspace, cx| {
            workspace
                .overlays
                .read(cx)
                .top()
                .and_then(|layer| layer.clone().downcast::<PaletteView>().ok())
                .expect("Go to File opens")
        });
        palette.update(flow.cx, |_, cx| {
            cx.emit(PalettePicked::Picked(Picked::File {
                path: relative.into(),
                line: None,
                column: None,
            }))
        });
        flow.cx.run_until_parked();
    };
    let files = |flow: &mut Flow| {
        flow.workspace.read_with(flow.cx, |workspace, _| {
            files_in_workspace_tabs(workspace.decks.tabs())
                .into_iter()
                .map(|file| (file.path.clone(), file.preview))
                .collect::<Vec<_>>()
        })
    };
    write(&mut flow, &format!("{root}/pick-a.txt"), "a\n");
    write(&mut flow, &format!("{root}/pick-b.txt"), "b\n");
    pick(&mut flow, &format!("{root}/pick-a.txt"));
    pick(&mut flow, &format!("{root}/pick-b.txt"));
    assert_eq!(
        files(&mut flow),
        vec![(format!("{root}/pick-b.txt"), true)],
        "a picked file opens as the preview, so the next pick replaces it"
    );
}

#[gpui::test]
fn a_file_opened_from_the_explorer_takes_keyboard_focus_once_it_loads(cx: &mut TestAppContext) {
    let Some((mut flow, root, _served)) = project(cx) else {
        return;
    };
    let path = format!("{root}/focus.txt");
    write(&mut flow, &path, "focus\n");
    let pane = click_file(&mut flow, &path);
    let editor = pane.read_with(flow.cx, |pane, _| pane.editor().cloned().expect("loaded"));
    let focused = flow.workspace.update_in(flow.cx, |_, window, cx| {
        editor.focus_handle(cx).is_focused(window)
    });
    assert!(
        focused,
        "React's FileEditor focuses its view when it mounts in the active tab"
    );
    flow.cx.dispatch_action(crate::shortcuts::Invoke {
        command: minicode_files::editor_pane::FIND.into(),
    });
    assert!(
        editor.read_with(flow.cx, |editor, _| editor.search_panel_open()),
        "so Edit ▸ Find reaches it straight after opening"
    );
}

#[gpui::test]
fn the_changes_view_choice_is_saved_on_the_device_and_restored_on_the_next_launch(
    cx: &mut TestAppContext,
) {
    use crate::rail::Sidebar;
    use minicode_source_control::actions::{CHANGES_VIEW_SETTING, ChangesView};
    use minicode_source_control::changes::ChangesMemory;
    let Some((mut flow, _root, _served)) = project(cx) else {
        return;
    };
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.show_sidebar(Sidebar::Changes, window, cx)
    });
    let panel = |flow: &mut Flow| {
        flow.workspace.read_with(flow.cx, |workspace, _| {
            workspace
                .changes
                .as_ref()
                .expect("the Changes tab")
                .view
                .clone()
        })
    };
    let first = panel(&mut flow);
    first.update(flow.cx, |panel, cx| panel.toggle_view(cx));
    flow.cx.run_until_parked();
    assert_eq!(
        flow.workspace.read_with(flow.cx, |workspace, _| {
            workspace
                .settings
                .get(CHANGES_VIEW_SETTING)
                .map(str::to_owned)
        }),
        Some("tree".to_owned()),
        "React's saveChangesView writes monocode.changesView"
    );

    flow.cx.update(|_, cx| cx.remove_global::<ChangesMemory>());
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.changes = None;
        workspace.ensure_changes(window, cx);
    });
    let restored = panel(&mut flow);
    assert_eq!(
        restored.read_with(flow.cx, |panel, _| panel.view()),
        ChangesView::Tree,
        "a fresh launch reads the saved view, as React's loadChangesView does"
    );
}

#[gpui::test]
fn the_clock_preference_reaches_the_open_history_card(cx: &mut TestAppContext) {
    use crate::rail::Sidebar;
    use crate::settings::appearance::Preferences;
    use minicode_ui::a11y::Tree;
    let Some((mut flow, _root, _served)) = project(cx) else {
        return;
    };
    let prefer = |flow: &mut Flow, clock: &str| {
        flow.cx.update(|_, cx| {
            cx.set_global(Preferences {
                clock: clock.into(),
                ..Preferences::default()
            })
        });
        flow.cx.run_until_parked();
    };
    let committed = |flow: &mut Flow| {
        flow.cx.update(|window, _| window.refresh());
        flow.cx.run_until_parked();
        flow.cx.update(|window, _| {
            Tree::read(window)
                .expect("the accessibility tree")
                .controls()
                .into_iter()
                .find(|control| control.role == "Group" && control.name.starts_with("Committed "))
                .map(|control| control.name)
        })
    };
    prefer(&mut flow, "24h");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.show_panel(Sidebar::History, window, cx)
    });
    flow.cx.simulate_a11y_activation();
    let graph = flow.workspace.read_with(flow.cx, |workspace, _| {
        workspace
            .changes
            .as_ref()
            .expect("the History tab")
            .graph
            .clone()
    });
    flow.until("the history rows", |_, cx| {
        (!graph.read(cx).rows().is_empty()).then_some(())
    });
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    let author = flow
        .cx
        .debug_bounds("history-author-0")
        .expect("the first commit's author button");
    flow.cx
        .simulate_click(author.center(), gpui::Modifiers::none());
    let before = committed(&mut flow).expect("the open card's Committed row");
    prefer(&mut flow, "12h");
    let after = committed(&mut flow).expect("the card stays open");
    assert_ne!(
        after, before,
        "the open card kept the 24-hour time after the 12-hour preference"
    );
}

#[gpui::test]
fn opening_a_local_video_link_does_not_create_a_stray_text_error_tab(cx: &mut TestAppContext) {
    use std::cell::RefCell;
    use std::rc::Rc;

    let Some((mut flow, root, _served)) = project(cx) else {
        return;
    };
    let played = Rc::new(RefCell::new(Vec::<(String, &'static str, bool)>::new()));
    let seen = played.clone();
    flow.cx.update(|_, cx| {
        cx.set_global(minicode_ui::video_player::VideoPlayerOverride(Rc::new(
            move |_key, name, video, _| {
                let local_file = matches!(
                    video.source,
                    minicode_ui::video_player::VideoSource::LocalFile { .. }
                );
                seen.borrow_mut()
                    .push((name.to_owned(), video.mime, local_file));
            },
        )));
    });
    let dir = tempfile::tempdir().expect("temp video dir");
    let video = dir.path().join("demo clip.mp4");
    std::fs::write(&video, b"\0\0\0\x18ftypisom\0\0\x02\0isomiso2").expect("synthetic mp4");
    let path = minicode_ui::code_block::CodePath {
        path: video.to_string_lossy().into_owned(),
        line: None,
    };
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_code_path(&path, root.clone(), window, cx)
    });
    flow.until("video link launches local file playback", |_, _| {
        (played.borrow().len() == 1).then_some(())
    });
    assert_eq!(
        played.borrow().as_slice(),
        [("demo clip.mp4".to_owned(), "video/mp4", true)]
    );
    let tabs = flow.workspace.read_with(flow.cx, |workspace, _| {
        files_in_workspace_tabs(workspace.decks.tabs())
            .into_iter()
            .map(|file| file.path.clone())
            .collect::<Vec<_>>()
    });
    assert!(
        tabs.is_empty(),
        "opening a video must not create a stray text error tab: {tabs:?}"
    );
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &TreeEvent::Open {
                path: video.to_string_lossy().into_owned(),
                pin: false,
            },
            window,
            cx,
        )
    });
    flow.until(
        "Explorer click also launches local video playback",
        |_, _| (played.borrow().len() == 2).then_some(()),
    );
    assert!(flow.workspace.read_with(flow.cx, |workspace, _| {
        files_in_workspace_tabs(workspace.decks.tabs()).is_empty()
    }));
}

#[gpui::test]
fn auto_reveal_preference_reveals_local_dmg_only_on_explicit_open_and_never_on_restore(
    cx: &mut TestAppContext,
) {
    use std::sync::Mutex;

    let Some((mut flow, root, _served)) = project(cx) else {
        return;
    };
    let revealed = Arc::new(Mutex::new(Vec::<std::path::PathBuf>::new()));
    let sink = revealed.clone();
    flow.cx.update(|_, cx| {
        cx.set_global(minicode_ui::file_reveal::FileRevealOverride(Arc::new(
            move |path| {
                sink.lock().expect("revealed").push(path.to_path_buf());
                Ok(())
            },
        )));
    });
    let dir = tempfile::tempdir().expect("temp binary dir");
    let dmg = dir.path().join("installer.dmg");
    let dmg_file = std::fs::File::create(&dmg).expect("create dmg");
    dmg_file.set_len(9 * 1024 * 1024).expect("9 MiB sparse dmg");
    let dmg_str = dmg.to_string_lossy().into_owned();

    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &TreeEvent::Open {
                path: dmg_str.clone(),
                pin: false,
            },
            window,
            cx,
        )
    });
    let pane = flow.until(
        "dmg opens unsupported binary state when setting is off",
        |workspace, cx| {
            let file = workspace.decks.active_file()?;
            let (pane, _) = workspace.editors.get(&file.id)?;
            pane.read(cx).is_unsupported_binary().then(|| pane.clone())
        },
    );
    assert!(revealed.lock().expect("revealed").is_empty());
    assert!(pane.read_with(flow.cx, |pane, _| pane.is_unsupported_binary()));

    flow.cx.update(|_, cx| {
        let mut local = cx
            .try_global::<crate::settings::remaining::local::Local>()
            .cloned()
            .unwrap_or(crate::settings::remaining::local::Local {
                notes: true,
                sounds: false,
                suppress_async_ask_notices: false,
                reveal_unsupported_files: false,
                quick_composer: false,
                diff_viewer: "editor".into(),
                follow_up: "queue".into(),
                undo_send: false,
            });
        local.reveal_unsupported_files = true;
        cx.set_global(local);
    });
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.sync_preview(window, cx);
    });
    flow.cx.run_until_parked();
    assert!(
        revealed.lock().expect("revealed").is_empty(),
        "sync_preview/restore must never auto-reveal an already-open tab"
    );

    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_code_path(
            &minicode_ui::code_block::CodePath {
                path: dmg_str.clone(),
                line: None,
            },
            root.clone(),
            window,
            cx,
        )
    });
    flow.until(
        "explicit open reveals local dmg when setting is on",
        |_, _| (revealed.lock().expect("revealed").len() == 1).then_some(()),
    );
    assert_eq!(revealed.lock().expect("revealed").as_slice(), [dmg]);
}

#[gpui::test]
fn html_opens_in_source_editor_without_launching_browser_and_tab_menu_opens_default_browser(
    cx: &mut TestAppContext,
) {
    use crate::workspace::flow::mock::journeys::until_drawn;
    use gpui::{Modifiers, MouseButton};
    use std::sync::{Arc, Mutex};

    let Some((mut flow, root, _served)) = project(cx) else {
        return;
    };
    let dir = tempfile::tempdir().expect("temp html dir");
    let local_html = dir.path().join("built report.html");
    std::fs::write(&local_html, "<h1>Local Build</h1>").expect("write local html");
    let local_html_str = local_html.to_string_lossy().into_owned();
    let opened = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = opened.clone();
    flow.cx.update(|_, cx| {
        cx.set_global(minicode_files::file_actions::DefaultBrowserOverride(
            Arc::new(move |url| {
                sink.lock().expect("opened").push(url.to_owned());
                Ok(())
            }),
        ));
    });

    let html_path = format!("{root}/overlay-check.html");
    write(&mut flow, &html_path, "<h1>Overlay Check</h1>");
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &TreeEvent::Open {
                path: html_path.clone(),
                pin: false,
            },
            window,
            cx,
        )
    });
    let pane = flow.until("html opens ready in source editor", |workspace, cx| {
        let file = workspace.decks.active_file()?;
        let (pane, _) = workspace.editors.get(&file.id)?;
        pane.read(cx).editor().map(|_| pane.clone())
    });
    pane.read_with(flow.cx, |pane, _| {
        assert_eq!(pane.preview_kind(), None);
        assert_eq!(
            pane.mode(),
            minicode_files::document_preview::ViewMode::Source
        );
        assert!(pane.preview().is_none());
    });
    assert!(
        opened.lock().expect("opened").is_empty(),
        "opening HTML in Explorer never launches the browser"
    );

    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &TreeEvent::Open {
                path: local_html_str.clone(),
                pin: true,
            },
            window,
            cx,
        )
    });
    let tab_id = flow.until("local html tab is active", |workspace, _| {
        let file = workspace.decks.active_file()?;
        (file.path == local_html_str)
            .then(|| workspace.decks.active_id().map(str::to_owned))
            .flatten()
    });
    let index = flow
        .workspace
        .read_with(flow.cx, |workspace, _| {
            workspace
                .strip_tabs()
                .iter()
                .position(|tab| tab.id == tab_id)
        })
        .expect("local html tab in title strip");
    let tab = until_drawn(&mut flow, &format!("title-tabs-tab-{index}"));
    flow.cx
        .simulate_mouse_down(tab.center(), MouseButton::Right, Modifiers::none());
    flow.cx
        .simulate_mouse_up(tab.center(), MouseButton::Right, Modifiers::none());
    flow.until("tab context menu opens", |workspace, _| {
        (workspace.tab_menu.as_ref()?.0 == tab_id).then_some(())
    });
    let item = until_drawn(&mut flow, "title-tab-menu-item-0");
    flow.cx.simulate_click(item.center(), Modifiers::none());
    flow.cx.run_until_parked();
    assert_eq!(
        opened.lock().expect("opened").as_slice(),
        [
            minicode_app_client::rules::file_preview::local_file_url(&local_html)
                .expect("encoded url")
        ]
    );
}
