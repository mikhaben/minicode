use std::sync::OnceLock;

use gpui::{App, Font, FontFallbacks, SharedString, font};

pub const SYSTEM_MONO: &str = ".AppleSystemUIFontMonospaced";
pub const SVG_SANS: &str = "'SF Pro Text', 'Helvetica Neue', 'IBM Plex Sans', sans-serif";

pub const MONO_FAMILIES: [&str; 7] = [
    SYSTEM_MONO,
    "SF Mono",
    "Menlo",
    "Monaco",
    "Consolas",
    "Liberation Mono",
    "Courier New",
];

pub const TERMINAL_FAMILIES: [&str; 17] = [
    "JetBrainsMono NFM",
    "JetBrainsMono Nerd Font Mono",
    "JetBrainsMono NF",
    SYSTEM_MONO,
    "SF Mono",
    "Menlo",
    "Monaco",
    "Symbols Nerd Font Mono",
    "Symbols Nerd Font",
    "MesloLGS NF",
    "MesloLGS Nerd Font Mono",
    "FiraCode Nerd Font Mono",
    "Hack Nerd Font Mono",
    "CaskaydiaCove Nerd Font Mono",
    "Consolas",
    "Liberation Mono",
    "Courier New",
];

pub const FONTCONFIG_MONOSPACE: [&str; 11] = [
    "Noto Sans Mono",
    "DejaVu Sans Mono",
    "Inconsolata",
    "Andale Mono",
    "Courier New",
    "Cumberland AMT",
    "Luxi Mono",
    "Nimbus Mono L",
    "Nimbus Mono",
    "Nimbus Mono PS",
    "Courier",
];

const ICON_ONLY_FAMILIES: [&str; 2] = ["Symbols Nerd Font Mono", "Symbols Nerd Font"];

static INSTALLED_TERMINAL_FONT: OnceLock<Font> = OnceLock::new();
static INSTALLED_MONO_FAMILY: OnceLock<SharedString> = OnceLock::new();

pub fn installed_terminal_font(cx: &App) -> Font {
    INSTALLED_TERMINAL_FONT
        .get_or_init(|| terminal_font(&available_families(cx), fontconfig_monospace))
        .clone()
}

pub fn mono_family(cx: &App) -> SharedString {
    INSTALLED_MONO_FAMILY
        .get_or_init(|| mono_font(&available_families(cx), fontconfig_monospace).family)
        .clone()
}

fn available_families(cx: &App) -> Vec<String> {
    let mut families = cx.text_system().all_font_names();
    if system_mono_resolves(cx) {
        families.push(SYSTEM_MONO.to_owned());
    }
    families
}

#[cfg(target_os = "macos")]
fn system_mono_resolves(cx: &App) -> bool {
    let text = cx.text_system();
    let id = text.resolve_font(&font(SYSTEM_MONO));
    text.get_font_for_id(id)
        .is_some_and(|resolved| resolved.family.as_ref() == SYSTEM_MONO)
}

#[cfg(not(target_os = "macos"))]
fn system_mono_resolves(_: &App) -> bool {
    false
}

pub fn terminal_font(installed: &[String], monospace: impl FnOnce() -> Option<String>) -> Font {
    stack_font(&TERMINAL_FAMILIES, installed, monospace)
}

pub fn mono_font(installed: &[String], monospace: impl FnOnce() -> Option<String>) -> Font {
    stack_font(&MONO_FAMILIES, installed, monospace)
}

fn stack_font(
    stack: &[&str],
    installed: &[String],
    monospace: impl FnOnce() -> Option<String>,
) -> Font {
    let has = |name: &str| installed.iter().any(|family| family == name);
    let mut families: Vec<String> = stack
        .iter()
        .filter(|family| has(family))
        .map(|family| (*family).to_owned())
        .collect();
    let text_family = families
        .iter()
        .position(|family| !ICON_ONLY_FAMILIES.contains(&family.as_str()));
    let primary = match text_family {
        Some(index) => families.remove(index),
        None => monospace()
            .filter(|family| has(family))
            .or_else(|| {
                FONTCONFIG_MONOSPACE
                    .iter()
                    .find(|family| has(family))
                    .map(|family| (*family).to_owned())
            })
            .unwrap_or_else(|| stack[0].to_owned()),
    };
    let mut chosen = font(primary);
    chosen.fallbacks = (!families.is_empty()).then(|| FontFallbacks::from_fonts(families));
    chosen
}

#[cfg(target_os = "linux")]
fn fontconfig_monospace() -> Option<String> {
    let output = std::process::Command::new("fc-match")
        .args(["-f", "%{family[0]}", "monospace"])
        .output()
        .ok()?;
    let family = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (output.status.success() && !family.is_empty()).then_some(family)
}

#[cfg(not(target_os = "linux"))]
fn fontconfig_monospace() -> Option<String> {
    None
}
