use super::*;
use gpui::{AppContext, TestAppContext};

#[gpui::test]
fn an_archived_conversation_uses_the_left_column_and_opens_the_clicked_session(
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        crate::settings::appearance::Preferences::default().apply(cx);
        minicode_ui::locator::start_locating(cx);
    });
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let recording = opened.clone();
    let context = PageContext {
        project: Some(super::super::context::Project {
            machine: minicode_connection::machines::MachineId::local(),
            id: "project".into(),
            cwd: "/synthetic".into(),
        }),
        open: Some(std::rc::Rc::new(move |id, _, _| {
            recording.borrow_mut().push(id.to_owned())
        })),
        ..Default::default()
    };
    let (page, cx) = cx.add_window_view(|_, cx| Archives::new(Vec::new(), context, cx));
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    page.update(cx, |page, cx| {
        page.sessions_loaded = true;
        page.sessions = vec![serde_json::from_value(serde_json::json!({
            "id":"archived-1", "projectId":"project", "revision":1, "status":"idle", "createdAt":0, "updatedAt":0,
            "title":"Synthetic archived session", "harness":"claude", "cwd":"/synthetic", "model":"claude:model", "runtimeMode":"supervised", "archived":true
        })).expect("synthetic archived session")];
        cx.notify();
    });
    let open = minicode_launch::testing::locate(
        cx,
        &minicode_ui::locator::Find::Id("open-archive-archived-1".into()),
        None,
    )
    .expect("archived session action");
    assert!(
        open.bounds.size.width > px(1440. / 2.),
        "the session title owns the flexible left column: {:?}",
        open.bounds
    );
    cx.simulate_click(open.bounds.center(), gpui::Modifiers::none());
    assert_eq!(*opened.borrow(), ["archived-1"]);
}

#[gpui::test]
fn a_refused_sidebar_filter_write_keeps_the_saved_value_and_a_success_survives_page_switches(
    cx: &mut TestAppContext,
) {
    let context = PageContext {
        toggle_archived: Some(std::rc::Rc::new(|_, _| Err("disk full".into()))),
        ..Default::default()
    };
    let page = cx.new(|cx| Archives::new(Vec::new(), context, cx));
    page.update(cx, |page, cx| {
        page.show(true, cx);
        assert!(!page.show_archived);
        assert_eq!(page.action_error.as_deref(), Some("disk full"));
        page.context.toggle_archived = Some(std::rc::Rc::new(|_, _| Ok(())));
        page.show(true, cx);
        assert!(page.show_archived);
        assert!(page.action_error.is_none());
    });
    let context = page.read_with(cx, |page, _| page.context.clone());
    let reopened = cx.new(|cx| Archives::new(Vec::new(), context, cx));
    assert!(reopened.read_with(cx, |page, _| page.show_archived));
}

#[gpui::test]
fn visible_archive_actions_forward_the_selected_id_and_sidebar_choice(cx: &mut TestAppContext) {
    use crate::settings::view::control_tests::click;
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let action = |kind: &'static str| {
        let events = events.clone();
        std::rc::Rc::new(move |id: &str, _: &mut Window, _: &mut gpui::App| {
            events.borrow_mut().push((kind, id.to_owned()))
        }) as super::super::context::Open
    };
    let shown = std::rc::Rc::new(std::cell::Cell::new(false));
    let selected = shown.clone();
    let context = PageContext {
        project: Some(super::super::context::Project {
            machine: fixture.machine.id.clone(),
            id: "project".into(),
            cwd: "/synthetic".into(),
        }),
        open: Some(action("open")),
        unarchive: Some(action("unarchive")),
        delete: Some(action("delete")),
        toggle_archived: Some(std::rc::Rc::new(move |value, _| {
            selected.set(value);
            Ok(())
        })),
        ..Default::default()
    };
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        Archives::new(
            vec![ArchiveMachine::new(
                fixture.machine.clone(),
                "Synthetic machine".into(),
            )],
            context,
            cx,
        )
    });
    cx.simulate_resize(gpui::size(px(1200.), px(900.)));
    cx.simulate_a11y_activation();
    page.update(cx, |page, cx| {
        page.feeds.clear();
        page.sessions_loaded = true;
        page.sessions = vec![serde_json::from_value(serde_json::json!({
            "id":"archived-1", "projectId":"project", "revision":1, "status":"idle", "createdAt":0, "updatedAt":0,
            "title":"Synthetic archived session", "harness":"claude", "cwd":"/synthetic", "model":"claude:model", "runtimeMode":"supervised", "archived":true
        })).expect("synthetic archived session")];
        cx.notify();
    });
    click(cx, "Show archived in the sidebar");
    assert!(shown.get());
    for label in ["Synthetic archived session", "Unarchive", "Delete"] {
        click(cx, label);
    }
    assert_eq!(
        *events.borrow(),
        [
            ("open", "archived-1".into()),
            ("unarchive", "archived-1".into()),
            ("delete", "archived-1".into())
        ]
    );
}

#[gpui::test]
fn a_long_archive_draws_one_page_of_rows_and_pages_through_the_rest(cx: &mut TestAppContext) {
    cx.update(|cx| {
        crate::settings::appearance::Preferences::default().apply(cx);
        minicode_ui::locator::start_locating(cx);
    });
    let context = PageContext {
        project: Some(super::super::context::Project {
            machine: minicode_connection::machines::MachineId::local(),
            id: "project".into(),
            cwd: "/synthetic".into(),
        }),
        ..Default::default()
    };
    let (page, cx) = cx.add_window_view(|_, cx| Archives::new(Vec::new(), context, cx));
    cx.simulate_resize(gpui::size(px(1200.), px(2600.)));
    page.update(cx, |page, cx| {
        page.sessions_loaded = true;
        page.sessions = (0..60)
            .map(|index| {
                serde_json::from_value(serde_json::json!({
                    "id": format!("archived-{index}"), "projectId":"project", "revision":1, "status":"idle", "createdAt":0,
                    "updatedAt": 10_000 - index, "title": format!("Synthetic archived session {index}"), "harness":"claude",
                    "cwd":"/synthetic", "model":"claude:model", "runtimeMode":"supervised", "archived":true
                }))
                .expect("synthetic archived session")
            })
            .collect();
        cx.notify();
    });
    let shown = |cx: &mut gpui::VisualTestContext| {
        (0..60)
            .filter(|index| {
                minicode_launch::testing::locate(
                    cx,
                    &minicode_ui::locator::Find::Id(format!("open-archive-archived-{index}")),
                    None,
                )
                .is_some()
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(shown(cx), (0..ARCHIVED_PAGE).collect::<Vec<_>>());
    for expected in [25..50, 50..60] {
        let next = minicode_launch::testing::locate(
            cx,
            &minicode_ui::locator::Find::Id("archived-pages-next".into()),
            None,
        )
        .expect("the next page button");
        cx.simulate_click(next.bounds.center(), gpui::Modifiers::none());
        assert_eq!(shown(cx), expected.collect::<Vec<_>>());
    }
}
