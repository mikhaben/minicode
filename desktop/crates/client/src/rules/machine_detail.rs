use minicode_protocol::PROTOCOL_GENERATION;
use minicode_protocol::remote::{Machine, MachineConnection, MachineProblemKind};

use super::machine_status::LinkState;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailState {
    Connected,
    Disconnected,
    Unavailable,
    UpdateRequired,
    NeedsSignIn,
    SignInRefused,
    Reconnecting,
    Offline,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailTone {
    Plain,
    Warn,
    Bad,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DetailAction {
    Update,
    StartBackend,
    Retry,
    Reconnect,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DetailNote {
    pub text: String,
    pub tone: DetailTone,
    pub action: Option<DetailAction>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusTone {
    Ok,
    Warn,
    Neutral,
    Bad,
}

pub fn status_badge(state: DetailState) -> (&'static str, StatusTone, bool) {
    match state {
        DetailState::Connected => ("Connected", StatusTone::Ok, false),
        DetailState::Reconnecting => ("Reconnecting", StatusTone::Warn, true),
        DetailState::Offline => ("Offline", StatusTone::Neutral, false),
        DetailState::NeedsSignIn => ("Needs sign-in", StatusTone::Warn, false),
        DetailState::SignInRefused => ("Sign-in refused", StatusTone::Bad, false),
        DetailState::UpdateRequired => ("Update required", StatusTone::Warn, false),
        DetailState::Unavailable => ("Unavailable", StatusTone::Neutral, false),
        DetailState::Disconnected => ("Disconnected", StatusTone::Neutral, false),
    }
}

pub fn ssh_detail_state(machine: &Machine, hub_open: bool) -> DetailState {
    let problem = machine.problem.as_ref().map(|problem| problem.kind);
    if machine.connection == MachineConnection::Disconnected {
        DetailState::Disconnected
    } else if !hub_open {
        DetailState::Unavailable
    } else if problem == Some(MachineProblemKind::ProtocolMismatch) {
        DetailState::UpdateRequired
    } else if machine.connection == MachineConnection::Connected {
        match machine.protocol {
            Some(protocol) if protocol != PROTOCOL_GENERATION => DetailState::UpdateRequired,
            _ => DetailState::Connected,
        }
    } else if problem == Some(MachineProblemKind::AuthRefused) {
        DetailState::NeedsSignIn
    } else if problem == Some(MachineProblemKind::HostKeyRefused) {
        DetailState::SignInRefused
    } else {
        DetailState::Offline
    }
}

pub fn peer_reconnecting_label(message: &str) -> String {
    format!(
        "Reconnecting: {}.",
        message.trim_end_matches(['.', '!', '?'])
    )
}

pub fn peer_detail_state(paired: bool, link: Option<&LinkState>) -> (DetailState, Option<String>) {
    if !paired {
        return (DetailState::Disconnected, None);
    }
    match link {
        Some(LinkState::Open) => (DetailState::Connected, None),
        Some(LinkState::Failed { reason, message }) if reason == "protocol_mismatch" => {
            (DetailState::UpdateRequired, Some(message.clone()))
        }
        Some(LinkState::Failed { reason, .. }) if reason == "unpaired" => {
            (DetailState::Unavailable, None)
        }
        Some(LinkState::Failed { message, .. }) => {
            (DetailState::Unavailable, Some(message.clone()))
        }
        Some(LinkState::Reconnecting { message, .. }) => (
            DetailState::Reconnecting,
            Some(peer_reconnecting_label(message)),
        ),
        Some(LinkState::Connecting) | None => (DetailState::Reconnecting, None),
    }
}

pub struct NoteInput<'a> {
    pub state: DetailState,
    pub paired: bool,
    pub message: Option<&'a str>,
    pub job: Option<&'a str>,
    pub hub_name: &'a str,
    pub machine_name: &'a str,
}

pub fn detail_note(input: &NoteInput) -> Option<DetailNote> {
    let NoteInput {
        state,
        paired,
        hub_name,
        machine_name,
        ..
    } = *input;
    if state == DetailState::Disconnected {
        return None;
    }
    let fallback = match state {
        DetailState::Unavailable if !paired => Some(format!(
            "SSH machines connect through {hub_name}’s backend, which is not running."
        )),
        DetailState::UpdateRequired if paired => Some(format!("Update Minicode on {machine_name}")),
        DetailState::UpdateRequired => Some(format!(
            "Its backend speaks an older protocol. Update installs {hub_name}’s build over SSH and restarts it there."
        )),
        _ => None,
    };
    let text = input
        .job
        .or(input.message)
        .map(str::to_owned)
        .or(fallback)?;
    let tone = match state {
        DetailState::SignInRefused => DetailTone::Bad,
        DetailState::Unavailable if paired => DetailTone::Bad,
        DetailState::Reconnecting | DetailState::UpdateRequired | DetailState::NeedsSignIn => {
            DetailTone::Warn
        }
        _ => DetailTone::Plain,
    };
    let action = match (state, paired) {
        (DetailState::UpdateRequired, false) => Some(DetailAction::Update),
        (DetailState::Unavailable, false) => Some(DetailAction::StartBackend),
        (
            DetailState::Unavailable | DetailState::Reconnecting | DetailState::UpdateRequired,
            true,
        ) => Some(DetailAction::Retry),
        (DetailState::NeedsSignIn | DetailState::SignInRefused, _) => Some(DetailAction::Reconnect),
        _ => None,
    };
    Some(DetailNote { text, tone, action })
}

#[cfg(test)]
#[path = "machine_detail_tests.rs"]
mod tests;
