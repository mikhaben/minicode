use std::collections::HashSet;

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role, Styled, Task,
    Window, div, px,
};
use minicode_app_client::rules::git_rules::graph::{GRAPH_ROW_PX, LANE_PITCH};
use minicode_connection::minicode_protocol::git::{
    GitCommit, GitHistory, GitHistoryCursor, GitHistoryMethod, GitHistoryParams,
};
use minicode_theme::Theme;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_11, TextStep, TypeScaled};
use minicode_ui::{Button, ButtonSize};

use super::{HISTORY_PAGE, HistoryGraph};
use minicode_app_core::session_notice::RETRY;

const PREFETCH_ROWS: usize = 50;
const SPINNER: f32 = 12.;
const FOOTER_GAP: f32 = 8.;
const FOOTER_TEXT: TextStep = PX_11;
const LOADING: &str = "Loading commits";

#[derive(Default)]
pub(super) struct Pages {
    pub(super) first: Option<GitHistory>,
    pub(super) next: Option<GitHistoryCursor>,
    pub(super) error: Option<String>,
    pub(super) reload: Option<super::reload::Reload>,
    loading: Option<Task<()>>,
}

impl Pages {
    pub(super) fn starting_at(first: &GitHistory) -> Self {
        Self {
            first: Some(first.clone()),
            next: first.next.clone(),
            ..Self::default()
        }
    }

    pub(super) fn reloaded(first: GitHistory, next: Option<GitHistoryCursor>) -> Self {
        Self {
            first: Some(first),
            next,
            ..Self::default()
        }
    }

    pub(super) fn page_size(first: &GitHistory) -> u32 {
        u32::try_from(first.commits.len())
            .unwrap_or(HISTORY_PAGE)
            .clamp(1, HISTORY_PAGE)
    }

    pub(super) fn stop_loading(&mut self) {
        self.loading = None;
    }

    pub(super) fn footer(&self) -> bool {
        self.next.is_some() || self.error.is_some()
    }

    pub(super) fn loading(&self) -> bool {
        self.loading.is_some()
    }
}

impl HistoryGraph {
    pub(super) fn load_near_end(&self, last_drawn: usize, window: &Window, cx: &mut Context<Self>) {
        let near = last_drawn + PREFETCH_ROWS >= self.rows.len();
        let idle =
            !self.pages.loading() && self.pages.error.is_none() && self.pages.reload.is_none();
        if near && idle && self.pages.next.is_some() {
            cx.defer_in(window, |graph, _, cx| graph.load_more(cx));
        }
    }

    pub(super) fn load_more(&mut self, cx: &mut Context<Self>) {
        let Some(after) = self.pages.next.clone() else {
            return;
        };
        if self.pages.loading() {
            return;
        }
        self.pages.error = None;
        let limit = self
            .pages
            .first
            .as_ref()
            .map_or(HISTORY_PAGE, Pages::page_size);
        let request = self.machine.request::<GitHistoryMethod>(
            GitHistoryParams {
                cwd: self.cwd.clone(),
                limit: Some(limit),
                after: Some(after),
            },
            cx,
        );
        self.pages.loading = Some(cx.spawn(async move |graph, cx| {
            let answer = request.await;
            let _ = graph.update(cx, |graph, cx| {
                graph.pages.loading = None;
                match answer {
                    Ok(page) => graph.append(page, cx),
                    Err(error) => graph.pages.error = Some(super::super::problem(error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn append(&mut self, page: GitHistory, cx: &mut Context<Self>) {
        let held: HashSet<&str> = self
            .rows
            .iter()
            .map(|row| row.commit.sha.as_str())
            .collect();
        let fresh: Vec<GitCommit> = page
            .commits
            .into_iter()
            .filter(|commit| !held.contains(commit.sha.as_str()))
            .collect();
        if fresh.is_empty() {
            self.pages.next = None;
            return;
        }
        self.pages.next = page.next;
        let commits = std::mem::take(&mut self.rows)
            .into_iter()
            .map(|row| row.commit)
            .chain(fresh)
            .collect();
        self.set_commits(commits);
        self.ask_authors(false, cx);
    }

    pub(super) fn render_footer(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let row = div()
            .h(px(GRAPH_ROW_PX))
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(FOOTER_GAP))
            .pl(px(LANE_PITCH - SPINNER / 2.))
            .pr(px(FOOTER_GAP))
            .text_step(FOOTER_TEXT);
        let Some(error) = self.pages.error.clone() else {
            return row
                .id("history-page-loading")
                .debug_selector(|| "history-page-loading".to_owned())
                .named(Role::Status, LOADING)
                .text_color(theme.text_tertiary)
                .child(super::super::changes::spinner(
                    "history-page-spinner",
                    SPINNER,
                    theme.text_tertiary,
                ))
                .child(LOADING)
                .into_any_element();
        };
        row.debug_selector(|| "history-page-error".to_owned())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(theme.failed)
                    .child(error),
            )
            .child(
                Button::quiet("history-page-retry", RETRY)
                    .size(ButtonSize::Compact)
                    .on_click(cx.listener(|graph, _, _, cx| graph.retry(cx))),
            )
            .into_any_element()
    }
}
