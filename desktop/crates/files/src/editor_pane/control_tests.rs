use super::*;
use minicode_app_core::testing::{MachineFixture as Fixture, until};
use gpui::TestAppContext;

#[gpui::test]
fn the_replace_shortcut_opens_the_replacement_field_ready_for_typing(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_editor::element::bind_keys);
    let (pane, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        EditorPane::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode/src/main.ts".into(),
            "/Users/demo/code/minicode".into(),
            None,
            window,
            cx,
        )
    });
    cx.simulate_a11y_activation();
    until(cx, "source editor loaded", |cx| {
        pane.read(cx).editor().is_some()
    });
    let editor = pane.read_with(cx, |pane, _| pane.editor().expect("editor").clone());
    editor.update_in(cx, |editor, window, cx| {
        window.focus(&editor.focus_handle(cx), cx)
    });
    cx.simulate_keystrokes("cmd-alt-f");
    assert!(editor.read_with(cx, |editor, _| editor.search_panel_open()));
    assert_eq!(
        minicode_app_core::testing::keyboard::focused(cx).map(|control| control.name),
        Some("Replace".into())
    );
    cx.simulate_input("replacement text");
    assert_eq!(
        editor.read_with(cx, |editor, _| editor
            .search_query()
            .expect("query")
            .replace
            .clone()),
        "replacement text"
    );
}

#[gpui::test]
fn the_visible_source_editor_accepts_real_typing_and_keyboard_selection(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    cx.update(minicode_editor::element::bind_keys);
    let (pane, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        EditorPane::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode/src/main.ts".into(),
            "/Users/demo/code/minicode".into(),
            None,
            window,
            cx,
        )
    });
    cx.simulate_resize(gpui::size(px(960.), px(600.)));
    until(cx, "source editor loaded", |cx| {
        pane.read(cx).editor().is_some()
    });
    let editor = pane.read_with(cx, |pane, _| pane.editor().expect("editor").clone());
    editor.update_in(cx, |editor, window, cx| {
        window.focus(&editor.focus_handle(cx), cx)
    });
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("const controlAudit = true;\n");
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.model().text()),
        "const controlAudit = true;\n"
    );
}

#[gpui::test]
fn switching_autosave_off_stops_an_open_files_pending_save_and_format_follows_too(
    cx: &mut TestAppContext,
) {
    use crate::saver::AUTOSAVE_DELAY;
    use minicode_app_core::machine_settings::Data;
    use minicode_app_client::rules::settings::AppSettingChange;
    let fixture = Fixture::new(cx);
    cx.update(minicode_editor::element::bind_keys);
    let (pane, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        EditorPane::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode/src/main.ts".into(),
            "/Users/demo/code/minicode".into(),
            None,
            window,
            cx,
        )
    });
    until(cx, "source editor loaded", |cx| {
        pane.read(cx).saver().is_some()
    });
    let shared = cx.update(|_, cx| Data::shared(fixture.machine.clone(), cx));
    let saver = pane.read_with(cx, |pane, _| pane.saver().expect("saver").clone());
    let set = |cx: &mut gpui::VisualTestContext, change: AppSettingChange| {
        shared.update(cx, |data, cx| data.set_app(change, cx));
    };
    until(cx, "the machine's settings load", |cx| {
        shared.read(cx).app_loaded
    });
    set(cx, AppSettingChange::EditorAutosave(true));
    set(cx, AppSettingChange::EditorFormatOnSave(false));
    until(cx, "the open file follows both settings", |cx| {
        saver.read(cx).settings()
            == crate::saver::SaveSettings {
                format_on_save: false,
                autosave: true,
            }
    });

    let editor = pane.read_with(cx, |pane, _| pane.editor().expect("editor").clone());
    editor.update(cx, |editor, cx| {
        editor.update_model(cx, |model| {
            model.edit(
                vec![(0..0, "// pending\n".into())],
                minicode_editor::Selection::new(0, 0),
                minicode_editor::EditKind::Input,
            )
        })
    });
    cx.run_until_parked();
    set(cx, AppSettingChange::EditorAutosave(false));
    until(cx, "the open file sees Autosave off", |cx| {
        !saver.read(cx).settings().autosave
    });
    let writes = fixture.calls("files.writeText").len();
    cx.executor().advance_clock(AUTOSAVE_DELAY * 2);
    cx.run_until_parked();
    assert_eq!(
        fixture.calls("files.writeText").len(),
        writes,
        "no autosave after it is switched off, as React rereads loadAutosave when the timer fires"
    );
    assert!(saver.read_with(cx, |saver, _| saver.is_dirty()));
}

#[gpui::test]
fn the_edit_menus_actions_and_its_find_reach_the_focused_file_editor(cx: &mut TestAppContext) {
    use minicode_ui::field;
    let fixture = Fixture::new(cx);
    cx.update(minicode_editor::element::bind_keys);
    let (pane, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        EditorPane::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode/src/main.ts".into(),
            "/Users/demo/code/minicode".into(),
            None,
            window,
            cx,
        )
    });
    until(cx, "source editor loaded", |cx| {
        pane.read(cx).editor().is_some()
    });
    let editor = pane.read_with(cx, |pane, _| pane.editor().expect("editor").clone());
    editor.update_in(cx, |editor, window, cx| {
        window.focus(&editor.focus_handle(cx), cx)
    });
    let text = |cx: &mut gpui::VisualTestContext| editor.read_with(cx, |e, _| e.model().text());
    let original = text(cx);
    assert!(!original.is_empty());

    cx.dispatch_action(field::SelectAll);
    cx.dispatch_action(field::Cut);
    cx.run_until_parked();
    assert_eq!(text(cx), "", "Edit ▸ Select All then Cut empties the file");
    cx.dispatch_action(field::Undo);
    cx.run_until_parked();
    assert_eq!(text(cx), original, "Edit ▸ Undo restores it");
    cx.dispatch_action(field::Redo);
    cx.run_until_parked();
    assert_eq!(text(cx), "", "Edit ▸ Redo cuts again");
    cx.dispatch_action(field::Paste);
    cx.run_until_parked();
    assert_eq!(text(cx), original, "Edit ▸ Paste puts the cut text back");
    cx.dispatch_action(field::SelectAll);
    cx.dispatch_action(field::Copy);
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some(original.clone()),
        "Edit ▸ Copy copies the selection"
    );

    cx.dispatch_action(minicode_app_core::shortcuts::Invoke {
        command: "Editor: Find".into(),
    });
    cx.run_until_parked();
    assert!(
        editor.read_with(cx, |editor, _| editor.search_panel_open()),
        "Edit ▸ Find opens the file's find bar"
    );
}

