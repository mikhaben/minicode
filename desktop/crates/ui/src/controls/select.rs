use crate::focus::TracksButton;
use crate::menu::picker::{
    PickerList, PickerRowState, picker_check, picker_label, picker_line_row, picker_mark,
};
use crate::type_scale::{PX_12, PX_14, TextStep, TypeScaled};
use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, FocusHandle, FontWeight, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Pixels, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use minicode_theme::{MiniTokens, OPACITY, RADIUS_DESKTOP, Theme};

use crate::a11y::Named;
use crate::focus;
use crate::icon::{HugeIcon, Icon};
use crate::locator::{Target, locator, surface};
use crate::popover::{
    Align, Anchor, AnchorSlot, Dismiss, Popover, PopoverOptions, PopoverSurface, Side,
};

#[derive(Clone, Debug, PartialEq)]
pub struct SelectLook {
    pub picker_theme: Theme,
    pub max_width: Pixels,
    pub height: Option<Pixels>,
    pub fill: Hsla,
    pub border: Option<Hsla>,
    pub hover_border: Option<Hsla>,
    pub hover_fill: Option<Hsla>,
    pub radius: Pixels,
    pub padding_left: Pixels,
    pub padding_right: Pixels,
    pub padding_y: Pixels,
    pub gap: Pixels,
    pub text_size: TextStep,
    pub weight: FontWeight,
    pub ink: Hsla,
    pub chevron: Pixels,
    pub chevron_ink: Hsla,
    pub ring: Hsla,
    pub list_width: Pixels,
    pub list_max_height: Pixels,
    pub option_ink: Hsla,
    pub option_selected: Hsla,
    pub option_hover: Hsla,
    pub surface: Option<PopoverSurface>,
    pub chevron_turn: Option<crate::transition::Transition>,
}

impl SelectLook {
    pub fn minicode(theme: &Theme) -> Self {
        Self {
            picker_theme: *theme,
            max_width: px(208.),
            height: None,
            fill: theme.fill_subtle,
            border: Some(theme.stroke_control),
            hover_border: Some(theme.stroke_strong),
            hover_fill: None,
            radius: RADIUS_DESKTOP.sm,
            padding_left: px(8.),
            padding_right: px(8.),
            padding_y: px(4.),
            gap: px(8.),
            text_size: PX_12,
            weight: FontWeight::NORMAL,
            ink: theme.text,
            chevron: px(14.),
            chevron_ink: theme.text_tertiary,
            ring: theme.accent,
            list_width: px(280.),
            list_max_height: px(320.),
            option_ink: theme.text,
            option_selected: theme.fill_selected,
            option_hover: theme.fill_subtle,
            surface: None,
            chevron_turn: Some(crate::transition::TAILWIND),
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        Self {
            picker_theme: Theme {
                text: tokens.ink,
                text_tertiary: tokens.ink3,
                text_faint: tokens.ink3,
                stroke_separator: tokens.line,
                stroke_control: tokens.line2,
                fill_strong: tokens.line2,
                ..minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE)
            },
            max_width: px(280.),
            height: Some(px(36.)),
            fill: tokens.sunk,
            border: None,
            hover_border: None,
            hover_fill: Some(tokens.sunk2),
            radius: tokens.r_xl,
            padding_left: px(16.),
            padding_right: px(12.),
            padding_y: px(0.),
            gap: px(8.),
            text_size: PX_14,
            weight: FontWeight(560.),
            ink: tokens.ink,
            chevron: px(16.),
            chevron_ink: tokens.ink3,
            ring: tokens.accent,
            list_width: px(280.),
            list_max_height: px(320.),
            option_ink: tokens.ink,
            option_selected: tokens.sunk2,
            option_hover: tokens.sunk,
            surface: Some(PopoverSurface {
                fill: tokens.overlay,
                radius: tokens.r,
                shadow: tokens.shadow_pop.clone(),
            }),
            chevron_turn: None,
        }
    }
}

type ChangeHandler<T> = Rc<dyn Fn(&T, &mut Window, &mut App)>;

#[derive(Clone)]
struct SelectState {
    trigger: focus::ButtonFocus,
    list: FocusHandle,
    slot: AnchorSlot,
    open: Rc<Cell<bool>>,
    active: Rc<Cell<usize>>,
    keyboard: Rc<Cell<bool>>,
}

#[derive(Clone)]
pub struct SelectOption<T> {
    value: T,
    label: SharedString,
    icon: Option<Rc<dyn Fn() -> AnyElement>>,
}

#[derive(IntoElement)]
pub struct Select<T: Clone + PartialEq + 'static> {
    id: ElementId,
    label: SharedString,
    options: Vec<SelectOption<T>>,
    selected: T,
    width: Option<Pixels>,
    disabled: bool,
    look: SelectLook,
    on_change: Option<ChangeHandler<T>>,
}

