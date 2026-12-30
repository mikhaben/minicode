use gpui::{Context, Focusable, Render, Window, div, prelude::*, px};
use minicode_app_client::rules::app_search as search;
use minicode_ui::a11y::Named;
use minicode_ui::focus::TracksButton;
use minicode_ui::theme;
use minicode_ui::type_scale::{PX_11, PX_12, TypeScaled};

use super::PaletteView;

const EMPTY_PAD_X: f32 = 14.;
const EMPTY_PAD_TOP: f32 = 6.;
const EMPTY_PAD_BOTTOM: f32 = 12.;
const NO_MATCHING_COMMANDS: &str = "No matching commands";
const SEARCHING: &str = "Searching…";
const SEARCH_HINT: &str = "Type to search.";
const NO_RESULTS: &str = "No results";

pub(super) struct ScopeButtons {
    pub(super) scope: search::SearchScope,
    pub(super) include_archived: bool,
    pub(super) parent: gpui::WeakEntity<PaletteView>,
    pub(super) notices: Vec<String>,
    pub(super) errors: Vec<String>,
    pub(super) commands: bool,
    pub(super) automations: bool,
    pub(super) notes: bool,
    pub(super) jobs: bool,
    pub(super) empty: Option<&'static str>,
}

pub(super) fn empty_status(
    commands: bool,
    scope: search::SearchScope,
    rows: usize,
    loading: bool,
    query: &str,
) -> Option<&'static str> {
    if rows > 0 {
        None
    } else if commands {
        Some(NO_MATCHING_COMMANDS)
    } else if loading {
        Some(SEARCHING)
    } else if query.is_empty() {
        Some(match scope {
            search::SearchScope::Notes => "No notes yet",
            search::SearchScope::Jobs => "No jobs yet",
            _ => SEARCH_HINT,
        })
    } else {
        Some(NO_RESULTS)
    }
}

impl ScopeButtons {
    fn choose(&self, scope: search::SearchScope, window: &mut Window, cx: &mut Context<Self>) {
        let parent = self.parent.clone();
        let window = window.window_handle();
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                parent.update(cx, |view, cx| {
                    view.set_scope(scope, cx);
                    window.focus(&view.palette.focus_handle(cx), cx);
                })
            });
        });
    }

    fn toggle_archived(&self, window: &mut Window, cx: &mut Context<Self>) {
        let parent = self.parent.clone();
        let window = window.window_handle();
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                parent.update(cx, |view, cx| {
                    view.set_include_archived(!view.include_archived(), cx);
                    window.focus(&view.palette.focus_handle(cx), cx);
                })
            });
        });
    }
}

