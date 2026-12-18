use std::collections::BTreeMap;

use gpui::{Action, App, KeyBinding, NoAction};
use minicode_app_client::rules::app_shortcuts as rules;
use serde::Deserialize;

use crate::device::DeviceSettings;

pub const STORAGE_KEY: &str = "minicode.keybindings";
pub const FOCUS_CHAT_COMMAND: &str = "Composer: Focus Chat";

pub fn default_bindings() -> Vec<(String, String)> {
    minicode_app_client::rules::app_shortcuts::app_keybindings()
        .iter()
        .flat_map(|row| {
            row.chords
                .iter()
                .map(|chord| (row.command.clone(), native_chord(chord)))
        })
        .collect()
}

pub fn native_chord(chord: &str) -> String {
    chord
        .split('+')
        .map(|part| match part {
            "Command" => "cmd".into(),
            "Control" => "ctrl".into(),
            "Option" => "alt".into(),
            "Shift" => "shift".into(),
            "ArrowUp" => "up".into(),
            "ArrowDown" => "down".into(),
            "ArrowLeft" => "left".into(),
            "ArrowRight" => "right".into(),
            "Comma" => ",".into(),
            "Period" => ".".into(),
            "Backquote" => "`".into(),
            "BracketLeft" => "[".into(),
            "BracketRight" => "]".into(),
            "Equal" => "=".into(),
            "Minus" | "NumpadSubtract" => "-".into(),
            "NumpadAdd" => "+".into(),
            "Backslash" => "\\".into(),
            other => other
                .strip_prefix("Key")
                .or_else(|| other.strip_prefix("Digit"))
                .or_else(|| other.strip_prefix("Numpad"))
                .unwrap_or(other)
                .to_lowercase(),
        })
        .collect::<Vec<String>>()
        .join("-")
}

pub fn core_chord(keystroke: &gpui::Keystroke) -> String {
    let key = keystroke.key.as_str();
    let code = match key {
        "up" => "ArrowUp".into(),
        "down" => "ArrowDown".into(),
        "left" => "ArrowLeft".into(),
        "right" => "ArrowRight".into(),
        "," => "Comma".into(),
        "." => "Period".into(),
        "`" => "Backquote".into(),
        "[" => "BracketLeft".into(),
        "]" => "BracketRight".into(),
        "=" | "+" => "Equal".into(),
        "-" => "Minus".into(),
        "\\" => "Backslash".into(),
        value if value.len() == 1 && value.as_bytes()[0].is_ascii_alphabetic() => {
            format!("Key{}", value.to_uppercase())
        }
        value if value.len() == 1 && value.as_bytes()[0].is_ascii_digit() => {
            format!("Digit{value}")
        }
        value => {
            let mut chars = value.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().collect::<String>() + chars.as_str())
                .unwrap_or_default()
        }
    };
    let modifiers = &keystroke.modifiers;
    [
        (modifiers.platform, "Command"),
        (modifiers.control, "Control"),
        (modifiers.alt, "Option"),
        (modifiers.shift, "Shift"),
    ]
    .into_iter()
    .filter(|(held, _)| *held)
    .map(|(_, name)| name)
    .chain([code.as_str()])
    .collect::<Vec<_>>()
    .join("+")
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Action)]
#[action(namespace = minicode, no_json)]
pub struct Invoke {
    pub command: String,
}

pub const ACTIONS: &[&str] = &[
    "App: New Session",
    "App: Settings",
    "App: Search",
    "App: Go to File",
    "App: Command Palette",
    "App: Find in Files",
    "App: Open Project",
    "App: New Window",
    "App: Quick Composer",
    "App: Toggle Sidebar",
    "App: Toggle Session Sidebar",
    "App: Switch Recent Model",
    "App: Choose Model",
    FOCUS_CHAT_COMMAND,
    "Composer: Toggle Workspace",
    "View: Reload",
    "View: Zoom In",
    "View: Zoom Out",
    "View: Reset Zoom",
    "Session: New",
    "Tab: Close Others",
    "Tab: Close All",
    "Tab: Next",
    "Tab: Previous",
    "Tab: Cycle Next",
    "Tab: Cycle Previous",
    "Tab: Back",
    "Tab: Forward",
    "Tab: Activate 1–8",
    "Tab: Activate Last",
    "Session: Archive",
    "Session: Previous in Current Tab",
    "Session: Next in Current Tab",
    "Project: Previous",
    "Project: Next",
    "Tab: Close",
    "Terminal: New",
    "Terminal: New Tab",
    "Terminal: Toggle Dock",
    "Editor: Find",
    "Editor: Replace",
    "Editor: Find Next",
    "Editor: Find Previous",
    "Search: All",
    "Search: Conversations",
    "Search: Files",
    "Search: Projects",
];

#[derive(Clone, Debug, Default)]
pub struct Shortcuts {
    defaults: Vec<(String, String)>,
    overrides: BTreeMap<String, Option<String>>,
}

