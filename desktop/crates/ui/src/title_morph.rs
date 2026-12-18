use std::f32::consts::PI;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, Element, ElementId, GlobalElementId, Hsla, InspectorElementId, IntoElement,
    LayoutId, PathBuilder, Pixels, Point, ShapedLine, SharedString, Style, TextStyle, TruncateFrom,
    Window, point, px, relative,
};

use crate::motion::{self, CubicBezier};
use crate::transition::mix;

pub const SWEEP: Duration = Duration::from_millis(900);
pub const SPARKLE_LIFE: Duration = Duration::from_millis(650);
pub const LASTS: Duration = SWEEP.saturating_add(SPARKLE_LIFE);
const EDGE: f32 = 16.;
const SWEEP_EASE: CubicBezier = CubicBezier::new(0.65, 0., 0.35, 1.);
const GLOW_TRAIL: f32 = 48.;
const GLOW: f32 = 0.85;
const SPARKLE_SPACING: f32 = 7.;
const SPARKLE_RADIUS: (f32, f32) = (2.4, 4.6);
const SPARKLE_RISE: (f32, f32) = (4., 10.);
const SPARKLE_DRIFT: (f32, f32) = (1., 7.);
const SPARKLE_WAIST: f32 = 0.18;
const INK_SPARKLE_SHARE: f32 = 0.3;
const REACH_STEPS: u32 = 16;
const ELLIPSIS: &str = "…";

