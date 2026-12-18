use gpui::{
    AnyElement, Bounds, ContentMask, FontWeight, Hsla, IntoElement, ParentElement, Pixels, Styled,
    Window, canvas, div, point, px, size,
};
use minicode_protocol::visuals::{ChartBlock, ChartType, ReferenceLine, VisualColor};
use minicode_theme::{VisualHue, VisualInk, series_hues, short_number};

use super::CHART_HEIGHT;
use super::frame::{self, finite_non_neg};
use super::paint::{self, Anchor, Label};
use super::scale::{Scale, label_every, nice_scale};
use crate::type_scale::{PX_11, PX_11_5};

const LEFT: f32 = 40.;
const TOP: f32 = 14.;
const BOTTOM: f32 = 26.;
const LINE_RIGHT: f32 = 10.;
const REFERENCE_ROOM: f32 = 92.;
const BAR_MAX: f32 = 24.;
const GROUPED_MAX: f32 = 18.;
const MARK_GAP: f32 = 2.;
const BAR_RADIUS: f32 = 4.;
const LABEL_ROOM: f32 = 56.;
const END_LABEL_ROOM: f32 = LABEL_ROOM * 1.5;
const AREA_OPACITY: f32 = 0.12;

pub fn hue_of(color: Option<VisualColor>) -> Option<VisualHue> {
    match color? {
        VisualColor::Accent => Some(VisualHue::Accent),
        VisualColor::Blue => Some(VisualHue::Blue),
        VisualColor::Violet => Some(VisualHue::Violet),
        VisualColor::Pink => Some(VisualHue::Pink),
        VisualColor::Red => Some(VisualHue::Red),
        VisualColor::Amber => Some(VisualHue::Amber),
        VisualColor::Green => Some(VisualHue::Green),
        VisualColor::Unknown => None,
    }
}

pub fn series_colors(chart: &ChartBlock, ink: &VisualInk) -> Vec<Hsla> {
    let picked = chart
        .series
        .iter()
        .map(|series| hue_of(series.color))
        .collect::<Vec<_>>();
    series_hues(&picked)
        .into_iter()
        .map(|hue| ink.hue(hue))
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    Bars { stacked: bool },
    Line { area: bool },
}

#[derive(Clone)]
struct Shown {
    values: Vec<f64>,
    color: Hsla,
}

#[derive(Clone)]
struct Plot {
    shape: Shape,
    labels: Vec<String>,
    series: Vec<Shown>,
    scale: Scale,
    reference: Option<(f64, String)>,
    ink: VisualInk,
}

#[derive(Clone, Copy)]
struct PlotLayout {
    left: f32,
    right: f32,
    span: f32,
    beside: bool,
}

fn reference_beside(width: f32, left: f32) -> bool {
    width - left >= 5. * REFERENCE_ROOM
}

fn plot_layout(plot: &Plot, width: f32, window: &mut Window) -> PlotLayout {
    let tick_width = plot
        .scale
        .ticks
        .iter()
        .map(|tick| f32::from(paint::measure_text(&short_number(*tick), PX_11, window)))
        .fold(0_f32, f32::max);
    let left = (tick_width + 12.).max(LEFT).min((width * 0.35).max(LEFT));
    let beside = matches!(plot.shape, Shape::Bars { .. })
        && plot.reference.is_some()
        && reference_beside(width, left);
    let right = match plot.shape {
        Shape::Bars { .. } if beside => REFERENCE_ROOM,
        Shape::Bars { .. } => 0.,
        Shape::Line { .. } => LINE_RIGHT,
    };
    PlotLayout {
        left,
        right,
        span: (width - right - left).max(0.),
        beside,
    }
}

fn at_value(value: f64, max: f64, plot_height: f32) -> f32 {
    let value = finite_non_neg(value);
    let max = if max.is_finite() && max > 0. { max } else { 1. };
    TOP + plot_height - (value / max) as f32 * plot_height
}

fn point_x(shape: Shape, index: usize, count: usize, layout: PlotLayout) -> f32 {
    match shape {
        Shape::Bars { .. } => {
            let band = layout.span / count.max(1) as f32;
            layout.left + band * index as f32 + band / 2.
        }
        Shape::Line { .. } if count < 2 => layout.left + layout.span / 2.,
        Shape::Line { .. } => layout.left + layout.span / (count - 1) as f32 * index as f32,
    }
}

fn label(text: &str, color: Hsla, anchor: Anchor) -> Label<'_> {
    Label {
        text,
        step: PX_11_5,
        color,
        weight: FontWeight::NORMAL,
        anchor,
    }
}

