use std::time::Duration;

use minicode_app_client::rules::machine_status::LinkState;

use crate::startup::Startup;

pub const PREVIEW_SCENARIOS: &[&str] = &[
    "long-values",
    "populated",
    "empty",
    "loading",
    "error",
    "offline",
    "permission-denied",
];

const STATES: &[&str] = &[
    "home",
    "turn-error",
    "no-machines",
    "conversation-loading",
    "offline-no-cache",
    "cached-offline",
    "saved-offline",
    "forbidden",
    "not-found",
    "uncertain",
    "uncertain-archive",
    "queued",
    "long-reply",
    "long-feed",
    "read-only-child",
    "long",
    "streaming",
    "agents",
    "approval",
    "attachments",
    "received-attachments",
    "accounts",
    "accounts-empty",
    "accounts-loading",
    "accounts-error",
    "archives-empty",
    "archives-loading",
    "archives-offline",
    "startup-loading",
    "startup-error",
    "accounts-several",
    "accounts-one",
    "accounts-full",
    "accounts-signing",
    "accounts-failed",
    "accounts-unavailable",
    "accounts-assigned-token",
    "agent-report-done",
    "agent-report-failed",
    "agent-report-stopped",
    "agent-report-question",
    "agent-report-approval",
    "agent-report-messaged",
    "agent-report-queued",
    "notifications-prompt",
    "notifications-denied",
    "notifications-unsupported",
    "machines-three",
    "machines-one",
    "machines-many-devices",
    "machines-connecting",
    "machines-failed",
    "machines-unpaired",
    "local-absent",
    "local-stopped",
    "local-starting",
    "local-running",
    "local-failed",
    "local-failed-home",
    "local-ready",
    "local-pending",
    "local-available",
    "local-older",
    "local-outdated",
    "local-refused",
    "background",
    "subagents",
    "subagents-idle",
    "subagents-many",
    "subagents-none",
    "agent-status-working",
    "agent-status-thinking",
    "agent-status-sending",
    "agent-status-approval",
    "agent-status-question",
    "agent-status-background",
    "agent-status-done",
    "agent-status-failed",
    "agent-status-stopped",
    "background-commands",
    "background-mixed",
    "background-duplicates",
    "background-empty",
    "background-pi",
    "background-offline",
    "background-output-error",
    "background-refused",
    "background-held",
];

const OFFLINE_AFTER: Duration = Duration::from_millis(1000);

fn failed(reason: &str, message: &str) -> LinkState {
    LinkState::Failed {
        reason: reason.into(),
        message: message.into(),
    }
}

pub fn offline_later() -> LinkState {
    LinkState::Reconnecting {
        attempt: 1,
        message: "Synthetic offline machine".into(),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlatformState {
    pub forced: Option<LinkState>,
    pub offline_after: Option<Duration>,
    pub preview: String,
    pub scenario: &'static str,
    pub startup: Option<Startup>,
}

fn preview_name(scenario: &str) -> &'static str {
    match scenario {
        "long-values" => "Long-value sample preview",
        "empty" => "Empty preview",
        "loading" => "Loading preview",
        "error" => "Error preview",
        "offline" => "Offline preview",
        "permission-denied" => "Permission preview",
        _ => "Sample data",
    }
}

fn preview_scenario(state: Option<&str>) -> &'static str {
    match state {
        Some(id) => PREVIEW_SCENARIOS
            .iter()
            .copied()
            .find(|scenario| *scenario == id)
            .unwrap_or(match id {
                "saved-offline" | "cached-offline" => "offline",
                _ => "populated",
            }),
        None => "populated",
    }
}

fn preview_label(state: Option<&str>) -> String {
    format!("{} · Not saved", preview_name(preview_scenario(state)))
}

pub fn known_states() -> impl Iterator<Item = &'static str> {
    PREVIEW_SCENARIOS.iter().chain(STATES).copied()
}

