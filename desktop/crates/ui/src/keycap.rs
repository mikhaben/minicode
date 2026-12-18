use crate::type_scale::{PX_10, PX_12, TextStep, TypeScaled};
use gpui::{
    App, Hsla, IntoElement, Keystroke, ParentElement, Pixels, RenderOnce, SharedString, Styled,
    Window, div, prelude::FluentBuilder, px,
};
use minicode_theme::{MiniTokens, RADIUS_DESKTOP, Theme};

#[derive(Clone, Debug, PartialEq)]
pub struct KeycapLook {
    pub radius: Pixels,
    pub fill: Hsla,
    pub border: Option<Hsla>,
    pub ink: Hsla,
    pub text_size: TextStep,
    pub padding_x: Pixels,
    pub padding_y: Pixels,
    pub font: Option<SharedString>,
}

impl KeycapLook {
    pub fn minicode(theme: &Theme, mono_family: impl Into<SharedString>) -> Self {
        Self {
            radius: RADIUS_DESKTOP.xs,
            fill: theme.fill_subtle,
            border: Some(theme.stroke_control),
            ink: theme.text_tertiary,
            text_size: PX_10,
            padding_x: px(6.),
            padding_y: px(2.),
            font: Some(mono_family.into()),
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        Self {
            radius: tokens.r_xs,
            fill: tokens.sunk,
            border: None,
            ink: tokens.ink3,
            text_size: PX_12,
            padding_x: px(6.),
            padding_y: px(2.),
            font: Some(tokens.font_ui.into()),
        }
    }
}

fn key_label(key: &str) -> String {
    match key {
        "enter" => "↵".into(),
        "escape" => "Esc".into(),
        "up" => "↑".into(),
        "down" => "↓".into(),
        "left" => "←".into(),
        "right" => "→".into(),
        "backspace" => "⌫".into(),
        "delete" => "⌦".into(),
        "tab" => "⇥".into(),
        "space" => "Space".into(),
        "pageup" => "PgUp".into(),
        "pagedown" => "PgDn".into(),
        key if key.chars().count() == 1 => key.to_uppercase(),
        key => {
            let mut chars = key.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect())
                .unwrap_or_default()
        }
    }
}

pub fn keystroke_label(keystroke: &Keystroke, mac: bool) -> String {
    let modifiers = &keystroke.modifiers;
    let marks: [(bool, &str, &str); 4] = [
        (modifiers.platform, "⌘", "Super+"),
        (modifiers.control, "⌃", "Ctrl+"),
        (modifiers.alt, "⌥", "Alt+"),
        (modifiers.shift, "⇧", "Shift+"),
    ];
    let mut label: String = marks
        .iter()
        .filter(|(on, _, _)| *on)
        .map(|(_, mac_mark, other)| if mac { *mac_mark } else { *other })
        .collect();
    label.push_str(&key_label(&keystroke.key));
    label
}

#[derive(IntoElement)]
pub struct Keycap {
    label: SharedString,
    look: KeycapLook,
}

impl Keycap {
    pub fn new(keystroke: &Keystroke, look: KeycapLook) -> Self {
        Self {
            label: keystroke_label(keystroke, cfg!(target_os = "macos")).into(),
            look,
        }
    }

    pub fn text(label: impl Into<SharedString>, look: KeycapLook) -> Self {
        Self {
            label: label.into(),
            look,
        }
    }
}

impl RenderOnce for Keycap {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let look = self.look;
        div()
            .flex_none()
            .rounded(look.radius)
            .bg(look.fill)
            .when_some(look.border, |cap, border| {
                cap.border_1().border_color(border)
            })
            .px(look.padding_x)
            .py(look.padding_y)
            .text_step(look.text_size)
            .text_color(look.ink)
            .when_some(look.font, |cap, font| cap.font_family(font))
            .child(self.label)
    }
}
