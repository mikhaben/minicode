use minicode_protocol::PROTOCOL_GENERATION;
use minicode_protocol::auth::{DeviceKind, DeviceView};
use minicode_protocol::backend::{BackendDescription, Platform, RunningWork};
use minicode_protocol::frames::BuildStamp;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineRelease {
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub stamp: Option<BuildStamp>,
}

pub fn build_label(release: Option<&MachineRelease>, build: Option<&str>) -> Option<String> {
    let stamp = release.and_then(|release| release.stamp.as_ref());
    let commit = stamp.map(|stamp| {
        let short: String = stamp.commit.chars().take(7).collect();
        if stamp.dirty {
            format!("{short}-dirty")
        } else {
            short
        }
    });
    let parts: Vec<String> = [release.and_then(|release| release.version.clone()), commit]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect();
    if parts.is_empty() {
        build.map(str::to_owned)
    } else {
        Some(parts.join(" · "))
    }
}

pub fn device_build_label(device: &DeviceView) -> Option<String> {
    build_label(
        Some(&MachineRelease {
            version: device.app_version.clone(),
            stamp: device.app_stamp.clone(),
        }),
        None,
    )
}

pub fn device_update_note(device: &DeviceView) -> Option<&'static str> {
    let generation = device.app_protocol?;
    if generation > PROTOCOL_GENERATION {
        Some("This machine's backend is older than this device's app. Update the backend.")
    } else if generation < PROTOCOL_GENERATION {
        Some("This device's app is older than this machine's backend. Update the app.")
    } else {
        None
    }
}

pub fn system_label(description: &BackendDescription) -> String {
    let platform = match description.platform {
        Platform::Darwin => "macOS",
        Platform::Linux => "Linux",
        Platform::Unknown => "Unknown system",
    };
    let arch = if description.platform == Platform::Darwin && description.arch == "aarch64" {
        "arm64"
    } else {
        description.arch.as_str()
    };
    format!("{platform} · {arch}")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunningItem {
    pub kind: String,
    pub count: u32,
    pub label: String,
}

pub fn running_items(running: &RunningWork) -> Vec<RunningItem> {
    running
        .kinds
        .iter()
        .filter(|(_, count)| **count > 0)
        .map(|(kind, count)| RunningItem {
            kind: kind.clone(),
            count: *count,
            label: super::monitor::work_label(kind, *count),
        })
        .collect()
}

pub fn device_kind_label(kind: DeviceKind) -> &'static str {
    match kind {
        DeviceKind::Desktop => "Computer",
        DeviceKind::Mobile => "Phone",
        DeviceKind::Web => "Browser",
        DeviceKind::Unknown => "Device",
    }
}

const COMMAND_LABELS: [(&str, &str); 8] = [
    ("sessions.create", "New session"),
    ("sessions.fork", "Fork chat"),
    ("sessions.send", "Message"),
    ("sessions.steer", "Steer message"),
    ("sessions.queue", "Queued message"),
    ("sessions.editLastTurn", "Edited message"),
    ("sessions.configure", "Model change"),
    ("sessions.cancel", "Stop"),
];

pub fn command_label(method: &str) -> &str {
    COMMAND_LABELS
        .iter()
        .find(|(known, _)| *known == method)
        .map_or(method, |(_, label)| label)
}

pub fn fork_refusal_message(reason: Option<&str>) -> Option<&'static str> {
    match reason? {
        "session_running" => Some("Wait for the current turn to finish before forking this chat."),
        "session_needs_input" => {
            Some("Respond to the pending approval or question before forking this chat.")
        }
        "session_sending" => {
            Some("Wait for the message in its Undo window to send before forking this chat.")
        }
        "session_empty" => Some("Send a message before forking this chat."),
        "fork_unsupported" => Some("Forking chats is not supported in this app."),
        "ask_session" => Some("Ask sessions cannot be forked."),
        _ => None,
    }
}