fn clear_of_ends(x: f32, first: f32, last: f32) -> bool {
    x - first >= END_LABEL_ROOM && last - x >= END_LABEL_ROOM
}

fn labelled(index: usize, count: usize, every: usize) -> bool {
    index.is_multiple_of(every) || (index + 1 == count && index % every >= every.div_ceil(2))
}

fn paint_axes(
    plot: &Plot,
    layout: PlotLayout,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    if layout.span < 1. {
        return;
    }
    let origin = bounds.origin;
    let width = f32::from(bounds.size.width);
    let plot_height = CHART_HEIGHT - TOP - BOTTOM;
    let at = |x: f32, y: f32| origin + point(px(x), px(y));
    let tick_room = px((layout.left - 10.).max(0.));
    for tick in &plot.scale.ticks {
        let y = at_value(*tick, plot.scale.max, plot_height);
        let color = if *tick == 0. {
            plot.ink.baseline
        } else {
            plot.ink.grid
        };
        paint::rule(
            at(layout.left, y),
            at(width - layout.right, y),
            color,
            window,
        );
        let text = short_number(*tick);
        paint::text_fitted(
            Label {
                step: PX_11,
                ..label(&text, plot.ink.text_faint, Anchor::End)
            },
            at(layout.left - 8., y + 3.5),
            tick_room,
            window,
            cx,
        );
    }
    let count = plot.labels.len();
    if count == 0 {
        return;
    }
    let every = label_every(count, layout.span, LABEL_ROOM);
    let first = point_x(plot.shape, 0, count, layout);
    let last = point_x(plot.shape, count.saturating_sub(1), count, layout);
    let step_span = match plot.shape {
        Shape::Bars { .. } => layout.span / count as f32 * every as f32,
        Shape::Line { .. } => layout.span / count.saturating_sub(1).max(1) as f32 * every as f32,
    };
    for (index, text) in plot.labels.iter().enumerate() {
        if !labelled(index, count, every) {
            continue;
        }
        let x = point_x(plot.shape, index, count, layout);
        let inner = index > 0 && index + 1 < count;
        if matches!(plot.shape, Shape::Line { .. }) && inner && !clear_of_ends(x, first, last) {
            continue;
        }
        let anchor = match plot.shape {
            Shape::Line { .. } if index == 0 && count > 1 => Anchor::Start,
            Shape::Line { .. } if index + 1 == count && count > 1 => Anchor::End,
            _ => Anchor::Middle,
        };
        let room = match anchor {
            Anchor::Start => (width - layout.right - x).min(END_LABEL_ROOM.max(step_span)),
            Anchor::End => (x - layout.left).min(END_LABEL_ROOM.max(step_span)),
            Anchor::Middle => (step_span - 6.)
                .max(0.)
                .min(2. * (x - 2.).max(0.))
                .min(2. * (width - 2. - x).max(0.)),
        };
        paint::text_fitted(
            label(text, plot.ink.text_tertiary, anchor),
            at(x, CHART_HEIGHT - 8.),
            px(room.max(0.)),
            window,
            cx,
        );
    }
}

