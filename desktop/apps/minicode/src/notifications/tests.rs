use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{App, AppContext, Entity, Modifiers, TestAppContext, VisualTestContext};
use jiff::civil::Date;
use minicode_app_client::rules::calendar::{parse_local, to_local};
use minicode_app_client::rules::notification_prefs::{Muted, muted};
use minicode_app_client::rules::time::local_day;
use minicode_connection::link::{ConnectInfo, MachineStatus};
use minicode_connection::machines::Machines;
use minicode_ui::field::FieldEvent;
use minicode_ui::locator::{Find, find, located, start_locating};

use super::mute::{FormEvent, MuteControl, MuteDateForm, PAST, app_clock};
use super::prefs::{ProjectNotifications, install, now};
use crate::machine::Machine;
use crate::support::flow::{Sent, observed};
use crate::support::{MockServer, serve};

const PROJECT: &str = "local:/work/notify";
const HOUR_MS: u64 = 3_600_000;

#[gpui::test]
fn project_notifications_sort_accents_and_case_with_the_apps_collator(cx: &mut TestAppContext) {
    let fixture = crate::settings::flow_tests::offline(cx);
    let store = cx.new(|cx| ProjectNotifications::new(fixture.machine.clone(), cx));
    let page = cx.new(|cx| super::settings::ProjectNotificationSettings::new(store, cx));
    page.update(cx, |page, cx| {
        page.set_paths(
            ["zebra", "éclair", "Alpha", "alpha"]
                .map(|name| format!("/work/{name}"))
                .to_vec(),
            cx,
        )
    });
    let names = cx.read(|cx| {
        page.read(cx)
            .projects(cx)
            .into_iter()
            .map(|project| project.name)
            .collect::<Vec<_>>()
    });
    assert_eq!(names, ["alpha", "Alpha", "éclair", "zebra"]);
}

#[gpui::test]
fn notification_project_buttons_and_selections_are_named_keyboard_controls(
    cx: &mut TestAppContext,
) {
    use super::settings::ProjectNotificationSettings;
    use minicode_ui::a11y::{Control, Tree};
    let fixture = Fixture::new(cx);
    cx.update(|cx| {
        crate::settings::appearance::Preferences::default().apply(cx);
        start_locating(cx);
    });
    let (_, cx) = cx.add_window_view(|_, cx| {
        let mut page = ProjectNotificationSettings::new(fixture.store.clone(), cx);
        page.set_paths(vec!["/work/notify".into()], cx);
        page
    });
    cx.update(|window, _| window.activate_window());
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    let tree = cx.update(|window, _| Tree::read(window).expect("a11y frame"));
    assert!(
        tree.controls().contains(&Control::new(
            "Button",
            "Notification categories for notify"
        )),
        "project expansion needs a named button"
    );
    click(cx, "Select projects");
    minicode_launch::testing::render_frame(cx);
    let controls = cx.update(|window, _| Tree::read(window).expect("a11y frame").controls());
    assert!(
        controls.contains(&Control::new("CheckBox", "Select all projects")),
        "select-all needs a named checkbox: {controls:?}"
    );
    assert!(
        controls.contains(&Control::new("CheckBox", "Select notify")),
        "project selection needs a named checkbox"
    );
    let before = controls
        .iter()
        .filter(|control| control.name == "Mute notifications")
        .count();
    cx.update(|window, cx| window.focus_next(cx));
    let mut found = false;
    for _ in 0..controls.len() {
        minicode_launch::testing::render_frame(cx);
        if cx
            .update(|window, _| Tree::read(window).expect("a11y frame").focused())
            .is_some_and(|control| control.name == "Select all projects")
        {
            found = true;
            break;
        }
        cx.simulate_keystrokes("tab");
    }
    assert!(found, "Tab reaches the select-all checkbox");
    cx.simulate_keystrokes("space");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("space").expect("Space key"),
    });
    minicode_launch::testing::render_frame(cx);
    let after = cx.update(|window, _| Tree::read(window).expect("a11y frame").controls());
    assert_eq!(
        after
            .iter()
            .filter(|control| control.name == "Mute notifications")
            .count(),
        before + 1,
        "Space reveals the bulk mute control: {after:?}"
    );
}

