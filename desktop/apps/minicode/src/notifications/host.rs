use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use futures::channel::mpsc;
use gpui::{
    AnyWindowHandle, App, AppContext, Context, Entity, EntityId, Global, IntoElement, PromptLevel,
    Render, Subscription, Task, WeakEntity, Window, div, prelude::*,
};
use minicode_app_client::rules::linked_activity::{CardStatus, UpdateCard};
use minicode_app_client::rules::notification_prefs::Preferences;
use minicode_app_client::rules::notification_projects::{inbox_project, known_project};
use minicode_app_client::rules::session_list::waits_for_user;
use minicode_connection::minicode_protocol::notifications::Notification;
use minicode_connection::minicode_protocol::sessions::{HostSessionSummary, WorkItemKind};
use minicode_connection::minicode_protocol::settings::{NotificationCategory, NotificationSource};
use minicode_desktop_notifications::NotificationConfig;
use minicode_display::github::parse_github_work_item_url;
use minicode_notifications::desktop::{DesktopNotifier, SilentNotifier};
use minicode_notifications::input_activity::InputActivity;
use minicode_notifications::machines::{
    MachineNotifications, MachinesPort, NotificationEvent, Notifier, NotifyState, Presentation,
    SessionRef,
};
use minicode_notifications::projects::ProjectRule;
use minicode_notifications::{AlertKey, AlertToggles, Cue, Permission, Subject, sounds};

use crate::machine::Machine;
use crate::scope::{Scope, unscoped};
use minicode_app_core::machine_settings::Data;
use crate::settings::remaining::local::Local;
use crate::settings::runtime::SettingsRuntime;
use crate::usage_limit::unix_ms;
use crate::workspace::Workspace;

pub const BANNER_TITLE: &str = "Minicode";
pub const BANNER_ALERTS: &str = "monocode.bannerAlerts";
pub const SOUNDS_ENABLED_AT: &str = "monocode.soundsEnabledAt";
pub const BUNDLE_IDENTIFIER: &str = "com.minicode.desktop";
pub const ALERT_TITLES: [(AlertKey, &str); 3] = [
    (AlertKey::Attention, "Needs attention"),
    (AlertKey::Finished, "Session finished"),
    (AlertKey::Automations, "Automations"),
];
const LOCAL_PROJECT: &str = "local:";

const CONFIG: NotificationConfig = NotificationConfig {
    app_name: "Minicode",
    icon: "minicode",
    category: "monocode.session",
    click_event: "monocode:notification-click",
    backend_click_event: "minicode:backend-notification-click",
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub preferences: Preferences,
    pub catalog: Vec<NotificationSource>,
    pub sounds: bool,
    pub sounds_enabled_at: i64,
}

pub type Player = Rc<dyn Fn(sounds::Sound) -> bool>;

pub struct MinicodePresentation {
    snapshot: Rc<RefCell<Snapshot>>,
    player: Option<Player>,
}

impl MinicodePresentation {
    pub fn new(snapshot: Rc<RefCell<Snapshot>>, player: Option<Player>) -> Self {
        Self { snapshot, player }
    }
}

pub fn remote_project_id(
    intent: &Notification,
    env: &str,
    catalog: &[NotificationSource],
) -> Option<String> {
    let host = intent.project_id.as_deref()?.strip_prefix(LOCAL_PROJECT)?;
    let path = Scope {
        env: Some(env.to_owned()),
    }
    .path(host);
    known_project(catalog, &path).map(|project| project.id)
}

impl Presentation for MinicodePresentation {
    fn title(&self) -> &str {
        BANNER_TITLE
    }

    fn sound(&self) -> bool {
        self.snapshot.borrow().sounds
    }

    fn project_id(&self, intent: &Notification, env: Option<&str>) -> Option<String> {
        match env {
            None => intent.project_id.clone(),
            Some(env) => remote_project_id(intent, env, &self.snapshot.borrow().catalog),
        }
    }

    fn allows(&self, subject: &Subject) -> bool {
        let snapshot = self.snapshot.borrow();
        ProjectRule::of(
            snapshot.preferences.get(&subject.project_id),
            subject.category,
        )
        .allows(subject.occurred_at, unix_ms())
    }

