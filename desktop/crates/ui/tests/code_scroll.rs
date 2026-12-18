use std::rc::Rc;

use gpui::{
    Bounds, Context, IntoElement, Modifiers, MouseButton, ParentElement, Pixels, Point, Render,
    ScrollDelta, ScrollWheelEvent, Styled, TestAppContext, TouchPhase, VisualTestContext, Window,
    div, point, px,
};
use minicode_markdown::Document;
use minicode_theme::{DEFAULT_APPEARANCE, MiniMode, derive_theme, minibot_tokens};
use minicode_ui::field::FieldColors;
use minicode_ui::markdown::{Markdown, MarkdownLook};
use minicode_ui::scrollbar::{GONE_AFTER, TRACK_WIDTH};
use minicode_ui::text_selection::{self, Selection};

const WIDTH: f32 = 480.;

fn wide_line() -> String {
    (0..80).map(|at| format!("w{at:02} ")).collect()
}

struct Host {
    document: Document,
    look: Rc<MarkdownLook>,
    selection: Selection,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().w(px(WIDTH)).child(
            Markdown::new("reply", self.document.blocks().to_vec(), self.look.clone())
                .selectable(self.selection.clone(), "reply"),
        )
    }
}

fn minicode() -> MarkdownLook {
    MarkdownLook::minicode(&derive_theme(&DEFAULT_APPEARANCE), "Menlo")
}

fn minibot() -> MarkdownLook {
    MarkdownLook::minibot(&minibot_tokens(MiniMode::Night))
}

fn mount<'a>(
    text: &str,
    look: MarkdownLook,
    cx: &'a mut TestAppContext,
) -> (Selection, &'a mut VisualTestContext) {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    cx.update(|cx| {
        cx.set_global(FieldColors::minicode(&theme));
        text_selection::bind_keys(cx);
    });
    let (document, look) = (Document::new(text), Rc::new(look));
    let (host, cx) = cx.add_window_view(move |_, cx| Host {
        document,
        look,
        selection: Selection::new(cx),
    });
    cx.run_until_parked();
    let selection = host.read_with(cx, |host, _| host.selection.clone());
    (selection, cx)
}

fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
}

fn swipe(cx: &mut VisualTestContext, at: Point<Pixels>, x: f32, y: f32) {
    cx.simulate_event(ScrollWheelEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(x), px(y))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Started,
    });
    cx.run_until_parked();
}

fn redraw(cx: &mut VisualTestContext) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn track(cx: &mut VisualTestContext) -> Point<Pixels> {
    let scroll = drawn(cx, "markdown-code-scroll");
    point(scroll.right() - px(4.), scroll.bottom() - TRACK_WIDTH / 2.)
}

