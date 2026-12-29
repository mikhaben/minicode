use super::*;
use minicode_app_core::diff_comment::ADD_HOVER;
use minicode_ui::focus::{ButtonStop, Reachable, minicode_outline};
use minicode_ui::type_scale::TypeScaled;

#[cfg(test)]
#[path = "keyboard_tests.rs"]
mod keyboard_tests;

impl DiffView {
    fn file_header(&self, file: usize, pinned: bool, cx: &mut Context<Self>) -> DiffFileHeader {
        let model = &self.files[file];
        let weak = cx.weak_entity();
        let id = model.id.clone();
        let element_id = if pinned {
            format!("pinned-{file}")
        } else {
            file.to_string()
        };
        let mut header = DiffFileHeader::new(element_id, model.path.clone(), model.label.clone())
            .counts(model.additions, model.deletions)
            .expanded(self.open.contains(&model.id))
            .busy(self.busy_id.as_ref() == Some(&model.id))
            .pinned(pinned)
            .layout(self.layout)
            .on_toggle({
                let (weak, id) = (weak.clone(), id.clone());
                move |_, cx| {
                    let _ = weak.update(cx, |view, cx| view.toggle(&id, cx));
                }
            });
        if model.can_discard {
            let (weak, id) = (weak.clone(), id.clone());
            header = header.on_discard(move |_, cx| {
                let _ = weak.update(cx, |_, cx| cx.emit(DiffEvent::DiscardFile(id.clone())));
            });
        }
        if model.can_stage {
            header = header.on_stage(move |_, cx| {
                let _ = weak.update(cx, |_, cx| cx.emit(DiffEvent::StageFile(id.clone())));
            });
        }
        header
    }

    fn item(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.drawn = Some(match self.drawn.take() {
            Some(drawn) => drawn.start.min(ix)..drawn.end.max(ix + 1),
            None => ix..ix + 1,
        });
        let theme = *theme(cx);
        let Some(&item) = self.items.get(ix) else {
            return div().into_any_element();
        };
        let element = match item {
            DiffItem::Notice(notice) => div()
                .p(px(NOTICE_PAD))
                .text_step(NOTICE_TEXT)
                .text_color(theme.text_tertiary)
                .child(self.notices[notice].clone())
                .into_any_element(),
            DiffItem::Header(file) => self.file_header(file, false, cx).into_any_element(),
            DiffItem::Message(file) => div()
                .p(px(NOTICE_PAD))
                .text_step(NOTICE_TEXT)
                .text_color(theme.text_tertiary)
                .when(self.focused(file), |body| body.bg(theme.fill_subtle))
                .child(self.files[file].message().unwrap_or_default().to_owned())
                .into_any_element(),
            DiffItem::Row { file, row } => {
                self.request_highlight(file, cx);
                let body = match self.rows[file][row].clone() {
                    DiffViewRow::Fold { id, hidden, .. } => self.fold_bar(ix, file, id, hidden, cx),
                    DiffViewRow::Line { line, stage, .. } => {
                        self.line_row(ix, file, row, line, stage, cx)
                    }
                };
                div()
                    .when(self.focused(file), |body| body.bg(theme.fill_subtle))
                    .child(body)
                    .into_any_element()
            }
        };
        self.card_piece(ix, element, &theme)
    }

    fn focused(&self, file: usize) -> bool {
        self.focus_id.as_ref() == Some(&self.files[file].id)
    }

