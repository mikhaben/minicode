use gpui::{AnyElement, FontWeight, Hsla, IntoElement, ParentElement, Styled, div, px, relative};
use minicode_theme::VisualInk;

use crate::type_scale::{PX_12, PX_13, PX_13_5, TypeScaled};

const HEADER_MIN: f32 = 40.;
const BODY_PAD_X: f32 = 14.;
const SWATCH: f32 = 8.;

pub fn frame(
    title: Option<&str>,
    legend: Option<AnyElement>,
    body: impl IntoElement,
    ink: &VisualInk,
) -> gpui::Div {
    let header = (title.is_some() || legend.is_some()).then(|| {
        div()
            .min_h(px(HEADER_MIN))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap_x(px(10.))
            .gap_y(px(2.))
            .pt(px(8.))
            .pl(px(BODY_PAD_X))
            .pr(px(10.))
            .child(
                div()
                    .min_w_0()
                    .max_w_full()
                    .truncate()
                    .text_step(PX_13_5)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink.text)
                    .children(title.map(str::to_owned)),
            )
            .children(legend)
    });
    div()
        .relative()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .rounded(ink.radius)
        .bg(ink.frame)
        .border_1()
        .border_color(ink.frame_ring)
        .text_step(PX_13)
        .text_color(ink.text_secondary)
        .children(header)
        .child(body)
}

pub fn body() -> gpui::Div {
    div().px(px(BODY_PAD_X)).pt(px(8.)).pb(px(14.))
}

pub fn plain_line(kind: &str, ink: &VisualInk) -> AnyElement {
    div()
        .text_step(PX_13)
        .text_color(ink.text_tertiary)
        .child(format!("This app cannot draw a {kind} block yet"))
        .into_any_element()
}

pub fn empty(message: &str, height: f32, ink: &VisualInk) -> AnyElement {
    div()
        .h(px(height))
        .flex()
        .items_center()
        .justify_center()
        .text_step(PX_13)
        .text_color(ink.text_tertiary)
        .child(message.to_owned())
        .into_any_element()
}

pub fn swatch(color: Hsla) -> gpui::Div {
    div().flex_none().size(px(SWATCH)).rounded(px(2.)).bg(color)
}

pub fn legend(entries: Vec<(String, Hsla)>, ink: &VisualInk) -> AnyElement {
    div()
        .min_w_0()
        .max_w_full()
        .flex()
        .flex_wrap()
        .justify_end()
        .gap(px(2.))
        .children(entries.into_iter().map(|(name, color)| {
            div()
                .min_w_0()
                .max_w_full()
                .h(px(24.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_step(PX_12)
                .text_color(ink.text_secondary)
                .child(swatch(color))
                .child(div().min_w_0().truncate().child(name))
        }))
        .into_any_element()
}

pub fn finite_non_neg(value: f64) -> f64 {
    if value.is_finite() && value > 0. {
        value
    } else {
        0.
    }
}

pub fn fraction(value: f64, max: f64) -> gpui::DefiniteLength {
    relative(if value.is_finite() && max.is_finite() && max > 0. {
        (value / max).clamp(0., 1.) as f32
    } else {
        0.
    })
}
