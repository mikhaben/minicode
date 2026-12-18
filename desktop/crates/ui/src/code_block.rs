use crate::type_scale::TextStep;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    PathBuilder, PathStyle, Pixels, Point, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, StrokeOptions, Styled, Window, canvas, div, point, px,
};
use lyon::tessellation::{LineCap, LineJoin};
use minicode_theme::MOTION;

use crate::a11y::Named;
use crate::locator::{Target, locator};
use crate::motion::CubicBezier;
use crate::screenshot;

pub const COPIED_FOR: Duration = Duration::from_millis(1500);
const PAGES_RETURN_DELAY: Duration = Duration::from_millis(100);
const CHECK_LEAVE_DELAY: Duration = Duration::from_millis(180);
const EASE: CubicBezier = CubicBezier::new(
    MOTION.ease[0],
    MOTION.ease[1],
    MOTION.ease[2],
    MOTION.ease[3],
);
const VIEW_BOX: f32 = 20.;
const STROKE: f32 = 1.6;
const CHECK_DASH: f32 = 16.;
const CHECK: [(f32, f32); 3] = [(4.5, 10.5), (8.2, 14.), (15.5, 6.5)];
const CHECK_CENTER: (f32, f32) = (10., 10.25);
const PAGES_CENTER: (f32, f32) = (10., 10.);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodePath {
    pub path: String,
    pub line: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CopyButtonLook {
    pub top: Pixels,
    pub right: Pixels,
    pub size: Pixels,
    pub radius: Pixels,
    pub glyph: Pixels,
    pub ink: Hsla,
    pub hover_ink: Hsla,
    pub hover_fill: Hsla,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GutterLook {
    pub width: Pixels,
    pub gap: Pixels,
    pub text_size: TextStep,
    pub ink: Hsla,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CodeChrome {
    pub ink: Hsla,
    pub link: Hsla,
    pub header_height: Pixels,
    pub header_padding_left: Pixels,
    pub header_padding_y: Pixels,
    pub label_size: TextStep,
    pub label_weight: FontWeight,
    pub label_line_height: Pixels,
    pub overlay_top: Pixels,
    pub overlay_left: Pixels,
    pub overlay_line_height: Pixels,
    pub path_right: Pixels,
    pub fallback_right: Pixels,
    pub icon_left: Pixels,
    pub icon_size: Pixels,
    pub copy: CopyButtonLook,
    pub gutter: GutterLook,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CopyPhase {
    Copying(Duration),
    Restoring(Duration),
}

impl CopyPhase {
    pub const REST: CopyPhase = CopyPhase::Restoring(Duration::MAX);

    pub fn settled(self) -> bool {
        match self {
            CopyPhase::Copying(elapsed) => elapsed >= MOTION.base.max(MOTION.quick),
            CopyPhase::Restoring(elapsed) => {
                elapsed >= MOTION.base.max(CHECK_LEAVE_DELAY + MOTION.quick)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CopyGlyph {
    pub pages_opacity: f32,
    pub pages_scale: f32,
    pub pages_turn: f32,
    pub check_opacity: f32,
    pub check_scale: f32,
    pub check_turn: f32,
    pub check_drawn: f32,
}

fn eased(elapsed: Duration, delay: Duration, duration: Duration) -> f32 {
    let Some(running) = elapsed.checked_sub(delay) else {
        return 0.;
    };
    EASE.at(running.as_secs_f32() / duration.as_secs_f32())
}

pub fn copy_glyph(phase: CopyPhase) -> CopyGlyph {
    let (pages_opacity, check_opacity, copied) = match phase {
        CopyPhase::Copying(elapsed) => {
            let shown = eased(elapsed, Duration::ZERO, MOTION.quick);
            (
                1. - shown,
                shown,
                eased(elapsed, Duration::ZERO, MOTION.base),
            )
        }
        CopyPhase::Restoring(elapsed) => (
            eased(elapsed, PAGES_RETURN_DELAY, MOTION.quick),
            1. - eased(elapsed, CHECK_LEAVE_DELAY, MOTION.quick),
            1. - eased(elapsed, Duration::ZERO, MOTION.base),
        ),
    };
    CopyGlyph {
        pages_opacity,
        pages_scale: 1. - 0.45 * copied,
        pages_turn: 12. * copied,
        check_opacity,
        check_scale: 0.65 + 0.35 * copied,
        check_turn: -12. * (1. - copied),
        check_drawn: copied,
    }
}

pub fn copied_text(code: &str) -> &str {
    let code = code.strip_suffix('\n').unwrap_or(code);
    code.strip_suffix('\r').unwrap_or(code)
}

pub fn line_numbers(first: u32, lines: usize) -> String {
    (0..lines)
        .map(|offset| (u64::from(first) + offset as u64).to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

fn check_points(drawn: f32) -> Vec<(f32, f32)> {
    let mut left = CHECK_DASH * drawn;
    let mut points = vec![CHECK[0]];
    for pair in CHECK.windows(2) {
        let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
        let length = (x1 - x0).hypot(y1 - y0);
        if left >= length {
            points.push(pair[1]);
            left -= length;
        } else {
            let share = left / length;
            points.push((x0 + (x1 - x0) * share, y0 + (y1 - y0) * share));
            break;
        }
    }
    points
}

fn place(
    builder: &mut PathBuilder,
    center: (f32, f32),
    scale: f32,
    turn: f32,
    bounds: Bounds<Pixels>,
) {
    builder.translate(point(px(-center.0), px(-center.1)));
    builder.scale(scale);
    builder.rotate(turn);
    builder.translate(point(px(center.0), px(center.1)));
    builder.scale(f32::from(bounds.size.width) / VIEW_BOX);
    builder.translate(bounds.origin);
}

fn stroke(bounds: Bounds<Pixels>) -> PathBuilder {
    let width = STROKE * f32::from(bounds.size.width) / VIEW_BOX;
    PathBuilder::stroke(px(width)).with_style(PathStyle::Stroke(
        StrokeOptions::default()
            .with_line_width(width)
            .with_line_cap(LineCap::Round)
            .with_line_join(LineJoin::Round),
    ))
}

fn at(x: f32, y: f32) -> Point<Pixels> {
    point(px(x), px(y))
}

fn paint_glyph(bounds: Bounds<Pixels>, glyph: CopyGlyph, ink: Hsla, window: &mut Window) {
    if glyph.pages_opacity > 0. {
        let mut pages = stroke(bounds);
        let corner = at(2., 2.);
        pages.move_to(at(12., 4.));
        pages.line_to(at(6., 4.));
        pages.arc_to(corner, px(0.), false, false, at(4., 6.));
        pages.line_to(at(4., 12.));
        let round = at(1.5, 1.5);
        pages.move_to(at(8.5, 7.));
        pages.line_to(at(14.5, 7.));
        pages.arc_to(round, px(0.), false, true, at(16., 8.5));
        pages.line_to(at(16., 14.5));
        pages.arc_to(round, px(0.), false, true, at(14.5, 16.));
        pages.line_to(at(8.5, 16.));
        pages.arc_to(round, px(0.), false, true, at(7., 14.5));
        pages.line_to(at(7., 8.5));
        pages.arc_to(round, px(0.), false, true, at(8.5, 7.));
        pages.close();
        place(
            &mut pages,
            PAGES_CENTER,
            glyph.pages_scale,
            glyph.pages_turn,
            bounds,
        );
        if let Ok(path) = pages.build() {
            window.paint_path(path, ink.opacity(glyph.pages_opacity));
        }
    }
    if glyph.check_opacity > 0. && glyph.check_drawn > 0. {
        let mut check = stroke(bounds);
        let points = check_points(glyph.check_drawn);
        check.move_to(at(points[0].0, points[0].1));
        for &(x, y) in &points[1..] {
            check.line_to(at(x, y));
        }
        place(
            &mut check,
            CHECK_CENTER,
            glyph.check_scale,
            glyph.check_turn,
            bounds,
        );
        if let Ok(path) = check.build() {
            window.paint_path(path, ink.opacity(glyph.check_opacity));
        }
    }
}

struct Copied {
    code: String,
    since: Instant,
    until: Instant,
}

#[derive(Default)]
struct CopyState {
    copied: Option<Copied>,
    hovered: bool,
}

impl CopyState {
    fn phase(&self, code: &str, now: Instant) -> CopyPhase {
        match &self.copied {
            Some(copied) if copied.code == code => {
                if now < copied.until {
                    CopyPhase::Copying(now - copied.since)
                } else {
                    CopyPhase::Restoring(now - copied.until)
                }
            }
            _ => CopyPhase::REST,
        }
    }
}

type CopyHandler = Rc<dyn Fn(&str, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub(crate) struct CopyButton {
    id: ElementId,
    code: String,
    look: CopyButtonLook,
    handler: Option<CopyHandler>,
}

impl CopyButton {
    pub(crate) fn new(
        id: ElementId,
        code: String,
        look: CopyButtonLook,
        handler: Option<CopyHandler>,
    ) -> Self {
        Self {
            id,
            code,
            look,
            handler,
        }
    }
}

impl RenderOnce for CopyButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| CopyState::default());
        let phase = state
            .read(cx)
            .phase(&self.code, cx.background_executor().now());
        let still = cx.reduce_motion() || screenshot::capturing(cx);
        let copied = matches!(phase, CopyPhase::Copying(_));
        let pose = if still {
            copy_glyph(if copied {
                CopyPhase::Copying(Duration::MAX)
            } else {
                CopyPhase::REST
            })
        } else {
            if !phase.settled() {
                window.request_animation_frame();
            }
            copy_glyph(phase)
        };
        let look = self.look;
        let ink = if state.read(cx).hovered {
            look.hover_ink
        } else {
            look.ink
        };
        let hover_state = state.clone();
        let click_state = state.clone();
        let code = self.code;
        let handler = self.handler;
        let label: SharedString = if copied { "Copied" } else { "Copy code" }.into();
        let locator = locator(
            cx,
            Target::Press,
            Some(self.id.to_string().into()),
            label.clone(),
        );
        div()
            .id(self.id)
            .debug_selector(move || {
                if copied {
                    "markdown-code-copied".into()
                } else {
                    "markdown-code-copy".into()
                }
            })
            .named(Role::Button, label)
            .children(locator)
            .absolute()
            .top(look.top)
            .right(look.right)
            .size(look.size)
            .flex()
            .items_center()
            .justify_center()
            .rounded(look.radius)
            .cursor_pointer()
            .hover(move |button| button.bg(look.hover_fill))
            .on_hover(move |hovered, _, cx| {
                hover_state.update(cx, |state, cx| {
                    state.hovered = *hovered;
                    cx.notify();
                });
            })
            .on_click(move |_, window, cx| {
                if let Some(handler) = &handler {
                    handler(copied_text(&code), window, cx);
                }
                let now = cx.background_executor().now();
                click_state.update(cx, |state, cx| {
                    let since = match &state.copied {
                        Some(copied) if copied.code == code && now < copied.until => copied.since,
                        _ => now,
                    };
                    state.copied = Some(Copied {
                        code: code.clone(),
                        since,
                        until: now + COPIED_FOR,
                    });
                    cx.notify();
                });
                let restore = click_state.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor().timer(COPIED_FOR).await;
                    restore.update(cx, |_, cx| cx.notify());
                })
                .detach();
            })
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| paint_glyph(bounds, pose, ink, window),
                )
                .size(look.glyph),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{
        CHECK, CHECK_DASH, CopyGlyph, CopyPhase, check_points, copied_text, copy_glyph,
        line_numbers,
    };

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    const REST: CopyGlyph = CopyGlyph {
        pages_opacity: 1.,
        pages_scale: 1.,
        pages_turn: 0.,
        check_opacity: 0.,
        check_scale: 0.65,
        check_turn: -12.,
        check_drawn: 0.,
    };

    const DONE: CopyGlyph = CopyGlyph {
        pages_opacity: 0.,
        pages_scale: 0.55,
        pages_turn: 12.,
        check_opacity: 1.,
        check_scale: 1.,
        check_turn: 0.,
        check_drawn: 1.,
    };

    #[test]
    fn the_glyph_rests_as_pages_and_settles_as_a_drawn_check() {
        assert_eq!(copy_glyph(CopyPhase::REST), REST);
        assert_eq!(copy_glyph(CopyPhase::Copying(Duration::ZERO)), REST);
        assert_eq!(copy_glyph(CopyPhase::Copying(ms(220))), DONE);
        assert_eq!(
            copy_glyph(CopyPhase::Restoring(Duration::ZERO)).check_drawn,
            1.
        );
        assert_eq!(copy_glyph(CopyPhase::Restoring(ms(340))), REST);
    }

    #[test]
    fn copying_swaps_at_once_and_restoring_waits_out_the_css_delays() {
        let copying = copy_glyph(CopyPhase::Copying(ms(80)));
        assert!(copying.pages_opacity < 0.5 && copying.check_opacity > 0.5);
        let early = copy_glyph(CopyPhase::Restoring(ms(99)));
        assert_eq!((early.pages_opacity, early.check_opacity), (0., 1.));
        assert!(early.check_drawn < 0.5);
        let middle = copy_glyph(CopyPhase::Restoring(ms(179)));
        assert!(middle.pages_opacity > 0.);
        assert_eq!(middle.check_opacity, 1.);
        assert!(copy_glyph(CopyPhase::Restoring(ms(181))).check_opacity < 1.);
    }

    #[test]
    fn the_glyph_settles_when_its_longest_transition_ends() {
        assert!(!CopyPhase::Copying(ms(219)).settled());
        assert!(CopyPhase::Copying(ms(220)).settled());
        assert!(!CopyPhase::Restoring(ms(339)).settled());
        assert!(CopyPhase::Restoring(ms(340)).settled());
        assert!(CopyPhase::REST.settled());
    }

    #[test]
    fn the_check_draws_along_its_two_strokes() {
        assert_eq!(check_points(0.), [CHECK[0], CHECK[0]]);
        let first = (CHECK[1].0 - CHECK[0].0).hypot(CHECK[1].1 - CHECK[0].1);
        let corner = check_points(first / CHECK_DASH);
        assert_eq!(corner.len(), 3);
        assert!((corner[2].0 - CHECK[1].0).abs() < 1e-4);
        assert_eq!(check_points(1.), CHECK);
    }

    #[test]
    fn copying_drops_one_trailing_line_break_like_the_desktop() {
        assert_eq!(copied_text("a\n\n"), "a\n");
        assert_eq!(copied_text("a\r\n"), "a");
        assert_eq!(copied_text("a"), "a");
    }

    #[test]
    fn line_numbers_count_from_the_first_line() {
        assert_eq!(line_numbers(98, 3), "98\n99\n100");
        assert_eq!(line_numbers(1, 1), "1");
    }
}
