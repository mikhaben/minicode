use super::*;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::type_scale::TypeScaled;

fn text_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let (hover, ink) = (theme.fill_hover, theme.text);
    let ring = minicode_outline(theme);
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .named(gpui::Role::Button, label)
        .px(px(BUTTON_X))
        .py(px(BUTTON_Y))
        .rounded(RADIUS_DESKTOP.sm)
        .text_step(BUTTON_TEXT)
        .text_color(theme.text_secondary)
        .child(label)
        .when(!enabled, |button| button.opacity(DISABLED))
        .when(enabled, move |button| {
            button
                .cursor_pointer()
                .hover(move |button| button.bg(hover).text_color(ink))
                .reachable(ring)
        })
}

fn filled_button(
    id: &'static str,
    label: &'static str,
    enabled: bool,
    loading: bool,
    accent: bool,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    let (fill, ink, hover) = if accent {
        (theme.accent, theme.on_accent, theme.accent_hover)
    } else {
        (theme.fill_control, theme.text, theme.fill_strong)
    };
    let ring = minicode_outline(theme);
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .named(gpui::Role::Button, label)
        .flex()
        .items_center()
        .gap(px(BUTTON_GAP))
        .px(px(BUTTON_X))
        .py(px(BUTTON_Y))
        .rounded(RADIUS_DESKTOP.sm)
        .bg(fill)
        .text_color(ink)
        .text_step(BUTTON_TEXT)
        .font_weight(FontWeight::MEDIUM)
        .when(loading, |button| {
            button.child(spinner(format!("{id}-spinner"), SPINNER, ink))
        })
        .child(label)
        .when(!enabled, |button| button.opacity(DISABLED))
        .when(enabled, move |button| {
            button
                .cursor_pointer()
                .hover(move |button| button.bg(hover))
                .reachable(ring)
        })
}

impl BranchPicker {
    fn modal(id: &'static str, theme: &Theme) -> Modal {
        Modal {
            id: id.into(),
            scrim: theme.scrim,
            ease: MOTION.ease,
            motion: Motion::Lift,
            blur: None,
            phase: Phase::Entering,
            opening: 0,
        }
    }

