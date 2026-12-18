use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, Context, Div, Entity, FontWeight, Hsla, IntoElement, MouseButton, ParentElement,
    Pixels, Role, SharedString, Stateful, Styled, TextRun, Window, canvas, div, prelude::*, px,
};
use minicode_theme::Theme;
use minicode_ui::AnchorSlot;
use minicode_ui::a11y::Named;
use minicode_ui::field::Field;
use minicode_ui::focus::{ButtonFocus, TracksButton};
use minicode_ui::type_scale::{PX_12_5, TypeScaled};

use super::{Composer, LINE_HEIGHT, TEXT_SIZE};

pub const PILL: &str = "composer-pill";
pub(crate) const PILL_RADIUS: f32 = 22.;
pub(super) const PILL_PAD: f32 = 6.;
const PILL_GAP: f32 = 6.;
const ROW_GAP: f32 = 2.;
const ONE_LINE_PAD_X: f32 = 4.;
const ONE_LINE_PAD_Y: f32 = 5.;
const MULTI_PAD_X: f32 = 8.;
const MULTI_PAD_TOP: f32 = 6.;
const MULTI_PAD_BOTTOM: f32 = 4.;
const SLOT_FALLBACK: f32 = 32.;
const GUESS_CHARS: usize = 48;
pub(crate) const EDIT_TINT: f32 = 0.08;
pub(crate) const EDIT_RIM: f32 = 0.55;
const BUTTON_HEIGHT: f32 = 26.;
const BUTTON_PAD_X: f32 = 12.;
pub(crate) const BUTTON_GAP: f32 = 6.;

#[derive(Default)]
pub(crate) struct PillSlots {
    frame: AnchorSlot,
    start: AnchorSlot,
    end: AnchorSlot,
    width: Rc<Cell<Option<Pixels>>>,
}

pub(crate) struct PillParts {
    pub one_line: bool,
    pub top: Vec<AnyElement>,
    pub start: Option<AnyElement>,
    pub field: AnyElement,
    pub end: AnyElement,
}

impl PillSlots {
    pub(crate) fn start_probe(&self) -> impl IntoElement + use<> {
        self.start.probe()
    }

    pub(crate) fn end_probe(&self) -> impl IntoElement + use<> {
        self.end.probe()
    }

    pub(crate) fn fits_one_line(&self, text: &str, has_start: bool, window: &Window) -> bool {
        if text.contains('\n') {
            return false;
        }
        if text.is_empty() {
            return true;
        }
        let Some(frame) = self.frame.bounds() else {
            return text.chars().count() < GUESS_CHARS;
        };
        let slot = |slot: &AnchorSlot| {
            slot.bounds()
                .map_or(px(SLOT_FALLBACK), |bounds| bounds.size.width)
        };
        let run = TextRun {
            len: text.len(),
            font: window.text_style().font(),
            color: Hsla::default(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let width = window
            .text_system()
            .shape_line(
                SharedString::from(text.to_owned()),
                TEXT_SIZE.px(),
                &[run],
                None,
            )
            .width;
        fits_beside(
            width,
            frame.size.width,
            if has_start { slot(&self.start) } else { px(0.) },
            slot(&self.end),
        )
    }

    pub(crate) fn lay_out(
        &self,
        frame: Stateful<Div>,
        parts: PillParts,
        theme: &Theme,
    ) -> AnyElement {
        let PillParts {
            one_line,
            top,
            start,
            field,
            end,
        } = parts;
        let measured = self.width.clone();
        let resized = canvas(
            move |bounds, window, _| {
                if measured.replace(Some(bounds.size.width)) != Some(bounds.size.width) {
                    minicode_ui::redraw::redraw_next_frame(window);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0();
        let frame = frame
            .p(px(PILL_PAD))
            .text_step(TEXT_SIZE)
            .line_height(px(LINE_HEIGHT))
            .text_color(theme.text)
            .child(self.frame.probe())
            .child(resized);
        if one_line {
            frame
                .flex()
                .items_center()
                .gap(px(PILL_GAP))
                .children(start)
                .child(field)
                .child(end)
                .into_any_element()
        } else {
            frame
                .flex()
                .flex_col()
                .gap(px(ROW_GAP))
                .child(div().children(top))
                .child(field)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(PILL_GAP))
                        .child(div().flex().children(start))
                        .child(end),
                )
                .into_any_element()
        }
    }
}

pub(crate) fn pill_field(id: &'static str, one_line: bool, field: &Entity<Field>) -> Stateful<Div> {
    let focused = field.clone();
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .min_w_0()
        .map(|wrapper| {
            if one_line {
                wrapper
                    .flex_1()
                    .px(px(ONE_LINE_PAD_X))
                    .my(px(-PILL_PAD))
                    .py(px(ONE_LINE_PAD_Y + PILL_PAD))
            } else {
                wrapper
                    .w_full()
                    .px(px(MULTI_PAD_X))
                    .pt(px(MULTI_PAD_TOP))
                    .pb(px(MULTI_PAD_BOTTOM))
            }
        })
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            let field = focused.read(cx);
            if !field.is_disabled() {
                window.focus(&gpui::Focusable::focus_handle(field, cx), cx);
            }
        })
        .child(field.clone())
}

pub fn fits_beside(text_width: Pixels, frame: Pixels, start: Pixels, end: Pixels) -> bool {
    text_width <= frame - px(2. * PILL_PAD + 2. * PILL_GAP + 2. * ONE_LINE_PAD_X) - start - end
}

pub(crate) fn pill_frame(id: &'static str, editing: bool, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .relative()
        .rounded(px(PILL_RADIUS))
        .bg(theme.surface_raise)
        .border_1()
        .border_color(if editing {
            theme.accent.opacity(EDIT_RIM)
        } else {
            theme.stroke_separator
        })
        .when(editing, |frame| {
            frame.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(PILL_RADIUS))
                    .bg(theme.accent.opacity(EDIT_TINT)),
            )
        })
}