#[derive(Clone)]
struct Shown {
    title: SharedString,
    from: Option<SharedString>,
    start: Instant,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Morphing {
    pub from: SharedString,
    pub to: SharedString,
    pub elapsed: Duration,
}

pub fn track(
    id: impl Into<ElementId>,
    title: &SharedString,
    window: &mut Window,
    cx: &mut App,
) -> Option<Morphing> {
    let now = cx.background_executor().now();
    let state = window.use_keyed_state(id.into(), cx, |_, _| Shown {
        title: title.clone(),
        from: None,
        start: now,
    });
    let shown = state.read(cx).clone();
    let still = motion::still(cx).is_some();
    let from = if shown.title != *title {
        let from = (!still).then(|| shown.title.clone());
        state.update(cx, |stored, _| {
            *stored = Shown {
                title: title.clone(),
                from: from.clone(),
                start: now,
            }
        });
        from
    } else {
        shown.from.clone()
    }?;
    let elapsed = now.saturating_duration_since(state.read(cx).start);
    if still || elapsed >= LASTS {
        state.update(cx, |stored, _| stored.from = None);
        return None;
    }
    window.request_animation_frame();
    Some(Morphing {
        from,
        to: title.clone(),
        elapsed,
    })
}

pub fn morph(morphing: Morphing, accent: Hsla) -> Morph {
    Morph { morphing, accent }
}

pub struct Morph {
    morphing: Morphing,
    accent: Hsla,
}

pub struct Lines {
    from: ShapedLine,
    to: ShapedLine,
    style: TextStyle,
    line_height: Pixels,
}

impl IntoElement for Morph {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Morph {
    type RequestLayoutState = (TextStyle, Pixels);
    type PrepaintState = Lines;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let style = window.text_style();
        let line_height = style.line_height_in_pixels(window.rem_size());
        let mut layout = Style::default();
        layout.size.width = relative(1.).into();
        layout.size.height = line_height.into();
        (window.request_layout(layout, [], cx), (style, line_height))
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (style, line_height): &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Lines {
        let shape = |text: &SharedString, window: &mut Window, cx: &mut App| {
            fitted(text.clone(), style, bounds.size.width, window, cx)
        };
        Lines {
            from: shape(&self.morphing.from, window, cx),
            to: shape(&self.morphing.to, window, cx),
            style: style.clone(),
            line_height: *line_height,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        lines: &mut Lines,
        window: &mut Window,
        _: &mut App,
    ) {
        let ink = lines.style.color;
        let travel = f32::from(lines.from.width.max(lines.to.width).min(bounds.size.width));
        let edge = edge_at(self.morphing.elapsed, travel);
        let settle = 1.
            - (self.morphing.elapsed.saturating_sub(SWEEP).as_secs_f32()
                / SPARKLE_LIFE.as_secs_f32())
            .min(1.);
        paint_line(&lines.to, bounds.origin, lines.line_height, window, |x| {
            let shown = ((edge - x) / EDGE).clamp(0., 1.);
            let glow = (1. - (edge - x) / GLOW_TRAIL).clamp(0., 1.) * GLOW * settle;
            fade(mix(ink, self.accent, glow), shown)
        });
        paint_line(&lines.from, bounds.origin, lines.line_height, window, |x| {
            fade(ink, ((x - edge) / EDGE + 0.5).clamp(0., 1.))
        });
        let count = (travel / SPARKLE_SPACING).ceil().max(1.) as u32;
        for index in 0..count {
            let spark = Sparkle::nth(index, count, travel);
            if let Some((centre, radius, alpha)) =
                spark.at(self.morphing.elapsed, lines.line_height)
            {
                let tint = if spark.inked { ink } else { self.accent };
                paint_sparkle(bounds.origin + centre, radius, fade(tint, alpha), window);
            }
        }
    }
}

fn fitted(
    text: SharedString,
    style: &TextStyle,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> ShapedLine {
    let font_size = style.font_size.to_pixels(window.rem_size());
    let runs = [style.to_run(text.len())];
    let line = window
        .text_system()
        .shape_line(text.clone(), font_size, &runs, None);
    if line.width <= width {
        return line;
    }
    let mut wrapper = cx.text_system().line_wrapper(style.font(), font_size);
    let (cut, cut_runs) = wrapper.truncate_line(text, width, ELLIPSIS, &runs, TruncateFrom::End);
    window
        .text_system()
        .shape_line(cut, font_size, &cut_runs, None)
}

fn edge_at(elapsed: Duration, travel: f32) -> f32 {
    let sweep = (elapsed.as_secs_f32() / SWEEP.as_secs_f32()).min(1.);
    -EDGE + (travel + EDGE * 2.) * SWEEP_EASE.at(sweep)
}

fn reached(x: f32, travel: f32) -> Duration {
    let (mut early, mut late) = (Duration::ZERO, SWEEP);
    for _ in 0..REACH_STEPS {
        let middle = (early + late) / 2;
        if edge_at(middle, travel) < x {
            early = middle;
        } else {
            late = middle;
        }
    }
    late
}

fn fade(color: Hsla, share: f32) -> Hsla {
    Hsla {
        a: color.a * share,
        ..color
    }
}

fn paint_line(
    line: &ShapedLine,
    origin: Point<Pixels>,
    line_height: Pixels,
    window: &mut Window,
    color_at: impl Fn(f32) -> Hsla,
) {
    let baseline = (line_height - line.ascent - line.descent) / 2. + line.ascent;
    for run in &line.runs {
        for glyph in &run.glyphs {
            let color = color_at(f32::from(glyph.position.x + line.font_size * 0.25));
            if color.a <= 0. {
                continue;
            }
            let at = origin + point(glyph.position.x, baseline + glyph.position.y);
            let _painted = if glyph.is_emoji {
                window.paint_emoji(at, run.font_id, glyph.id, line.font_size)
            } else {
                window.paint_glyph(at, run.font_id, glyph.id, line.font_size, color)
            };
        }
    }
}

struct Sparkle {
    born: Duration,
    rise: f32,
    drift: f32,
    height: f32,
    radius: f32,
    inked: bool,
    travel: f32,
}

impl Sparkle {
    fn nth(index: u32, count: u32, travel: f32) -> Sparkle {
        let roll = |salt: u64| unit((u64::from(index) << 8) | salt);
        let between = |(low, high): (f32, f32), salt: u64| low + (high - low) * roll(salt);
        Sparkle {
            born: reached(
                travel * ((index as f32 + roll(1)) / count as f32).min(1.),
                travel,
            ),
            rise: between(SPARKLE_RISE, 2),
            drift: between(SPARKLE_DRIFT, 3),
            height: roll(4),
            radius: between(SPARKLE_RADIUS, 5),
            inked: roll(6) < INK_SPARKLE_SHARE,
            travel,
        }
    }

    fn at(&self, elapsed: Duration, line_height: Pixels) -> Option<(Point<Pixels>, Pixels, f32)> {
        let age = elapsed.checked_sub(self.born)?.as_secs_f32() / SPARKLE_LIFE.as_secs_f32();
        if age >= 1. {
            return None;
        }
        let moved = 1. - (1. - age).powi(3);
        let x = edge_at(self.born, self.travel).max(0.) + self.drift * moved;
        let y = f32::from(line_height) * (0.2 + 0.6 * self.height) - self.rise * moved;
        Some((
            point(px(x), px(y)),
            px(self.radius * (PI * age).sin()),
            1. - age * age,
        ))
    }
}

fn unit(seed: u64) -> f32 {
    let mut mixed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    mixed ^= mixed >> 31;
    (mixed >> 40) as f32 / (1u64 << 24) as f32
}

fn paint_sparkle(centre: Point<Pixels>, radius: Pixels, color: Hsla, window: &mut Window) {
    if radius <= px(0.2) || color.a <= 0. {
        return;
    }
    let waist = radius * SPARKLE_WAIST;
    let tip = |dx: f32, dy: f32| centre + point(radius * dx, radius * dy);
    let bend = |dx: f32, dy: f32| centre + point(waist * dx, waist * dy);
    let mut star = PathBuilder::fill();
    star.move_to(tip(0., -1.));
    star.curve_to(tip(1., 0.), bend(1., -1.));
    star.curve_to(tip(0., 1.), bend(1., 1.));
    star.curve_to(tip(-1., 0.), bend(-1., 1.));
    star.curve_to(tip(0., -1.), bend(-1., -1.));
    star.close();
    if let Ok(path) = star.build() {
        window.paint_path(path, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sparkle_is_born_during_the_sweep_and_gone_when_the_morph_ends() {
        let count = 24;
        for index in 0..count {
            let spark = Sparkle::nth(index, count, 200.);
            assert!(
                spark.born <= SWEEP,
                "sparkle {index} is born after the sweep"
            );
            assert!(
                spark.at(LASTS, px(18.)).is_none(),
                "sparkle {index} still shows when the morph ends"
            );
        }
    }

    #[test]
    fn the_edge_starts_before_the_title_and_ends_past_it() {
        assert!(edge_at(Duration::ZERO, 120.) + EDGE <= 0.);
        assert!(edge_at(SWEEP, 120.) - EDGE >= 120.);
    }
}
