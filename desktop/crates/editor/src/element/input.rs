use super::*;

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let doc = self.model.doc();
        let start = doc.from_utf16(range.start);
        let end = doc.from_utf16(range.end);
        *adjusted = Some(doc.to_utf16(start)..doc.to_utf16(end));
        Some(doc.slice(start..end))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let selection = self.model.selection();
        let doc = self.model.doc();
        let range = selection.range();
        Some(UTF16Selection {
            range: doc.to_utf16(range.start)..doc.to_utf16(range.end),
            reversed: selection.head < selection.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let doc = self.model.doc();
        self.marked
            .as_ref()
            .map(|range| doc.to_utf16(range.start)..doc.to_utf16(range.end))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editable() {
            return;
        }
        let target = self.input_target(range);
        self.marked = None;
        if target.is_none() {
            self.type_text(text, cx);
            return;
        }
        let target = target.unwrap_or_else(|| self.model.selection().range());
        self.edit(cx, |model| {
            let caret = target.start + text.len();
            model.edit(
                vec![(target, text.to_owned())],
                Selection::cursor(caret),
                EditKind::Input,
            );
        });
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editable() {
            return;
        }
        let target = self
            .input_target(range)
            .unwrap_or_else(|| self.model.selection().range());
        let start = target.start;
        let inserted = text.to_owned();
        let selection = selected.map_or(Selection::cursor(start + inserted.len()), |selected| {
            let prefix16: Vec<u16> = inserted.encode_utf16().collect();
            let to_byte =
                |unit: usize| String::from_utf16_lossy(&prefix16[..unit.min(prefix16.len())]).len();
            Selection::new(
                start + to_byte(selected.start),
                start + to_byte(selected.end),
            )
        });
        self.edit(cx, |model| {
            model.edit(vec![(target, inserted.clone())], selection, EditKind::Input)
        });
        self.marked = (!text.is_empty()).then(|| start..start + text.len());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let offset = self.model.doc().from_utf16(range.start);
        self.caret_bounds(offset)
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let offset = self.offset_at(position);
        Some(self.model.doc().to_utf16(offset))
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.model.doc().len_utf16())
    }
}

impl Editor {
    fn input_target(&self, range: Option<Range<usize>>) -> Option<Range<usize>> {
        let doc = self.model.doc();
        range
            .map(|range| doc.from_utf16(range.start)..doc.from_utf16(range.end))
            .or_else(|| self.marked.clone())
    }
}
