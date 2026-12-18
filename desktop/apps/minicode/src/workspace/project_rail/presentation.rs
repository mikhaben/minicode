use super::super::machine_states::MachineChoice;
use super::*;
use minicode_app_client::rules::machine_status::ConnectionState;

pub struct Remote {
    pub name: Option<String>,
    pub connection: &'static str,
}

pub(super) fn remote(
    path: &str,
    outside_machine: bool,
    choices: &[MachineChoice],
) -> Option<Remote> {
    let (env, _) = crate::scope::host_path(path);
    let env = env.filter(|_| outside_machine)?;
    let machine = choices
        .iter()
        .find(|choice| choice.env.as_deref() == Some(&env));
    Some(Remote {
        name: machine.map(|machine| machine.name.clone()),
        connection: match machine.map(|machine| &machine.state) {
            None => "Machine not connected on this computer",
            Some(ConnectionState::Connected) => "Connected",
            Some(ConnectionState::Connecting { .. }) => "Connecting",
            _ => "Reconnecting",
        },
    })
}

pub(super) fn mute_status(path: &str, cx: &App) -> Option<String> {
    let store = crate::notifications::prefs::of(cx)?;
    let store = store.read(cx);
    let project = store.project_for(path)?;
    let clock = crate::notifications::mute::app_clock(cx);
    minicode_app_client::rules::notification_prefs::mute_status(
        store.preference(&project.id),
        crate::notifications::prefs::now(),
        &crate::notifications::mute::rule_clock(&clock),
    )
}
