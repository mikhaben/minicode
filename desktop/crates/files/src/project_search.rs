use std::collections::HashMap;
use std::ops::Range;
use std::time::Duration;

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, ListOffset, Role,
    SharedString, Subscription, Task, Toggled, Window, div, list, prelude::*, px,
};
use minicode_connection::minicode_protocol::search::{
    SearchMatch, SearchOptions, SearchParams, SearchProject,
};
use minicode_editor::search::{SearchQuery, find_all};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::button::IconButton;
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::focus::ButtonStop;
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::list::RowList;
use minicode_ui::locator::{Target, locator};
use minicode_ui::theme::theme;
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{PX_11, PX_12, TextStep, TypeScaled};
use minicode_ui::{InputLook, TextInput};

use minicode_app_core::machine::Machine;

const DEBOUNCE: Duration = Duration::from_millis(200);
const OVERDRAW: f32 = 600.;
const MATCH_ROW: f32 = 28.;

#[cfg(test)]
#[path = "project_search_tests.rs"]
pub(crate) mod tests;

#[path = "project_search_rows.rs"]
mod rows;

pub enum SearchEvent {
    Open { matched: SearchMatch, pin: bool },
    Close,
}

struct Group {
    relative: String,
    matches: Vec<SearchMatch>,
    found: Vec<(String, Option<Range<usize>>)>,
}

#[derive(Clone, Copy)]
enum Shown {
    Group(usize),
    Match(usize, usize),
}

type ShownKey = (usize, Option<usize>);

pub struct ProjectSearch {
    machine: Machine,
    cwd: String,
    active: bool,
    query: Entity<Field>,
    include: Entity<Field>,
    exclude: Entity<Field>,
    options: SearchOptions,
    loading: bool,
    error: Option<String>,
    groups: Vec<Group>,
    count: usize,
    truncated: bool,
    results: RowList<ShownKey>,
    shown: Vec<Shown>,
    search: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<SearchEvent> for ProjectSearch {}

impl Focusable for ProjectSearch {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.query.focus_handle(cx)
    }
}