    fn play_cue(&self, cue: Cue, subject: &Subject) -> bool {
        let snapshot = self.snapshot.borrow();
        let Some(player) = &self.player else {
            return false;
        };
        if !snapshot.sounds || subject.occurred_at < snapshot.sounds_enabled_at {
            return false;
        }
        player(cue.sound())
    }
}

pub fn alerts(stored: Option<&str>) -> AlertToggles {
    let value: serde_json::Value = stored
        .and_then(|stored| serde_json::from_str(stored).ok())
        .unwrap_or_default();
    let on = |key: &str| value.get(key).and_then(serde_json::Value::as_bool) != Some(false);
    AlertToggles {
        attention: on("attention"),
        finished: on("finished"),
        automations: on("automations"),
    }
}

pub fn delivery_machines(open: Vec<String>, local: &str, rail: &[String]) -> Vec<String> {
    open.into_iter()
        .filter(|env| env == local || rail.contains(env))
        .collect()
}

pub fn needs_input_count<'a>(rows: impl Iterator<Item = &'a HostSessionSummary>) -> u32 {
    let waiting = rows
        .filter(|row| waits_for_user(row) && !row.archived)
        .count();
    u32::try_from(waiting).unwrap_or(u32::MAX)
}

pub fn with_alert(alerts: AlertToggles, key: AlertKey, on: bool) -> AlertToggles {
    let mut next = alerts;
    match key {
        AlertKey::Attention => next.attention = on,
        AlertKey::Finished => next.finished = on,
        AlertKey::Automations => next.automations = on,
    }
    next
}

pub fn scoped_session(target: &SessionRef, local: &str) -> String {
    let env = (target.environment_id != local).then(|| target.environment_id.clone());
    Scope { env }.id(&target.session_id)
}

pub fn on_screen(active: Option<&str>, local: &str) -> Vec<SessionRef> {
    active
        .map(|id| {
            let (env, session_id) = unscoped(id);
            SessionRef {
                environment_id: env.unwrap_or_else(|| local.to_owned()),
                session_id,
            }
        })
        .into_iter()
        .collect()
}

struct Current(WeakEntity<MachineNotifications>);

impl Global for Current {}

fn current(cx: &App) -> Option<Entity<MachineNotifications>> {
    cx.try_global::<Current>()
        .and_then(|current| current.0.upgrade())
}

pub fn permission(cx: &App) -> Permission {
    current(cx).map_or(Permission::Prompt, |notifications| {
        notifications.read(cx).permission()
    })
}

pub fn request_permission(cx: &mut App) -> Task<Permission> {
    let Some(notifications) = current(cx) else {
        return Task::ready(Permission::Unsupported);
    };
    notifications.update(cx, |notifications, cx| notifications.request_permission(cx))
}

pub fn observe_permission<T: 'static>(cx: &mut Context<T>) -> Option<Subscription> {
    let notifications = current(cx)?;
    Some(
        cx.subscribe(&notifications, |_, _, event: &NotificationEvent, cx| {
            if let NotificationEvent::Permission(_) = event {
                cx.notify();
            }
        }),
    )
}

pub fn open_system_settings() -> Result<(), String> {
    minicode_desktop_notifications::Notifications::new(CONFIG, Arc::new(|_, _| {}))
        .open_settings(BUNDLE_IDENTIFIER)
}

fn play(sound: sounds::Sound) -> bool {
    let samples = sounds::render(sound, sounds::VOLUME);
    match minicode_platform::play_wav(&sounds::wav(&samples)) {
        Ok(()) => true,
        Err(error) => {
            eprintln!("Cannot play sound: {error}");
            false
        }
    }
}

pub fn player() -> Player {
    Rc::new(play)
}

pub fn play_ui_sound(sound: sounds::Sound, cx: &App) -> bool {
    if !cx.try_global::<Local>().is_some_and(|local| local.sounds) {
        return false;
    }
    shared(cx).is_some_and(|host| {
        host.read(cx)
            .player
            .as_ref()
            .is_some_and(|player| player(sound))
    })
}

