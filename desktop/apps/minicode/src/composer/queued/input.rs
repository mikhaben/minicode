use super::*;
use crate::composer::pill::PILL_RADIUS;
use crate::composer::{ComposerEvent, composer_files};
use gpui::{AnyElement, IntoElement, Window, div, prelude::*, px};
use minicode_app_client::rules::follow_up::{
    EditHold, QueueView, edit_hold_notice, queue_position, queued_edit_tag,
};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::field::{Down, Submit, Up};
use minicode_ui::focus::TracksButton;
use minicode_ui::type_scale::{PX_12, PX_12_5, PX_14, TypeScaled};
use minicode_ui::{Icon, icon::HugeIcon};

const EDITOR_PAD: f32 = 6.;
const EDIT_BUTTON: f32 = 26.;
const EDITOR_ROW_GAP: f32 = 2.;
const EDITOR_FIELD_X: f32 = 8.;
const EDITOR_FIELD_TOP: f32 = 6.;
const EDITOR_FIELD_BOTTOM: f32 = 4.;
const INLINE_PAD: f32 = 8.;
const INLINE_PAD_LEFT: f32 = 12.;
const INLINE_GAP: f32 = 6.;
const INLINE_TINT: f32 = 0.1;
const INLINE_RIM: f32 = 0.45;

impl Composer {
    pub(in crate::composer) fn queue_editor_submit(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(queue) = self.queued_editor.as_ref().and_then(WeakEntity::upgrade) else {
            return false;
        };
        let state = queue.read(cx);
        let can_save = state.online(cx)
            && state
                .edit
                .as_ref()
                .is_some_and(|edit| !edit.saving && edit.conflict.is_none());
        let repeated = state
            .edit
            .as_ref()
            .and_then(|edit| edit.attempt.as_ref())
            .and_then(|(action, _)| {
                if let editor::Save::Send { params, .. } = action {
                    Some((params.text.clone(), params.attachments.clone()))
                } else {
                    None
                }
            });
        if !can_save || self.uploading {
            return true;
        }
        queue.update(cx, |queue, _| {
            if let Some(edit) = &mut queue.edit {
                edit.intent = Some(if edit.gone {
                    editor::Intent::New
                } else {
                    editor::Intent::Existing
                });
            }
        });
        if let Some((text, attachments)) = repeated {
            cx.emit(ComposerEvent::Send {
                text,
                opposite: false,
                attachments,
            });
            return true;
        }
        if self.files.is_empty() {
            cx.emit(ComposerEvent::Send {
                text: self
                    .menus
                    .read(cx)
                    .outgoing(self.field.read(cx).text().trim()),
                opposite: false,
                attachments: Vec::new(),
            });
        } else {
            let prepared = self
                .files
                .iter()
                .map(|file| {
                    let cached = queue
                        .read(cx)
                        .edit
                        .as_ref()
                        .and_then(|edit| edit.uploads.get(&file.id))
                        .cloned();
                    cached.map_or_else(
                        || file.clone(),
                        |attachment| {
                            let mut cached =
                                minicode_ui::draft_files::DraftFile::from_attachment(attachment);
                            cached.id = file.id.clone();
                            cached.photo = file.photo.clone();
                            cached
                        },
                    )
                })
                .collect();
            let original = std::mem::replace(&mut self.files, prepared);
            self.send_composed(false, false, cx);
            self.files = original;
        }
        true
    }

    pub(in crate::composer) fn queued_editing(&self, cx: &App) -> bool {
        self.queued_editor
            .as_ref()
            .and_then(|queue| queue.upgrade())
            .is_some_and(|queue| queue.read(cx).edit.is_some())
    }

