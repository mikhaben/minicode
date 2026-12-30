use super::*;
use crate::window::TitlebarDrag;
use gpui::{
    AnyElement, CursorStyle, ExternalPaths, FontWeight, IntoElement, MouseButton, ParentElement,
    Render, Role, Styled, Window, div, list, prelude::*, px,
};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::a11y::Named;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::type_scale::{LEADING_TIGHT, PX_12, PX_13, PX_20, TypeScaled};
use minicode_ui::{Button, IconButton, theme};

const TITLE_X: f32 = 12.;

impl Notes {
    pub(super) fn relative(&self, at: i64) -> String {
        let dates = minicode_app_core::clock::system_dates();
        minicode_app_client::rules::time::format_relative(
            at,
            jiff::Timestamp::now().as_millisecond(),
            &jiff::tz::TimeZone::system(),
            dates.as_ref(),
        )
    }

    fn list(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let look = *theme(cx);
        let query = self.query.read(cx).text().to_owned();
        self.sync_rows(&query);
        let empty_list = self.visible.is_empty();
        let empty = if (self.error.is_some() || self.read_error.is_some()) && self.notes.is_empty()
        {
            self.error
                .clone()
                .or_else(|| self.read_error.clone())
                .unwrap_or_default()
        } else if self.loading {
            "Loading notes…".into()
        } else if !query.trim().is_empty() {
            "No matching notes".into()
        } else {
            "No notes yet. Save a turn from the transcript, or create one here.".into()
        };
        div()
            .relative()
            .w(px(self.list_width))
            .h_full()
            .flex_shrink_0()
            .min_h_0()
            .flex()
            .flex_col()
            .border_r_1()
            .border_color(look.stroke_separator)
            .child(
                div()
                    .h(px(36.))
                    .flex_shrink_0()
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .border_b_1()
                    .border_color(look.stroke_separator)
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .h(px(28.))
                            .items_center()
                            .pl(px(28.))
                            .pr_2()
                            .text_step(PX_12)
                            .child(div().absolute().left_2().child(Icon::new(
                                HugeIcon::Search,
                                px(12.),
                                look.text.opacity(0.5),
                            )))
                            .child(self.query.clone()),
                    )
                    .child(
                        IconButton::new("create-note", HugeIcon::Plus, px(14.), "New note")
                            .disabled(self.creating)
                            .on_click(cx.listener(|notes, _, _, cx| notes.create(cx))),
                    ),
            )
            .child(
                div()
                    .id("notes-list")
                    .named(Role::ListBox, "Saved notes")
                    .flex_1()
                    .min_h_0()
                    .when(empty_list, |shown| {
                        shown.p(px(rows::LIST_PAD)).child(
                            div()
                                .px_1p5()
                                .py_2()
                                .text_step(PX_12)
                                .text_color(look.text_tertiary)
                                .child(empty),
                        )
                    })
                    .when(!empty_list, |shown| {
                        shown.child(
                            list(
                                self.rows.state().clone(),
                                cx.processor(|notes, row, window, cx| {
                                    notes.note_row(row, window, cx)
                                }),
                            )
                            .size_full(),
                        )
                    }),
            )
            .child(
                div()
                    .id("resize-notes-list")
                    .named(Role::Splitter, "Resize notes list")
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right(px(-3.))
                    .w(px(6.))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .hover(|style| style.bg(look.fill_control))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|notes, event: &gpui::MouseDownEvent, _, cx| {
                            if event.click_count == 2 {
                                notes.list_width = 280.;
                            } else {
                                notes.resize = Some((event.position.x.as_f32(), notes.list_width));
                            }
                            cx.notify();
                        }),
                    ),
            )
    }

    fn detail(&self, cx: &mut Context<Self>) -> AnyElement {
        let look = *theme(cx);
        let Some(draft) = self.current() else {
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .text_step(PX_13)
                .text_color(look.text_tertiary)
                .child(Icon::new(HugeIcon::File, px(24.), look.text_faint))
                .child(if !self.loading && self.notes.is_empty() {
                    "No notes yet"
                } else {
                    "Select a note"
                })
                .into_any_element();
        };
        let note = draft.note.clone();
        let deleting = draft.deletion.is_some();
        let uncertain = match &draft.deletion {
            Some(Deletion::Uncertain(error)) => Some(error.clone()),
            _ => None,
        };
        let error = draft.error.clone();
        let time = self.relative(note.updated_at);
        div()
            .id("note-detail")
            .debug_selector(|| "note-detail".into())
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(px(20.))
                    .w_full()
                    .max_w(px(1024.))
                    .mx_auto()
                    .p(px(32.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_step(PX_12)
                                    .text_color(look.text_tertiary)
                                    .child(Icon::new(HugeIcon::File, px(14.), look.text_tertiary))
                                    .child("Note")
                                    .child(div().min_w_0().truncate().child(note.slug.clone()))
                                    .child(self.project.clone()),
                            )
                            .child(
                                div()
                                    .text_step(PX_20.with_leading(LEADING_TIGHT))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(self.title.clone()),
                            )
                            .when(!time.is_empty(), |header| {
                                header.child(
                                    div()
                                        .text_step(PX_12)
                                        .text_color(look.text_tertiary)
                                        .child(format!("Updated {time}")),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .pt_1()
                                    .child(
                                        Button::primary("note-add-to-chat", "Add to chat")
                                            .size(minicode_ui::ButtonSize::Compact)
                                            .disabled(note.body.trim().is_empty())
                                            .on_click(cx.listener(move |notes, _, _, cx| {
                                                notes.flush(true, cx);
                                                if let Some(draft) = notes.current() {
                                                    cx.emit(Event::AddToChat(Box::new(
                                                        draft.note.clone(),
                                                    )));
                                                }
                                            })),
                                    )
                                    .child(
                                        Button::ghost("delete-note", "Delete")
                                            .icon(HugeIcon::Trash2)
                                            .disabled(deleting)
                                            .on_click(cx.listener(|notes, _, _, cx| {
                                                notes.delete(false, cx)
                                            })),
                                    ),
                            )
                            .children(uncertain.map(|error| {
                                div()
                                    .id("note-deletion-error")
                                    .role(Role::Alert)
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_step(PX_12)
                                    .text_color(look.failed)
                                    .child(format!(
                                        "Deletion not confirmed. Your draft is kept: {error}"
                                    ))
                                    .child(
                                        Button::ghost(
                                            "check-note-deletion",
                                            "Retry deletion check",
                                        )
                                        .on_click(
                                            cx.listener(|notes, _, _, cx| notes.delete(true, cx)),
                                        ),
                                    )
                            }))
                            .children(error.map(|error| {
                                div()
                                    .id("note-save-error")
                                    .role(Role::Alert)
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_step(PX_12)
                                    .text_color(look.failed)
                                    .child(format!("Could not save note: {error}"))
                                    .child(Button::ghost("retry-note-save", "Retry").on_click(
                                        cx.listener(|notes, _, _, cx| notes.flush(false, cx)),
                                    ))
                            })),
                    )
                    .child(
                        div()
                            .id("note-image-drop-zone")
                            .relative()
                            .min_h(px(448.))
                            .rounded(RADIUS_DESKTOP.md)
                            .border_1()
                            .border_color(if self.image_drag {
                                look.accent
                            } else {
                                look.bg
                            })
                            .on_drag_move::<ExternalPaths>(cx.listener(
                                |notes, event: &gpui::DragMoveEvent<ExternalPaths>, _, cx| {
                                    notes.image_drag = event.bounds.contains(&event.event.position);
                                    cx.notify();
                                },
                            ))
                            .on_file_drop_exit(cx.listener(|notes, _, _, cx| {
                                notes.image_drag = false;
                                cx.notify();
                            }))
                            .on_drop(cx.listener(|notes, paths: &ExternalPaths, _, cx| {
                                notes.add_images(paths.paths().to_vec(), cx)
                            }))
                            .child(
                                div()
                                    .p_3()
                                    .font_family(minicode_ui::font::mono_family(cx))
                                    .text_step(PX_13)
                                    .line_height(px(20.))
                                    .text_color(look.text_secondary)
                                    .child(self.body.clone()),
                            )
                            .when(self.image_busy || self.image_drag, |zone| {
                                zone.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .rounded(RADIUS_DESKTOP.md)
                                        .bg(look.bg)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_step(PX_12)
                                        .child(if self.image_busy {
                                            "Adding images…"
                                        } else {
                                            "Drop images here"
                                        }),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Notes {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if std::mem::take(&mut self.focus_body) {
            cx.defer_in(window, |notes, window, cx| {
                window.focus(&notes.body.focus_handle(cx), cx)
            });
        }
        if !self.blurs_bound {
            self.blurs_bound = true;
            self._subscriptions.push(cx.subscribe_in(
                &self.title,
                window,
                |notes, _, event: &FieldEvent, window, cx| {
                    if *event == FieldEvent::Submit {
                        window.focus(&notes.surface, cx);
                    }
                },
            ));
            self._subscriptions.push(cx.on_focus(
                &self.title.focus_handle(cx),
                window,
                |notes, _, _| {
                    if let Some(draft) = notes
                        .selected
                        .as_ref()
                        .and_then(|id| notes.drafts.get_mut(id))
                    {
                        draft.title_focused = true;
                    }
                },
            ));
            self._subscriptions.push(cx.on_blur(
                &self.title.focus_handle(cx),
                window,
                |notes, _, cx| {
                    if let Some(draft) = notes
                        .selected
                        .as_ref()
                        .and_then(|id| notes.drafts.get_mut(id))
                    {
                        draft.title_focused = false;
                    }
                    notes.flush(true, cx);
                },
            ));
        }
        let look = *theme(cx);
        let list = self.list(cx);
        let detail = self.detail(cx);
        div()
            .id("notes-view")
            .track_focus(&self.surface)
            .relative()
            .children(minicode_ui::locator::surface(cx, "notes", "Notes"))
            .debug_selector(|| "notes-view".into())
            .named(Role::Region, "Notes")
            .size_full()
            .flex()
            .flex_col()
            .text_color(look.text)
            .capture_key_down(cx.listener(|notes, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    notes.flush(true, cx);
                    cx.emit(Event::Close);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_move(
                cx.listener(|notes, event: &gpui::MouseMoveEvent, window, cx| {
                    if let Some((start, width)) = notes.resize {
                        notes.list_width = (width + event.position.x.as_f32() - start).clamp(
                            240.,
                            420_f32
                                .min(window.viewport_size().width.as_f32() * 0.5)
                                .max(240.),
                        );
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|notes, _, _, _| notes.resize = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|notes, _, _, _| notes.resize = None),
            )
            .child(
                div()
                    .h(px(40.))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .pr_3()
                    .border_b_1()
                    .border_color(look.stroke_separator)
                    .titlebar_drag()
                    .text_step(PX_13)
                    .child(
                        div()
                            .debug_selector(|| "page-title".to_owned())
                            .flex()
                            .items_center()
                            .gap_2()
                            .ml(px(TITLE_X + self.title_inset))
                            .child(Icon::new(HugeIcon::File, px(14.), look.text_tertiary))
                            .child("Notes"),
                    ),
            )
            .children(
                self.error
                    .clone()
                    .or_else(|| self.read_error.clone())
                    .filter(|_| !self.notes.is_empty())
                    .map(|error| {
                        div()
                            .id("notes-read-error")
                            .role(Role::Alert)
                            .text_step(PX_12)
                            .text_color(look.failed)
                            .px_3()
                            .py_2()
                            .child(error)
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .child(list)
                    .child(detail),
            )
    }
}
