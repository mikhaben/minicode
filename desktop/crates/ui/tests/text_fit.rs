#[cfg(target_os = "macos")]
mod ui {
    mod text_fit {
        use std::borrow::Cow;
        use std::cell::RefCell;
        use std::rc::Rc;
        use std::sync::Arc;

        use gpui::{
            Context, IntoElement, ParentElement, PlatformTextSystem, Render, Styled, StyledText,
            TestAppContext, TestDispatcher, TextLayout, VisualTestContext, Window, div, font, px,
        };
        use gpui_apple::AppleTextSystem;

        const INTER: &[u8] = include_bytes!("fixtures/inter-latin-opsz-normal.ttf");
        const WORDS: [&str; 14] = [
            "Another", "session", "AVATAR", "Done", "Type", "a", "question", "Wave", "orca", "To",
            "receipts", "·", "iii", "Mini",
        ];
        const LABELS: usize = 140;
        const SIZES: [f32; 4] = [11., 12.5, 13., 14.25];
        const TRACKS: [f32; 3] = [0., 0.13, -0.21];
        const SIBLINGS: [f32; 3] = [13.7, 6.35, 21.05];
        const GAP: f32 = 6.3;
        const SCALES: [f32; 4] = [1., 1.25, 1.5, 2.];

        fn label(index: usize) -> String {
            let count = 1 + index % 5;
            (0..count)
                .map(|word| WORDS[(index * 7 + word * 5) % WORDS.len()])
                .collect::<Vec<_>>()
                .join(" ")
        }

        #[derive(Clone, Copy)]
        enum Fit {
            Truncate,
            Wrap,
        }

        struct Rows {
            fit: Fit,
            layouts: Rc<RefCell<Vec<(String, TextLayout)>>>,
        }

        impl Render for Rows {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let mut layouts = Vec::with_capacity(LABELS);
                let rows = (0..LABELS).map(|index| {
                    let text = label(index);
                    let styled = StyledText::new(text.clone());
                    layouts.push((text, styled.layout().clone()));
                    let words = div()
                        .min_w_0()
                        .text_size(px(SIZES[index % SIZES.len()]))
                        .letter_spacing(px(TRACKS[index % TRACKS.len()]))
                        .child(styled);
                    let words = match self.fit {
                        Fit::Truncate => words.truncate(),
                        Fit::Wrap => words,
                    };
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(GAP))
                        .pl(px(SIBLINGS[index % SIBLINGS.len()] / 3.))
                        .child(div().flex_none().w(px(SIBLINGS[index % SIBLINGS.len()])))
                        .child(words)
                        .child(
                            div()
                                .flex_none()
                                .w(px(SIBLINGS[(index + 1) % SIBLINGS.len()])),
                        )
                });
                let view = div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .font(font("Inter"))
                    .children(rows);
                *self.layouts.borrow_mut() = layouts;
                view
            }
        }

        fn inter() -> Arc<AppleTextSystem> {
            let text = AppleTextSystem::new();
            text.add_fonts(vec![Cow::Borrowed(INTER)])
                .expect("add Inter");
            Arc::new(text)
        }

        fn laid_out(fit: Fit) -> Vec<(f32, String, String, usize)> {
            let mut out = Vec::new();
            for scale in SCALES {
                let mut app =
                    TestAppContext::build_with_text_system(TestDispatcher::new(0), None, inter());
                let layouts = Rc::new(RefCell::new(Vec::new()));
                let view = layouts.clone();
                let (_, cx): (_, &mut VisualTestContext) =
                    app.add_window_view(move |_, _| Rows { fit, layouts: view });
                cx.simulate_scale_factor_change(scale);
                cx.run_until_parked();
                out.extend(layouts.borrow().iter().map(|(text, layout)| {
                    let rows = layout
                        .line_layouts()
                        .iter()
                        .map(|line| line.wrap_boundaries.len() + 1)
                        .sum();
                    (scale, text.clone(), layout.text(), rows)
                }));
            }
            out
        }

        #[test]
        fn a_label_sized_from_its_own_text_never_truncates() {
            let cut: Vec<_> = laid_out(Fit::Truncate)
                .into_iter()
                .filter(|(_, text, shown, _)| text != shown)
                .collect();
            assert!(
                cut.is_empty(),
                "labels truncated in boxes sized from their own text: {cut:?}"
            );
        }

        #[test]
        fn a_label_sized_from_its_own_text_never_wraps() {
            let wrapped: Vec<_> = laid_out(Fit::Wrap)
                .into_iter()
                .filter(|(_, _, _, rows)| *rows != 1)
                .collect();
            assert!(
                wrapped.is_empty(),
                "labels wrapped in boxes sized from their own text: {wrapped:?}"
            );
        }
    }
}
