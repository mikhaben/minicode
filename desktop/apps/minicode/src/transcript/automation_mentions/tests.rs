use std::cell::RefCell;
use std::rc::Rc;

use gpui::{Context, Render, TestAppContext, TextLayout, div};

use super::*;

const WRAPPED: &str = "Please run the checks again and then ask [@@Nightly triage](automation:nightly) to file the result";
const LINE_EDGES: &str = "[@@Nightly triage](automation:nightly) starts this line\nand this one ends with [@@Build watch](automation:build)";
const CLAMPED: &str = "Please run the checks again and then ask [@@Nightly triage](automation:nightly) to file the result in the release notes";

struct Laid {
    mentioned: Mentioned,
    width: f32,
    clamp: bool,
    layout: Rc<RefCell<Option<TextLayout>>>,
}

impl Render for Laid {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let styled = StyledText::new(self.mentioned.display.clone())
            .with_gaps(mention_gaps(&self.mentioned));
        *self.layout.borrow_mut() = Some(styled.layout().clone());
        let body = div().w(px(self.width)).text_size(px(14.)).child(styled);
        if self.clamp {
            body.line_clamp(1).text_ellipsis()
        } else {
            body
        }
    }
}

fn marks(cx: &mut TestAppContext, text: &str, width: f32, clamp: bool) -> Vec<MarkAndName> {
    let mentioned = mentioned(text).expect("the text carries a mention");
    let layout = Rc::new(RefCell::new(None));
    let held = layout.clone();
    let starts: Vec<usize> = mentioned
        .mentions
        .iter()
        .map(|(range, _)| range.start)
        .collect();
    let display = mentioned.display.clone();
    let (_, cx) = cx.add_window_view(move |_, _| Laid {
        mentioned,
        width,
        clamp,
        layout: held,
    });
    cx.run_until_parked();
    let layout = layout.borrow().clone().expect("the text was laid out");
    starts
        .into_iter()
        .map(|at| MarkAndName {
            mark: mark_origin_unless_truncated(&layout, &display, at),
            name: layout.position_for_index(at),
            left: layout.bounds().left(),
            top: layout.bounds().top(),
        })
        .collect()
}

#[derive(Debug)]
struct MarkAndName {
    mark: Option<Point<Pixels>>,
    name: Option<Point<Pixels>>,
    left: Pixels,
    top: Pixels,
}

impl MarkAndName {
    fn sits_right_before_its_name(&self) {
        let mark = self.mark.expect("an untruncated mention keeps its mark");
        let name = self.name.expect("the name is laid out");
        assert_eq!(mark.y, name.y, "the mark shares its name's row");
        assert_eq!(
            mark.x + px(ICON + ICON_GAP),
            name.x,
            "the mark ends one gap before its name"
        );
        assert!(
            mark.x >= self.left,
            "the mark stays inside its row, not before the text's left edge: {self:?}"
        );
    }
}

#[gpui::test]
fn a_mention_wrapped_below_the_first_row_keeps_its_mark_right_before_its_name(
    cx: &mut TestAppContext,
) {
    let [mention] = marks(cx, WRAPPED, 260., false)
        .try_into()
        .expect("one mention");
    let name = mention.name.expect("the name is laid out");
    assert!(
        name.y > mention.top,
        "the fixture wraps the mention below the first row"
    );
    mention.sits_right_before_its_name();
}

#[gpui::test]
fn a_mention_first_or_last_on_its_line_keeps_its_mark_before_its_name(cx: &mut TestAppContext) {
    let shown = marks(cx, LINE_EDGES, 600., false);
    assert_eq!(shown.len(), 2);
    assert_eq!(
        shown[0].mark.expect("a mark").x,
        shown[0].left,
        "the first word's mark opens the line"
    );
    for mention in &shown {
        mention.sits_right_before_its_name();
    }
}

#[gpui::test]
fn a_clamped_bubble_that_cuts_its_text_draws_no_mark(cx: &mut TestAppContext) {
    let shown = marks(cx, CLAMPED, 200., true);
    assert!(
        shown.iter().all(|mention| mention.mark.is_none()),
        "truncated text loses its gaps, so a mark there would cover other text: {shown:?}"
    );
}
