use super::*;
use minicode_connection::minicode_protocol::sessions::HostProject;

fn heading(
    cx: &mut gpui::TestAppContext,
    count: usize,
) -> (Entity<ProjectPicker>, &mut gpui::VisualTestContext) {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        minicode_ui::menu::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (picker, cx) = cx.add_window_view(|_, cx| {
        let mut picker = ProjectPicker::new("/work/p1".into(), cx);
        picker.name_any_folder();
        picker.offer_new_project(true);
        picker.set_projects(
            (0..count)
                .map(|n| {
                    PickerProject::of_host(&HostProject {
                        cwd: format!("/work/p{n}"),
                        ..HostProject::default()
                    })
                })
                .collect(),
            cx,
        );
        picker
    });
    cx.update(|window, cx| picker.update(cx, |picker, cx| picker.open(window, cx)));
    cx.run_until_parked();
    (picker, cx)
}

#[gpui::test]
fn the_plain_heading_starts_on_the_current_project_without_reordering_its_choices(
    cx: &mut gpui::TestAppContext,
) {
    let (picker, cx) = heading(cx, 3);
    let picked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let heard = picked.clone();
    cx.update(|_, cx| {
        cx.subscribe(&picker, move |_, event: &ProjectPickerEvent, _| {
            heard.borrow_mut().push(event.clone())
        })
        .detach()
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(
        picked.borrow().is_empty(),
        "Enter on current closes without selecting another project"
    );
    assert!(!picker.read_with(cx, |picker, _| picker.is_open()));
    cx.update(|window, cx| picker.update(cx, |picker, cx| picker.open(window, cx)));
    cx.run_until_parked();
    cx.simulate_keystrokes("down enter");
    cx.run_until_parked();
    assert_eq!(
        *picked.borrow(),
        [ProjectPickerEvent::Selected("/work/p2".into())]
    );
}

#[gpui::test]
fn the_plain_heading_tracks_an_external_current_project_change_while_open(
    cx: &mut gpui::TestAppContext,
) {
    let (picker, cx) = heading(cx, 3);
    let picked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let heard = picked.clone();
    cx.update(|_, cx| {
        cx.subscribe(&picker, move |_, event: &ProjectPickerEvent, _| {
            heard.borrow_mut().push(event.clone())
        })
        .detach()
    });
    picker.update(cx, |picker, cx| picker.set_cwd("/work/p2".into(), None, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(
        picked.borrow().is_empty(),
        "the changed current project is the active menu row"
    );
    assert!(!picker.read_with(cx, |picker, _| picker.is_open()));
}

#[gpui::test]
fn the_plain_heading_keeps_reacts_max_h_80_menu_limit(cx: &mut gpui::TestAppContext) {
    let (_, cx) = heading(cx, 30);
    let menu = cx
        .debug_bounds("project-picker-menu-items")
        .expect("plain menu");
    assert!(
        menu.size.height <= px(320.),
        "max-h-80 is 320 px, not eighty viewport percent: {menu:?}"
    );
}

#[gpui::test]
fn the_plain_heading_uses_reacts_trigger_and_mascot_heights(cx: &mut gpui::TestAppContext) {
    let (_, cx) = heading(cx, 3);
    assert_eq!(
        cx.debug_bounds("project-picker")
            .expect("trigger")
            .size
            .height,
        px(32.)
    );
    assert_eq!(
        cx.debug_bounds("project-picker-mark")
            .expect("mascot")
            .size
            .height,
        px(14.)
    );
}

#[gpui::test]
fn the_plain_heading_rows_draw_their_project_marks(cx: &mut gpui::TestAppContext) {
    let (_, cx) = heading(cx, 3);
    assert!(cx.debug_bounds("project-menu-mark-/work/p0").is_some());
    assert!(cx.debug_bounds("project-menu-mark-/work/p1").is_some());
}

#[gpui::test]
fn work_only_and_archived_current_folders_are_not_offered(cx: &mut gpui::TestAppContext) {
    let picker = cx.new(|cx| ProjectPicker::new("/work/internal".into(), cx));
    picker.update(cx, |picker, cx| {
        picker.set_projects(
            vec![
                PickerProject::of_host(&HostProject {
                    cwd: "/work/internal".into(),
                    unlisted: true,
                    ..HostProject::default()
                }),
                PickerProject::of_host(&HostProject {
                    cwd: "/work/archived".into(),
                    archived: true,
                    ..HostProject::default()
                }),
                PickerProject::of_host(&HostProject {
                    cwd: "/work/app".into(),
                    ..HostProject::default()
                }),
            ],
            cx,
        );
    });
    assert_eq!(
        picker.read_with(cx, |picker, cx| picker
            .shown(cx)
            .into_iter()
            .map(|project| project.path)
            .collect::<Vec<_>>()),
        ["/work/app"]
    );
}

#[gpui::test]
fn the_search_context_menu_key_opens_the_highlighted_projects_menu(cx: &mut gpui::TestAppContext) {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
        cx.set_global(minicode_files::desktop_os::DesktopOs {
            copy_file: std::sync::Arc::new(|_| Ok(())),
            list_editors: std::sync::Arc::new(Vec::new),
            open_editor: std::sync::Arc::new(|_, _| Ok(())),
        });
    });
    let (picker, cx) = cx.add_window_view(|_, cx| {
        let mut picker = ProjectPicker::new("/work/app".into(), cx);
        picker.set_projects(
            vec![PickerProject::of_host(&HostProject {
                cwd: "/work/app".into(),
                ..HostProject::default()
            })],
            cx,
        );
        picker
    });
    cx.update(|window, cx| picker.update(cx, |picker, cx| picker.open(window, cx)));
    cx.run_until_parked();
    cx.simulate_keystrokes("shift-f10");
    cx.run_until_parked();
    assert!(picker.read_with(cx, |picker, cx| picker.project_menu.read(cx).is_open()));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(picker.read_with(cx, |picker, _| picker.is_open()));
    assert!(cx.update(|window, cx| picker.read(cx).query.focus_handle(cx).is_focused(window)));
}

#[gpui::test]
fn the_new_chat_heading_opens_a_plain_project_menu_without_a_search(cx: &mut gpui::TestAppContext) {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        minicode_ui::menu::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (picker, cx) = cx.add_window_view(|_, cx| {
        let mut picker = ProjectPicker::new("~".into(), cx);
        picker.name_any_folder();
        picker.offer_new_project(true);
        picker.set_projects(
            vec![PickerProject::of_host(&HostProject {
                cwd: "/work/app".into(),
                ..HostProject::default()
            })],
            cx,
        );
        picker
    });
    cx.update(|window, cx| picker.update(cx, |picker, cx| picker.open(window, cx)));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("project-picker-popover").is_none(),
        "the searchable surface is absent"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!picker.read_with(cx, |picker, _| picker.is_open()));
}

#[gpui::test]
fn the_compact_trigger_is_named_and_keyboard_opens_its_search(cx: &mut gpui::TestAppContext) {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (picker, cx) = cx.add_window_view(|_, cx| {
        let mut picker = ProjectPicker::new("/work/app".into(), cx);
        picker.set_look(PickerLook::Ghost, true);
        picker
    });
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let tree = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("reader tree");
    assert!(
        tree.controls()
            .iter()
            .any(|control| control.name == "Switch project, current project app")
    );
    cx.update(|window, cx| window.focus_next(cx));
    cx.simulate_keystrokes("down");
    cx.run_until_parked();
    assert!(picker.read_with(cx, |picker, _| picker.is_open()));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!picker.read_with(cx, |picker, _| picker.is_open()));
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").expect("Enter"),
    });
    cx.run_until_parked();
    assert!(
        picker.read_with(cx, |picker, _| picker.is_open()),
        "Escape restored trigger focus"
    );
}

#[gpui::test]
fn tab_can_reach_and_activate_new_project_after_the_search(cx: &mut gpui::TestAppContext) {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (picker, cx) = cx.add_window_view(|_, cx| {
        let mut picker = ProjectPicker::new("~".into(), cx);
        picker.offer_new_project(true);
        picker
    });
    let picked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let heard = picked.clone();
    cx.update(|window, cx| {
        cx.subscribe(&picker, move |_, event: &ProjectPickerEvent, _| {
            heard.borrow_mut().push(event.clone())
        })
        .detach();
        picker.update(cx, |picker, cx| picker.open(window, cx));
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("tab enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").expect("Enter"),
    });
    cx.run_until_parked();
    assert_eq!(*picked.borrow(), [ProjectPickerEvent::OpenProject]);
}
