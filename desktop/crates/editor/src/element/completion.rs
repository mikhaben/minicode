use super::{Editor, KEY_CONTEXT};
use crate::complete::{CompletionPopup, candidates};
use gpui::{
    App, Context, KeyBinding, MouseButton, MouseDownEvent, actions, anchored, deferred, div, point,
    prelude::*, px,
};
use minicode_ui::type_scale::{PX_12, TextStep, TypeScaled};
use std::ops::Range;
use std::time::Duration;

actions!(
    editor_completion,
    [
        Complete,
        CompletionNext,
        CompletionPrevious,
        CompletionPageDown,
        CompletionPageUp,
        CompletionAccept,
        CompletionClose,
        SnippetNext,
        SnippetPrevious,
        SnippetEnd,
    ]
);

pub const COMPLETION_CONTEXT: &str = "CodeEditorCompletion";
pub const SNIPPET_CONTEXT: &str = "CodeEditorSnippet";
pub const ACTIVATE_DELAY: Duration = Duration::from_millis(100);
const LIST_FONT: TextStep = PX_12;
const LIST_LINE: f32 = 1.2;
const ITEM_PADDING_Y: f32 = 2.;
const ITEM_PADDING_X: f32 = 8.;
const LIST_MAX_HEIGHT: f32 = 240.;
const LIST_MIN_WIDTH: f32 = 250.;
const ICON_WIDTH: f32 = 0.8;
const ICON_GAP: f32 = 0.6;
const ICON_OPACITY: f32 = 0.6;
const DETAIL_GAP: f32 = 8.;

pub fn bind_completion_keys(cx: &mut App) {
    let completion = Some(COMPLETION_CONTEXT);
    let snippet = Some(SNIPPET_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("ctrl-space", Complete, Some(KEY_CONTEXT)),
        KeyBinding::new("down", CompletionNext, completion),
        KeyBinding::new("up", CompletionPrevious, completion),
        KeyBinding::new("pagedown", CompletionPageDown, completion),
        KeyBinding::new("pageup", CompletionPageUp, completion),
        KeyBinding::new("enter", CompletionAccept, completion),
        KeyBinding::new("tab", CompletionAccept, completion),
        KeyBinding::new("escape", CompletionClose, completion),
        KeyBinding::new("tab", SnippetNext, snippet),
        KeyBinding::new("shift-tab", SnippetPrevious, snippet),
        KeyBinding::new("escape", SnippetEnd, snippet),
    ]);
}

pub fn icon_for(kind: &str) -> &'static str {
    match kind {
        "function" | "method" => "ƒ",
        "class" => "○",
        "interface" => "◌",
        "variable" => "𝑥",
        "constant" => "𝐶",
        "type" => "𝑡",
        "enum" => "∪",
        "property" => "□",
        "keyword" => "🔑\u{fe0e}",
        "namespace" => "▢",
        "text" => "abc",
        _ => "",
    }
}

pub fn matched_chars(label: &str, typed: &str) -> Vec<Range<usize>> {
    if typed.is_empty() {
        return Vec::new();
    }
    let lower = label.to_lowercase();
    let wanted = typed.to_lowercase();
    if lower.len() == label.len() {
        if lower.starts_with(&wanted) {
            return std::iter::once(0..wanted.len()).collect();
        }
        if let Some(at) = lower.find(&wanted) {
            return std::iter::once(at..at + wanted.len()).collect();
        }
    }
    let mut ranges = Vec::new();
    let mut wanted = wanted.chars().peekable();
    for (at, ch) in label.char_indices() {
        let Some(next) = wanted.peek() else {
            break;
        };
        if ch.to_lowercase().eq(next.to_lowercase()) {
            ranges.push(at..at + ch.len_utf8());
            wanted.next();
        }
    }
    ranges
}

pub fn page_size() -> usize {
    (LIST_MAX_HEIGHT / item_height()).floor().max(1.) as usize
}

fn item_height() -> f32 {
    LIST_FONT.size() * LIST_LINE + ITEM_PADDING_Y * 2.
}