#[derive(Default)]
struct LinkedAnnouncements(HashSet<(String, WorkItemKind, String, u64, i64)>);

impl Global for LinkedAnnouncements {}

pub fn announce_linked_activity(session: &str, card: &UpdateCard, cx: &mut App) -> bool {
    if card.status != CardStatus::Ready {
        return false;
    }
    let key = (
        session.to_owned(),
        card.kind,
        card.repo.to_lowercase(),
        card.number,
        card.updated_at,
    );
    if !cx.default_global::<LinkedAnnouncements>().0.insert(key) {
        return false;
    }
    let project = inbox_project("github", &card.repo, &card.url, None);
    let category = if card.kind == WorkItemKind::Pr {
        NotificationCategory::PullRequests
    } else {
        NotificationCategory::Issues
    };
    if card.updated_at < sounds_enabled_at(cx)
        || super::prefs::of(cx).is_some_and(|store| {
            !store
                .read(cx)
                .allows(&project.id, category, card.updated_at)
        })
    {
        return false;
    }
    play_ui_sound(sounds::Sound::Chime, cx)
}

fn sounds_enabled_at(cx: &App) -> i64 {
    cx.try_global::<SettingsRuntime>()
        .and_then(|runtime| {
            runtime
                .store
                .borrow()
                .get(SOUNDS_ENABLED_AT)
                .and_then(|at| at.parse().ok())
        })
        .unwrap_or(0)
}

pub fn notifier() -> (Arc<dyn Notifier>, Option<mpsc::UnboundedReceiver<()>>) {
    let (notifier, clicks) = DesktopNotifier::start(CONFIG);
    (notifier, Some(clicks))
}

pub struct Effects {
    pub notifier: Arc<dyn Notifier>,
    pub clicks: Option<mpsc::UnboundedReceiver<()>>,
    pub player: Option<Player>,
    pub badge: Rc<dyn Fn(u32)>,
}

impl Effects {
    pub fn silent() -> Self {
        Self {
            notifier: Arc::new(SilentNotifier),
            clicks: None,
            player: None,
            badge: Rc::new(|_| {}),
        }
    }
}

struct Attached {
    window: AnyWindowHandle,
    workspace: EntityId,
    _subscriptions: Vec<Subscription>,
}

pub struct NotifyHost {
    machine: Machine,
    attached: Vec<Attached>,
    active: HashSet<AnyWindowHandle>,
    badge: Option<u32>,
    set_badge: Rc<dyn Fn(u32)>,
    player: Option<Player>,
    data: Entity<Data>,
    snapshot: Rc<RefCell<Snapshot>>,
    notifications: Entity<MachineNotifications>,
    activity: Rc<InputActivity>,
    _subscriptions: Vec<Subscription>,
}

struct Shared(Entity<NotifyHost>);

impl Global for Shared {}

pub fn install(machine: Machine, effects: Effects, cx: &mut App) -> Entity<NotifyHost> {
    let host = cx.new(|cx| NotifyHost::new(machine, effects, cx));
    cx.set_global(Shared(host.clone()));
    host
}

pub fn shared(cx: &App) -> Option<Entity<NotifyHost>> {
    cx.try_global::<Shared>().map(|shared| shared.0.clone())
}

pub fn attach(workspace: &Entity<Workspace>, window: &mut Window, cx: &mut App) {
    if let Some(host) = shared(cx) {
        host.update(cx, |host, cx| host.attach(workspace, window, cx));
    }
}

