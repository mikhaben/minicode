#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IslandKind {
    Stopped,
    Starting,
    Setup,
    Failed,
    Outdated,
    Offline,
}

impl IslandKind {
    pub fn as_str(self) -> &'static str {
        match self {
            IslandKind::Stopped => "stopped",
            IslandKind::Starting => "starting",
            IslandKind::Setup => "setup",
            IslandKind::Failed => "failed",
            IslandKind::Outdated => "outdated",
            IslandKind::Offline => "offline",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IslandAction {
    Start,
    InstallAndStart,
    TryAgain,
}

impl IslandAction {
    pub fn label(self) -> &'static str {
        match self {
            IslandAction::Start => "Start",
            IslandAction::InstallAndStart => "Install and Start",
            IslandAction::TryAgain => "Try again",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MachineIsland {
    pub kind: IslandKind,
    pub title: String,
    pub detail: Option<String>,
    pub action: Option<IslandAction>,
}

pub struct Failure<'a> {
    pub reason: &'a str,
    pub message: &'a str,
}

pub struct LocalService<'a> {
    pub busy: Option<&'a str>,
    pub error: Option<&'a str>,
    pub running: bool,
}

pub struct IslandRead<'a> {
    pub failure: Option<Failure<'a>>,
    pub local: Option<LocalService<'a>>,
    pub offline: bool,
    pub waiting: bool,
}

pub fn is_local_service_refusal(reason: &str) -> bool {
    matches!(reason, "stopped" | "not_installed" | "start_failed")
}

const STARTING_TITLE: &str = "Starting the service…";
const START_FAILED_TITLE: &str = "The service on this Mac couldn’t start";

fn island(kind: IslandKind, title: &str) -> MachineIsland {
    MachineIsland {
        kind,
        title: title.to_owned(),
        detail: None,
        action: None,
    }
}

fn filled(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.is_empty())
}

pub fn machine_island(read: &IslandRead) -> Option<MachineIsland> {
    let own = read
        .failure
        .as_ref()
        .is_some_and(|failure| is_local_service_refusal(failure.reason));
    let local = read.local.as_ref();
    let busy = local.and_then(|local| filled(local.busy));
    if own && let Some(error) = local.and_then(|local| filled(local.error)) {
        return Some(MachineIsland {
            detail: Some(error.to_owned()),
            action: Some(IslandAction::TryAgain),
            ..island(IslandKind::Failed, START_FAILED_TITLE)
        });
    }
    let coming_up = matches!(busy, Some("starting" | "restarting" | "updating"))
        || local.is_some_and(|local| local.running);
    if own && coming_up {
        return Some(island(IslandKind::Starting, STARTING_TITLE));
    }
    let act = |action| busy.is_none().then_some(action);
    let Some(failure) = &read.failure else {
        return read.offline.then(|| {
            if read.waiting {
                island(IslandKind::Starting, STARTING_TITLE)
            } else {
                island(IslandKind::Offline, "Conversation offline")
            }
        });
    };
    Some(match failure.reason {
        "stopped" => MachineIsland {
            action: act(IslandAction::Start),
            ..island(IslandKind::Stopped, "The service on this Mac is stopped")
        },
        "not_installed" => MachineIsland {
            action: act(IslandAction::InstallAndStart),
            ..island(IslandKind::Setup, "This Mac doesn’t have the service yet")
        },
        "start_failed" => MachineIsland {
            detail: Some(failure.message.to_owned()),
            action: act(IslandAction::TryAgain),
            ..island(IslandKind::Failed, START_FAILED_TITLE)
        },
        "app_outdated" => MachineIsland {
            detail: Some("Install the latest MiniBot.".into()),
            ..island(IslandKind::Outdated, "This app is older than its backend")
        },
        _ => island(
            IslandKind::Offline,
            filled(Some(failure.message)).unwrap_or("Offline"),
        ),
    })
}