fn paint_bars(
    plot: &Plot,
    layout: PlotLayout,
    stacked: bool,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    if layout.span < 1. {
        return;
    }
    let origin = bounds.origin;
    let plot_height = CHART_HEIGHT - TOP - BOTTOM;
    let count = plot.labels.len();
    if count == 0 {
        return;
    }
    let band = layout.span / count as f32;
    let y = |value: f64| at_value(value, plot.scale.max, plot_height);
    let rect = |x: f32, top: f32, w: f32, h: f32| {
        Bounds::new(origin + point(px(x), px(top)), size(px(w), px(h.max(0.))))
    };
    let shown = plot.series.len();
    for index in 0..count {
        let center = layout.left + band * index as f32 + band / 2.;
        if stacked && shown > 1 {
            let w = BAR_MAX.min(band * 0.56).max(1.);
            let top_layer = plot.series.iter().enumerate().rev().find_map(|(layer, s)| {
                (finite_non_neg(s.values.get(index).copied().unwrap_or(0.)) > 0.).then_some(layer)
            });
            let mut below = 0.;
            for (layer, series) in plot.series.iter().enumerate() {
                let value = finite_non_neg(series.values.get(index).copied().unwrap_or(0.));
                if value <= 0. {
                    continue;
                }
                let (top, bottom) = (y(below + value), y(below));
                let h = bottom - top - if below > 0. { MARK_GAP } else { 0. };
                let radius = if Some(layer) == top_layer {
                    BAR_RADIUS
                } else {
                    0.
                };
                paint::bar(
                    rect(center - w / 2., top, w, h),
                    radius,
                    series.color,
                    window,
                );
                below += value;
            }
        } else if shown > 1 {
            let gap = if shown as f32 + (shown - 1) as f32 * MARK_GAP > band * 0.85 {
                0.
            } else {
                MARK_GAP
            };
            let available = (band * 0.8 - (shown - 1) as f32 * gap).max(0.5);
            let w = GROUPED_MAX.min(available / shown as f32).max(0.5);
            let group = shown as f32 * w + (shown - 1) as f32 * gap;
            for (at, series) in plot.series.iter().enumerate() {
                let value = finite_non_neg(series.values.get(index).copied().unwrap_or(0.));
                let top = y(value);
                let x = center - group / 2. + at as f32 * (w + gap);
                paint::bar(
                    rect(x, top, w, TOP + plot_height - top),
                    BAR_RADIUS,
                    series.color,
                    window,
                );
            }
        } else if let Some(series) = plot.series.first() {
            let w = BAR_MAX.min(band * 0.5).max(1.);
            let value = finite_non_neg(series.values.get(index).copied().unwrap_or(0.));
            let top = y(value);
            paint::bar(
                rect(center - w / 2., top, w, TOP + plot_height - top),
                BAR_RADIUS,
                series.color,
                window,
            );
        }
    }
}

fn paint_lines(
    plot: &Plot,
    layout: PlotLayout,
    area: bool,
    bounds: Bounds<Pixels>,
    window: &mut Window,
) {
    if layout.span < 1. {
        return;
    }
    let origin = bounds.origin;
    let plot_height = CHART_HEIGHT - TOP - BOTTOM;
    let count = plot.labels.len();
    if count == 0 {
        return;
    }
    let at = |index: usize, value: f64| {
        origin
            + point(
                px(point_x(plot.shape, index, count, layout)),
                px(at_value(value, plot.scale.max, plot_height)),
            )
    };
    for series in &plot.series {
        let points = series
            .values
            .iter()
            .take(count)
            .enumerate()
            .map(|(index, value)| at(index, *value))
            .collect::<Vec<_>>();
        if area {
            paint::area(
                &points,
                origin.y + px(TOP + plot_height),
                series.color.opacity(AREA_OPACITY),
                window,
            );
        }
        paint::polyline(&points, 2., series.color, window);
        if let Some(last) = points.last() {
            paint::ringed_dot(*last, series.color, plot.ink.bg, window);
        }
    }
}

fn paint_reference(
    plot: &Plot,
    layout: PlotLayout,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut gpui::App,
) {
    if layout.span < 1. {
        return;
    }
    let Some((value, text)) = &plot.reference else {
        return;
    };
    let origin = bounds.origin;
    let width = f32::from(bounds.size.width);
    let plot_height = CHART_HEIGHT - TOP - BOTTOM;
    let y = at_value(*value, plot.scale.max, plot_height);
    let at = |x: f32, y: f32| origin + point(px(x), px(y));
    if layout.beside {
        let end = width - REFERENCE_ROOM + 6.;
        paint::rule(at(layout.left, y), at(end, y), plot.ink.reference, window);
        paint::text_fitted(
            label(text, plot.ink.text_tertiary, Anchor::Start),
            at(end + 6., y + 4.),
            px((REFERENCE_ROOM - 14.).max(0.)),
            window,
            cx,
        );
    } else {
        paint::rule(
            at(layout.left, y),
            at(width - layout.right, y),
            plot.ink.reference,
            window,
        );
        let text_y = if y - 6. < TOP + 8. { y + 14. } else { y - 6. };
        paint::text_pill(
            label(text, plot.ink.text_tertiary, Anchor::Start),
            at(layout.left + 6., text_y),
            px((layout.span - 12.).max(0.)),
            plot.ink.bg.blend(plot.ink.frame),
            window,
            cx,
        );
    }
}

fn scale_top(
    shape: Shape,
    series: &[Shown],
    count: usize,
    reference: Option<&ReferenceLine>,
) -> f64 {
    let top = match shape {
        Shape::Bars { stacked: true } => (0..count)
            .map(|index| {
                series
                    .iter()
                    .map(|series| finite_non_neg(series.values.get(index).copied().unwrap_or(0.)))
                    .sum::<f64>()
            })
            .fold(0., f64::max),
        _ => series
            .iter()
            .flat_map(|series| {
                series
                    .values
                    .iter()
                    .take(count)
                    .copied()
                    .map(finite_non_neg)
            })
            .fold(0., f64::max),
    };
    reference.map_or(top, |reference| top.max(finite_non_neg(reference.value)))
}

