use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::channel::mpsc;
use gpui::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, Modifiers, ParentElement,
    Render, ScrollDelta, ScrollWheelEvent, Styled, Subscription, Task, TestAppContext, Window, div,
    point, px,
};
use minicode_connection::minicode_protocol::Namespace;
use minicode_connection::minicode_protocol::notifications::{Notification, NotificationKind};
use minicode_notifications::input_activity::InputActivity;
use minicode_notifications::machines::{
    Banner, MachineNotifications, MachinePort, NotificationEvent, Notifier, NotifyState, Rows,
    SessionRef,
};
use minicode_notifications::{AlertToggles, Permission};

#[derive(Default)]
struct Server {
    rows: HashMap<String, Vec<Notification>>,
    claimed: HashSet<(String, String)>,
    feeds: HashMap<String, mpsc::UnboundedSender<Vec<Notification>>>,
}

impl Server {
    fn publish(&mut self, env: &str) {
        let pending: Vec<Notification> = self.rows[env]
            .iter()
            .filter(|row| row.open_consumed_at.is_none())
            .filter(|row| {
                row.opened_at.is_some() || !self.claimed.contains(&(env.into(), row.id.clone()))
            })
            .cloned()
            .collect();
        if let Some(feed) = self.feeds.get(env) {
            let _ = feed.unbounded_send(pending);
        }
    }
}

#[derive(Clone, Default)]
struct FakePort {
    server: Rc<RefCell<Server>>,
    focused: Rc<RefCell<Vec<String>>>,
}

impl FakePort {
    fn add(&self, env: &str, row: Notification) {
        let mut server = self.server.borrow_mut();
        server.rows.entry(env.into()).or_default().push(row);
        server.publish(env);
    }

    fn republish(&self, env: &str) {
        self.server.borrow_mut().publish(env);
    }
}

impl MachinePort for FakePort {
    fn namespace(&self, _: &str, _: &App) -> Option<Namespace> {
        Some(Namespace::Dev)
    }

    fn claim(
        &self,
        env: &str,
        ids: Vec<String>,
        _: &App,
    ) -> Task<Result<Vec<Notification>, String>> {
        let mut server = self.server.borrow_mut();
        let won: Vec<Notification> = server.rows[env]
            .iter()
            .filter(|row| ids.contains(&row.id))
            .filter(|row| !server.claimed.contains(&(env.into(), row.id.clone())))
            .cloned()
            .collect();
        for row in &won {
            server.claimed.insert((env.into(), row.id.clone()));
        }
        Task::ready(Ok(won))
    }

    fn consume_open(
        &self,
        env: &str,
        ids: Vec<String>,
        _: &App,
    ) -> Task<Result<Vec<Notification>, String>> {
        let mut server = self.server.borrow_mut();
        let mut consumed = Vec::new();
        for row in server.rows.get_mut(env).into_iter().flatten() {
            if ids.contains(&row.id) && row.opened_at.is_some() && row.open_consumed_at.is_none() {
                row.open_consumed_at = Some(3);
                consumed.push(row.clone());
            }
        }
        Task::ready(Ok(consumed))
    }

    fn open(&self, env: &str, id: String, _: &App) -> Task<Result<(), String>> {
        let mut server = self.server.borrow_mut();
        for row in server.rows.get_mut(env).into_iter().flatten() {
            if row.id == id {
                row.opened_at.get_or_insert(2);
            }
        }
        server.publish(env);
        Task::ready(Ok(()))
    }

    fn focus(&self, env: &str, _: &App) {
        self.focused.borrow_mut().push(env.into());
    }

    fn rows(&self, env: &str, _: &App) -> Option<Rows> {
        let (sender, receiver) = mpsc::unbounded();
        let mut server = self.server.borrow_mut();
        server.feeds.insert(env.into(), sender);
        server.rows.entry(env.into()).or_default();
        server.publish(env);
        Some(Box::pin(receiver))
    }
}

#[derive(Default)]
struct FakeNotifier {
    shown: Mutex<Vec<Banner>>,
    clicked: Mutex<Vec<String>>,
}

impl Notifier for FakeNotifier {
    fn permission(&self) -> Permission {
        Permission::Granted
    }

    fn request_permission(&self) -> Permission {
        Permission::Granted
    }

    fn show(&self, banner: &Banner) -> Result<(), String> {
        self.shown.lock().expect("shown").push(banner.clone());
        Ok(())
    }

