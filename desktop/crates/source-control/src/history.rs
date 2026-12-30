use std::rc::Rc;

use gpui::{
    ClickEvent, Context, EventEmitter, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, Render, Styled, UniformListScrollHandle, Window, canvas, div, px, uniform_list,
};
mod author_popup;
#[cfg(test)]
mod author_tests;
mod authors;
#[cfg(all(test, target_os = "macos"))]
mod capture_tests;
#[cfg(test)]
mod card_tests;
#[cfg(test)]
mod column_tests;
mod columns;
mod commit_card;
#[cfg(test)]
mod control_tests;
mod graph_paint;
#[cfg(test)]
mod label_tests;
mod labels;
#[cfg(test)]
mod page_tests;
mod pages;
mod reload;
#[cfg(test)]
mod reload_tests;
mod row;
use minicode_app_client::rules::git_rules::graph::{
    CommitRef, GraphCommit, HistoryItem, HistoryItemGraph, LANE_PITCH, LaneColor,
    history_item_graph, layout_git_graph,
};
use minicode_connection::minicode_protocol::git::{
    GitCommit, GitHistory, GitHistoryMethod, GitHistoryParams, GitRefKind,
};
use minicode_theme::{GIT_GRAPH_COLORS, Theme, terminal_rgb};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::theme::theme;
use row::AUTHOR_NAME_MIN_PANE;
pub use row::initials;

use minicode_app_core::clock::Clock;
use minicode_app_core::machine::Machine;
use minicode_ui::type_scale::{PX_12, PX_13, TextStep, TypeScaled};

const HISTORY_PAGE: u32 = 200;

const HEADER_HEIGHT: f32 = 36.;
const HEADER_GAP: f32 = 6.;
const BRANCH_ICON: f32 = 14.;
const BRANCH_TEXT: TextStep = PX_13;
const DETACHED_HEAD: &str = "Detached HEAD";
const ROW_TEXT: TextStep = PX_12;
const SHARED_GRAPH_LANES: f32 = 8.;
const SHARED_GRAPH_MAX: f32 = LANE_PITCH * (SHARED_GRAPH_LANES + 1.);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HistoryEvent {
    OpenCommit { commit: GitCommit, pin: bool },
}

pub struct Row {
    pub commit: GitCommit,
    pub item: HistoryItem,
    pub graph: HistoryItemGraph,
}

pub fn history_rows(commits: Vec<GitCommit>) -> Vec<Row> {
    let graph = commits
        .iter()
        .map(|commit| GraphCommit {
            sha: commit.sha.clone(),
            parents: commit.parents.clone(),
            head: commit.head,
            refs: commit
                .refs
                .iter()
                .map(|commit_ref| CommitRef {
                    name: commit_ref.name.clone(),
                    kind: ref_kind(commit_ref.kind).to_owned(),
                })
                .collect(),
        })
        .collect::<Vec<_>>();
    commits
        .into_iter()
        .zip(layout_git_graph(&graph))
        .map(|(commit, item)| {
            let graph = history_item_graph(&item);
            Row {
                commit,
                item,
                graph,
            }
        })
        .collect()
}

fn ref_kind(kind: GitRefKind) -> &'static str {
    match kind {
        GitRefKind::Local => "local",
        GitRefKind::Remote => "remote",
        GitRefKind::Tag => "tag",
        GitRefKind::Unknown => "unknown",
    }
}

pub fn row_title(commit: &GitCommit) -> String {
    let title = format!("{} {}", commit.short_sha, commit.subject);
    match commit.author.is_empty() {
        true => title,
        false => format!("{title} — {}", commit.author),
    }
}

pub fn lane_color(color: LaneColor) -> Hsla {
    terminal_rgb(match color {
        LaneColor::Lane(index) => GIT_GRAPH_COLORS.lanes[index % GIT_GRAPH_COLORS.lanes.len()],
        LaneColor::Current => GIT_GRAPH_COLORS.current,
        LaneColor::Upstream => GIT_GRAPH_COLORS.upstream,
    })
}

