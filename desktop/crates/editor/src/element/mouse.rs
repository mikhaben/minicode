use super::*;

impl Editor {
    pub(super) fn mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        let gutter_x = f32::from(event.position.x - self.frame.borrow().viewport.left());
        if gutter_x < self.gutter.width {
            if self.gutter.is_fold_hit(gutter_x) {
                let offset = self.offset_at(point(
                    self.frame.borrow().viewport.left() + px(self.gutter.width + 1.),
                    event.position.y,
                ));
                let line = self.model.doc().line_of(offset);
                self.toggle_fold_at_line(line, cx);
            }
            return;
        }
        let offset = self.offset_at(event.position);
        let doc = self.model.doc();
        let selection = self.model.selection();
        let range = selection.range();
        if event.click_count == 1
            && !event.modifiers.shift
            && range.start < offset
            && offset < range.end
        {
            self.text_drag = Some(TextDrag {
                range,
                start: event.position,
                drop: None,
            });
            cx.notify();
            return;
        }
        let (mode, origin, next) = match event.click_count {
            1 if event.modifiers.shift => (
                DragMode::Char,
                selection.anchor..selection.anchor,
                Selection::new(selection.anchor, offset),
            ),
            1 => (DragMode::Char, offset..offset, Selection::cursor(offset)),
            2 => {
                let word = word_at(doc, offset);
                (
                    DragMode::Word,
                    word.clone(),
                    Selection::new(word.start, word.end),
                )
            }
            _ => {
                let line = doc.line_of(offset);
                let range = line_with_break(doc, line);
                (
                    DragMode::Line,
                    range.clone(),
                    Selection::new(range.start, range.end),
                )
            }
        };
        self.drag = Some(Drag {
            origin,
            mode,
            position: event.position,
        });
        self.select(cx, |model| model.set_selection(next));
        self.scroll = None;
    }

    pub(super) fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.as_mut() else {
            return;
        };
        drag.position = position;
        let drag = drag.clone();
        let offset = self.offset_at(position);
        let doc = self.model.doc();
        let next = match drag.mode {
            DragMode::Char => Selection::new(drag.origin.start, offset),
            DragMode::Word => {
                let word = word_at(doc, offset);
                if offset < drag.origin.start {
                    Selection::new(drag.origin.end, word.start)
                } else {
                    Selection::new(drag.origin.start, word.end.max(drag.origin.end))
                }
            }
            DragMode::Line => {
                let line = line_with_break(doc, doc.line_of(offset));
                if offset < drag.origin.start {
                    Selection::new(drag.origin.end, line.start)
                } else {
                    Selection::new(drag.origin.start, line.end)
                }
            }
        };
        self.model.set_selection(next);
        self.menu_dismissed = false;
        self.restart_blink(cx);
        cx.notify();
        self.ensure_autoscroll(cx);
    }

    fn ensure_autoscroll(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else {
            self.autoscroll = None;
            return;
        };
        let viewport = self.frame.borrow().viewport;
        let outside = drag.position.y < viewport.top() || drag.position.y > viewport.bottom();
        if !outside {
            self.autoscroll = None;
            return;
        }
        if self.autoscroll.is_some() {
            return;
        }
        self.autoscroll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(AUTOSCROLL_TICK).await;
                let keep = this
                    .update(cx, |editor, cx| {
                        let Some(drag) = editor.drag.clone() else {
                            return false;
                        };
                        let viewport = editor.frame.borrow().viewport;
                        let delta = if drag.position.y < viewport.top() {
                            drag.position.y - viewport.top()
                        } else if drag.position.y > viewport.bottom() {
                            drag.position.y - viewport.bottom()
                        } else {
                            return false;
                        };
                        editor.list.scroll_by(delta);
                        let edge = point(
                            drag.position.x,
                            drag.position
                                .y
                                .clamp(viewport.top(), viewport.bottom() - px(1.)),
                        );
                        editor.drag_to(edge, cx);
                        if let Some(drag) = editor.drag.as_mut() {
                            drag.position.y = drag
                                .position
                                .y
                                .min(viewport.top() - px(1.))
                                .max(drag.position.y);
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
            this.update(cx, |editor, _| editor.autoscroll = None).ok();
        }));
    }

    pub fn drop_caret(&self) -> Option<usize> {
        self.text_drag.as_ref().and_then(|drag| drag.drop)
    }

    pub(super) fn text_drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let offset = self.offset_at(position);
        let Some(drag) = self.text_drag.as_mut() else {
            return;
        };
        let moved = position - drag.start;
        let started = drag.drop.is_some()
            || f32::from(moved.x).abs() > TEXT_DRAG_HYSTERESIS
            || f32::from(moved.y).abs() > TEXT_DRAG_HYSTERESIS;
        if started && drag.drop != Some(offset) {
            drag.drop = Some(offset);
            cx.notify();
        }
    }

    fn drop_text(&mut self, drag: TextDrag, modifiers: Modifiers, cx: &mut Context<Self>) {
        let Some(drop) = drag.drop else {
            let at = self.offset_at(drag.start);
            self.select(cx, |model| model.set_selection(Selection::cursor(at)));
            return;
        };
        let copies = if cfg!(target_os = "macos") {
            modifiers.alt
        } else {
            modifiers.control
        };
        let range = drag.range;
        let text = self.model.doc().slice(range.clone());
        let len = text.len();
        if !copies && range.start <= drop && drop <= range.end {
            self.select(cx, |model| {
                model.set_selection(Selection::new(range.start, range.end))
            });
            return;
        }
        let (edits, at) = if copies {
            (vec![(drop..drop, text)], drop)
        } else if drop < range.start {
            (
                vec![(range.clone(), String::new()), (drop..drop, text)],
                drop,
            )
        } else {
            (
                vec![(range.clone(), String::new()), (drop..drop, text)],
                drop - range.len(),
            )
        };
        self.edit(cx, |model| {
            model.edit(edits, Selection::new(at, at + len), EditKind::Other)
        });
    }

    pub(super) fn mouse_up(&mut self, modifiers: Modifiers, cx: &mut Context<Self>) {
        if let Some(drag) = self.text_drag.take() {
            self.drop_text(drag, modifiers, cx);
        }
        if self.drag.take().is_some() {
            self.autoscroll = None;
            cx.notify();
        }
        if self.rail_drag.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn apply_scroll(&mut self, window: &mut Window) {
        let Some(request) = self.scroll.take() else {
            return;
        };
        let lh = self.look.line_height;
        let viewport = self.frame.borrow().viewport;
        if let Scroll::Start(offset) = request {
            let line = self.model.doc().line_of(offset);
            let laid = self
                .frame
                .borrow()
                .lines
                .iter()
                .find(|laid| laid.line == line)
                .map(|laid| laid.bounds.top());
            match laid {
                Some(top) => {
                    let delta = top - (viewport.top() + px(git::SCROLL_TO_CHUNK_MARGIN));
                    if delta.abs() > px(1.) {
                        self.list.scroll_by(delta);
                        redraw_next_frame(window);
                    }
                }
                None => {
                    self.list.scroll_to(ListOffset {
                        item_ix: line,
                        offset_in_item: px(0.),
                    });
                    self.scroll = Some(request);
                    redraw_next_frame(window);
                }
            }
            return;
        }
        let (offset, center, margin) = match request {
            Scroll::Reveal(offset) => (offset, false, SCROLL_MARGIN),
            Scroll::Center(offset) => (offset, true, SCROLL_MARGIN),
            Scroll::Start(offset) => (offset, false, SCROLL_MARGIN),
            Scroll::Match(offset) => {
                let visible = self.caret_bounds(offset).is_some_and(|caret| {
                    caret.top() >= viewport.top() && caret.bottom() <= viewport.bottom()
                });
                (offset, !visible, search::SCROLL_MARGIN)
            }
        };
        let line = self.model.doc().line_of(offset);
        match self.caret_bounds(offset) {
            Some(caret) if !center => {
                let top = viewport.top() + px(margin);
                let bottom = viewport.bottom() - px(margin);
                if caret.top() < top {
                    self.list.scroll_by(caret.top() - top);
                    redraw_next_frame(window);
                } else if caret.bottom() > bottom {
                    self.list.scroll_by(caret.bottom() - bottom);
                    redraw_next_frame(window);
                }
            }
            Some(caret) => {
                if let Scroll::Match(_) = request {
                    self.scroll = Some(Scroll::Center(offset));
                    self.apply_scroll(window);
                    return;
                }
                let middle = viewport.top() + viewport.size.height / 2.;
                let delta = caret.top() + lh / 2. - middle;
                if delta.abs() > px(1.) {
                    self.list.scroll_by(delta);
                    redraw_next_frame(window);
                }
            }
            None => {
                if center {
                    self.list.scroll_to(ListOffset {
                        item_ix: line,
                        offset_in_item: px(0.),
                    });
                } else {
                    self.list.scroll_to_reveal_item(line);
                }
                self.scroll = Some(request);
                redraw_next_frame(window);
            }
        }
    }

    pub fn scroll_top(&self) -> Pixels {
        -self.list.scroll_px_offset_for_scrollbar().y
    }
}