    fn take_open(&self, namespace: Namespace) -> Result<Vec<String>, String> {
        let prefix = format!("backend-notification:{}:", namespace.as_str());
        Ok(self
            .clicked
            .lock()
            .expect("clicked")
            .drain(..)
            .filter_map(|identifier| identifier.strip_prefix(&prefix).map(str::to_owned))
            .collect())
    }
}

impl FakeNotifier {
    fn subtitles(&self) -> Vec<String> {
        self.shown
            .lock()
            .expect("shown")
            .iter()
            .map(|banner| banner.subtitle.clone())
            .collect()
    }
}

fn row(id: &str, kind: NotificationKind, session: &str) -> Notification {
    Notification {
        id: id.into(),
        kind,
        session_id: Some(session.into()),
        project_id: None,
        category: None,
        title: format!("{id} title"),
        body: Some("Done".into()),
        created_at: 1,
        acknowledged_at: None,
        opened_at: None,
        open_consumed_at: None,
    }
}

fn on(env: &str, session: &str) -> SessionRef {
    SessionRef {
        environment_id: env.into(),
        session_id: session.into(),
    }
}

struct Rig {
    port: FakePort,
    notifier: Arc<FakeNotifier>,
    clicks: mpsc::UnboundedSender<()>,
    notifications: Entity<MachineNotifications>,
    events: Rc<RefCell<Vec<NotificationEvent>>>,
    _events: Subscription,
}

fn rig(cx: &mut TestAppContext, state: NotifyState, machines: &[&str]) -> Rig {
    let port = FakePort::default();
    let notifier = Arc::new(FakeNotifier::default());
    let (clicks, received) = mpsc::unbounded();
    let notifications = cx.new(|cx| {
        MachineNotifications::new(
            Rc::new(port.clone()),
            notifier.clone(),
            Rc::new(minibot_native::notify::MiniPresentation),
            None,
            Some(received),
            cx,
        )
    });
    let events: Rc<RefCell<Vec<NotificationEvent>>> = Rc::default();
    let recorded = events.clone();
    let subscription = cx.update(|cx| {
        cx.subscribe(&notifications, move |_, event: &NotificationEvent, _| {
            recorded.borrow_mut().push(event.clone())
        })
    });
    let ids: Vec<String> = machines.iter().map(|id| (*id).to_owned()).collect();
    notifications.update(cx, |notifications, cx| {
        notifications.set_state(state, cx);
        notifications.sync(&ids, cx);
    });
    cx.run_until_parked();
    Rig {
        port,
        notifier,
        clicks,
        notifications,
        events,
        _events: subscription,
    }
}

fn watching(focused: bool, on_screen: Vec<SessionRef>) -> NotifyState {
    NotifyState {
        enabled: true,
        alerts: AlertToggles::ALL,
        focused,
        on_screen,
    }
}

#[gpui::test]
fn a_focused_window_on_x_posts_only_the_turn_that_ended_on_y(cx: &mut TestAppContext) {
    let rig = rig(cx, watching(true, vec![on("a", "x")]), &["a"]);
    rig.port
        .add("a", row("ended-x", NotificationKind::Finished, "x"));
    rig.port
        .add("a", row("ended-y", NotificationKind::Finished, "y"));
    cx.run_until_parked();
    assert_eq!(rig.notifier.subtitles(), ["ended-y title"]);
    let shown = rig.notifier.shown.lock().expect("shown")[0].clone();
    assert_eq!(shown.title, "Mini");
    assert_eq!(
        shown.identifier,
        "backend-notification:dev:remote:a:ended-y"
    );
    assert_eq!(*rig.port.focused.borrow(), ["a"]);
}

#[gpui::test]
fn a_hidden_window_posts_the_session_it_shows_once(cx: &mut TestAppContext) {
    let rig = rig(cx, watching(false, vec![on("a", "x")]), &["a"]);
    rig.port
        .add("a", row("ended-x", NotificationKind::Finished, "x"));
    cx.run_until_parked();
    rig.port.republish("a");
    cx.run_until_parked();
    assert_eq!(rig.notifier.subtitles(), ["ended-x title"]);
}

