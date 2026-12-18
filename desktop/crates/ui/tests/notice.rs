use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    Context, InteractiveElement, IntoElement, Modifiers, ParentElement, Render, Styled,
    TestAppContext, VisualTestContext, Window, div, point, px,
};
use minicode_theme::{DEFAULT_APPEARANCE, Theme, derive_theme};
use minicode_ui::notice::{
    ENTRANCE, ENTRANCE_EASE, ENTRANCE_TRAVEL, NOTICE_TOP, NoticeRow, NoticeShell, NoticeStack,
    NoticeTone, STACK_WIDTH,
};
use minicode_ui::{HugeIcon, Icon, IconButton};

struct Host {
    dismissed: Rc<Cell<u32>>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *minicode_ui::theme(cx);
        let dismissed = self.dismissed.clone();
        div()
            .size_full()
            .child(
                div()
                    .debug_selector(|| "close".into())
                    .absolute()
                    .left(px(20.))
                    .top(px(20.))
                    .child(IconButton::new(
                        "close",
                        HugeIcon::X,
                        px(14.),
                        "Close panel",
                    )),
            )
            .child(
                NoticeStack::new().child(
                    NoticeShell::new("approval", "Approval needed", "Run the tests?")
                        .tone(NoticeTone::Warn)
                        .on_dismiss("Dismiss", false, move |_, _, _| {
                            dismissed.set(dismissed.get() + 1)
                        })
                        .child(
                            NoticeRow::new(
                                "row",
                                Icon::new(HugeIcon::Terminal, px(14.), theme.text_tertiary),
                                "pnpm test",
                            )
                            .child(div().debug_selector(|| "row-end".into()).child("now")),
                        ),
                ),
            )
    }
}

fn open(cx: &mut TestAppContext) -> (Rc<Cell<u32>>, Theme, &mut VisualTestContext) {
    open_moving(cx, false)
}

fn open_moving(
    cx: &mut TestAppContext,
    moving: bool,
) -> (Rc<Cell<u32>>, Theme, &mut VisualTestContext) {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    cx.update(|cx| {
        cx.set_global(theme);
        cx.set_reduce_motion(!moving);
    });
    let dismissed = Rc::new(Cell::new(0));
    let log = dismissed.clone();
    let (_, cx) = cx.add_window_view(move |_, _| Host { dismissed: log });
    cx.run_until_parked();
    (dismissed, theme, cx)
}

mod ui {
    mod notice {
        use super::super::*;

        #[gpui::test]
        fn the_stack_sits_at_the_top_right_and_dismiss_reports_a_click(cx: &mut TestAppContext) {
            let (dismissed, _, cx) = open(cx);
            let viewport = cx.update(|window, _| window.viewport_size());
            let dismiss = cx
                .debug_bounds("approval-dismiss")
                .expect("dismiss is drawn");
            let stack_right = viewport.width - px(12.);
            assert!(
                dismiss.right() <= stack_right && dismiss.right() > stack_right - px(20.),
                "{dismiss:?} ends near the stack's right edge {stack_right:?}"
            );
            assert!(dismiss.top() > NOTICE_TOP && dismiss.top() < NOTICE_TOP + px(20.));
            let end = cx.debug_bounds("row-end").expect("the row's end is drawn");
            assert!(end.left() > viewport.width - px(12.) - STACK_WIDTH);
            cx.simulate_click(dismiss.center(), Modifiers::none());
            assert_eq!(dismissed.get(), 1);
        }

        #[gpui::test]
        fn an_icon_button_shows_its_label_as_a_tooltip_after_the_hover_delay(
            cx: &mut TestAppContext,
        ) {
            let (_, theme, cx) = open(cx);
            let has_tooltip = |cx: &mut VisualTestContext| {
                cx.update(|window, _| {
                    window
                        .painted_quads()
                        .iter()
                        .any(|quad| quad.background.as_solid() == Some(theme.surface_raise))
                })
            };
            let close = cx.debug_bounds("close").expect("close is drawn");
            cx.simulate_mouse_move(point(px(300.), px(300.)), None, Modifiers::none());
            cx.simulate_mouse_move(close.center(), None, Modifiers::none());
            cx.run_until_parked();
            assert!(!has_tooltip(cx));
            cx.executor()
                .advance_clock(std::time::Duration::from_millis(600));
            cx.run_until_parked();
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            assert!(has_tooltip(cx));
        }

        #[gpui::test]
        fn a_notice_drops_in_on_its_entrance_curve_every_frame(cx: &mut TestAppContext) {
            let (_, _, cx) = open_moving(cx, true);
            let top = |cx: &mut VisualTestContext| {
                f32::from(cx.debug_bounds("row-end").expect("the row").top())
            };
            let start = top(cx);
            let frame = std::time::Duration::from_micros(16_667);
            let mut tops = Vec::new();
            let mut elapsed = std::time::Duration::ZERO;
            while elapsed < ENTRANCE {
                elapsed += frame;
                cx.executor().advance_clock(frame);
                assert!(cx.update(|window, cx| window.simulate_next_frame(cx)) > 0);
                cx.run_until_parked();
                tops.push((elapsed, top(cx)));
            }
            let rest = top(cx);
            assert!(
                (rest - start - f32::from(ENTRANCE_TRAVEL)).abs() < 0.5,
                "start {start}, rest {rest}"
            );
            for (at, got) in tops {
                let want = start
                    + f32::from(ENTRANCE_TRAVEL)
                        * ENTRANCE_EASE.at(at.as_secs_f32() / ENTRANCE.as_secs_f32());
                assert!((got - want).abs() <= 0.5, "at {at:?}: {got}, CSS {want}");
            }
            assert_eq!(cx.update(|window, cx| window.simulate_next_frame(cx)), 0);
        }
    }
}
