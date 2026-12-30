use super::*;

fn project(path: &str) -> PickerProject {
    PickerProject {
        path: path.to_owned(),
        label: project_label(path),
        mark: plain_mark(path),
        listed: true,
    }
}

fn paths(projects: &[PickerProject]) -> Vec<&str> {
    projects
        .iter()
        .map(|project| project.path.as_str())
        .collect()
}

#[test]
fn the_current_project_leads_and_an_unlisted_one_is_added_once() {
    let listed = [project("/w/alpha"), project("/w/beta"), project("/w/gamma")];
    assert_eq!(
        paths(&ordered_projects("/w/beta", &listed, || project("/w/beta"))),
        ["/w/beta", "/w/alpha", "/w/gamma"]
    );
    assert_eq!(
        paths(&ordered_projects("/w/delta/", &listed, || project(
            "/w/delta/"
        ))),
        ["/w/delta/", "/w/alpha", "/w/beta", "/w/gamma"],
        "a folder outside the list still shows, first"
    );
    assert_eq!(
        paths(&ordered_projects("~", &listed, || project("~"))),
        ["/w/alpha", "/w/beta", "/w/gamma"],
        "home is not a project"
    );
}

#[test]
fn search_matches_a_projects_name_or_folder_without_case() {
    let listed = vec![project("/w/Alpha"), project("/srv/beta")];
    assert_eq!(paths(&filter_projects(listed.clone(), "ALP")), ["/w/Alpha"]);
    assert_eq!(
        paths(&filter_projects(listed.clone(), "srv")),
        ["/srv/beta"]
    );
    assert_eq!(
        paths(&filter_projects(listed.clone(), "  ")),
        ["/w/Alpha", "/srv/beta"]
    );
    assert!(filter_projects(listed, "zzz").is_empty());
}

fn trigger_name(heading: bool, cx: &mut gpui::TestAppContext) -> (Vec<String>, bool) {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (_, cx) = cx.add_window_view(|_, cx| {
        let mut picker = ProjectPicker::new("~".into(), cx);
        if heading {
            picker.name_any_folder();
        }
        picker
    });
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let names = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("the reader tree")
        .controls()
        .into_iter()
        .filter(|control| control.role == "Button")
        .map(|control| control.name)
        .collect();
    (names, cx.debug_bounds("project-picker-mark").is_some())
}

#[gpui::test]
fn the_new_chat_heading_names_home_while_other_pickers_ask_for_a_project(
    cx: &mut gpui::TestAppContext,
) {
    assert_eq!(
        trigger_name(false, cx),
        (vec!["Choose project for note".to_owned()], false),
        "Notes and Worktrees ask for a project when the folder is not one"
    );
    assert_eq!(
        trigger_name(true, cx),
        (vec!["~".to_owned()], true),
        "the heading shows its folder and mascot, as React's ProjectMenuPicker does"
    );
}

#[gpui::test]
fn enter_picks_the_highlighted_row_of_the_filtered_list(cx: &mut gpui::TestAppContext) {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (picker, cx) = cx.add_window_view(|_, cx| {
        let mut picker = ProjectPicker::new("/w/alpha".into(), cx);
        picker.set_projects(
            vec![project("/w/alpha"), project("/w/beta"), project("/w/bravo")],
            cx,
        );
        picker
    });
    let picked = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let heard = picked.clone();
    cx.update(|_, cx| {
        cx.subscribe(&picker, move |_, event: &ProjectPickerEvent, _| {
            heard.borrow_mut().push(event.clone())
        })
        .detach();
    });
    cx.update(|window, cx| picker.update(cx, |picker, cx| picker.open(window, cx)));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("project-picker-row-0").is_some(),
        "the list is drawn"
    );
    assert!(cx.debug_bounds("project-picker-row-2").is_some());
    picker.update(cx, |picker, cx| {
        picker.query.update(cx, |field, cx| field.set_text("b", cx));
        picker.active = 1;
        picker.pick_active(cx);
    });
    assert_eq!(
        *picked.borrow(),
        [ProjectPickerEvent::Selected("/w/bravo".into())],
        "the second match, not the second listed project"
    );
    assert!(!picker.read_with(cx, |picker, _| picker.is_open()));
}

