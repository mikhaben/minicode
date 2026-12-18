use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use futures::channel::mpsc;
use gpui::{
    AnyWindowHandle, App, Context, Entity, Global, IntoElement, Render, Subscription, Task,
    WeakEntity, Window, div, prelude::*,
};
use minibot_native::notify::{BANNER_TITLE, MiniPresentation};
use minibot_native::settings::DevicePreferences;
use minicode_connection::machines::Machines;
use minicode_desktop_notifications::NotificationConfig;
use minicode_notifications::desktop::{DesktopNotifier, SilentNotifier};
use minicode_notifications::input_activity::InputActivity;
use minicode_notifications::machines::{
    MachineNotifications, MachinesPort, NotificationEvent, Notifier, NotifyState, SessionRef,
};
use minicode_notifications::{AlertToggles, Permission};

use super::MiniApp;
use crate::live::Live;

const CONFIG: NotificationConfig = NotificationConfig {
    app_name: BANNER_TITLE,
    icon: "mini",
    category: "minibot.session",
    click_event: "minibot:notification-click",
    backend_click_event: "minibot:backend-notification-click",
};

pub struct Effects {
    pub notifier: Arc<dyn Notifier>,
    pub clicks: Option<mpsc::UnboundedReceiver<()>>,
}

impl Effects {
    pub fn silent() -> Self {
        Self {
            notifier: Arc::new(SilentNotifier),
            clicks: None,
        }
    }

    pub fn system() -> Self {
        let (notifier, clicks) = DesktopNotifier::start(CONFIG);
        Self {
            notifier,
            clicks: Some(clicks),
        }
    }
}

struct Current(WeakEntity<MachineNotifications>);

impl Global for Current {}

pub fn permission(cx: &App) -> Permission {
    cx.try_global::<Current>()
        .and_then(|current| current.0.upgrade())
        .map_or(Permission::Prompt, |notifications| {
            notifications.read(cx).permission()
        })
}

pub fn request_permission(cx: &mut App) -> Task<Permission> {
    let Some(notifications) = cx
        .try_global::<Current>()
        .and_then(|current| current.0.upgrade())
    else {
        return Task::ready(Permission::Unsupported);
    };
    notifications.update(cx, |notifications, cx| notifications.request_permission(cx))
}

fn alerts(preferences: &DevicePreferences) -> AlertToggles {
    let on = |key: &str| preferences.alerts.get(key).copied().unwrap_or(true);
    AlertToggles {
        attention: on("attention"),
        finished: on("finished"),
        automations: on("automations"),
    }
}

fn on_screen(app: &MiniApp, environment: &str, cx: &App) -> Vec<SessionRef> {
    let tabbed = app.sides.tabbed(app.preferences.side_chats);
    let front = app.sides.active().filter(|_| tabbed);
    let home = app
        .live
        .read(cx)
        .home_id()
        .filter(|_| front.is_none())
        .map(str::to_owned);
    let views = match front {
        Some(view) => std::slice::from_ref(view),
        None => app.sides.expanded(),
    };
    home.into_iter()
        .chain(views.iter().filter_map(|view| match view {
            crate::side_column::SideView::Session(session_id) => Some(session_id.clone()),
            crate::side_column::SideView::Card(_) => None,
        }))
        .map(|session_id| SessionRef {
            environment_id: environment.to_owned(),
            session_id,
        })
        .collect()
}

pub fn layer(app: &MiniApp, window: &mut Window, cx: &mut Context<MiniApp>) -> impl IntoElement {
    let (machines, environment) = match app.live.read(cx).machine() {
        Some((machines, id)) => (Some(machines), id.0),
        None => (None, String::new()),
    };
    let state = NotifyState {
        enabled: app.preferences.notifications_enabled,
        alerts: alerts(&app.preferences),
        focused: window.is_window_active(),
        on_screen: on_screen(app, &environment, cx),
    };
    let open = machines
        .as_ref()
        .map(|machines| MachinesPort::open_machines(machines.read(cx)))
        .unwrap_or_default();
    let host = app.notifications.clone();
    host.update(cx, |host, cx| host.apply(machines, state, open, cx));
    host
}

pub(super) struct NotifyHost {
    owner: WeakEntity<MiniApp>,
    window: AnyWindowHandle,
    live: Entity<Live>,
    notifications: Option<Entity<MachineNotifications>>,
    activity: Option<Rc<InputActivity>>,
    subscriptions: Vec<Subscription>,
    effects: Option<Effects>,
}

impl NotifyHost {
    pub(super) fn new(
        owner: WeakEntity<MiniApp>,
        live: Entity<Live>,
        effects: Effects,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let activation = cx.observe_window_activation(window, |host: &mut Self, window, cx| {
            let focused = window.is_window_active();
            if let Some(notifications) = &host.notifications {
                notifications.update(cx, |notifications, cx| {
                    let mut state = notifications.state();
                    state.focused = focused;
                    notifications.set_state(state, cx);
                });
            }
        });
        Self {
            owner,
            window: window.window_handle(),
            live,
            notifications: None,
            activity: None,
            subscriptions: vec![activation],
            effects: Some(effects),
        }
    }

