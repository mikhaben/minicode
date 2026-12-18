use gpui::{
    AnyElement, App, Bounds, ClickEvent, Div, Element, ElementId, FontWeight, GlobalElementId,
    Hsla, InspectorElementId, Interactivity, IntoElement, LayoutId, ParentElement, Pixels, Role,
    SharedString, Stateful, StyleRefinement, Styled, Window, div, prelude::*, px,
};
use minicode_theme::MiniTokens;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_12, PX_13, PX_14, PX_15, TypeScaled};
use minicode_ui::{Icon, LucideIcon};

use super::ui::caption;
use crate::pressable::Pressable;
use crate::states::ring;

pub const CELL_MIN_HEIGHT: f32 = 66.;
const CELL_GAP: f32 = 16.;
const CELL_PAD_X: f32 = 16.;
const CELL_PAD_Y: f32 = 8.;
const DIVIDER_INSET: f32 = 16.;
const TEXT_GAP: f32 = 2.;
const TITLE_WEIGHT: FontWeight = FontWeight(560.);
const TILE: f32 = 40.;
const TILE_ICON: f32 = 19.;
const BRAND_PAD: f32 = 5.;
const BUTTON_HEIGHT: f32 = 36.;
const REGULAR_HEIGHT: f32 = 48.;
const BUTTON_WEIGHT: FontWeight = FontWeight(620.);
const BUTTON_ICON: f32 = 17.;
const DANGER_HEIGHT: f32 = 50.;
const DANGER_TINT: f32 = 0.09;
const DANGER_HOVER_TINT: f32 = 0.15;
const DISABLED_OPACITY: f32 = 0.6;
const CHOICE_ICON: f32 = 15.;
const STATUS_WEIGHT: FontWeight = FontWeight(600.);
const HINT_LINE: f32 = 1.5;
const TAG_HEIGHT: f32 = 24.;
const TAG_PAD_X: f32 = 10.;

pub fn cell(id: impl Into<SharedString>, look: &MiniTokens) -> Stateful<Div> {
    let id = id.into();
    let selector = id.clone();
    div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .relative()
        .flex()
        .items_center()
        .gap(px(CELL_GAP))
        .w_full()
        .min_h(px(CELL_MIN_HEIGHT))
        .px(px(CELL_PAD_X))
        .py(px(CELL_PAD_Y))
        .text_color(look.ink)
}

pub fn pressed_cell(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    look: &MiniTokens,
) -> Stateful<Div> {
    let hover = look.raised;
    cell(id, look)
        .named(Role::Button, label.into())
        .pressable(look)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
}

pub fn cell_text(title: impl IntoElement, detail: Option<SharedString>, look: &MiniTokens) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(TEXT_GAP))
        .child(
            div()
                .text_step(PX_15)
                .font_weight(TITLE_WEIGHT)
                .text_color(look.ink)
                .child(title),
        )
        .children(detail.map(|detail| div().text_step(PX_13).text_color(look.ink3).child(detail)))
}

pub fn tile(icon: LucideIcon, look: &MiniTokens) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(TILE))
        .rounded(look.r_sm)
        .bg(look.sunk)
        .child(Icon::new(icon, px(TILE_ICON), look.ink))
}

pub fn brand(mark: AnyElement, look: &MiniTokens) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(TILE))
        .p(px(BRAND_PAD))
        .rounded(look.r_sm)
        .bg(look.sunk)
        .child(mark)
}

pub fn end(look: &MiniTokens) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .text_step(PX_14)
        .text_color(look.ink3)
}

pub fn cells<E>(rows: impl IntoIterator<Item = E>, look: &MiniTokens) -> Div
where
    E: Styled + ParentElement + IntoElement,
{
    let rows: Vec<E> = rows.into_iter().collect();
    let last = rows.len().saturating_sub(1);
    let radius = look.r_lg;
    let line = look.line;
    div()
        .flex()
        .flex_col()
        .rounded(radius)
        .bg(look.surface)
        .shadow(vec![ring(look.line, 1., false)])
        .children(rows.into_iter().enumerate().map(move |(index, row)| {
            let row = if index == 0 {
                row.rounded_t(radius)
            } else {
                row
            };
            let row = if index == last {
                row.rounded_b(radius)
            } else {
                row
            };
            if index == 0 {
                return row;
            }
            row.child(
                div()
                    .absolute()
                    .top_0()
                    .left(px(DIVIDER_INSET))
                    .right(px(DIVIDER_INSET))
                    .h(px(1.))
                    .bg(line),
            )
        }))
}

pub fn group<E>(
    title: Option<SharedString>,
    rows: impl IntoIterator<Item = E>,
    look: &MiniTokens,
) -> Div
where
    E: Styled + ParentElement + IntoElement,
{
    div()
        .flex()
        .flex_col()
        .gap_2()
        .children(title.map(|title| caption(title, look)))
        .child(cells(rows, look))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Quiet,
    Ghost,
    Danger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Small,
    Regular,
}

