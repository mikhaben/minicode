use gpui::{Hsla, Rgba};

use crate::appearance::{Appearance, Rgb, accent_foreground};

macro_rules! theme_tokens {
    ($($field:ident: $name:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub struct Theme {
            $(pub $field: Hsla,)*
        }

        impl Theme {
            pub fn tokens(&self) -> impl Iterator<Item = (&'static str, Hsla)> + use<> {
                [$(($name, self.$field)),*].into_iter()
            }
        }
    };
}

theme_tokens! {
    bg: "bg",
    text: "text",
    text_secondary: "textSecondary",
    text_tertiary: "textTertiary",
    text_faint: "textFaint",
    fill_subtle: "fillSubtle",
    fill_hover: "fillHover",
    fill_control: "fillControl",
    fill_selected: "fillSelected",
    fill_strong: "fillStrong",
    stroke_separator: "strokeSeparator",
    stroke_control: "strokeControl",
    stroke_strong: "strokeStrong",
    surface_panel: "surfacePanel",
    surface_modal: "surfaceModal",
    surface_sheet: "surfaceSheet",
    surface_raise: "surfaceRaise",
    surface_press: "surfacePress",
    scrim: "scrim",
    working: "working",
    needs: "needs",
    done: "done",
    failed: "failed",
    needs_tint: "needsTint",
    needs_line: "needsLine",
    needs_soft: "needsSoft",
    failed_soft: "failedSoft",
    failed_soft_hover: "failedSoftHover",
    on_state: "onState",
    link: "link",
    link_tint: "linkTint",
    command: "command",
    skill: "skill",
    heading: "heading",
    diff_add: "diffAdd",
    diff_del: "diffDel",
    accent: "accent",
    on_accent: "onAccent",
    accent_hover: "accentHover",
    accent_soft: "accentSoft",
    accent_line: "accentLine",
    accent_off: "accentOff",
    on_accent_off: "onAccentOff",
    thumb: "thumb",
    code_text: "codeText",
    code_keyword: "codeKeyword",
    code_string: "codeString",
    code_number: "codeNumber",
    code_comment: "codeComment",
    code_function: "codeFunction",
    code_type: "codeType",
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Mix {
    r: f64,
    g: f64,
    b: f64,
    a: f64,
}

const TRANSPARENT: Mix = Mix {
    r: 0.,
    g: 0.,
    b: 0.,
    a: 0.,
};

const WORKING: Rgb = Rgb::hex(0x459bf7);
const NEEDS: Rgb = Rgb::hex(0xfbbf24);
const DONE: Rgb = Rgb::hex(0x34d399);
const FAILED: Rgb = Rgb::hex(0xf87171);
const LINK: Rgb = Rgb::hex(0x38bdf8);
const COMMAND: Rgb = Rgb::hex(0xc4b5fd);
const SKILL: Rgb = Rgb::hex(0xe8c547);
const HEADING: Rgb = Rgb::hex(0xf9a8c9);
const WHITE: Rgb = Rgb::hex(0xffffff);
const CODE_TEXT: Rgb = Rgb::hex(0xe6edf3);
const CODE_KEYWORD: Rgb = Rgb::hex(0xff7b72);
const CODE_STRING: Rgb = Rgb::hex(0xa5d6ff);
const CODE_NUMBER: Rgb = Rgb::hex(0x79c0ff);
const CODE_COMMENT: Rgb = Rgb::hex(0x8b949e);
const CODE_FUNCTION: Rgb = Rgb::hex(0xd2a8ff);
const CODE_TYPE: Rgb = Rgb::hex(0xffa657);

fn hsl(hue: f64, saturation: f64, lightness: f64, alpha: f64) -> Mix {
    let s = saturation / 100.;
    let l = lightness / 100.;
    let h = hue.rem_euclid(360.);
    let c = (1. - (2. * l - 1.).abs()) * s;
    let x = c * (1. - ((h / 60.) % 2. - 1.).abs());
    let m = l - c / 2.;
    let (r, g, b) = match (h / 60.).floor() as u32 % 6 {
        0 => (c, x, 0.),
        1 => (x, c, 0.),
        2 => (0., c, x),
        3 => (0., x, c),
        4 => (x, 0., c),
        _ => (c, 0., x),
    };
    Mix {
        r: r + m,
        g: g + m,
        b: b + m,
        a: alpha,
    }
}

fn hex(color: Rgb) -> Mix {
    Mix {
        r: f64::from(color.r) / 255.,
        g: f64::from(color.g) / 255.,
        b: f64::from(color.b) / 255.,
        a: 1.,
    }
}

fn color_mix_in_srgb(a: Mix, p: f64, b: Mix) -> Mix {
    let alpha = a.a * p + b.a * (1. - p);
    if alpha == 0. {
        return TRANSPARENT;
    }
    let channel = |x: f64, y: f64| (x * a.a * p + y * b.a * (1. - p)) / alpha;
    Mix {
        r: channel(a.r, b.r),
        g: channel(a.g, b.g),
        b: channel(a.b, b.b),
        a: alpha,
    }
}

fn css(color: Mix) -> Hsla {
    let byte = |value: f64| (value.clamp(0., 1.) * 255.).round() / 255.;
    Rgba {
        r: byte(color.r) as f32,
        g: byte(color.g) as f32,
        b: byte(color.b) as f32,
        a: ((color.a * 1000.).round() / 1000.) as f32,
    }
    .into()
}

pub fn derive_theme(appearance: &Appearance) -> Theme {
    let Appearance {
        hue,
        saturation,
        lightness,
        accent: picked,
    } = appearance.clamped();
    let (hue, saturation) = (f64::from(hue), f64::from(saturation));
    let bg = hsl(hue, saturation, f64::from(lightness), 1.);
    let content = hsl(hue, saturation, 92., 1.);
    let text = |alpha: f64| css(hsl(hue, saturation, 92., alpha));
    let over = |color: Mix, p: f64| css(color_mix_in_srgb(color, p, TRANSPARENT));
    let into = |color: Mix, p: f64| css(color_mix_in_srgb(color, p, bg));
    let accent = picked.map(hex).unwrap_or(content);
    let solid = |color: Rgb| css(hex(color));
    Theme {
        bg: css(bg),
        text: css(content),
        text_secondary: text(0.8),
        text_tertiary: text(0.55),
        text_faint: text(0.4),
        fill_subtle: text(0.05),
        fill_hover: text(0.08),
        fill_control: text(0.1),
        fill_selected: text(0.12),
        fill_strong: text(0.16),
        stroke_separator: text(0.07),
        stroke_control: text(0.1),
        stroke_strong: text(0.2),
        surface_panel: over(bg, 0.85),
        surface_modal: over(bg, 0.55),
        surface_sheet: into(content, 0.07),
        surface_raise: into(content, 0.12),
        surface_press: into(content, 0.1),
        scrim: over(bg, 0.7),
        working: solid(WORKING),
        needs: solid(NEEDS),
        done: solid(DONE),
        failed: solid(FAILED),
        needs_tint: into(hex(NEEDS), 0.13),
        needs_line: into(hex(NEEDS), 0.34),
        needs_soft: over(hex(NEEDS), 0.2),
        failed_soft: over(hex(FAILED), 0.14),
        failed_soft_hover: over(hex(FAILED), 0.22),
        on_state: css(bg),
        link: solid(LINK),
        link_tint: over(hex(LINK), 0.12),
        command: solid(COMMAND),
        skill: solid(SKILL),
        heading: solid(HEADING),
        diff_add: over(hex(DONE), 0.12),
        diff_del: over(hex(FAILED), 0.12),
        accent: css(accent),
        on_accent: match picked {
            Some(color) => solid(accent_foreground(color)),
            None => css(bg),
        },
        accent_hover: into(accent, 0.85),
        accent_soft: if picked.is_some() {
            into(accent, 0.24)
        } else {
            text(0.1)
        },
        accent_line: if picked.is_some() {
            into(accent, 0.3)
        } else {
            css(TRANSPARENT)
        },
        accent_off: if picked.is_some() {
            into(accent, 0.28)
        } else {
            text(0.12)
        },
        on_accent_off: text(0.4),
        thumb: if picked.is_some() {
            solid(WHITE)
        } else {
            css(bg)
        },
        code_text: solid(CODE_TEXT),
        code_keyword: solid(CODE_KEYWORD),
        code_string: solid(CODE_STRING),
        code_number: solid(CODE_NUMBER),
        code_comment: solid(CODE_COMMENT),
        code_function: solid(CODE_FUNCTION),
        code_type: solid(CODE_TYPE),
    }
}

impl gpui::Global for Theme {}
