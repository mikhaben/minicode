use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use futures::StreamExt;
use futures::channel::mpsc;
use futures::future::LocalBoxFuture;
use futures::stream::LocalBoxStream;
use gpui::{App, AppContext, AsyncApp, BackgroundExecutor, Context, Entity, EventEmitter, Task};
use minicode_connection::link::MachineStatus;
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::Namespace;
use minicode_connection::minicode_protocol::automations::paused_alert_automation;
use minicode_connection::minicode_protocol::backend::{ClientFocus, ClientFocusParams};
use minicode_connection::minicode_protocol::notifications::{
    Notification, NotificationKind, NotificationsClaim, NotificationsClaimParams,
    NotificationsConsumeOpen, NotificationsConsumeOpenParams, NotificationsOpen,
    NotificationsOpenParams, NotificationsTopic, NotificationsTopicParams,
};

use crate::{
    AlertToggles, Claimed, Cue, Deliveries, Delivery, NotificationPresenter, NotificationShell,
    NotificationSource, Permission, ShouldNotify, Subject, present_notifications, should_notify,
};

pub const WINDOW_LABEL: &str = "main";

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SessionRef {
    pub environment_id: String,
    pub session_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Banner {
    pub identifier: String,
    pub title: String,
    pub subtitle: String,
    pub body: String,
    pub sound: bool,
}

pub trait Presentation {
    fn title(&self) -> &str;
    fn sound(&self) -> bool;
    fn project_id(&self, intent: &Notification, env: Option<&str>) -> Option<String> {
        let _ = env;
        intent.project_id.clone()
    }
    fn allows(&self, subject: &Subject) -> bool;
    fn play_cue(&self, cue: Cue, subject: &Subject) -> bool;
}

pub trait Notifier: Send + Sync {
    fn permission(&self) -> Permission;
    fn request_permission(&self) -> Permission;
    fn show(&self, banner: &Banner) -> Result<(), String>;
    fn take_open(&self, namespace: Namespace) -> Result<Vec<String>, String>;
}

pub type Rows = LocalBoxStream<'static, Vec<Notification>>;

pub trait MachinePort {
    fn namespace(&self, env: &str, cx: &App) -> Option<Namespace>;
    fn claim(
        &self,
        env: &str,
        ids: Vec<String>,
        cx: &App,
    ) -> Task<Result<Vec<Notification>, String>>;
    fn consume_open(
        &self,
        env: &str,
        ids: Vec<String>,
        cx: &App,
    ) -> Task<Result<Vec<Notification>, String>>;
    fn open(&self, env: &str, id: String, cx: &App) -> Task<Result<(), String>>;
    fn focus(&self, env: &str, cx: &App);
    fn rows(&self, env: &str, cx: &App) -> Option<Rows>;
}

pub struct MachinesPort {
    machines: Entity<Machines>,
}

impl MachinesPort {
    pub fn new(machines: Entity<Machines>) -> Self {
        Self { machines }
    }

    pub fn open_machines(machines: &Machines) -> Vec<String> {
        machines
            .machines()
            .filter(|(_, status)| matches!(status, MachineStatus::Open { .. }))
            .map(|(id, _)| id.0.clone())
            .collect()
    }
}

fn id(env: &str) -> MachineId {
    MachineId(env.to_owned())
}

impl MachinePort for MachinesPort {
    fn namespace(&self, env: &str, cx: &App) -> Option<Namespace> {
        match self.machines.read(cx).status(&id(env))? {
            MachineStatus::Open { welcome } => Some(welcome.namespace),
            _ => None,
        }
    }

    fn claim(
        &self,
        env: &str,
        ids: Vec<String>,
        cx: &App,
    ) -> Task<Result<Vec<Notification>, String>> {
        let request = self.machines.read(cx).request::<NotificationsClaim>(
            &id(env),
            NotificationsClaimParams { ids, app: None },
            cx,
        );
        cx.background_spawn(async move { request.await.map_err(|error| error.to_string()) })
    }

    fn consume_open(
        &self,
        env: &str,
        ids: Vec<String>,
        cx: &App,
    ) -> Task<Result<Vec<Notification>, String>> {
        let request = self.machines.read(cx).request::<NotificationsConsumeOpen>(
            &id(env),
            NotificationsConsumeOpenParams { ids, app: None },
            cx,
        );
        cx.background_spawn(async move { request.await.map_err(|error| error.to_string()) })
    }

    fn open(&self, env: &str, notification: String, cx: &App) -> Task<Result<(), String>> {
        let request = self.machines.read(cx).request::<NotificationsOpen>(
            &id(env),
            NotificationsOpenParams {
                id: notification,
                app: None,
            },
            cx,
        );
        cx.background_spawn(
            async move { request.await.map(drop).map_err(|error| error.to_string()) },
        )
    }

    fn focus(&self, env: &str, cx: &App) {
        self.machines
            .read(cx)
            .request::<ClientFocus>(
                &id(env),
                ClientFocusParams {
                    window: WINDOW_LABEL.into(),
                },
                cx,
            )
            .detach();
    }

    fn rows(&self, env: &str, cx: &App) -> Option<Rows> {
        let subscription = self
            .machines
            .read(cx)
            .subscribe::<NotificationsTopic>(&id(env), NotificationsTopicParams { app: None })
            .ok()?;
        Some(Box::pin(futures::stream::unfold(
            subscription,
            |mut subscription| async move {
                loop {
                    match subscription.next().await? {
                        Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                            return Some((data, subscription));
                        }
                        Ok(_) | Err(_) => continue,
                    }
                }
            },
        )))
    }
}