impl Render for ScopeButtons {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *theme(cx);
        let show_archived_toggle = matches!(
            self.scope,
            search::SearchScope::All | search::SearchScope::Conversations
        );
        let archived_toggle = show_archived_toggle.then(|| {
            let id = "palette-toggle-archived";
            let focus = minicode_ui::focus::tab_stop(id, window, cx);
            let active = self.include_archived;
            div()
                .id(id)
                .debug_selector(move || id.into())
                .named(gpui::Role::Button, "Archived")
                .aria_selected(active)
                .track_button(&focus)
                .ml_auto()
                .relative()
                .rounded(minicode_theme::RADIUS_DESKTOP.sm)
                .px_2()
                .py_1()
                .text_step(PX_12)
                .cursor_pointer()
                .text_color(if active {
                    look.text
                } else {
                    look.text_tertiary
                })
                .when(active, |button| button.bg(look.fill_selected))
                .when(!active, |button| {
                    button.hover(move |style| style.bg(look.fill_subtle).text_color(look.text))
                })
                .children(focus.is_focus_visible(window).then(|| {
                    minicode_ui::focus::ring(minicode_theme::RADIUS_DESKTOP.sm, px(0.), look.accent)
                }))
                .child("Archived")
                .on_click(cx.listener(|buttons, _, window, cx| buttons.toggle_archived(window, cx)))
                .on_key_down(
                    cx.listener(|buttons, event: &gpui::KeyDownEvent, window, cx| {
                        if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                            cx.stop_propagation();
                            buttons.toggle_archived(window, cx);
                        }
                    }),
                )
        });
        let scopes = (!self.commands).then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(1.))
                .px_2()
                .pt(px(6.))
                .pb(px(6.))
                .border_b_1()
                .border_color(look.stroke_separator)
                .children(
                    [
                        (search::SearchScope::All, "All", "palette-scope-all"),
                        (
                            search::SearchScope::Conversations,
                            "Conversations",
                            "palette-scope-conversations",
                        ),
                        (search::SearchScope::Files, "Files", "palette-scope-files"),
                        (
                            search::SearchScope::Projects,
                            "Projects",
                            "palette-scope-projects",
                        ),
                        (
                            search::SearchScope::Automations,
                            "Automations",
                            "palette-scope-automations",
                        ),
                        (search::SearchScope::Notes, "Notes", "palette-scope-notes"),
                        (search::SearchScope::Jobs, "Jobs", "palette-scope-jobs"),
                    ]
                    .into_iter()
                    .filter(|(scope, _, _)| match scope {
                        search::SearchScope::Automations => self.automations,
                        search::SearchScope::Notes => self.notes,
                        search::SearchScope::Jobs => self.jobs,
                        _ => true,
                    })
                    .map(|(scope, label, id)| {
                        let focus = minicode_ui::focus::tab_stop(id, window, cx);
                        let active = scope == self.scope;
                        div()
                            .id(id)
                            .debug_selector(move || id.into())
                            .named(gpui::Role::Button, label)
                            .aria_selected(active)
                            .track_button(&focus)
                            .relative()
                            .rounded(minicode_theme::RADIUS_DESKTOP.sm)
                            .px_2()
                            .py_1()
                            .text_step(PX_12)
                            .cursor_pointer()
                            .text_color(if active {
                                look.text
                            } else {
                                look.text_tertiary
                            })
                            .when(active, |button| button.bg(look.fill_selected))
                            .when(!active, |button| {
                                button.hover(move |style| {
                                    style.bg(look.fill_subtle).text_color(look.text)
                                })
                            })
                            .children(focus.is_focus_visible(window).then(|| {
                                minicode_ui::focus::ring(
                                    minicode_theme::RADIUS_DESKTOP.sm,
                                    px(0.),
                                    look.accent,
                                )
                            }))
                            .children(minicode_ui::locator::locator(
                                cx,
                                minicode_ui::locator::Target::Press,
                                Some(id.into()),
                                format!("Search in {label}").into(),
                            ))
                            .child(label)
                            .on_click(cx.listener(move |buttons, _, window, cx| {
                                buttons.choose(scope, window, cx)
                            }))
                            .on_key_down(cx.listener(
                                move |buttons, event: &gpui::KeyDownEvent, window, cx| {
                                    if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                        cx.stop_propagation();
                                        buttons.choose(scope, window, cx);
                                    }
                                },
                            ))
                    }),
                )
                .children(archived_toggle)
        });
        let empty = self.empty.map(|empty| {
            div()
                .id("palette-empty")
                .role(gpui::Role::Status)
                .px(px(EMPTY_PAD_X))
                .pt(px(EMPTY_PAD_TOP))
                .pb(px(EMPTY_PAD_BOTTOM))
                .text_step(PX_12)
                .text_color(look.text_tertiary)
                .child(empty)
        });
        div()
            .flex()
            .flex_col()
            .children(scopes)
            .when(
                !self.notices.is_empty() || !self.errors.is_empty(),
                |view| {
                    view.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .px(px(14.))
                            .py(px(6.))
                            .children(self.errors.iter().map(|error| {
                                div()
                                    .text_step(PX_12)
                                    .text_color(look.failed)
                                    .child(error.clone())
                            }))
                            .children(self.notices.iter().map(|notice| {
                                div()
                                    .text_step(PX_11)
                                    .text_color(look.text_tertiary)
                                    .child(notice.clone())
                            })),
                    )
                },
            )
            .children(empty)
    }
}
