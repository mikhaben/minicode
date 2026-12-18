use std::cell::RefCell;
use std::rc::Rc;

use gpui::{
    Context, InteractiveElement, IntoElement, ParentElement, Pixels, Render, Styled, StyledText,
    TestAppContext, TextLayout, Window, div, px,
};

const TITLE: &str = "Machine offline · Studio1";
const WRAPPED: &str = "alpha beta gamma delta";
const WRAP_WIDTH: f32 = 200.;
const WRAP_SPACING: f32 = 4.;
const CUT_WIDTH: f32 = 80.;

struct Labels;

fn label(selector: &'static str, spacing: Pixels) -> impl IntoElement {
    div()
        .flex_none()
        .debug_selector(move || selector.into())
        .text_size(px(10.))
        .letter_spacing(spacing)
        .child("DEV")
}

impl Render for Labels {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .items_start()
            .child(label("plain", px(0.)))
            .child(label("wide", px(1.)))
            .child(label("tight", px(-1.)))
            .child(
                div().flex_none().letter_spacing(px(1.)).child(
                    div()
                        .debug_selector(|| "inherited".into())
                        .text_size(px(10.))
                        .child("DEV"),
                ),
            )
    }
}

fn width(cx: &mut gpui::VisualTestContext, selector: &'static str) -> f32 {
    f32::from(
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} bounds"))
            .size
            .width,
    )
}

#[derive(Default)]
struct Measured {
    tight: TextLayout,
    wide: TextLayout,
    cut: TextLayout,
    plain_wrapped: TextLayout,
    wrapped: TextLayout,
}

struct Measuring(Rc<RefCell<Measured>>);

fn kept(text: &'static str, slot: &mut TextLayout) -> StyledText {
    let styled = StyledText::new(text);
    *slot = styled.layout().clone();
    styled
}

impl Render for Measuring {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut measured = self.0.borrow_mut();
        let sized = |spacing: f32, text: StyledText| {
            div().flex().child(
                div()
                    .flex_none()
                    .truncate()
                    .letter_spacing(px(spacing))
                    .child(text),
            )
        };
        div()
            .flex()
            .flex_col()
            .text_size(px(13.))
            .line_height(px(18.))
            .child(sized(-0.13, kept(TITLE, &mut measured.tight)))
            .child(sized(0.5, kept(TITLE, &mut measured.wide)))
            .child(
                div()
                    .w(px(CUT_WIDTH))
                    .truncate()
                    .letter_spacing(px(1.))
                    .child(kept(TITLE, &mut measured.cut)),
            )
            .child(sized(0., kept(WRAPPED, &mut measured.plain_wrapped)))
            .child(
                div()
                    .w(px(WRAP_WIDTH))
                    .letter_spacing(px(WRAP_SPACING))
                    .child(kept(WRAPPED, &mut measured.wrapped)),
            )
    }
}

fn line_widths(layout: &TextLayout) -> Vec<f32> {
    layout
        .line_layouts()
        .iter()
        .flat_map(|line| {
            let shaped = &line.unwrapped_layout;
            let mut starts = vec![Pixels::ZERO];
            starts.extend(line.wrap_boundaries.iter().map(|boundary| {
                shaped.runs[boundary.run_ix].glyphs[boundary.glyph_ix]
                    .position
                    .x
            }));
            starts.push(shaped.width);
            starts
                .windows(2)
                .map(|pair| f32::from(pair[1] - pair[0]))
                .collect::<Vec<_>>()
        })
        .collect()
}

mod letter_spacing {
    use super::*;

    #[gpui::test]
    fn spacing_follows_every_character_like_css_and_cascades(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Labels);
        cx.run_until_parked();
        let plain = width(cx, "plain");
        assert!(plain > 0.);
        assert_eq!(width(cx, "wide"), plain + 3.);
        assert_eq!(width(cx, "tight"), plain - 3.);
        assert_eq!(width(cx, "inherited"), plain + 3.);
    }

    #[gpui::test]
    fn a_content_sized_truncating_label_keeps_its_whole_spaced_text(cx: &mut TestAppContext) {
        let measured = Rc::new(RefCell::new(Measured::default()));
        let shared = measured.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Measuring(shared));
        cx.run_until_parked();
        let measured = measured.borrow();
        assert_eq!(measured.tight.text(), TITLE);
        assert_eq!(measured.wide.text(), TITLE);
    }

    #[gpui::test]
    fn truncation_and_wrapping_measure_the_spaced_text(cx: &mut TestAppContext) {
        let measured = Rc::new(RefCell::new(Measured::default()));
        let shared = measured.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Measuring(shared));
        cx.run_until_parked();
        let measured = measured.borrow();

        let cut = measured.cut.text();
        assert!(cut.ends_with('…') && cut.len() < TITLE.len(), "{cut}");
        let cut_width = line_widths(&measured.cut)[0];
        assert!(cut_width <= CUT_WIDTH, "the cut text is {cut_width} wide");

        let plain = line_widths(&measured.plain_wrapped)[0];
        let spaced = plain + WRAP_SPACING * WRAPPED.chars().count() as f32;
        assert!(
            plain < WRAP_WIDTH && spaced > WRAP_WIDTH,
            "{plain} {spaced}"
        );
        let lines = line_widths(&measured.wrapped);
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines.iter().all(|line| *line <= WRAP_WIDTH), "{lines:?}");
    }
}
