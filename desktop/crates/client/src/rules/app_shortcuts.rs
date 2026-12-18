use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};

use super::app_search::SearchScope;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeybindingDefault {
    pub command: String,
    pub when: String,
    pub chords: Vec<String>,
}

#[derive(Deserialize)]
struct DefaultsVector {
    output: Vec<KeybindingDefault>,
}

static APP_KEYBINDINGS: LazyLock<Vec<KeybindingDefault>> = LazyLock::new(|| {
    let cases: Vec<DefaultsVector> = serde_json::from_str(include_str!(
        "../../../../../packages/core/vectors/shortcuts/defaults.json"
    ))
    .expect("packages/core/vectors/shortcuts/defaults.json holds core's APP_KEYBINDINGS");
    cases
        .into_iter()
        .next()
        .expect("packages/core/vectors/shortcuts/defaults.json has one case")
        .output
});

pub fn app_keybindings() -> &'static [KeybindingDefault] {
    &APP_KEYBINDINGS
}

pub fn default_chords_for(command: &str) -> &'static [String] {
    app_keybindings()
        .iter()
        .find(|row| row.command == command)
        .map_or(&[], |row| row.chords.as_slice())
}

pub const QUICK_COMPOSER_COMMAND: &str = "App: Quick Composer";
pub const ACTIVATE_RANGE_COMMAND: &str = "Tab: Activate 1–8";
pub const DIGITS: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];

pub const SEARCH_SCOPE_KEYBINDINGS: [(SearchScope, &str); 4] = [
    (SearchScope::All, "Search: All"),
    (SearchScope::Conversations, "Search: Conversations"),
    (SearchScope::Files, "Search: Files"),
    (SearchScope::Projects, "Search: Projects"),
];

fn is_search_scope_command(command: &str) -> bool {
    SEARCH_SCOPE_KEYBINDINGS
        .iter()
        .any(|(_, scope_command)| *scope_command == command)
}

fn is_tab_activate_command(command: &str) -> bool {
    command == ACTIVATE_RANGE_COMMAND || command == "Tab: Activate Last"
}

fn is_overlay_blocked_command(command: &str) -> bool {
    app_keybindings()
        .iter()
        .any(|row| row.command == command && row.when.contains("!overlay"))
}

fn is_find_step_command(command: &str) -> bool {
    command == "Editor: Find Next" || command == "Editor: Find Previous"
}

pub fn chords_coexist(a: &str, b: &str) -> bool {
    let yields = |one: &str, other: &str| {
        (is_search_scope_command(one)
            && (is_tab_activate_command(other) || is_overlay_blocked_command(other)))
            || (is_find_step_command(one) && other == "Composer: Toggle Workspace")
    };
    yields(a, b) || yields(b, a)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeybindingOverride {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
}

pub type KeybindingOverrides = [(String, KeybindingOverride)];

fn override_for<'a>(
    overrides: &'a KeybindingOverrides,
    command: &str,
) -> Option<&'a KeybindingOverride> {
    overrides
        .iter()
        .find(|(name, _)| name == command)
        .map(|(_, entry)| entry)
}

pub fn override_chords(command: &str, shortcut: &str) -> Vec<String> {
    if command != ACTIVATE_RANGE_COMMAND {
        return vec![shortcut.to_owned()];
    }
    match shortcut.strip_suffix("Digit1") {
        Some(modifiers) => DIGITS
            .iter()
            .map(|digit| format!("{modifiers}Digit{digit}"))
            .collect(),
        None => vec![shortcut.to_owned(); DIGITS.len()],
    }
}

pub fn chord_rank(command: &str, overrides: &KeybindingOverrides) -> u8 {
    if command == QUICK_COMPOSER_COMMAND {
        return 0;
    }
    if override_for(overrides, command)
        .and_then(|entry| entry.shortcut.as_ref())
        .is_none()
    {
        return 3;
    }
    if command == ACTIVATE_RANGE_COMMAND {
        2
    } else {
        1
    }
}

pub fn custom_holders(
    overrides: &KeybindingOverrides,
    visible: &HashSet<&str>,
) -> HashMap<String, String> {
    let mut commands: Vec<&(String, KeybindingOverride)> = overrides
        .iter()
        .filter(|(command, _)| {
            visible.contains(command.as_str()) && !is_search_scope_command(command)
        })
        .collect();
    commands.sort_by_key(|(command, _)| chord_rank(command, overrides));
    let mut holders = HashMap::new();
    for (command, entry) in commands {
        let Some(shortcut) = &entry.shortcut else {
            continue;
        };
        for held in override_chords(command, shortcut) {
            holders.entry(held).or_insert_with(|| command.clone());
        }
    }
    holders
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutEvent {
    pub code: String,
    #[serde(default)]
    pub key: Option<String>,
    pub meta_key: bool,
    pub ctrl_key: bool,
    pub alt_key: bool,
    pub shift_key: bool,
}

fn key_code(key: &str) -> Option<&'static str> {
    Some(match key {
        " " => "Space",
        "`" => "Backquote",
        "[" => "BracketLeft",
        "]" => "BracketRight",
        "," => "Comma",
        "." => "Period",
        "=" | "+" => "Equal",
        "-" => "Minus",
        "\\" => "Backslash",
        _ => return None,
    })
}

