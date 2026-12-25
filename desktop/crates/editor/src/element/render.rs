use super::*;
use minicode_ui::a11y::Named;
use minicode_ui::focus::Reachable;

impl Editor {
    fn rail(&self, focused: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = self.frame.borrow().viewport;
        let height = f32::from(viewport.size.height);
        let max = f32::from(self.list.max_offset_for_scrollbar().y);
        let metrics = Metrics::new(f32::from(self.scroll_top()), max + height, height, height);
        let doc = self.model.doc();
        let line_count = doc.line_count();
        let mut ticks: Vec<(usize, Diagnostic)> = Vec::new();
        for diagnostic in &self.diagnostics {
            let line = doc.line_of(diagnostic.range.start);
            if ticks.last().is_none_or(|(last, _)| *last != line) {
                ticks.push((line, diagnostic.clone()));
            }
        }
        let cursor_line = doc.line_of(self.model.selection().head);
        let thumb = if self.rail_hover || self.rail_drag.is_some() {
            self.look
                .rail_thumb
                .opacity(self.look.rail_thumb_active_opacity)
        } else {
            self.look.rail_thumb.opacity(self.look.rail_thumb_opacity)
        };
        let failed = self.look.lint;
        let mut cursor = self.look.rail_cursor;
        if !focused {
            cursor = cursor.opacity(0.6);
        }
        let shadow = self.look.background.opacity(0.42);
        div()
            .id("editor-rail")
            .absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .w(px(RAIL_WIDTH))
            .border_l_1()
            .border_color(self.look.rail_border)
            .cursor(CursorStyle::Arrow)
            .on_hover(cx.listener(|editor, hovered: &bool, _, cx| {
                editor.rail_hover = *hovered;
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |editor, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let viewport = editor.frame.borrow().viewport;
                    let height = f32::from(viewport.size.height);
                    let max = f32::from(editor.list.max_offset_for_scrollbar().y);
                    let metrics =
                        Metrics::new(f32::from(editor.scroll_top()), max + height, height, height);
                    if !metrics.scrollable {
                        return;
                    }
                    let y = f32::from(event.position.y - viewport.top());
                    let offset = if y >= metrics.thumb_top
                        && y <= metrics.thumb_top + metrics.thumb_height
                    {
                        y - metrics.thumb_top
                    } else {
                        metrics.thumb_height / 2.
                    };
                    editor.rail_drag = Some(offset);
                    editor.rail_scroll(y, window, cx);
                }),
            )
            .when(metrics.scrollable, |rail| {
                rail.child(
                    div()
                        .absolute()
                        .left(px(3.))
                        .right(px(3.))
                        .top(px(metrics.thumb_top))
                        .h(px(metrics.thumb_height))
                        .rounded(self.look.rail_radius)
                        .bg(thumb),
                )
            })
            .children(
                ticks
                    .into_iter()
                    .enumerate()
                    .map(|(index, (line, diagnostic))| {
                        let top = line_fraction(line, line_count) * height;
                        let pos = diagnostic.range.start;
                        div()
                            .id(("editor-rail-tick", index))
                            .absolute()
                            .left(px(3.))
                            .right(px(2.))
                            .top(px(top))
                            .h(px(RAIL_TICK_HEIGHT))
                            .rounded_l(px(1.))
                            .bg(failed)
                            .tooltip(minicode_ui::tooltip::tooltip(diagnostic.message.clone()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |editor, _: &MouseDownEvent, window, cx| {
                                    cx.stop_propagation();
                                    editor.select(cx, |model| {
                                        model.set_selection(Selection::cursor(pos))
                                    });
                                    editor.scroll = Some(Scroll::Center(pos));
                                    window.focus(&editor.focus, cx);
                                }),
                            )
                    }),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(line_fraction(cursor_line, line_count) * height))
                    .h(px(2.))
                    .bg(cursor)
                    .border_1()
                    .border_color(shadow),
            )
    }

    fn rail_scroll(&mut self, y: f32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(offset) = self.rail_drag else {
            return;
        };
        let viewport = self.frame.borrow().viewport;
        let height = f32::from(viewport.size.height);
        let max = f32::from(self.list.max_offset_for_scrollbar().y);
        let metrics = Metrics::new(f32::from(self.scroll_top()), max + height, height, height);
        let scroll = metrics.scroll_from_pointer(y, offset);
        self.list
            .set_offset_from_scrollbar(point(px(0.), px(-scroll)));
        redraw_next_frame(window);
        cx.notify();
    }

    fn selection_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (range, anchor) = self.selection_target()?;
        let handler = self.on_selection_to_chat.clone()?;
        let look = self.look.clone();
        let editor = cx.entity().downgrade();
        Some(
            Popover::new("editor-selection-menu", Anchor::Point(anchor))
                .options(PopoverOptions {
                    side: Side::Top,
                    align: Align::Center,
                    gap: px(MENU_GAP),
                    ..PopoverOptions::default()
                })
                .on_dismiss({
                    let editor = editor.clone();
                    move |_, _, cx| {
                        editor
                            .update(cx, |editor, cx| {
                                editor.menu_dismissed = true;
                                cx.notify();
                            })
                            .ok();
                    }
                })
                .child(
                    div()
                        .debug_selector(|| "editor-selection-menu".into())
                        .p(px(MENU_PADDING))
                        .child(
                            div()
                                .id("editor-add-to-chat")
                                .debug_selector(|| "editor-add-to-chat".into())
                                .named(gpui::Role::Button, "Add to chat")
                                .reachable(look.focus_outline())
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .h(px(MENU_BUTTON_HEIGHT))
                                .px(px(8.))
                                .rounded(RADIUS_DESKTOP.md)
                                .font_family(look.ui_font_family.clone())
                                .text_step(PX_13)
                                .line_height(px(13.))
                                .text_color(look.text)
                                .hover(move |style| style.bg(look.menu_hover))
                                .on_mouse_down(MouseButton::Left, |_, window, _| {
                                    window.prevent_default()
                                })
                                .on_click(move |_, window, cx| {
                                    handler(range.clone(), window, cx);
                                    editor
                                        .update(cx, |editor, cx| {
                                            editor.menu_dismissed = true;
                                            cx.notify();
                                        })
                                        .ok();
                                })
                                .child(
                                    Icon::new(HugeIcon::MessageSquarePlus, px(14.), look.text)
                                        .stroke(1.75),
                                )
                                .child("Add to chat"),
                        ),
                ),
        )
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let font = gpui::font(self.look.font_family.clone());
        let font_id = window.text_system().resolve_font(&font);
        if let Ok(width) = window
            .text_system()
            .ch_advance(font_id, self.look.font_size)
            && width != self.char_width
        {
            self.char_width = width;
            self.remeasure_all();
        }
        let gutter = Gutter::new(
            self.model.doc().line_count(),
            f32::from(self.char_width),
            self.diff.is_some(),
        );
        if gutter != self.gutter {
            self.gutter = gutter;
            self.remeasure_all();
        }
        let focused = self.focus.is_focused(window);
        let menu = self.selection_menu(cx);
        let popup = self.render_completion(cx);
        let hover = self.render_hover();
        self.frame.borrow_mut().lines.clear();
        let entity = cx.entity();
        let padding_top = self.content_padding_top();
        self.top_pill_collided
            .set(padding_top > CONTENT_PADDING_TOP);
        let lines = list(self.list.clone(), {
            let entity = entity.clone();
            move |ix, _, _| LineElement::new(entity.clone(), ix).into_any_element()
        })
        .size_full()
        .pt(px(padding_top))
        .pb(px(CONTENT_PADDING_BOTTOM));
        let overlay = canvas(
            {
                let entity = entity.clone();
                move |bounds, window, cx| {
                    entity.update(cx, |editor, cx| {
                        editor.frame.borrow_mut().viewport = bounds;
                        let collided = editor.top_lines_collide_with_pill();
                        if editor.top_pill_collided.replace(collided) != collided {
                            cx.notify();
                        }
                        editor.apply_scroll(window);
                    });
                }
            },
            {
                let entity = entity.clone();
                let border = self.look.gutter_border;
                let border_x = px(self.gutter.border_left());
                move |bounds, _, window, cx| {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(bounds.left() + border_x, bounds.top()),
                            size(px(1.), bounds.size.height),
                        ),
                        border,
                    ));
                    let focus = entity.read(cx).focus.clone();
                    window.handle_input(
                        &focus,
                        ElementInputHandler::new(bounds, entity.clone()),
                        cx,
                    );
                    let dragging = {
                        let editor = entity.read(cx);
                        editor.drag.is_some()
                            || editor.rail_drag.is_some()
                            || editor.text_drag.is_some()
                    };
                    if dragging {
                        let moving = entity.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, _, window, cx| {
                            moving.update(cx, |editor, cx| {
                                if editor.rail_drag.is_some() {
                                    let top = editor.frame.borrow().viewport.top();
                                    editor.rail_scroll(
                                        f32::from(event.position.y - top),
                                        window,
                                        cx,
                                    );
                                } else if editor.text_drag.is_some() {
                                    editor.text_drag_to(event.position, cx);
                                } else {
                                    editor.drag_to(event.position, cx);
                                }
                            });
                        });
                        let releasing = entity.clone();
                        window.on_mouse_event(move |event: &MouseUpEvent, _, _, cx| {
                            releasing.update(cx, |editor, cx| editor.mouse_up(event.modifiers, cx));
                        });
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();
        let content = div()
            .id("code-editor")
            .key_context(self.key_context().as_str())
            .track_focus(&self.focus)
            .flex_1()
            .min_h_0()
            .w_full()
            .relative()
            .overflow_hidden()
            .font_family(self.look.font_family.clone())
            .text_size(self.look.font_size)
            .line_height(self.look.line_height)
            .text_color(self.look.text)
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|editor, event: &MouseDownEvent, window, cx| {
                    editor.mouse_down(event, window, cx)
                }),
            )
            .on_hover(cx.listener(|editor, hovered: &bool, _, cx| {
                if !hovered {
                    editor.clear_hunk_hover(cx);
                }
            }))
            .on_mouse_move(cx.listener(|editor, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button.is_none() {
                    editor.hover_at(event.position, cx);
                    editor.hunk_hover_at(event.position, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|editor, event: &MouseUpEvent, _, cx| {
                    editor.mouse_up(event.modifiers, cx)
                }),
            );
        let content = self.actions(content, cx);
        let content = self.search_actions(content, cx);
        let content = self.completion_actions(content, cx);

        let panel = self.render_search_panel(cx);
        let navigator = self.render_navigator(cx);
        let hunk_bar = self.render_hunk_bar(cx);
        let git_ticks = self.render_git_ticks(cx);
        div()
            .size_full()
            .flex()
            .flex_col()
            .children(navigator)
            .children(panel)
            .child(
                content
                    .child(lines)
                    .child(overlay)
                    .child(self.rail(focused, cx))
                    .children(git_ticks)
                    .children(hunk_bar)
                    .children(popup)
                    .children(hover),
            )
            .children(menu)
            .child(self.open_metrics.paint_probe())
    }
}