pub struct Control {
    inner: Stateful<Div>,
    enabled: bool,
}

impl Control {
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        if self.enabled {
            self.inner = self.inner.on_click(handler);
        }
        self
    }
}

impl Styled for Control {
    fn style(&mut self) -> &mut StyleRefinement {
        self.inner.style()
    }
}

impl ParentElement for Control {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.inner.extend(elements);
    }
}

impl InteractiveElement for Control {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.inner.interactivity()
    }
}

impl StatefulInteractiveElement for Control {}

impl IntoElement for Control {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Control {
    type RequestLayoutState = <Stateful<Div> as Element>::RequestLayoutState;
    type PrepaintState = <Stateful<Div> as Element>::PrepaintState;

    fn id(&self) -> Option<ElementId> {
        Element::id(&self.inner)
    }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        self.inner.source_location()
    }
    fn a11y_role(&self) -> Option<Role> {
        self.inner.a11y_role()
    }
    fn write_a11y_info(&self, node: &mut gpui::accesskit::Node) {
        self.inner.write_a11y_info(node);
        if !self.enabled {
            node.set_disabled();
        }
    }
    fn a11y_synthetic_children(
        &mut self,
        prepaint: &mut Self::PrepaintState,
        builder: &mut gpui::A11ySubtreeBuilder,
    ) {
        Element::a11y_synthetic_children(&mut self.inner, prepaint, builder);
    }
    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.inner.request_layout(id, inspector_id, window, cx)
    }
    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.inner
            .prepaint(id, inspector_id, bounds, state, window, cx)
    }
    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.inner
            .paint(id, inspector_id, bounds, state, prepaint, window, cx);
    }
}

pub fn button(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    icon: Option<LucideIcon>,
    (tone, size): (Tone, Size),
    enabled: bool,
    look: &MiniTokens,
) -> Control {
    let id = id.into();
    let selector = id.clone();
    let label = label.into();
    let (fill, hover, ink) = match tone {
        Tone::Quiet => (Some(look.sunk), Some(look.sunk2), look.ink),
        Tone::Ghost => (None, Some(look.sunk), look.ink2),
        Tone::Danger => (
            Some(look.attn.opacity(DANGER_TINT)),
            Some(look.attn.opacity(DANGER_HOVER_TINT)),
            look.attn,
        ),
    };
    let inner = div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .named(Role::Button, label.clone())
        .when(enabled, |button| button.pressable(look))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap_2()
        .map(|button| match (tone, size) {
            (Tone::Danger, _) => button.h(px(DANGER_HEIGHT)).px_5().rounded(look.r),
            (_, Size::Regular) => button.h(px(REGULAR_HEIGHT)).px_5().rounded_full(),
            (Tone::Ghost, Size::Small) => button.h(px(BUTTON_HEIGHT)).px_3().rounded_full(),
            (Tone::Quiet, Size::Small) => button.h(px(BUTTON_HEIGHT)).px_4().rounded_full(),
        })
        .text_step(if size == Size::Small { PX_13 } else { PX_14 })
        .font_weight(BUTTON_WEIGHT)
        .text_color(ink)
        .when_some(fill, |button, fill| button.bg(fill))
        .when(enabled, |button| {
            button.cursor_pointer().when_some(hover, |button, hover| {
                button.hover(move |style| style.bg(hover))
            })
        })
        .when(!enabled, |button| {
            button.cursor_default().opacity(DISABLED_OPACITY)
        })
        .children(icon.map(|icon| Icon::new(icon, px(BUTTON_ICON), ink)))
        .child(label);
    Control { inner, enabled }
}

pub fn choice(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    enabled: bool,
    look: &MiniTokens,
) -> Control {
    let control = value_pill(id, label, value, enabled, look);
    let inner = control.inner.child(Icon::new(
        LucideIcon::ChevronsUpDown,
        px(CHOICE_ICON),
        look.ink3,
    ));
    Control { inner, ..control }
}

pub fn value_pill(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    value: impl Into<SharedString>,
    enabled: bool,
    look: &MiniTokens,
) -> Control {
    let id = id.into();
    let selector = id.clone();
    let hover = look.sunk2;
    let inner = div()
        .id(id)
        .debug_selector(move || selector.to_string())
        .named(Role::Button, label.into())
        .when(enabled, |choice| choice.pressable(look))
        .flex()
        .flex_none()
        .items_center()
        .gap_2()
        .h(px(BUTTON_HEIGHT))
        .pl_4()
        .pr_3()
        .rounded_full()
        .bg(look.sunk)
        .text_step(PX_14)
        .font_weight(TITLE_WEIGHT)
        .text_color(look.ink)
        .when(enabled, |choice| {
            choice.cursor_pointer().hover(move |style| style.bg(hover))
        })
        .when(!enabled, |choice| {
            choice.cursor_default().opacity(DISABLED_OPACITY)
        })
        .child(value.into());
    Control { inner, enabled }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    Needs,
    Done,
}

