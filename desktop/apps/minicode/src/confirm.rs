use std::time::Instant;

use gpui::{
    AnyElement, App, Context, EventEmitter, FocusHandle, Focusable, IntoElement, KeyDownEvent,
    ParentElement, PromptResponse, Render, SharedString, Styled, Window, div, prelude::*, px,
};
use minicode_theme::Theme;
use minicode_ui::Button;
use minicode_ui::modal::{Modal, ModalFocus, Motion, Phase};
use minicode_ui::step_dialog::{DialogLook, StepDialog};
use minicode_ui::type_scale::{PX_13, TextStep, TypeScaled};

pub const CANCEL: &str = "Cancel";
const BODY_TEXT: TextStep = PX_13;
const BODY_LINE: f32 = 21.;

pub struct Confirm {
    pub id: &'static str,
    pub title: SharedString,
    pub body: SharedString,
    pub confirm_label: SharedString,
    pub danger: bool,
    pub busy: bool,
    pub confirm_focused: bool,
    pub since: Instant,
}

pub fn confirm_dialog(
    confirm: &Confirm,
    focus: &ModalFocus,
    theme: &Theme,
    on_confirm: Option<impl Fn(&mut Window, &mut App) + Clone + 'static>,
    on_cancel: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    confirm_dialog_with(confirm, Vec::new(), focus, theme, on_confirm, on_cancel)
}

pub fn confirm_dialog_with(
    confirm: &Confirm,
    extra: Vec<AnyElement>,
    focus: &ModalFocus,
    theme: &Theme,
    on_confirm: Option<impl Fn(&mut Window, &mut App) + Clone + 'static>,
    on_cancel: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let modal = Modal {
        id: confirm.id.into(),
        scrim: theme.scrim,
        ease: minicode_theme::MOTION.ease,
        motion: Motion::Lift,
        blur: None,
        phase: Phase::Entering,
        opening: 0,
    };
    let busy = confirm.busy;
    let dismiss = {
        let cancel = on_cancel.clone();
        move |window: &mut Window, cx: &mut App| {
            if !busy {
                cancel(window, cx)
            }
        }
    };
    let mut dialog = StepDialog::new(
        confirm.id,
        confirm.title.clone(),
        Vec::new(),
        0,
        DialogLook::minicode(theme, 1.),
        modal,
        focus,
        dismiss,
    )
    .child(
        div()
            .text_step(BODY_TEXT)
            .line_height(px(BODY_LINE))
            .text_color(theme.text_secondary)
            .child(confirm.body.clone()),
    )
    .children(extra);
    let enter = on_confirm
        .clone()
        .filter(|_| confirm.confirm_focused && !busy);
    dialog = match on_confirm {
        Some(run) => {
            let cancel = on_cancel.clone();
            dialog
                .back(
                    Button::ghost(format!("{}-cancel", confirm.id), CANCEL)
                        .disabled(busy)
                        .on_click(move |_, window, cx| cancel(window, cx)),
                )
                .next(
                    Button::primary(
                        format!("{}-confirm", confirm.id),
                        confirm.confirm_label.clone(),
                    )
                    .danger(confirm.danger)
                    .disabled(busy)
                    .on_click(move |_, window, cx| run(window, cx)),
                )
        }
        None => {
            let cancel = on_cancel.clone();
            dialog.next(
                Button::primary(format!("{}-ok", confirm.id), "OK")
                    .on_click(move |_, window, cx| cancel(window, cx)),
            )
        }
    };
    div()
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "enter"
                && let Some(run) = &enter
            {
                cx.stop_propagation();
                run(window, cx);
            }
        })
        .child(dialog)
        .into_any_element()
}

pub fn draw_prompts_as_dialogs(cx: &mut App) {
    cx.set_prompt_builder(|_, message, detail, answers, handle, window, cx| {
        let focus = ModalFocus::new(cx);
        let dialog = cx.new(|cx| PromptDialog {
            title: message.to_owned().into(),
            body: detail.map(|detail| detail.to_owned().into()),
            answers: answers
                .iter()
                .map(|answer| answer.label().clone())
                .collect(),
            focus: focus.clone(),
            root: cx.focus_handle(),
        });
        let prompt = handle.with_view(dialog, window, cx);
        focus.focus(window, cx);
        prompt
    });
}

struct PromptDialog {
    title: SharedString,
    body: Option<SharedString>,
    answers: Vec<SharedString>,
    focus: ModalFocus,
    root: FocusHandle,
}

impl EventEmitter<PromptResponse> for PromptDialog {}

impl Focusable for PromptDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.root.clone()
    }
}

impl Render for PromptDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.try_global::<Theme>().copied().unwrap_or_else(|| {
            let appearance = cx
                .try_global::<crate::settings::appearance::Preferences>()
                .map(|prefs| prefs.tint())
                .unwrap_or(minicode_theme::DEFAULT_APPEARANCE);
            minicode_theme::derive_theme(&appearance)
        });
        let way_out = self.answers.len().saturating_sub(1);
        let answer = |index: usize| {
            let view = cx.entity().downgrade();
            move |_: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |_, cx| cx.emit(PromptResponse(index)));
            }
        };
        let modal = Modal {
            id: "prompt".into(),
            scrim: theme.scrim,
            ease: minicode_theme::MOTION.ease,
            motion: Motion::Lift,
            blur: None,
            phase: Phase::Entering,
            opening: 0,
        };
        let mut dialog = StepDialog::new(
            "prompt",
            self.title.clone(),
            Vec::new(),
            0,
            DialogLook::minicode(&theme, 1.),
            modal,
            &self.focus,
            answer(way_out),
        )
        .children(self.body.clone().map(|body| {
            div()
                .text_step(BODY_TEXT)
                .line_height(px(BODY_LINE))
                .text_color(theme.text_secondary)
                .child(body)
        }));
        if way_out > 0 {
            let back = answer(way_out);
            dialog = dialog.back(
                Button::ghost("prompt-answer-1", self.answers[way_out].clone())
                    .on_click(move |_, window, cx| back(window, cx)),
            );
        }
        let next = answer(0);
        let enter = answer(0);
        dialog = dialog.next(
            Button::primary(
                "prompt-answer-0",
                self.answers.first().cloned().unwrap_or_else(|| "OK".into()),
            )
            .on_click(move |_, window, cx| next(window, cx)),
        );
        div()
            .track_focus(&self.root)
            .size_full()
            .on_key_down(move |event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "enter" {
                    cx.stop_propagation();
                    enter(window, cx);
                }
            })
            .child(dialog)
    }
}

#[cfg(test)]
mod tests;