#[gpui::test]
fn a_reconnect_reposts_nothing(cx: &mut TestAppContext) {
    let rig = rig(cx, watching(false, Vec::new()), &["a"]);
    rig.port
        .add("a", row("ended-x", NotificationKind::Finished, "x"));
    cx.run_until_parked();
    rig.notifications
        .update(cx, |notifications, cx| notifications.sync(&[], cx));
    cx.run_until_parked();
    rig.notifications.update(cx, |notifications, cx| {
        notifications.sync(&["a".into()], cx)
    });
    cx.run_until_parked();
    rig.port.republish("a");
    cx.run_until_parked();
    assert_eq!(rig.notifier.subtitles(), ["ended-x title"]);
}

#[gpui::test]
fn with_two_machines_sharing_a_session_id_a_click_opens_the_clicked_machines_session(
    cx: &mut TestAppContext,
) {
    let rig = rig(cx, watching(true, vec![on("a", "same")]), &["a", "b"]);
    rig.port
        .add("b", row("ended-b", NotificationKind::Finished, "same"));
    cx.run_until_parked();
    assert_eq!(
        rig.notifier.subtitles(),
        ["ended-b title"],
        "the window shows a's session, not b's"
    );
    rig.notifier
        .clicked
        .lock()
        .expect("clicked")
        .push("backend-notification:dev:remote:b:ended-b".into());
    rig.clicks.unbounded_send(()).expect("clicks open");
    cx.run_until_parked();
    assert_eq!(
        *rig.events.borrow(),
        [
            NotificationEvent::Permission(Permission::Granted),
            NotificationEvent::Open(on("b", "same"))
        ]
    );
}

#[gpui::test]
fn a_toggle_that_is_off_suppresses_its_class(cx: &mut TestAppContext) {
    let mut state = watching(false, Vec::new());
    state.alerts.finished = false;
    let rig = rig(cx, state, &["a"]);
    rig.port
        .add("a", row("ended", NotificationKind::Finished, "x"));
    rig.port
        .add("a", row("asks", NotificationKind::Approval, "x"));
    cx.run_until_parked();
    assert_eq!(rig.notifier.subtitles(), ["asks title"]);
}

struct Root {
    activity: Rc<InputActivity>,
    _keys: Subscription,
}

impl Render for Root {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.activity.listener()).child(
            div()
                .id("stops-moves")
                .size_full()
                .on_mouse_move(|_, _, cx| cx.stop_propagation()),
        )
    }
}

#[gpui::test]
fn input_reports_activity_only_while_active_and_at_most_every_30_seconds(cx: &mut TestAppContext) {
    let start = Instant::now();
    let now = Rc::new(Cell::new(start));
    let sends = Rc::new(Cell::new(0));
    let (_, cx) = cx.add_window_view(|window, cx| {
        let clock = now.clone();
        let counted = sends.clone();
        let activity = InputActivity::new(Rc::new(move || clock.get()), move |_| {
            counted.set(counted.get() + 1)
        });
        let keys = activity.observe_keys(window.window_handle().window_id(), cx);
        Root {
            activity,
            _keys: keys,
        }
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert!(cx.update(|window, _| window.is_window_active()));
    let at = |seconds: u64| start + Duration::from_secs(seconds);

    now.set(at(150));
    cx.run_until_parked();
    assert_eq!(
        sends.get(),
        0,
        "an active window with no input sends nothing"
    );

    cx.simulate_keystrokes("a");
    assert_eq!(sends.get(), 1, "a keystroke sends");

    now.set(at(160));
    cx.simulate_mouse_move(point(px(10.), px(10.)), None, Modifiers::none());
    now.set(at(170));
    cx.simulate_mouse_move(point(px(20.), px(20.)), None, Modifiers::none());
    assert_eq!(sends.get(), 1, "moves within 30 s send nothing more");

    now.set(at(181));
    cx.simulate_mouse_move(point(px(30.), px(30.)), None, Modifiers::none());
    assert_eq!(
        sends.get(),
        2,
        "a move a child stopped still reaches the reporter"
    );

    now.set(at(212));
    cx.simulate_event(ScrollWheelEvent {
        position: point(px(30.), px(30.)),
        delta: ScrollDelta::Pixels(point(px(0.), px(-40.))),
        ..ScrollWheelEvent::default()
    });
    assert_eq!(sends.get(), 3, "a wheel 30 s later sends again");

    cx.deactivate_window();
    now.set(at(300));
    cx.simulate_mouse_down(
        point(px(30.), px(30.)),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    assert_eq!(
        sends.get(),
        3,
        "a pointer-down in an inactive window sends nothing"
    );
}