impl Shortcuts {
    pub fn from_defaults(defaults: Vec<(String, String)>) -> Self {
        Self {
            defaults,
            overrides: BTreeMap::new(),
        }
    }
    pub fn load(
        defaults: Vec<(String, String)>,
        settings: &DeviceSettings,
    ) -> Result<Self, String> {
        let overrides: BTreeMap<String, Option<String>> = settings
            .get(STORAGE_KEY)
            .map(serde_json::from_str)
            .transpose()
            .map_err(|error| format!("Cannot read keybindings: {error}"))?
            .unwrap_or_default();
        for chord in overrides.values().flatten() {
            gpui::Keystroke::parse(chord)
                .map_err(|error| format!("Cannot read keybinding {chord}: {error}"))?;
        }
        Ok(Self {
            defaults,
            overrides,
        })
    }

    pub fn chord(&self, command: &str) -> Option<&str> {
        match self.overrides.get(command) {
            Some(value) => value.as_deref(),
            None => self
                .defaults
                .iter()
                .find(|(id, _)| id == command)
                .map(|(_, chord)| chord.as_str()),
        }
    }

    pub fn display_chord(&self, command: &str) -> Option<String> {
        let chords = self.chords(command);
        if chords.is_empty() {
            return None;
        }
        let primary = if cfg!(target_os = "macos") {
            "cmd-"
        } else {
            "ctrl-"
        };
        chords
            .iter()
            .find(|chord| chord.starts_with(primary))
            .or_else(|| chords.first())
            .cloned()
    }

    fn chords(&self, command: &str) -> Vec<String> {
        let overrides = self
            .overrides
            .iter()
            .map(|(id, chord)| {
                (
                    id.clone(),
                    rules::KeybindingOverride {
                        disabled: chord.is_none(),
                        shortcut: chord
                            .as_ref()
                            .and_then(|chord| gpui::Keystroke::parse(chord).ok())
                            .map(|value| core_chord(&value)),
                    },
                )
            })
            .collect::<Vec<_>>();
        let visible = ACTIONS.iter().copied().collect();
        let holders = rules::custom_holders(&overrides, &visible);
        let candidates = match self.overrides.get(command) {
            Some(Some(chord)) => rules::override_chords(
                command,
                &core_chord(&gpui::Keystroke::parse(chord).expect("stored chords were validated")),
            )
            .into_iter()
            .map(|core| {
                let native = native_chord(&core);
                (core, native)
            })
            .collect(),
            Some(None) => Vec::new(),
            None => self
                .defaults
                .iter()
                .filter(|(id, _)| id == command)
                .map(|(_, chord)| {
                    (
                        core_chord(
                            &gpui::Keystroke::parse(chord).expect("default chords are valid"),
                        ),
                        chord.clone(),
                    )
                })
                .collect(),
        };
        candidates
            .into_iter()
            .filter(|(chord, _)| {
                rules::command_pressed(
                    command,
                    &rules::KeyPress {
                        overrides: &overrides,
                        physical: Some(chord),
                        typed: chord,
                        holder: holders.get(chord).map(String::as_str),
                    },
                )
            })
            .map(|(_, native)| native)
            .collect()
    }

    pub fn reload(&self, settings: &DeviceSettings) -> Result<Self, String> {
        Self::load(self.defaults.clone(), settings)
    }

