use gpui::{BoxShadow, FontWeight, Hsla, Pixels, Rgba, px};

use crate::scales::{black, css_box_shadow};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MiniMode {
    Night,
    Day,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlurTint {
    Dark,
    Light,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MiniTokens {
    pub bg: Hsla,
    pub side: Hsla,
    pub surface: Hsla,
    pub raised: Hsla,
    pub sunk: Hsla,
    pub sunk2: Hsla,
    pub ink: Hsla,
    pub ink2: Hsla,
    pub ink3: Hsla,
    pub line: Hsla,
    pub line2: Hsla,
    pub accent: Hsla,
    pub accent_ink: Hsla,
    pub send: Hsla,
    pub send_ink: Hsla,
    pub user: Hsla,
    pub user_ink: Hsla,
    pub bot: Hsla,
    pub bot_ink: Hsla,
    pub bot_ring: Hsla,
    pub attn: Hsla,
    pub attn_ink: Hsla,
    pub ok: Hsla,
    pub ask: Hsla,
    pub ask2: Hsla,
    pub ask_ink: Hsla,
    pub ask_btn: Hsla,
    pub ask_btn_ink: Hsla,
    pub face: Hsla,
    pub face2: Hsla,
    pub face_eye: Hsla,
    pub face_line: Hsla,
    pub tone1: Hsla,
    pub tone2: Hsla,
    pub tone3: Hsla,
    pub tone4: Hsla,
    pub chart: Hsla,
    pub chart2: Hsla,
    pub chart_hi: Hsla,
    pub glass_bg: Hsla,
    pub shadow: Vec<BoxShadow>,
    pub shadow_lg: Vec<BoxShadow>,
    pub font_ui: &'static str,
    pub font_display: &'static str,
    pub font_num: &'static str,
    pub font_mono: &'static str,
    pub display_weight: FontWeight,
    pub num_weight: FontWeight,
    pub display_track_em: f32,
    pub wall: Hsla,
    pub bg_solid: Hsla,
    pub bg_top: Hsla,
    pub overlay: Hsla,
    pub r_tail: Pixels,
    pub r_xs: Pixels,
    pub r_sm: Pixels,
    pub r: Pixels,
    pub r_lg: Pixels,
    pub r_xl: Pixels,
    pub ease: [f32; 4],
    pub spring: [f32; 4],
    pub mock_surface: Hsla,
    pub mock_ink: Hsla,
    pub mock_radius: Pixels,
    pub mock_scrim: Hsla,
    pub canvas: Hsla,
    pub brand_claude: Hsla,
    pub brand_codex: Hsla,
    pub panel: Hsla,
    pub helper_face: Hsla,
    pub glass_pill: Hsla,
    pub glass_pill_hover: Hsla,
    pub glass_ring: Vec<BoxShadow>,
    pub glass_ring_on: Vec<BoxShadow>,
    pub glass_scrim: Hsla,
    pub glass_solid: Hsla,
    pub shadow_knob: Vec<BoxShadow>,
    pub shadow_pop: Vec<BoxShadow>,
    pub shadow_float: Vec<BoxShadow>,
    pub dialog_backdrop: Hsla,
    pub tint_dark: Hsla,
    pub tint_light: Hsla,
    pub blur_tint: BlurTint,
}

pub const FACE_COLORS: [u32; 5] = [0x3EF0B1, 0xC6F24E, 0x5AC8FF, 0xFF8A65, 0xE9E7E1];

pub fn face_color(index: usize) -> Hsla {
    solid(FACE_COLORS[index % FACE_COLORS.len()])
}

fn solid(hex: u32) -> Hsla {
    with_alpha(hex, 1.)
}

fn with_alpha(hex: u32, alpha: f32) -> Hsla {
    Rgba {
        r: ((hex >> 16) & 0xff) as f32 / 255.,
        g: ((hex >> 8) & 0xff) as f32 / 255.,
        b: (hex & 0xff) as f32 / 255.,
        a: alpha,
    }
    .into()
}

fn ring(width: f32, color: Hsla) -> BoxShadow {
    BoxShadow {
        spread_radius: px(width),
        ..css_box_shadow(0., 0., 0., color)
    }
}

const FONT_INTER: &str = "Inter";
const FONT_PLEX_MONO: &str = "IBM Plex Mono";

fn night() -> MiniTokens {
    let ink = solid(0xF4F4F1);
    let line2 = with_alpha(0xFFFFFF, 0.13);
    let overlay = solid(0x1C1C20);
    let deep_shadow = |offset_y, blur, spread| css_box_shadow(offset_y, blur, spread, black(0.7));
    MiniTokens {
        bg: solid(0x0A0A0B),
        side: solid(0x0F0F11),
        surface: solid(0x17171A),
        raised: solid(0x1F1F23),
        sunk: solid(0x232327),
        sunk2: solid(0x2C2C31),
        ink,
        ink2: solid(0xA4A4AA),
        ink3: solid(0x6E6E75),
        line: with_alpha(0xFFFFFF, 0.07),
        line2,
        accent: solid(0x3EF0B1),
        accent_ink: solid(0x04130D),
        send: solid(0x3EF0B1),
        send_ink: solid(0x04130D),
        user: solid(0xF4F4F1),
        user_ink: solid(0x0A0A0B),
        bot: solid(0x17171A),
        bot_ink: solid(0xF4F4F1),
        bot_ring: with_alpha(0x000000, 0.),
        attn: solid(0xFF6B4A),
        attn_ink: solid(0x0A0A0B),
        ok: solid(0x3EF0B1),
        ask: solid(0x3EF0B1),
        ask2: with_alpha(0x04130D, 0.1),
        ask_ink: solid(0x04130D),
        ask_btn: solid(0x04130D),
        ask_btn_ink: solid(0xF4F4F1),
        face: solid(0x3EF0B1),
        face2: solid(0x22D597),
        face_eye: solid(0x04130D),
        face_line: with_alpha(0x000000, 0.),
        tone1: solid(0x9C8CFF),
        tone2: solid(0xFFC85A),
        tone3: solid(0x5AC8FF),
        tone4: solid(0xFF8FB8),
        chart: solid(0x3EF0B1),
        chart2: solid(0x2C2C31),
        chart_hi: solid(0x3EF0B1),
        glass_bg: solid(0x17171A),
        shadow: Vec::new(),
        shadow_lg: vec![
            css_box_shadow(40., 90., -30., black(0.8)),
            ring(1., with_alpha(0xFFFFFF, 0.08)),
        ],
        font_ui: FONT_INTER,
        font_display: FONT_INTER,
        font_num: FONT_INTER,
        font_mono: FONT_PLEX_MONO,
        display_weight: FontWeight(500.),
        num_weight: FontWeight(400.),
        display_track_em: -0.035,
        wall: solid(0x0A0A0B),
        bg_solid: solid(0x0A0A0B),
        bg_top: solid(0x0A0A0B),
        overlay,
        r_tail: px(6.),
        r_xs: px(10.),
        r_sm: px(14.),
        r: px(20.),
        r_lg: px(26.),
        r_xl: px(34.),
        ease: [0.22, 1., 0.36, 1.],
        spring: [0.34, 1.4, 0.64, 1.],
        mock_surface: overlay,
        mock_ink: ink,
        mock_radius: px(30.),
        mock_scrim: with_alpha(0x080C0A, 0.32),
        canvas: solid(0x08080A),
        brand_claude: solid(0x2A1D17),
        brand_codex: solid(0x17172A),
        panel: solid(0x111114),
        helper_face: solid(0x3A3A41),
        glass_pill: with_alpha(0x1E1E23, 0.62),
        glass_pill_hover: with_alpha(0x2C2C32, 0.78),
        glass_ring: vec![
            ring(1., with_alpha(0xFFFFFF, 0.07)),
            deep_shadow(10., 24., -12.),
        ],
        glass_ring_on: vec![
            ring(1.5, with_alpha(0xFFFFFF, 0.18)),
            deep_shadow(10., 24., -12.),
        ],
        glass_scrim: with_alpha(0x0A0A0B, 0.7),
        glass_solid: with_alpha(0x1E1E23, 0.96),
        shadow_knob: vec![css_box_shadow(1., 2., 0., black(0.4))],
        shadow_pop: vec![ring(1., line2), css_box_shadow(24., 50., -16., black(0.85))],
        shadow_float: vec![css_box_shadow(18., 40., -18., black(0.8))],
        dialog_backdrop: black(0.62),
        tint_dark: black(0.13),
        tint_light: with_alpha(0xFFFFFF, 0.1),
        blur_tint: BlurTint::Dark,
    }
}

fn day() -> MiniTokens {
    let ink_shadow = |offset_y, blur, spread, alpha| {
        css_box_shadow(offset_y, blur, spread, with_alpha(0x131316, alpha))
    };
    let ink = solid(0x131316);
    let line2 = with_alpha(0x131316, 0.15);
    let overlay = solid(0xFFFFFF);
    let night = night();
    MiniTokens {
        bg: solid(0xF5F5F2),
        side: solid(0xECECE8),
        surface: solid(0xFFFFFF),
        raised: solid(0xFFFFFF),
        sunk: solid(0xEDEDE9),
        sunk2: solid(0xE2E2DD),
        ink,
        ink2: solid(0x56565D),
        ink3: solid(0x85858C),
        line: with_alpha(0x131316, 0.08),
        line2,
        accent: solid(0x08875C),
        accent_ink: solid(0xFFFFFF),
        send: solid(0x2BDDA0),
        user: solid(0x131316),
        user_ink: solid(0xF5F5F2),
        bot: solid(0xFFFFFF),
        bot_ink: solid(0x131316),
        bot_ring: with_alpha(0x131316, 0.07),
        attn: solid(0xE0452A),
        attn_ink: solid(0xFFFFFF),
        ok: solid(0x08875C),
        face: solid(0x2BDDA0),
        face2: solid(0x18C48A),
        tone1: solid(0x7B68F0),
        tone2: solid(0xE39A1A),
        tone3: solid(0x2A9FE0),
        tone4: solid(0xE8639A),
        chart: solid(0x08875C),
        chart2: solid(0xE2E2DD),
        chart_hi: solid(0x2BDDA0),
        glass_bg: solid(0xFFFFFF),
        shadow: vec![
            ink_shadow(1., 2., 0., 0.06),
            ink_shadow(8., 24., -14., 0.22),
        ],
        shadow_lg: vec![
            ink_shadow(40., 90., -30., 0.32),
            ring(1., with_alpha(0x131316, 0.08)),
        ],
        wall: solid(0xF5F5F2),
        bg_solid: solid(0xF5F5F2),
        bg_top: solid(0xF5F5F2),
        overlay,
        mock_surface: overlay,
        mock_ink: ink,
        mock_scrim: with_alpha(0x141416, 0.24),
        canvas: solid(0xEFEFEB),
        brand_claude: solid(0xF5E6DF),
        brand_codex: solid(0xE4E4F5),
        panel: solid(0xFFFFFF),
        helper_face: solid(0xC9C9C4),
        glass_pill: with_alpha(0xFFFFFF, 0.62),
        glass_pill_hover: with_alpha(0xFFFFFF, 0.82),
        glass_ring: vec![
            ring(1., with_alpha(0x131316, 0.07)),
            ink_shadow(8., 20., -12., 0.28),
        ],
        glass_ring_on: vec![
            ring(1.5, with_alpha(0x131316, 0.2)),
            ink_shadow(8., 20., -12., 0.28),
        ],
        glass_scrim: with_alpha(0xF5F5F2, 0.7),
        glass_solid: with_alpha(0xFFFFFF, 0.97),
        shadow_knob: vec![ink_shadow(1., 2., 0., 0.22)],
        shadow_pop: vec![ring(1., line2), ink_shadow(24., 50., -16., 0.3)],
        shadow_float: vec![ink_shadow(16., 36., -18., 0.32)],
        dialog_backdrop: with_alpha(0x141416, 0.32),
        blur_tint: BlurTint::Light,
        ..night
    }
}

pub fn minibot_tokens(mode: MiniMode) -> MiniTokens {
    match mode {
        MiniMode::Night => night(),
        MiniMode::Day => day(),
    }
}

impl gpui::Global for MiniTokens {}