impl<T: Clone + PartialEq + 'static> Select<T> {
    pub fn new(
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        options: Vec<(T, SharedString)>,
        selected: T,
        look: SelectLook,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            options: options
                .into_iter()
                .map(|(value, label)| SelectOption {
                    value,
                    label,
                    icon: None,
                })
                .collect(),
            selected,
            width: None,
            disabled: false,
            look,
            on_change: None,
        }
    }

    pub fn icon(mut self, index: usize, icon: impl IntoElement + Clone + 'static) -> Self {
        if let Some(option) = self.options.get_mut(index) {
            option.icon = Some(Rc::new(move || icon.clone().into_any_element()));
        }
        self
    }

    pub fn width(mut self, width: Pixels) -> Self {
        self.width = Some(width);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn on_change(mut self, handler: impl Fn(&T, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

fn icon_box(icon: AnyElement) -> impl IntoElement {
    div()
        .size(px(16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(icon)
}

fn close(state: &SelectState, window: &mut Window, cx: &mut App) {
    state.open.set(false);
    state.trigger.focus(window, cx);
    window.refresh();
}

impl<T: Clone + PartialEq + 'static> RenderOnce for Select<T> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window
            .use_keyed_state(self.id.clone(), cx, |_, cx| SelectState {
                trigger: focus::ButtonFocus::new(cx),
                list: cx.focus_handle(),
                slot: AnchorSlot::default(),
                open: Rc::new(Cell::new(false)),
                active: Rc::new(Cell::new(0)),
                keyboard: Rc::new(Cell::new(false)),
            })
            .read(cx)
            .clone();
        let look = self.look;
        let id = self.id;
        let open = state.open.get() && !self.disabled;
        let rotation = look.chevron_turn.map_or(0., |turn| {
            crate::transition::value(
                ElementId::NamedChild(std::sync::Arc::new(id.clone()), "rotation".into()),
                if open { std::f32::consts::PI } else { 0. },
                turn,
                window,
                cx,
            )
        });
        let selected = self
            .options
            .iter()
            .position(|option| option.value == self.selected);
        let options = self.options;
        let (trigger_label, trigger_icon) = match selected {
            Some(index) => (options[index].label.clone(), options[index].icon.clone()),
            None => (SharedString::default(), None),
        };
        let values: Rc<Vec<T>> = Rc::new(options.iter().map(|o| o.value.clone()).collect());
        let ring = state
            .trigger
            .is_focus_visible(window)
            .then(|| focus::ring(look.radius, px(0.), look.ring));
        let change = self.on_change.filter(|_| !self.disabled);
        let trigger = div()
            .id(id.clone())
            .debug_selector(|| format!("{id}-trigger"))
            .named(
                Role::ComboBox,
                SharedString::from(format!("{}: {trigger_label}", self.label)),
            )
            .aria_expanded(open)
            .track_button(&state.trigger)
            .relative()
            .children(locator(
                cx,
                if self.disabled {
                    Target::Surface
                } else {
                    Target::Press
                },
                Some(id.to_string().into()),
                format!("{}: {trigger_label}", self.label).into(),
            ))
            .w_full()
            .flex()
            .items_center()
            .justify_between()
            .gap(look.gap)
            .rounded(look.radius)
            .when_some(look.border, |trigger, border| {
                trigger.border_1().border_color(border)
            })
            .bg(look.fill)
            .pl(look.padding_left)
            .pr(look.padding_right)
            .py(look.padding_y)
            .when_some(look.height, |trigger, height| trigger.h(height))
            .text_step(look.text_size)
            .font_weight(look.weight)
            .text_color(look.ink)
            .child(state.slot.probe())
            .children(ring)
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .when_some(trigger_icon, |label, icon| label.child(icon_box(icon())))
                    .child(div().min_w_0().truncate().child(trigger_label)),
            )
            .child(
                Icon::new(HugeIcon::ChevronDown, look.chevron, look.chevron_ink).rotate(rotation),
            );
        let trigger = match self.disabled {
            true => trigger.opacity(OPACITY.disabled),
            false => {
                let hover_border = look.hover_border;
                let hover_fill = look.hover_fill;
                let toggle = state.clone();
                trigger
                    .cursor_pointer()
                    .hover(move |style| {
                        let style = match hover_border {
                            Some(border) => style.border_color(border),
                            None => style,
                        };
                        match hover_fill {
                            Some(fill) => style.bg(fill),
                            None => style,
                        }
                    })
                    .on_click(move |event, window, cx| {
                        toggle
                            .keyboard
                            .set(matches!(event, gpui::ClickEvent::Keyboard(_)));
                        if toggle.open.get() {
                            close(&toggle, window, cx);
                            return;
                        }
                        toggle.open.set(true);
                        toggle.active.set(selected.unwrap_or(0));
                        window.focus(&toggle.list, cx);
                        window.refresh();
                    })
            }
        };
        let popover = open.then(|| {
            let active = state.active.get();
            let row_theme = Theme {
                text: look.option_ink,
                text_tertiary: look.chevron_ink,
                fill_selected: look.option_selected,
                fill_subtle: look.option_hover,
                ..look.picker_theme
            };
            let count = options.len();
            let option_keys = options
                .iter()
                .enumerate()
                .map(|(index, option)| SharedString::from(format!("{index}:{}", option.label)))
                .collect();
            let row_id = id.clone();
            let row_state = state.clone();
            let row_change = change.clone();
            let rows = PickerList::new(
                SharedString::from(format!("{id}-options")),
                option_keys,
                Some(active),
                px(30.),
                move |index, _, cx| {
                    let option = options[index].clone();
                    let id = row_id.clone();
                    let state = &row_state;
                    let change = &row_change;
                    let is_selected = Some(index) == selected;
                    let highlighted = index == active;
                    let pick = change.clone();
                    let hover = state.clone();
                    let picked = state.clone();
                    let value = option.value;
                    picker_line_row(
                        ElementId::NamedInteger(
                            SharedString::from(format!("{id}-option")),
                            index as u64,
                        ),
                        Role::ListBoxOption,
                        option.label.clone(),
                        if highlighted && state.keyboard.get() {
                            PickerRowState::KeyboardActive
                        } else {
                            PickerRowState::Idle
                        },
                        &row_theme,
                    )
                    .debug_selector({
                        let id = id.clone();
                        move || format!("{id}-option-{index}")
                    })
                    .named(Role::ListBoxOption, option.label.clone())
                    .aria_selected(is_selected)
                    .relative()
                    .children(locator(
                        cx,
                        Target::Press,
                        Some(format!("{id}-option-{index}").into()),
                        option.label.clone(),
                    ))
                    .child(picker_mark(div().children(option.icon.map(|icon| icon()))))
                    .child(picker_label(option.label))
                    .child(picker_check(is_selected, &row_theme))
                    .on_mouse_move(move |_, window, _| {
                        if hover.keyboard.replace(false) || hover.active.get() != index {
                            hover.active.set(index);
                            window.refresh();
                        }
                    })
                    .on_click(move |_, window, cx| {
                        close(&picked, window, cx);
                        if let Some(pick) = pick.as_ref() {
                            pick(&value, window, cx);
                        }
                    })
                    .into_any_element()
                },
            )
            .scrollbar_colors(crate::scrollbar::ScrollbarColors::minicode(
                &look.picker_theme,
            ));
            let keys = state.clone();
            let keys_change = change.clone();
            let keys_values = values.clone();
            let dismiss = state.clone();
            Popover::new(
                SharedString::from(format!("{id}-popover")),
                Anchor::Slot(state.slot.clone()),
            )
            .options(PopoverOptions {
                side: Side::Bottom,
                align: Align::End,
                viewport_margin: px(4.),
                width: Some(look.list_width),
                max_height: Some(look.list_max_height),
                ..PopoverOptions::default()
            })
            .surface(look.surface.clone())
            .on_dismiss(move |_: Dismiss, window, cx| close(&dismiss, window, cx))
            .child(
                div()
                    .id(SharedString::from(format!("{id}-list")))
                    .relative()
                    .children(surface(cx, format!("{id}-list"), self.label.clone()))
                    .named(Role::ListBox, self.label.clone())
                    .track_focus(&state.list)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(rows)
                    .on_key_down(move |event: &KeyDownEvent, window, cx| {
                        keys.keyboard.set(true);
                        let last = count.saturating_sub(1);
                        let active = keys.active.get();
                        match event.keystroke.key.as_str() {
                            "down" => keys.active.set((active + 1).min(last)),
                            "up" => keys.active.set(active.saturating_sub(1)),
                            "home" => keys.active.set(0),
                            "end" => keys.active.set(last),
                            "enter" | "tab" => {
                                close(&keys, window, cx);
                                if let (Some(pick), Some(value)) =
                                    (keys_change.as_ref(), keys_values.get(active))
                                {
                                    pick(value, window, cx);
                                }
                            }
                            "escape" => close(&keys, window, cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                        window.refresh();
                    }),
            )
        });
        div()
            .relative()
            .map(|select| match self.width {
                Some(width) => select.w(width),
                None => select.max_w(look.max_width),
            })
            .child(trigger)
            .children(popover)
    }
}