pub fn session_visible(
    intent: &Notification,
    environment_id: &str,
    on_screen: &[SessionRef],
) -> bool {
    intent.kind == NotificationKind::Inbox
        || intent.session_id.as_ref().is_some_and(|session_id| {
            on_screen.iter().any(|shown| {
                shown.environment_id == environment_id && shown.session_id == *session_id
            })
        })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotifyState {
    pub enabled: bool,
    pub alerts: AlertToggles,
    pub focused: bool,
    pub on_screen: Vec<SessionRef>,
}

impl Default for NotifyState {
    fn default() -> Self {
        Self {
            enabled: false,
            alerts: AlertToggles::ALL,
            focused: false,
            on_screen: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotificationEvent {
    Open(SessionRef),
    OpenAutomation {
        environment_id: String,
        automation_id: String,
    },
    Inbox(Notification),
    Error(String),
    Permission(Permission),
}

struct Shared {
    state: RefCell<NotifyState>,
    permission: Cell<Permission>,
    namespaces: RefCell<HashMap<String, Namespace>>,
    attached: RefCell<HashSet<String>>,
    notifier: Arc<dyn Notifier>,
    presentation: Rc<dyn Presentation>,
    local: Option<String>,
    background: BackgroundExecutor,
    events: mpsc::UnboundedSender<NotificationEvent>,
}

impl Shared {
    fn remote<'a>(&self, env: &'a str) -> Option<&'a str> {
        (self.local.as_deref() != Some(env)).then_some(env)
    }
}

struct MachineSource {
    env: String,
    port: Rc<dyn MachinePort>,
    shared: Rc<Shared>,
    cx: AsyncApp,
}

impl NotificationSource for MachineSource {
    fn env(&self) -> Option<&str> {
        self.shared.remote(&self.env)
    }

    fn namespace(&self) -> Option<Namespace> {
        self.shared.namespaces.borrow().get(&self.env).copied()
    }

    fn claim(
        &self,
        ids: Vec<String>,
    ) -> LocalBoxFuture<'static, Result<Vec<Notification>, String>> {
        let (port, env, cx) = (self.port.clone(), self.env.clone(), self.cx.clone());
        Box::pin(async move { cx.update(|cx| port.claim(&env, ids, cx)).await })
    }

    fn consume_open(
        &self,
        ids: Vec<String>,
    ) -> LocalBoxFuture<'static, Result<Vec<Notification>, String>> {
        let (port, env, cx) = (self.port.clone(), self.env.clone(), self.cx.clone());
        Box::pin(async move { cx.update(|cx| port.consume_open(&env, ids, cx)).await })
    }

    fn open(&self, id: String) -> LocalBoxFuture<'static, Result<(), String>> {
        let (port, env, cx) = (self.port.clone(), self.env.clone(), self.cx.clone());
        Box::pin(async move { cx.update(|cx| port.open(&env, id, cx)).await })
    }
}

struct MachineShell {
    env: String,
    shared: Rc<Shared>,
}

struct Presenter {
    env: String,
    shared: Rc<Shared>,
}

impl NotificationPresenter for Presenter {
    fn allows(&self, subject: &Subject) -> bool {
        self.shared.presentation.allows(subject)
    }

