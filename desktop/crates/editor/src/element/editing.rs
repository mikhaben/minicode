use super::*;

impl Editor {
    pub fn navigate(&mut self, line: usize, column: usize, cx: &mut Context<Self>) {
        self.navigation = Some(Navigation { line, column });
        self.retry_navigation(cx);
    }

    pub fn pending_navigation(&self) -> Option<Navigation> {
        self.navigation
    }

    pub(super) fn retry_navigation(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.navigation else {
            return;
        };
        let doc = self.model.doc();
        let line_count = doc.line_count();
        let line = target.line.clamp(1, line_count) - 1;
        let range = doc.line_range(line);
        let start16 = doc.to_utf16(range.start);
        let anchor = doc
            .from_utf16(start16 + target.column.max(1) - 1)
            .min(range.end);
        self.model.set_selection(Selection::cursor(anchor));
        self.unfold_around(anchor);
        self.scroll = Some(Scroll::Center(anchor));
        if target.line <= line_count {
            self.navigation = None;
        }
        self.restart_blink(cx);
        cx.notify();
    }

    fn unfold_around(&mut self, offset: usize) {
        let doc = self.model.doc().clone();
        let folded: Vec<Range<usize>> = self.folds.folded().to_vec();
        for fold in folded {
            if fold.start < offset && offset < fold.end {
                self.folds.toggle(fold.clone());
                let first = doc.line_of(fold.start);
                let last = doc.line_of(fold.end);
                self.list.remeasure_items(first..last + 1);
            }
        }
    }

    pub(super) fn after_change(&mut self, from_disk: bool, cx: &mut Context<Self>) {
        let applied = self.model.take_applied();
        if !applied.is_empty() {
            let runs = Arc::make_mut(&mut self.runs);
            let mut inserted_items = false;
            for change in &applied {
                inserted_items |= change.inserted_lines > change.removed_lines;
                let mut wraps = self.wrap_extra.borrow_mut();
                let moved: Vec<(usize, usize)> = wraps
                    .split_off(&change.line)
                    .into_iter()
                    .filter(|(line, _)| *line > change.line + change.removed_lines)
                    .map(|(line, extra)| {
                        (
                            (line + change.inserted_lines).saturating_sub(change.removed_lines),
                            extra,
                        )
                    })
                    .collect();
                wraps.extend(moved);
                drop(wraps);
                self.list.splice(
                    change.line..change.line + change.removed_lines + 1,
                    change.inserted_lines + 1,
                );
                highlight::map_runs(runs, change.range.clone(), change.inserted);
                self.folds.map(change.range.clone(), change.inserted);
                let removed = change.range.len();
                self.diagnostics.retain_mut(|diagnostic| {
                    if diagnostic.range.start >= change.range.end {
                        diagnostic.range = diagnostic.range.start - removed + change.inserted
                            ..diagnostic.range.end - removed + change.inserted;
                        true
                    } else {
                        diagnostic.range.end <= change.range.start
                    }
                });
                if let Some(marked) = self.marked.as_mut()
                    && marked.start >= change.range.end
                {
                    *marked = marked.start - removed + change.inserted
                        ..marked.end - removed + change.inserted;
                }
            }
            if inserted_items {
                self.list = self
                    .list
                    .clone()
                    .with_uniform_item_height(self.look.line_height);
            }
            if !from_disk {
                self.navigation = None;
            }
            self.gutter = Gutter::new(
                self.model.doc().line_count(),
                f32::from(self.char_width),
                self.diff.is_some(),
            );
            self.update_diff(&applied);
            self.refresh_search();
            self.schedule_highlight(HIGHLIGHT_DELAY, cx);
            self.schedule_analysis(ANALYSIS_DELAY, cx);
            cx.emit(EditorEvent::Changed);
        }
        if !from_disk {
            self.scroll = Some(Scroll::Reveal(self.model.selection().head));
        }
        self.menu_dismissed = false;
        self.restart_blink(cx);
        cx.notify();
    }

