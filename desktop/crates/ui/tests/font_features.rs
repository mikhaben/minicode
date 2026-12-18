#[cfg(target_os = "macos")]
mod ui {
    mod font_features {
        use std::borrow::Cow;
        use std::sync::Arc;

        use gpui::PlatformTextSystem;
        use gpui::{
            Context, InteractiveElement, IntoElement, ParentElement, Render, Styled,
            TestAppContext, TestDispatcher, VisualTestContext, Window, div, px,
        };
        use gpui_apple::AppleTextSystem;
        use minicode_ui::tabular_nums;

        const INTER: &[u8] = include_bytes!("fixtures/inter-latin-opsz-normal.ttf");

        struct Digits;

        fn digits(selector: &'static str, text: &'static str) -> impl IntoElement {
            div()
                .flex_none()
                .debug_selector(move || selector.into())
                .child(text)
        }

        impl Render for Digits {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .font_family("Inter")
                    .text_size(px(14.))
                    .child(digits("ones", "1111"))
                    .child(digits("zeros", "0000"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_start()
                            .font_features(tabular_nums())
                            .child(digits("tabular-ones", "1111"))
                            .child(digits("tabular-zeros", "0000")),
                    )
            }
        }

        fn width(cx: &mut VisualTestContext, selector: &'static str) -> f32 {
            f32::from(
                cx.debug_bounds(selector)
                    .unwrap_or_else(|| panic!("{selector} bounds"))
                    .size
                    .width,
            )
        }

        #[test]
        fn tabular_nums_cascade_and_give_every_digit_one_width() {
            let text = AppleTextSystem::new();
            text.add_fonts(vec![Cow::Borrowed(INTER)])
                .expect("add Inter");
            let mut app = TestAppContext::build_with_text_system(
                TestDispatcher::new(0),
                None,
                Arc::new(text),
            );
            let (_, cx) = app.add_window_view(|_, _| Digits);
            cx.run_until_parked();
            let (ones, zeros) = (width(cx, "ones"), width(cx, "zeros"));
            assert!(
                zeros - ones > 2.,
                "proportional digits: 1111 {ones}, 0000 {zeros}"
            );
            let (ones, zeros) = (width(cx, "tabular-ones"), width(cx, "tabular-zeros"));
            assert!(
                (zeros - ones).abs() < 0.01,
                "tabular digits: 1111 {ones}, 0000 {zeros}"
            );
        }
    }
}
