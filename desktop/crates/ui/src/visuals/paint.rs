use std::f32::consts::{FRAC_PI_2, PI, TAU};

use gpui::{
    App, Bounds, FontWeight, Hsla, PathBuilder, PathStyle, Pixels, Point, SharedString,
    StrokeOptions, TextAlign, Window, fill, point, px, size,
};
use lyon::tessellation::{LineCap, LineJoin};

use crate::text::tabular_nums;
use crate::type_scale::TextStep;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    Start,
    Middle,
    End,
}

pub struct Label<'a> {
    pub text: &'a str,
    pub step: TextStep,
    pub color: Hsla,
    pub weight: FontWeight,
    pub anchor: Anchor,
}

fn shaped_text(
    text: &str,
    step: TextStep,
    color: Hsla,
    weight: FontWeight,
    window: &mut Window,
) -> gpui::ShapedLine {
    let mut style = window.text_style();
    style.color = color;
    style.font_weight = weight;
    style.font_features = tabular_nums();
    let text = SharedString::from(text.to_owned());
    let runs = [style.to_run(text.len())];
    window
        .text_system()
        .shape_line(text, step.px(), &runs, None)
}

pub fn measure_text(text: &str, step: TextStep, window: &mut Window) -> Pixels {
    if text.is_empty() {
        return px(0.);
    }
    shaped_text(
        text,
        step,
        gpui::transparent_black(),
        FontWeight::NORMAL,
        window,
    )
    .width
}

fn fit_line(label: &Label, max_width: Pixels, window: &mut Window) -> Option<gpui::ShapedLine> {
    if label.text.is_empty() || max_width <= px(0.) {
        return None;
    }
    let full = shaped_text(label.text, label.step, label.color, label.weight, window);
    if full.width <= max_width {
        return Some(full);
    }
    let ellipsis = shaped_text("\u{2026}", label.step, label.color, label.weight, window);
    if ellipsis.width > max_width {
        return None;
    }
    let room = max_width - ellipsis.width;
    let mut end = full.closest_index_for_x(room).min(label.text.len());
    while end > 0 && !label.text.is_char_boundary(end) {
        end -= 1;
    }
    loop {
        let candidate = format!("{}\u{2026}", label.text[..end].trim_end());
        let line = shaped_text(&candidate, label.step, label.color, label.weight, window);
        if line.width <= max_width || end == 0 {
            return (line.width <= max_width).then_some(line);
        }
        end = label.text[..end]
            .char_indices()
            .next_back()
            .map_or(0, |(index, _)| index);
    }
}

