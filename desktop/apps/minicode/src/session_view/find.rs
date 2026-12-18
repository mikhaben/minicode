use super::*;

impl SessionView {
    pub(super) fn find_query(&self, cx: &App) -> String {
        self.find.field.read(cx).text().to_owned()
    }

    pub fn find(&self) -> &TranscriptFind {
        &self.find
    }

    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_find_sync();
        self.find.open = true;
        let field = self.find.field.clone();
        field.update(cx, |field, cx| {
            let end = field.text().len();
            field.select_range(0..end, cx);
        });
        window.focus(&field.focus_handle(cx), cx);
        self.refind(cx);
        cx.notify();
    }

    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.clear_find_sync();
        self.find.open = false;
        self.find.shown = None;
        window.focus(&self.composer.focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn find_changed(&mut self, cx: &mut Context<Self>) {
        self.cancel_pending_navigation();
        self.clear_find_sync();
        self.find.active = 0;
        self.refind_with(false, cx);
    }

    pub fn find_step(&mut self, direction: isize, cx: &mut Context<Self>) {
        let was_stay_put = matches!(self.clear_find_sync(), Some(following::FindSync::StayPut));
        self.cancel_pending_navigation();
        self.clear_find_sync();
        if was_stay_put {
            self.find.shown = None;
        }
        self.find.step(direction);
        self.show_find_match(cx);
    }

    pub(super) fn refind(&mut self, cx: &mut Context<Self>) {
        self.refind_with(true, cx);
    }

    fn refind_with(&mut self, keep_shown: bool, cx: &mut Context<Self>) {
        if !self.find.open {
            return;
        }
        let query = self.find_query(cx);
        self.find.matches = self
            .live
            .value()
            .map(|host| find_blocks(&host.session.blocks, &query))
            .unwrap_or_default();
        self.find.active = if self.find.matches.is_empty() {
            0
        } else {
            self.find.active.min(self.find.matches.len() - 1)
        };
        if keep_shown {
            match self.find_sync_state() {
                Some(following::FindSync::StayPut) => {
                    if let Some(shown) = self.find.shown.as_deref()
                        && let Some(index) = self.find.matches.iter().position(|id| id == shown)
                    {
                        self.find.active = index;
                    }
                    cx.notify();
                    return;
                }
                Some(following::FindSync::Restore(target)) => {
                    if let Some(index) = self.find.matches.iter().position(|id| id == &target) {
                        self.find.active = index;
                        self.find.shown = None;
                        self.clear_find_sync();
                        self.clear_restore_place();
                        self.show_find_match(cx);
                        return;
                    }
                    if self.history_has_older() {
                        cx.notify();
                        return;
                    }
                    self.clear_find_sync();
                    self.find.active = 0;
                }
                None => {}
            }
            if let Some(shown) = self.find.shown.as_deref()
                && let Some(index) = self.find.matches.iter().position(|id| id == shown)
            {
                self.find.active = index;
            }
        }
        self.show_find_match(cx);
    }

    pub(super) fn show_find_match(&mut self, cx: &mut Context<Self>) {
        let selected = self.find.selected().map(str::to_owned);
        if selected != self.find.shown {
            if let Some(block_id) = &selected
                && !self.find_in_history(block_id, cx)
            {
                let row = self.transcript.row_of_block(block_id);
                self.transcript.feed().glide().stop();
                self.inset = jump(self.transcript.feed().state(), row).map(|row| (row, FIND_INSET));
            }
            self.find.shown = selected;
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn pane_focus(&self) -> &FocusHandle {
        &self.pane_focus
    }

    pub(crate) fn blocks_focus_chat(&self, cx: &App) -> bool {
        self.is_run_session()
            || self.viewer.viewing().is_some()
            || self.history_open()
            || self.composer.read(cx).blocks_focus_chat(cx)
    }

    pub(super) fn invoke(&mut self, action: &Invoke, window: &mut Window, cx: &mut Context<Self>) {
        match action.command.as_str() {
            "Editor: Find" => self.open_find(window, cx),
            "Editor: Find Next" if self.find.open => self.find_step(1, cx),
            "Editor: Find Previous" if self.find.open => self.find_step(-1, cx),
            _ => cx.propagate(),
        }
    }

    pub(super) fn find_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.find.open {
            return;
        }
        let keystroke = &event.keystroke;
        if keystroke.key == "escape" {
            cx.stop_propagation();
            self.close_find(window, cx);
        } else if keystroke.key == "enter"
            && keystroke.modifiers.shift
            && self.find.field.focus_handle(cx).is_focused(window)
        {
            cx.stop_propagation();
            self.find_step(-1, cx);
        }
    }

    pub(super) fn render_find_bar(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !self.find.open {
            return None;
        }
        let view = cx.entity().downgrade();
        let previous = view.clone();
        let next = view.clone();
        Some(find_bar(
            theme,
            &self.find,
            &self.find_query(cx),
            BarActions {
                previous: Rc::new(move |_, cx| {
                    let _ = previous.update(cx, |view, cx| view.find_step(-1, cx));
                }),
                next: Rc::new(move |_, cx| {
                    let _ = next.update(cx, |view, cx| view.find_step(1, cx));
                }),
                close: Rc::new(move |window, cx| {
                    let _ = view.update(cx, |view, cx| view.close_find(window, cx));
                }),
            },
            cx,
        ))
    }
}