#[gpui::test]
fn right_clicking_a_listed_project_opens_its_project_menu(cx: &mut gpui::TestAppContext) {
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
        let mut picker = ProjectPicker::new("/w/alpha".into(), cx);
        picker.set_projects(vec![project("/w/alpha"), project("/w/beta")], cx);
        picker
    });
    cx.update(|window, cx| picker.update(cx, |picker, cx| picker.open(window, cx)));
    cx.run_until_parked();
    let row = cx
        .debug_bounds("project-picker-row-1")
        .expect("the second row is drawn");
    cx.simulate_mouse_down(
        row.center(),
        gpui::MouseButton::Right,
        gpui::Modifiers::none(),
    );
    cx.run_until_parked();
    let menu = picker.read_with(cx, |picker, _| picker.project_menu.clone());
    assert!(menu.read_with(cx, |menu, _| menu.is_open()));
    assert_eq!(
        menu.read_with(cx, |menu, _| menu.editors().cloned()),
        Some(minicode_files::project_menu::Editors::Found(Vec::new()))
    );
}

#[test]
fn a_projects_parent_reads_from_home() {
    assert_eq!(pretty_parent("/Users/me/code/app"), "~/code");
    assert_eq!(pretty_parent("/Users/me/app"), "~");
    assert_eq!(pretty_parent("/srv/app"), "/srv");
    assert!(!looks_like_project("/Users/me"));
    assert!(!looks_like_project("/Applications/Tool.app/Contents"));
    assert!(looks_like_project("/Users/me/app"));
}

#[gpui::test]
fn folder_mascot_and_logo_marks_are_centred_on_the_project_name_line(
    cx: &mut gpui::TestAppContext,
) {
    use minicode_app_client::rules::appearance::{PROJECT_MASCOTS, Paint, ProjectIcon};
    let root = tempfile::tempdir().expect("isolated preferences");
    let logo = root.path().join("logo.svg");
    std::fs::write(&logo, br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect width="32" height="32" fill="#7c5cff"/></svg>"##).expect("synthetic logo");
    cx.update(|cx| {
        crate::settings::runtime::init(root.path(), cx);
        crate::project_appearance::logos::seed("/w/logo", logo, cx);
    });
    let (picker, cx) = cx.add_window_view(|_, cx| {
        let mut picker = ProjectPicker::new("/w/folder".into(), cx);
        let mut folder = project("/w/folder");
        folder.mark = ProjectMark::None;
        let mut mascot = project("/w/mascot");
        mascot.mark = ProjectMark::Mascot {
            mascot: &PROJECT_MASCOTS[0],
            color: Paint::Palette(2),
        };
        let mut logo = project("/w/logo");
        logo.mark = ProjectMark::Logo {
            project: "/w/logo".into(),
        };
        picker.name_any_folder();
        picker.set_projects(vec![folder, mascot, logo], cx);
        picker.set_cwd(
            "/w/folder".into(),
            Some(ProjectMark::Icon {
                icon: ProjectIcon::Rocket,
                color: Paint::Palette(1),
            }),
            cx,
        );
        picker
    });
    cx.update(|window, cx| picker.update(cx, |picker, cx| picker.open(window, cx)));
    cx.run_until_parked();
    for (title, mark) in [
        ("project-picker-menu-item-0-label", "project-mark-folder"),
        (
            "project-picker-menu-item-1-label",
            "project-mark-mascot-invader",
        ),
        ("project-picker-menu-item-2-label", "project-mark-logo"),
    ] {
        let title = cx.debug_bounds(title).expect("project title line");
        let mark = cx.debug_bounds(mark).expect("project identity mark");
        assert_eq!(title.size.height, px(18.));
        assert!(
            (title.center().y - mark.center().y).abs() <= px(0.5),
            "{mark:?} must follow the title line {title:?}"
        );
    }
}

struct Low(Entity<ProjectPicker>);

impl Render for Low {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .p(px(20.))
            .child(self.0.clone())
    }
}

