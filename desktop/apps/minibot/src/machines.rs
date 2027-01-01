use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, AnyView, App, AppContext, Context, Div, Entity, EventEmitter, Hsla, IntoElement,
    Render, Role, SharedString, Stateful, Task, Window, div, prelude::*, px, relative,
};
use jiff::tz::TimeZone;
use minicode_app_client::rules::backend_labels::{
    MachineRelease, build_label, command_label, running_items, system_label,
};
use minicode_app_client::rules::machine_status::machine_duration;
use minicode_app_client::rules::monitor::{MeterTone, meter_tone, running_summary};
use minicode_app_client::rules::time::{
    DateText, format_day_time, format_locale_date_time, format_relative,
};
use minicode_connection::identity::IdentityFailure;
use minicode_connection::link::{MachineStatus, UncertainCommand};
use minicode_connection::local::{IDENTITY_CHANGED, LocalAction, LocalController};
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_desktop_service::{ServiceStatus, State};
use minicode_connection::minicode_protocol::Topic;
use minicode_connection::minicode_protocol::auth::{AuthDevicesTopic, DeviceKind, DeviceView};
use minicode_connection::minicode_protocol::backend::{
    BackendDescribe, BackendDescription, BackendStatus, BackendStatusTopic,
};
use minicode_connection::minicode_protocol::monitor::{MachineStats, MonitorStatsTopic};
use minicode_connection::peers::{PeerIdentity, Peers};
use minicode_minibot_logic::rules::machine_glyphs::{device_glyph, machine_glyph};
use minicode_minibot_logic::rules::machines::{
    LocalServiceInfo, MachineControl, MachineMeter, MachineNotice, MachineService, cpu_bars,
    machine_controls, machine_meters, machine_notice, machine_notice_line, machine_service,
    machine_state, machine_update_plan,
};
use minicode_platform::date::SystemDateText;
use minicode_theme::MiniTokens;
use minicode_ui::icon::{Icon, LucideIcon};

use crate::machine_dialogs::{ConfirmDialog, Confirmed, MachineDialog};
use crate::machine_services::MachineServices;
use crate::pressable::Pressable;
use crate::routines::CLOCK;
use crate::settings::{Page, action};
use crate::this_app::{self, ThisApp};
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_13, TypeScaled};

mod local_connections;
mod monitor;
mod view;
pub use local_connections::LocalConnections;

pub const MACHINE_SAMPLE_COUNT: usize = 90;
const ICON: f32 = 16.;
const SMALL_ICON: f32 = 14.;
const ROUND_ACTION: f32 = 30.;
const BAR_BUTTON: f32 = 36.;
const DANGER_TINT: f32 = 0.16;

pub type Clock = Rc<dyn Fn() -> i64>;

pub fn system_clock() -> Clock {
    Rc::new(|| jiff::Timestamp::now().as_millisecond())
}

pub enum Feed<V> {
    Value(V),
    Failed(String),
}

pub(crate) fn feed<T, V, E>(
    machines: &Entity<Machines>,
    machine: &MachineId,
    params: T::Params,
    cx: &mut Context<E>,
    receive: impl Fn(&mut E, Feed<V>, &mut Context<E>) + 'static,
) -> Result<Task<()>, String>
where
    T: Topic<Snapshot = V, Event = V>,
    V: 'static,
    E: 'static,
{
    let mut subscription = machines
        .read(cx)
        .subscribe::<T>(machine, params)
        .map_err(|error| error.to_string())?;
    Ok(cx.spawn(async move |this, cx| {
        while let Some(step) = subscription.next().await {
            let gone = this.update(cx, |this, cx| {
                match step {
                    Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                        receive(this, Feed::Value(data), cx)
                    }
                    Ok(Step::End { reason, .. })
                        if matches!(reason.as_str(), "unsubscribed" | "environment_offline") => {}
                    Ok(Step::End { reason, .. }) => receive(
                        this,
                        Feed::Failed(format!("{} ended: {reason:?}", T::NAME)),
                        cx,
                    ),
                    Err(error) => receive(this, Feed::Failed(error.to_string()), cx),
                    _ => {}
                }
                cx.notify();
            });
            if gone.is_err() {
                break;
            }
        }
    }))
}