    pub fn conflict(&self, command: &str, keystroke: &gpui::Keystroke) -> Option<&'static str> {
        self.conflicts(command, keystroke).into_iter().next()
    }

    pub fn conflicts(&self, command: &str, keystroke: &gpui::Keystroke) -> Vec<&'static str> {
        ACTIONS
            .iter()
            .copied()
            .filter(|id| {
                *id != command
                    && !rules::chords_coexist(id, command)
                    && self.chords(id).iter().any(|chord| {
                        gpui::Keystroke::parse(chord).is_ok_and(|value| value == *keystroke)
                    })
            })
            .collect()
    }

    pub fn reassign(
        &mut self,
        command: &str,
        chord: &gpui::Keystroke,
        settings: &mut DeviceSettings,
    ) -> Result<Vec<&'static str>, String> {
        let holders = self.conflicts(command, chord);
        let mut next = self.clone();
        for holder in &holders {
            let kept = self.chords(holder).into_iter().find(|candidate| {
                let Ok(candidate) = gpui::Keystroke::parse(candidate) else {
                    return false;
                };
                rules::override_chords(holder, &core_chord(&candidate))
                    .iter()
                    .all(|expanded| {
                        gpui::Keystroke::parse(&native_chord(expanded))
                            .ok()
                            .as_ref()
                            != Some(chord)
                    })
            });
            next.overrides.insert((*holder).to_owned(), kept);
        }
        next.overrides
            .insert(command.to_owned(), Some(chord.unparse()));
        if let Some(owner) = next.conflict(command, chord) {
            return Err(format!("Shortcut belongs to {owner}"));
        }
        let json = serde_json::to_string(&next.overrides).map_err(|error| error.to_string())?;
        settings.set(STORAGE_KEY, &json)?;
        self.overrides = next.overrides;
        Ok(holders)
    }

    pub fn rebind(
        &mut self,
        command: &str,
        chord: Option<String>,
        settings: &mut DeviceSettings,
    ) -> Result<(), String> {
        if !ACTIONS.contains(&command) {
            return Err(format!("Unknown command: {command}"));
        }
        if let Some(chord) = &chord {
            let keystroke = gpui::Keystroke::parse(chord)
                .map_err(|error| format!("Invalid shortcut: {error}"))?;
            if keystroke.modifiers.function {
                return Err(
                    "Fn shortcuts cannot be recorded; use Command, Control or Option".into(),
                );
            }
            if let Some(owner) = self.conflict(command, &keystroke) {
                return Err(format!("Shortcut belongs to {owner}"));
            }
        }
        let mut next = self.overrides.clone();
        next.insert(command.to_owned(), chord);
        let json = serde_json::to_string(&next).map_err(|error| error.to_string())?;
        settings.set(STORAGE_KEY, &json)?;
        self.overrides = next;
        Ok(())
    }

    pub fn resolve(&self, chord: &str) -> Option<&str> {
        ACTIONS
            .iter()
            .copied()
            .find(|id| self.chords(id).iter().any(|held| held == chord))
    }

    pub fn reset(&mut self, command: &str, settings: &mut DeviceSettings) -> Result<(), String> {
        let mut next = self.overrides.clone();
        next.remove(command);
        let json = serde_json::to_string(&next).map_err(|error| error.to_string())?;
        settings.set(STORAGE_KEY, &json)?;
        self.overrides = next;
        Ok(())
    }

    pub fn bindings(&self) -> Vec<KeyBinding> {
        ACTIONS
            .iter()
            .flat_map(|id| {
                self.chords(id).into_iter().map(|chord| {
                    KeyBinding::new(
                        &chord,
                        Invoke {
                            command: if *id == rules::ACTIVATE_RANGE_COMMAND {
                                let digit = gpui::Keystroke::parse(&chord)
                                    .ok()
                                    .and_then(|stroke| stroke.key.parse::<u8>().ok())
                                    .unwrap_or(1);
                                format!("Tab: Activate {digit}")
                            } else {
                                (*id).into()
                            },
                        },
                        context(id),
                    )
                })
            })
            .collect()
    }

    pub fn install(&self, previous: &Self, cx: &mut App) {
        let cleared = ACTIONS.iter().flat_map(|id| {
            previous
                .chords(id)
                .into_iter()
                .filter(|old| !self.chords(id).contains(old))
                .map(|old| KeyBinding::new(&old, NoAction, context(id)))
        });
        cx.bind_keys(cleared);
        cx.bind_keys(self.bindings());
    }
}

pub const EMPTY_COMPOSER_COMMANDS: [&str; 4] = [
    "Session: Previous in Current Tab",
    "Session: Next in Current Tab",
    "Project: Previous",
    "Project: Next",
];

pub fn empty_composer_command(keystroke: &gpui::Keystroke, cx: &App) -> Option<String> {
    let runtime = cx.try_global::<crate::settings::runtime::SettingsRuntime>()?;
    let command = runtime.shortcuts.resolve(&keystroke.unparse())?;
    EMPTY_COMPOSER_COMMANDS
        .contains(&command)
        .then(|| command.to_owned())
}

fn context(id: &str) -> Option<&'static str> {
    if id.starts_with("Editor:") {
        Some("Editor")
    } else if id.starts_with("Search:") {
        Some("Palette")
    } else {
        Some("Minicode")
    }
}

pub fn with_shortcut(name: &str, command: &str, cx: &App) -> String {
    let shortcut = cx
        .try_global::<crate::settings::runtime::SettingsRuntime>()
        .and_then(|runtime| runtime.shortcuts.chord(command))
        .map(shortcut_label);
    match shortcut {
        Some(shortcut) => format!("{name} ({shortcut})"),
        None => name.to_owned(),
    }
}

pub fn focus_chat_placeholder(cx: &App) -> Option<gpui::SharedString> {
    let runtime = cx.try_global::<crate::settings::runtime::SettingsRuntime>()?;
    let chord = runtime.shortcuts.display_chord(FOCUS_CHAT_COMMAND)?;
    Some(format!("{} to focus chat", shortcut_label(&chord)).into())
}

pub fn shortcut_label(shortcut: &str) -> String {
    shortcut
        .split('-')
        .map(|part| match part {
            "cmd" => "⌘".into(),
            "ctrl" => if cfg!(target_os = "macos") {
                "⌃"
            } else {
                "Ctrl+"
            }
            .into(),
            "alt" => if cfg!(target_os = "macos") {
                "⌥"
            } else {
                "Alt+"
            }
            .into(),
            "shift" => if cfg!(target_os = "macos") {
                "⇧"
            } else {
                "Shift+"
            }
            .into(),
            "space" => "Space".into(),
            "up" => "↑".into(),
            "down" => "↓".into(),
            "left" => "←".into(),
            "right" => "→".into(),
            "tab" => "Tab".into(),
            key => key.to_uppercase(),
        })
        .collect()
}
