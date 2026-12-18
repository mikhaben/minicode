use std::collections::HashSet;

use jiff::tz::TimeZone;
use minicode_protocol::PROTOCOL_GENERATION;

use super::time::{AgoStyle, DateText, format_ago};

pub const RECONNECT_GRACE_MS: i64 = 10_000;
pub const CONNECTING_SHOWN_AFTER_MS: i64 = 2_000;
pub const CONNECTING_SHOWN_FOR_MS: i64 = 2_000;

pub struct ProtocolMismatchText {
    pub app: &'static str,
    pub backend: &'static str,
    pub both: &'static str,
}

pub const PROTOCOL_MISMATCH_TEXT: ProtocolMismatchText = ProtocolMismatchText {
    app: "This app is older than this machine's backend. Install the latest app.",
    backend: "This machine's backend is older than this app. Update the backend on that machine.",
    both: "This app and this machine's backend are incompatible versions. Update both.",
};

pub fn protocol_mismatch_text(supported: &[u32]) -> &'static str {
    if supported
        .iter()
        .any(|generation| *generation > PROTOCOL_GENERATION)
    {
        PROTOCOL_MISMATCH_TEXT.app
    } else if supported
        .iter()
        .any(|generation| *generation < PROTOCOL_GENERATION)
    {
        PROTOCOL_MISMATCH_TEXT.backend
    } else {
        PROTOCOL_MISMATCH_TEXT.both
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkState {
    Connecting,
    Open,
    Reconnecting { attempt: u32, message: String },
    Failed { reason: String, message: String },
}

impl LinkState {
    fn is_open(&self) -> bool {
        matches!(self, LinkState::Open)
    }

    fn is_failed(&self) -> bool {
        matches!(self, LinkState::Failed { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineConnection {
    pub status: LinkState,
    pub last_seen: Option<i64>,
    pub grace: bool,
    pub slow: bool,
    pub checking: bool,
    pub network: bool,
}

pub struct ConnectionGrace {
    connection: MachineConnection,
    checking_at_ms: Option<i64>,
    slow_at_ms: Option<i64>,
    grace_ends_ms: Option<i64>,
    slow_since_ms: Option<i64>,
    shown_ends_ms: Option<i64>,
}

impl ConnectionGrace {
    pub fn new(status: LinkState, network: bool) -> ConnectionGrace {
        ConnectionGrace {
            connection: MachineConnection {
                status,
                last_seen: None,
                grace: false,
                slow: false,
                checking: false,
                network,
            },
            checking_at_ms: None,
            slow_at_ms: None,
            grace_ends_ms: None,
            slow_since_ms: None,
            shown_ends_ms: None,
        }
    }

    pub fn connection(&self) -> &MachineConnection {
        &self.connection
    }

    pub fn next_deadline_ms(&self) -> Option<i64> {
        self.slow_at_ms
            .into_iter()
            .chain(self.checking_at_ms)
            .chain(self.grace_ends_ms)
            .chain(self.shown_ends_ms)
            .min()
    }

    pub fn update(&mut self, next: LinkState, last_heard_ms: Option<i64>, now_ms: i64) {
        let was_open = self.connection.status.is_open();
        let was_checking = self.connection.checking && next != self.connection.status;
        if next != self.connection.status {
            self.checking_at_ms = None;
            self.connection.checking = false;
        }
        if was_checking {
            self.slow_since_ms = Some(now_ms);
        }
        let last_seen = if !next.is_open() && was_open {
            Some(last_heard_ms.unwrap_or(now_ms))
        } else {
            self.connection.last_seen
        };
        let grace = !next.is_open() && !next.is_failed() && (was_open || self.connection.grace);
        let shown_until = self
            .slow_since_ms
            .map(|since| since + CONNECTING_SHOWN_FOR_MS)
            .filter(|until| {
                next.is_open() && (self.connection.slow || was_checking) && now_ms < *until
            });
        if !grace {
            self.stop();
        }
        self.shown_ends_ms = shown_until;
        self.connection = MachineConnection {
            status: next,
            last_seen,
            grace,
            slow: shown_until.is_some() || (grace && (self.connection.slow || was_checking)),
            checking: self.connection.checking,
            network: self.connection.network,
        };
        if grace {
            self.arm(now_ms);
        }
    }

    pub fn start(&mut self, now_ms: i64) -> bool {
        let status = &self.connection.status;
        if self.connection.grace || status.is_open() || status.is_failed() {
            return false;
        }
        self.connection.grace = true;
        self.connection.slow = false;
        self.arm(now_ms);
        true
    }

    pub fn restart(&mut self, now_ms: i64) -> bool {
        self.stop();
        self.connection.grace = false;
        self.connection.slow = false;
        self.start(now_ms)
    }

    pub fn set_probing(&mut self, pending: bool, now_ms: i64) -> bool {
        if pending && self.connection.status.is_open() {
            if self.checking_at_ms.is_none() && !self.connection.checking {
                self.checking_at_ms = Some(now_ms + CONNECTING_SHOWN_AFTER_MS);
            }
            return false;
        }
        self.checking_at_ms = None;
        std::mem::replace(&mut self.connection.checking, false)
    }

    pub fn set_network(&mut self, online: bool) {
        self.connection.network = online;
    }

    pub fn stop(&mut self) {
        self.slow_at_ms = None;
        self.grace_ends_ms = None;
        self.shown_ends_ms = None;
    }

    pub fn advance(&mut self, now_ms: i64, held: bool) -> bool {
        let mut changed = false;
        if self.checking_at_ms.is_some_and(|at| at <= now_ms) {
            self.checking_at_ms = None;
            self.connection.checking = true;
            changed = true;
        }
        if let Some(at) = self.slow_at_ms.filter(|at| *at <= now_ms) {
            self.slow_at_ms = None;
            if self.connection.grace {
                self.connection.slow = true;
                self.slow_since_ms = Some(at);
                changed = true;
            }
        }
        if self.shown_ends_ms.is_some_and(|at| at <= now_ms) {
            self.shown_ends_ms = None;
            if !self.connection.grace && self.connection.slow {
                self.connection.slow = false;
                changed = true;
            }
        }
        if self.grace_ends_ms.is_some_and(|at| at <= now_ms) {
            self.grace_ends_ms = None;
            if self.connection.grace && !held {
                self.connection.grace = false;
                self.connection.slow = false;
                changed = true;
            }
        }
        changed
    }

    fn arm(&mut self, now_ms: i64) {
        if self.grace_ends_ms.is_some() {
            return;
        }
        self.slow_at_ms = Some(now_ms + CONNECTING_SHOWN_AFTER_MS);
        self.grace_ends_ms = Some(now_ms + RECONNECT_GRACE_MS);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MachineStatusKind {
    Online,
    Connecting,
    Reconnecting,
    Offline,
    Disconnected,
    NeedsPairing,
    NeedsSignIn,
    SignInRefused,
}

impl MachineStatusKind {
    pub const ALL: [MachineStatusKind; 8] = [
        MachineStatusKind::Online,
        MachineStatusKind::Connecting,
        MachineStatusKind::Reconnecting,
        MachineStatusKind::Offline,
        MachineStatusKind::Disconnected,
        MachineStatusKind::NeedsPairing,
        MachineStatusKind::NeedsSignIn,
        MachineStatusKind::SignInRefused,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            MachineStatusKind::Online => "online",
            MachineStatusKind::Connecting => "connecting",
            MachineStatusKind::Reconnecting => "reconnecting",
            MachineStatusKind::Offline => "offline",
            MachineStatusKind::Disconnected => "disconnected",
            MachineStatusKind::NeedsPairing => "needs-pairing",
            MachineStatusKind::NeedsSignIn => "needs-sign-in",
            MachineStatusKind::SignInRefused => "sign-in-refused",
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            MachineStatusKind::Online => "Online",
            MachineStatusKind::Connecting => "Connecting…",
            MachineStatusKind::Reconnecting => "Reconnecting…",
            MachineStatusKind::Offline => "Offline",
            MachineStatusKind::Disconnected => "Disconnected",
            MachineStatusKind::NeedsPairing => "Needs pairing",
            MachineStatusKind::NeedsSignIn => "Needs sign-in",
            MachineStatusKind::SignInRefused => "Sign-in refused",
        }
    }

    pub fn title(self, name: &str) -> String {
        match self {
            MachineStatusKind::Online => format!("{name} is online"),
            MachineStatusKind::Connecting => format!("Connecting to {name}"),
            MachineStatusKind::Reconnecting => format!("Reconnecting to {name}"),
            MachineStatusKind::Offline => format!("{name} is offline"),
            MachineStatusKind::Disconnected => format!("Disconnected from {name}"),
            MachineStatusKind::NeedsPairing => format!("{name} needs pairing"),
            MachineStatusKind::NeedsSignIn => format!("{name} needs sign-in"),
            MachineStatusKind::SignInRefused => format!("{name} refused sign-in"),
        }
    }

    fn group_title(self, count: usize) -> Option<String> {
        match self {
            MachineStatusKind::Connecting => Some(format!("Connecting to {count} machines")),
            MachineStatusKind::Reconnecting => Some(format!("Reconnecting to {count} machines")),
            MachineStatusKind::Offline => Some(format!("{count} machines are offline")),
            MachineStatusKind::Disconnected => Some(format!("Disconnected from {count} machines")),
            MachineStatusKind::NeedsPairing => Some(format!("{count} machines need pairing")),
            MachineStatusKind::NeedsSignIn => Some(format!("{count} machines need sign-in")),
            MachineStatusKind::Online | MachineStatusKind::SignInRefused => None,
        }
    }
}

fn needs_pairing(reason: &str) -> bool {
    reason == "unpaired" || reason == "environment_mismatch"
}

pub fn machine_status_kind(status: &LinkState, grace: Option<bool>) -> MachineStatusKind {
    match status {
        LinkState::Open => MachineStatusKind::Online,
        LinkState::Failed { reason, .. } if needs_pairing(reason) => {
            MachineStatusKind::NeedsPairing
        }
        LinkState::Failed { .. } => MachineStatusKind::Offline,
        _ if grace == Some(false) => MachineStatusKind::Offline,
        LinkState::Reconnecting { .. } => MachineStatusKind::Reconnecting,
        LinkState::Connecting => MachineStatusKind::Connecting,
    }
}

const MINUTE_S: i64 = 60;
const HOUR_S: i64 = 60 * MINUTE_S;
const DAY_S: i64 = 24 * HOUR_S;

pub fn machine_duration(milliseconds: i64) -> String {
    let seconds = (milliseconds / 1000).max(0);
    if seconds >= DAY_S {
        format!("{} d {} h", seconds / DAY_S, seconds % DAY_S / HOUR_S)
    } else if seconds >= HOUR_S {
        format!("{} h {} min", seconds / HOUR_S, seconds % HOUR_S / MINUTE_S)
    } else {
        format!("{} min", seconds / MINUTE_S)
    }
}

pub struct Clock<'a> {
    pub now_ms: i64,
    pub tz: &'a TimeZone,
    pub text: &'a dyn DateText,
}

impl Clock<'_> {
    fn ago(&self, at_ms: i64) -> String {
        format_ago(at_ms, self.now_ms, AgoStyle::Compact, self.tz, self.text)
    }
}

pub fn machine_status_text(
    kind: MachineStatusKind,
    started_at_ms: Option<i64>,
    last_seen_ms: Option<i64>,
    clock: &Clock,
) -> String {
    let word = kind.word();
    match (kind, started_at_ms, last_seen_ms) {
        (MachineStatusKind::Online, Some(started), _) => {
            format!("{word} · up {}", machine_duration(clock.now_ms - started))
        }
        (MachineStatusKind::Offline, _, Some(seen)) => {
            format!("{word} · last seen {}", clock.ago(seen))
        }
        _ => word.into(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Checking,
    Connecting,
    Reconnecting,
    Updating,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateNeeded {
    App,
    Backend,
    Both,
}

impl UpdateNeeded {
    fn line(self) -> &'static str {
        match self {
            UpdateNeeded::App => "update this app",
            UpdateNeeded::Backend => "update its backend",
            UpdateNeeded::Both => "update the app and its backend",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Offline {
    pub attempt: Option<u32>,
    pub last_seen: Option<i64>,
    pub message: Option<String>,
    pub network_down: bool,
    pub through: Option<String>,
    pub update: Option<UpdateNeeded>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConnectionState {
    Connected,
    Disconnected,
    Unpaired,
    Reset,
    NeedsSignIn,
    SignInRefused,
    Connecting { progress: Option<Progress> },
    Offline(Offline),
}

fn update_of(reason: &str, message: &str) -> Option<UpdateNeeded> {
    match reason {
        "app_outdated" => Some(UpdateNeeded::App),
        "protocol_mismatch" if message == PROTOCOL_MISMATCH_TEXT.app => Some(UpdateNeeded::App),
        "protocol_mismatch" if message == PROTOCOL_MISMATCH_TEXT.backend => {
            Some(UpdateNeeded::Backend)
        }
        "protocol_mismatch" => Some(UpdateNeeded::Both),
        _ => None,
    }
}

pub fn unheld_daemon_state(connection: &MachineConnection) -> ConnectionState {
    if connection.status.is_open() {
        return ConnectionState::Connected;
    }
    if connection.network && connection.grace {
        let progress = connection
            .slow
            .then_some(if connection.last_seen.is_none() {
                Progress::Connecting
            } else {
                Progress::Reconnecting
            });
        return ConnectionState::Connecting { progress };
    }
    let offline = Offline {
        last_seen: connection.last_seen,
        network_down: !connection.network,
        ..Offline::default()
    };
    ConnectionState::Offline(match &connection.status {
        LinkState::Open | LinkState::Connecting => offline,
        LinkState::Reconnecting { attempt, message } => Offline {
            attempt: Some(*attempt),
            message: Some(message.clone()),
            ..offline
        },
        LinkState::Failed { reason, .. } if reason == "unpaired" => {
            return ConnectionState::Unpaired;
        }
        LinkState::Failed { reason, .. } if reason == "environment_mismatch" => {
            return ConnectionState::Reset;
        }
        LinkState::Failed { reason, message } => Offline {
            message: Some(message.clone()),
            update: update_of(reason, message),
            ..offline
        },
    })
}

pub fn shown_daemon_state(connection: &MachineConnection) -> ConnectionState {
    if connection.checking {
        return ConnectionState::Connecting {
            progress: Some(Progress::Checking),
        };
    }
    if !connection.network || !connection.slow {
        return unheld_daemon_state(connection);
    }
    ConnectionState::Connecting {
        progress: Some(if connection.last_seen.is_none() {
            Progress::Connecting
        } else {
            Progress::Reconnecting
        }),
    }
}

pub fn connection_status_kind(state: &ConnectionState) -> MachineStatusKind {
    match state {
        ConnectionState::Connected => MachineStatusKind::Online,
        ConnectionState::Connecting {
            progress: Some(Progress::Reconnecting | Progress::Updating),
        } => MachineStatusKind::Reconnecting,
        ConnectionState::Connecting { .. } => MachineStatusKind::Connecting,
        ConnectionState::Disconnected => MachineStatusKind::Disconnected,
        ConnectionState::Offline(_) => MachineStatusKind::Offline,
        ConnectionState::Unpaired | ConnectionState::Reset => MachineStatusKind::NeedsPairing,
        ConnectionState::NeedsSignIn => MachineStatusKind::NeedsSignIn,
        ConnectionState::SignInRefused => MachineStatusKind::SignInRefused,
    }
}

pub fn connection_word(state: &ConnectionState) -> &'static str {
    match state {
        ConnectionState::Connecting {
            progress: Some(Progress::Updating),
        } => "Updating…",
        ConnectionState::Connecting {
            progress: Some(Progress::Checking),
        } => "Checking connection…",
        _ => connection_status_kind(state).word(),
    }
}

pub fn connection_shown(state: &ConnectionState) -> bool {
    !matches!(
        state,
        ConnectionState::Connected | ConnectionState::Connecting { progress: None }
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerAction {
    Connect,
    Retry,
    Pair,
    Add,
    SignIn,
}

impl BannerAction {
    pub fn as_str(self) -> &'static str {
        match self {
            BannerAction::Connect => "connect",
            BannerAction::Retry => "retry",
            BannerAction::Pair => "pair",
            BannerAction::Add => "add",
            BannerAction::SignIn => "sign-in",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BannerAction::Connect => "Connect",
            BannerAction::Retry => "Retry",
            BannerAction::Pair | BannerAction::Add => "Pair again",
            BannerAction::SignIn => "Sign in",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerTone {
    Warn,
    Info,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BannerInfo {
    pub tone: BannerTone,
    pub title: String,
    pub detail: Option<String>,
    pub busy: bool,
    pub action: Option<BannerAction>,
}

pub const RESET_TEXT: &str = "This machine was reset. Pair it again.";

pub struct BannerContext<'a> {
    pub clock: Clock<'a>,
    pub device: &'a str,
    pub saved_at_ms: Option<i64>,
}

fn state_action(state: &ConnectionState) -> Option<BannerAction> {
    match state {
        ConnectionState::Disconnected => Some(BannerAction::Connect),
        ConnectionState::Offline(offline) => (offline.through.is_none()
            && offline.update != Some(UpdateNeeded::App))
        .then_some(BannerAction::Retry),
        ConnectionState::Unpaired => Some(BannerAction::Pair),
        ConnectionState::Reset => Some(BannerAction::Add),
        ConnectionState::NeedsSignIn | ConnectionState::SignInRefused => Some(BannerAction::SignIn),
        ConnectionState::Connected | ConnectionState::Connecting { .. } => None,
    }
}

fn info(tone: BannerTone, title: String, detail: Option<String>) -> BannerInfo {
    BannerInfo {
        tone,
        title,
        detail,
        busy: false,
        action: None,
    }
}

pub fn banner_info(
    name: &str,
    state: &ConnectionState,
    context: &BannerContext,
) -> Option<BannerInfo> {
    let action = state_action(state);
    let warn = |kind: MachineStatusKind, detail: String| {
        Some(info(BannerTone::Warn, kind.title(name), Some(detail)))
    };
    let shown = match state {
        ConnectionState::Connected | ConnectionState::Connecting { progress: None } => None,
        ConnectionState::Connecting {
            progress: Some(progress),
        } => {
            let title = if *progress == Progress::Updating {
                format!("{name} is updating")
            } else if *progress == Progress::Checking {
                format!("Checking connection to {name}")
            } else {
                connection_status_kind(state).title(name)
            };
            return Some(BannerInfo {
                busy: true,
                ..info(BannerTone::Info, title, None)
            });
        }
        ConnectionState::Disconnected => Some(info(
            BannerTone::Info,
            MachineStatusKind::Disconnected.title(name),
            Some("Sessions keep running on the machine.".into()),
        )),
        ConnectionState::Offline(offline) if offline.update.is_some() => Some(info(
            BannerTone::Warn,
            format!("Can’t connect to {name}"),
            offline.message.clone(),
        )),
        ConnectionState::Offline(offline) => {
            let seen = offline
                .last_seen
                .map(|seen| format!(" · last seen {}", context.clock.ago(seen)))
                .unwrap_or_default();
            let detail = if let Some(saved) = context.saved_at_ms {
                format!("Last updated {}", context.clock.ago(saved))
            } else if let Some(through) = &offline.through {
                format!("Reached through {through}")
            } else if offline.network_down {
                format!("Waiting for network{seen}")
            } else if let Some(attempt) = offline.attempt {
                format!("Reconnecting · attempt {attempt}{seen}")
            } else {
                offline
                    .message
                    .clone()
                    .unwrap_or_else(|| "Not reachable".into())
            };
            warn(MachineStatusKind::Offline, detail)
        }
        ConnectionState::Unpaired => warn(
            MachineStatusKind::NeedsPairing,
            format!("{name} unpaired this {}.", context.device),
        ),
        ConnectionState::Reset => warn(MachineStatusKind::NeedsPairing, RESET_TEXT.into()),
        ConnectionState::NeedsSignIn => warn(
            MachineStatusKind::NeedsSignIn,
            "SSH asks for a password.".into(),
        ),
        ConnectionState::SignInRefused => warn(
            MachineStatusKind::SignInRefused,
            "SSH refused the key. Check it in Connections.".into(),
        ),
    };
    shown.map(|shown| BannerInfo { action, ..shown })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionLine {
    pub word: &'static str,
    pub detail: Option<String>,
    pub action: Option<BannerAction>,
}

pub fn connection_line(state: &ConnectionState, context: &BannerContext) -> Option<ConnectionLine> {
    if !connection_shown(state) {
        return None;
    }
    let detail = match state {
        ConnectionState::Offline(offline) => {
            if let Some(update) = offline.update {
                Some(update.line().to_owned())
            } else if let Some(through) = &offline.through {
                Some(format!("reached through {through}"))
            } else {
                let seen = offline
                    .last_seen
                    .map(|seen| format!("last seen {}", context.clock.ago(seen)));
                if offline.network_down {
                    Some(
                        ["waiting for network".to_owned()]
                            .into_iter()
                            .chain(seen)
                            .collect::<Vec<_>>()
                            .join(" · "),
                    )
                } else {
                    seen
                }
            }
        }
        ConnectionState::Disconnected => Some("sessions keep running".into()),
        ConnectionState::Unpaired => Some(format!("unpaired this {}", context.device)),
        ConnectionState::Reset => Some("this machine was reset".into()),
        ConnectionState::NeedsSignIn => Some("SSH asks for a password".into()),
        ConnectionState::SignInRefused => Some("SSH refused the key".into()),
        ConnectionState::Connected | ConnectionState::Connecting { .. } => None,
    };
    Some(ConnectionLine {
        word: connection_word(state),
        detail: detail.filter(|detail| !detail.is_empty()),
        action: state_action(state),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineBannerRow {
    pub machine: String,
    pub name: String,
    pub word: &'static str,
    pub detail: Option<String>,
    pub busy: bool,
    pub action: Option<BannerAction>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MachineBanner {
    Machine {
        machine: String,
        info: BannerInfo,
    },
    Device {
        info: BannerInfo,
    },
    Group {
        info: BannerInfo,
        rows: Vec<MachineBannerRow>,
        retry_all: Option<Vec<String>>,
    },
}

pub struct BannerMachine<'a> {
    pub machine: &'a str,
    pub name: &'a str,
    pub state: &'a ConnectionState,
}

pub fn machine_banners(
    machines: &[BannerMachine],
    context: &BannerContext,
    listed: Option<&HashSet<String>>,
    device_card: bool,
) -> Vec<MachineBanner> {
    let connecting =
        |entry: &BannerMachine| matches!(entry.state, ConnectionState::Connecting { .. });
    let visible: Vec<bool> = machines
        .iter()
        .map(|entry| connection_shown(entry.state))
        .collect();
    let quiet: Vec<bool> = machines
        .iter()
        .map(|entry| {
            connecting(entry)
                && !connection_shown(entry.state)
                && listed.is_some_and(|listed| listed.contains(entry.machine))
        })
        .collect();
    let counted = |flags: &[bool]| flags.iter().filter(|flag| **flag).count();
    let hold = counted(&visible) + counted(&quiet) >= 2;
    let shown: Vec<&BannerMachine> = machines
        .iter()
        .enumerate()
        .filter(|(index, _)| visible[*index] || (hold && quiet[*index]))
        .map(|(_, entry)| entry)
        .collect();
    let waits = |entry: &BannerMachine| {
        device_card
            && matches!(entry.state, ConnectionState::Offline(offline) if offline.network_down)
    };
    let offline = shown.iter().any(|entry| waits(entry));
    let mut banners = Vec::new();
    if offline {
        banners.push(MachineBanner::Device {
            info: info(
                BannerTone::Warn,
                format!("This {} is offline", context.device),
                Some("Waiting for network".into()),
            ),
        });
    }
    let rest: Vec<&BannerMachine> = shown
        .into_iter()
        .filter(|entry| {
            !waits(entry)
                && !(offline
                    && matches!(
                        entry.state,
                        ConnectionState::Connecting { .. } | ConnectionState::Offline(_)
                    ))
        })
        .collect();
    match rest.as_slice() {
        [] => return banners,
        [only] => {
            if let Some(info) = banner_info(only.name, only.state, context) {
                banners.push(MachineBanner::Machine {
                    machine: only.machine.to_owned(),
                    info,
                });
            }
            return banners;
        }
        _ => {}
    }
    let rows: Vec<MachineBannerRow> = rest
        .iter()
        .map(|entry| {
            let line = connection_line(entry.state, context).unwrap_or(ConnectionLine {
                word: connection_word(entry.state),
                detail: None,
                action: None,
            });
            MachineBannerRow {
                machine: entry.machine.to_owned(),
                name: entry.name.to_owned(),
                word: line.word,
                detail: line.detail,
                busy: connecting(entry),
                action: line.action,
            }
        })
        .collect();
    let kinds: Vec<MachineStatusKind> = rest
        .iter()
        .map(|entry| connection_status_kind(entry.state))
        .collect();
    let one_kind = kinds.iter().all(|kind| *kind == kinds[0]);
    let title = one_kind
        .then(|| kinds[0].group_title(rest.len()))
        .flatten()
        .unwrap_or_else(|| format!("{} machines aren’t connected", rest.len()));
    if rest.iter().all(|entry| connecting(entry)) {
        banners.push(MachineBanner::Group {
            info: BannerInfo {
                busy: true,
                ..info(BannerTone::Info, title, None)
            },
            rows,
            retry_all: None,
        });
        return banners;
    }
    let warns = rest.iter().any(|entry| {
        banner_info(entry.name, entry.state, context)
            .is_some_and(|info| info.tone == BannerTone::Warn)
    });
    let retrying: Vec<String> = rows
        .iter()
        .filter(|row| row.action == Some(BannerAction::Retry))
        .map(|row| row.machine.clone())
        .collect();
    banners.push(MachineBanner::Group {
        info: info(
            if warns {
                BannerTone::Warn
            } else {
                BannerTone::Info
            },
            title,
            None,
        ),
        rows,
        retry_all: (retrying.len() >= 2).then_some(retrying),
    });
    banners
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnectionTone {
    On,
    Pending,
    Failed,
    Off,
}

pub fn connection_tone(state: &ConnectionState) -> ConnectionTone {
    match state {
        ConnectionState::Connected => ConnectionTone::On,
        ConnectionState::Connecting { .. } => ConnectionTone::Pending,
        ConnectionState::Disconnected => ConnectionTone::Off,
        ConnectionState::Offline(_)
        | ConnectionState::Unpaired
        | ConnectionState::Reset
        | ConnectionState::NeedsSignIn
        | ConnectionState::SignInRefused => ConnectionTone::Failed,
    }
}