pub struct HistoryGraph {
    machine: Machine,
    cwd: String,
    now: fn() -> i64,
    clock: Rc<Clock>,
    wide: bool,
    pane_width: f32,
    graph_width: f32,
    graph_column: columns::GraphColumn,
    age_width: f32,
    ages_measured_at: Option<i64>,
    name_width: f32,
    names_measured: bool,
    branch: Option<String>,
    selected: Option<String>,
    rows: Vec<Row>,
    pages: pages::Pages,
    loaded: bool,
    error: Option<String>,
    hovered: Option<usize>,
    scroll: UniformListScrollHandle,
    scrollbar: minicode_ui::scrollbar::ScrollbarState,
    authors: authors::Authors,
    popup: author_popup::AuthorPopup,
    _loading: Option<super::resource::Binding<GitHistory>>,
}

impl EventEmitter<HistoryEvent> for HistoryGraph {}

const FIRST_ROW_SURFACE: &str = "git-history-row";

fn row_surface(index: usize) -> gpui::SharedString {
    match index {
        0 => FIRST_ROW_SURFACE.into(),
        index => format!("{FIRST_ROW_SURFACE}-{index}").into(),
    }
}

impl HistoryGraph {
    pub fn new(
        machine: Machine,
        cwd: String,
        now: fn() -> i64,
        clock: Rc<Clock>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut graph = Self {
            machine,
            cwd,
            now,
            clock,
            wide: false,
            pane_width: 0.,
            graph_width: 0.,
            graph_column: Default::default(),
            age_width: 0.,
            ages_measured_at: None,
            name_width: 0.,
            names_measured: false,
            branch: None,
            selected: None,
            rows: Vec::new(),
            pages: Default::default(),
            loaded: false,
            error: None,
            hovered: None,
            scroll: UniformListScrollHandle::new(),
            scrollbar: Default::default(),
            authors: Default::default(),
            popup: author_popup::AuthorPopup::new(cx),
            _loading: None,
        };
        graph.reload(cx);
        graph
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn branch(&self) -> Option<&str> {
        self.branch.as_deref()
    }

    pub fn set_branch(&mut self, branch: Option<String>, cx: &mut Context<Self>) {
        if self.branch != branch {
            self.branch = branch;
            cx.notify();
        }
    }

    pub fn set_clock(&mut self, clock: Rc<Clock>, cx: &mut Context<Self>) {
        self.clock = clock;
        self.ages_measured_at = None;
        cx.notify();
    }

    pub fn set_selected(&mut self, sha: Option<String>, cx: &mut Context<Self>) {
        if self.selected != sha {
            self.selected = sha;
            cx.notify();
        }
    }

    fn has_project(&self) -> bool {
        !self.cwd.is_empty() && self.cwd != "~"
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if !self.has_project() {
            self._loading = None;
            return;
        }
        let source = super::resource::method::<GitHistoryMethod>(
            &self.machine,
            &self.cwd,
            GitHistoryParams {
                cwd: self.cwd.clone(),
                limit: Some(HISTORY_PAGE),
                after: None,
            },
            cx,
        );
        let snapshot = source.read(cx).snapshot.clone();
        self.apply_history(&snapshot, cx);
        super::resource::follow(&mut self._loading, source, Self::apply_history, cx);
    }

    fn apply_history(
        &mut self,
        snapshot: &super::resource::Snapshot<GitHistory>,
        cx: &mut Context<Self>,
    ) {
        if let Some(history) = &snapshot.data {
            self.follow_first_page(history, cx);
        }
        self.error = snapshot.error.clone();
        self.loaded = snapshot.settled;
        cx.notify();
    }

    fn set_commits(&mut self, commits: Vec<GitCommit>) {
        self.rows = history_rows(commits);
        self.ages_measured_at = None;
        self.names_measured = false;
        self.keep_author_popup_on_listed_commits();
    }

    fn measure_pane(&mut self, width: gpui::Pixels, cx: &mut Context<Self>) {
        let width = width.as_f32();
        if width != self.pane_width {
            self.pane_width = width;
            self.wide = width >= AUTHOR_NAME_MIN_PANE;
            cx.notify();
        }
    }

    fn open(&mut self, index: usize, event: &ClickEvent, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(index) else {
            return;
        };
        cx.emit(HistoryEvent::OpenCommit {
            commit: row.commit.clone(),
            pin: event.click_count() > 1,
        });
    }

    fn hover(&mut self, index: usize, hovering: bool, cx: &mut Context<Self>) {
        let next = if hovering {
            Some(index)
        } else if self.hovered == Some(index) {
            None
        } else {
            self.hovered
        };
        if next != self.hovered {
            self.hovered = next;
            cx.notify();
        }
    }

    fn render_header(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let branch = self
            .branch
            .clone()
            .unwrap_or_else(|| DETACHED_HEAD.to_owned());
        div()
            .debug_selector(|| "history-header".to_owned())
            .flex()
            .flex_shrink_0()
            .w_full()
            .h(px(HEADER_HEIGHT))
            .items_center()
            .gap(px(HEADER_GAP))
            .pl(px(12.))
            .pr(px(6.))
            .border_b_1()
            .border_color(theme.stroke_separator)
            .child(Icon::new(
                HugeIcon::GitBranch,
                px(BRANCH_ICON),
                theme.text_tertiary,
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_step(BRANCH_TEXT)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(branch),
            )
            .child(
                minicode_ui::IconButton::new(
                    "history-refresh",
                    HugeIcon::RefreshCw,
                    px(BRANCH_ICON),
                    "Refresh history",
                )
                .size(minicode_ui::IconButtonSize::Medium)
                .on_click(cx.listener(|graph, _, _, cx| {
                    super::resource::refresh(&graph.machine, &graph.cwd, false, cx);
                    graph.refresh_held_pages(cx);
                    graph.ask_authors(true, cx);
                })),
            )
    }

    fn notice(text: String, color: Hsla, size: f32, pad_y: f32) -> impl IntoElement {
        div()
            .px(px(12.))
            .py(px(pad_y))
            .text_size(px(size))
            .text_color(color)
            .child(text)
    }
}

impl Render for HistoryGraph {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        self.measure_ages(window);
        self.measure_names(window);
        let header = self.render_header(&theme, cx);
        let pane = cx.entity().downgrade();
        let root = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .child(
                canvas(
                    move |bounds, _, cx| {
                        let _ =
                            pane.update(cx, |graph, cx| graph.measure_pane(bounds.size.width, cx));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(header);
        let mut notices = Vec::new();
        if let Some(error) = &self.error {
            notices.push(
                Self::notice(error.clone(), theme.failed, ROW_TEXT.size(), 8.).into_any_element(),
            );
        }
        let empty = if !self.has_project() {
            Some("No project folder")
        } else if self.rows.is_empty() && self.error.is_none() {
            Some("No commits yet")
        } else {
            None
        };
        if let Some(empty) = empty {
            notices.push(
                Self::notice(empty.to_owned(), theme.text_tertiary, ROW_TEXT.size(), 8.)
                    .into_any_element(),
            );
        }
        let count = match empty {
            Some(_) => 0,
            None => self.rows.len() + usize::from(self.pages.footer()),
        };
        let list = uniform_list(
            "history-graph-rows",
            count,
            cx.processor(move |graph, range: std::ops::Range<usize>, window, cx| {
                let drawn = graph.drawn_rows(window);
                graph.place_graph_column(&drawn, window, cx);
                graph.load_near_end(drawn.rows.end, window, cx);
                range
                    .map(|index| match index < graph.rows.len() {
                        true => graph
                            .render_row(index, &theme, window, cx)
                            .into_any_element(),
                        false => graph.render_footer(&theme, cx),
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .h_full();
        let bar = minicode_ui::scrollbar::scroll_handle_bar(
            &self.scroll.0.borrow().base_handle,
            &self.scrollbar,
            minicode_ui::scrollbar::ScrollbarColors::minicode(&theme),
        );
        let popup = self.render_author_popup(&theme, window, cx);
        root.children(notices)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .on_scroll_wheel(cx.listener(|graph, _, _, cx| graph.close_author(cx)))
                    .child(list)
                    .child(bar),
            )
            .children(popup)
    }
}