struct Fixture {
    store: Entity<ProjectNotifications>,
    sent: Arc<Sent>,
    _server: MockServer,
    _runtime: tokio::runtime::Runtime,
}

fn until(cx: &mut TestAppContext, label: &str, mut ready: impl FnMut(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if cx.read(&mut ready) {
            return;
        }
        assert!(Instant::now() < deadline, "{label} within 20 seconds");
        std::thread::sleep(Duration::from_millis(10));
    }
}

impl Fixture {
    fn new(cx: &mut TestAppContext) -> Self {
        cx.executor().allow_parking();
        let runtime = minicode_connection::runtime().expect("mock client runtime");
        let server = serve("demo");
        let source = Arc::new(ConnectInfo {
            url: server.url.clone(),
            ticket: server.ticket.clone(),
        });
        let (options, sent) = observed(crate::app::client_options());
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options));
        let machine = cx.update(|cx| Machine::local(machines, source, cx));
        until(cx, "mock connection opens", |cx| {
            matches!(machine.status(cx), Some(MachineStatus::Open { .. }))
        });
        let store = cx.update(|cx| install(machine, cx));
        until(cx, "notification settings arrive", |cx| {
            store.read(cx).loaded()
        });
        Self {
            store,
            sent,
            _server: server,
            _runtime: runtime,
        }
    }

    fn saved_projects(&self) -> Vec<serde_json::Value> {
        self.sent
            .frames
            .lock()
            .expect("outgoing mock frames")
            .iter()
            .map(|frame| serde_json::from_str::<serde_json::Value>(frame).expect("wire JSON"))
            .filter(|frame| {
                frame["method"].as_str() == Some("settings.set")
                    && frame["params"]["key"].as_str() == Some("notifications.projects")
            })
            .map(|frame| frame["params"]["value"].clone())
            .collect()
    }
}