impl ProjectSearch {
    pub fn new(machine: Machine, cwd: String, cx: &mut Context<Self>) -> Self {
        let field = |label: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut field = Field::new(FieldKind::SingleLine, cx);
                field.set_label(label);
                field.set_placeholder(label, cx);
                field
            })
        };
        let query = field("Search", cx);
        let include = field("files to include", cx);
        let exclude = field("files to exclude", cx);
        let mut subscriptions = [&query, &include, &exclude]
            .into_iter()
            .map(|field| {
                cx.subscribe(field, |search, _, event, cx| {
                    if matches!(event, FieldEvent::Changed) {
                        search.refresh(cx);
                    }
                })
            })
            .collect::<Vec<_>>();
        subscriptions.push(cx.subscribe(&query, |search, _, event, cx| {
            if matches!(event, FieldEvent::Submit) {
                search.pick(0, 0, false, cx);
            }
        }));
        Self {
            machine,
            cwd,
            active: true,
            query,
            include,
            exclude,
            options: SearchOptions::default(),
            loading: false,
            error: None,
            groups: Vec::new(),
            count: 0,
            truncated: false,
            results: RowList::with_uniform_item_height(px(OVERDRAW), px(MATCH_ROW)),
            shown: Vec::new(),
            search: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.query.update(cx, |field, cx| {
            field.select_range(0..field.text().len(), cx);
        });
        window.focus(&self.query.focus_handle(cx), cx);
    }

    pub fn set_root(&mut self, cwd: String, cx: &mut Context<Self>) {
        if self.cwd != cwd {
            self.cwd = cwd;
            self.groups.clear();
            self.count = 0;
            self.sync_results();
            self.refresh(cx);
        }
    }

    pub fn set_active(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.active != active {
            self.active = active;
            self.refresh(cx);
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.search = None;
        let query = self.query.read(cx).text().trim().to_owned();
        if query.is_empty() || self.cwd.is_empty() || self.cwd == "~" {
            self.groups.clear();
            self.count = 0;
            self.truncated = false;
            self.error = None;
            self.loading = false;
            self.sync_results();
        } else if self.active {
            let filter = |field: &Entity<Field>| {
                let text = field.read(cx).text().trim();
                (!text.is_empty()).then(|| text.to_owned())
            };
            let mut options = self.options.clone();
            options.include = filter(&self.include);
            options.exclude = filter(&self.exclude);
            let highlight = SearchQuery {
                search: query.clone(),
                case_sensitive: options.case_sensitive,
                regexp: options.regex,
                ..SearchQuery::default()
            };
            let params = SearchParams {
                search_id: uuid::Uuid::new_v4().to_string(),
                root: self.cwd.clone(),
                query,
                options,
            };
            let machine = self.machine.clone();
            self.search = Some(cx.spawn(async move |search, cx| {
                cx.background_executor().timer(DEBOUNCE).await;
                let _ = search.update(cx, |search, cx| {
                    search.loading = true;
                    search.error = None;
                    cx.notify();
                });
                let request = cx.update(|cx| machine.request::<SearchProject>(params, cx));
                let result = request.await;
                let _ = search.update(cx, |search, cx| {
                    search.loading = false;
                    search.groups.clear();
                    search.count = 0;
                    search.truncated = false;
                    match result {
                        Ok(state) => {
                            search.error = state.error;
                            search.truncated = state.truncated;
                            search.arrive(state.matches, &highlight);
                        }
                        Err(error) => search.error = Some(error.to_string()),
                    }
                    search.sync_results();
                    search.results.state().scroll_to(ListOffset {
                        item_ix: 0,
                        offset_in_item: px(0.),
                    });
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    fn arrive(&mut self, matches: Vec<SearchMatch>, highlight: &SearchQuery) {
        self.count = matches.len();
        let mut paths = HashMap::new();
        for matched in matches {
            let index = *paths.entry(matched.path.clone()).or_insert_with(|| {
                self.groups.push(Group {
                    relative: matched.relative.clone(),
                    matches: Vec::new(),
                    found: Vec::new(),
                });
                self.groups.len() - 1
            });
            let preview = matched.preview.trim_end().to_owned();
            let range = find_all(highlight, &preview, Some(1))
                .ranges
                .into_iter()
                .next();
            let group = &mut self.groups[index];
            group.found.push((preview, range));
            group.matches.push(matched);
        }
    }

    #[cfg(test)]
    pub(crate) fn show_matches(
        &mut self,
        query: &str,
        matches: Vec<SearchMatch>,
        cx: &mut Context<Self>,
    ) {
        self.active = false;
        self.query.update(cx, |field, cx| field.set_text(query, cx));
        let highlight = SearchQuery {
            search: query.to_owned(),
            ..SearchQuery::default()
        };
        self.groups.clear();
        self.arrive(matches, &highlight);
        self.sync_results();
        cx.notify();
    }

    fn pick(&self, group: usize, index: usize, pin: bool, cx: &mut Context<Self>) {
        if let Some(matched) = self
            .groups
            .get(group)
            .and_then(|group| group.matches.get(index))
        {
            cx.emit(SearchEvent::Open {
                matched: matched.clone(),
                pin,
            });
        }
    }

    fn look(size: TextStep, theme: &Theme) -> InputLook {
        InputLook::minicode(theme)
            .padded(px(8.), px(6.))
            .fill(theme.fill_subtle)
            .text(size)
    }

    fn filter(id: &'static str, field: Entity<Field>, theme: &Theme) -> AnyElement {
        TextInput::new(id, field, Self::look(PX_11, theme)).into_any_element()
    }

    fn toggle(
        &self,
        index: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (label, glyph, active) = match index {
            0 => (
                "Match case",
                HugeIcon::CaseSensitive,
                self.options.case_sensitive,
            ),
            1 => (
                "Match whole word",
                HugeIcon::WholeWord,
                self.options.whole_word,
            ),
            _ => (
                "Use regular expression",
                HugeIcon::Regex,
                self.options.regex,
            ),
        };
        let (fill, hover, ink) = (theme.fill_strong, theme.fill_control, theme.text_secondary);
        div()
            .id(SharedString::from(format!("project-search-toggle-{index}")))
            .named(Role::Button, label)
            .aria_toggled(if active {
                Toggled::True
            } else {
                Toggled::False
            })
            .button_stop()
            .size(px(24.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(RADIUS_DESKTOP.xs)
            .cursor_pointer()
            .when(active, |button| button.bg(fill))
            .hover(move |style| style.bg(hover).text_color(ink))
            .tooltip(tooltip(label))
            .children(locator(
                cx,
                Target::Press,
                Some(format!("project-search-toggle-{index}").into()),
                label.into(),
            ))
            .child(
                Icon::new(
                    glyph,
                    px(14.),
                    if active { theme.text } else { theme.text_faint },
                )
                .stroke(1.75),
            )
            .on_click(cx.listener(move |search, _, _, cx| {
                match index {
                    0 => search.options.case_sensitive = !search.options.case_sensitive,
                    1 => search.options.whole_word = !search.options.whole_word,
                    _ => search.options.regex = !search.options.regex,
                }
                search.refresh(cx);
            }))
    }
}

impl Render for ProjectSearch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let unsearched = self.query.read(cx).text().trim().is_empty();
        let status = if self.loading {
            "Searching…".to_owned()
        } else if let Some(error) = &self.error {
            error.clone()
        } else if unsearched {
            "Type to search across the project".into()
        } else if self.count == 0 {
            "No results".into()
        } else {
            format!(
                "{} result{} in {} file{}{}",
                self.count,
                if self.count == 1 { "" } else { "s" },
                self.groups.len(),
                if self.groups.len() == 1 { "" } else { "s" },
                if self.truncated { " (limited)" } else { "" }
            )
        };
        div()
            .id("file-tree-project-search")
            .debug_selector(|| "file-tree-project-search".into())
            .children(locator(
                cx,
                Target::Surface,
                Some("file-tree-project-search".into()),
                "Search in files".into(),
            ))
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .on_key_down(cx.listener(|search, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape"
                    && !search.query.read(cx).is_composing()
                    && !search.include.read(cx).is_composing()
                    && !search.exclude.read(cx).is_composing()
                {
                    cx.stop_propagation();
                    cx.emit(SearchEvent::Close);
                }
            }))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(6.))
                    .py(px(4.))
                    .border_b_1()
                    .border_color(theme.stroke_separator)
                    .child(
                        IconButton::new(
                            "project-search-back",
                            HugeIcon::ChevronLeft,
                            px(16.),
                            "Back to files",
                        )
                        .size(minicode_ui::IconButtonSize::Large)
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SearchEvent::Close))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_step(PX_12)
                            .text_color(theme.text_tertiary)
                            .child("Search in files"),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .p(px(8.))
                    .border_b_1()
                    .border_color(theme.stroke_separator)
                    .child(
                        TextInput::new(
                            "project-search-query",
                            self.query.clone(),
                            InputLook {
                                padding_right: px(4.),
                                gap: px(4.),
                                ..Self::look(PX_12, &theme)
                            },
                        )
                        .trailing(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .children((0..3).map(|index| self.toggle(index, &theme, cx))),
                        ),
                    )
                    .child(Self::filter(
                        "project-search-include",
                        self.include.clone(),
                        &theme,
                    ))
                    .child(Self::filter(
                        "project-search-exclude",
                        self.exclude.clone(),
                        &theme,
                    )),
            )
            .child(
                div()
                    .min_h(px(32.))
                    .flex_none()
                    .px(px(12.))
                    .py(px(6.))
                    .text_step(PX_11)
                    .text_color(if self.error.is_some() {
                        theme.failed
                    } else {
                        theme.text_tertiary
                    })
                    .child(status),
            )
            .child(
                div()
                    .min_h_0()
                    .flex_1()
                    .flex()
                    .child(
                        div()
                            .id("project-search-results")
                            .min_w_0()
                            .min_h_0()
                            .flex_1()
                            .child(
                                list(
                                    self.results.state().clone(),
                                    cx.processor(|search, index, window, cx| {
                                        search.render_result(index, window, cx)
                                    }),
                                )
                                .size_full(),
                            ),
                    )
                    .child(self.results.scrollbar()),
            )
    }
}