fn is_named_key(key: &str) -> bool {
    matches!(
        key,
        "ArrowUp"
            | "ArrowDown"
            | "ArrowLeft"
            | "ArrowRight"
            | "Tab"
            | "Enter"
            | "Home"
            | "End"
            | "PageUp"
            | "PageDown"
    ) || key
        .strip_prefix('F')
        .and_then(|number| {
            (!number.starts_with('0') && number.bytes().all(|byte| byte.is_ascii_digit()))
                .then(|| number.parse::<u8>().ok())
                .flatten()
        })
        .is_some_and(|number| (1..=24).contains(&number))
}

fn is_digit_code(code: &str) -> bool {
    code.strip_prefix("Digit")
        .is_some_and(|digit| digit.len() == 1 && digit.as_bytes()[0].is_ascii_digit())
}

pub fn default_event_chord(event: &ShortcutEvent) -> String {
    let key = event.key.as_deref().unwrap_or("");
    let single = (key.len() == 1).then(|| key.as_bytes()[0]);
    let code = if is_digit_code(&event.code) {
        event.code.clone()
    } else if let Some(letter) = single.filter(u8::is_ascii_alphabetic) {
        format!("Key{}", letter.to_ascii_uppercase() as char)
    } else if let Some(digit) = single.filter(u8::is_ascii_digit) {
        format!("Digit{}", digit as char)
    } else if is_named_key(key) {
        key.to_owned()
    } else {
        key_code(key).map_or_else(|| event.code.clone(), str::to_owned)
    };
    let modifiers = [
        (event.meta_key, "Command"),
        (event.ctrl_key, "Control"),
        (event.alt_key, "Option"),
        (event.shift_key, "Shift"),
    ];
    modifiers
        .iter()
        .filter(|(held, _)| *held)
        .map(|(_, name)| *name)
        .chain([code.as_str()])
        .collect::<Vec<_>>()
        .join("+")
}

#[derive(Debug, Clone, Copy)]
pub struct KeyPress<'a> {
    pub overrides: &'a KeybindingOverrides,
    pub physical: Option<&'a str>,
    pub typed: &'a str,
    pub holder: Option<&'a str>,
}

pub fn default_chord_pressed(command: &str, typed: &str) -> bool {
    default_chords_for(command)
        .iter()
        .any(|chord| chord == typed)
}

pub fn command_pressed(command: &str, press: &KeyPress) -> bool {
    let entry = override_for(press.overrides, command);
    if entry.is_some_and(|entry| entry.disabled) {
        return false;
    }
    if let Some(holder) = press.holder
        && holder != command
        && !chords_coexist(command, holder)
    {
        return false;
    }
    match entry.and_then(|entry| entry.shortcut.as_deref()) {
        Some(shortcut) => press.physical.is_some_and(|physical| {
            override_chords(command, shortcut)
                .iter()
                .any(|chord| chord == physical)
        }),
        None => default_chord_pressed(command, press.typed),
    }
}

pub const APP_COMMANDS: [&str; 11] = [
    "App: New Session",
    "App: New Window",
    "App: Open Project",
    "App: Toggle Sidebar",
    "App: Toggle Session Sidebar",
    "App: Go to File",
    "App: Command Palette",
    "View: Reload",
    "App: Search",
    "App: Settings",
    "App: Find in Files",
];

pub fn app_shortcut_for(
    press: &KeyPress,
    is_composing: bool,
    local_files: bool,
) -> Option<&'static str> {
    if is_composing {
        return None;
    }
    APP_COMMANDS.into_iter().find(|command| {
        (*command != "App: New Window" || local_files) && command_pressed(command, press)
    })
}

pub fn search_scope_shortcut_for(press: &KeyPress, is_composing: bool) -> Option<SearchScope> {
    if is_composing {
        return None;
    }
    SEARCH_SCOPE_KEYBINDINGS
        .into_iter()
        .find(|(_, command)| command_pressed(command, press))
        .map(|(scope, _)| scope)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ZoomAction {
    ZoomIn,
    ZoomOut,
    ZoomReset,
}

pub const ZOOM_BY_COMMAND: [(&str, ZoomAction); 3] = [
    ("View: Zoom In", ZoomAction::ZoomIn),
    ("View: Zoom Out", ZoomAction::ZoomOut),
    ("View: Reset Zoom", ZoomAction::ZoomReset),
];

pub fn zoom_action_for(press: &KeyPress, is_composing: bool) -> Option<ZoomAction> {
    if is_composing {
        return None;
    }
    ZOOM_BY_COMMAND
        .into_iter()
        .find(|(command, _)| command_pressed(command, press))
        .map(|(_, action)| action)
}