    fn apply(
        &mut self,
        machines: Option<Entity<Machines>>,
        state: NotifyState,
        open: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if self.notifications.is_none()
            && let Some(machines) = machines
        {
            self.start(machines, cx);
        }
        let Some(notifications) = &self.notifications else {
            return;
        };
        notifications.update(cx, |notifications, cx| {
            if notifications.state() != state {
                notifications.set_state(state, cx);
            }
            if notifications.attached() != sorted(open.clone()) {
                notifications.sync(&open, cx);
            }
        });
    }

    fn start(&mut self, machines: Entity<Machines>, cx: &mut Context<Self>) {
        let Effects { notifier, clicks } = self
            .effects
            .take()
            .expect("notification delivery starts once");
        let notifications = cx.new(|cx| {
            MachineNotifications::new(
                Rc::new(MachinesPort::new(machines)),
                notifier,
                Rc::new(MiniPresentation),
                None,
                clicks,
                cx,
            )
        });
        cx.set_global(Current(notifications.downgrade()));
        let weak = notifications.downgrade();
        let activity = InputActivity::new(Rc::new(Instant::now), move |cx| {
            if let Some(notifications) = weak.upgrade() {
                notifications.read(cx).focus_all(cx);
            }
        });
        self.subscriptions
            .push(cx.subscribe(&notifications, Self::event));
        self.subscriptions
            .push(activity.observe_keys(self.window.window_id(), cx));
        self.notifications = Some(notifications);
        self.activity = Some(activity);
    }

    fn event(
        &mut self,
        _: Entity<MachineNotifications>,
        event: &NotificationEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            NotificationEvent::Open(target) => {
                let target = target.clone();
                let owner = self.owner.clone();
                let _ = self.window.update(cx, |_, window, cx| {
                    window.activate_window();
                    let _ = owner.update(cx, |app, cx| {
                        app.open_banner(target.environment_id, target.session_id, window, cx);
                    });
                });
            }
            NotificationEvent::Error(error) => {
                let error = error.clone();
                self.live.update(cx, |live, cx| {
                    live.failure = Some(error);
                    cx.notify();
                });
            }
            NotificationEvent::Permission(permission) => {
                let _ = self.owner.update(cx, |app, cx| {
                    app.settings.update(cx, |settings, cx| {
                        settings.permission_changed(*permission, cx)
                    });
                });
            }
            NotificationEvent::Inbox(_) | NotificationEvent::OpenAutomation { .. } => {}
        }
    }
}

fn sorted(mut ids: Vec<String>) -> Vec<String> {
    ids.sort();
    ids
}

impl Render for NotifyHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().children(self.activity.as_ref().map(|activity| activity.listener()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn an_injected_notifier_survives_rerenders_and_a_machine_arriving_later(
        cx: &mut gpui::TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("isolated settings");
        minibot_native::settings::DeviceStore::new(root.path())
            .write(&minibot_native::settings::DevicePreferences {
                notifications_enabled: true,
                ..Default::default()
            })
            .expect("synthetic notification preferences");
        let runtime = minicode_connection::runtime().expect("connection runtime");
        let handle = runtime.handle().clone();
        let (app, cx) = cx.add_window_view(|window, cx| {
            MiniApp::new(
                minicode_launch::Launch {
                    data_root: root.path().to_owned(),
                    mock: None,
                    platform_state: None,
                    screenshot: None,
                    drive: None,
                    launch_probe: None,
                },
                None,
                crate::store::ThemeMode::System,
                crate::platform::platform_state(None).expect("default platform state"),
                runtime,
                Effects::silent(),
                window,
                cx,
            )
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            let host = app.read(cx).notifications.clone();
            host.update(cx, |host, cx| {
                host.apply(None, NotifyState::default(), Vec::new(), cx);
                let machines = cx.new(|_| Machines::new(handle, crate::live::options(None)));
                for _ in 0..2 {
                    host.apply(
                        Some(machines.clone()),
                        NotifyState::default(),
                        Vec::new(),
                        cx,
                    );
                }
            });
        });
        cx.run_until_parked();
        cx.update(|_, cx| {
            assert_eq!(permission(cx), Permission::Unsupported);
        });
        app.update(cx, |app, cx| {
            app.open_settings(minibot_native::settings::Page::Notifications, cx)
        });
        let notifications = app.read_with(cx, |app, cx| {
            app.notifications
                .read(cx)
                .notifications
                .clone()
                .expect("delivery started")
        });
        notifications.update(cx, |_, cx| {
            cx.emit(NotificationEvent::Permission(Permission::Denied))
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("notification-settings").is_some(),
            "a denied permission reaches bare Settings"
        );
        notifications.update(cx, |_, cx| {
            cx.emit(NotificationEvent::Permission(Permission::Granted))
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("notification-settings").is_none(),
            "the stale permission-needed action disappears"
        );
    }
}