pub fn platform_state(id: Option<&str>) -> Result<PlatformState, String> {
    let Some(id) = id else {
        return Ok(PlatformState {
            forced: None,
            offline_after: None,
            preview: preview_label(None),
            scenario: preview_scenario(None),
            startup: None,
        });
    };
    if !known_states().any(|known| known == id) {
        return Err(format!(
            "unknown platform state {id}; known: {}",
            known_states().collect::<Vec<_>>().join(", ")
        ));
    }
    let forced = match id {
        "background-offline" | "saved-offline" | "offline-no-cache" => {
            Some(failed("disconnected", "Synthetic machine is offline"))
        }
        "machines-connecting" => Some(LinkState::Connecting),
        "machines-failed" => Some(failed(
            "disconnected",
            "Synthetic connection refused. Check the machine address.",
        )),
        "machines-unpaired" => Some(failed(
            "unpaired",
            "Synthetic machine was disconnected. Pair it again.",
        )),
        _ => None,
    };
    let offline_after = matches!(id, "offline" | "cached-offline").then_some(OFFLINE_AFTER);
    Ok(PlatformState {
        forced,
        offline_after,
        preview: preview_label(Some(id)),
        scenario: preview_scenario(Some(id)),
        startup: Startup::synthetic(id),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parity_state_ids() -> Vec<String> {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../parity/states.json");
        let text = std::fs::read_to_string(path).expect("read desktop/parity/states.json");
        let parity: serde_json::Value = serde_json::from_str(&text).expect("parse states");
        let mut ids: Vec<String> = parity["states"]
            .as_array()
            .expect("states.json states is a list")
            .iter()
            .filter(|state| state["app"] == "minibot")
            .filter_map(|state| state["url"].as_str())
            .filter_map(|url| {
                url.split(['?', '&'])
                    .find_map(|pair| pair.strip_prefix("state="))
                    .map(str::to_owned)
            })
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }

    #[test]
    fn every_minibot_parity_state_is_a_known_platform_state() {
        let ids = parity_state_ids();
        assert!(ids.len() > 50, "{ids:?}");
        let unknown: Vec<_> = ids
            .iter()
            .filter(|id| !known_states().any(|known| known == id.as_str()))
            .collect();
        assert!(unknown.is_empty(), "{unknown:?}");
    }

    #[test]
    fn the_preview_label_names_the_states_scenario_as_the_desktop_mock_does() {
        assert_eq!(preview_label(None), "Sample data · Not saved");
        assert_eq!(preview_label(Some("long-reply")), "Sample data · Not saved");
        assert_eq!(preview_label(Some("empty")), "Empty preview · Not saved");
        assert_eq!(
            preview_label(Some("cached-offline")),
            "Offline preview · Not saved"
        );
    }

    #[test]
    fn an_unknown_state_is_refused_with_the_known_list() {
        let error = platform_state(Some("no-such-state")).expect_err("unknown");
        assert!(
            error.starts_with("unknown platform state no-such-state; known: long-values,"),
            "{error}"
        );
    }

    #[test]
    fn the_platform_half_matches_the_desktop_synthetic_source() {
        assert_eq!(
            platform_state(Some("machines-unpaired"))
                .expect("known")
                .forced,
            Some(failed(
                "unpaired",
                "Synthetic machine was disconnected. Pair it again."
            ))
        );
        let offline = platform_state(Some("offline")).expect("known");
        assert_eq!(offline.offline_after, Some(OFFLINE_AFTER));
        assert_eq!(offline.forced, None);
        assert_eq!(platform_state(Some("home")).expect("known").forced, None);
        assert_eq!(platform_state(None).expect("none").offline_after, None);
    }

    #[test]
    fn the_startup_states_hold_the_start_screen_as_the_desktop_mock_does() {
        let startup = |id| platform_state(Some(id)).expect("known").startup;
        assert_eq!(startup("startup-loading"), Some(Startup::Waiting));
        assert_eq!(
            startup("startup-error"),
            Some(Startup::Failed {
                message: "Synthetic startup failed: saved machine list could not be read".into(),
                store_root: None,
            })
        );
        assert_eq!(startup("home"), None);
        assert_eq!(platform_state(None).expect("none").startup, None);
    }
}
