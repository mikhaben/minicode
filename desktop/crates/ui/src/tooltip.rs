use gpui::{
    AnyView, App, AppContext, Context, InteractiveElement, IntoElement, ParentElement, Pixels,
    Render, SharedString, Styled, Window, div, px,
};
use minicode_theme::{RADIUS_DESKTOP, SHADOW_FLOAT};

use crate::theme::theme;
use crate::type_scale::{PX_11, TextStep, TypeScaled};

const TEXT: TextStep = PX_11;
const PADDING_X: Pixels = px(6.);
const PADDING_Y: Pixels = px(3.);
const WIDEST: Pixels = px(320.);

pub struct Tooltip {
    text: SharedString,
}

impl Render for Tooltip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme(cx);
        let text = self.text.clone();
        div()
            .debug_selector(move || format!("tooltip {text}"))
            .max_w(WIDEST)
            .px(PADDING_X)
            .py(PADDING_Y)
            .rounded(RADIUS_DESKTOP.xs)
            .bg(theme.surface_raise)
            .border_1()
            .border_color(theme.stroke_control)
            .shadow(vec![SHADOW_FLOAT])
            .text_step(TEXT)
            .text_color(theme.text_secondary)
            .child(self.text.clone())
    }
}

pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |_, cx| cx.new(|_| Tooltip { text: text.clone() }).into()
}
