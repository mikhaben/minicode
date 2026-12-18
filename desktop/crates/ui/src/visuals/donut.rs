use std::f32::consts::TAU;

use gpui::{
    AnyElement, FontWeight, Hsla, IntoElement, ParentElement, Styled, canvas, div,
    prelude::FluentBuilder, px,
};
use minicode_protocol::visuals::ChartBlock;
use minicode_theme::{VisualInk, series_hues, share_text, value_text};

use super::chart::hue_of;
use super::frame::{self, finite_non_neg};
use super::paint::{self, DONUT_START, Ring};
use crate::text::tabular_nums;
use crate::type_scale::{PX_12, PX_13, PX_20, TypeScaled};

const SIDE: f32 = 188.;
const OUTER: f32 = 84.;
const INNER: f32 = 60.;
const LEGEND_ROW: f32 = 30.;
const GAP: f32 = 28.;
const LEGEND_SWATCH: f32 = 10.;
const SHARE_WIDTH: f32 = 44.;
const LEGEND_MIN: f32 = 240.;
const VALUE_MAX: f32 = 96.;

struct Part {
    name: String,
    value: f64,
    color: Hsla,
}

fn parts(chart: &ChartBlock, ink: &VisualInk) -> Vec<Part> {
    let series = chart.series.first();
    let picked = (0..chart.labels.len())
        .map(|index| {
            series
                .and_then(|series| series.slice_colors.get(index).copied())
                .and_then(|color| hue_of(Some(color)))
        })
        .collect::<Vec<_>>();
    series_hues(&picked)
        .into_iter()
        .zip(&chart.labels)
        .enumerate()
        .map(|(index, (hue, name))| Part {
            name: name.clone(),
            value: finite_non_neg(
                series
                    .and_then(|series| series.values.get(index).copied())
                    .unwrap_or(0.),
            ),
            color: ink.hue(hue),
        })
        .collect()
}

fn ring(slices: Vec<(f64, Hsla)>, total: f64, track: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let ring = Ring {
                center: bounds.center(),
                outer: OUTER,
                inner: INNER,
            };
            if slices.is_empty() || !total.is_finite() || total <= 0. {
                paint::slice(&ring, DONUT_START, TAU, false, track, window);
                return;
            }
            let gap = slices.len() > 1;
            let mut start = DONUT_START;
            for (value, color) in &slices {
                let sweep = (*value / total) as f32 * TAU;
                paint::slice(&ring, start, sweep, gap, *color, window);
                start += sweep;
            }
        },
    )
    .size_full()
}

pub fn donut(chart: &ChartBlock, title: Option<&str>, ink: &VisualInk) -> AnyElement {
    let parts = parts(chart, ink);
    let slices = parts
        .iter()
        .filter(|part| part.value > 0.)
        .map(|part| (part.value, part.color))
        .collect::<Vec<_>>();
    let total: f64 = slices.iter().map(|(value, _)| value).sum();
    let unit = chart.unit.as_deref();
    let empty = slices.is_empty() || !total.is_finite() || total <= 0.;
    let series_name = chart
        .series
        .first()
        .map(|series| series.name.clone())
        .unwrap_or_default();
    let picture = div()
        .relative()
        .flex_none()
        .size(px(SIDE))
        .child(ring(slices, total, ink.track))
        .when(!empty, |picture| {
            picture.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .max_w(px(INNER * 1.7))
                            .truncate()
                            .text_step(PX_20)
                            .font_weight(FontWeight::SEMIBOLD)
                            .font_features(tabular_nums())
                            .text_color(ink.text)
                            .child(value_text(total, unit)),
                    )
                    .child(
                        div()
                            .max_w(px(INNER * 1.6))
                            .truncate()
                            .text_step(PX_12)
                            .text_color(ink.text_tertiary)
                            .child(series_name),
                    ),
            )
        });
    let legend = if empty {
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .justify_center()
            .text_step(PX_13)
            .text_color(ink.text_tertiary)
            .child("No data to show")
    } else {
        div()
            .flex_1()
            .flex_basis(px(LEGEND_MIN))
            .min_w_0()
            .max_w_full()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(2.))
            .children(parts.iter().map(|part| {
                div()
                    .min_w_0()
                    .h(px(LEGEND_ROW))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_step(PX_13)
                    .child(
                        div()
                            .flex_none()
                            .size(px(LEGEND_SWATCH))
                            .rounded(px(3.))
                            .bg(part.color),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(ink.text_secondary)
                            .child(part.name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(px(VALUE_MAX))
                            .truncate()
                            .font_features(tabular_nums())
                            .text_color(ink.text)
                            .child(value_text(part.value, unit)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(SHARE_WIDTH))
                            .text_right()
                            .font_features(tabular_nums())
                            .text_color(ink.text_faint)
                            .child(share_text(part.value, total)),
                    )
            }))
    };
    let body = div()
        .px(px(18.))
        .pt(px(6.))
        .pb(px(16.))
        .flex()
        .flex_wrap()
        .items_center()
        .justify_center()
        .gap(px(GAP))
        .child(picture)
        .child(legend);
    frame::frame(title, None, body, ink).into_any_element()
}

#[cfg(test)]
mod tests {
    use minicode_protocol::visuals::VisualColor;
    use minicode_theme::{DEFAULT_APPEARANCE, VisualHue, derive_theme};

    use super::*;

    #[test]
    fn slices_take_their_named_colour_and_the_rest_take_unused_names_in_order() {
        let chart: ChartBlock = serde_json::from_value(serde_json::json!({
            "type": "donut", "labels": ["app", "vendor", "fonts"],
            "series": [{ "name": "MB", "values": [1, 2, -1], "sliceColors": ["blue"] }]
        }))
        .unwrap_or_else(|error| panic!("donut fixture: {error}"));
        let ink = VisualInk::of(&derive_theme(&DEFAULT_APPEARANCE));
        let parts = parts(&chart, &ink);
        assert_eq!(parts[0].color, ink.hue(VisualHue::Blue));
        assert_eq!(parts[1].color, ink.hue(VisualHue::Accent));
        assert_eq!(parts[2].color, ink.hue(VisualHue::Violet));
        assert_eq!(parts[2].value, 0.);
        assert_eq!(hue_of(Some(VisualColor::Unknown)), None);
    }
}