impl Editor {
    pub fn completion(&self) -> Option<&CompletionPopup> {
        self.completion.as_ref()
    }

    pub fn snippet_active(&self) -> bool {
        self.snippet.is_some()
    }

    pub fn snippet_fields_in(&self, window: Range<usize>) -> Vec<Range<usize>> {
        self.snippet
            .iter()
            .flat_map(|session| session.fields().iter().flatten())
            .filter(|field| field.end >= window.start && field.start <= window.end)
            .cloned()
            .collect()
    }

    pub(super) fn key_context(&self) -> String {
        let mut context = KEY_CONTEXT.to_owned();
        if self.completion.is_some() {
            context.push(' ');
            context.push_str(COMPLETION_CONTEXT);
        }
        if self.snippet.is_some() {
            context.push(' ');
            context.push_str(SNIPPET_CONTEXT);
        }
        context
    }

    pub fn start_completion(&mut self, explicit: bool, cx: &mut Context<Self>) {
        let structure = self.fresh_structure();
        self.completion = candidates(&self.model, self.language, structure.as_ref(), explicit)
            .map(CompletionPopup::new);
        self.completion_explicit = explicit;
        self.completion_scroll = 0;
        cx.notify();
    }

    pub(super) fn after_typing(&mut self, word: bool, cx: &mut Context<Self>) {
        if self.completion.is_some() {
            let explicit = self.completion_explicit;
            self.start_completion(explicit, cx);
            return;
        }
        if !word {
            return;
        }
        self.completion_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(ACTIVATE_DELAY).await;
            this.update(cx, |editor, cx| editor.start_completion(false, cx))
                .ok();
        }));
    }

    pub(super) fn close_completion(&mut self) {
        self.completion = None;
        self.completion_task = None;
    }

    fn move_completion(&mut self, delta: isize, page: bool, cx: &mut Context<Self>) {
        let Some(popup) = self.completion.as_mut() else {
            return;
        };
        if page {
            popup.page(delta, page_size());
        } else {
            popup.move_by(delta);
        }
        let selected = popup.selected;
        let page = page_size();
        if selected < self.completion_scroll {
            self.completion_scroll = selected;
        } else if selected >= self.completion_scroll + page {
            self.completion_scroll = selected + 1 - page;
        }
        cx.notify();
    }

    pub fn accept_completion(&mut self, cx: &mut Context<Self>) {
        let Some(popup) = self.completion.take() else {
            return;
        };
        self.completion_task = None;
        if !self.editable() {
            return;
        }
        let session = popup.accept(&mut self.model);
        self.after_change(false, cx);
        self.snippet = session;
    }

    pub(super) fn snippet_contains_selection(&self) -> bool {
        let Some(session) = self.snippet.as_ref() else {
            return false;
        };
        let range = self.model.selection().range();
        session
            .active_ranges()
            .iter()
            .any(|field| field.start <= range.start && range.end <= field.end)
    }

    pub(super) fn completion_actions(
        &mut self,
        content: gpui::Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        content
            .on_action(cx.listener(|e, _: &Complete, _, cx| e.start_completion(true, cx)))
            .on_action(cx.listener(|e, _: &CompletionNext, _, cx| e.move_completion(1, false, cx)))
            .on_action(
                cx.listener(|e, _: &CompletionPrevious, _, cx| e.move_completion(-1, false, cx)),
            )
            .on_action(
                cx.listener(|e, _: &CompletionPageDown, _, cx| e.move_completion(1, true, cx)),
            )
            .on_action(
                cx.listener(|e, _: &CompletionPageUp, _, cx| e.move_completion(-1, true, cx)),
            )
            .on_action(cx.listener(|e, _: &CompletionAccept, _, cx| e.accept_completion(cx)))
            .on_action(cx.listener(|e, _: &CompletionClose, _, cx| {
                e.close_completion();
                cx.notify();
            }))
            .on_action(cx.listener(|e, _: &SnippetNext, _, cx| {
                if let Some(mut session) = e.snippet.take() {
                    let keep = session.next(&mut e.model);
                    e.snippet = keep.then_some(session);
                    e.after_selection_kept(cx);
                }
            }))
            .on_action(cx.listener(|e, _: &SnippetPrevious, _, cx| {
                if let Some(mut session) = e.snippet.take() {
                    session.prev(&mut e.model);
                    e.snippet = Some(session);
                    e.after_selection_kept(cx);
                }
            }))
            .on_action(cx.listener(|e, _: &SnippetEnd, _, cx| {
                e.snippet = None;
                cx.notify();
            }))
    }

    fn after_selection_kept(&mut self, cx: &mut Context<Self>) {
        let snippet = self.snippet.take();
        self.after_change(false, cx);
        self.snippet = snippet;
    }

    pub(super) fn render_completion(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let popup = self.completion.as_ref()?;
        let anchor = self.caret_bounds(popup.candidates.from)?;
        let look = self.look.clone();
        let doc = self.model.doc();
        let head = self.model.selection().head.max(popup.candidates.from);
        let typed = doc.slice(popup.candidates.from..head);
        let line = px(LIST_FONT.size() * LIST_LINE);
        let icon_width = px(LIST_FONT.size() * ICON_WIDTH);
        let icon_gap = px(LIST_FONT.size() * ICON_GAP);
        let rows = popup
            .candidates
            .items
            .iter()
            .enumerate()
            .skip(self.completion_scroll)
            .take(page_size())
            .map(|(index, item)| {
                let selected = index == popup.selected;
                let label = item.label.clone();
                let mut runs: Vec<gpui::AnyElement> = Vec::new();
                let mut at = 0;
                for range in matched_chars(&label, &typed) {
                    if range.start > at {
                        runs.push(
                            div()
                                .child(label[at..range.start].to_owned())
                                .into_any_element(),
                        );
                    }
                    runs.push(
                        div()
                            .underline()
                            .child(label[range.clone()].to_owned())
                            .into_any_element(),
                    );
                    at = range.end;
                }
                if at < label.len() {
                    runs.push(div().child(label[at..].to_owned()).into_any_element());
                }
                let icon = icon_for(&item.kind);
                div()
                    .id(("editor-completion", index))
                    .flex()
                    .items_center()
                    .px(px(ITEM_PADDING_X))
                    .py(px(ITEM_PADDING_Y))
                    .h(line + px(ITEM_PADDING_Y * 2.))
                    .when(selected, |row| {
                        row.bg(look.completion_selected).text_color(look.text)
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |editor, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            if let Some(popup) = editor.completion.as_mut() {
                                popup.selected = index;
                            }
                            editor.accept_completion(cx);
                        }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(icon_width)
                            .mr(icon_gap)
                            .text_center()
                            .opacity(ICON_OPACITY)
                            .text_step(LIST_FONT.em(if icon == "abc" { 0.5 } else { 0.9 }))
                            .child(icon),
                    )
                    .child(div().flex().children(runs))
                    .when(!item.detail.is_empty(), |row| {
                        row.child(
                            div()
                                .ml(px(DETAIL_GAP))
                                .text_color(look.completion_detail)
                                .child(item.detail.clone()),
                        )
                    })
            });
        let position = point(anchor.left(), anchor.bottom());
        Some(deferred(
            anchored().position(position).snap_to_window().child(
                div()
                    .id("editor-completion-list")
                    .debug_selector(|| "editor-completion-list".into())
                    .occlude()
                    .min_w(px(LIST_MIN_WIDTH))
                    .max_h(px(LIST_MAX_HEIGHT))
                    .overflow_hidden()
                    .bg(look.background)
                    .text_color(look.text)
                    .border_1()
                    .border_color(look.tooltip_border)
                    .rounded(look.radius_sm)
                    .font_family(look.font_family.clone())
                    .text_step(LIST_FONT)
                    .line_height(line)
                    .whitespace_nowrap()
                    .children(rows),
            ),
        ))
    }
}
