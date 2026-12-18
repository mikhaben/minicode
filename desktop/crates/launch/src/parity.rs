use std::collections::BTreeMap;
use std::time::Duration;

use gpui::{Keystroke, Modifiers};
use minicode_ui::locator::Find;
use serde_json::{Map, Value};

#[path = "parity_expect.rs"]
mod expectation;

const STATES: &str = include_str!("../../../parity/states.json");
const NATIVE_FORMS: &str =
    "click_id, click_label, type with into_id or into_label, wait_id, wait_label, key, pause";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Click(Find),
    Type { text: String, into: Find },
    Wait(Find),
    Key(Keystroke),
    Pause(Duration),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParityState {
    pub id: String,
    pub app: String,
    pub url: String,
    pub storage: BTreeMap<String, String>,
    pub actions: Vec<Action>,
}

pub const PLATFORM: &str = if cfg!(target_os = "macos") {
    "macos"
} else {
    "linux"
};

pub fn parity_state(id: &str) -> Result<ParityState, String> {
    parse_state(STATES, PLATFORM, id)
}

pub fn parity_state_ids() -> Result<Vec<String>, String> {
    Ok(states(STATES)?
        .iter()
        .filter(|state| state["platform"] == PLATFORM)
        .filter_map(|state| state["id"].as_str().map(str::to_owned))
        .collect())
}

fn states(text: &str) -> Result<Vec<Value>, String> {
    let mut parity: Value = serde_json::from_str(text)
        .map_err(|error| format!("desktop/parity/states.json does not parse: {error}"))?;
    serde_json::from_value(parity["states"].take())
        .map_err(|error| format!("desktop/parity/states.json states is not a list: {error}"))
}

pub fn parse_actions(text: &str) -> Result<Vec<Action>, String> {
    let actions: Vec<Value> = serde_json::from_str(text)
        .map_err(|error| format!("actions must be a JSON list: {error}"))?;
    actions
        .iter()
        .enumerate()
        .map(|(index, action)| {
            action
                .as_object()
                .ok_or_else(|| "an action must be an object".to_owned())
                .and_then(native_form)
                .map_err(|error| format!("action {} {action}: {error}", index + 1))
        })
        .collect()
}