    pub(in crate::composer) fn render_queued_editor(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let queue = self.queued_editor.as_ref()?.upgrade()?;
        let state = queue.read(cx);
        let edit = state.edit.as_ref()?;
        let ids: Vec<_> = state
            .source
            .session
            .queued_messages
            .iter()
            .map(|message| message.id.clone())
            .collect();
        let view = QueueView {
            ids: &ids,
            running: state.source.session.busy,
            paused: state.source.session.queue_status
                == Some(minicode_connection::minicode_protocol::sessions::QueueStatus::Paused),
        };
        let in_composer = edit.in_composer;
        let gone = edit.gone;
        let saving = edit.saving;
        let conflict = edit.conflict.is_some();
        let resend = matches!(edit.attempt, Some((editor::Save::Send { .. }, _)));
        let label = if gone {
            "No longer queued"
        } else if matches!(edit.hold, EditHold::Asking { .. }) {
            "Holding…"
        } else if in_composer {
            "Editing queued message"
        } else {
            queued_edit_tag(&view, &edit.message.id)
        };
        let tag = match queue_position(&ids, &edit.message.id).filter(|_| !gone) {
            Some(position) => format!("{label} · {position}"),
            None => label.into(),
        };
        let show_header = !in_composer && (gone || matches!(edit.hold, EditHold::Asking { .. }));
        let notice = edit_hold_notice(&edit.hold).map(str::to_owned);
        let error = edit.error.clone();
        let parent_notice = state
            .composer
            .upgrade()
            .and_then(|parent| parent.read(cx).file_notice.clone());
        let content = !self.field.read(cx).text().trim().is_empty()
            || !self.files.is_empty()
            || self.uploading;
        let finish = if saving {
            if gone { "Sending…" } else { "Saving…" }
        } else if resend {
            "Send again"
        } else if gone {
            "Send as new message"
        } else if content {
            "Save"
        } else {
            "Remove"
        };
        let disabled = saving || conflict || (gone && !content) || !state.online(cx);
        let locked = saving || resend;
        let look = *minicode_ui::theme(cx);
        let cancel = queue.clone();
        let secondary = if in_composer {
            queue.read(cx).composer.upgrade().and_then(|parent| {
                let active = parent.read(cx).busy
                    || parent.read(cx).is_armed(cx)
                    || parent.read(cx).stop_feedback(cx).is_some()
                    || parent.read(cx).stops_all();
                if parent.read(cx).held().is_some() {
                    Some(parent.update(cx, |parent, cx| parent.render_action(window, cx)))
                } else if active {
                    Some(parent.update(cx, |parent, cx| {
                        parent.render_stop_sized(&look, EDIT_BUTTON, window, cx)
                    }))
                } else {
                    None
                }
            })
        } else {
            None
        };
        let save_focus = minicode_ui::focus::tab_stop("queue-edit-save", window, cx);
        let finish_control = if !gone && !content {
            view::queue_button("queue-edit-save", finish, None, true, disabled, cx)
                .danger(true)
                .on_click(cx.listener(|input, _, _, cx| input.send(false, cx)))
                .into_any_element()
        } else {
            crate::composer::pill_button(
                "queue-edit-save",
                finish,
                true,
                &save_focus,
                window,
                &look,
            )
            .children(minicode_ui::locator::locator(
                cx,
                minicode_ui::locator::Target::Press,
                Some("queue-edit-save".into()),
                finish.into(),
            ))
            .when(disabled, |button| {
                button.opacity(minicode_theme::OPACITY.disabled)
            })
            .when(!disabled, |button| {
                button.on_click(cx.listener(|input, _, _, cx| input.send(false, cx)))
            })
            .into_any_element()
        };
        let mut body = if in_composer {
            crate::composer::pill_frame("queued-message-editor", true, &look)
                .flex()
                .flex_col()
                .gap(px(EDITOR_ROW_GAP))
                .p(px(EDITOR_PAD))
        } else {
            div()
                .id("queued-message-editor")
                .debug_selector(|| "queued-message-editor".into())
                .flex()
                .flex_col()
                .gap(px(INLINE_GAP))
                .py(px(INLINE_PAD))
                .pr(px(INLINE_PAD))
                .pl(px(INLINE_PAD_LEFT))
                .rounded(px(PILL_RADIUS))
                .border_1()
                .border_color(look.accent.opacity(INLINE_RIM))
                .bg(look.accent.opacity(INLINE_TINT))
        }
        .when(show_header, |body| {
            body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_step(PX_12)
                    .text_color(look.accent)
                    .child(Icon::new(HugeIcon::Pencil, px(14.), look.accent))
                    .child(tag),
            )
        });
        if gone {
            body = body.child(status(
                "This message was sent before you saved, as it was. Your edit is still here.",
                &look,
            ));
        } else if conflict {
            let newer = queue.clone();
            let mine = queue.clone();
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .py(px(4.))
                    .text_color(look.text_secondary)
                    .child("Changed on another device")
                    .child(
                        view::queue_button("queue-use-newer", "Use newer", None, false, saving, cx)
                            .tooltip("Replace your edit with the other device's version")
                            .on_click(move |_, _, cx| {
                                newer.update(cx, |queue, cx| queue.conflict(true, cx))
                            }),
                    )
                    .child(
                        view::queue_button("queue-keep-mine", "Keep mine", None, false, saving, cx)
                            .tooltip("Keep your edit; saving replaces the other device's version")
                            .on_click(move |_, _, cx| {
                                mine.update(cx, |queue, cx| queue.conflict(false, cx))
                            }),
                    ),
            );
        } else if let Some(notice) = notice {
            body = body.child(status(notice, &look));
        }
        let (open, remove) = self.file_actions(cx);
        body = body
            .children(composer_files::notice(self.file_notice.as_deref(), &look))
            .children(composer_files::notice(parent_notice.as_deref(), &look));
        let plus = self.render_add_files(&look, saving || resend, in_composer, window, cx);
        let cancel_control = if in_composer || gone {
            let focus = minicode_ui::focus::tab_stop("queue-edit-cancel", window, cx);
            crate::composer::pill_button(
                "queue-edit-cancel",
                if gone { "Discard" } else { "Cancel edit" },
                false,
                &focus,
                window,
                &look,
            )
            .when(saving, |button| {
                button.opacity(minicode_theme::OPACITY.disabled)
            })
            .when(!saving, |button| {
                button
                    .on_click(move |_, _, cx| cancel.update(cx, |queue, cx| queue.cancel_edit(cx)))
            })
            .into_any_element()
        } else {
            minicode_ui::IconButton::new("queue-edit-cancel", HugeIcon::X, px(14.), "Cancel edit")
                .size(minicode_ui::IconButtonSize::Medium)
                .disabled(saving)
                .on_click(move |_, _, cx| cancel.update(cx, |queue, cx| queue.cancel_edit(cx)))
                .into_any_element()
        };
        let controls = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(crate::composer::BUTTON_GAP))
            .children(secondary)
            .child(cancel_control)
            .child(finish_control);
        let cards = super::super::cards::cards(
            &self.files,
            &self.folder_counts,
            &look,
            &super::super::cards::CardActions {
                open: &open,
                remove: Some(&remove),
                enabled: true,
                plays: true,
            },
            window,
            cx,
        );
        let inline_files = !in_composer && !self.files.is_empty();
        let mut controls = Some(controls);
        let mut plus = Some(plus);
        if inline_files {
            body = body.child(
                div()
                    .id("queue-edit-files-row")
                    .debug_selector(|| "queue-edit-files-row".into())
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().flex_1().min_w_0().children(cards))
                    .children(plus.take())
                    .children(controls.take()),
            );
        } else if in_composer {
            body = body.children(cards);
        }
        let dropping = cx.weak_entity();
        let dropped_row = dropping.clone();
        let drop = composer_files::drop_zone(
            &look,
            RADIUS_DESKTOP.md,
            px(1.),
            move |paths, _, cx| {
                let _ = dropping.update(cx, |input, cx| input.drop_paths(paths, cx));
            },
            move |file, _, cx| {
                let _ = dropped_row.update(cx, |input, cx| input.drop_row(file, cx));
            },
        );
        let field = div()
            .relative()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .when(in_composer, |field| {
                        field
                            .px(px(EDITOR_FIELD_X))
                            .pt(px(EDITOR_FIELD_TOP))
                            .pb(px(EDITOR_FIELD_BOTTOM))
                    })
                    .child(self.field.clone()),
            )
            .child(drop);
        body = body
            .child(
                div()
                    .id("queue-edit-text-row")
                    .debug_selector(|| "queue-edit-text-row".into())
                    .flex()
                    .items_end()
                    .gap(px(8.))
                    .child(field)
                    .when(!in_composer && !inline_files, |row| {
                        row.children(plus.take()).children(controls.take())
                    }),
            )
            .children(error.map(|error| {
                div()
                    .id("queue-edit-error")
                    .role(gpui::Role::Alert)
                    .px(px(12.))
                    .pt(px(6.))
                    .text_step(PX_12)
                    .text_color(look.failed)
                    .child(error)
            }))
            .when(in_composer, |body| {
                body.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.))
                        .children(plus)
                        .children(controls),
                )
            })
            .capture_action(
                cx.listener(|input, _: &crate::composer::Paste, window, cx| {
                    if input.paste_shortcut(window, cx) {
                        cx.stop_propagation();
                    }
                }),
            )
            .capture_action(cx.listener(|input, _: &Up, window, cx| {
                if input.menus_step(false, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|input, _: &Down, window, cx| {
                if input.menus_step(true, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|input, _: &Submit, window, cx| {
                if input.menus_enter(window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_key_down(
                cx.listener(move |input, event: &gpui::KeyDownEvent, window, cx| {
                    if !event.keystroke.modifiers.modified()
                        && input.menus_key(&event.keystroke.key, window, cx)
                    {
                        cx.stop_propagation();
                        return;
                    }
                    if event.keystroke.key == "escape" {
                        if input.model_menu_open(cx) {
                            return;
                        }
                        if input.viewing.is_some() {
                            input.close_photo(window, cx);
                            cx.stop_propagation();
                        } else if input.plus_open {
                            input.plus_open = false;
                            cx.notify();
                            cx.stop_propagation();
                        } else if let Some(parent) = queue.read(cx).composer.upgrade() {
                            parent.update(cx, |parent, cx| {
                                if parent.escape(window, cx) {
                                    cx.stop_propagation();
                                }
                            });
                        }
                    }
                }),
            );
        let photo = self.viewing.as_ref().map(|viewing| {
            let closer = cx.weak_entity();
            minicode_ui::viewer::viewer(
                &crate::photos::viewer_look(&look),
                window,
                cx,
                viewing,
                &self.viewer_focus,
                move |window, cx| {
                    let _ = closer.update(cx, |input, cx| input.close_photo(window, cx));
                },
            )
        });
        Some(
            div()
                .text_step(PX_14)
                .line_height(px(22.))
                .text_color(look.text)
                .when(locked, |body| body.cursor_default())
                .child(body)
                .children(photo)
                .children(self.render_menus(cx))
                .into_any_element(),
        )
    }

    pub(in crate::composer) fn render_with_backend_queue(
        &self,
        frame: impl IntoElement,
        cx: &App,
    ) -> AnyElement {
        let Some(queue) = self.backend_queue.queue.clone() else {
            return frame.into_any_element();
        };
        let input = queue
            .read(cx)
            .edit
            .as_ref()
            .filter(|edit| edit.in_composer)
            .map(|edit| edit.input.clone());
        div()
            .flex()
            .flex_col()
            .child(queue)
            .child(input.map_or_else(
                || frame.into_any_element(),
                |input| input.into_any_element(),
            ))
            .into_any_element()
    }
    pub(crate) fn queued_input(&self, cx: &App) -> Option<Entity<Composer>> {
        self.backend_queue
            .queue
            .as_ref()
            .and_then(|queue| queue.read(cx).edit.as_ref().map(|edit| edit.input.clone()))
    }

    pub(in crate::composer) fn recall_waits_for_queue_edit(
        &mut self,
        text: &str,
        attachments: &[minicode_connection::minicode_protocol::sessions::Attachment],
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(queue) = self.backend_queue.queue.clone() else {
            return false;
        };
        match queue.update(cx, |queue, cx| queue.before_recall(text, attachments, cx)) {
            editor::BeforeRecall::Now => false,
            editor::BeforeRecall::AfterSave => true,
            editor::BeforeRecall::Stays(focus) => {
                self.focus_soon(focus, cx);
                true
            }
        }
    }

    pub(in crate::composer) fn in_composer_queue_input(
        &self,
        cx: &App,
    ) -> Option<Entity<Composer>> {
        self.queued_input(cx).filter(|_| {
            self.backend_queue.queue.as_ref().is_some_and(|queue| {
                queue
                    .read(cx)
                    .edit
                    .as_ref()
                    .is_some_and(|edit| edit.in_composer)
            })
        })
    }
}

fn status(text: impl Into<gpui::SharedString>, look: &minicode_theme::Theme) -> impl IntoElement {
    div()
        .id("queue-edit-status")
        .role(gpui::Role::Status)
        .m(px(8.))
        .px(px(10.))
        .py(px(8.))
        .rounded(RADIUS_DESKTOP.md)
        .bg(look.fill_subtle)
        .text_step(PX_12_5)
        .text_color(look.text_secondary)
        .child(text.into())
}

impl Composer {
    fn render_add_files(
        &self,
        look: &minicode_theme::Theme,
        locked: bool,
        round: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (ink, hover_fill, hover_ink) = (look.text_tertiary, look.fill_control, look.text);
        let (side, icon) = if round { (32., 17.) } else { (26., 14.) };
        let focus = minicode_ui::focus::tab_stop("queue-edit-add-files", window, cx);
        let ring = (!locked && focus.is_focus_visible(window))
            .then(|| minicode_ui::focus::ring(RADIUS_DESKTOP.pill, px(0.), look.accent));
        div()
            .id("queue-edit-add-files")
            .debug_selector(|| "queue-edit-add-files".to_owned())
            .group("queue-edit-add-files")
            .named(gpui::Role::Button, ADD_FILES)
            .tooltip(minicode_ui::tooltip::tooltip(ADD_FILES))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(side))
            .rounded_full()
            .children(ring)
            .when(locked, |button| {
                button.opacity(minicode_theme::OPACITY.disabled)
            })
            .when(!locked, |button| {
                button
                    .track_button(&focus)
                    .hover(move |button| button.bg(hover_fill))
                    .on_click(cx.listener(|input, _, _, cx| input.pick(cx)))
            })
            .child(
                Icon::new(HugeIcon::Plus, px(icon), ink)
                    .group_hover_color("queue-edit-add-files", hover_ink),
            )
            .into_any_element()
    }
}

pub const ADD_FILES: &str = "Add files";