#[gpui::test]
fn a_customized_find_shortcut_opens_the_file_find_and_the_old_chord_stops(cx: &mut TestAppContext) {
    use minicode_app_core::shortcuts::{Shortcuts, default_bindings};
    let fixture = Fixture::new(cx);
    let root = tempfile::tempdir().expect("a scratch settings folder");
    let mut settings = minicode_app_core::device::DeviceSettings::load(root.path());
    let defaults = Shortcuts::from_defaults(default_bindings());
    let mut custom = defaults.clone();
    custom
        .rebind("Editor: Find", Some("cmd-shift-y".into()), &mut settings)
        .expect("cmd-shift-y is free");
    cx.update(|cx| {
        minicode_editor::element::bind_keys(cx);
        defaults.install(&Shortcuts::default(), cx);
        custom.install(&defaults, cx);
    });
    let (pane, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        EditorPane::new(
            fixture.machine.clone(),
            "/Users/demo/code/minicode/src/main.ts".into(),
            "/Users/demo/code/minicode".into(),
            None,
            window,
            cx,
        )
    });
    until(cx, "source editor loaded", |cx| {
        pane.read(cx).editor().is_some()
    });
    let editor = pane.read_with(cx, |pane, _| pane.editor().expect("editor").clone());
    editor.update_in(cx, |editor, window, cx| {
        window.focus(&editor.focus_handle(cx), cx)
    });
    cx.simulate_keystrokes("cmd-f");
    assert!(
        !editor.read_with(cx, |editor, _| editor.search_panel_open()),
        "the replaced chord no longer opens Find, as React resolves the current keybindings"
    );
    cx.simulate_keystrokes("cmd-shift-y");
    assert!(editor.read_with(cx, |editor, _| editor.search_panel_open()));
}

#[gpui::test]
fn the_editors_change_navigator_find_bar_and_selection_menu_work_from_the_keyboard(
    cx: &mut TestAppContext,
) {
    use minicode_app_core::testing::keyboard::{press, tab_to};
    use minicode_editor::{Editor, EditorLook};
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        cx.set_global(theme);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        minicode_editor::element::bind_keys(cx);
        minicode_ui::field::bind_keys(cx);
    });
    let (editor, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        let look = EditorLook::minicode(&theme, "Menlo", "Inter");
        Editor::new(
            "one\ntwo changed\nthree\nfour\nfive changed\n",
            None,
            look,
            cx,
        )
    });
    cx.simulate_resize(gpui::size(px(960.), px(600.)));
    cx.simulate_a11y_activation();
    let chat = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sent = chat.clone();
    editor.update(cx, |editor, cx| {
        editor.set_diff(
            Some((
                "one\ntwo\nthree\nfour\nfive\n",
                minicode_editor::diff_mode::DiffKind::Unstaged,
            )),
            cx,
        );
        editor.on_selection_to_chat(move |range, _, _| sent.borrow_mut().push(range));
    });
    editor.update_in(cx, |editor, window, cx| {
        window.focus(&editor.focus_handle(cx), cx)
    });
    cx.run_until_parked();

    press(cx, "Button", "Next change");
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.active_chunk()),
        Some(1)
    );
    press(cx, "Button", "Previous change");
    assert_eq!(
        editor.read_with(cx, |editor, _| editor.active_chunk()),
        Some(0)
    );

    editor.update_in(cx, |editor, window, cx| {
        editor.open_search(false, window, cx)
    });
    cx.run_until_parked();
    let query = |cx: &mut gpui::VisualTestContext| {
        editor.read_with(cx, |editor, _| {
            editor.search_query().cloned().unwrap_or_default()
        })
    };
    press(cx, "Button", "Match Case");
    assert!(query(cx).case_sensitive);
    press(cx, "Button", "Match Whole Word");
    assert!(query(cx).whole_word);
    press(cx, "Button", "Use Regular Expression");
    assert!(query(cx).regexp);
    press(cx, "Button", "Toggle Replace");
    tab_to(cx, "Button", "Replace");
    tab_to(cx, "Button", "All");
    tab_to(cx, "Button", "Next Match");
    tab_to(cx, "Button", "Previous Match");
    press(cx, "Button", "Close");
    assert!(!editor.read_with(cx, |editor, _| editor.search_panel_open()));

    editor.update(cx, |editor, cx| {
        editor.update_model(cx, |model| {
            model.set_selection(minicode_editor::Selection::new(0, 3))
        })
    });
    cx.run_until_parked();
    press(cx, "Button", "Add to chat");
    assert_eq!(
        chat.borrow().len(),
        1,
        "Add to chat sends the selected range"
    );
}
