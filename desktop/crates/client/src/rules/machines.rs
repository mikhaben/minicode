use minicode_protocol::auth::{DeviceIdentity, DeviceKind};
use minicode_protocol::backend::BackendIdentityParams;
use serde::{Deserialize, Serialize};

use minicode_kernel::js_trim;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MachineEventKind {
    Paired,
    Disconnected,
    AccessEnded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EventActor {
    This,
    Machine,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineEvent {
    pub event: MachineEventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actor: Option<EventActor>,
    pub at: i64,
}

pub const MACHINE_HISTORY: usize = 50;
pub const HISTORY_PAGE: usize = 20;

pub fn with_machine_event(history: &[MachineEvent], event: MachineEvent) -> Vec<MachineEvent> {
    std::iter::once(event)
        .chain(history.iter().cloned())
        .take(MACHINE_HISTORY)
        .collect()
}

pub fn machine_event_title(event: &MachineEvent, machine: &str, device: &str) -> String {
    match (event.event, event.actor) {
        (MachineEventKind::Disconnected, Some(actor)) => format!(
            "Disconnected by {}",
            if actor == EventActor::This {
                device
            } else {
                machine
            }
        ),
        (MachineEventKind::Paired, _) => "Paired".to_owned(),
        (MachineEventKind::Disconnected, None) => "Disconnected".to_owned(),
        (MachineEventKind::AccessEnded, _) => "Access ended".to_owned(),
    }
}

pub const MACHINE_NAME_CHARS: usize = 100;
pub const DEVICE_NAME_CHARS: usize = 64;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineIdentityChange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

pub fn machine_identity_params(change: &MachineIdentityChange) -> BackendIdentityParams {
    let name = change.name.as_deref().map(js_trim);
    BackendIdentityParams {
        name: name.filter(|name| !name.is_empty()).map(str::to_owned),
        clear_name: name.is_some_and(str::is_empty),
        icon: change.icon.clone(),
        clear_icon: false,
    }
}

fn has_control(text: &str) -> bool {
    text.chars().any(char::is_control)
}

pub fn machine_name_problem(name: &str) -> Option<String> {
    let trimmed = js_trim(name);
    if has_control(trimmed) {
        return Some("A machine name can't hold a control character.".to_owned());
    }
    let chars = trimmed.chars().count();
    (chars > MACHINE_NAME_CHARS).then(|| {
        format!("A machine name is too long: name_chars={MACHINE_NAME_CHARS}, asked for {chars}")
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum DeviceNameIssue {
    Blank,
    Control,
    TooLong { chars: usize },
}

pub fn device_name_issue(name: &str) -> Option<DeviceNameIssue> {
    let trimmed = js_trim(name);
    if trimmed.is_empty() {
        return Some(DeviceNameIssue::Blank);
    }
    if has_control(trimmed) {
        return Some(DeviceNameIssue::Control);
    }
    let chars = trimmed.chars().count();
    (chars > DEVICE_NAME_CHARS).then_some(DeviceNameIssue::TooLong { chars })
}

pub fn device_name_problem(name: &str) -> Option<String> {
    Some(match device_name_issue(name)? {
        DeviceNameIssue::Blank => "A device name can't be blank.".to_owned(),
        DeviceNameIssue::Control => "A device name can't hold a control character.".to_owned(),
        DeviceNameIssue::TooLong { chars } => format!(
            "A device name is too long: device_name_chars={DEVICE_NAME_CHARS}, asked for {chars}"
        ),
    })
}

pub fn edit_device_identity(
    current: &DeviceIdentity,
    change: &MachineIdentityChange,
    now: i64,
) -> Result<DeviceIdentity, String> {
    let name = change
        .name
        .as_deref()
        .map_or_else(|| current.name.clone(), |name| js_trim(name).to_owned());
    if let Some(problem) = device_name_problem(&name) {
        return Err(problem);
    }
    Ok(DeviceIdentity {
        name,
        icon: change
            .icon
            .clone()
            .or_else(|| current.icon.clone())
            .filter(|icon| !icon.is_empty()),
        updated_at: now,
    })
}

pub fn adopt_device_identity(
    current: &DeviceIdentity,
    remote: &DeviceIdentity,
) -> Option<DeviceIdentity> {
    if remote.updated_at <= current.updated_at || device_name_problem(&remote.name).is_some() {
        return None;
    }
    Some(DeviceIdentity {
        name: js_trim(&remote.name).to_owned(),
        icon: remote.icon.clone().filter(|icon| !icon.is_empty()),
        updated_at: remote.updated_at,
    })
}

pub const MACHINE_ICONS: [&str; 16] = [
    "laptop",
    "computer",
    "phone",
    "server",
    "cloud",
    "home",
    "work",
    "office",
    "cpu",
    "database",
    "game",
    "coffee",
    "travel",
    "rocket",
    "satellite",
    "atom",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MachineVia {
    Ssh,
    Paired,
    This,
}

pub fn default_machine_icon(via: MachineVia) -> &'static str {
    if via == MachineVia::Ssh {
        "server"
    } else {
        "laptop"
    }
}

pub fn default_device_icon(kind: DeviceKind) -> Option<&'static str> {
    (kind == DeviceKind::Mobile).then_some("phone")
}

pub fn is_machine_icon(id: Option<&str>) -> bool {
    MACHINE_ICONS.contains(&id.unwrap_or(""))
}

pub fn same_connection<T: PartialEq>(a: &[T], b: &[T]) -> bool {
    a == b
}

pub fn has_machine_choice<T>(machines: &[T]) -> bool {
    machines.len() >= 2
}

#[cfg(test)]
mod tests {
    #[test]
    fn machine_choice_requires_at_least_two_machines() {
        assert!(!super::has_machine_choice::<()>(&[]));
        assert!(!super::has_machine_choice(&[()]));
        assert!(super::has_machine_choice(&[(), ()]));
        assert!(super::has_machine_choice(&[(), (), ()]));
    }
}