fn parse_state(text: &str, platform: &str, id: &str) -> Result<ParityState, String> {
    let states = states(text)?;
    let state = states
        .iter()
        .find(|state| state["id"] == id && state["platform"] == platform)
        .ok_or_else(|| format!("no {platform} parity state {id} in desktop/parity/states.json"))?;
    let mut actions = state["actions"]
        .as_array()
        .ok_or_else(|| format!("parity state {id}: actions must be a list"))?
        .iter()
        .enumerate()
        .map(|(index, action)| {
            native_action(action).map_err(|error| {
                format!("parity state {id} action {} {action}: {error}", index + 1)
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(selector) = state["expect"].as_str() {
        actions.push(Action::Wait(expectation::state_target(
            state["app"].as_str().unwrap_or_default(),
            id,
            selector,
        )?));
    }
    let storage = match &state["storage"] {
        Value::Null => BTreeMap::new(),
        storage => serde_json::from_value(storage.clone()).map_err(|error| {
            format!("parity state {id}: storage must map keys to strings: {error}")
        })?,
    };
    Ok(ParityState {
        id: id.to_owned(),
        app: state["app"].as_str().unwrap_or_default().to_owned(),
        url: state["url"].as_str().unwrap_or_default().to_owned(),
        storage,
        actions,
    })
}

fn native_action(action: &Value) -> Result<Action, String> {
    let action = action
        .as_object()
        .ok_or_else(|| "an action must be an object".to_owned())?;
    match action.get("native") {
        Some(native) => native
            .as_object()
            .ok_or_else(|| "native must be an object".to_owned())
            .and_then(native_form),
        None if ["click", "into", "wait"]
            .iter()
            .any(|key| action.contains_key(*key)) =>
        {
            Err(format!(
                "it names a CSS selector, which the native apps cannot follow; give it a \"native\" form ({NATIVE_FORMS})"
            ))
        }
        None => native_form(action),
    }
}

fn text(form: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    match form.get(key) {
        None => Ok(None),
        Some(Value::String(text)) if !text.is_empty() => Ok(Some(text.clone())),
        Some(other) => Err(format!("{key} must be a non-empty string, got {other}")),
    }
}

fn find(form: &Map<String, Value>, id: &str, label: &str) -> Result<Option<Find>, String> {
    match (text(form, id)?, text(form, label)?) {
        (Some(_), Some(_)) => Err(format!("give {id} or {label}, not both")),
        (Some(id), None) => Ok(Some(Find::Id(id))),
        (None, Some(label)) => Ok(Some(Find::Label(label))),
        (None, None) => Ok(None),
    }
}

fn flag(form: &Map<String, Value>, key: &str) -> Result<bool, String> {
    match form.get(key) {
        None => Ok(false),
        Some(Value::Bool(set)) => Ok(*set),
        Some(other) => Err(format!("{key} must be true or false, got {other}")),
    }
}

fn gpui_key(key: &str) -> String {
    let key = key.to_lowercase();
    match key.strip_prefix("arrow") {
        Some(direction) if !direction.is_empty() => direction.to_owned(),
        _ => key,
    }
}

fn only(form: &Map<String, Value>, allowed: &[&str], action: Action) -> Result<Action, String> {
    let unknown: Vec<&str> = form
        .keys()
        .map(String::as_str)
        .filter(|key| !allowed.contains(key))
        .collect();
    if unknown.is_empty() {
        Ok(action)
    } else {
        Err(format!("unknown fields {}", unknown.join(", ")))
    }
}

fn native_form(form: &Map<String, Value>) -> Result<Action, String> {
    if let Some(target) = find(form, "click_id", "click_label")? {
        return only(form, &["click_id", "click_label"], Action::Click(target));
    }
    if let Some(typed) = text(form, "type")? {
        let into = find(form, "into_id", "into_label")?
            .ok_or_else(|| "type needs into_id or into_label".to_owned())?;
        return only(
            form,
            &["type", "into_id", "into_label"],
            Action::Type { text: typed, into },
        );
    }
    if let Some(target) = find(form, "wait_id", "wait_label")? {
        return only(form, &["wait_id", "wait_label"], Action::Wait(target));
    }
    if let Some(key) = text(form, "key")? {
        let keystroke = Keystroke {
            modifiers: Modifiers {
                platform: flag(form, "meta")?,
                shift: flag(form, "shift")?,
                alt: flag(form, "alt")?,
                control: flag(form, "ctrl")?,
                function: false,
            },
            key: gpui_key(&key),
            key_char: None,
        };
        return only(
            form,
            &["key", "meta", "shift", "alt", "ctrl"],
            Action::Key(keystroke),
        );
    }
    if let Some(pause) = form.get("pause") {
        let ms = pause
            .as_u64()
            .ok_or_else(|| format!("pause must be whole milliseconds, got {pause}"))?;
        return only(form, &["pause"], Action::Pause(Duration::from_millis(ms)));
    }
    Err(format!(
        "unknown action; the native forms are {NATIVE_FORMS}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_action_files_reject_unknown_fields_and_conflicting_targets_by_step() {
        assert_eq!(
            parse_actions(r#"[{"wait_id":"ready"}]"#),
            Ok(vec![Action::Wait(Find::Id("ready".into()))])
        );
        for (actions, diagnostic) in [
            (
                r#"[{"key":"Escape"},{"wait_id":"a","wait_label":"b"}]"#,
                "give wait_id or wait_label, not both",
            ),
            (
                r#"[{"key":"Escape"},{"type":"x","into_id":"field","extra":true}]"#,
                "unknown fields extra",
            ),
            (
                r#"[{"key":"Escape"},{"native":{"wait_id":"x"}}]"#,
                "unknown action",
            ),
        ] {
            let error = parse_actions(actions).expect_err(actions);
            assert!(error.starts_with("action 2 "), "{error}");
            assert!(error.contains(diagnostic), "{error}");
        }
    }

    fn one(actions: &str) -> Result<Vec<Action>, String> {
        let text = format!(
            r#"{{"families": {{}}, "states": [{{"id": "s", "app": "minibot", "platform": "macos", "url": "/", "actions": {actions}}}]}}"#
        );
        parse_state(&text, "macos", "s").map(|state| state.actions)
    }

    fn label(text: &str) -> Find {
        Find::Label(text.into())
    }

    #[test]
    fn react_actions_whose_meaning_carries_over_replay_as_they_are() {
        assert_eq!(
            one(r#"[{"click_label": "Next"}, {"pause": 250}]"#),
            Ok(vec![
                Action::Click(label("Next")),
                Action::Pause(Duration::from_millis(250)),
            ])
        );
        let Ok(actions) =
            one(r#"[{"key": "p", "meta": true, "shift": true}, {"key": "ArrowDown"}]"#)
        else {
            panic!("keys parse");
        };
        let [Action::Key(palette), Action::Key(down)] = actions.as_slice() else {
            panic!("{actions:?}");
        };
        assert_eq!(
            palette.to_string(),
            Keystroke::parse("cmd-shift-p").expect("parses").to_string()
        );
        assert_eq!(down.key, "down");
    }

    #[test]
    fn a_css_action_replays_its_native_form_and_without_one_is_refused_by_position() {
        assert_eq!(
            one(
                r#"[{"wait": ".composer textarea", "native": {"wait_label": "Message Mini"}}, {"type": "Hi", "into": "textarea", "native": {"type": "Hi", "into_label": "Message Mini"}}, {"click": "button[aria-label=\"New\"]", "native": {"click_id": "new"}}]"#
            ),
            Ok(vec![
                Action::Wait(label("Message Mini")),
                Action::Type {
                    text: "Hi".into(),
                    into: label("Message Mini")
                },
                Action::Click(Find::Id("new".into())),
            ])
        );
        let error = one(r#"[{"click_label": "Next"}, {"type": "Hi", "into": "textarea"}]"#)
            .expect_err("css");
        assert!(error.starts_with("parity state s action 2 "), "{error}");
        assert!(error.contains("names a CSS selector"), "{error}");
    }

    #[test]
    fn a_malformed_native_form_is_refused_naming_what_is_wrong() {
        let refused = |actions: &str, expected: &str| {
            let error = one(actions).expect_err(actions);
            assert!(error.contains(expected), "{error}");
        };
        refused(
            r#"[{"click_id": "a", "click_label": "b"}]"#,
            "give click_id or click_label, not both",
        );
        refused(
            r#"[{"type": "x", "native": {"type": "x"}}]"#,
            "type needs into_id or into_label",
        );
        refused(
            r#"[{"click_label": "Next", "near": "x"}]"#,
            "unknown fields near",
        );
        refused(r#"[{"pause": "1s"}]"#, "pause must be whole milliseconds");
        refused(
            r#"[{"key": "p", "meta": "yes"}]"#,
            "meta must be true or false",
        );
        refused(r#"[{"hover": "x"}]"#, "unknown action");
    }

    #[test]
    fn every_minibot_state_resolves_to_native_actions() {
        let refused: Vec<String> = parity_state_ids()
            .expect("ids")
            .iter()
            .filter_map(|id| parity_state(id).err())
            .filter(|error| !error.contains("names a CSS selector"))
            .collect();
        assert!(refused.is_empty(), "{refused:#?}");
        let unresolved: Vec<String> = parity_state_ids()
            .expect("ids")
            .iter()
            .filter(|id| id.starts_with("minibot-"))
            .filter_map(|id| parity_state(id).err())
            .collect();
        assert!(unresolved.is_empty(), "{unresolved:#?}");
    }

    #[test]
    fn every_platform_state_replays_its_actions_and_checks_its_expect_target() {
        let unresolved: Vec<String> = states(STATES)
            .expect("states")
            .iter()
            .filter_map(|state| {
                let id = state["id"].as_str().expect("state id");
                let platform = state["platform"].as_str().expect("platform");
                match parse_state(STATES, platform, id) {
                    Ok(state) if matches!(state.actions.last(), Some(Action::Wait(_))) => None,
                    Ok(_) => Some(format!("{platform}/{id} has no final expect check")),
                    Err(error) => Some(format!("{platform}/{id}: {error}")),
                }
            })
            .collect();
        assert!(unresolved.is_empty(), "{unresolved:#?}");
    }

    #[test]
    fn a_state_keeps_its_app_url_and_storage() {
        let state = parity_state("minibot-long-reply-light").expect("state");
        assert_eq!(state.app, "minibot");
        assert!(state.url.contains("state=long-reply"), "{}", state.url);
        assert!(state.storage.contains_key("minibot.layout.v1"));
        assert!(parity_state("no-such-state").is_err());
    }

    #[test]
    fn a_state_id_resolves_on_the_platform_that_runs_it() {
        let text = r#"{"families": {}, "states": [
            {"id": "s", "app": "minicode", "platform": "macos", "url": "/mac", "actions": []},
            {"id": "s", "app": "minicode", "platform": "linux", "url": "/linux", "actions": []}
        ]}"#;
        assert_eq!(
            parse_state(text, "linux", "s").map(|state| state.url),
            Ok("/linux".into())
        );
        assert_eq!(
            parse_state(text, "macos", "s").map(|state| state.url),
            Ok("/mac".into())
        );
        assert!(
            parse_state(text, "windows", "s")
                .is_err_and(|error| error.contains("no windows parity state s"))
        );
    }
}
