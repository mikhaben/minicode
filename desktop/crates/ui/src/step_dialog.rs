use crate::focus::ButtonStop;
use crate::type_scale::{PX_12, PX_13, PX_15, PX_20, TextStep, TypeScaled};
use std::rc::Rc;

use gpui::{
    AnyElement, App, BoxShadow, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, RenderOnce, Role, SharedString, StatefulInteractiveElement,
    Styled, Window, div, prelude::FluentBuilder, px,
};
use minicode_theme::{MiniTokens, RADIUS_DESKTOP, SHADOW_DIALOG, Theme};

use crate::a11y::Named;
use crate::backdrop::{Backdrop, backdrop};
use crate::icon::{HugeIcon, Icon};
use crate::modal::{Modal, ModalFocus, modal};

#[derive(Clone, Debug, PartialEq)]
pub struct DialogLook {
    pub width: Pixels,
    pub top: Option<f32>,
    pub radius: Pixels,
    pub fill: Hsla,
    pub frost: Option<Backdrop>,
    pub border: Hsla,
    pub shadow: Vec<BoxShadow>,
    pub padding_x: Pixels,
    pub padding_top: Pixels,
    pub padding_bottom: Pixels,
    pub gap: Pixels,
    pub title_size: TextStep,
    pub title_weight: FontWeight,
    pub ink: Hsla,
    pub meta_size: TextStep,
    pub meta_ink: Hsla,
    pub close: Option<Pixels>,
    pub close_ink: Hsla,
    pub close_hover: Hsla,
    pub actions_split: bool,
    pub actions_gap: Pixels,
}

#[cfg(test)]
mod geometry_tests {
    use super::*;
    use gpui::{Context, Render, TestAppContext};

    struct DialogView {
        focus: ModalFocus,
        top: Option<f32>,
    }

    impl Render for DialogView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
            let mut look = DialogLook::minicode(&theme, 1.);
            look.top = self.top;
            StepDialog::new(
                "geometry-card",
                "Pair a machine",
                vec![],
                0,
                look,
                Modal {
                    id: "geometry".into(),
                    scrim: theme.bg,
                    ease: [0., 0., 1., 1.],
                    motion: crate::modal::Motion::None,
                    blur: None,
                    phase: crate::modal::Phase::Entering,
                    opening: 0,
                },
                &self.focus,
                |_, _| {},
            )
            .child(div().h(px(80.)).child("Address"))
            .next(div().h(px(28.)).child("Continue"))
        }
    }

    #[gpui::test]
    fn positioned_and_centered_dialogs_keep_their_intrinsic_height(cx: &mut TestAppContext) {
        for top in [Some(0.1), None] {
            let (_, cx) = cx.add_window_view(|_, cx| DialogView {
                focus: ModalFocus::new(cx),
                top,
            });
            cx.run_until_parked();
            let card = cx
                .debug_bounds("geometry-card")
                .expect("dialog card bounds");
            let viewport = cx.update(|window, _| window.viewport_size());
            assert!(
                card.size.height < px(240.),
                "intrinsic dialog, not viewport height: {card:?}"
            );
            let expected = top.map_or((viewport.height - card.size.height) / 2., |top| {
                viewport.height * top
            });
            assert!(
                (card.origin.y - expected).abs() <= px(1.),
                "{card:?} at {expected:?}"
            );
        }
    }

    #[gpui::test]
    fn a_minicode_dialog_opens_centered_in_the_window(cx: &mut TestAppContext) {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        let top = DialogLook::minicode(&theme, 1.).top;
        let (_, cx) = cx.add_window_view(|_, cx| DialogView {
            focus: ModalFocus::new(cx),
            top,
        });
        cx.run_until_parked();
        let card = cx
            .debug_bounds("geometry-card")
            .expect("dialog card bounds");
        let viewport = cx.update(|window, _| window.viewport_size());
        let centered = (viewport.height - card.size.height) / 2.;
        assert!(
            (card.origin.y - centered).abs() <= px(1.),
            "{card:?} should sit at {centered:?}, the middle of a {viewport:?} window"
        );
    }
}

impl DialogLook {
    pub const STEP_FLOW_TOP: f32 = 0.22;

