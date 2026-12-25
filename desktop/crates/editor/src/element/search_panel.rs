use super::{Editor, KEY_CONTEXT, Scroll};
use crate::search::{self, SearchQuery};
use gpui::{
    App, AppContext, Context, Entity, Focusable, Hsla, KeyBinding, MouseButton, Stateful,
    Subscription, Window, actions, div, prelude::*, px,
};
use minicode_ui::a11y::Named;
use minicode_ui::field::{self, Field, FieldEvent, FieldKind};
use minicode_ui::focus::Reachable;
use minicode_ui::type_scale::{PX_11, PX_12, TextStep, TypeScaled};
use minicode_ui::{HugeIcon, Icon, LucideIcon};
use minicode_ui::{InputLook, TextInput};

actions!(
    editor_search,
    [
        OpenFind,
        OpenReplace,
        FindNext,
        FindPrevious,
        CloseSearch,
        ToggleCase,
        ToggleWholeWord,
        ToggleRegex,
    ]
);

pub const PANEL_CONTEXT: &str = "CodeEditorSearch";
const ICON_SIZE: f32 = 14.;
const ICON_STROKE: f32 = 1.75;
const BUTTON: f32 = 24.;
const QUERY_HEIGHT: f32 = 26.;
const PANEL_INSET_Y: f32 = 4.;
const PANEL_ROW_GAP: f32 = 4.;
const FIELD_SIZE: TextStep = PX_12;
const COUNT_SIZE: TextStep = PX_11;
const COUNT_COLUMNS: f32 = 13.;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum SearchChord {
    #[default]
    Default,
    Disabled,
    Custom(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchKeys {
    pub find: SearchChord,
    pub replace: SearchChord,
    pub find_next: SearchChord,
    pub find_previous: SearchChord,
}

impl SearchKeys {
    pub fn hosted() -> Self {
        Self {
            find: SearchChord::Disabled,
            replace: SearchChord::Disabled,
            find_next: SearchChord::Disabled,
            find_previous: SearchChord::Disabled,
        }
    }
}

pub fn bind_search_keys(cx: &mut App, keys: &SearchKeys) {
    let primary = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    let chords = |chord: &SearchChord, defaults: Vec<String>| match chord {
        SearchChord::Default => defaults,
        SearchChord::Disabled => Vec::new(),
        SearchChord::Custom(chord) => vec![chord.clone()],
    };
    let mut bindings = Vec::new();
    for context in [KEY_CONTEXT, PANEL_CONTEXT] {
        let context = Some(context);
        for chord in chords(&keys.find, vec![format!("{primary}-f")]) {
            bindings.push(KeyBinding::new(&chord, OpenFind, context));
        }
        for chord in chords(&keys.replace, vec![format!("{primary}-alt-f")]) {
            bindings.push(KeyBinding::new(&chord, OpenReplace, context));
        }
        for chord in chords(&keys.find_next, vec!["f3".into(), format!("{primary}-g")]) {
            bindings.push(KeyBinding::new(&chord, FindNext, context));
        }
        for chord in chords(
            &keys.find_previous,
            vec!["shift-f3".into(), format!("{primary}-shift-g")],
        ) {
            bindings.push(KeyBinding::new(&chord, FindPrevious, context));
        }
    }
    let panel = Some(PANEL_CONTEXT);
    bindings.extend([
        KeyBinding::new("escape", CloseSearch, panel),
        KeyBinding::new("alt-c", ToggleCase, panel),
        KeyBinding::new("alt-w", ToggleWholeWord, panel),
        KeyBinding::new("alt-r", ToggleRegex, panel),
    ]);
    cx.bind_keys(bindings);
}

pub struct SearchPanel {
    search: Entity<Field>,
    replace: Entity<Field>,
    replace_visible: bool,
    _subscriptions: Vec<Subscription>,
}

impl SearchPanel {
    pub(super) fn height(&self) -> f32 {
        let base = QUERY_HEIGHT + 2. * PANEL_INSET_Y + 1.;
        if self.replace_visible {
            base + QUERY_HEIGHT + PANEL_ROW_GAP
        } else {
            base
        }
    }
}

#[derive(Clone, Copy)]
enum Flag {
    Case,
    Word,
    Regex,
}

impl Editor {
    pub fn open_search(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.model.selection().range();
        let selected = if selection.is_empty() || selection.len() > 100 {
            String::new()
        } else {
            self.model.doc().slice(selection)
        };
        let mut query = self.search.clone().unwrap_or(self.last_query.clone());
        if !selected.is_empty() {
            query.search = selected;
        }
        if self.panel.is_none() {
            let search = cx.new(|cx| {
                let mut field = Field::new(FieldKind::SingleLine, cx);
                field.set_placeholder("Find", cx);
                field.set_label("Find");
                field
            });
            let replace = cx.new(|cx| {
                let mut field = Field::new(FieldKind::SingleLine, cx);
                field.set_placeholder("Replace", cx);
                field.set_label("Replace");
                field
            });
            let subscriptions = vec![
                cx.subscribe_in(
                    &search,
                    window,
                    |editor, field, event, window, cx| match event {
                        FieldEvent::Changed if !field.read(cx).is_composing() => {
                            editor.commit_search(true, window, cx)
                        }
                        FieldEvent::Submit => editor.find_step(false, window, cx),
                        _ => {}
                    },
                ),
                cx.subscribe_in(
                    &replace,
                    window,
                    |editor, _, event, window, cx| match event {
                        FieldEvent::Changed => editor.commit_search(false, window, cx),
                        FieldEvent::Submit => editor.replace_step(false, cx),
                        _ => {}
                    },
                ),
            ];
            self.panel = Some(SearchPanel {
                search,
                replace,
                replace_visible: false,
                _subscriptions: subscriptions,
            });
        }
        let Some(panel) = self.panel.as_mut() else {
            return;
        };
        if replace {
            panel.replace_visible = true;
        }
        let (search, replace_field, visible) = (
            panel.search.clone(),
            panel.replace.clone(),
            panel.replace_visible,
        );
        let text = query.search.clone();
        search.update(cx, |field, cx| {
            if field.text() != text {
                field.set_text(text.clone(), cx);
            }
            field.select_range(0..text.len(), cx);
        });
        let replacement = query.replace.clone();
        replace_field.update(cx, |field, cx| {
            if field.text() != replacement {
                field.set_text(replacement, cx);
            }
        });
        self.set_search(Some(query), cx);
        if replace && visible {
            let len = replace_field.read(cx).text().len();
            replace_field.update(cx, |field, cx| field.select_range(0..len, cx));
            window.focus(&replace_field.focus_handle(cx), cx);
        } else {
            window.focus(&search.focus_handle(cx), cx);
            self.search_reveal(window, cx);
        }
        cx.notify();
    }

    pub fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.panel = None;
        self.set_search(None, cx);
        window.focus(&self.focus, cx);
    }

    pub fn search_panel_open(&self) -> bool {
        self.panel.is_some()
    }

    fn commit_search(&mut self, reveal: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.panel.as_ref() else {
            return;
        };
        let current = self.search.clone().unwrap_or_default();
        let query = SearchQuery {
            search: panel.search.read(cx).text().to_owned(),
            replace: panel.replace.read(cx).text().to_owned(),
            ..current.clone()
        };
        if query != current {
            self.set_search(Some(query), cx);
        }
        if reveal {
            self.search_reveal(window, cx);
        }
    }

    fn search_reveal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.focus.is_focused(window) {
            return;
        }
        let Some(query) = self.search.clone() else {
            return;
        };
        if query.search.is_empty() || !query.is_valid() {
            return;
        }
        let text = self.model.text();
        let found = search::find_all(&query, &text, None);
        let selection = self.model.selection().range();
        let Some(target) = found
            .ranges
            .iter()
            .find(|range| range.start >= selection.start)
            .or_else(|| found.ranges.first())
            .cloned()
        else {
            return;
        };
        if target == selection {
            return;
        }
        self.select(cx, |model| {
            model.set_selection(crate::Selection::new(target.start, target.end))
        });
        self.scroll = Some(Scroll::Match(target.start));
    }

    pub fn find_step(&mut self, backwards: bool, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.search.clone().unwrap_or(self.last_query.clone());
        if query.search.is_empty() || !query.is_valid() {
            self.open_search(false, window, cx);
            return;
        }
        let found = search::find_next(&mut self.model, &query, backwards);
        self.navigation = None;
        self.after_change(false, cx);
        if let Some(found) = found {
            self.scroll = Some(Scroll::Match(found.start));
        }
    }

    fn replace_step(&mut self, all: bool, cx: &mut Context<Self>) {
        let Some(query) = self.search.clone() else {
            return;
        };
        if query.search.is_empty() || !query.is_valid() {
            return;
        }
        self.edit(cx, |model| {
            if all {
                search::replace_all(model, &query);
            } else {
                search::replace_next(model, &query);
            }
        });
        self.scroll = Some(Scroll::Match(self.model.selection().start()));
    }

    fn toggle_flag(&mut self, flag: Flag, window: &mut Window, cx: &mut Context<Self>) {
        let mut query = self.search.clone().unwrap_or(self.last_query.clone());
        match flag {
            Flag::Case => query.case_sensitive = !query.case_sensitive,
            Flag::Word => query.whole_word = !query.whole_word,
            Flag::Regex => query.regexp = !query.regexp,
        }
        self.set_search(Some(query), cx);
        self.search_reveal(window, cx);
    }

    pub(super) fn search_actions(
        &mut self,
        content: Stateful<gpui::Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui::Div> {
        content
            .on_action(cx.listener(|e, _: &OpenFind, window, cx| e.open_search(false, window, cx)))
            .on_action(
                cx.listener(|e, _: &OpenReplace, window, cx| e.open_search(true, window, cx)),
            )
            .on_action(cx.listener(|e, _: &FindNext, window, cx| e.find_step(false, window, cx)))
            .on_action(cx.listener(|e, _: &FindPrevious, window, cx| e.find_step(true, window, cx)))
    }

    pub(super) fn render_search_panel(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let panel = self.panel.as_ref()?;
        let look = self.look.clone();
        let query = self.search.clone().unwrap_or_default();
        let counter = self.search_counter();
        let bad = !query.search.is_empty()
            && (!query.is_valid()
                || self
                    .search_count
                    .as_ref()
                    .is_some_and(|found| found.ranges.is_empty()));
        let count_width =
            self.char_width * (COUNT_COLUMNS * COUNT_SIZE.size() / f32::from(look.font_size));
        let replace_visible = panel.replace_visible;
        let mac = cfg!(target_os = "macos");
        let alt = if mac { "⌥" } else { "Alt+" };
        let primary = if mac { "⌘" } else { "Ctrl+" };
        let shift = if mac { "⇧" } else { "Shift+" };
        let query_box =
            |id: &'static str, field: Entity<Field>, invalid: bool, count: Option<String>| {
                let input = TextInput::new(
                    id,
                    field,
                    InputLook {
                        height: Some(px(QUERY_HEIGHT)),
                        radius: look.radius_sm,
                        fill: Some(look.query_fill),
                        border: Some(look.query_border),
                        focus_border: None,
                        invalid_border: look.query_invalid_border,
                        padding_left: px(8.),
                        padding_right: px(8.),
                        padding_y: px(0.),
                        gap: px(0.),
                        text_size: FIELD_SIZE,
                        font: Some(look.font_family.clone()),
                        ink: look.text,
                        muted: look.muted,
                        icon: px(14.),
                        disabled_opacity: 1.,
                    },
                )
                .invalid(invalid);
                div()
                    .flex_1()
                    .min_w_0()
                    .line_height(px(BUTTON))
                    .child(match count {
                        None => input,
                        Some(count) => input.trailing(
                            div()
                                .flex_none()
                                .w(count_width)
                                .pl(px(8.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_right()
                                .font_family(look.font_family.clone())
                                .text_step(COUNT_SIZE)
                                .text_color(if invalid { look.failed } else { look.muted })
                                .debug_selector(|| "editor-search-count".into())
                                .child(count),
                        ),
                    })
            };
        let button = |id: &'static str, name: &'static str, title: String| {
            div()
                .id(id)
                .named(gpui::Role::Button, name)
                .reachable(look.focus_outline())
                .flex()
                .items_center()
                .justify_center()
                .rounded(look.radius_sm)
                .text_color(look.muted)
                .cursor_pointer()
                .hover({
                    let (fill, text) = (look.button_hover, look.text);
                    move |style| style.bg(fill).text_color(text)
                })
                .tooltip(minicode_ui::tooltip::tooltip(title))
                .on_mouse_down(MouseButton::Left, |_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
        };
        let icon = |glyph: HugeIcon, color: Hsla| {
            Icon::new(glyph, px(ICON_SIZE), color).stroke(ICON_STROKE)
        };
        let toggle = |id: &'static str,
                      label: &'static str,
                      name: &'static str,
                      title: String,
                      active: bool,
                      flag: Flag| {
            button(id, name, title)
                .aria_toggled(if active {
                    gpui::Toggled::True
                } else {
                    gpui::Toggled::False
                })
                .size(px(BUTTON))
                .font_family(look.font_family.clone())
                .text_step(COUNT_SIZE)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .when(active, |button| {
                    button.bg(look.toggle_active).text_color(look.text)
                })
                .child(label)
                .on_click(cx.listener(move |e, _, window, cx| e.toggle_flag(flag, window, cx)))
        };
        let text_button = |id: &'static str, label: &'static str, all: bool| {
            button(id, label, label.to_owned())
                .h(px(BUTTON))
                .px(px(8.))
                .font_family(look.ui_font_family.clone())
                .text_step(COUNT_SIZE)
                .child(label)
                .on_click(cx.listener(move |e, _, _, cx| e.replace_step(all, cx)))
        };
        let search_row = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .min_w_0()
            .child(query_box(
                "editor-search-query",
                panel.search.clone(),
                bad,
                Some(counter),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .child(toggle(
                        "editor-search-case",
                        "Aa",
                        "Match Case",
                        format!("Match Case ({alt}C)"),
                        query.case_sensitive,
                        Flag::Case,
                    ))
                    .child(toggle(
                        "editor-search-word",
                        "ab",
                        "Match Whole Word",
                        format!("Match Whole Word ({alt}W)"),
                        query.whole_word,
                        Flag::Word,
                    ))
                    .child(toggle(
                        "editor-search-regex",
                        ".*",
                        "Use Regular Expression",
                        format!("Use Regular Expression ({alt}R)"),
                        query.regexp,
                        Flag::Regex,
                    )),
            );
        let replace_row = replace_visible.then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(4.))
                .min_w_0()
                .child(query_box(
                    "editor-search-replace",
                    panel.replace.clone(),
                    false,
                    None,
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .child(text_button("editor-replace-next", "Replace", false))
                        .child(text_button("editor-replace-all", "All", true)),
                )
        });
        Some(
            div()
                .key_context(PANEL_CONTEXT)
                .debug_selector(|| "editor-search-panel".into())
                .flex()
                .items_stretch()
                .gap(px(4.))
                .w_full()
                .px(px(8.))
                .py(px(PANEL_INSET_Y))
                .border_b_1()
                .border_color(look.panel_border)
                .text_color(look.text)
                .on_action(cx.listener(|e, _: &CloseSearch, window, cx| e.close_search(window, cx)))
                .on_action(cx.listener(|e, _: &ToggleCase, window, cx| {
                    e.toggle_flag(Flag::Case, window, cx)
                }))
                .on_action(cx.listener(|e, _: &ToggleWholeWord, window, cx| {
                    e.toggle_flag(Flag::Word, window, cx)
                }))
                .on_action(cx.listener(|e, _: &ToggleRegex, window, cx| {
                    e.toggle_flag(Flag::Regex, window, cx)
                }))
                .on_action(
                    cx.listener(|e, _: &OpenFind, window, cx| e.open_search(false, window, cx)),
                )
                .on_action(
                    cx.listener(|e, _: &OpenReplace, window, cx| e.open_search(true, window, cx)),
                )
                .on_action(
                    cx.listener(|e, _: &FindNext, window, cx| e.find_step(false, window, cx)),
                )
                .on_action(
                    cx.listener(|e, _: &FindPrevious, window, cx| e.find_step(true, window, cx)),
                )
                .on_action(
                    cx.listener(|e, _: &field::Newline, window, cx| e.find_step(true, window, cx)),
                )
                .child(
                    button(
                        "editor-search-expand",
                        "Toggle Replace",
                        format!("Toggle Replace ({primary}{alt}F)"),
                    )
                    .aria_expanded(replace_visible)
                    .w(px(20.))
                    .child(icon(
                        if replace_visible {
                            HugeIcon::ChevronDown
                        } else {
                            HugeIcon::ChevronRight
                        },
                        look.muted,
                    ))
                    .on_click(cx.listener(|e, _, window, cx| {
                        if let Some(panel) = e.panel.as_mut() {
                            panel.replace_visible = !panel.replace_visible;
                            if panel.replace_visible {
                                let replace = panel.replace.clone();
                                let len = replace.read(cx).text().len();
                                replace.update(cx, |field, cx| field.select_range(0..len, cx));
                                window.focus(&replace.focus_handle(cx), cx);
                            }
                        }
                        cx.notify();
                    })),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .gap(px(PANEL_ROW_GAP))
                        .min_w_0()
                        .child(search_row)
                        .children(replace_row),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .self_start()
                        .child(
                            button(
                                "editor-search-previous",
                                "Previous Match",
                                format!("Previous Match ({primary}{shift}G)"),
                            )
                            .size(px(BUTTON))
                            .child(icon(HugeIcon::ChevronUp, look.muted))
                            .on_click(
                                cx.listener(|e, _, window, cx| e.find_step(true, window, cx)),
                            ),
                        )
                        .child(
                            button(
                                "editor-search-next",
                                "Next Match",
                                format!("Next Match ({primary}G)"),
                            )
                            .size(px(BUTTON))
                            .child(icon(HugeIcon::ChevronDown, look.muted))
                            .on_click(
                                cx.listener(|e, _, window, cx| e.find_step(false, window, cx)),
                            ),
                        )
                        .child(
                            button("editor-search-close", "Close", "Close (Escape)".into())
                                .size(px(BUTTON))
                                .child(
                                    Icon::new(LucideIcon::X, px(ICON_SIZE), look.muted)
                                        .stroke(ICON_STROKE),
                                )
                                .on_click(
                                    cx.listener(|e, _, window, cx| e.close_search(window, cx)),
                                ),
                        ),
                ),
        )
    }
}