fn tap(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_down(at, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

fn away(cx: &mut VisualTestContext) {
    cx.simulate_mouse_move(point(px(WIDTH + 40.), px(4.)), None, Modifiers::none());
    redraw(cx);
}

mod ui {
    mod code_scroll {
        use super::super::*;

        #[gpui::test]
        fn a_wide_fence_scrolls_sideways_to_its_end_with_its_chrome_pinned(
            cx: &mut TestAppContext,
        ) {
            let (_, cx) = mount(&format!("```sh\n{}\n```\n", wide_line()), minicode(), cx);
            let lines = drawn(cx, "markdown-code-lines");
            let scroll = drawn(cx, "markdown-code-scroll");
            let pinned = [
                "markdown-code-header",
                "markdown-code-copy",
                "markdown-code-gutter",
            ]
            .map(|selector| (selector, drawn(cx, selector)));
            assert_eq!(
                scroll.left(),
                drawn(cx, "markdown-code-gutter").right() + px(8.)
            );
            swipe(cx, scroll.center(), 0., -60.);
            assert_eq!(
                drawn(cx, "markdown-code-lines"),
                lines,
                "a vertical swipe leaves the code"
            );
            swipe(cx, scroll.center(), -50., 0.);
            assert_eq!(
                drawn(cx, "markdown-code-lines").left(),
                lines.left() - px(50.)
            );
            for (selector, before) in pinned {
                assert_eq!(drawn(cx, selector), before, "{selector} stays put");
            }
            swipe(cx, scroll.center(), -100_000., 0.);
            assert_eq!(
                drawn(cx, "markdown-code-lines").right(),
                scroll.right(),
                "the scroll ends where the line and its padding end"
            );
        }

        #[gpui::test]
        fn a_minibot_fence_scrolls_sideways_under_its_copy_pill(cx: &mut TestAppContext) {
            let (_, cx) = mount(&format!("```sh\n{}\n```\n", wide_line()), minibot(), cx);
            let lines = drawn(cx, "markdown-code-lines");
            let pill = drawn(cx, "markdown-copy");
            let scroll = drawn(cx, "markdown-code-scroll");
            swipe(cx, scroll.center(), -50., 0.);
            assert_eq!(
                drawn(cx, "markdown-code-lines").left(),
                lines.left() - px(50.)
            );
            assert_eq!(drawn(cx, "markdown-copy"), pill);
        }

        #[gpui::test]
        fn its_bar_shows_on_hover_of_its_track_pages_and_fades_after_a_scroll(
            cx: &mut TestAppContext,
        ) {
            let (_, cx) = mount(&format!("```sh\n{}\n```\n", wide_line()), minicode(), cx);
            let lines = drawn(cx, "markdown-code-lines");
            let scroll = drawn(cx, "markdown-code-scroll");
            let at = track(cx);
            tap(cx, at);
            assert_eq!(
                drawn(cx, "markdown-code-lines"),
                lines,
                "a hidden track takes no click"
            );
            cx.simulate_mouse_move(at, None, Modifiers::none());
            redraw(cx);
            tap(cx, at);
            assert_eq!(
                drawn(cx, "markdown-code-lines").left(),
                lines.left() - scroll.size.width,
                "hovering shows the track, whose click pages one block width"
            );
            away(cx);
            cx.executor().advance_clock(GONE_AFTER);
            redraw(cx);
            let paged = drawn(cx, "markdown-code-lines");
            tap(cx, at);
            assert_eq!(
                drawn(cx, "markdown-code-lines"),
                paged,
                "a faded track lets the click through"
            );
            swipe(cx, scroll.center(), 30., 0.);
            tap(cx, at);
            assert_eq!(
                drawn(cx, "markdown-code-lines").left(),
                paged.left() + px(30.) - scroll.size.width,
                "a scroll shows the track again"
            );
        }

        #[gpui::test]
        fn a_fence_that_fits_neither_scrolls_nor_shows_a_track(cx: &mut TestAppContext) {
            for look in [minicode(), minibot()] {
                let (_, cx) = mount("```sh\nls\n```\n", look, cx);
                let lines = drawn(cx, "markdown-code-lines");
                let scroll = drawn(cx, "markdown-code-scroll");
                swipe(cx, scroll.center(), -50., 0.);
                let at = track(cx);
                cx.simulate_mouse_move(at, None, Modifiers::none());
                redraw(cx);
                tap(cx, at);
                assert_eq!(drawn(cx, "markdown-code-lines"), lines);
            }
        }

        #[gpui::test]
        fn a_selection_in_a_scrolled_fence_takes_the_characters_under_the_pointer(
            cx: &mut TestAppContext,
        ) {
            let line = wide_line();
            let (selection, cx) = mount(&format!("```sh\n{line}\n```\n"), minicode(), cx);
            let scroll = drawn(cx, "markdown-code-scroll");
            swipe(cx, scroll.center(), -400., 0.);
            let lines = drawn(cx, "markdown-code-lines");
            let cell = (lines.size.width - px(8.)) / line.len() as f32;
            let y = scroll.center().y;
            let from = point(scroll.left() + cell * 4.5, y);
            let to = point(scroll.left() + cell * 12.5, y);
            cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
            cx.simulate_mouse_move(to, Some(MouseButton::Left), Modifiers::none());
            cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
            cx.run_until_parked();
            let first = ((from.x - lines.left()) / cell).round() as usize;
            let chosen = selection.text().expect("a selection");
            assert!(first > 40, "the pointer sits past the scrolled-away start");
            assert!(
                chosen.len() >= 6 && line[first..].starts_with(&chosen),
                "{chosen:?} starts at character {first}"
            );
        }
    }
}