pub fn text_fitted(
    label: Label,
    baseline: Point<Pixels>,
    max_width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> Option<Bounds<Pixels>> {
    let line = fit_line(&label, max_width, window)?;
    let x = match label.anchor {
        Anchor::Start => baseline.x,
        Anchor::Middle => baseline.x - line.width / 2.,
        Anchor::End => baseline.x - line.width,
    };
    let height = label.step.px() * 1.2;
    let top = baseline.y - label.step.px() * 0.85;
    let _ = line.paint(point(x, top), height, TextAlign::Left, None, window, cx);
    Some(Bounds::new(point(x, top), size(line.width, height)))
}

pub fn text_pill(
    label: Label,
    baseline: Point<Pixels>,
    max_width: Pixels,
    background: Hsla,
    window: &mut Window,
    cx: &mut App,
) {
    let pad = px(4.);
    let Some(line) = fit_line(&label, (max_width - pad * 2.).max(px(0.)), window) else {
        return;
    };
    let x = match label.anchor {
        Anchor::Start => baseline.x,
        Anchor::Middle => baseline.x - line.width / 2.,
        Anchor::End => baseline.x - line.width,
    };
    let height = label.step.px() * 1.2;
    let top = baseline.y - label.step.px() * 0.85;
    let pill = Bounds::new(
        point(x - pad, top - px(1.)),
        size(line.width + pad * 2., height + px(2.)),
    );
    window.paint_quad(fill(pill, background).corner_radii(pad));
    let _ = line.paint(point(x, top), height, TextAlign::Left, None, window, cx);
}

fn finite_point(at: Point<Pixels>) -> bool {
    f32::from(at.x).is_finite() && f32::from(at.y).is_finite()
}

pub fn rule(from: Point<Pixels>, to: Point<Pixels>, color: Hsla, window: &mut Window) {
    if !finite_point(from) || !finite_point(to) {
        return;
    }
    let horizontal = (to.y - from.y).abs() < px(0.5);
    let bounds = if horizontal {
        Bounds::new(
            point(from.x.min(to.x), from.y.floor()),
            size((to.x - from.x).abs(), px(1.)),
        )
    } else {
        Bounds::new(
            point(from.x.floor(), from.y.min(to.y)),
            size(px(1.), (to.y - from.y).abs()),
        )
    };
    window.paint_quad(fill(bounds, color));
}

pub fn bar(bounds: Bounds<Pixels>, radius: f32, color: Hsla, window: &mut Window) {
    let (x, y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() || h <= 0. || w <= 0. {
        return;
    }
    let r = radius.min(h).min(w / 2.).max(0.);
    let at = |x: f32, y: f32| point(px(x), px(y));
    let mut path = PathBuilder::fill();
    path.move_to(at(x, y + h));
    path.line_to(at(x, y + r));
    path.curve_to(at(x + r, y), at(x, y));
    path.line_to(at(x + w - r, y));
    path.curve_to(at(x + w, y + r), at(x + w, y));
    path.line_to(at(x + w, y + h));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

pub fn dot(center: Point<Pixels>, radius: f32, color: Hsla, window: &mut Window) {
    if !finite_point(center) || !radius.is_finite() || radius <= 0. {
        return;
    }
    let r = px(radius);
    window.paint_quad(
        fill(
            Bounds::new(center - point(r, r), size(r * 2., r * 2.)),
            color,
        )
        .corner_radii(r),
    );
}

pub fn ringed_dot(center: Point<Pixels>, color: Hsla, ring: Hsla, window: &mut Window) {
    dot(center, 5., ring, window);
    dot(center, 3., color, window);
}

fn round_stroke(width: f32) -> PathBuilder {
    PathBuilder::stroke(px(width)).with_style(PathStyle::Stroke(
        StrokeOptions::default()
            .with_line_width(width)
            .with_line_cap(LineCap::Round)
            .with_line_join(LineJoin::Round),
    ))
}

pub fn polyline(points: &[Point<Pixels>], width: f32, color: Hsla, window: &mut Window) {
    if points.len() < 2 || !points.iter().all(|at| finite_point(*at)) {
        return;
    }
    let Some((first, rest)) = points.split_first() else {
        return;
    };
    let mut path = round_stroke(width);
    path.move_to(*first);
    for at in rest {
        path.line_to(*at);
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

pub fn area(points: &[Point<Pixels>], base: Pixels, color: Hsla, window: &mut Window) {
    if points.len() < 2
        || !f32::from(base).is_finite()
        || !points.iter().all(|at| finite_point(*at))
    {
        return;
    }
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return;
    };
    let mut path = PathBuilder::fill();
    path.move_to(point(first.x, base));
    for at in points {
        path.line_to(*at);
    }
    path.line_to(point(last.x, base));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

pub struct Ring {
    pub center: Point<Pixels>,
    pub outer: f32,
    pub inner: f32,
}

pub fn slice(ring: &Ring, start: f32, sweep: f32, gap: bool, color: Hsla, window: &mut Window) {
    if !finite_point(ring.center)
        || !start.is_finite()
        || !sweep.is_finite()
        || sweep <= 0.
        || ring.outer <= 0.
        || ring.inner <= 0.
    {
        return;
    }
    let at = |radius: f32, angle: f32| {
        ring.center + point(px(radius * angle.cos()), px(radius * angle.sin()))
    };
    let (outer_gap, inner_gap) = if gap {
        (2. / ring.outer, 2. / ring.inner)
    } else {
        (0., 0.)
    };
    let (a0, a1) = (start + outer_gap / 2., start + sweep - outer_gap / 2.);
    let (b0, b1) = (start + inner_gap / 2., start + sweep - inner_gap / 2.);
    if a1 <= a0 || b1 <= b0 {
        return;
    }
    let mut path = PathBuilder::fill();
    let outer = point(px(ring.outer), px(ring.outer));
    let inner = point(px(ring.inner), px(ring.inner));
    let halves = if sweep >= TAU - 1e-3 { 2 } else { 1 };
    path.move_to(at(ring.outer, a0));
    for half in 1..=halves {
        let to = a0 + (a1 - a0) * half as f32 / halves as f32;
        path.arc_to(
            outer,
            px(0.),
            (a1 - a0) / halves as f32 > PI,
            true,
            at(ring.outer, to),
        );
    }
    path.line_to(at(ring.inner, b1));
    for half in (0..halves).rev() {
        let to = b0 + (b1 - b0) * half as f32 / halves as f32;
        path.arc_to(
            inner,
            px(0.),
            (b1 - b0) / halves as f32 > PI,
            false,
            at(ring.inner, to),
        );
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

pub const DONUT_START: f32 = -FRAC_PI_2;