impl NotifyHost {
    fn new(machine: Machine, effects: Effects, cx: &mut Context<Self>) -> Self {
        let snapshot = Rc::new(RefCell::new(Snapshot::default()));
        let Effects {
            notifier,
            clicks,
            player,
            badge,
        } = effects;
        let presentation = Rc::new(MinicodePresentation::new(snapshot.clone(), player.clone()));
        let port = Rc::new(MachinesPort::new(machine.machines.clone()));
        let local = Some(machine.id.0.clone());
        let notifications =
            cx.new(|cx| MachineNotifications::new(port, notifier, presentation, local, clicks, cx));
        cx.set_global(Current(notifications.downgrade()));
        let data = Data::shared(machine.clone(), cx);
        let weak = notifications.downgrade();
        let activity = InputActivity::new(Rc::new(Instant::now), move |cx| {
            if let Some(notifications) = weak.upgrade() {
                notifications.read(cx).focus_all(cx);
            }
        });
        let mut subscriptions = vec![
            cx.subscribe(&notifications, Self::event),
            cx.observe(&data, |host, _, cx| host.apply(cx)),
            cx.observe(&machine.machines, |host, _, cx| host.apply(cx)),
            cx.observe_global::<Local>(|host, cx| host.apply(cx)),
        ];
        if let Some(store) = super::prefs::of(cx) {
            subscriptions.push(cx.observe(&store, |host, _, cx| host.apply(cx)));
        }
        Self {
            machine,
            attached: Vec::new(),
            active: HashSet::new(),
            badge: None,
            set_badge: badge,
            player,
            data,
            snapshot,
            notifications,
            activity,
            _subscriptions: subscriptions,
        }
    }

    fn attach(
        &mut self,
        workspace: &Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handle = window.window_handle();
        self.attached.retain(|attached| attached.window != handle);
        if window.is_window_active() {
            self.active.insert(handle);
        }
        let released = workspace.entity_id();
        self.attached.push(Attached {
            window: handle,
            workspace: released,
            _subscriptions: vec![
                self.activity.observe_keys(handle.window_id(), cx),
                cx.observe(workspace, |host, _, cx| host.apply(cx)),
                cx.observe_release(workspace, move |host, _, cx| {
                    host.attached
                        .retain(|attached| attached.workspace != released);
                    host.active.remove(&handle);
                    host.apply(cx);
                }),
                cx.observe_window_activation(window, move |host, window, cx| {
                    if window.is_window_active() {
                        host.active.insert(handle);
                    } else {
                        host.active.remove(&handle);
                    }
                    host.apply(cx);
                }),
            ],
        });
        self.apply(cx);
    }

    pub(crate) fn workspace(&self, cx: &App) -> Option<Entity<Workspace>> {
        crate::window::current(cx).map(|(_, workspace)| workspace)
    }

    pub(crate) fn focused(&self) -> bool {
        self.attached
            .iter()
            .any(|attached| self.active.contains(&attached.window))
    }

    fn state(&self, cx: &App) -> NotifyState {
        let store = cx
            .try_global::<SettingsRuntime>()
            .map(|runtime| runtime.store.clone());
        let stored_alerts = store
            .as_ref()
            .and_then(|store| store.borrow().get(BANNER_ALERTS).map(str::to_owned));
        let active = self.workspace(cx).and_then(|workspace| {
            workspace
                .read(cx)
                .decks()
                .active_session()
                .map(str::to_owned)
        });
        NotifyState {
            enabled: self.data.read(cx).values().app.notifications_enabled,
            alerts: alerts(stored_alerts.as_deref()),
            focused: self.focused(),
            on_screen: on_screen(active.as_deref(), &self.machine.id.0),
        }
    }

    fn refresh_snapshot(&self, cx: &App) {
        let local = cx.try_global::<Local>();
        let enabled_at = sounds_enabled_at(cx);
        let store = super::prefs::of(cx);
        let mut snapshot = self.snapshot.borrow_mut();
        snapshot.sounds = local.is_none_or(|local| local.sounds);
        snapshot.sounds_enabled_at = enabled_at;
        if let Some(store) = store {
            let store = store.read(cx);
            snapshot.preferences = store.preferences().clone();
            snapshot.catalog = store.catalog().to_vec();
        }
    }

    fn sync_badge(&mut self, cx: &App) {
        let Some(workspace) = self.workspace(cx) else {
            return;
        };
        let count = needs_input_count(workspace.read(cx).sessions().rows());
        if self.badge != Some(count) {
            (self.set_badge)(count);
        }
        self.badge = Some(count);
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        self.sync_badge(cx);
        self.refresh_snapshot(cx);
        let state = self.state(cx);
        let rail = self.workspace(cx).map_or_else(Vec::new, |workspace| {
            workspace
                .read(cx)
                .sessions()
                .projects()
                .iter()
                .filter(|project| project.listed)
                .filter_map(|project| project.env.clone())
                .collect()
        });
        let open = delivery_machines(
            MachinesPort::open_machines(self.machine.machines.read(cx)),
            &self.machine.id.0,
            &rail,
        );
        self.notifications.update(cx, |notifications, cx| {
            if notifications.state() != state {
                notifications.set_state(state, cx);
            }
            let mut sorted = open.clone();
            sorted.sort();
            if notifications.attached() != sorted {
                notifications.sync(&open, cx);
            }
        });
    }

