use gpui::Rgba;
use minicode_theme::Theme;

use super::pen::Ink;
use super::{OrbFamily, OrbMotion, OrbState};

const WHITE: Rgba = Rgba {
    r: 1.,
    g: 1.,
    b: 1.,
    a: 1.,
};

const BLACK: Rgba = Rgba {
    r: 0.,
    g: 0.,
    b: 0.,
    a: 1.,
};

const RECONNECT_DIM: f32 = 0.85;
const HALTED_DIM: f32 = 0.7;

const fn rgb_u8(r: u8, g: u8, b: u8) -> Rgba {
    Rgba {
        r: r as f32 / 255.,
        g: g as f32 / 255.,
        b: b as f32 / 255.,
        a: 1.,
    }
}

pub(crate) fn mix_rgb(a: Rgba, b: Rgba, f: f64) -> Rgba {
    let f = f.clamp(0., 1.) as f32;
    Rgba {
        r: a.r + (b.r - a.r) * f,
        g: a.g + (b.g - a.g) * f,
        b: a.b + (b.b - a.b) * f,
        a: a.a,
    }
}

pub(crate) fn mix_rgba(a: Rgba, b: Rgba, f: f64) -> Rgba {
    let f = f.clamp(0., 1.) as f32;
    Rgba {
        r: a.r + (b.r - a.r) * f,
        g: a.g + (b.g - a.g) * f,
        b: a.b + (b.b - a.b) * f,
        a: a.a + (b.a - a.a) * f,
    }
}