    pub(super) fn create_dialog(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let creating = self.creating.as_ref()?;
        let name = creating.name.read(cx).text().trim().to_owned();
        let ready = !name.is_empty() && !self.busy;
        let modal = Self::modal("create-branch", theme);
        let entity = cx.weak_entity();
        let dismiss = move |_: &mut Window, cx: &mut App| {
            let _gone = entity.update(cx, |picker, cx| picker.cancel_create(cx));
        };
        let cancel = text_button(
            "create-branch-cancel",
            if self.busy { "Close" } else { "Cancel" },
            true,
            theme,
        )
        .on_click(cx.listener(|picker, _, _, cx| picker.cancel_create(cx)));
        let confirm = filled_button(
            "create-branch-confirm",
            "Create branch",
            ready,
            self.busy,
            true,
            theme,
        )
        .when(ready, |button| {
            button.on_click(
                cx.listener(move |picker, _, _, cx| picker.run(Pending::Create(name.clone()), cx)),
            )
        });
        let content = StepDialog::new(
            "create-branch",
            NEW_BRANCH,
            Vec::new(),
            0,
            DialogLook::minicode(theme, 1.),
            modal,
            &self.dialog_focus,
            dismiss,
        )
        .back(cancel)
        .next(confirm)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(BODY_GAP))
                .child(
                    div()
                        .text_step(BUTTON_TEXT)
                        .text_color(theme.text_tertiary)
                        .child("Create and check out a branch in this project."),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(LABEL_GAP))
                        .child(
                            div()
                                .text_step(BUTTON_TEXT)
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_secondary)
                                .child("Branch name"),
                        )
                        .child(
                            div()
                                .flex()
                                .h(px(FIELD_HEIGHT))
                                .items_center()
                                .rounded(RADIUS_DESKTOP.sm)
                                .border_1()
                                .border_color(theme.stroke_control)
                                .bg(theme.fill_subtle)
                                .px(px(FIELD_X))
                                .text_step(TEXT)
                                .when(self.busy, |field| field.opacity(LOADING_ALPHA))
                                .child(creating.name.clone()),
                        ),
                )
                .children(self.error.clone().map(|error| {
                    div()
                        .id("create-branch-error")
                        .role(gpui::Role::Alert)
                        .text_step(SMALL_TEXT)
                        .text_color(theme.failed)
                        .child(error)
                })),
        );
        Some(content.into_any_element())
    }

    pub(super) fn switch_dialog(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let blocked = self.blocked.as_ref()?;
        let busy = blocked.busy;
        let generating = self.generating.is_some();
        let idle = busy.is_none() && !generating;
        let generate_label = if generating {
            "Cancel commit message generation"
        } else {
            "Generate commit message"
        };
        let generate = div()
            .id("switch-branch-generate")
            .debug_selector(|| "switch-branch-generate".into())
            .group("switch-branch-generate")
            .named(gpui::Role::Button, generate_label)
            .tooltip(tooltip(generate_label))
            .absolute()
            .top(px(4.))
            .right(px(4.))
            .flex()
            .items_center()
            .justify_center()
            .size(px(20.))
            .rounded(RADIUS_DESKTOP.sm)
            .bg(theme.fill_control)
            .when(busy.is_none(), |button| {
                button
                    .cursor_pointer()
                    .reachable(minicode_outline(theme))
                    .hover(move |style| style.bg(theme.fill_strong))
                    .on_click(
                        cx.listener(|picker, _, window, cx| picker.generate_message(window, cx)),
                    )
            })
            .when(busy.is_some(), |button| button.opacity(DISABLED))
            .child(if generating {
                div()
                    .relative()
                    .child(
                        div()
                            .group_hover("switch-branch-generate", |style| style.invisible())
                            .child(spinner("switch-branch-generating", 14., theme.text)),
                    )
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .invisible()
                            .group_hover("switch-branch-generate", |style| style.visible())
                            .child(minicode_ui::icon::Icon::new(
                                HugeIcon::X,
                                px(14.),
                                theme.text,
                            )),
                    )
                    .into_any_element()
            } else {
                minicode_ui::icon::Icon::new(HugeIcon::WandSparkles, px(12.), theme.text)
                    .stroke(1.)
                    .into_any_element()
            });
        let can_commit = idle && !blocked.message.read(cx).text().trim().is_empty();
        let modal = Self::modal("switch-branch", theme);
        let entity = cx.weak_entity();
        let dismiss = move |_: &mut Window, cx: &mut App| {
            let _gone = entity.update(cx, |picker, cx| picker.cancel_blocked(cx));
        };
        let cancel = text_button(
            "switch-branch-cancel",
            if busy.is_some() { "Close" } else { "Cancel" },
            !generating,
            theme,
        )
        .on_click(cx.listener(|picker, _, _, cx| picker.cancel_blocked(cx)));
        let commit = filled_button(
            "switch-branch-commit",
            "Commit & switch",
            can_commit,
            busy == Some(Resolve::Commit),
            false,
            theme,
        )
        .when(can_commit, |button| {
            button.on_click(cx.listener(|picker, _, _, cx| picker.commit(cx)))
        });
        let stash = filled_button(
            "switch-branch-stash",
            "Stash & switch",
            idle,
            busy == Some(Resolve::Stash),
            true,
            theme,
        )
        .when(idle, |button| {
            button.on_click(cx.listener(|picker, _, _, cx| picker.stash(cx)))
        });
        let content = StepDialog::new(
            "switch-branch",
            "Uncommitted changes",
            Vec::new(),
            0,
            DialogLook::minicode(theme, 1.),
            modal,
            &self.dialog_focus,
            dismiss,
        )
        .back(cancel)
        .next(div().flex().gap(px(SEARCH_GAP)).child(commit).child(stash))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(BODY_GAP))
                .child(
                    div()
                        .text_step(BUTTON_TEXT)
                        .text_color(theme.text_tertiary)
                        .child(blocked_detail(&blocked.pending)),
                )
                .child(
                    div()
                        .relative()
                        .rounded(RADIUS_DESKTOP.sm)
                        .bg(theme.fill_control)
                        .px(px(MESSAGE_X))
                        .pr(px(32.))
                        .py(px(MESSAGE_Y))
                        .text_step(TEXT)
                        .when(!idle, |field| field.opacity(DISABLED))
                        .child(blocked.message.clone())
                        .child(generate),
                )
                .children(blocked.error.clone().map(|error| {
                    div()
                        .text_step(SMALL_TEXT)
                        .text_color(theme.failed)
                        .child(error)
                })),
        );
        Some(content.into_any_element())
    }
}
