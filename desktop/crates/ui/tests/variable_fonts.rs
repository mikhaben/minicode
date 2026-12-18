#[cfg(target_os = "macos")]
mod ui {
    mod variable_fonts {
        use std::borrow::Cow;

        use gpui::{Font, FontId, FontRun, FontWeight, PlatformTextSystem, font, px};
        use gpui_apple::AppleTextSystem;

        const INTER: &[u8] = include_bytes!("fixtures/inter-latin-opsz-normal.ttf");
        const SAMPLE: &str = "Minicode Inter";

        fn inter() -> AppleTextSystem {
            let text = AppleTextSystem::new();
            text.add_fonts(vec![Cow::Borrowed(INTER)])
                .expect("add Inter");
            text
        }

        fn weight(text: &AppleTextSystem, value: f32) -> FontId {
            text.font_id(&Font {
                weight: FontWeight(value),
                ..font("Inter")
            })
            .expect("Inter font id")
        }

        fn width(text: &AppleTextSystem, font_id: FontId, size: f32) -> f32 {
            let line = text.layout_line(
                SAMPLE,
                px(size),
                &[FontRun {
                    len: SAMPLE.len(),
                    font_id,
                }],
            );
            assert!(
                line.runs.iter().all(|run| run.font_id == font_id),
                "a shaped run lost its weight instance"
            );
            f32::from(line.width)
        }

        #[test]
        fn two_weights_produce_different_advances() {
            let text = inter();
            let regular = weight(&text, 400.);
            let semibold = weight(&text, 550.);
            assert_ne!(regular, semibold);
            assert!(width(&text, semibold, 14.) > width(&text, regular, 14.) + 0.5);
            assert!(width(&text, weight(&text, 520.), 14.) > width(&text, regular, 14.));
        }

        #[test]
        fn a_weight_instance_keeps_optical_sizing() {
            let text = inter();
            let semibold = weight(&text, 550.);
            let small = width(&text, semibold, 14.);
            let large = width(&text, semibold, 28.);
            assert!(
                (large / 2. - small).abs() > 0.05,
                "small {small} large {large}"
            );
        }
    }
}
