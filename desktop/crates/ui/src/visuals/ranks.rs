use gpui::{AnyElement, App, IntoElement, ParentElement, Styled, div, px, relative};
use minicode_protocol::visuals::{ChartBlock, Series};
use minicode_theme::{RADIUS_DESKTOP, VisualInk, value_text};

use super::chart::{legend, series_colors};
use super::frame::{self, finite_non_neg};
use crate::text::tabular_nums;
use crate::type_scale::{PX_12_5, TypeScaled};

const ROW: f32 = 30.;
const BAR: f32 = 10.;
const NAME_SHARE: f32 = 0.42;
const VALUE_WIDTH: f32 = 52.;
const VALUE_MAX: f32 = 104.;
const SEGMENT_GAP: f32 = 2.;

fn value(series: &Series, row: usize) -> f64 {
    finite_non_neg(series.values.get(row).copied().unwrap_or(0.))
}

pub fn ranks(chart: &ChartBlock, title: Option<&str>, ink: &VisualInk, cx: &App) -> AnyElement {
    let colors = series_colors(chart, ink);
    let shown = chart.series.iter().zip(&colors).collect::<Vec<_>>();
    let stacked = chart.stacked.unwrap_or(false) && shown.len() > 1;
    let total = |row: usize| -> f64 { shown.iter().map(|(series, _)| value(series, row)).sum() };
    let max = (0..chart.labels.len())
        .map(|row| {
            if stacked {
                total(row)
            } else {
                shown
                    .iter()
                    .map(|(series, _)| value(series, row))
                    .fold(0., f64::max)
            }
        })
        .fold(0., f64::max);
    let mono = ink
        .mono
        .map_or_else(|| crate::font::mono_family(cx), gpui::SharedString::from);
    let unit = chart.unit.as_deref();
    let readings: Vec<String> = (0..chart.labels.len())
        .map(|row| {
            let reading = if stacked {
                total(row)
            } else {
                shown.first().map_or(0., |(series, _)| value(series, row))
            };
            value_text(reading, unit)
        })
        .collect();
    let value_width = readings
        .iter()
        .map(|text| text.chars().count() as f32 * 7.5 + 4.)
        .fold(VALUE_WIDTH, f32::max)
        .min(VALUE_MAX);
    let rows = chart
        .labels
        .iter()
        .zip(readings)
        .enumerate()
        .map(|(row, (name, reading_text))| {
            let row_total = total(row);
            let bars = if stacked {
                div()
                    .h(px(BAR))
                    .flex()
                    .gap(px(SEGMENT_GAP))
                    .w(frame::fraction(row_total, max))
                    .children(shown.iter().filter_map(|(series, color)| {
                        let amount = value(series, row);
                        (amount > 0.).then(|| {
                            div()
                                .h_full()
                                .w(frame::fraction(amount, row_total))
                                .bg(**color)
                        })
                    }))
                    .rounded_r(RADIUS_DESKTOP.xs)
                    .overflow_hidden()
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(SEGMENT_GAP))
                    .children(shown.iter().map(|(series, color)| {
                        div()
                            .h(px(BAR))
                            .w(frame::fraction(value(series, row), max))
                            .rounded_r(RADIUS_DESKTOP.xs)
                            .bg(**color)
                    }))
                    .into_any_element()
            };
            div()
                .min_h(px(ROW))
                .min_w_0()
                .px(px(8.))
                .py(px(4.))
                .flex()
                .items_center()
                .gap(px(12.))
                .child(
                    div()
                        .w(relative(NAME_SHARE))
                        .min_w_0()
                        .flex_none()
                        .truncate()
                        .font_family(mono.clone())
                        .text_step(PX_12_5)
                        .text_color(ink.text_secondary)
                        .child(name.clone()),
                )
                .child(div().flex_1().min_w_0().child(bars))
                .child(
                    div()
                        .w(px(value_width))
                        .flex_none()
                        .truncate()
                        .text_right()
                        .text_step(PX_12_5)
                        .font_features(tabular_nums())
                        .text_color(ink.text)
                        .child(reading_text),
                )
        });
    let empty = chart.labels.is_empty()
        || shown.is_empty()
        || chart.series.iter().all(|series| series.values.is_empty());
    let body = if empty {
        frame::empty("No data to show", ROW * 3., ink)
    } else {
        div().flex().flex_col().children(rows).into_any_element()
    };
    let body = div().px(px(6.)).pt(px(4.)).pb(px(8.)).child(body);
    frame::frame(title, legend(chart, &colors, ink), body, ink).into_any_element()
}
