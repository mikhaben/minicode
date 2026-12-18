#[cfg(target_os = "macos")]
mod ui {
    mod text_sizes {
        use std::borrow::Cow;
        use std::cell::RefCell;
        use std::rc::Rc;
        use std::sync::Arc;

        use gpui::{
            Context, InteractiveElement, IntoElement, ParentElement, PlatformTextSystem, Render,
            Styled, StyledText, TestAppContext, TestDispatcher, TextLayout, TextSize,
            VisualTestContext, Window, WrappedLineLayout, div, font, px,
        };
        use gpui_apple::AppleTextSystem;

        const INTER: &[u8] = include_bytes!("fixtures/inter-latin-opsz-normal.ttf");
        const TEXT: &str = "MMMM MMMM";
        const SIZE: f32 = 20.;
        const SMALL: f32 = 10.;
        const SMALL_START: usize = 5;
        const LINE: f32 = 30.;

        #[derive(Default)]
        struct Layouts {
            plain: TextLayout,
            sized: TextLayout,
            narrow: TextLayout,
        }

        struct Sized(Rc<RefCell<Layouts>>, f32);

        fn sized() -> StyledText {
            StyledText::new(TEXT).with_sizes(vec![TextSize {
                range: SMALL_START..TEXT.len(),
                size: px(SMALL),
            }])
        }

        impl Render for Sized {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                let plain = StyledText::new(TEXT);
                let one = sized();
                let narrow = sized();
                *self.0.borrow_mut() = Layouts {
                    plain: plain.layout().clone(),
                    sized: one.layout().clone(),
                    narrow: narrow.layout().clone(),
                };
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .font(font("Inter"))
                    .text_size(px(SIZE))
                    .line_height(px(LINE))
                    .child(div().flex_none().child(plain))
                    .child(
                        div()
                            .debug_selector(|| "sized".into())
                            .flex_none()
                            .child(one),
                    )
                    .child(div().w(px(self.1)).child(narrow))
            }
        }

        fn x(layout: &TextLayout, index: usize) -> f32 {
            f32::from(layout.position_for_index(index).expect("a position").x)
                - f32::from(layout.bounds().left())
        }

        fn line(layout: &TextLayout) -> Arc<WrappedLineLayout> {
            layout.line_layout_for_index(0).expect("a line")
        }

        fn inter() -> Arc<AppleTextSystem> {
            let text = AppleTextSystem::new();
            text.add_fonts(vec![Cow::Borrowed(INTER)])
                .expect("add Inter");
            Arc::new(text)
        }

        fn small_word_width() -> f32 {
            let text = inter();
            let font_id = text.font_id(&font("Inter")).expect("Inter");
            let word = "MMMM";
            f32::from(
                text.layout_line(
                    word,
                    px(SMALL),
                    &[gpui::FontRun {
                        len: word.len(),
                        font_id,
                    }],
                )
                .width,
            )
        }

        fn open(
            narrow: f32,
            app: &mut TestAppContext,
        ) -> (Rc<RefCell<Layouts>>, &mut VisualTestContext) {
            let layouts = Rc::new(RefCell::new(Layouts::default()));
            let view = layouts.clone();
            let (_, cx) = app.add_window_view(move |_, _| Sized(view, narrow));
            cx.run_until_parked();
            (layouts, cx)
        }

        fn app() -> TestAppContext {
            TestAppContext::build_with_text_system(TestDispatcher::new(0), None, inter())
        }

        #[test]
        fn a_sized_stretch_advances_by_its_own_size_on_the_lines_baseline() {
            let mut app = app();
            let (layouts, _) = open(400., &mut app);
            let layouts = layouts.borrow();
            let (plain, sized) = (&layouts.plain, &layouts.sized);
            assert_eq!(x(sized, SMALL_START), x(plain, SMALL_START));
            let small = f32::from(line(sized).unwrapped_layout.width) - x(sized, SMALL_START);
            assert!(
                (small - small_word_width()).abs() < 0.01,
                "the small word is {small} wide, as shaped alone at {SMALL} px it is {}",
                small_word_width()
            );
            let (sized_line, plain_line) = (line(sized), line(plain));
            assert_eq!(
                sized_line.unwrapped_layout.ascent,
                plain_line.unwrapped_layout.ascent
            );
            assert_eq!(
                sized_line.unwrapped_layout.descent,
                plain_line.unwrapped_layout.descent
            );
            assert!(
                sized_line
                    .unwrapped_layout
                    .runs
                    .iter()
                    .flat_map(|run| &run.glyphs)
                    .all(|glyph| glyph.position.y == px(0.)),
                "every glyph sits on the line's baseline"
            );
        }

        #[test]
        fn a_sized_stretch_wraps_by_its_own_width() {
            let mut probe = app();
            let fits = {
                let (layouts, _) = open(400., &mut probe);
                let layouts = layouts.borrow();
                f32::from(line(&layouts.sized).unwrapped_layout.width) + 1.
            };
            let mut app = app();
            let (layouts, _) = open(fits, &mut app);
            let layouts = layouts.borrow();
            assert!(
                line(&layouts.narrow).wrap_boundaries.is_empty(),
                "the smaller text fits in {fits}"
            );
        }

        #[test]
        fn sized_glyphs_paint_at_their_own_size() {
            let mut app = app();
            let (layouts, cx) = open(400., &mut app);
            let row = cx.debug_bounds("sized").expect("sized row");
            let small_start = {
                let layouts = layouts.borrow();
                f32::from(
                    layouts
                        .sized
                        .position_for_index(SMALL_START)
                        .expect("a position")
                        .x,
                )
            };
            let glyphs: Vec<(f32, f32)> = cx.update(|window, _| {
                let scale = window.scale_factor();
                window
                    .painted_glyph_bounds()
                    .into_iter()
                    .map(|bounds| {
                        (
                            bounds.origin.x.0 / scale,
                            bounds.origin.y.0 / scale,
                            bounds.size.height.0 / scale,
                        )
                    })
                    .filter(|(_, top, height)| {
                        *top >= f32::from(row.top())
                            && *top < f32::from(row.bottom())
                            && *height > 2.
                    })
                    .map(|(left, _, height)| (left, height))
                    .collect()
            });
            let (large, small): (Vec<_>, Vec<_>) =
                glyphs.iter().partition(|(left, _)| *left < small_start);
            assert_eq!((large.len(), small.len()), (4, 4), "{glyphs:?}");
            let large = large
                .iter()
                .map(|(_, height)| *height)
                .fold(f32::MAX, f32::min);
            let small = small.iter().map(|(_, height)| *height).fold(0., f32::max);
            assert!(
                small < large * 0.7,
                "the small Ms are {small} high beside {large}"
            );
        }
    }
}
