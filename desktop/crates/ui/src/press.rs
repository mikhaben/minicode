use gpui::{
    Div, ElementId, Hsla, InteractiveElement, Pixels, SharedString, Stateful,
    StatefulInteractiveElement, StyleRefinement, Styled, div, relative,
};

pub const BUTTON_PRESS_SCALE: f32 = 0.97;

pub fn shrunk(style: StyleRefinement, scale: f32) -> StyleRefinement {
    let inset = relative((1. - scale) / 2.);
    style.top(inset).bottom(inset).left(inset).right(inset)
}

pub fn press_fill(
    group: impl Into<SharedString>,
    radius: Pixels,
    fill: Option<Hsla>,
    hover: Option<Hsla>,
    scale: f32,
) -> Stateful<Div> {
    let group = group.into();
    let layer = div()
        .id(ElementId::Name("press-fill".into()))
        .absolute()
        .inset_0()
        .rounded(radius);
    let layer = match fill {
        Some(fill) => layer.bg(fill),
        None => layer,
    };
    let layer = match hover {
        Some(hover) => layer.group_hover(group.clone(), move |style| style.bg(hover)),
        None => layer,
    };
    layer.group_active(group, move |style| shrunk(style, scale))
}