    fn event(
        &mut self,
        _: Entity<MachineNotifications>,
        event: &NotificationEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            NotificationEvent::Open(target) => {
                let id = scoped_session(target, &self.machine.id.0);
                cx.defer(move |cx| {
                    crate::window::in_current(None, cx, |workspace, window, cx| {
                        workspace.open_id(&id, window, cx)
                    })
                });
            }
            NotificationEvent::OpenAutomation {
                environment_id,
                automation_id,
            } if *environment_id == self.machine.id.0 => {
                let automation_id = automation_id.clone();
                cx.defer(move |cx| {
                    crate::window::in_current(None, cx, |workspace, window, cx| {
                        workspace.open_automations(Some(automation_id), window, cx)
                    })
                });
            }
            NotificationEvent::OpenAutomation { .. } => {}
            NotificationEvent::Inbox(intent) => {
                let target = parse_github_work_item_url(intent.body.as_deref().unwrap_or_default());
                cx.defer(move |cx| {
                    crate::window::in_current(None, cx, |workspace, window, cx| {
                        workspace.reveal_in_inbox(target, window, cx)
                    })
                });
            }
            NotificationEvent::Error(error) => {
                let error = error.clone();
                let Some((window, _)) = crate::window::current(cx) else {
                    eprintln!("{error}");
                    return;
                };
                let _ = window.update(cx, |_, window, cx| {
                    drop(window.prompt(
                        PromptLevel::Critical,
                        BANNER_TITLE,
                        Some(&error),
                        &["OK"],
                        cx,
                    ));
                });
            }
            NotificationEvent::Permission(_) => cx.notify(),
        }
    }
}

