use super::*;

#[test]
fn a_remote_project_origin_uses_its_known_machine_name() {
    let project = minicode_app_client::rules::notification_projects::local_project(
        "remote://boreal/work/app",
    );
    let names = HashMap::from([("boreal".to_owned(), "Boreal Studio".to_owned())]);
    assert_eq!(origin(&project, &names), "Boreal Studio");
    assert_eq!(origin(&project, &HashMap::new()), REMOTE_ORIGIN);
    assert_eq!(
        origin(
            &minicode_app_client::rules::notification_projects::local_project("/work/app"),
            &names
        ),
        LOCAL_ORIGIN
    );
}

struct Host {
    page: Entity<ProjectNotificationSettings>,
    scroll: ScrollHandle,
}

#[gpui::test]
fn project_notification_marks_use_the_configured_project_appearance(cx: &mut gpui::TestAppContext) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let store = cx.update(|cx| super::super::prefs::install(fixture.machine.clone(), cx));
    let page = cx.new(|cx| ProjectNotificationSettings::new(store, cx));
    let look = crate::sessions::ProjectLook {
        mascot: Some("cat".into()),
        color_index: Some(4),
        ..Default::default()
    };
    let expected = resolve_project_appearance("/work/configured", look.fields());
    page.update(cx, |page, cx| {
        page.set_looks(HashMap::from([("/work/configured".into(), look)]), cx);
        assert_eq!(page.appearance("/work/configured"), expected);
        assert_ne!(
            page.appearance("/work/configured"),
            page.appearance("/work/default")
        );
    });
}

#[gpui::test]
fn the_category_label_and_switch_each_toggle_once(cx: &mut gpui::TestAppContext) {
    use crate::settings::flow_tests::{Fixture, until};
    let fixture = Fixture::new(cx);
    let store = cx.update(|cx| super::super::prefs::install(fixture.machine.clone(), cx));
    until(cx, "notification settings loaded", |cx| {
        store.read(cx).loaded()
    });
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        ProjectNotificationSettings::new(store.clone(), cx)
    });
    page.update(cx, |page, cx| {
        page.set_paths(vec!["/work/category".into()], cx)
    });
    minicode_launch::testing::render_frame(cx);
    let row = cx
        .debug_bounds("project-notifications-local:/work/category")
        .expect("project row");
    cx.simulate_click(row.center(), gpui::Modifiers::none());
    minicode_launch::testing::render_frame(cx);
    let toggle = cx
        .debug_bounds("project-notifications-local:/work/category-AgentFinished")
        .expect("category switch");
    cx.simulate_click(
        gpui::point(toggle.left() - px(100.), toggle.center().y),
        gpui::Modifiers::none(),
    );
    until(cx, "category label toggles", |cx| {
        store
            .read(cx)
            .preference("local:/work/category")
            .is_some_and(|pref| pref.disabled.contains(&NotificationCategory::AgentFinished))
    });
    cx.simulate_click(toggle.center(), gpui::Modifiers::none());
    until(cx, "switch toggles once", |cx| {
        store
            .read(cx)
            .preference("local:/work/category")
            .is_some_and(|pref| !pref.disabled.contains(&NotificationCategory::AgentFinished))
    });
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("notification-scroll-test")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(self.page.clone())
    }
}

#[gpui::test]
fn a_requested_notification_project_scrolls_into_view_and_receives_focus(
    cx: &mut gpui::TestAppContext,
) {
    use crate::settings::flow_tests::{Fixture, until};
    use minicode_ui::a11y::Tree;
    let fixture = Fixture::new(cx);
    let store = cx.update(|cx| super::super::prefs::install(fixture.machine.clone(), cx));
    until(cx, "project settings", |cx| store.read(cx).loaded());
    let scroll = ScrollHandle::new();
    let (host, cx) = cx.add_window_view(|_, cx| {
        let page = cx.new(|cx| {
            let mut page = ProjectNotificationSettings::new(store, cx);
            page.set_scroll(scroll.clone());
            page.set_paths(
                (0..30)
                    .map(|index| format!("/work/project-{index:02}"))
                    .collect(),
                cx,
            );
            page
        });
        Host {
            page,
            scroll: scroll.clone(),
        }
    });
    cx.simulate_resize(gpui::size(px(700.), px(300.)));
    cx.update(|window, _| window.activate_window());
    cx.simulate_a11y_activation();
    cx.update(|_, cx| request_target("/work/project-29", cx));
    for _ in 0..4 {
        minicode_launch::testing::render_frame(cx);
        cx.run_until_parked();
    }
    let tree = cx.update(|window, _| Tree::read(window).expect("a drawn a11y tree"));
    assert_eq!(
        tree.focused().map(|control| control.name),
        Some("project-29".into()),
        "the requested fieldset receives focus"
    );
    assert!(
        scroll.offset().y < px(0.),
        "a requested project below the fold scrolls into view"
    );
    assert_eq!(
        host.read_with(cx, |host, cx| host
            .page
            .read(cx)
            .expanded()
            .map(str::to_owned)),
        Some("local:/work/project-29".into())
    );
}
