use gpui::{Hsla, Pixels, Rgba};

use crate::{MiniTokens, RADIUS_DESKTOP, Rgb, Theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VisualHue {
    Accent,
    Blue,
    Violet,
    Pink,
    Red,
    Amber,
    Green,
}

pub const VISUAL_HUES: [VisualHue; 7] = [
    VisualHue::Accent,
    VisualHue::Blue,
    VisualHue::Violet,
    VisualHue::Pink,
    VisualHue::Red,
    VisualHue::Amber,
    VisualHue::Green,
];

impl VisualHue {
    pub fn named(name: &str) -> Option<VisualHue> {
        VISUAL_HUES.into_iter().find(|hue| hue.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            VisualHue::Accent => "accent",
            VisualHue::Blue => "blue",
            VisualHue::Violet => "violet",
            VisualHue::Pink => "pink",
            VisualHue::Red => "red",
            VisualHue::Amber => "amber",
            VisualHue::Green => "green",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VisualGround {
    Dark,
    Light,
}

impl VisualGround {
    pub fn under(background: Hsla) -> VisualGround {
        if background.l > 0.5 {
            VisualGround::Light
        } else {
            VisualGround::Dark
        }
    }
}

const ON_DARK: [Rgb; 6] = [
    Rgb::hex(0x60a5fa),
    Rgb::hex(0xa78bfa),
    Rgb::hex(0xf472b6),
    Rgb::hex(0xf87171),
    Rgb::hex(0xfbbf24),
    Rgb::hex(0x34d399),
];

const ON_LIGHT: [Rgb; 6] = [
    Rgb::hex(0x2563eb),
    Rgb::hex(0x7c3aed),
    Rgb::hex(0xdb2777),
    Rgb::hex(0xdc2626),
    Rgb::hex(0xb45309),
    Rgb::hex(0x059669),
];

fn solid(color: Rgb) -> Hsla {
    Rgba {
        r: f32::from(color.r) / 255.,
        g: f32::from(color.g) / 255.,
        b: f32::from(color.b) / 255.,
        a: 1.,
    }
    .into()
}

pub fn visual_color(hue: VisualHue, accent: Hsla, ground: VisualGround) -> Hsla {
    let shades = match ground {
        VisualGround::Dark => ON_DARK,
        VisualGround::Light => ON_LIGHT,
    };
    match hue {
        VisualHue::Accent => accent,
        VisualHue::Blue => solid(shades[0]),
        VisualHue::Violet => solid(shades[1]),
        VisualHue::Pink => solid(shades[2]),
        VisualHue::Red => solid(shades[3]),
        VisualHue::Amber => solid(shades[4]),
        VisualHue::Green => solid(shades[5]),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VisualInk {
    pub accent: Hsla,
    pub ground: VisualGround,
    pub bg: Hsla,
    pub text: Hsla,
    pub text_secondary: Hsla,
    pub text_tertiary: Hsla,
    pub text_faint: Hsla,
    pub frame: Hsla,
    pub frame_ring: Hsla,
    pub grid: Hsla,
    pub baseline: Hsla,
    pub reference: Hsla,
    pub track: Hsla,
    pub spark: Hsla,
    pub edge: Hsla,
    pub outline: Hsla,
    pub lifeline: Hsla,
    pub good: Hsla,
    pub bad: Hsla,
    pub warn: Hsla,
    pub warn_tint: Hsla,
    pub warn_line: Hsla,
    pub bad_tint: Hsla,
    pub bad_line: Hsla,
    pub radius: Pixels,
    pub mono: Option<&'static str>,
}

impl VisualInk {
    fn from_text(text: Hsla) -> impl Fn(f32) -> Hsla {
        move |alpha| text.opacity(alpha)
    }

    pub fn of(theme: &Theme) -> Self {
        let text = Self::from_text(theme.text);
        Self {
            accent: theme.accent,
            ground: VisualGround::under(theme.bg),
            bg: theme.bg,
            text: theme.text,
            text_secondary: theme.text_secondary,
            text_tertiary: theme.text_tertiary,
            text_faint: theme.text_faint,
            frame: text(0.035),
            frame_ring: text(0.09),
            grid: text(0.06),
            baseline: text(0.16),
            reference: text(0.42),
            track: text(0.08),
            spark: text(0.32),
            edge: text(0.34),
            outline: text(0.18),
            lifeline: text(0.12),
            good: theme.done,
            bad: theme.failed,
            warn: theme.needs,
            warn_tint: theme.needs_tint,
            warn_line: theme.needs_line,
            bad_tint: theme.failed_soft,
            bad_line: theme.failed.opacity(0.34),
            radius: RADIUS_DESKTOP.md,
            mono: None,
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        let text = Self::from_text(tokens.ink);
        let warn = tokens.tone2;
        Self {
            accent: tokens.accent,
            ground: VisualGround::under(tokens.bg_solid),
            bg: tokens.surface,
            text: tokens.ink,
            text_secondary: tokens.ink2,
            text_tertiary: tokens.ink3,
            text_faint: text(0.32),
            frame: tokens.surface,
            frame_ring: tokens.line,
            grid: tokens.line,
            baseline: tokens.line2,
            reference: text(0.42),
            track: tokens.sunk,
            spark: text(0.32),
            edge: text(0.34),
            outline: tokens.line2,
            lifeline: tokens.line,
            good: tokens.ok,
            bad: tokens.attn,
            warn,
            warn_tint: warn.opacity(0.1),
            warn_line: warn.opacity(0.34),
            bad_tint: tokens.attn.opacity(0.1),
            bad_line: tokens.attn.opacity(0.34),
            radius: tokens.r_sm,
            mono: Some(tokens.font_mono),
        }
    }

    pub fn hue(&self, hue: VisualHue) -> Hsla {
        visual_color(hue, self.accent, self.ground)
    }

    pub fn token(&self, name: &str) -> Option<Hsla> {
        match name {
            "text" => Some(self.text),
            "muted" => Some(self.text_tertiary),
            "hairline" => Some(self.outline),
            "surface" => Some(self.bg),
            other => VisualHue::named(other).map(|hue| self.hue(hue)),
        }
    }
}

pub fn svg_color(color: Hsla) -> String {
    let rgba = Rgba::from(color);
    let byte = |channel: f32| (channel.clamp(0., 1.) * 255.).round() as u8;
    format!(
        "rgba({},{},{},{})",
        byte(rgba.r),
        byte(rgba.g),
        byte(rgba.b),
        (rgba.a.clamp(0., 1.) * 1000.).round() / 1000.
    )
}

pub fn series_hues(picked: &[Option<VisualHue>]) -> Vec<VisualHue> {
    let mut free = VISUAL_HUES
        .into_iter()
        .filter(|hue| !picked.contains(&Some(*hue)))
        .collect::<Vec<_>>()
        .into_iter();
    picked
        .iter()
        .enumerate()
        .map(|(index, hue)| {
            hue.or_else(|| free.next())
                .unwrap_or(VISUAL_HUES[index % VISUAL_HUES.len()])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DEFAULT_APPEARANCE, MiniMode, derive_theme, minibot_tokens};

    #[test]
    fn unnamed_series_take_the_unused_names_in_order_from_accent() {
        use VisualHue::*;
        assert_eq!(series_hues(&[None, None, None]), [Accent, Blue, Violet]);
        assert_eq!(
            series_hues(&[None, Some(Accent), None]),
            [Blue, Accent, Violet]
        );
        assert_eq!(series_hues(&[None; 8])[6..], [Green, Accent]);
    }

    #[test]
    fn accent_is_the_callers_accent_and_tokens_resolve_every_catalog_name() {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        let ink = VisualInk::of(&theme);
        assert_eq!(ink.hue(VisualHue::Accent), theme.accent);
        for name in [
            "text", "muted", "hairline", "surface", "accent", "blue", "violet", "pink", "red",
            "amber", "green",
        ] {
            assert!(ink.token(name).is_some(), "{name}");
        }
        assert_eq!(ink.token("teal"), None);
        assert_eq!(svg_color(ink.hue(VisualHue::Green)), "rgba(52,211,153,1)");
    }

    #[test]
    fn minibot_day_draws_the_names_in_the_shades_for_a_light_ground() {
        let day = VisualInk::minibot(&minibot_tokens(MiniMode::Day));
        let night = VisualInk::minibot(&minibot_tokens(MiniMode::Night));
        assert_eq!(day.ground, VisualGround::Light);
        assert_eq!(night.ground, VisualGround::Dark);
        assert_eq!(svg_color(day.hue(VisualHue::Blue)), "rgba(37,99,235,1)");
        assert_eq!(svg_color(night.hue(VisualHue::Blue)), "rgba(96,165,250,1)");
        assert_eq!(day.accent, minibot_tokens(MiniMode::Day).accent);
    }
}