pub(crate) fn is_online(machines: &Entity<Machines>, machine: &MachineId, cx: &App) -> bool {
    matches!(
        machines.read(cx).status(machine),
        Some(MachineStatus::Open { .. })
    )
}

pub fn lucide(name: &str) -> LucideIcon {
    let path = format!("icons/lucide/{name}.svg");
    LucideIcon::ALL
        .into_iter()
        .find(|icon| icon.path() == path)
        .unwrap_or(LucideIcon::Monitor)
}

pub fn glyph(name: &str, size: f32, color: Hsla) -> Icon {
    Icon::new(lucide(name), px(size), color)
}

pub(crate) fn round_action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    icon: &str,
    danger: bool,
    look: &MiniTokens,
) -> Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .named(Role::Button, label.into())
        .pressable(look)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(ROUND_ACTION))
        .rounded_full()
        .bg(look.sunk2)
        .cursor_pointer()
        .child(glyph(
            icon,
            SMALL_ICON,
            if danger { look.attn } else { look.ink2 },
        ))
}

pub(crate) fn bar_button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    icon: &str,
    danger: bool,
    look: &MiniTokens,
) -> Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    let label = label.into();
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .named(Role::Button, label.clone())
        .pressable(look)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap_2()
        .h(px(BAR_BUTTON))
        .px_4()
        .rounded_full()
        .text_step(PX_13)
        .font_weight(gpui::FontWeight(620.))
        .cursor_pointer()
        .bg(if danger {
            look.attn.opacity(DANGER_TINT)
        } else {
            look.sunk
        })
        .text_color(if danger { look.attn } else { look.ink })
        .child(glyph(
            icon,
            SMALL_ICON,
            if danger { look.attn } else { look.ink2 },
        ))
        .child(label)
}

pub(crate) fn machine_bar(
    left: impl IntoElement,
    actions: impl IntoElement,
    look: &MiniTokens,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .flex_wrap()
        .pl_4()
        .pr_2()
        .py_2()
        .rounded(look.r_lg)
        .bg(look.surface)
        .shadow(vec![crate::states::ring(look.line, 1., false)])
        .child(left)
        .child(actions)
}

pub(crate) fn icon_action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    icon: &str,
    text: bool,
    look: &MiniTokens,
) -> Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    let label = label.into();
    let hover = look.raised;
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .named(Role::Button, label.clone())
        .pressable(look)
        .flex()
        .items_center()
        .gap_1p5()
        .px_3()
        .py_2()
        .rounded(look.r_sm)
        .cursor_pointer()
        .text_color(look.ink)
        .hover(move |style| style.bg(hover))
        .child(glyph(icon, SMALL_ICON, look.ink2))
        .when(text, |button| button.child(label))
}

#[derive(Clone, Debug, PartialEq)]
pub struct MachineTile {
    pub id: MachineId,
    pub name: String,
    pub address: String,
    pub local: bool,
    pub connect_again: Option<String>,
    pub own: Option<String>,
}

#[derive(Default)]
pub struct Panel {
    pub online: bool,
    pub connection: Option<MachineStatus>,
    pub stats: Option<MachineStats>,
    pub samples: Vec<f64>,
    pub backend: Option<BackendStatus>,
    pub description: Option<BackendDescription>,
    pub release: Option<MachineRelease>,
    pub devices: Option<Vec<DeviceView>>,
    pub local_connections: LocalConnections,
    pub error: Option<String>,
    pub busy: bool,
    pub read_at: i64,
    pub seen_at: Option<i64>,
    feeds: Vec<Task<()>>,
}

impl Panel {
    pub fn record_stats(&mut self, stats: Option<MachineStats>) {
        if let Some(stats) = &stats {
            self.samples.push(f64::from(stats.cpu.usage_percent));
            let over = self.samples.len().saturating_sub(MACHINE_SAMPLE_COUNT);
            self.samples.drain(..over);
        }
        self.stats = stats;
    }