fn luma(color: Rgba) -> f32 {
    0.2126 * color.r + 0.7152 * color.g + 0.0722 * color.b
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OrbPaletteMode {
    Full,
    Tinted,
    #[default]
    Monochrome,
}

impl OrbPaletteMode {
    pub const ALL: [Self; 3] = [Self::Full, Self::Tinted, Self::Monochrome];

    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Tinted => "tinted",
            Self::Monochrome => "mono",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OrbStatusColors {
    #[default]
    Special,
    Palette,
}

impl OrbStatusColors {
    pub const ALL: [Self; 2] = [Self::Special, Self::Palette];

    pub fn name(self) -> &'static str {
        match self {
            Self::Special => "special",
            Self::Palette => "palette",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OrbColors {
    pub main: Rgba,
    pub complementary: Rgba,
    pub tertiary: Rgba,
}

fn rgb_to_hsl(c: Rgba) -> (f32, f32, f32) {
    let max = c.r.max(c.g).max(c.b);
    let min = c.r.min(c.g).min(c.b);
    let l = (max + min) * 0.5;
    let d = max - min;
    if d < 1e-6 {
        return (0., 0., l);
    }
    let s = if l > 0.5 {
        d / (2. - max - min)
    } else {
        d / (max + min)
    };
    let mut h = if (max - c.r).abs() < 1e-6 {
        (c.g - c.b) / d + if c.g < c.b { 6. } else { 0. }
    } else if (max - c.g).abs() < 1e-6 {
        (c.b - c.r) / d + 2.
    } else {
        (c.r - c.g) / d + 4.
    };
    h *= 60.;
    (h.rem_euclid(360.), s.clamp(0., 1.), l.clamp(0., 1.))
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> Rgba {
    let h = h.rem_euclid(360.) / 360.;
    let s = s.clamp(0., 1.);
    let l = l.clamp(0., 1.);
    if s < 1e-6 {
        return Rgba {
            r: l,
            g: l,
            b: l,
            a: 1.,
        };
    }
    let q = if l < 0.5 { l * (1. + s) } else { l + s - l * s };
    let p = 2. * l - q;
    let chan = |mut t: f32| {
        if t < 0. {
            t += 1.;
        }
        if t > 1. {
            t -= 1.;
        }
        if t < 1. / 6. {
            p + (q - p) * 6. * t
        } else if t < 0.5 {
            q
        } else if t < 2. / 3. {
            p + (q - p) * (2. / 3. - t) * 6.
        } else {
            p
        }
    };
    Rgba {
        r: chan(h + 1. / 3.),
        g: chan(h),
        b: chan(h - 1. / 3.),
        a: 1.,
    }
}

const COMPLEMENTARY_HUE_OFFSET: f32 = -40.89;
const TERTIARY_HUE_OFFSET: f32 = 46.90;

impl OrbColors {
    pub const DEFAULT: Self = Self {
        main: rgb_u8(0x51, 0x9f, 0xff),
        complementary: rgb_u8(0x45, 0xdf, 0xcb),
        tertiary: rgb_u8(0xb1, 0x8a, 0xff),
    };

    pub const fn new(main: Rgba, complementary: Rgba, tertiary: Rgba) -> Self {
        Self {
            main,
            complementary,
            tertiary,
        }
    }

    pub fn from_accent(accent: Option<Rgba>, ground: Rgba) -> Self {
        let Some(main) = accent else {
            return Self::DEFAULT;
        };
        let (h, s, l) = rgb_to_hsl(main);
        let light_ground = luma(ground) > 0.5;
        let sat = if s > 0.12 { s.clamp(0.52, 0.92) } else { 0.7 };
        let comp_l = if light_ground {
            (l - 0.04).clamp(0.32, 0.5)
        } else {
            (l - 0.05).clamp(0.52, 0.72)
        };
        let tert_l = if light_ground {
            (l + 0.04).clamp(0.36, 0.54)
        } else {
            (l + 0.08).clamp(0.6, 0.78)
        };
        Self {
            main: Rgba { a: 1., ..main },
            complementary: hsl_to_rgb(h + COMPLEMENTARY_HUE_OFFSET, sat, comp_l),
            tertiary: hsl_to_rgb(h + TERTIARY_HUE_OFFSET, sat.max(0.65), tert_l),
        }
    }
}

impl Default for OrbColors {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OrbPalette {
    pub mode: OrbPaletteMode,
    pub status: OrbStatusColors,
    pub colors: OrbColors,
}

impl OrbPalette {
    pub const fn new(mode: OrbPaletteMode, status: OrbStatusColors, colors: OrbColors) -> Self {
        Self {
            mode,
            status,
            colors,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StatePalette {
    pub main: Rgba,
    pub accent: Rgba,
    pub depth: Rgba,
    pub shine: Rgba,
    pub guide: Rgba,
}

impl StatePalette {
    pub fn at(&self, v: f64) -> Rgba {
        let i = (v.clamp(0., 1.) * 100.).round();
        if i <= 56. {
            mix_rgb(self.depth, self.main, i / 56.)
        } else {
            mix_rgb(self.main, self.accent, (i - 56.) / 44.)
        }
    }

    pub fn led(&self, power: f64, hot: f64) -> Rgba {
        let color = self.at(0.08 + power * 0.68);
        if hot > 0. {
            mix_rgb(color, self.shine, hot.clamp(0., 1.))
        } else {
            color
        }
    }

    fn grayed(self, rest: Rgba, gray: f64) -> Self {
        if gray <= 0. {
            return self;
        }
        Self {
            main: mix_rgb(self.main, rest, gray),
            accent: mix_rgb(self.accent, rest, gray),
            depth: mix_rgb(self.depth, rest, gray),
            shine: mix_rgb(self.shine, rest, gray),
            guide: mix_rgb(self.guide, rest, gray),
        }
    }

    fn faded(self, kept: f32) -> Self {
        if (kept - 1.).abs() < f32::EPSILON {
            return self;
        }
        Self {
            main: scale_alpha(self.main, kept),
            accent: scale_alpha(self.accent, kept),
            depth: scale_alpha(self.depth, kept),
            shine: scale_alpha(self.shine, kept),
            guide: scale_alpha(self.guide, kept),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Inks {
    pub active: Rgba,
    pub needs: Rgba,
    pub failed: Rgba,
    pub done: Rgba,
    pub rest: Rgba,
    pub ground: Rgba,
    pub palette: OrbPalette,
    pub(crate) gray: f32,
    pub(crate) fade: f32,
}

impl Inks {
    pub fn from_theme(theme: &Theme) -> Self {
        Self::for_palette(theme, OrbPalette::default())
    }

    pub fn tinted(theme: &Theme) -> Self {
        let working = theme.working.to_rgb();
        Self {
            active: working,
            palette: OrbPalette {
                mode: OrbPaletteMode::Tinted,
                status: OrbStatusColors::Special,
                colors: OrbColors {
                    main: working,
                    ..OrbColors::DEFAULT
                },
            },
            ..Self::from_theme(theme)
        }
    }

    pub fn for_theme(theme: &Theme, tinted: bool) -> Self {
        if tinted {
            Self::tinted(theme)
        } else {
            Self::from_theme(theme)
        }
    }

    pub fn for_palette(theme: &Theme, palette: OrbPalette) -> Self {
        let active = match palette.mode {
            OrbPaletteMode::Monochrome => theme.text.to_rgb(),
            OrbPaletteMode::Tinted | OrbPaletteMode::Full => palette.colors.main,
        };
        Self {
            active,
            needs: theme.needs.to_rgb(),
            failed: theme.failed.to_rgb(),
            done: theme.done.to_rgb(),
            rest: theme.text_tertiary.to_rgb(),
            ground: theme.bg.to_rgb(),
            palette,
            gray: 0.,
            fade: 1.,
        }
    }

    pub fn on_surface(ground: Rgba, ink: Rgba) -> Self {
        Self {
            active: ink,
            needs: ink,
            failed: ink,
            done: ink,
            rest: ink,
            ground,
            palette: OrbPalette {
                mode: OrbPaletteMode::Monochrome,
                status: OrbStatusColors::Palette,
                colors: OrbColors::new(ink, ink, ink),
            },
            gray: 0.,
            fade: 1.,
        }
    }

    pub(crate) fn with_ending(&self, gray: f64, fade: f64) -> Self {
        Self {
            gray: gray.clamp(0., 1.) as f32,
            fade: fade.clamp(0., 1.) as f32,
            ..*self
        }
    }

    fn special_color(&self, motion: OrbMotion) -> Option<Rgba> {
        if self.palette.status != OrbStatusColors::Special {
            return None;
        }
        match motion {
            OrbMotion::State(
                OrbState::Attention | OrbState::Question | OrbState::Limit | OrbState::Retry,
            ) => Some(self.needs),
            OrbMotion::State(OrbState::Error | OrbState::UpdateFailed) => Some(self.failed),
            OrbMotion::State(OrbState::Done | OrbState::Updated) => Some(self.done),
            _ => None,
        }
    }

    pub fn state_palette(&self, motion: OrbMotion, family: OrbFamily) -> StatePalette {
        let special = self.special_color(motion);
        let mode = if special.is_some() {
            OrbPaletteMode::Tinted
        } else {
            self.palette.mode
        };
        let light_ground = luma(self.ground) > 0.5;
        let highlight_target = if light_ground {
            if mode == OrbPaletteMode::Monochrome {
                self.active
            } else {
                BLACK
            }
        } else {
            WHITE
        };
        let base = match mode {
            OrbPaletteMode::Monochrome => [
                mix_rgb(self.ground, self.active, 0.83),
                self.active,
                mix_rgb(self.ground, self.active, 0.55),
            ],
            OrbPaletteMode::Tinted => {
                let primary = special.unwrap_or(self.palette.colors.main);
                if light_ground {
                    [
                        primary,
                        mix_rgb(primary, BLACK, 0.34),
                        mix_rgb(primary, self.ground, 0.36),
                    ]
                } else {
                    [
                        primary,
                        mix_rgb(primary, WHITE, 0.42),
                        mix_rgb(primary, BLACK, 0.36),
                    ]
                }
            }
            OrbPaletteMode::Full => [
                self.palette.colors.main,
                self.palette.colors.complementary,
                self.palette.colors.tertiary,
            ],
        };
        let order = if mode != OrbPaletteMode::Full {
            [0, 1, 2]
        } else if is_secondary(motion) {
            [1, 0, 2]
        } else if is_tertiary(motion) {
            [2, 0, 1]
        } else {
            [0, 1, 2]
        };
        let [main, accent, depth] = [base[order[0]], base[order[1]], base[order[2]]];
        let shine_mix = if light_ground && mode != OrbPaletteMode::Monochrome {
            match family {
                OrbFamily::Lattice => 0.28,
                OrbFamily::Rings => 0.08,
                OrbFamily::Dots | OrbFamily::Matrix => 0.48,
            }
        } else {
            match family {
                OrbFamily::Lattice => 0.32,
                OrbFamily::Rings => 0.08,
                OrbFamily::Dots | OrbFamily::Matrix => 0.94,
            }
        };
        let shine = mix_rgb(accent, highlight_target, shine_mix);
        let guide = mix_rgb(main, highlight_target, 0.22);
        let resolved = StatePalette {
            main,
            accent,
            depth,
            shine,
            guide,
        };
        let resolved = if motion == OrbMotion::State(OrbState::Updated) {
            resolved.grayed(self.rest, f64::from(self.gray))
        } else {
            resolved
        };
        resolved.faded(self.fade)
    }

    pub fn pen(&self, state: OrbState) -> Ink {
        Ink {
            ink: self.of(state),
            ground: self.ground,
        }
    }

    pub fn pen_palette(&self, state: OrbState, family: OrbFamily) -> StatePalette {
        use OrbState as S;
        if state == S::Idle && self.palette.mode != OrbPaletteMode::Full {
            let main = Rgba {
                a: self.rest.a,
                ..mix_rgb(self.ground, self.rest, 0.83)
            };
            let depth = Rgba {
                a: self.rest.a,
                ..mix_rgb(self.ground, self.rest, 0.55)
            };
            return StatePalette {
                main,
                accent: self.rest,
                depth,
                shine: self.rest,
                guide: main,
            }
            .faded(self.fade);
        }
        let palette = self.state_palette(OrbMotion::State(state), family);
        match state {
            S::Reconnect => palette.faded(RECONNECT_DIM),
            S::Stopped | S::Interrupted => palette.faded(HALTED_DIM),
            _ => palette,
        }
    }

    pub fn of(&self, state: OrbState) -> Rgba {
        use OrbState as S;
        let motion = OrbMotion::State(state);
        let base = if let Some(special) = self.special_color(motion) {
            special
        } else if state == S::Idle && self.palette.mode != OrbPaletteMode::Full {
            self.rest
        } else if self.palette.mode == OrbPaletteMode::Full {
            let p = self.state_palette(motion, OrbFamily::Dots);
            p.main
        } else {
            self.active
        };
        let base = if state == S::Updated && self.gray > 0. {
            mix_rgba(base, self.rest, f64::from(self.gray))
        } else {
            base
        };
        let base = scale_alpha(base, self.fade);
        match state {
            S::Reconnect => dim(base, RECONNECT_DIM),
            S::Stopped | S::Interrupted => dim(base, HALTED_DIM),
            _ => base,
        }
    }
}

fn is_secondary(motion: OrbMotion) -> bool {
    matches!(
        motion,
        OrbMotion::State(
            OrbState::Reading
                | OrbState::Exploring
                | OrbState::Web
                | OrbState::Done
                | OrbState::Updated
                | OrbState::Reconnect
        )
    )
}

fn is_tertiary(motion: OrbMotion) -> bool {
    matches!(
        motion,
        OrbMotion::State(
            OrbState::Editing
                | OrbState::Compacting
                | OrbState::Error
                | OrbState::UpdateFailed
                | OrbState::Limit
                | OrbState::Retry
        )
    )
}

fn dim(ink: Rgba, by: f32) -> Rgba {
    scale_alpha(ink, by)
}

fn scale_alpha(ink: Rgba, by: f32) -> Rgba {
    Rgba {
        a: ink.a * by,
        ..ink
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tinted_working_uses_the_pre_orbit_blue_while_mono_keeps_text() {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        assert_eq!(
            Inks::for_theme(&theme, false).of(OrbState::Working),
            theme.text.to_rgb()
        );
        assert_eq!(
            Inks::for_theme(&theme, true).of(OrbState::Working),
            theme.working.to_rgb()
        );
        assert_eq!(
            Inks::for_theme(&theme, true).of(OrbState::Idle),
            Inks::for_theme(&theme, false).of(OrbState::Idle)
        );
    }

    #[test]
    fn palettes_and_status_treatments_configure_independently_with_arbitrary_colors() {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        let custom = OrbColors::new(
            rgb_u8(0xff, 0x66, 0x00),
            rgb_u8(0x00, 0xcc, 0xaa),
            rgb_u8(0xcc, 0x44, 0xff),
        );
        let full_special = Inks::for_palette(
            &theme,
            OrbPalette::new(OrbPaletteMode::Full, OrbStatusColors::Special, custom),
        );
        assert_eq!(
            full_special
                .state_palette(OrbMotion::State(OrbState::Working), OrbFamily::Matrix)
                .main,
            custom.main
        );
        assert_eq!(
            full_special
                .state_palette(OrbMotion::State(OrbState::Reading), OrbFamily::Matrix)
                .main,
            custom.complementary
        );
        assert_eq!(
            full_special
                .state_palette(OrbMotion::State(OrbState::Editing), OrbFamily::Matrix)
                .main,
            custom.tertiary
        );
        assert_eq!(
            full_special
                .state_palette(OrbMotion::State(OrbState::Done), OrbFamily::Matrix)
                .main,
            theme.done.to_rgb()
        );
        assert_eq!(
            full_special
                .state_palette(OrbMotion::State(OrbState::Error), OrbFamily::Matrix)
                .main,
            theme.failed.to_rgb()
        );
        assert_eq!(
            full_special
                .state_palette(OrbMotion::State(OrbState::Attention), OrbFamily::Matrix)
                .main,
            theme.needs.to_rgb()
        );

        let full_palette = Inks::for_palette(
            &theme,
            OrbPalette::new(OrbPaletteMode::Full, OrbStatusColors::Palette, custom),
        );
        assert_eq!(
            full_palette
                .state_palette(OrbMotion::State(OrbState::Done), OrbFamily::Matrix)
                .main,
            custom.complementary
        );
        assert_eq!(
            full_palette
                .state_palette(OrbMotion::State(OrbState::Error), OrbFamily::Matrix)
                .main,
            custom.tertiary
        );
        assert_eq!(
            full_palette
                .state_palette(OrbMotion::State(OrbState::Updated), OrbFamily::Matrix)
                .main,
            custom.complementary
        );
        assert_eq!(
            full_palette
                .state_palette(OrbMotion::State(OrbState::UpdateFailed), OrbFamily::Matrix)
                .main,
            custom.tertiary
        );
        assert_eq!(
            full_palette
                .state_palette(OrbMotion::TodoWorking, OrbFamily::Matrix)
                .main,
            custom.main
        );

        let tinted_palette = Inks::for_palette(
            &theme,
            OrbPalette::new(OrbPaletteMode::Tinted, OrbStatusColors::Palette, custom),
        );
        assert_eq!(
            tinted_palette
                .state_palette(OrbMotion::State(OrbState::Reading), OrbFamily::Matrix)
                .main,
            custom.main
        );
        assert_eq!(
            tinted_palette
                .state_palette(OrbMotion::State(OrbState::Error), OrbFamily::Matrix)
                .main,
            custom.main
        );

        let mono_palette = Inks::for_palette(
            &theme,
            OrbPalette::new(OrbPaletteMode::Monochrome, OrbStatusColors::Palette, custom),
        );
        let mono_done = mono_palette
            .state_palette(OrbMotion::State(OrbState::Done), OrbFamily::Matrix)
            .main;
        assert_ne!(mono_done, theme.done.to_rgb());
        assert_ne!(mono_done, custom.main);
    }

    #[test]
    fn light_ground_keeps_highlights_darker_than_ground_for_all_modes() {
        let mut light = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        light.bg = rgb_u8(0xf6, 0xf6, 0xf8).into();
        light.text = rgb_u8(0x18, 0x18, 0x1b).into();
        let ground_luma = luma(light.bg.to_rgb());
        for mode in OrbPaletteMode::ALL {
            for status in OrbStatusColors::ALL {
                let inks =
                    Inks::for_palette(&light, OrbPalette::new(mode, status, OrbColors::DEFAULT));
                for motion in [
                    OrbMotion::State(OrbState::Working),
                    OrbMotion::State(OrbState::Done),
                    OrbMotion::State(OrbState::Attention),
                    OrbMotion::State(OrbState::Error),
                ] {
                    let palette = inks.state_palette(motion, OrbFamily::Matrix);
                    assert!(
                        ground_luma - luma(palette.shine) > 0.35,
                        "{mode:?} {status:?} {motion:?} shine must contrast with light ground"
                    );
                }
            }
        }
    }
}
