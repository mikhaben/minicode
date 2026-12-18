use gpui::{Div, Stateful};

use super::*;

impl Composer {
    pub(super) fn render_cancel_edit(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = *theme(cx);
        let focus = minicode_ui::focus::tab_stop("composer-cancel-edit", window, cx);
        super::pill::pill_button(
            "composer-cancel-edit",
            CANCEL_EDIT,
            false,
            &focus,
            window,
            &theme,
        )
        .tooltip(tooltip(STOP_EDITING))
        .on_click(cx.listener(|_, _, _, cx| cx.emit(ComposerEvent::CancelEdit)))
    }
}

impl Composer {
    pub(super) fn file_actions(&self, cx: &mut Context<Self>) -> (FileAction, FileAction) {
        let this = cx.entity().downgrade();
        let open: FileAction = Rc::new(move |file, window, cx| {
            let _ = this.update(cx, |composer, cx| composer.open_file(file, window, cx));
        });
        let this = cx.entity().downgrade();
        let remove: FileAction = Rc::new(move |file, _, cx| {
            let _ = this.update(cx, |composer, cx| composer.remove_file(&file.id, cx));
        });
        (open, remove)
    }

    pub(super) fn render_plus(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let theme = *theme(cx);
        let this = cx.entity().downgrade();
        let button = composer_files::plus_button(
            self.plus_open,
            &self.plus_focus,
            window,
            &theme,
            cx,
            move |_, cx| {
                let _ = this.update(cx, |composer, cx| {
                    composer.plus_open = !composer.plus_open;
                    cx.notify();
                });
            },
        );
        let modes: Vec<AnyElement> = self
            .draft_plus_row(&theme, cx)
            .into_iter()
            .chain(self.objective_plus_row(&theme, cx))
            .chain(self.operator_plus_row(&theme, cx))
            .collect();
        let menu = self.plus_open.then(|| {
            let (dismiss, upload) = (cx.entity().downgrade(), cx.entity().downgrade());
            minicode_ui::menu::picker::picker_popover(
                "composer-plus-popover",
                Anchor::Slot(self.plus_anchor.clone()),
            )
            .options(PopoverOptions {
                side: Side::Top,
                align: Align::Start,
                viewport_margin: px(PLUS_VIEWPORT_MARGIN),
                width: Some(px(PLUS_WIDTH)),
                ..PopoverOptions::default()
            })
            .on_dismiss(move |reason, window, cx| {
                let _ = dismiss.update(cx, |composer, cx| {
                    composer.plus_open = false;
                    let prompt_kept_focus = composer.field.focus_handle(cx).is_focused(window);
                    if reason == minicode_ui::popover::Dismiss::Escape && !prompt_kept_focus {
                        composer.plus_focus.focus(window, cx);
                    }
                    cx.notify();
                });
            })
            .child(composer_files::plus_menu(
                &theme,
                move |_, cx| {
                    let _ = upload.update(cx, |composer, cx| {
                        composer.plus_open = false;
                        composer.pick(cx);
                    });
                },
                modes,
            ))
        });
        div()
            .relative()
            .flex_none()
            .child(
                div()
                    .absolute()
                    .top(px(-super::pill::PILL_PAD))
                    .left(px(-super::pill::PILL_PAD))
                    .right_0()
                    .bottom_0()
                    .child(self.plus_anchor.probe()),
            )
            .child(button)
            .children(menu)
    }
}

impl Composer {
    pub(super) fn actions_locked(&self) -> bool {
        self.locked() || self.holding()
    }

    pub(super) fn holding(&self) -> bool {
        self.awaiting_hold || self.held().is_some()
    }

    pub(crate) fn set_awaiting_hold(&mut self, awaiting: bool, cx: &mut Context<Self>) {
        if !awaiting && self.held().is_none() {
            self.clear_pending_undo();
        }
        if self.awaiting_hold != awaiting {
            self.awaiting_hold = awaiting;
            self.sync_unfocused_placeholder(cx);
            cx.notify();
        }
    }

    pub(super) fn inert_while_held(&self, region: Stateful<Div>) -> Stateful<Div> {
        region.when(self.holding(), |region| {
            region.capture_any_mouse_down(|_, _, cx| cx.stop_propagation())
        })
    }

    pub(super) fn close_plus_on_escape(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.plus_open {
            return false;
        }
        self.plus_open = false;
        if !self.field.focus_handle(cx).is_focused(window) {
            self.plus_focus.focus(window, cx);
        }
        cx.notify();
        true
    }

    pub(super) fn held_keys(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.holding() {
            return false;
        }
        let keystroke = &event.keystroke;
        let modifiers = keystroke.modifiers;
        if keystroke.key == "escape" {
            if !event.is_held && !modifiers.modified() && !self.field.read(cx).is_composing() {
                self.escape(window, cx);
            }
            return true;
        }
        if self.field.focus_handle(cx).is_focused(window) {
            return keystroke.key == "enter" && !modifiers.shift;
        }
        let copies = modifiers.secondary() && matches!(keystroke.key.as_str(), "c" | "a");
        keystroke.key != "tab" && !copies && !self.undo_focus.is_focused(window)
    }
}