    fn banner_allowed(&self, intent: &Notification) -> bool {
        let state = self.shared.state.borrow();
        should_notify(ShouldNotify {
            enabled: state.enabled,
            permission: self.shared.permission.get(),
            window_focused: state.focused,
            session_visible: session_visible(intent, &self.env, &state.on_screen),
            alerts: state.alerts,
            kind: intent.kind,
            category: intent.category,
        })
    }

    fn banner<'a>(
        &'a self,
        intent: &'a Notification,
        identifier: &'a str,
    ) -> LocalBoxFuture<'a, Result<(), String>> {
        let presentation = &self.shared.presentation;
        let banner = Banner {
            identifier: identifier.to_owned(),
            title: presentation.title().to_owned(),
            subtitle: intent.title.clone(),
            body: intent.body.clone().unwrap_or_default(),
            sound: presentation.sound(),
        };
        let notifier = self.shared.notifier.clone();
        Box::pin(
            self.shared
                .background
                .spawn(async move { notifier.show(&banner) }),
        )
    }

    fn play_cue(&self, cue: Cue, subject: &Subject) -> bool {
        self.shared.presentation.play_cue(cue, subject)
    }
}

impl NotificationShell for MachineShell {
    fn take_open(
        &self,
        namespace: Namespace,
    ) -> LocalBoxFuture<'static, Result<Vec<String>, String>> {
        let notifier = self.shared.notifier.clone();
        Box::pin(
            self.shared
                .background
                .spawn(async move { notifier.take_open(namespace) }),
        )
    }

    fn show(
        &self,
        batch: Vec<Claimed>,
        _: Option<String>,
    ) -> LocalBoxFuture<'static, Result<(), String>> {
        let presenter = Presenter {
            env: self.env.clone(),
            shared: self.shared.clone(),
        };
        let presentation = self.shared.presentation.clone();
        let remote = self.shared.remote(&self.env).map(str::to_owned);
        Box::pin(async move {
            let batch: Vec<(Notification, String)> = batch
                .into_iter()
                .map(|claimed| {
                    let project_id = presentation.project_id(&claimed.intent, remote.as_deref());
                    (
                        Notification {
                            project_id,
                            ..claimed.intent
                        },
                        claimed.identifier,
                    )
                })
                .collect();
            present_notifications(&batch, &presenter).await;
            Ok(())
        })
    }

    fn open(
        &self,
        intent: Notification,
        _: Option<String>,
    ) -> LocalBoxFuture<'static, Result<(), String>> {
        if intent.kind == NotificationKind::Inbox {
            let _ = self
                .shared
                .events
                .unbounded_send(NotificationEvent::Inbox(intent));
        } else if let Some(session_id) = intent.session_id {
            let _ = self
                .shared
                .events
                .unbounded_send(NotificationEvent::Open(SessionRef {
                    environment_id: self.env.clone(),
                    session_id,
                }));
        } else if let Some(automation_id) = paused_alert_automation(&intent.id) {
            let _ = self
                .shared
                .events
                .unbounded_send(NotificationEvent::OpenAutomation {
                    environment_id: self.env.clone(),
                    automation_id: automation_id.to_owned(),
                });
        }
        Box::pin(async { Ok(()) })
    }

    fn on_error(&self, error: String) {
        if self.shared.attached.borrow().contains(&self.env) {
            let _ = self
                .shared
                .events
                .unbounded_send(NotificationEvent::Error(error));
        }
    }
}

struct Attached {
    delivery: Rc<Delivery>,
    _feed: Option<Task<()>>,
}

pub struct MachineNotifications {
    port: Rc<dyn MachinePort>,
    shared: Rc<Shared>,
    deliveries: Deliveries,
    attached: HashMap<String, Attached>,
    _tasks: Vec<Task<()>>,
}

impl EventEmitter<NotificationEvent> for MachineNotifications {}

impl MachineNotifications {
    pub fn new(
        port: Rc<dyn MachinePort>,
        notifier: Arc<dyn Notifier>,
        presentation: Rc<dyn Presentation>,
        local: Option<String>,
        clicks: Option<mpsc::UnboundedReceiver<()>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let (events, mut received) = mpsc::unbounded();
        let shared = Rc::new(Shared {
            state: RefCell::default(),
            permission: Cell::new(Permission::Prompt),
            namespaces: RefCell::default(),
            attached: RefCell::default(),
            notifier,
            presentation,
            local,
            background: cx.background_executor().clone(),
            events,
        });
        let executor = cx.foreground_executor().clone();
        let deliveries = Deliveries::new(move |future| executor.spawn(future).detach());
        let mut tasks = vec![cx.spawn(async move |this, cx| {
            while let Some(event) = received.next().await {
                if this.update(cx, |_, cx| cx.emit(event)).is_err() {
                    return;
                }
            }
        })];
        if let Some(mut clicks) = clicks {
            tasks.push(cx.spawn(async move |this, cx| {
                while clicks.next().await.is_some() {
                    if this.update(cx, |this, _| this.take_open_all()).is_err() {
                        return;
                    }
                }
            }));
        }
        let mut this = Self {
            port,
            shared,
            deliveries,
            attached: HashMap::new(),
            _tasks: tasks,
        };
        this.refresh_permission(cx);
        this
    }

