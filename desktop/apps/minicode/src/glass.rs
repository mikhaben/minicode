use gpui::{App, Hsla, Rgba, Window, WindowBackgroundAppearance};
use minicode_platform::glass::{BLUR_DEFAULT, Glass};
use minicode_theme::Theme;

pub const SIDEBAR_OPACITY_DEFAULT: f64 = 0.85;
const SIDEBAR_OPACITY_RANGE: (f64, f64) = (0.15, 1.);
const WINDOW_BACKGROUND_OPACITY: f64 = 0.4;

pub fn window_background() -> WindowBackgroundAppearance {
    if cfg!(target_os = "macos") {
        WindowBackgroundAppearance::Transparent
    } else {
        WindowBackgroundAppearance::Opaque
    }
}

pub fn apply_window(window: &mut Window, glass: Glass) {
    apply_material(window, glass);
}

trait MaterialWindow {
    fn background(&mut self, appearance: WindowBackgroundAppearance);
    fn glass(&mut self, glass: Glass);
}

impl MaterialWindow for Window {
    fn background(&mut self, appearance: WindowBackgroundAppearance) {
        self.set_background_appearance(appearance);
    }

    fn glass(&mut self, glass: Glass) {
        minicode_platform::glass::enable(self, glass);
    }
}

fn apply_material(window: &mut impl MaterialWindow, glass: Glass) {
    window.background(window_background());
    window.glass(glass);
}

pub fn window_glass(cx: &App) -> Glass {
    let prefs = cx
        .try_global::<crate::settings::appearance::Preferences>()
        .cloned()
        .unwrap_or_default();
    Glass {
        blur: prefs.blur,
        ..shell_glass(
            &minicode_theme::derive_theme(&prefs.tint()),
            f64::from(prefs.sidebar_opacity),
        )
    }
}

pub fn pane_fill(theme: &Theme, glass: bool) -> Hsla {
    theme.bg.opacity(if glass && cfg!(target_os = "macos") {
        0.
    } else {
        1.
    })
}

pub fn body_fill(theme: &Theme, glass: bool, cx: &App) -> Hsla {
    if crate::settings::appearance::opaque_body(cx) {
        theme.bg
    } else {
        pane_fill(theme, glass)
    }
}

fn byte_channel(channel: f32) -> f32 {
    (channel.clamp(0., 1.) * 255.).round() / 255.
}

pub fn shell_glass(theme: &Theme, sidebar_opacity: f64) -> Glass {
    let page = Rgba::from(theme.bg);
    let glass = sidebar_opacity.clamp(SIDEBAR_OPACITY_RANGE.0, SIDEBAR_OPACITY_RANGE.1);
    Glass {
        tint: Rgba {
            r: byte_channel(page.r),
            g: byte_channel(page.g),
            b: byte_channel(page.b),
            a: 1.,
        },
        opacity: WINDOW_BACKGROUND_OPACITY + glass * (1. - WINDOW_BACKGROUND_OPACITY),
        blur: BLUR_DEFAULT,
    }
}

#[cfg(test)]
mod tests {
    mod material;
    use super::*;
    use minicode_theme::{Appearance, DEFAULT_APPEARANCE, derive_theme};

    fn channels(glass: &Glass) -> [u8; 3] {
        [glass.tint.r, glass.tint.g, glass.tint.b].map(|channel| (channel * 255.).round() as u8)
    }

    fn glass_for(hue: u16, saturation: u8, lightness: u8, sidebar_opacity: f64) -> Glass {
        let appearance = Appearance {
            hue,
            saturation,
            lightness,
            accent: None,
        };
        shell_glass(&derive_theme(&appearance), sidebar_opacity)
    }

    #[test]
    fn the_default_appearance_tints_the_window_as_the_shell_does() {
        let glass = shell_glass(&derive_theme(&DEFAULT_APPEARANCE), SIDEBAR_OPACITY_DEFAULT);
        assert_eq!(channels(&glass), [23, 23, 23]);
        assert!((glass.opacity - 0.91).abs() < 1e-9, "{}", glass.opacity);
        assert_eq!(glass.blur, 24);
    }

    #[test]
    fn custom_appearances_match_the_values_recorded_from_appearance_ts() {
        let warm = glass_for(20, 40, 22, 0.5);
        assert_eq!(channels(&warm), [79, 49, 34]);
        assert!((warm.opacity - 0.7).abs() < 1e-9, "{}", warm.opacity);
        let magenta = glass_for(300, 100, 3, 0.15);
        assert_eq!(channels(&magenta), [15, 0, 15]);
        assert!((magenta.opacity - 0.49).abs() < 1e-9, "{}", magenta.opacity);
    }

    #[test]
    fn the_tint_lands_on_whole_8_bit_channels() {
        let glass = glass_for(20, 40, 22, 0.5);
        for channel in [glass.tint.r, glass.tint.g, glass.tint.b] {
            let scaled = channel * 255.;
            assert!((scaled - scaled.round()).abs() < 1e-3, "{scaled}");
        }
    }

    #[test]
    fn sidebar_opacity_is_clamped_to_the_settings_range() {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        assert!((shell_glass(&theme, 0.).opacity - 0.49).abs() < 1e-9);
        assert!((shell_glass(&theme, 3.).opacity - 1.).abs() < 1e-9);
    }
}
