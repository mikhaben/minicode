use gpui::TestAppContext;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

use super::super::*;
use crate::settings::appearance::{AppearancePage, Preferences};

#[test]
fn the_main_window_requests_macos_blur_and_an_opaque_linux_fallback() {
    assert_eq!(
        window_background(),
        if cfg!(target_os = "macos") {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        }
    );
}

#[test]
fn the_blur_radius_reaches_the_platform_after_the_background_policy() {
    #[derive(Debug, PartialEq)]
    enum Request {
        Background(WindowBackgroundAppearance),
        Glass(Glass),
    }

    struct Probe(Vec<Request>);
    impl MaterialWindow for Probe {
        fn background(&mut self, appearance: WindowBackgroundAppearance) {
            self.0.push(Request::Background(appearance));
        }
        fn glass(&mut self, glass: Glass) {
            self.0.push(Request::Glass(glass));
        }
    }

    let theme = derive_theme(&DEFAULT_APPEARANCE);
    for blur in [1, 24, 64] {
        let material = Glass {
            blur,
            ..shell_glass(&theme, SIDEBAR_OPACITY_DEFAULT)
        };
        let mut window = Probe(Vec::new());
        apply_material(&mut window, material);
        assert_eq!(
            window.0,
            vec![
                Request::Background(if cfg!(target_os = "macos") {
                    WindowBackgroundAppearance::Transparent
                } else {
                    WindowBackgroundAppearance::Opaque
                }),
                Request::Glass(material),
            ]
        );
    }
}

#[gpui::test]
fn moving_the_opacity_slider_changes_the_glass_every_window_receives(cx: &mut TestAppContext) {
    let data = tempfile::tempdir().expect("synthetic appearance settings");
    cx.update(|cx| Preferences::default().apply(cx));
    let store = std::rc::Rc::new(std::cell::RefCell::new(
        crate::device::DeviceSettings::load(data.path()),
    ));
    let (page, cx) = cx.add_window_view(|window, cx| {
        window.activate_window();
        AppearancePage::new(store, cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(1800.)));
    cx.simulate_a11y_activation();
    cx.run_until_parked();
    let mut seen = Vec::new();
    for fraction in [0.2, 0.7] {
        let track = crate::settings::view::control_tests::bounds(cx, "Sidebar opacity");
        cx.simulate_click(
            gpui::point(track.left() + track.size.width * fraction, track.center().y),
            gpui::Modifiers::none(),
        );
        cx.run_until_parked();
        let opacity = page.read_with(cx, |page, _| page.prefs.sidebar_opacity);
        let glass = cx.read(window_glass);
        assert!(
            (glass.opacity - react_window_opacity(opacity)).abs() < 1e-6,
            "window tint {}, slider {opacity}",
            glass.opacity
        );
        seen.push(glass.opacity);
    }
    assert!(
        seen[1] > seen[0] + 0.2,
        "the tint did not follow the slider: {seen:?}"
    );
}

#[gpui::test]
fn a_window_opened_later_takes_the_saved_tint_opacity_and_blur(cx: &mut TestAppContext) {
    let saved = Preferences {
        hue: 20,
        saturation: 40,
        lightness: 22,
        sidebar_opacity: 0.15,
        blur: 7,
        ..Preferences::default()
    };
    cx.update(|cx| saved.apply(cx));
    let glass = cx.read(window_glass);
    assert_eq!(
        glass,
        Glass {
            blur: 7,
            ..shell_glass(
                &derive_theme(&saved.tint()),
                f64::from(saved.sidebar_opacity)
            )
        }
    );
    assert_ne!(
        glass,
        shell_glass(&derive_theme(&DEFAULT_APPEARANCE), SIDEBAR_OPACITY_DEFAULT)
    );
}

fn shown(layers: &[f32]) -> f64 {
    1. - layers
        .iter()
        .map(|alpha| 1. - f64::from(*alpha))
        .product::<f64>()
}

fn react_window_opacity(sidebar_opacity: f32) -> f64 {
    0.4 + f64::from(sidebar_opacity) * 0.6
}

#[gpui::test]
fn the_rail_and_main_pane_show_the_window_tint_at_reacts_opacity(cx: &mut TestAppContext) {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    for (opacity, body_glass) in [
        (0.15, true),
        (0.45, true),
        (0.85, true),
        (1., true),
        (0.45, false),
    ] {
        cx.update(|cx| {
            Preferences {
                sidebar_opacity: opacity,
                body_glass,
                ..Preferences::default()
            }
            .apply(cx)
        });
        cx.read(|cx| {
            let window = window_glass(cx).opacity as f32;
            let tint = if cfg!(target_os = "macos") {
                window
            } else {
                1.
            };
            let rail = shown(&[tint, pane_fill(&theme, true).a, pane_fill(&theme, true).a]);
            let main = shown(&[
                tint,
                pane_fill(&theme, true).a,
                body_fill(&theme, true, cx).a,
            ]);
            let expected = if cfg!(target_os = "macos") {
                react_window_opacity(opacity)
            } else {
                1.
            };
            assert!(
                (rail - expected).abs() < 1e-6,
                "rail {rail}, React {expected} at {opacity}"
            );
            let expected_main = if body_glass { expected } else { 1. };
            assert!(
                (main - expected_main).abs() < 1e-6,
                "main {main}, React {expected_main} at {opacity}, main glass {body_glass}"
            );
            assert_eq!(
                pane_fill(&theme, false).a,
                1.,
                "a window without glass stays opaque"
            );
            assert_eq!(
                body_fill(&theme, false, cx).a,
                1.,
                "a window without glass stays opaque"
            );
        });
    }
}
