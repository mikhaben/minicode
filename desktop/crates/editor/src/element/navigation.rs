use super::*;

impl Editor {
    pub(super) fn render_hover(&self) -> Option<impl IntoElement + use<>> {
        let (diagnostic, position) = self.hover.clone()?;
        let look = self.look.clone();
        let caret = self.caret_bounds(diagnostic.range.start)?;
        Some(gpui::deferred(
            gpui::anchored()
                .position(point(position.x, caret.bottom()))
                .snap_to_window()
                .child(
                    div()
                        .debug_selector(|| "editor-lint-tooltip".into())
                        .occlude()
                        .bg(look.background)
                        .text_color(look.text)
                        .border_1()
                        .border_color(look.tooltip_border)
                        .rounded(look.radius_sm)
                        .overflow_hidden()
                        .child(
                            div()
                                .px(px(8.))
                                .py(px(4.))
                                .border_l_2()
                                .border_color(look.lint)
                                .font_family(look.font_family.clone())
                                .text_step(PX_12)
                                .child(diagnostic.message),
                        ),
                ),
        ))
    }

    pub(super) fn hover_at(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.drag.is_some() {
            return;
        }
        let offset = self.offset_at(position);
        let found = self
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.range.start <= offset && offset <= diagnostic.range.end)
            .cloned();
        match found {
            Some(diagnostic) => {
                if self
                    .hover
                    .as_ref()
                    .is_some_and(|(current, _)| *current == diagnostic)
                {
                    return;
                }
                self.hover_task = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(HOVER_DELAY).await;
                    this.update(cx, |editor, cx| {
                        editor.hover = Some((diagnostic, position));
                        cx.notify();
                    })
                    .ok();
                }));
            }
            None => {
                self.hover_task = None;
                if self.hover.take().is_some() {
                    cx.notify();
                }
            }
        }
    }

    fn line_at(&self, offset: usize) -> Option<LaidLine> {
        self.frame
            .borrow()
            .lines
            .iter()
            .find(|line| line.shaped.display.contains(offset))
            .cloned()
    }

    pub fn visual_rows(&self, line: usize) -> Vec<Range<usize>> {
        let frame = self.frame.borrow();
        let Some(laid) = frame.lines.iter().find(|laid| laid.line == line) else {
            return Vec::new();
        };
        let shaped = &laid.shaped;
        (0..shaped.rows.len())
            .map(|row| {
                shaped.display.to_source(shaped.rows[row])
                    ..shaped.display.to_source(shaped.row_end(row))
            })
            .collect()
    }

    pub fn viewport(&self) -> Bounds<Pixels> {
        self.frame.borrow().viewport
    }

    pub fn scroll_by(&mut self, distance: Pixels, cx: &mut Context<Self>) {
        self.list.scroll_by(distance);
        cx.notify();
    }

    pub fn caret_bounds(&self, offset: usize) -> Option<Bounds<Pixels>> {
        self.line_at(offset)
            .map(|line| line.caret(offset, self.look.line_height))
    }

    pub fn offset_at(&self, position: Point<Pixels>) -> usize {
        let frame = self.frame.borrow();
        let lh = self.look.line_height;
        let line = frame
            .lines
            .iter()
            .find(|line| position.y < line.bounds.bottom())
            .or(frame.lines.last());
        let Some(line) = line else {
            return self.model.selection().head;
        };
        if position.y < line.text_top && line.line == 0 {
            return 0;
        }
        let shaped = &line.shaped;
        let row = (f32::from(position.y - line.text_top) / f32::from(lh))
            .floor()
            .max(0.) as usize;
        if row >= shaped.rows.len() {
            return shaped.display.source.end;
        }
        let index = shaped.index_at(row, position.x - line.text_left);
        shaped.display.to_source(index)
    }

    pub(super) fn vertical(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let selection = self.model.selection();
        let head = selection.head;
        let lh = self.look.line_height;
        let target = self.caret_bounds(head).map(|caret| {
            let y = if down {
                caret.top() + lh * 1.5
            } else {
                caret.top() - lh * 0.5
            };
            (caret.left(), y)
        });
        let landed = target.and_then(|(x, y)| {
            let frame = self.frame.borrow();
            let inside = frame
                .lines
                .iter()
                .any(|line| line.bounds.top() <= y && y < line.bounds.bottom());
            inside.then_some((x, y))
        });
        match landed {
            Some((x, y)) => {
                let offset = self.offset_at(point(x, y));
                let anchor = if extend { selection.anchor } else { offset };
                self.select(cx, |model| {
                    model.set_selection(Selection::new(anchor, offset))
                });
            }
            None => self.select(cx, |model| {
                model.move_caret(
                    if down {
                        Motion::LineDown
                    } else {
                        Motion::LineUp
                    },
                    extend,
                )
            }),
        }
    }

    pub(super) fn page(&mut self, down: bool, extend: bool, cx: &mut Context<Self>) {
        let viewport = self.frame.borrow().viewport.size.height;
        let lines = ((f32::from(viewport) - SCROLL_MARGIN) / f32::from(self.look.line_height))
            .floor()
            .max(1.) as usize;
        self.list.scroll_by(if down {
            viewport - px(SCROLL_MARGIN)
        } else {
            px(SCROLL_MARGIN) - viewport
        });
        self.select(cx, |model| {
            for _ in 0..lines {
                model.move_caret(
                    if down {
                        Motion::LineDown
                    } else {
                        Motion::LineUp
                    },
                    extend,
                );
            }
        });
    }

    pub(super) fn motion(&mut self, motion: Motion, extend: bool, cx: &mut Context<Self>) {
        self.select(cx, |model| model.move_caret(motion, extend));
    }

    pub(super) fn syntax_motion(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        let Some(structure) = self.fresh_structure() else {
            return;
        };
        let selection = self.model.selection();
        let head = structure.queries().syntax_move(selection.head, forward);
        let next = if extend {
            Selection::new(selection.anchor, head)
        } else {
            Selection::cursor(head)
        };
        self.select(cx, |model| model.set_selection(next));
    }

    pub(super) fn select_parent_syntax(&mut self, cx: &mut Context<Self>) {
        let Some(structure) = self.fresh_structure() else {
            return;
        };
        let range = self.model.selection().range();
        if let Some(parent) = structure.queries().parent_syntax(range) {
            self.select(cx, |model| {
                model.set_selection(Selection::new(parent.end, parent.start))
            });
        }
    }

    pub(super) fn copy_clip(&mut self, clip: Clip, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(clip.text.clone()));
        self.last_clip = Some(clip);
    }

    pub(super) fn paste_text(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        let line_wise = self
            .last_clip
            .as_ref()
            .is_some_and(|clip| clip.line_wise && clip.text == text);
        if line_wise {
            let clip = Clip {
                text,
                line_wise: true,
            };
            self.edit(cx, |model| model.paste(&clip));
        } else {
            self.with_typing(cx, |model, typing| typing::paste(model, &text, typing));
        }
    }

    pub(super) fn toggle_fold_at_line(&mut self, line: usize, cx: &mut Context<Self>) {
        let doc = self.model.doc().clone();
        if let Some(fold) = self
            .folds
            .folded()
            .iter()
            .find(|fold| doc.line_of(fold.start) == line)
            .cloned()
        {
            self.folds.toggle(fold.clone());
            self.list.remeasure_items(line..doc.line_of(fold.end) + 1);
            cx.notify();
            return;
        }
        let Some(structure) = self.fresh_structure() else {
            return;
        };
        if let Some(fold) = structure
            .queries()
            .folds()
            .iter()
            .find(|fold| doc.line_of(fold.start) == line)
            .cloned()
        {
            self.folds.toggle(fold.clone());
            self.list.remeasure_items(line..doc.line_of(fold.end) + 1);
            self.collapse_selection_out_of_folds();
            cx.notify();
        }
    }

    pub(super) fn collapse_selection_out_of_folds(&mut self) {
        let head = self.model.selection().head;
        if let Some(fold) = self
            .folds
            .folded()
            .iter()
            .find(|fold| fold.start < head && head < fold.end)
        {
            self.model.set_selection(Selection::cursor(fold.start));
        }
    }

    pub(super) fn remeasure_all(&self) {
        let count = self.model.doc().line_count();
        self.list.remeasure_items(0..count);
    }

    pub(super) fn selection_target(&self) -> Option<(FileRange, Point<Pixels>)> {
        if self.menu_dismissed || self.drag.is_some() || self.on_selection_to_chat.is_none() {
            return None;
        }
        let selection = self.model.selection();
        if selection.is_empty() {
            return None;
        }
        let doc = self.model.doc();
        let range = selection.range();
        let text = doc.slice(range.clone());
        if text.trim().is_empty() {
            return None;
        }
        let caret = self.caret_bounds(selection.head)?;
        let viewport = self.frame.borrow().viewport;
        if !menu_visible(
            f32::from(caret.top()),
            f32::from(caret.bottom()),
            f32::from(viewport.top())..f32::from(viewport.bottom()),
        ) {
            return None;
        }
        let start_line = doc.line_of(range.start) + 1;
        let end_line = doc.line_of(range.start.max(range.end.saturating_sub(1))) + 1;
        Some((
            selection_range(&text, start_line, end_line),
            point(caret.left(), caret.top()),
        ))
    }

    pub fn selection_menu_visible(&self) -> bool {
        self.selection_target().is_some()
    }
}