fn click(cx: &mut VisualTestContext, label: &str) {
    let bounds = minicode_launch::testing::locate(cx, &Find::Label(label.to_owned()), None)
        .unwrap_or_else(|| panic!("{label} on screen"))
        .bounds;
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

fn mute_state(store: &Entity<ProjectNotifications>, cx: &App) -> Option<Muted> {
    store.read(cx).preference(PROJECT).map(muted)
}

#[gpui::test]
fn a_menu_preset_mutes_the_project_for_its_hours_and_resume_clears_it(cx: &mut TestAppContext) {
    let fixture = Fixture::new(cx);
    let store = fixture.store.clone();
    cx.update(|cx| {
        crate::settings::appearance::Preferences::default().apply(cx);
        start_locating(cx);
    });
    let (_, cx) =
        cx.add_window_view(|_, cx| MuteControl::new(store.clone(), vec![PROJECT.to_owned()], cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("notification-mute-status").is_none());
    let before = now();
    click(cx, "Mute");
    click(cx, "4 hours");
    let after = now();
    let Some(Muted::Until(until)) = cx.read(|cx| mute_state(&store, cx)) else {
        panic!("a timed mute");
    };
    assert!(
        (before + 4 * HOUR_MS..=after + 4 * HOUR_MS).contains(&until),
        "four hours from the click"
    );
    until_window(cx, "the mute is saved", |_| {
        !fixture.saved_projects().is_empty()
    });
    let saved = fixture.saved_projects();
    assert_eq!(
        saved.last().expect("a saved mute")[PROJECT]["muted"]["until"].as_u64(),
        Some(until)
    );
    assert!(
        cx.debug_bounds("notification-mute-menu").is_none(),
        "picking closes the menu"
    );
    assert!(cx.debug_bounds("notification-mute-status").is_some());
    click(cx, "Resume notifications");
    until_window(cx, "resume lands", |cx| {
        mute_state(&store, cx) == Some(Muted::Off)
    });
    let resumed = cx.read(|cx| store.read(cx).preference(PROJECT).cloned());
    assert!(
        resumed
            .and_then(|preference| preference.resumed_at)
            .is_some()
    );
    assert!(cx.debug_bounds("notification-mute-status").is_none());
}

#[gpui::test]
fn mute_choices_and_custom_dismissals_restore_the_trigger(cx: &mut TestAppContext) {
    struct Host(Entity<MuteControl>, Entity<minicode_ui::Field>);
    impl gpui::Render for Host {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{InteractiveElement, ParentElement, Styled};
            gpui::div()
                .flex()
                .flex_col()
                .h_full()
                .on_key_down(minicode_ui::focus::traverse)
                .child(self.0.clone())
                .child(gpui::div().flex_1())
                .child(self.1.clone())
        }
    }
    let fixture = Fixture::new(cx);
    cx.update(|cx| {
        crate::settings::appearance::Preferences::default().apply(cx);
        minicode_ui::menu::bind_keys(cx);
        start_locating(cx);
    });
    let outside = cx.new(|cx| {
        let mut field = minicode_ui::Field::new(minicode_ui::FieldKind::SingleLine, cx);
        field.set_label("Outside mute form");
        field
    });
    let outside_view = outside.clone();
    let (_, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        Host(
            cx.new(|cx| MuteControl::new(fixture.store.clone(), vec![PROJECT.into()], cx)),
            outside_view,
        )
    });
    cx.simulate_resize(gpui::size(gpui::px(500.), gpui::px(900.)));
    cx.simulate_a11y_activation();
    let trigger_focused = |cx: &mut VisualTestContext| {
        minicode_launch::testing::render_frame(cx);
        cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("frame")
                .focused()
        })
        .is_some_and(|control| {
            control.name == "Mute notifications" || control.name == "Change mute duration"
        })
    };
    click(cx, "Mute");
    click(cx, "4 hours");
    assert!(trigger_focused(cx), "a preset returns focus to its trigger");
    click(cx, "Change mute duration");
    click(cx, "Choose date and time");
    click(cx, "Cancel");
    assert!(trigger_focused(cx), "custom Cancel restores its trigger");
    click(cx, "Change mute duration");
    click(cx, "Choose date and time");
    cx.simulate_keystrokes("escape");
    assert!(trigger_focused(cx), "custom Escape restores its trigger");
    click(cx, "Change mute duration");
    click(cx, "Choose date and time");
    click(cx, "Mute until then");
    assert!(
        trigger_focused(cx),
        "custom completion restores its trigger"
    );
    click(cx, "Resume notifications");
    assert!(
        trigger_focused(cx),
        "Resume restores the retained mute trigger"
    );
    click(cx, "Mute notifications");
    click(cx, "Choose date and time");
    click(cx, "Outside mute form");
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("notification-mute-custom").is_none());
    assert!(
        cx.update(|window, cx| {
            use gpui::Focusable;
            outside.read(cx).focus_handle(cx).is_focused(window)
        }),
        "outside dismissal must keep focus on the clicked field"
    );
}

#[gpui::test]
fn the_mute_calendar_month_controls_and_roving_day_are_keyboard_reachable(cx: &mut TestAppContext) {
    use minicode_app_core::testing::keyboard::tab_activate;
    let (workspace, cx, _fixture) = crate::workspace::linked_panels::tests::shell(cx);
    let today = Date::new(2030, 6, 15).expect("synthetic date");
    let picker = cx.update(|_, cx| {
        cx.new(|cx| {
            super::date_picker::DateTimePicker::new("2030-06-15T12:00".into(), today, None, cx)
        })
    });
    crate::workspace::linked_panels::tests::isolate_surface(&workspace, picker.clone().into(), cx);
    cx.simulate_a11y_activation();
    tab_activate(cx, "Button", "Next month", "enter");
    assert_eq!(picker.read_with(cx, |picker, _| picker.month().month()), 7);
    tab_activate(cx, "Button", "Previous month", "space");
    assert_eq!(picker.read_with(cx, |picker, _| picker.month().month()), 6);
    tab_activate(cx, "Button", "2030-06-15", "enter");
    cx.simulate_keystrokes("right");
    minicode_launch::testing::render_frame(cx);
    let focused = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("frame")
            .focused()
    });
    assert_eq!(focused.expect("focused date").name, "2030-06-16");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        picker.read_with(cx, |picker, _| picker.value().to_owned()),
        "2030-06-16T12:00"
    );
    tab_activate(cx, "TextInput", "Time", "enter");
    tab_activate(cx, "Button", "2030-06-16", "space");
}