    fn fold_bar(
        &self,
        ix: usize,
        file: usize,
        fold: String,
        hidden: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *theme(cx);
        let id = self.files[file].id.clone();
        let button = |name: &'static str,
                      icon: HugeIcon,
                      tip: &'static str,
                      label: &'static str,
                      direction| {
            let group: SharedString = format!("diff-fold-{name}-{ix}").into();
            let (id, fold) = (id.clone(), fold.clone());
            let hover = theme.fill_control;
            div()
                .id(SharedString::from(format!("diff-fold-{name}-{ix}")))
                .named(gpui::Role::Button, label)
                .group(group.clone())
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(FOLD_BUTTON))
                .rounded(RADIUS_DESKTOP.xs)
                .tooltip(tooltip(tip))
                .cursor_pointer()
                .reachable(minicode_outline(&theme))
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(move |view, _, _, cx| view.reveal(&id, &fold, direction, cx)))
                .child(
                    Icon::new(icon, px(FOLD_ICON), theme.text_faint)
                        .stroke(ACTION_STROKE)
                        .group_hover_color(group, theme.text),
                )
        };
        let label = format!(
            "{hidden} unmodified {}",
            if hidden == 1 { "line" } else { "lines" }
        );
        let all = {
            let (id, fold) = (id.clone(), fold.clone());
            let hover = theme.text_secondary;
            div()
                .id(SharedString::from(format!("diff-fold-all-{ix}")))
                .named(gpui::Role::Button, "Expand all unmodified lines")
                .min_w_0()
                .flex_1()
                .py(px(FOLD_LABEL_PAD))
                .font_family(mono_family(cx))
                .text_step(FOLD_TEXT)
                .text_color(theme.text_tertiary)
                .cursor_pointer()
                .reachable(minicode_outline(&theme))
                .hover(move |style| style.text_color(hover))
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.reveal(&id, &fold, FoldDirection::All, cx)
                }))
                .child(label)
        };
        div()
            .h(px(UNIFIED_FOLD_PX as f32))
            .w_full()
            .flex()
            .items_center()
            .gap(px(FOLD_GAP))
            .px(px(FOLD_PAD))
            .bg(theme.fill_hover)
            .child(button(
                "up",
                HugeIcon::ChevronUp,
                "Expand upward",
                "Expand unmodified lines upward",
                FoldDirection::Up,
            ))
            .child(button(
                "down",
                HugeIcon::ChevronDown,
                "Expand downward",
                "Expand unmodified lines downward",
                FoldDirection::Down,
            ))
            .child(all)
            .into_any_element()
    }

    fn code_lane(&self, file: usize, content: impl IntoElement, cx: &App) -> impl IntoElement {
        let scroll_x = self
            .scroll_x
            .get(&self.files[file].id)
            .copied()
            .unwrap_or(0.);
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(-scroll_x))
                    .flex()
                    .items_center()
                    .px(px(CODE_PAD))
                    .whitespace_nowrap()
                    .font_family(mono_family(cx))
                    .child(content),
            )
    }

    fn line_row(
        &self,
        ix: usize,
        file: usize,
        row: usize,
        line: UnifiedLine,
        stage: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = *theme(cx);
        if line.kind == UnifiedLineKind::Hunk {
            return div()
                .h(px(UNIFIED_HUNK_PX as f32))
                .w_full()
                .flex()
                .bg(theme.fill_subtle)
                .child(div().w(px(GUTTER)).flex_none())
                .child(
                    self.code_lane(
                        file,
                        div()
                            .text_step(HUNK_TEXT)
                            .text_color(theme.text_faint)
                            .child(line.text),
                        cx,
                    ),
                )
                .into_any_element();
        }
        let added = line.kind == UnifiedLineKind::Add;
        let deleted = line.kind == UnifiedLineKind::Del;
        let number = if deleted {
            line.old_number
        } else {
            line.new_number
        };
        let ink = if added {
            Some(theme.done)
        } else if deleted {
            Some(theme.failed)
        } else {
            None
        };
        let hovered = self.hovered == Some(ix);
        let commenting = self
            .comment
            .as_ref()
            .filter(|comment| comment.file == self.files[file].id && comment.row == row);
        let tokens = self.tokens(file);
        let syntax = theme.editor_syntax();
        let text = line_text(
            &line.text,
            tokens
                .as_ref()
                .and_then(|tokens| tokens.get(&line_key(&line)))
                .map_or(&[], Vec::as_slice),
            &syntax,
        );
        let number_label = number.map(|number| number.to_string()).unwrap_or_default();
        let comment_title = format!("Comment on line {number_label}").trim().to_owned();
        let ring = minicode_outline(&theme);
        let shown = hovered || commenting.is_some();
        let comment_button = {
            let line = line.clone();
            div()
                .id(SharedString::from(format!("diff-comment-{ix}")))
                .named(gpui::Role::Button, comment_title.clone())
                .button_stop()
                .when(!shown, |button| button.opacity(0.))
                .focus_visible(move |style| {
                    style
                        .opacity(1.)
                        .outline(ring.width, ring.offset, ring.color)
                })
                .absolute()
                .top(px(LINE_ACTION_INSET))
                .left(px(LINE_ACTION_INSET))
                .flex()
                .items_center()
                .justify_center()
                .size(px(LINE_ACTION))
                .rounded(RADIUS_DESKTOP.xs)
                .bg(theme.accent)
                .tooltip(tooltip(comment_title))
                .hover(|style| style.opacity(ADD_HOVER))
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.open_comment(file, row, line.clone(), window, cx)
                }))
                .children(commenting.map(|comment| comment.slot.probe()))
                .child(
                    Icon::new(
                        HugeIcon::MessageSquarePlus,
                        px(LINE_ACTION_ICON),
                        theme.on_accent,
                    )
                    .stroke(ACTION_STROKE),
                )
        };
        let stage_button = stage.then(|| {
            let id = self.files[file].id.clone();
            let pos = line.pos;
            div()
                .id(SharedString::from(format!("diff-stage-hunk-{ix}")))
                .named(gpui::Role::Button, "Stage hunk")
                .button_stop()
                .when(!hovered, |button| button.opacity(0.))
                .focus_visible(move |style| {
                    style
                        .opacity(1.)
                        .outline(ring.width, ring.offset, ring.color)
                })
                .absolute()
                .top(px(LINE_ACTION_INSET))
                .left(px(GUTTER + LINE_ACTION_INSET))
                .flex()
                .items_center()
                .justify_center()
                .size(px(LINE_ACTION))
                .rounded(RADIUS_DESKTOP.xs)
                .bg(theme.accent)
                .text_color(theme.on_accent)
                .text_step(NUMBER_TEXT)
                .font_weight(FontWeight::BOLD)
                .tooltip(tooltip("Stage hunk"))
                .when_some(pos, |button, pos| {
                    button.on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(DiffEvent::StageHunk {
                            id: id.clone(),
                            pos,
                        })
                    }))
                })
                .child("+")
        });
        div()
            .id(("diff-line", ix))
            .relative()
            .h(px(UNIFIED_LINE_PX as f32))
            .w_full()
            .flex()
            .when(added, |row| row.bg(theme.diff_add))
            .when(deleted, |row| row.bg(theme.diff_del))
            .on_hover(
                cx.listener(move |view, hovering: &bool, _, cx| {
                    view.set_hovered(ix, *hovering, cx)
                }),
            )
            .child(
                div()
                    .relative()
                    .w(px(GUTTER))
                    .flex_none()
                    .h_full()
                    .flex()
                    .items_center()
                    .when_some(ink, |gutter, ink| {
                        gutter.child(div().absolute().inset_0().bg(ink.opacity(GUTTER_TINT)))
                    })
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .pr(px(GUTTER_PAD))
                            .text_right()
                            .font_family(mono_family(cx))
                            .text_step(NUMBER_TEXT)
                            .text_color(ink.unwrap_or(theme.text_faint))
                            .child(number_label),
                    )
                    .child(comment_button),
            )
            .child(
                self.code_lane(
                    file,
                    div()
                        .text_step(CODE_TEXT)
                        .text_color(theme.text_secondary)
                        .when(line.kind == UnifiedLineKind::Context, |text| {
                            text.opacity(CONTEXT_FADE)
                        })
                        .child(text),
                    cx,
                ),
            )
            .children(stage_button)
            .into_any_element()
    }

    fn pinned_header(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.layout == FileLayout::Cards {
            return None;
        }
        let top = self.listed.state().logical_scroll_top();
        let file = match *self.items.get(top.item_ix)? {
            DiffItem::Header(file) if top.offset_in_item > px(0.) => file,
            DiffItem::Message(file) | DiffItem::Row { file, .. } => file,
            DiffItem::Header(_) | DiffItem::Notice(_) => return None,
        };
        if !self.open.contains(&self.files[file].id) {
            return None;
        }
        let height = self
            .pinned_slot
            .bounds()
            .map_or(FALLBACK_PINNED, |bounds| bounds.size.height.as_f32());
        let viewport = self.listed.state().viewport_bounds();
        let shift = self
            .headers
            .get(file + 1)
            .and_then(|&next| self.listed.state().bounds_for_item(next))
            .map_or(0., |next| (next.top() - viewport.top()).as_f32() - height)
            .min(0.);
        let theme = *theme(cx);
        Some(
            div()
                .absolute()
                .top(px(shift))
                .left_0()
                .right_0()
                .occlude()
                .child(backdrop(
                    Backdrop::MINICODE_FROST,
                    theme.fill_subtle,
                    px(0.),
                ))
                .child(self.pinned_slot.probe())
                .child(self.file_header(file, true, cx))
                .into_any_element(),
        )
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let count = self.file_count();
        let label = if count == 1 {
            "1 file".to_owned()
        } else {
            format!("{count} files")
        };
        let (additions, deletions) = self.summary.totals.unwrap_or_else(|| {
            self.files
                .iter()
                .fold((0, 0), |(additions, deletions), file| {
                    (additions + file.additions, deletions + file.deletions)
                })
        });
        let none_open = self.open.is_empty();
        let tool = |name: &'static str, icon: HugeIcon, tip: &'static str, enabled: bool| {
            let group: SharedString = format!("diff-toolbar-{name}").into();
            let hover = theme.fill_control;
            div()
                .id(SharedString::from(format!("diff-toolbar-{name}")))
                .named(gpui::Role::Button, tip)
                .group(group.clone())
                .flex()
                .items_center()
                .justify_center()
                .size(px(TOOLBAR_BUTTON))
                .rounded(RADIUS_DESKTOP.sm)
                .tooltip(tooltip(tip))
                .when(!enabled, |button| button.opacity(DISABLED))
                .when(enabled, |button| {
                    button
                        .cursor_pointer()
                        .reachable(minicode_outline(&theme))
                        .hover(move |style| style.bg(hover))
                })
                .child(
                    Icon::new(icon, px(TOOL_ICON), theme.text_tertiary)
                        .stroke(STROKE)
                        .when(enabled, |icon| icon.group_hover_color(group, theme.text)),
                )
        };
        div()
            .flex()
            .flex_none()
            .h(px(TOOLBAR))
            .items_center()
            .gap(px(TOOLBAR_GAP))
            .border_b_1()
            .border_color(theme.stroke_separator)
            .px(px(HEADER_PAD_X))
            .text_step(TOOLBAR_TEXT)
            .child(div().text_color(theme.text_secondary).child(label))
            .children(diff_counts(additions, deletions, &theme))
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .gap(px(TOOLBAR_BUTTON_GAP))
                    .child(
                        tool("expand", HugeIcon::UnfoldVertical, "Expand all files", true)
                            .on_click(cx.listener(|view, _, _, cx| view.expand_all(cx))),
                    )
                    .child(
                        tool(
                            "collapse",
                            HugeIcon::FoldVertical,
                            "Collapse all files",
                            !none_open,
                        )
                        .when(!none_open, |button| {
                            button.on_click(cx.listener(|view, _, _, cx| view.collapse_all(cx)))
                        }),
                    ),
            )
    }
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        if self.files.is_empty() {
            return div()
                .px(px(EMPTY_PAD_X))
                .py(px(EMPTY_PAD_Y))
                .text_step(EMPTY_TEXT)
                .text_color(theme.text_tertiary)
                .child("No file changes")
                .into_any_element();
        }
        self.measure_char_width(window, cx);
        self.drawn = None;
        let entity = cx.entity();
        let weak = cx.weak_entity();
        let viewport = self.viewport.clone();
        let pinned = self.pinned_header(cx);
        let comment = self.comment.as_ref().map(|comment| {
            DiffComment::popover(&comment.entity, Anchor::Slot(comment.slot.clone()))
        });
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .overflow_hidden()
            .child(self.toolbar(cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(
                        canvas(
                            move |bounds, _, _| viewport.set(Some(bounds)),
                            move |bounds, _, window, _| {
                                let weak = weak.clone();
                                window.on_mouse_event(
                                    move |event: &ScrollWheelEvent, phase, _, cx| {
                                        if phase != DispatchPhase::Capture
                                            || !bounds.contains(&event.position)
                                        {
                                            return;
                                        }
                                        let took = weak
                                            .update(cx, |view, cx| view.wheel(event, cx))
                                            .unwrap_or(false);
                                        if took {
                                            cx.stop_propagation();
                                        }
                                    },
                                );
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        list(self.listed.state().clone(), move |ix, window, cx| {
                            entity.update(cx, |view, cx| view.item(ix, window, cx))
                        })
                        .size_full(),
                    )
                    .children(pinned),
            )
            .children(comment)
            .into_any_element()
    }
}