pub(crate) fn pill_button(
    id: impl Into<SharedString>,
    label: &'static str,
    primary: bool,
    focus: &ButtonFocus,
    window: &Window,
    theme: &Theme,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    let selector = id.to_string();
    let (fill, ink, hover_fill, hover_ink): (Hsla, Hsla, Hsla, Hsla) = if primary {
        (
            theme.accent,
            theme.on_accent,
            theme.accent_hover,
            theme.on_accent,
        )
    } else {
        (
            theme.fill_control,
            theme.text_secondary,
            theme.fill_selected,
            theme.text,
        )
    };
    let ring = focus.is_focus_visible(window).then(|| {
        minicode_ui::focus::ring(minicode_theme::RADIUS_DESKTOP.pill, px(0.), theme.accent)
    });
    div()
        .id(id)
        .debug_selector(move || selector.clone())
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(BUTTON_HEIGHT))
        .px(px(BUTTON_PAD_X))
        .rounded_full()
        .bg(fill)
        .text_step(PX_12_5)
        .font_weight(if primary {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(ink)
        .whitespace_nowrap()
        .track_button(focus)
        .hover(move |button| button.bg(hover_fill).text_color(hover_ink))
        .named(Role::Button, label)
        .children(ring)
        .child(label)
}

impl Composer {
    fn one_line(&self, window: &Window, cx: &Context<Self>) -> bool {
        if !self.files.is_empty()
            || self.note.is_some()
            || self.has_inbox_card()
            || self.file_notice.is_some()
            || self.objective_error(cx).is_some()
        {
            return false;
        }
        self.pill
            .fits_one_line(self.field.read(cx).text(), true, window)
    }

    pub(super) fn render_pill(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *minicode_ui::theme(cx);
        let one_line = self.one_line(window, cx);
        let editing = self.is_editing();
        let start = self
            .inert_while_held(div().id("composer-start"))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(PILL_GAP))
            .child(self.pill.start_probe())
            .child(self.render_plus(window, cx))
            .children(self.render_draft_pill(cx))
            .children(self.render_objectives_pill(cx))
            .children(self.render_operator_pill(cx));
        let end = div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(BUTTON_GAP))
            .child(self.pill.end_probe())
            .children(editing.then(|| self.render_cancel_edit(window, cx)))
            .child(self.render_action(window, cx));
        let field = pill_field("composer-field", one_line, &self.field);
        let top: Vec<AnyElement> = self
            .render_inbox_card(cx)
            .into_iter()
            .chain(self.render_cards(true, window, cx))
            .chain(
                self.render_objective_error(&theme, cx)
                    .map(IntoElement::into_any_element),
            )
            .chain(self.render_note(cx).map(IntoElement::into_any_element))
            .chain(
                super::composer_files::notice(self.file_notice.as_deref(), &theme)
                    .map(IntoElement::into_any_element),
            )
            .collect();
        let top = vec![
            self.inert_while_held(div().id("composer-top"))
                .children(top)
                .into_any_element(),
        ];
        self.pill.lay_out(
            pill_frame(PILL, editing, &theme),
            PillParts {
                one_line,
                top,
                start: Some(start.into_any_element()),
                field: field.into_any_element(),
                end: end.into_any_element(),
            },
            &theme,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_stays_on_the_one_line_pill_only_while_it_fits_between_plus_and_send() {
        let (frame, start, end) = (px(600.), px(32.), px(32.));
        let room = 600. - 2. * PILL_PAD - 2. * PILL_GAP - 2. * ONE_LINE_PAD_X - 64.;
        assert!(fits_beside(px(room), frame, start, end));
        assert!(!fits_beside(px(room + 1.), frame, start, end));
        assert!(!fits_beside(px(room - 10.), frame, px(52.), end));
    }
}