    fn icon(&self) -> Option<&str> {
        self.backend
            .as_ref()
            .and_then(|backend| backend.icon.as_deref())
            .or_else(|| {
                self.description
                    .as_ref()
                    .and_then(|description| description.icon.as_deref())
            })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocalService {
    pub info: Option<LocalServiceInfo>,
    pub damaged: bool,
    pub identity_changed: bool,
    pub installed_version: Option<String>,
    pub busy: Option<String>,
    pub refusal: Option<String>,
    pub error: Option<String>,
}

impl LocalService {
    pub fn service(&self) -> Option<MachineService> {
        machine_service(self.info.as_ref(), self.busy.as_deref())
    }

    pub fn notice(&self) -> Option<MachineNotice> {
        machine_notice(self.service().as_ref(), self.refusal.as_deref())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum MachineCall {
    Local {
        control: MachineControl,
        force: bool,
    },
    Disconnect(MachineId),
    Pair(String),
}

#[derive(Clone)]
pub(crate) struct Services {
    pub local: Entity<LocalController>,
    pub peers: Entity<Peers>,
    pub identity: PeerIdentity,
}

pub(crate) struct Sink {
    pub machines: Entity<Machines>,
    pub services: Option<Services>,
}

pub fn service_info(status: &ServiceStatus) -> LocalServiceInfo {
    let state = match status.state {
        State::Running if status.update_ready() => "update_pending",
        State::Starting if status.overdue == Some(true) => "starting_overdue",
        State::NotInstalled => "stopped",
        other => other.as_str(),
    };
    LocalServiceInfo {
        installed: status.installed || matches!(status.state, State::Running | State::Starting),
        state: state.to_owned(),
        state_detail: match status.state {
            State::Failed => status.fault_message().map(str::to_owned),
            State::NotInstalled => status.damage.clone(),
            _ => status
                .update_failed()
                .map(|failed| failed.message.clone().unwrap_or_default()),
        },
        candidate: status
            .order()
            .map_or_else(String::new, |order| order.as_str().to_owned()),
        detail: None,
        installed_protocol: status.installed_build.as_ref().map(|build| build.protocol),
        candidate_protocol: status
            .candidate
            .as_ref()
            .map(|candidate| candidate.build.protocol),
    }
}

fn local_service(controller: &LocalController, refusal: Option<String>) -> LocalService {
    LocalService {
        info: controller.info.as_ref().map(service_info),
        damaged: controller
            .info
            .as_ref()
            .is_some_and(|info| info.damage.is_some()),
        identity_changed: controller.identity_changed(),
        installed_version: controller
            .info
            .as_ref()
            .and_then(|info| info.installed_build.as_ref())
            .map(|build| build.version.clone()),
        busy: controller.busy.map(|busy| busy.as_str().to_owned()),
        refusal,
        error: controller.error.clone(),
    }
}

pub fn local_notice(machines: &Entity<Machines>, cx: &App) -> Option<MachineNotice> {
    let services = cx.try_global::<MachineServices>()?;
    let refusal = match machines.read(cx).status(&MachineId::local()) {
        Some(MachineStatus::Failed { reason, .. }) => Some(reason.clone()),
        _ => None,
    };
    local_service(services.local.read(cx), refusal).notice()
}

pub struct MachinesPage {
    pub tiles: Vec<MachineTile>,
    pub selected: Option<MachineId>,
    pub panels: HashMap<MachineId, Panel>,
    pub local: LocalService,
    pub error: Option<String>,
    pub(crate) dialog: Option<MachineDialog>,
    pub(crate) clock: Clock,
    pub(crate) text: Box<dyn DateText>,
    pub(crate) tz: TimeZone,
    pub(crate) sink: Option<Sink>,
    pub(crate) app_failures: Vec<IdentityFailure>,
}

impl EventEmitter<MachineCall> for MachinesPage {}

impl MachinesPage {
    pub fn new(clock: Clock, text: Box<dyn DateText>, tz: TimeZone) -> Self {
        Self {
            tiles: Vec::new(),
            selected: None,
            panels: HashMap::new(),
            local: LocalService::default(),
            error: None,
            dialog: None,
            clock,
            text,
            tz,
            sink: None,
            app_failures: Vec::new(),
        }
    }

    pub fn connected(machines: Entity<Machines>, cx: &mut Context<Self>) -> Self {
        let mut page = Self::new(
            system_clock(),
            Box::new(SystemDateText::new(None)),
            TimeZone::system(),
        );
        let services = cx.try_global::<MachineServices>().map(|services| Services {
            local: services.local.clone(),
            peers: services.peers.clone(),
            identity: services.identity.clone(),
        });
        if let Some(services) = &services {
            cx.observe(&services.local, |this, _, cx| this.read_local(cx))
                .detach();
            cx.observe(&services.peers, |this, _, cx| this.resync(cx))
                .detach();
        }
        page.sink = Some(Sink {
            machines: machines.clone(),
            services,
        });
        cx.observe(&machines, |this, machines, cx| {
            this.sync(&machines, cx);
            this.read_local(cx);
        })
        .detach();
        page.sync(&machines, cx);
        page.read_local(cx);
        page
    }

    fn resync(&mut self, cx: &mut Context<Self>) {
        if let Some(sink) = &self.sink {
            let machines = sink.machines.clone();
            self.sync(&machines, cx);
        }
    }

    fn read_local(&mut self, cx: &mut Context<Self>) {
        let Some(sink) = &self.sink else {
            return;
        };
        let Some(services) = &sink.services else {
            return;
        };
        let refusal = match sink.machines.read(cx).status(&MachineId::local()) {
            Some(MachineStatus::Failed { reason, .. }) => Some(reason.clone()),
            _ => None,
        };
        self.local = local_service(services.local.read(cx), refusal);
        cx.notify();
    }

    pub(crate) fn services(&self) -> Option<&Services> {
        self.sink.as_ref().and_then(|sink| sink.services.as_ref())
    }

    pub(crate) fn dispatch(&mut self, call: MachineCall, cx: &mut Context<Self>) {
        cx.emit(call.clone());
        let Some(services) = self.services().cloned() else {
            return;
        };
        match call {
            MachineCall::Local { control, force } => {
                services.local.update(cx, |local, cx| match control {
                    MachineControl::Start => local.act(LocalAction::Start, cx),
                    MachineControl::Stop => local.act(LocalAction::Stop, cx),
                    MachineControl::Restart => local.act(LocalAction::Restart, cx),
                    MachineControl::Update => local.act(LocalAction::Update { force }, cx),
                    MachineControl::Refresh => local.refresh(cx),
                    MachineControl::Disconnect => {}
                })
            }
            MachineCall::Disconnect(id) => {
                let task = services
                    .peers
                    .update(cx, |peers, cx| peers.disconnect(&id, cx));
                cx.spawn(async move |this, cx| {
                    let result = task.await;
                    let _gone = this.update(cx, |this, cx| {
                        this.error = result.err();
                        cx.notify();
                    });
                })
                .detach();
            }
            MachineCall::Pair(_) => {}
        }
    }

    fn sync(&mut self, machines: &Entity<Machines>, cx: &mut Context<Self>) {
        let mut known: Vec<(MachineId, MachineStatus)> = machines
            .read(cx)
            .machines()
            .map(|(id, status)| (id.clone(), status.clone()))
            .collect();
        known.sort_by_key(|(id, _)| (*id != MachineId::local(), id.0.clone()));
        let peers = self
            .services()
            .map(|services| services.peers.read(cx).rows.clone())
            .unwrap_or_default();
        let ended: Vec<MachineTile> = peers
            .iter()
            .filter(|peer| {
                !peer.paired() && !known.iter().any(|(id, _)| id.0 == peer.environment_id)
            })
            .map(|peer| MachineTile {
                id: peer.machine(),
                name: peer.name.clone(),
                address: peer.address().to_owned(),
                local: false,
                connect_again: Some(format!("{}/pair#code=", peer.base_url)),
                own: Some(peer.device_id.clone()),
            })
            .collect();
        self.tiles.retain(|tile| {
            known.iter().any(|(id, _)| *id == tile.id) || ended.iter().any(|end| end.id == tile.id)
        });
        self.panels
            .retain(|id, _| known.iter().any(|(known, _)| known == id));
        for tile in ended {
            match self.tiles.iter_mut().find(|known| known.id == tile.id) {
                Some(known) => *known = tile,
                None => self.tiles.push(tile),
            }
        }
        for (id, status) in known {
            let local = id == MachineId::local();
            let peer = peers.iter().find(|peer| peer.environment_id == id.0);
            let tile = MachineTile {
                name: match peer {
                    _ if local => "This Mac".into(),
                    Some(peer) => peer.name.clone(),
                    None => id.0.clone(),
                },
                address: match peer {
                    _ if local => "This Mac".into(),
                    Some(peer) => peer.address().to_owned(),
                    None => String::new(),
                },
                id: id.clone(),
                local,
                connect_again: None,
                own: peer.filter(|_| !local).map(|peer| peer.device_id.clone()),
            };
            match self.tiles.iter_mut().find(|known| known.id == id) {
                Some(known) => *known = tile,
                None => self.tiles.push(tile),
            }
            if let MachineStatus::Open { welcome } = &status
                && !local
                && let Some(remote) = &welcome.device
                && cx.has_global::<ThisApp>()
            {
                let adopted = cx.update_global::<ThisApp, _>(|app, _| app.adopt(remote));
                if let Some(adopted) = adopted {
                    self.identity_changed(&adopted, cx);
                }
            }
            let fresh = !self.panels.contains_key(&id);
            let now = (self.clock)();
            let panel = self.panels.entry(id.clone()).or_default();
            panel.online = matches!(status, MachineStatus::Open { .. });
            if let MachineStatus::Open { welcome } = &status {
                panel.release = Some(MachineRelease {
                    version: welcome.version.clone(),
                    stamp: welcome.stamp.clone(),
                });
                panel.seen_at = Some(now);
            }
            panel.connection = Some(status);
            if fresh {
                self.watch(machines, &id, cx);
            }
        }
        cx.notify();
    }

    fn watch(&mut self, machines: &Entity<Machines>, id: &MachineId, cx: &mut Context<Self>) {
        let mut feeds = Vec::new();
        let mut failures = Vec::new();
        let at = id.clone();
        failures.extend(
            feed::<MonitorStatsTopic, _, _>(machines, id, Default::default(), cx, {
                let at = at.clone();
                move |this: &mut Self, step, _| this.receive(&at, step, Panel::record_stats)
            })
            .map(|task| feeds.push(task))
            .err(),
        );
        failures.extend(
            feed::<BackendStatusTopic, _, _>(machines, id, Default::default(), cx, {
                let at = at.clone();
                move |this: &mut Self, step, _| {
                    this.receive(&at, step, |panel, status| panel.backend = Some(status))
                }
            })
            .map(|task| feeds.push(task))
            .err(),
        );
        failures.extend(
            feed::<AuthDevicesTopic, _, _>(machines, id, Default::default(), cx, {
                let at = at.clone();
                move |this: &mut Self, step, _| {
                    this.receive(&at, step, |panel, listed| {
                        panel.devices = Some(listed.devices)
                    })
                }
            })
            .map(|task| feeds.push(task))
            .err(),
        );
        let describe = machines
            .read(cx)
            .request::<BackendDescribe>(id, Default::default(), cx);
        feeds.push(cx.spawn(async move |this, cx| {
            let result = describe.await;
            let _gone = this.update(cx, |this, cx| {
                this.receive(
                    &at,
                    match result {
                        Ok(description) => Feed::Value(description),
                        Err(error) => Feed::Failed(error.to_string()),
                    },
                    |panel, description| panel.description = Some(description),
                );
                cx.notify();
            });
        }));
        let panel = self.panels.entry(id.clone()).or_default();
        panel.feeds = feeds;
        panel.error = failures.into_iter().next();
        self.watch_local_connections(machines, id, cx);
    }

    fn receive<V>(&mut self, id: &MachineId, step: Feed<V>, apply: impl FnOnce(&mut Panel, V)) {
        let now = (self.clock)();
        let panel = self.panels.entry(id.clone()).or_default();
        match step {
            Feed::Value(value) => {
                panel.error = None;
                panel.read_at = now;
                panel.seen_at = Some(now);
                apply(panel, value);
            }
            Feed::Failed(message) => panel.error = Some(message),
        }
    }

    pub fn set_tiles(&mut self, tiles: Vec<MachineTile>, cx: &mut Context<Self>) {
        for tile in &tiles {
            self.panels.entry(tile.id.clone()).or_default();
        }
        self.tiles = tiles;
        cx.notify();
    }

    pub fn set_local(&mut self, local: LocalService, cx: &mut Context<Self>) {
        self.local = local;
        cx.notify();
    }

    pub fn update_panel(
        &mut self,
        id: &MachineId,
        change: impl FnOnce(&mut Panel),
        cx: &mut Context<Self>,
    ) {
        change(self.panels.entry(id.clone()).or_default());
        cx.notify();
    }

    pub fn current(&self) -> Option<&MachineTile> {
        self.selected
            .as_ref()
            .and_then(|id| self.tiles.iter().find(|tile| &tile.id == id))
            .or_else(|| self.tiles.first())
    }

    pub(crate) fn panel(&self, id: &MachineId) -> Option<&Panel> {
        self.panels.get(id)
    }

    pub(crate) fn now(&self) -> i64 {
        (self.clock)()
    }

    pub fn title(&self, tile: &MachineTile) -> String {
        let panel = self.panel(&tile.id);
        panel
            .and_then(|panel| {
                panel
                    .backend
                    .as_ref()
                    .and_then(|backend| backend.name.clone())
            })
            .or_else(|| {
                panel.and_then(|panel| {
                    panel
                        .description
                        .as_ref()
                        .and_then(|description| description.name.clone())
                })
            })
            .or_else(|| {
                panel
                    .filter(|_| tile.local)
                    .and_then(|panel| panel.description.as_ref())
                    .map(|description| description.host_name.clone())
            })
            .unwrap_or_else(|| tile.name.clone())
    }

    fn service_of(&self, tile: &MachineTile) -> Option<MachineService> {
        tile.local.then(|| self.local.service()).flatten()
    }

    pub fn online(&self, tile: &MachineTile) -> bool {
        let online = self.panel(&tile.id).is_some_and(|panel| panel.online);
        online
            && (!tile.local
                || self.service_of(tile).is_none_or(|service| {
                    service.state == "running" || service.state == "update_pending"
                }))
    }

    pub fn controls(&self, tile: &MachineTile) -> Vec<(MachineControl, &'static str)> {
        if tile.connect_again.is_some() {
            return Vec::new();
        }
        let service = self.service_of(tile);
        let state = service.as_ref().map(|service| service.state.as_str());
        let unordered = service
            .as_ref()
            .is_some_and(|service| service.candidate.as_deref() == Some("unordered"));
        machine_controls(tile.local, service.as_ref())
            .into_iter()
            .filter(|control| {
                !(*control == MachineControl::Update && unordered && state == Some("stopped"))
            })
            .map(|control| {
                let label = match control {
                    MachineControl::Start
                        if !service.as_ref().is_some_and(|service| service.installed) =>
                    {
                        if self.local.damaged {
                            "Repair and Start"
                        } else {
                            "Install and Start"
                        }
                    }
                    _ => control_label(control),
                };
                (control, label)
            })
            .collect()
    }

    fn running(
        &self,
        tile: &MachineTile,
    ) -> Option<&minicode_connection::minicode_protocol::backend::RunningWork> {
        if !self.online(tile) {
            return None;
        }
        self.panel(&tile.id)
            .and_then(|panel| panel.backend.as_ref())
            .map(|backend| &backend.running)
    }

    fn control(&mut self, tile: &MachineTile, control: MachineControl, cx: &mut Context<Self>) {
        let title = self.title(tile);
        if control == MachineControl::Disconnect {
            self.dialog = Some(MachineDialog::Confirm(ConfirmDialog {
                title: format!("Disconnect {title}?"),
                body: "Pair again to connect to this machine. Its conversations stay there.".into(),
                label: "Disconnect",
                danger: true,
                then: Confirmed::Disconnect(tile.id.clone()),
            }));
            cx.notify();
            return;
        }
        if !tile.local {
            return;
        }
        let service = self.service_of(tile);
        let running = self.running(tile).cloned();
        if control == MachineControl::Update {
            let mut plan = machine_update_plan(service.as_ref(), running.as_ref());
            if self.local.identity_changed {
                plan.force = true;
                plan.confirm = true;
            }
            let identity = match self.local.identity_changed {
                true => format!(" {IDENTITY_CHANGED}"),
                false => String::new(),
            };
            if !plan.confirm {
                self.dispatch(
                    MachineCall::Local {
                        control,
                        force: plan.force,
                    },
                    cx,
                );
                return;
            }
            let confirm = match plan.stops {
                Some(stops) => ConfirmDialog {
                    title: "Stop running work and update?".into(),
                    body: format!(
                        "This stops {stops} and installs the update. This affects work in both MiniBot and Minicode on this Mac.{identity}"
                    ),
                    label: "Stop and update",
                    danger: true,
                    then: Confirmed::Local {
                        control,
                        force: plan.force,
                    },
                },
                None => ConfirmDialog {
                    title: "Install the update?".into(),
                    body: format!(
                        "Nothing is running right now. Work that starts before it installs will stop. This affects work in both MiniBot and Minicode on this Mac.{identity}"
                    ),
                    label: "Update",
                    danger: false,
                    then: Confirmed::Local {
                        control,
                        force: plan.force,
                    },
                },
            };
            self.dialog = Some(MachineDialog::Confirm(confirm));
            cx.notify();
            return;
        }
        if matches!(control, MachineControl::Start | MachineControl::Refresh) {
            self.dispatch(
                MachineCall::Local {
                    control,
                    force: false,
                },
                cx,
            );
            return;
        }
        let interrupts = running_summary(running.as_ref()).map_or_else(
            || "Nothing is running right now.".to_owned(),
            |work| format!("This interrupts {work}."),
        );
        let label = control_label(control);
        self.dialog = Some(MachineDialog::Confirm(ConfirmDialog {
            title: format!("{label} the shared service?"),
            body: format!(
                "{interrupts} This affects work in both MiniBot and Minicode on this Mac."
            ),
            label,
            danger: true,
            then: Confirmed::Local {
                control,
                force: false,
            },
        }));
        cx.notify();
    }

    pub(crate) fn confirmed(&mut self, then: Confirmed, cx: &mut Context<Self>) {
        self.dialog = None;
        match then {
            Confirmed::Local { control, force } => {
                self.dispatch(MachineCall::Local { control, force }, cx)
            }
            Confirmed::Disconnect(id) => self.dispatch(MachineCall::Disconnect(id), cx),
            Confirmed::Revoke { machine, device_id } => self.revoke(&machine, device_id, cx),
        }
        cx.notify();
    }

    fn retry(&mut self, tile: &MachineTile, cx: &mut Context<Self>) {
        if tile.local {
            self.dispatch(
                MachineCall::Local {
                    control: MachineControl::Refresh,
                    force: false,
                },
                cx,
            );
        }
        if let Some(sink) = &self.sink {
            let machines = sink.machines.clone();
            if !tile.local {
                machines.read(cx).reconnect(&tile.id);
            }
            self.watch(&machines, &tile.id, cx);
        }
        cx.notify();
    }

    fn uncertain(&self, tile: &MachineTile, cx: &App) -> Vec<UncertainCommand> {
        self.sink
            .as_ref()
            .map(|sink| sink.machines.read(cx).uncertain(&tile.id))
            .unwrap_or_default()
    }
}

pub fn control_label(control: MachineControl) -> &'static str {
    match control {
        MachineControl::Disconnect => "Disconnect",
        MachineControl::Restart => "Restart",
        MachineControl::Stop => "Stop",
        MachineControl::Start => "Start",
        MachineControl::Update => "Update",
        MachineControl::Refresh => "Retry",
    }
}

impl Render for MachinesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = minicode_ui::minibot_tokens(cx).clone();
        let current = self.current().cloned();
        let page = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap_4()
            .when(self.sink.is_none() && self.tiles.is_empty(), |page| {
                page.child(div().text_color(look.ink3).child("No machines yet."))
            })
            .children(current.map(|tile| self.detail(&tile, &look, cx)));
        let dialog = self.dialog_view(&look, window, cx);
        div()
            .w_full()
            .flex()
            .gap_6()
            .child(self.list(&look, cx))
            .child(page)
            .children(dialog)
    }
}

pub fn pages(
    machines: Entity<Machines>,
    machine: MachineId,
    machine_name: String,
    cx: &mut App,
) -> [(Page, AnyView); 3] {
    let connectors = crate::machine_tools::open_connectors(
        machines.clone(),
        machine.clone(),
        machine_name.clone(),
        cx,
    );
    let skills = crate::machine_tools::open_skills(machines.clone(), machine, machine_name, cx);
    let page = cx.new(|cx| MachinesPage::connected(machines, cx));
    [
        (Page::Machines, page.into()),
        (Page::Connectors, connectors.into()),
        (Page::Skills, skills.into()),
    ]
}