impl Render for NotifyHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child(self.activity.listener())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use minicode_connection::minicode_protocol::notifications::NotificationKind;
    use minicode_connection::minicode_protocol::sessions::{
        SessionAttention, SessionAttentionKind,
    };
    use minicode_connection::minicode_protocol::settings::{
        NotificationCategory, NotificationSourceKind,
    };

    use super::*;

    fn intent(project_id: Option<&str>) -> Notification {
        serde_json::from_value(serde_json::json!({
            "id": "n1",
            "kind": "finished",
            "title": "Done",
            "createdAt": 10,
            "projectId": project_id,
        }))
        .expect("a notification row")
    }

    #[test]
    fn a_remote_intent_names_its_project_by_the_remote_path_the_catalog_knows() {
        let catalog = vec![NotificationSource {
            id: "repository:github.com/me/app".into(),
            name: "me/app".into(),
            detail: "github.com".into(),
            kind: NotificationSourceKind::Repository,
            paths: vec!["remote://m2/home/me/app".into()],
        }];
        let row = intent(Some("local:/home/me/app"));
        assert_eq!(row.kind, NotificationKind::Finished);
        assert_eq!(
            remote_project_id(&row, "m2", &catalog).as_deref(),
            Some("repository:github.com/me/app")
        );
        assert_eq!(
            remote_project_id(&row, "m3", &catalog).as_deref(),
            Some("local:remote://m3/home/me/app"),
            "another machine's folder is its own project"
        );
        assert_eq!(remote_project_id(&intent(None), "m2", &catalog), None);
    }

    #[test]
    fn a_click_opens_the_local_session_bare_and_a_remote_one_scoped() {
        let remote = SessionRef {
            environment_id: "m2".into(),
            session_id: "s1".into(),
        };
        let local = SessionRef {
            environment_id: "local".into(),
            session_id: "s1".into(),
        };
        assert_eq!(scoped_session(&local, "local"), "s1");
        let scoped = scoped_session(&remote, "local");
        assert_eq!(unscoped(&scoped), (Some("m2".to_owned()), "s1".to_owned()));
        assert_eq!(on_screen(Some(&scoped), "local"), [remote]);
        assert_eq!(on_screen(Some("s1"), "local"), [local]);
    }

    #[test]
    fn the_badge_counts_sessions_waiting_for_input_and_skips_archived_ones() {
        let row = |id: &str, needs_input: bool, archived: bool| {
            let mut row: HostSessionSummary = serde_json::from_value(serde_json::json!({
                "id": id, "projectId": "p", "revision": 1, "status": "idle",
                "createdAt": 1, "updatedAt": 1, "title": "t", "harness": "claude",
                "cwd": "/work/p", "model": "m", "runtimeMode": "approval-required",
                "attributes": {},
            }))
            .expect("a session row");
            row.needs_input = needs_input;
            row.archived = archived;
            row
        };
        let rows = [
            row("a", true, false),
            row("b", false, false),
            row("c", true, true),
        ];
        assert_eq!(needs_input_count(rows.iter()), 1);
        let mut asks = row("d", false, false);
        asks.open_ask = Some(SessionAttention {
            kind: SessionAttentionKind::Question,
            title: "Keep the CSV export?".to_owned(),
        });
        assert_eq!(needs_input_count([asks].iter()), 1);
    }

    #[test]
    fn delivery_listens_to_this_mac_and_to_machines_with_a_rail_project() {
        let open = vec!["local".to_owned(), "m2".to_owned(), "m3".to_owned()];
        assert_eq!(
            delivery_machines(open.clone(), "local", &["m3".to_owned(), "m9".to_owned()]),
            ["local", "m3"]
        );
        assert_eq!(delivery_machines(open, "local", &[]), ["local"]);
    }

    #[test]
    fn a_banner_class_is_on_unless_saved_off() {
        assert_eq!(alerts(None), AlertToggles::ALL);
        assert_eq!(alerts(Some("not json")), AlertToggles::ALL);
        let finished_off = alerts(Some(r#"{"finished":false,"attention":"x"}"#));
        assert!(!finished_off.finished);
        assert!(finished_off.attention && finished_off.automations);
    }

    #[test]
    fn a_cue_plays_only_with_sounds_on_and_for_activity_after_they_were_turned_on() {
        let played = Rc::new(Cell::new(0));
        let counted = played.clone();
        let snapshot = Rc::new(RefCell::new(Snapshot {
            sounds: true,
            sounds_enabled_at: 100,
            ..Snapshot::default()
        }));
        let presentation = MinicodePresentation::new(
            snapshot.clone(),
            Some(Rc::new(move |_| {
                counted.set(counted.get() + 1);
                true
            })),
        );
        let subject = |occurred_at| Subject {
            project_id: "local:/work/a".into(),
            category: NotificationCategory::AgentFinished,
            occurred_at,
        };
        assert!(!presentation.play_cue(Cue::TurnFinished, &subject(99)));
        assert!(presentation.play_cue(Cue::TurnFinished, &subject(100)));
        snapshot.borrow_mut().sounds = false;
        assert!(!presentation.play_cue(Cue::TurnFinished, &subject(200)));
        assert_eq!(played.get(), 1);
    }

    #[gpui::test]
    fn the_main_window_uses_injected_notifications_and_updates_the_badge_only_on_change(
        cx: &mut gpui::TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("isolated settings");
        let runtime = minicode_connection::runtime().expect("connection runtime");
        let badges = Rc::new(RefCell::new(Vec::new()));
        let recorded = badges.clone();
        let (shell, cx) = cx.add_window_view(|window, cx| {
            let machines = cx.new(|_| {
                minicode_connection::machines::Machines::new(
                    runtime.handle().clone(),
                    crate::app::client_options(),
                )
            });
            crate::app::main_shell(
                crate::app::MainWindow {
                    machine: Some(Machine {
                        machines,
                        id: minicode_connection::machines::MachineId::local(),
                    }),
                    data_root: root.path().to_owned(),
                    screenshot: None,
                    drive: None,
                    glass: false,
                    global_hotkey: false,
                    notifications: Effects {
                        badge: Rc::new(move |count| recorded.borrow_mut().push(count)),
                        ..Effects::silent()
                    },
                },
                window,
                cx,
            )
        });
        cx.run_until_parked();
        assert_eq!(*badges.borrow(), [0]);
        let host = cx.update(|_, cx| {
            assert_eq!(permission(cx), Permission::Unsupported);
            shell.read(cx).notify.clone().expect("a notification host")
        });
        host.update(cx, |host, cx| host.apply(cx));
        assert_eq!(*badges.borrow(), [0]);
    }

    #[gpui::test]
    fn an_alert_category_click_updates_active_delivery_without_leaving_settings(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::settings::flow_tests::{Fixture, until};
        use crate::settings::view::control_tests::click;
        let fixture = Fixture::new(cx);
        let store = cx.read(|cx| cx.global::<SettingsRuntime>().store.clone());
        let slot = Rc::new(RefCell::new(None));
        let saved = slot.clone();
        let (_, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            let host = cx.new(|cx| NotifyHost::new(fixture.machine.clone(), Effects::silent(), cx));
            host.update(cx, |host, cx| {
                host.attach(fixture.workspace(), window, cx);
            });
            *saved.borrow_mut() = Some(host);
            crate::settings::remaining::general::General::new(fixture.machine.clone(), store, cx)
        });
        let host = slot.borrow().clone().expect("notification delivery host");
        until(cx, "app settings loaded", |cx| {
            host.read(cx).data.read(cx).app_loaded
        });
        cx.simulate_a11y_activation();
        if !host.read_with(cx, |host, cx| host.notifications.read(cx).state().enabled) {
            click(cx, "Notifications");
        }
        until(cx, "delivery enabled", |cx| {
            host.read(cx).notifications.read(cx).state().enabled
        });
        click(cx, "Needs attention");
        until(cx, "active delivery reads the changed category", |cx| {
            !host
                .read(cx)
                .notifications
                .read(cx)
                .state()
                .alerts
                .attention
        });
    }

    #[gpui::test]
    fn switches_play_toggle_after_the_change_and_follow_the_new_sound_preference(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::settings::flow_tests::{Fixture, until};
        use crate::settings::view::control_tests::click;
        let fixture = Fixture::new(cx);
        let store = cx.read(|cx| cx.global::<SettingsRuntime>().store.clone());
        let played = Rc::new(RefCell::new(Vec::new()));
        let heard = played.clone();
        let host = cx.update(|cx| {
            install(
                fixture.machine.clone(),
                Effects {
                    player: Some(Rc::new(move |sound| {
                        heard.borrow_mut().push(sound);
                        true
                    })),
                    ..Effects::silent()
                },
                cx,
            )
        });
        let (_page, cx) = cx.add_window_view(|window, cx| {
            window.activate_window();
            host.update(cx, |host, cx| host.attach(fixture.workspace(), window, cx));
            crate::settings::remaining::general::General::new(fixture.machine.clone(), store, cx)
        });
        until(cx, "settings ready", |cx| {
            host.read(cx).data.read(cx).app_loaded
        });
        cx.simulate_a11y_activation();
        played.borrow_mut().clear();
        click(cx, "Notes");
        assert!(!cx.read(|cx| cx.global::<Local>().notes));
        assert_eq!(&*played.borrow(), &[sounds::Sound::Toggle]);
        click(cx, "Sounds");
        assert!(!cx.read(|cx| cx.global::<Local>().sounds));
        assert_eq!(
            &*played.borrow(),
            &[sounds::Sound::Toggle],
            "switching Sounds off is already silent"
        );
        click(cx, "Notes");
        assert!(cx.read(|cx| cx.global::<Local>().notes));
        assert_eq!(&*played.borrow(), &[sounds::Sound::Toggle]);
        click(cx, "Sounds");
        assert!(cx.read(|cx| cx.global::<Local>().sounds));
        assert_eq!(
            &*played.borrow(),
            &[sounds::Sound::Toggle, sounds::Sound::Toggle],
            "switching Sounds on uses the new preference"
        );
    }
}