pub fn legend(chart: &ChartBlock, colors: &[Hsla], ink: &VisualInk) -> Option<AnyElement> {
    (chart.series.len() >= 2).then(|| {
        frame::legend(
            chart
                .series
                .iter()
                .zip(colors)
                .map(|(series, color)| (series.name.clone(), *color))
                .collect(),
            ink,
        )
    })
}

pub fn axis_chart(chart: &ChartBlock, title: Option<&str>, ink: &VisualInk) -> AnyElement {
    let shape = match chart.chart {
        ChartType::Line => Shape::Line { area: false },
        ChartType::Area => Shape::Line { area: true },
        _ => Shape::Bars {
            stacked: chart.stacked.unwrap_or(false),
        },
    };
    let colors = series_colors(chart, ink);
    let series = chart
        .series
        .iter()
        .zip(&colors)
        .map(|(series, color)| Shown {
            values: series.values.clone(),
            color: *color,
        })
        .collect::<Vec<_>>();
    let empty = chart.labels.is_empty()
        || chart.series.is_empty()
        || chart.series.iter().all(|series| series.values.is_empty());
    let count = chart.labels.len();
    let plot = Plot {
        shape,
        labels: if empty {
            Vec::new()
        } else {
            chart.labels.clone()
        },
        scale: if empty {
            Scale {
                max: 4.,
                ticks: Vec::new(),
            }
        } else {
            nice_scale(scale_top(shape, &series, count, chart.reference.as_ref()))
        },
        series,
        reference: chart
            .reference
            .as_ref()
            .filter(|reference| !empty && reference.value.is_finite() && reference.value >= 0.)
            .map(|reference| (reference.value, reference.label.clone())),
        ink: *ink,
    };
    let body = div()
        .relative()
        .w_full()
        .h(px(CHART_HEIGHT))
        .child(plot_element(plot))
        .children(empty.then(|| {
            div()
                .absolute()
                .inset_0()
                .child(frame::empty("No data to show", CHART_HEIGHT, ink))
        }));
    frame::frame(
        title,
        legend(chart, &colors, ink),
        frame::body().child(body),
        ink,
    )
    .into_any_element()
}

fn plot_element(plot: Plot) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                let layout = plot_layout(&plot, f32::from(bounds.size.width), window);
                paint_axes(&plot, layout, bounds, window, cx);
                match plot.shape {
                    Shape::Bars { stacked } => paint_bars(&plot, layout, stacked, bounds, window),
                    Shape::Line { area } => paint_lines(&plot, layout, area, bounds, window),
                }
                paint_reference(&plot, layout, bounds, window, cx);
            });
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(values: &[f64]) -> Shown {
        Shown {
            values: values.to_vec(),
            color: gpui::black(),
        }
    }

    #[test]
    fn the_scale_reaches_the_tallest_stack_or_value_and_the_reference_line() {
        let series = [shown(&[3., 1.]), shown(&[2., 6.])];
        assert_eq!(
            scale_top(Shape::Bars { stacked: true }, &series, 2, None),
            7.
        );
        assert_eq!(
            scale_top(Shape::Bars { stacked: false }, &series, 2, None),
            6.
        );
        let budget = ReferenceLine {
            value: 9.,
            label: "budget".into(),
        };
        assert_eq!(
            scale_top(Shape::Line { area: false }, &series, 2, Some(&budget)),
            9.
        );
    }

    #[test]
    fn a_line_label_too_close_to_an_end_label_gives_way() {
        assert!(clear_of_ends(200., 100., 300.));
        assert!(!clear_of_ends(150., 100., 300.));
        assert!(!clear_of_ends(260., 100., 300.));
    }

    #[test]
    fn thinned_labels_keep_the_first_and_a_last_far_enough_from_its_neighbour() {
        let shown = (0..7)
            .filter(|index| labelled(*index, 7, 4))
            .collect::<Vec<_>>();
        assert_eq!(shown, [0, 4, 6]);
        let shown = (0..6)
            .filter(|index| labelled(*index, 6, 4))
            .collect::<Vec<_>>();
        assert_eq!(shown, [0, 4]);
    }
}