    pub(super) fn schedule_highlight(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let Some(language) = self.language else {
            return;
        };
        let doc = self.model.document();
        let revision = self.model.revision();
        self.highlight_task = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let runs = cx
                .background_spawn(async move { highlight::runs(Some(language), &doc.text()) })
                .await;
            this.update(cx, |editor, cx| {
                if editor.model.revision() == revision {
                    editor.runs = Arc::new(runs);
                    editor.open_metrics.highlighted(revision);
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    pub(super) fn schedule_analysis(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let doc = self.model.document();
        let revision = self.model.revision();
        let analyzer = self.analyzer.clone();
        self.analysis_task = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let (snapshot, doc) = cx
                .background_spawn(async move {
                    let snapshot = analyzer
                        .lock()
                        .map(|mut analyzer| analyzer.analyse(&doc, revision))
                        .ok();
                    (snapshot, doc)
                })
                .await;
            let Some(snapshot) = snapshot else {
                return;
            };
            let lint_snapshot = snapshot.clone();
            let current = this
                .update(cx, |editor, cx| {
                    let current = editor.model.revision() == revision;
                    if current {
                        editor.structure = Some(snapshot);
                        cx.notify();
                    }
                    current
                })
                .unwrap_or(false);
            if !current {
                return;
            }
            cx.background_executor()
                .timer(lint::LINT_DELAY.saturating_sub(delay))
                .await;
            let diagnostics = cx
                .background_spawn(async move { lint::diagnostics(&lint_snapshot, &doc) })
                .await;
            this.update(cx, |editor, cx| {
                if editor.model.revision() == revision {
                    editor.set_diagnostics(diagnostics, cx);
                }
            })
            .ok();
        }));
    }

    fn set_diagnostics(&mut self, diagnostics: Vec<Diagnostic>, cx: &mut Context<Self>) {
        self.diagnostics = diagnostics;
        let count = self.diagnostics.len();
        if count != self.error_count {
            self.error_count = count;
            if let Some(handler) = self.on_error_count.clone() {
                cx.defer(move |cx| {
                    if let Some(window) = cx.active_window() {
                        window
                            .update(cx, |_, window, cx| handler(count, window, cx))
                            .ok();
                    }
                });
            }
        }
        cx.notify();
    }

    pub(super) fn fresh_structure(&mut self) -> Option<StructureSnapshot> {
        let revision = self.model.revision();
        if let Some(structure) = &self.structure
            && structure.is_current(revision)
        {
            return Some(structure.clone());
        }
        let snapshot = self
            .analyzer
            .lock()
            .ok()?
            .analyse(self.model.doc(), revision);
        self.structure = Some(snapshot.clone());
        Some(snapshot)
    }

    pub(super) fn restart_blink(&mut self, cx: &mut Context<Self>) {
        self.caret_on = true;
        if minicode_ui::screenshot::capturing(cx) {
            self.blink_task = None;
            return;
        }
        self.blink_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CARET_BLINK).await;
                let alive = this
                    .update(cx, |editor, cx| {
                        editor.caret_on = !editor.caret_on;
                        cx.notify();
                    })
                    .is_ok();
                if !alive {
                    break;
                }
            }
        }));
    }

    pub(super) fn editable(&self) -> bool {
        !self.read_only
    }

    pub(super) fn with_typing(
        &mut self,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut EditorModel, Typing),
    ) {
        if !self.editable() {
            return;
        }
        let snapshot = self.fresh_structure();
        let typing = Typing {
            language: self.language,
            structure: snapshot.as_ref().map(StructureSnapshot::queries),
        };
        run(&mut self.model, typing);
        self.after_change(false, cx);
    }

    pub(super) fn edit(&mut self, cx: &mut Context<Self>, run: impl FnOnce(&mut EditorModel)) {
        if !self.editable() {
            return;
        }
        self.close_completion();
        self.snippet = None;
        run(&mut self.model);
        self.after_change(false, cx);
    }

    pub(super) fn select(&mut self, cx: &mut Context<Self>, run: impl FnOnce(&mut EditorModel)) {
        run(&mut self.model);
        self.close_completion();
        if !self.snippet_contains_selection() {
            self.snippet = None;
        }
        self.navigation = None;
        self.after_change(false, cx);
    }

    pub(super) fn type_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if !self.editable() {
            return;
        }
        if self.snippet_contains_selection()
            && let Some(mut session) = self.snippet.take()
        {
            let handled = session.replace_selection(&mut self.model, text);
            self.after_change(false, cx);
            if handled {
                self.snippet = Some(session);
                let word = text.chars().all(|ch| ch.is_alphanumeric() || ch == '_');
                self.after_typing(word, cx);
                return;
            }
        }
        self.snippet = None;
        let mut chars = text.chars();
        match (chars.next(), chars.next()) {
            (Some(ch), None) if ch != '\n' => {
                self.with_typing(cx, |model, typing| {
                    typing::type_char(model, ch, typing);
                });
                self.with_typing(cx, |model, typing| {
                    typing::reindent_after_input(model, typing);
                });
                let css = self.language == Some(EditorLanguage::Css) && ch == '-';
                self.after_typing(ch.is_alphanumeric() || ch == '_' || ch == '$' || css, cx);
            }
            _ => {
                self.close_completion();
                let text = text.to_owned();
                self.with_typing(cx, |model, _| model.insert(&text));
            }
        }
    }

    pub(super) fn backspace(&mut self, cx: &mut Context<Self>) {
        if self.snippet_contains_selection()
            && let Some(mut session) = self.snippet.take()
        {
            let selection = self.model.selection();
            if let Some(field) = session
                .active_ranges()
                .iter()
                .find(|field| field.start <= selection.start() && selection.end() <= field.end)
                .cloned()
            {
                if selection.is_empty() && selection.head > field.start {
                    let before = self.model.doc().prev_char_boundary(selection.head);
                    self.model
                        .set_selection(Selection::new(before, selection.head));
                }
                if !self.model.selection().is_empty()
                    && session.replace_selection(&mut self.model, "")
                {
                    self.after_change(false, cx);
                    self.snippet = Some(session);
                    self.after_typing(false, cx);
                    return;
                }
                self.model.set_selection(selection);
            }
        }
        self.with_typing(cx, typing::backspace);
        self.after_typing(false, cx);
    }
}
