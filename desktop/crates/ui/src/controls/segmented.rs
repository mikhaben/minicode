use crate::focus::ButtonStop;
use crate::type_scale::{PX_12, PX_13, TextStep, TypeScaled};
use std::rc::Rc;

use crate::a11y::Named;
use gpui::{
    App, BoxShadow, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    Pixels, RenderOnce, Role, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use minicode_theme::{MiniTokens, RADIUS_DESKTOP, Theme};

#[derive(Clone, Debug, PartialEq)]
pub struct SegmentedLook {
    pub fill: Option<Hsla>,
    pub border: Option<Hsla>,
    pub radius: Pixels,
    pub padding: Pixels,
    pub gap: Pixels,
    pub option_radius: Pixels,
    pub option_padding_x: Pixels,
    pub option_padding_y: Pixels,
    pub option_height: Option<Pixels>,
    pub text_size: TextStep,
    pub weight: FontWeight,
    pub ink: Hsla,
    pub hover_ink: Hsla,
    pub selected_fill: Hsla,
    pub selected_ink: Hsla,
    pub selected_shadow: Vec<BoxShadow>,
}

impl SegmentedLook {
    pub fn minicode(theme: &Theme) -> Self {
        Self {
            fill: None,
            border: Some(theme.stroke_control),
            radius: RADIUS_DESKTOP.sm,
            padding: px(2.),
            gap: px(2.),
            option_radius: RADIUS_DESKTOP.xs,
            option_padding_x: px(10.),
            option_padding_y: px(4.),
            option_height: None,
            text_size: PX_12,
            weight: FontWeight::NORMAL,
            ink: theme.text_tertiary,
            hover_ink: theme.text,
            selected_fill: theme.accent_soft,
            selected_ink: theme.text,
            selected_shadow: Vec::new(),
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        Self {
            fill: Some(tokens.sunk),
            border: None,
            radius: tokens.r_sm,
            padding: px(4.),
            gap: px(4.),
            option_radius: tokens.r_xs,
            option_padding_x: px(8.),
            option_padding_y: px(0.),
            option_height: Some(px(36.)),
            text_size: PX_13,
            weight: FontWeight(560.),
            ink: tokens.ink2,
            hover_ink: tokens.ink2,
            selected_fill: tokens.sunk2,
            selected_ink: tokens.ink,
            selected_shadow: tokens.shadow_knob.clone(),
        }
    }
}

type ChangeHandler<T> = Rc<dyn Fn(&T, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Segmented<T: Clone + PartialEq + 'static> {
    id: ElementId,
    label: SharedString,
    options: Vec<(T, SharedString)>,
    selected: T,
    look: SegmentedLook,
    on_change: Option<ChangeHandler<T>>,
}

impl<T: Clone + PartialEq + 'static> Segmented<T> {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        options: Vec<(T, SharedString)>,
        selected: T,
        look: SegmentedLook,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            options,
            selected,
            look,
            on_change: None,
        }
    }

    pub fn on_change(mut self, handler: impl Fn(&T, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl<T: Clone + PartialEq + 'static> RenderOnce for Segmented<T> {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = self.look;
        let id = self.id;
        let count = self.options.len() as u16;
        let options = self
            .options
            .into_iter()
            .enumerate()
            .map(|(index, (value, text))| {
                let selected = value == self.selected;
                let change = self.on_change.clone();
                let hover_ink = look.hover_ink;
                div()
                    .id(ElementId::NamedInteger(
                        SharedString::from(format!("{id}-option")),
                        index as u64,
                    ))
                    .debug_selector(|| format!("{id}-option-{index}"))
                    .relative()
                    .children(crate::locator::locator(
                        cx,
                        if change.is_some() {
                            crate::locator::Target::Press
                        } else {
                            crate::locator::Target::Surface
                        },
                        Some(format!("{id}-option-{index}").into()),
                        text.clone(),
                    ))
                    .named(Role::RadioButton, text.clone())
                    .aria_selected(selected)
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .whitespace_nowrap()
                    .rounded(look.option_radius)
                    .px(look.option_padding_x)
                    .py(look.option_padding_y)
                    .when_some(look.option_height, |option, height| option.h(height))
                    .cursor_pointer()
                    .map(|option| {
                        if selected {
                            option
                                .bg(look.selected_fill)
                                .text_color(look.selected_ink)
                                .shadow(look.selected_shadow.clone())
                        } else {
                            option
                                .text_color(look.ink)
                                .hover(move |style| style.text_color(hover_ink))
                        }
                    })
                    .child(text)
                    .when_some(change, move |option, change| {
                        option
                            .button_stop()
                            .on_click(move |_, window, cx| change(&value, window, cx))
                    })
            })
            .collect::<Vec<_>>();
        div()
            .id(id.clone())
            .relative()
            .children(crate::locator::surface(
                cx,
                id.to_string(),
                self.label.clone(),
            ))
            .named(Role::RadioGroup, self.label)
            .grid()
            .grid_cols(count.max(1))
            .flex_none()
            .gap(look.gap)
            .rounded(look.radius)
            .when_some(look.fill, |frame, fill| frame.bg(fill))
            .when_some(look.border, |frame, border| {
                frame.border_1().border_color(border)
            })
            .p(look.padding)
            .text_step(look.text_size)
            .font_weight(look.weight)
            .children(options)
    }
}
