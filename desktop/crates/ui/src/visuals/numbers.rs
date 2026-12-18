use gpui::{
    AnyElement, FontWeight, Hsla, IntoElement, ParentElement, Styled, canvas, div, point,
    prelude::FluentBuilder, px, relative,
};
use minicode_protocol::visuals::{
    CalloutBlock, CalloutTone, Meter, MetersBlock, StatTile, StatsBlock, Trend,
};
use minicode_theme::{VisualHue, VisualInk, share_text};

use super::chart::hue_of;
use super::frame;
use super::paint;
use crate::text::tabular_nums;
use crate::type_scale::{PX_12, PX_12_5, PX_13, PX_13_5, PX_24, TypeScaled};
use crate::{HugeIcon, Icon};

const STATS_COLUMNS: usize = 4;
const ROW_STATS_COLUMNS: usize = 2;
const SPARK_WIDTH: f32 = 64.;
const SPARK_HEIGHT: f32 = 22.;
const EMPTY_HEIGHT: f32 = 84.;
const TRACK: f32 = 6.;
const MARK: f32 = 2.;
const TINT: f32 = 0.14;
const MARK_OVERHANG: f32 = 3.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Meaning {
    Good,
    Bad,
    Plain,
}

fn meaning(tile: &StatTile) -> Meaning {
    let rise_is_good = tile.up_is_good.unwrap_or(true);
    match tile.trend {
        Some(Trend::Up) if rise_is_good => Meaning::Good,
        Some(Trend::Down) if !rise_is_good => Meaning::Good,
        Some(Trend::Up | Trend::Down) => Meaning::Bad,
        _ => Meaning::Plain,
    }
}

fn arrow(trend: Option<Trend>) -> &'static str {
    match trend {
        Some(Trend::Up) => "\u{25b2} ",
        Some(Trend::Down) => "\u{25bc} ",
        _ => "",
    }
}

fn spark(values: Vec<f64>, line: Hsla, end: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let (low, high) = values
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), value| {
                    (low.min(*value), high.max(*value))
                });
            let span = if high > low { high - low } else { 1. };
            let last = values.len().saturating_sub(1).max(1) as f32;
            let points = values
                .iter()
                .enumerate()
                .map(|(index, value)| {
                    bounds.origin
                        + point(
                            px(index as f32 / last * (SPARK_WIDTH - 4.) + 2.),
                            px(SPARK_HEIGHT
                                - 3.
                                - ((value - low) / span) as f32 * (SPARK_HEIGHT - 6.)),
                        )
                })
                .collect::<Vec<_>>();
            paint::polyline(&points, 1.5, line, window);
            if let Some(tip) = points.last() {
                paint::dot(*tip, 2.5, end, window);
            }
        },
    )
    .flex_none()
    .w(px(SPARK_WIDTH))
    .h(px(SPARK_HEIGHT))
}

pub fn stats(stats: &StatsBlock, in_row: bool, ink: &VisualInk) -> AnyElement {
    if stats.tiles.is_empty() {
        return frame::frame(
            None,
            None,
            frame::empty("No data to show", EMPTY_HEIGHT, ink),
            ink,
        )
        .into_any_element();
    }
    let cap = if in_row {
        ROW_STATS_COLUMNS
    } else {
        STATS_COLUMNS
    };
    let columns = stats.tiles.len().clamp(1, cap);
    let tiles = stats.tiles.iter().enumerate().map(|(index, tile)| {
        let delta = tile.delta.as_ref().map(|delta| {
            let color = match meaning(tile) {
                Meaning::Good => ink.good,
                Meaning::Bad => ink.bad,
                Meaning::Plain => ink.text_tertiary,
            };
            div()
                .min_w_0()
                .truncate()
                .text_step(PX_12)
                .text_color(color)
                .child(format!("{}{delta}", arrow(tile.trend)))
        });
        let value_color = hue_of(tile.color).map_or(ink.text, |hue| ink.hue(hue));
        let spark_color = ink.hue(hue_of(tile.spark_color).unwrap_or(VisualHue::Accent));
        let spark_values: Vec<f64> = tile
            .spark
            .iter()
            .copied()
            .filter(|value| value.is_finite())
            .collect();
        let has_spark = spark_values.len() >= 2;
        div()
            .min_w_0()
            .px(px(14.))
            .py(px(13.))
            .flex()
            .flex_col()
            .gap(px(2.))
            .when(index % columns > 0, |tile| {
                tile.border_l_1().border_color(ink.frame_ring)
            })
            .when(index >= columns, |tile| {
                tile.border_t_1().border_color(ink.frame_ring)
            })
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_step(PX_12_5)
                            .text_color(ink.text_tertiary)
                            .truncate()
                            .child(tile.label.clone()),
                    )
                    .when(has_spark, |header| {
                        header.child(spark(spark_values, ink.spark, spark_color))
                    }),
            )
            .child(
                div()
                    .min_w_0()
                    .text_step(PX_24.with_leading(1.2))
                    .font_weight(FontWeight::SEMIBOLD)
                    .font_features(tabular_nums())
                    .text_color(value_color)
                    .truncate()
                    .child(tile.value.clone()),
            )
            .children(delta)
    });
    frame::frame(
        None,
        None,
        div().grid().grid_cols(columns as u16).children(tiles),
        ink,
    )
    .into_any_element()
}