#[gpui::test]
fn the_composer_project_picker_opens_above_its_chip_when_there_is_room(
    cx: &mut gpui::TestAppContext,
) {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let (low, cx) = cx.add_window_view(|_, cx| {
        Low(cx.new(|cx| {
            let mut picker = ProjectPicker::new("/w/alpha".into(), cx);
            picker.set_projects(vec![project("/w/alpha"), project("/w/beta")], cx);
            picker
        }))
    });
    let picker = low.read_with(cx, |low, _| low.0.clone());
    cx.update(|window, cx| picker.update(cx, |picker, cx| picker.open(window, cx)));
    cx.run_until_parked();
    let chip = cx.debug_bounds("project-picker").expect("the chip");
    let popover = cx
        .debug_bounds("project-picker-popover")
        .expect("the popover");
    assert!(
        popover.bottom() <= chip.top(),
        "the list opens above the chip: {popover:?} {chip:?}"
    );
    assert!(
        cx.debug_bounds("picker-search").is_none(),
        "two projects need no search"
    );
}

#[gpui::test]
fn new_project_stays_pinned_at_the_bottom_when_the_project_list_scrolls(
    cx: &mut gpui::TestAppContext,
) {
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    cx.update(|cx| {
        cx.set_reduce_motion(true);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
    });
    let projects: Vec<_> = (0..25)
        .map(|index| project(&format!("/w/project-{index:02}")))
        .collect();
    let (picker, cx) = cx.add_window_view(|_, cx| {
        let mut picker = ProjectPicker::new("/w/project-00".into(), cx);
        picker.name_any_folder();
        picker.offer_new_project(true);
        picker.set_projects(projects.clone(), cx);
        picker
    });
    cx.update(|window, cx| picker.update(cx, |picker, cx| picker.open(window, cx)));
    cx.run_until_parked();
    let menu = cx
        .debug_bounds("project-picker-menu-items")
        .expect("the plain project menu");
    let footer_before = cx
        .debug_bounds("project-picker-menu-item-25")
        .expect("New project footer item visible without scrolling");
    assert!(
        footer_before.bottom() <= menu.bottom() + px(1.),
        "New project stays inside the menu bounds: {footer_before:?} {menu:?}"
    );
    let scroll_point = gpui::point(menu.center().x, menu.top() + px(40.));
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: scroll_point,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-240.))),
        ..Default::default()
    });
    cx.run_until_parked();
    let footer_after = cx
        .debug_bounds("project-picker-menu-item-25")
        .expect("New project footer stays visible after scrolling");
    assert_eq!(
        footer_after, footer_before,
        "New project stays pinned while the project list scrolls"
    );

    let (low, cx2) = cx.add_window_view(|_, cx| {
        Low(cx.new(|cx| {
            let mut picker = ProjectPicker::new("/w/project-00".into(), cx);
            picker.offer_new_project(true);
            picker.set_projects(projects, cx);
            picker
        }))
    });
    let popover_picker = low.read_with(cx2, |low, _| low.0.clone());
    cx2.update(|window, cx| popover_picker.update(cx, |picker, cx| picker.open(window, cx)));
    cx2.run_until_parked();
    let popover = cx2
        .debug_bounds("project-picker-popover")
        .expect("the searchable project popover");
    let new_before = cx2
        .debug_bounds("project-picker-new")
        .expect("New project visible at the bottom of the popover");
    assert!(
        new_before.bottom() <= popover.bottom() + px(1.),
        "New project stays inside the popover bounds: {new_before:?} {popover:?}"
    );
    let list_point = gpui::point(popover.center().x, popover.center().y);
    cx2.simulate_event(gpui::ScrollWheelEvent {
        position: list_point,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-240.))),
        ..Default::default()
    });
    cx2.run_until_parked();
    let new_after = cx2
        .debug_bounds("project-picker-new")
        .expect("New project stays visible after scrolling the popover");
    assert_eq!(
        new_after, new_before,
        "New project stays pinned in the searchable project popover"
    );
}
