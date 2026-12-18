use minicode_launch::{Launch, ParityState, parity_state};
use serde_json::Value;

use crate::cards::{CARD_KINDS, CardKind};
use crate::platform::{PlatformState, platform_state};
use crate::startup::Startup;
use crate::store::{Store, ThemeMode};

const LAYOUT_KEY: &str = "minibot.layout.v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapturePlan {
    pub platform_state: Option<String>,
    pub theme: Option<ThemeMode>,
    pub opened: Option<CardKind>,
}

fn url_open(url: &str) -> Option<&str> {
    url.split(['?', '&'])
        .find_map(|pair| pair.strip_prefix("open="))
}

fn url_state(url: &str) -> Option<String> {
    url.split(['?', '&'])
        .find_map(|pair| pair.strip_prefix("state="))
        .map(str::to_owned)
}

fn stored_theme(state: &ParityState) -> Result<Option<ThemeMode>, String> {
    let Some(layout) = state.storage.get(LAYOUT_KEY) else {
        return Ok(None);
    };
    let layout: Value = serde_json::from_str(layout)
        .map_err(|error| format!("{LAYOUT_KEY} in the state's storage is not JSON: {error}"))?;
    match layout["theme"].as_str() {
        None => Ok(None),
        Some(theme) => serde_json::from_value(Value::String(theme.to_owned()))
            .map(Some)
            .map_err(|_| format!("{LAYOUT_KEY} theme {theme} is not system, light or dark")),
    }
}

pub fn capture_plan(id: &str) -> Result<CapturePlan, String> {
    let state = parity_state(id)?;
    if state.app != "minibot" {
        return Err(format!(
            "parity state {id} belongs to {}, not minibot",
            state.app
        ));
    }
    let opened = match url_open(&state.url) {
        None => None,
        Some(open) if open.starts_with("card:") => Some(
            open.strip_prefix("card:")
                .and_then(|id| CARD_KINDS.into_iter().find(|kind| kind.id() == id))
                .ok_or_else(|| {
                    format!(
                        "parity state {id} opens {}, a screen this build does not have yet",
                        state.url
                    )
                })?,
        ),
        Some(open)
            if open.starts_with("settings:")
                || open.starts_with("session:")
                || matches!(open, "search" | "new-task" | "subagents") =>
        {
            None
        }
        Some(open) => {
            return Err(format!(
                "parity state {id} has no native capture route for {open}"
            ));
        }
    };
    Ok(CapturePlan {
        platform_state: url_state(&state.url),
        theme: stored_theme(&state)?,
        opened,
    })
}

pub fn launch_state(launch: &Launch) -> Result<(PlatformState, ThemeMode), String> {
    let plan = launch
        .screenshot
        .as_ref()
        .map(|shot| capture_plan(&shot.state))
        .transpose()?;
    if plan.is_some() && launch.platform_state.is_some() {
        return Err(
            "--screenshot takes its platform state from the parity state; drop --platform-state"
                .into(),
        );
    }
    let state = plan.as_ref().map_or(launch.platform_state.clone(), |plan| {
        plan.platform_state.clone()
    });
    let mut platform = platform_state(state.as_deref())?;
    let store = Store::open(&launch.data_root);
    let theme = plan.and_then(|plan| plan.theme).unwrap_or_else(|| {
        store
            .as_ref()
            .map_or(ThemeMode::default(), |store| store.theme())
    });
    if let Err(error) = store {
        platform.startup.get_or_insert(Startup::Failed {
            message: error.to_string(),
            store_root: Some(launch.data_root.clone()),
        });
    }
    Ok((platform, theme))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_live_state_maps_its_url_state_and_stored_theme() {
        assert_eq!(
            capture_plan("minibot-long-reply"),
            Ok(CapturePlan {
                platform_state: Some("long-reply".into()),
                theme: None,
                opened: None,
            })
        );
        assert_eq!(
            capture_plan("minibot-long-reply-light").map(|plan| plan.theme),
            Ok(Some(ThemeMode::Light))
        );
    }

    #[test]
    fn live_capture_routes_include_search_settings_and_side_chats() {
        assert!(capture_plan("minibot-uncertain").is_ok());
        assert_eq!(
            capture_plan("minibot-card-flights").map(|plan| plan.opened),
            Ok(Some(CardKind::Flights))
        );
        assert!(capture_plan("minibot-search").is_ok());
        assert!(capture_plan("minibot-settings-skills").is_ok());
    }

    #[test]
    fn an_unknown_or_minicode_state_is_refused() {
        assert!(capture_plan("no-such-state").is_err());
        let error = capture_plan("minicode-view-session-demo").expect_err("minicode");
        assert!(error.contains("not minibot"), "{error}");
    }
}