pub fn status(label: impl Into<SharedString>, status: Status, look: &MiniTokens) -> Div {
    div()
        .flex_none()
        .text_step(PX_12)
        .font_weight(STATUS_WEIGHT)
        .text_color(match status {
            Status::Running => look.accent,
            Status::Needs => look.attn,
            Status::Done => look.ink3,
        })
        .child(label.into())
}

pub fn tag(label: impl Into<SharedString>, ink: Hsla, fill: Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(TAG_HEIGHT))
        .px(px(TAG_PAD_X))
        .rounded_full()
        .bg(fill)
        .text_step(PX_12)
        .font_weight(STATUS_WEIGHT)
        .text_color(ink)
        .child(label.into())
}

pub fn hint(text: impl Into<SharedString>, look: &MiniTokens) -> Div {
    div()
        .px_4()
        .text_step(PX_13.with_leading(HINT_LINE))
        .text_color(look.ink3)
        .child(text.into())
}

pub fn note(text: impl Into<SharedString>, look: &MiniTokens) -> Div {
    div()
        .flex()
        .items_center()
        .gap_3()
        .py_3()
        .pr_3()
        .pl_4()
        .rounded(look.r_lg)
        .bg(look.surface)
        .shadow(vec![ring(look.line, 1., false)])
        .text_step(PX_14)
        .text_color(look.attn)
        .child(text.into())
}

pub fn actions() -> Div {
    div().flex().flex_wrap().items_center().gap_2()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, Render, TestAppContext, Window};
    use std::{cell::Cell, rc::Rc};

    struct Controls {
        enabled: bool,
        clicks: Rc<Cell<usize>>,
    }

    impl Render for Controls {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let look = minicode_ui::minibot_tokens(cx);
            let clicked = self.clicks.clone();
            let chosen = self.clicks.clone();
            div()
                .flex()
                .child(
                    button(
                        "button",
                        "Refresh",
                        None,
                        (Tone::Quiet, Size::Small),
                        self.enabled,
                        look,
                    )
                    .on_click(move |_, _, _| clicked.set(clicked.get() + 1)),
                )
                .child(
                    choice("choice", "Archive after", "Never", self.enabled, look)
                        .on_click(move |_, _, _| chosen.set(chosen.get() + 1)),
                )
        }
    }

    #[gpui::test]
    fn disabled_buttons_and_choices_ignore_clicks_and_keyboard(cx: &mut TestAppContext) {
        cx.update(|cx| {
            cx.set_global(minicode_theme::minibot_tokens(
                minicode_theme::MiniMode::Night,
            ))
        });
        let clicks = Rc::new(Cell::new(0));
        let (view, cx) = cx.add_window_view(|window, _| {
            window.activate_window();
            Controls {
                enabled: false,
                clicks: clicks.clone(),
            }
        });
        cx.simulate_a11y_activation();
        cx.run_until_parked();
        for enabled in [false, true] {
            let look = minicode_theme::minibot_tokens(minicode_theme::MiniMode::Night);
            for mut control in [
                button(
                    "button",
                    "Refresh",
                    None,
                    (Tone::Quiet, Size::Small),
                    enabled,
                    &look,
                ),
                choice("choice", "Archive after", "Never", enabled, &look),
            ] {
                let mut node = gpui::accesskit::Node::new(Role::Button);
                control.write_a11y_info(&mut node);
                assert_eq!(node.is_disabled(), !enabled);
                if !enabled {
                    assert_eq!(control.style().mouse_cursor, Some(gpui::CursorStyle::Arrow));
                }
            }
            view.update(cx, |view, cx| {
                view.enabled = enabled;
                cx.notify();
            });
            cx.run_until_parked();
            cx.update(|window, _| {
                assert_eq!(
                    minicode_ui::a11y::Tree::read(window)
                        .expect("tree")
                        .tab_stop_count(),
                    if enabled { 2 } else { 0 }
                )
            });
            let before = clicks.get();
            for id in ["button", "choice"] {
                let bounds = cx.debug_bounds(id).expect("control bounds");
                cx.simulate_click(bounds.center(), gpui::Modifiers::none());
                cx.update(|window, cx| window.focus_next(cx));
                cx.simulate_keystrokes("enter");
                cx.simulate_event(gpui::KeyUpEvent {
                    keystroke: gpui::Keystroke::parse("enter").expect("enter"),
                });
                cx.run_until_parked();
            }
            assert_eq!(clicks.get() - before, if enabled { 4 } else { 0 });
        }
    }
}