    pub fn permission(&self) -> Permission {
        self.shared.permission.get()
    }

    pub fn state(&self) -> NotifyState {
        self.shared.state.borrow().clone()
    }

    pub fn set_state(&mut self, state: NotifyState, cx: &mut Context<Self>) {
        let gained = state.focused && !self.shared.state.borrow().focused;
        *self.shared.state.borrow_mut() = state;
        if gained {
            self.refresh_permission(cx);
            self.focus_all(cx);
            self.take_open_all();
        }
    }

    fn adopt(&mut self, permission: Permission, cx: &mut Context<Self>) {
        if self.shared.permission.replace(permission) != permission {
            cx.emit(NotificationEvent::Permission(permission));
        }
    }

    pub fn refresh_permission(&mut self, cx: &mut Context<Self>) {
        let notifier = self.shared.notifier.clone();
        let asked = cx.background_spawn(async move { notifier.permission() });
        cx.spawn(async move |this, cx| {
            let permission = asked.await;
            let _ = this.update(cx, |this, cx| this.adopt(permission, cx));
        })
        .detach();
    }

    pub fn request_permission(&mut self, cx: &mut Context<Self>) -> Task<Permission> {
        let notifier = self.shared.notifier.clone();
        let asked = cx.background_spawn(async move { notifier.request_permission() });
        cx.spawn(async move |this, cx| {
            let permission = asked.await;
            let _ = this.update(cx, |this, cx| this.adopt(permission, cx));
            permission
        })
    }

    pub fn attached(&self) -> Vec<String> {
        let mut attached: Vec<String> = self.attached.keys().cloned().collect();
        attached.sort();
        attached
    }

    pub fn sync(&mut self, environment_ids: &[String], cx: &mut Context<Self>) {
        self.attached.retain(|env, attached| {
            let keep = environment_ids.contains(env);
            if !keep {
                attached.delivery.dispose();
            }
            keep
        });
        {
            let mut namespaces = self.shared.namespaces.borrow_mut();
            namespaces.clear();
            for env in environment_ids {
                if let Some(namespace) = self.port.namespace(env, cx) {
                    namespaces.insert(env.clone(), namespace);
                }
            }
        }
        *self.shared.attached.borrow_mut() = environment_ids.iter().cloned().collect();
        for env in environment_ids {
            if !self.attached.contains_key(env) {
                self.attach(env.clone(), cx);
            }
        }
    }

    fn attach(&mut self, env: String, cx: &mut Context<Self>) {
        let source = Rc::new(MachineSource {
            env: env.clone(),
            port: self.port.clone(),
            shared: self.shared.clone(),
            cx: cx.to_async(),
        });
        let shell = Rc::new(MachineShell {
            env: env.clone(),
            shared: self.shared.clone(),
        });
        let delivery = Rc::new(self.deliveries.attach(source, shell));
        let feed = self.port.rows(&env, cx).map(|mut rows| {
            let delivery: Weak<Delivery> = Rc::downgrade(&delivery);
            cx.spawn(async move |_, _| {
                while let Some(rows) = rows.next().await {
                    let Some(delivery) = delivery.upgrade() else {
                        return;
                    };
                    delivery.rows(rows);
                }
            })
        });
        if self.shared.state.borrow().focused {
            self.port.focus(&env, cx);
        }
        self.attached.insert(
            env,
            Attached {
                delivery,
                _feed: feed,
            },
        );
    }

    pub fn focus_all(&self, cx: &App) {
        for env in self.attached.keys() {
            self.port.focus(env, cx);
        }
    }

    pub fn take_open_all(&self) {
        for attached in self.attached.values() {
            attached.delivery.take_open();
        }
    }
}

impl Drop for MachineNotifications {
    fn drop(&mut self) {
        for attached in self.attached.values() {
            attached.delivery.dispose();
        }
    }
}