fn meter_row(meter: &Meter, ink: &VisualInk) -> impl IntoElement {
    let valid_max = meter.max.is_finite() && meter.max > 0.;
    let value = frame::finite_non_neg(meter.value);
    let max = if valid_max { meter.max } else { 0. };
    let mark_value = meter
        .mark
        .filter(|mark| valid_max && mark.is_finite() && *mark >= 0.);
    let over = valid_max && value > max;
    let past_mark = mark_value.is_some_and(|mark| value > mark);
    let fill = if over {
        ink.bad
    } else if past_mark {
        ink.warn
    } else {
        ink.hue(hue_of(meter.color).unwrap_or(VisualHue::Accent))
    };
    let track = if over || past_mark {
        fill.opacity(TINT)
    } else {
        ink.track
    };
    let reading = meter.text.clone().unwrap_or_else(|| share_text(value, max));
    let mark = mark_value.map(|mark| ((mark / max).clamp(0., 1.)) as f32);
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(7.))
        .child(
            div()
                .min_w_0()
                .flex()
                .items_baseline()
                .justify_between()
                .gap(px(12.))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_step(PX_13)
                        .text_color(ink.text)
                        .child(meter.label.clone()),
                )
                .child(
                    div()
                        .min_w_0()
                        .max_w(relative(0.55))
                        .flex_shrink_0()
                        .truncate()
                        .text_step(PX_12_5)
                        .font_features(tabular_nums())
                        .text_color(ink.text_tertiary)
                        .child(reading),
                ),
        )
        .child(
            div()
                .relative()
                .h(px(TRACK))
                .rounded(px(3.))
                .bg(track)
                .child(
                    div()
                        .h_full()
                        .rounded(px(3.))
                        .w(frame::fraction(value, max))
                        .bg(fill),
                )
                .children(mark.map(|mark| {
                    div()
                        .absolute()
                        .top(px(-MARK_OVERHANG))
                        .bottom(px(-MARK_OVERHANG))
                        .w(px(MARK))
                        .ml(px(-MARK / 2.))
                        .left(relative(mark))
                        .rounded(px(1.))
                        .bg(ink.bg)
                })),
        )
}

pub fn meters(meters: &MetersBlock, title: Option<&str>, ink: &VisualInk) -> AnyElement {
    let body = if meters.meters.is_empty() {
        frame::empty("No data to show", EMPTY_HEIGHT, ink)
    } else {
        div()
            .px(px(14.))
            .pt(px(if title.is_some() { 6. } else { 14. }))
            .pb(px(14.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .children(meters.meters.iter().map(|meter| meter_row(meter, ink)))
            .into_any_element()
    };
    frame::frame(title, None, body, ink).into_any_element()
}

pub fn callout(callout: &CalloutBlock, ink: &VisualInk) -> AnyElement {
    let (icon, icon_color, fill, ring) = match callout.tone {
        CalloutTone::Warning => (
            HugeIcon::TriangleAlert,
            ink.warn,
            ink.warn_tint,
            ink.warn_line,
        ),
        CalloutTone::Error => (HugeIcon::CircleAlert, ink.bad, ink.bad_tint, ink.bad_line),
        CalloutTone::Note | CalloutTone::Unknown => {
            (HugeIcon::Info, ink.text_tertiary, ink.frame, ink.frame_ring)
        }
    };
    div()
        .min_h(px(38.))
        .min_w_0()
        .overflow_hidden()
        .px(px(12.))
        .py(px(8.))
        .flex()
        .items_center()
        .gap(px(10.))
        .rounded(ink.radius)
        .bg(fill)
        .border_1()
        .border_color(ring)
        .text_step(PX_13_5)
        .text_color(ink.text)
        .child(
            div()
                .flex_none()
                .child(Icon::new(icon, px(16.), icon_color)),
        )
        .child(div().min_w_0().flex_1().child(callout.text.clone()))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(trend: Option<Trend>, up_is_good: Option<bool>) -> StatTile {
        StatTile {
            label: "Gate".into(),
            value: "6m".into(),
            color: None,
            delta: Some("-48s".into()),
            trend,
            up_is_good,
            spark: Vec::new(),
            spark_color: None,
        }
    }

    #[test]
    fn a_delta_reads_good_or_bad_from_its_trend_and_whether_a_rise_is_good() {
        assert_eq!(meaning(&tile(Some(Trend::Up), None)), Meaning::Good);
        assert_eq!(
            meaning(&tile(Some(Trend::Down), Some(false))),
            Meaning::Good
        );
        assert_eq!(meaning(&tile(Some(Trend::Up), Some(false))), Meaning::Bad);
        assert_eq!(meaning(&tile(Some(Trend::Flat), None)), Meaning::Plain);
        assert_eq!(meaning(&tile(None, None)), Meaning::Plain);
    }
}
