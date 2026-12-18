use crate::focus::ButtonStop;
use std::rc::Rc;

use crate::a11y::Named;
use gpui::{
    AnyElement, App, ElementId, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels,
    RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div,
    prelude::FluentBuilder, px,
};
use minicode_theme::{MiniTokens, Theme};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SwatchLook {
    pub cell: Pixels,
    pub dot: Pixels,
    pub gap: Pixels,
    pub ring_width: Pixels,
    pub ring_gap: Pixels,
    pub ring: Option<Hsla>,
    pub edge: Option<Hsla>,
    pub wrap: bool,
    pub open_ring: Hsla,
}

impl SwatchLook {
    pub fn minicode(theme: &Theme) -> Self {
        Self {
            cell: px(20.),
            dot: px(14.),
            gap: px(4.),
            ring_width: px(2.),
            ring_gap: px(1.),
            ring: Some(theme.accent),
            edge: None,
            wrap: false,
            open_ring: theme.text,
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        Self {
            cell: px(44.),
            dot: px(44.),
            gap: px(12.),
            ring_width: px(2.5),
            ring_gap: px(3.),
            ring: None,
            edge: Some(tokens.line2),
            wrap: true,
            open_ring: tokens.ink,
        }
    }
}

type PickHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;
type ToggleHandler = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct CustomSwatch {
    pub colour: Option<Hsla>,
    pub open: bool,
    pub on_toggle: ToggleHandler,
}

#[derive(IntoElement)]
pub struct Swatches {
    id: ElementId,
    colours: Vec<(Hsla, SharedString)>,
    selected: Option<usize>,
    look: SwatchLook,
    custom: Option<CustomSwatch>,
    on_pick: Option<PickHandler>,
}

impl Swatches {
    pub fn new(
        id: impl Into<ElementId>,
        colours: Vec<(Hsla, SharedString)>,
        selected: Option<usize>,
        look: SwatchLook,
    ) -> Self {
        Self {
            id: id.into(),
            colours,
            selected,
            look,
            custom: None,
            on_pick: None,
        }
    }

    pub fn custom(mut self, custom: CustomSwatch) -> Self {
        self.custom = Some(custom);
        self
    }

    pub fn on_pick(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(handler));
        self
    }
}

fn ring(look: SwatchLook, colour: Hsla) -> impl IntoElement {
    let outset = -(look.ring_gap + look.ring_width);
    div()
        .absolute()
        .top(outset)
        .left(outset)
        .right(outset)
        .bottom(outset)
        .rounded_full()
        .border(look.ring_width)
        .border_color(look.ring.unwrap_or(colour))
}

pub fn hue_wheel() -> AnyElement {
    canvas(
        |_, _, _| {},
        |bounds, _, window, _| {
            let scale = window.scale_factor();
            let side = (bounds.size.width.as_f32() * scale).ceil() as usize;
            let radius = side as f32 / 2.;
            let step = 1. / scale;
            for y in 0..side {
                for x in 0..side {
                    let (dx, dy) = (x as f32 + 0.5 - radius, y as f32 + 0.5 - radius);
                    if dx * dx + dy * dy > radius * radius {
                        continue;
                    }
                    let turn = (dx.atan2(-dy) / std::f32::consts::TAU).rem_euclid(1.);
                    window.paint_quad(gpui::fill(
                        gpui::Bounds::new(
                            bounds.origin + gpui::point(px(x as f32 * step), px(y as f32 * step)),
                            gpui::size(px(step), px(step)),
                        ),
                        Hsla {
                            h: turn,
                            s: 1.,
                            l: 0.5,
                            a: 1.,
                        },
                    ));
                }
            }
        },
    )
    .size_full()
    .into_any_element()
}

impl RenderOnce for Swatches {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = self.look;
        let id = self.id;
        let swatches = self
            .colours
            .into_iter()
            .enumerate()
            .map(|(index, (colour, label))| {
                let selected = self.selected == Some(index);
                let pick = self.on_pick.clone();
                div()
                    .id(ElementId::NamedInteger(
                        SharedString::from(format!("{id}-swatch")),
                        index as u64,
                    ))
                    .debug_selector(|| format!("{id}-swatch-{index}"))
                    .named(Role::Button, label)
                    .aria_selected(selected)
                    .size(look.cell)
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .child(
                        div()
                            .relative()
                            .size(look.dot)
                            .rounded_full()
                            .bg(colour)
                            .when_some(look.edge, |dot, edge| {
                                dot.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .rounded_full()
                                        .border_1()
                                        .border_color(edge),
                                )
                            })
                            .when(selected, |dot| dot.child(ring(look, colour))),
                    )
                    .when_some(pick, |swatch, pick| {
                        swatch
                            .cursor_pointer()
                            .button_stop()
                            .on_click(move |_, window, cx| pick(index, window, cx))
                    })
            })
            .collect::<Vec<_>>();
        let custom = self.custom.map(|custom| {
            let active = custom.colour.is_some() || custom.open;
            let toggle = custom.on_toggle;
            div()
                .id(ElementId::NamedChild(
                    std::sync::Arc::new(id.clone()),
                    "custom".into(),
                ))
                .debug_selector({
                    let id = id.clone();
                    move || format!("{id}-custom")
                })
                .relative()
                .children(crate::locator::locator(
                    cx,
                    crate::locator::Target::Press,
                    Some(format!("{id}-custom").into()),
                    "Custom color".into(),
                ))
                .named(Role::Button, "Custom color")
                .aria_expanded(custom.open)
                .aria_selected(custom.colour.is_some())
                .tooltip(crate::tooltip::tooltip("Custom color"))
                .size(look.cell)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .button_stop()
                .child(
                    div()
                        .relative()
                        .size(look.dot)
                        .rounded_full()
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded_full()
                                .overflow_hidden()
                                .map(|dot| match custom.colour {
                                    Some(colour) => dot.bg(colour),
                                    None => dot.child(hue_wheel()),
                                }),
                        )
                        .when(active, |dot| {
                            dot.child(ring(look, custom.colour.unwrap_or(look.open_ring)))
                        }),
                )
                .on_click(move |_, window, cx| toggle(window, cx))
        });
        div()
            .id(id.clone())
            .flex()
            .when(look.wrap, |row| row.flex_wrap())
            .when(!look.wrap, |row| row.w_full().justify_between().px(px(2.)))
            .items_center()
            .gap(look.gap)
            .children(swatches)
            .children(custom)
    }
}