fn until_window(cx: &mut VisualTestContext, label: &str, ready: impl Fn(&App) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        cx.run_until_parked();
        if cx.read(|cx| ready(cx)) {
            return;
        }
        assert!(Instant::now() < deadline, "{label} within 20 seconds");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn type_time(form: &Entity<MuteDateForm>, day: Date, time: &str, cx: &mut TestAppContext) {
    let picker = form.read_with(cx, |form, _| form.picker().clone());
    picker.update(cx, |picker, cx| picker.pick(day, cx));
    let field = picker.read_with(cx, |picker, _| picker.time_field().clone());
    field.update(cx, |field, cx| {
        field.set_text(time, cx);
        cx.emit(FieldEvent::Changed);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn the_custom_date_refuses_a_past_or_malformed_time_and_mutes_until_a_future_one(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new(cx);
    let store = fixture.store.clone();
    let ids = vec![PROJECT.to_owned()];
    let form = cx.new(|cx| MuteDateForm::new(store.clone(), ids, cx));
    let events = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = events.clone();
    cx.update(|cx| {
        cx.subscribe(&form, move |_, event: &FormEvent, _| {
            seen.lock().expect("form events").push(*event);
        })
        .detach();
    });
    let tz = cx.read(|cx| app_clock(cx).tz);
    let today = local_day(now() as i64, &tz).expect("today");
    let yesterday = today.yesterday().expect("a day before");
    let tomorrow = today.tomorrow().expect("a day after");

    type_time(&form, tomorrow, "25:00", cx);
    form.update(cx, |form, cx| form.submit(cx));
    assert_eq!(
        form.read_with(cx, |form, _| form.error()),
        Some(super::mute::INVALID)
    );

    type_time(&form, yesterday, "12:00", cx);
    assert_eq!(
        form.read_with(cx, |form, _| form.error()),
        None,
        "typing clears the error"
    );
    form.update(cx, |form, cx| form.submit(cx));
    assert_eq!(form.read_with(cx, |form, _| form.error()), Some(PAST));
    assert_eq!(cx.read(|cx| mute_state(&store, cx)), None);
    assert!(events.lock().expect("form events").is_empty());

    type_time(&form, tomorrow, "12:00", cx);
    form.update(cx, |form, cx| form.submit(cx));
    let value = to_local(
        parse_local(
            &format!(
                "{}T12:00",
                minicode_app_client::rules::calendar::date_key(tomorrow)
            ),
            &tz,
        )
        .expect("a valid time"),
        &tz,
    );
    let Some(Muted::Until(deadline)) = cx.read(|cx| mute_state(&store, cx)) else {
        panic!("a timed mute");
    };
    assert_eq!(to_local(deadline as i64, &tz), value);
    assert_eq!(*events.lock().expect("form events"), [FormEvent::Done]);
    until(cx, "the mute is saved", |_| {
        fixture
            .saved_projects()
            .last()
            .is_some_and(|saved| saved[PROJECT]["muted"]["until"].as_u64() == Some(deadline))
    });
}

#[gpui::test]
fn a_local_project_lists_only_its_agent_categories_and_a_switch_saves_its_choice(
    cx: &mut TestAppContext,
) {
    use super::settings::{ProjectNotificationSettings, summary};
    use minicode_connection::minicode_protocol::settings::NotificationCategory;
    let fixture = Fixture::new(cx);
    let store = fixture.store.clone();
    cx.update(|cx| {
        crate::settings::appearance::Preferences::default().apply(cx);
        start_locating(cx);
    });
    let (page, cx) =
        cx.add_window_view(|_, cx| ProjectNotificationSettings::new(store.clone(), cx));
    page.update(cx, |page, cx| {
        page.set_paths(vec!["/work/notify".to_owned()], cx)
    });
    cx.run_until_parked();
    let project = cx.read(|cx| page.read(cx).projects(cx)).remove(0);
    assert_eq!(project.id, PROJECT);
    assert_eq!(
        cx.read(|cx| summary(&project, store.read(cx), now(), &Default::default())),
        "Local project · All categories enabled"
    );
    let row = cx
        .debug_bounds(format!("project-notifications-{PROJECT}").leak())
        .expect("the project row");
    cx.simulate_click(row.center(), Modifiers::none());
    cx.run_until_parked();
    let switch = |category: &str| -> &'static str {
        format!("project-notifications-{PROJECT}-{category}").leak()
    };
    assert!(cx.debug_bounds(switch("PullRequests")).is_none());
    assert!(cx.debug_bounds(switch("Issues")).is_none());
    let finished = cx
        .debug_bounds(switch("AgentFinished"))
        .expect("the agent finished switch");
    cx.simulate_click(finished.center(), Modifiers::none());
    until_window(cx, "the category choice lands", |cx| {
        store
            .read(cx)
            .preference(PROJECT)
            .is_some_and(|preference| preference.disabled == [NotificationCategory::AgentFinished])
    });
    assert_eq!(
        cx.read(|cx| summary(&project, store.read(cx), now(), &Default::default())),
        "Local project · 2 of 3 enabled"
    );
    until_window(cx, "the choice is saved", |_| {
        fixture
            .saved_projects()
            .last()
            .is_some_and(|saved| saved[PROJECT]["disabled"] == serde_json::json!(["agentFinished"]))
    });
}

fn hover(cx: &mut VisualTestContext, label: &str) {
    let bounds = minicode_launch::testing::locate(cx, &Find::Label(label.to_owned()), None)
        .unwrap_or_else(|| panic!("{label} on screen"))
        .bounds;
    cx.simulate_mouse_move(bounds.center(), None, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn the_project_menu_mutes_its_project_and_opens_the_date_form_for_a_custom_time(
    cx: &mut TestAppContext,
) {
    use gpui::{point, px};
    use minicode_files::desktop_os::DesktopOs;
    use minicode_files::project_menu::ProjectMenu;
    let fixture = Fixture::new(cx);
    let store = fixture.store.clone();
    cx.update(|cx| {
        crate::settings::appearance::Preferences::default().apply(cx);
        minicode_ui::menu::bind_keys(cx);
        start_locating(cx);
        cx.set_global(DesktopOs {
            copy_file: Arc::new(|_| Ok(())),
            list_editors: Arc::new(Vec::new),
            open_editor: Arc::new(|_, _| Ok(())),
        });
    });
    let (menu, cx) =
        cx.add_window_view(|_, _| ProjectMenu::with_mute(super::mute::project_mute_menu()));
    let open = |cx: &mut VisualTestContext| {
        menu.update(cx, |menu, cx| {
            menu.open("/work/notify", point(px(5.), px(5.)), cx)
        });
        cx.run_until_parked();
    };
    open(cx);
    hover(cx, "Mute notifications");
    click(cx, "8 hours");
    assert!(matches!(
        cx.read(|cx| mute_state(&store, cx)),
        Some(Muted::Until(_))
    ));
    assert!(!cx.read(|cx| menu.read(cx).is_open()));
    open(cx);
    hover(cx, "Mute notifications");
    click(cx, "Choose date and time");
    assert!(!cx.read(|cx| menu.read(cx).is_open()));
    assert!(cx.debug_bounds("project-mute-custom").is_some());
    cx.simulate_a11y_activation();
    cx.update(|window, cx| {
        window.refresh();
        window.simulate_next_frame(cx);
    });
    let named = cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window).is_some_and(|tree| {
            tree.controls().iter().any(|control| {
                control.role == "Dialog" && control.name == "Mute project notifications"
            })
        })
    });
    assert!(
        named,
        "the date form is the Mute project notifications dialog"
    );
    click(cx, "Cancel");
    assert!(cx.debug_bounds("project-mute-custom").is_none());
}

#[gpui::test]
fn a_remote_project_menu_mutes_it_and_the_settings_target_expands_its_card(
    cx: &mut TestAppContext,
) {
    use super::settings::{ProjectNotificationSettings, request_target};
    use gpui::{point, px};
    use minicode_files::project_menu::ProjectMenu;
    let fixture = Fixture::new(cx);
    let store = fixture.store.clone();
    cx.update(|cx| {
        crate::settings::appearance::Preferences::default().apply(cx);
        minicode_ui::menu::bind_keys(cx);
        start_locating(cx);
    });
    let remote = "remote://m2/work/app";
    let (menu, cx) =
        cx.add_window_view(|_, _| ProjectMenu::with_mute(super::mute::project_mute_menu()));
    menu.update(cx, |menu, cx| menu.open(remote, point(px(5.), px(5.)), cx));
    cx.run_until_parked();
    assert!(
        cx.read(|cx| find(located(cx), &Find::Label("Reveal in Finder".into()), None).is_none()),
        "no reveal for another machine's folder"
    );
    hover(cx, "Mute notifications");
    click(cx, "Until resumed");
    let id = cx.read(|cx| store.read(cx).project_for(remote).expect("a project").id);
    assert_eq!(
        cx.read(|cx| store.read(cx).preference(&id).map(muted)),
        Some(Muted::Forever)
    );
    cx.update(|_, cx| request_target(remote, cx));
    let page = cx.update(|_, cx| cx.new(|cx| ProjectNotificationSettings::new(store.clone(), cx)));
    assert_eq!(
        cx.read(|cx| page.read(cx).expanded().map(str::to_owned)),
        Some(id.clone())
    );
    assert!(cx.read(|cx| {
        page.read(cx)
            .projects(cx)
            .iter()
            .any(|project| project.id == id)
    }));
}

#[gpui::test]
fn an_edit_before_the_preferences_load_says_why_and_never_overwrites_them(cx: &mut TestAppContext) {
    use minicode_app_client::rules::notification_prefs::MuteChange;
    use minicode_connection::minicode_protocol::settings::{
        NotificationSource, NotificationSourceKind,
    };
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("mock client runtime");
    let server = serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let (options, sent) = observed(crate::app::client_options());
    let machines = cx.new(|_| Machines::new(runtime.handle().clone(), options));
    let machine = cx.update(|cx| Machine::local(machines, source, cx));
    until(cx, "mock connection opens", |cx| {
        matches!(machine.status(cx), Some(MachineStatus::Open { .. }))
    });
    let store = cx.update(|cx| {
        let store = install(machine, cx);
        store.update(cx, |store, cx| {
            assert!(!store.loaded());
            store.mute(&[PROJECT.to_owned()], MuteChange::Forever, cx);
            let error = store.error().unwrap_or_default().to_owned();
            assert!(error.contains("hasn't loaded yet"), "{error:?}");
            store.remember(
                &[NotificationSource {
                    id: PROJECT.into(),
                    name: "notify".into(),
                    detail: "/work/notify".into(),
                    kind: NotificationSourceKind::Local,
                    paths: vec!["/work/notify".into()],
                }],
                cx,
            );
            assert!(store.catalog().is_empty());
            assert!(store.preference(PROJECT).is_none());
        });
        store
    });
    until(cx, "notification settings arrive", |cx| {
        store.read(cx).loaded()
    });
    let writes = sent
        .frames
        .lock()
        .expect("outgoing mock frames")
        .iter()
        .filter(|frame| frame.contains("\"settings.set\""))
        .count();
    assert_eq!(
        writes, 0,
        "nothing was written before the machine's copy loaded"
    );
    store.update(cx, |store, cx| {
        store.mute(&[PROJECT.to_owned()], MuteChange::Forever, cx)
    });
    until(cx, "the loaded store saves the mute", |cx| {
        store.read(cx).error().is_none() && store.read(cx).is_muted(PROJECT)
    });
}