    pub fn minicode(theme: &Theme, frost_opacity: f32) -> Self {
        Self {
            width: px(560.),
            top: None,
            radius: RADIUS_DESKTOP.xl,
            fill: theme.bg.opacity(frost_opacity),
            frost: Some(Backdrop::MINICODE_FROST),
            border: theme.stroke_control,
            shadow: vec![SHADOW_DIALOG],
            padding_x: px(16.),
            padding_top: px(12.),
            padding_bottom: px(16.),
            gap: px(12.),
            title_size: PX_15,
            title_weight: FontWeight::SEMIBOLD,
            ink: theme.text,
            meta_size: PX_12,
            meta_ink: theme.text_tertiary,
            close: Some(px(28.)),
            close_ink: theme.text_tertiary,
            close_hover: theme.fill_hover,
            actions_split: false,
            actions_gap: px(8.),
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        let mut shadow = tokens.shadow_lg.clone();
        shadow.push(BoxShadow {
            color: tokens.line,
            offset: gpui::point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: false,
        });
        Self {
            width: px(420.),
            top: None,
            radius: tokens.r_xl,
            fill: tokens.overlay,
            frost: None,
            border: gpui::transparent_black(),
            shadow,
            padding_x: px(24.),
            padding_top: px(24.),
            padding_bottom: px(16.),
            gap: px(16.),
            title_size: PX_20,
            title_weight: FontWeight::SEMIBOLD,
            ink: tokens.ink,
            meta_size: PX_13,
            meta_ink: tokens.ink3,
            close: None,
            close_ink: tokens.ink3,
            close_hover: tokens.sunk2,
            actions_split: true,
            actions_gap: px(8.),
        }
    }
}

pub fn step_meta(steps: &[SharedString], current: usize) -> SharedString {
    match steps.get(current) {
        Some(name) => format!("{} of {} · {name}", current + 1, steps.len()).into(),
        None => SharedString::default(),
    }
}

type DismissHandler = Rc<dyn Fn(&mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct StepDialog {
    id: ElementId,
    title: SharedString,
    steps: Vec<SharedString>,
    current: usize,
    look: DialogLook,
    modal: Modal,
    focus: ModalFocus,
    on_dismiss: DismissHandler,
    body: Vec<AnyElement>,
    back: Option<AnyElement>,
    next: Option<AnyElement>,
}

impl StepDialog {
    #[expect(
        clippy::too_many_arguments,
        reason = "a step dialog takes its title, steps, position, look, modal, focus and dismiss handler"
    )]
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        steps: Vec<SharedString>,
        current: usize,
        look: DialogLook,
        modal: Modal,
        focus: &ModalFocus,
        on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            steps,
            current,
            look,
            modal,
            focus: focus.clone(),
            on_dismiss: Rc::new(on_dismiss),
            body: Vec::new(),
            back: None,
            next: None,
        }
    }

    pub fn back(mut self, back: impl IntoElement) -> Self {
        self.back = Some(back.into_any_element());
        self
    }

    pub fn next(mut self, next: impl IntoElement) -> Self {
        self.next = Some(next.into_any_element());
        self
    }
}

impl ParentElement for StepDialog {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.body.extend(elements);
    }
}

impl RenderOnce for StepDialog {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = self.look;
        let id = self.id;
        let meta = step_meta(&self.steps, self.current);
        let dismiss = self.on_dismiss.clone();
        let close = look.close.map(|side| {
            let dismiss = dismiss.clone();
            let hover = look.close_hover;
            div()
                .id(SharedString::from(format!("{id}-close")))
                .debug_selector(|| format!("{id}-close"))
                .named(Role::Button, "Close")
                .button_stop()
                .size(side)
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(RADIUS_DESKTOP.sm)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .child(Icon::new(HugeIcon::X, px(14.), look.close_ink))
                .on_click(move |_, window, cx| dismiss(window, cx))
        });
        let actions = (self.back.is_some() || self.next.is_some()).then(|| {
            div().flex().gap(look.actions_gap).map(|row| {
                if look.actions_split {
                    row.children(
                        self.back
                            .into_iter()
                            .chain(self.next)
                            .map(|slot| div().flex_1().child(slot)),
                    )
                } else {
                    row.justify_end().children(self.back).children(self.next)
                }
            })
        });
        let card = div()
            .id(id.clone())
            .debug_selector(|| id.to_string())
            .named(Role::Dialog, self.title.clone())
            .relative()
            .w(look.width)
            .max_w(window.viewport_size().width - px(24.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(look.radius)
            .shadow(look.shadow)
            .map(|card| match look.frost {
                Some(frost) => card.child(backdrop(frost, look.fill, look.radius)),
                None => card.bg(look.fill),
            })
            .border_1()
            .border_color(look.border)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .gap(look.gap)
                    .px(look.padding_x)
                    .pt(look.padding_top)
                    .pb(look.padding_bottom)
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(8.))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex_1()
                                    .child(
                                        div()
                                            .text_step(look.title_size)
                                            .font_weight(look.title_weight)
                                            .text_color(look.ink)
                                            .child(self.title),
                                    )
                                    .when(!meta.is_empty(), |header| {
                                        header.child(
                                            div()
                                                .debug_selector(|| "step-meta".into())
                                                .mt(px(2.))
                                                .text_step(look.meta_size)
                                                .text_color(look.meta_ink)
                                                .child(meta),
                                        )
                                    }),
                            )
                            .children(close),
                    )
                    .children(self.body)
                    .children(actions),
            );
        let viewport = window.viewport_size();
        let placed = div()
            .size_full()
            .flex()
            .justify_center()
            .map(|frame| match look.top {
                Some(top) => frame.items_start().pt(viewport.height * top),
                None => frame.items_center(),
            });
        let dismiss = self.on_dismiss;
        modal(
            window,
            cx,
            self.modal,
            &self.focus,
            placed.child(card),
            move |window, cx| dismiss(window, cx),
        )
        .into_any_element()
    }
}
