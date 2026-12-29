use std::collections::HashSet;

use gpui::{
    AnyElement, ClickEvent, Context, Font, FontWeight, Hsla, InteractiveElement, IntoElement,
    ParentElement, Role, StatefulInteractiveElement, Styled, TextRun, Window, canvas, div,
    prelude::FluentBuilder, px,
};
use minicode_app_client::rules::git_rules::commit_labels::{
    CommitLabel, commit_labels, spoken_labels,
};
use minicode_app_client::rules::git_rules::graph::{GRAPH_ROW_PX, LaneColor, NodeKind};
use minicode_app_client::rules::time::format_relative;
use minicode_connection::minicode_protocol::git::GitCommit;
use minicode_theme::Theme;
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, TracksButton, minicode_outline};
use minicode_ui::row_fill::{ROW_FILL_GROUP, row_fill};
use minicode_ui::type_scale::{PX_11, TextStep, TypeScaled};

use super::graph_paint::paint_graph;
use super::labels::{TITLE_MIN, more_width, named_width, plan, render_labels};
use super::{HistoryGraph, ROW_TEXT, row_surface, row_title};
use minicode_app_core::avatar::avatar_or_text;

pub(super) const AUTHOR_NAME_MIN_PANE: f32 = 420.;
const AGE_TEXT: TextStep = PX_11;
pub(super) const COLUMN_GAP: f32 = 8.;
pub(super) const AVATAR: f32 = 18.;
const AVATAR_TEXT: f32 = 8.;
pub(super) const AUTHOR_GAP: f32 = 6.;
pub(super) const AUTHOR_NAME_MAX: f32 = 120.;
const MINUTE_MS: i64 = 60_000;
const TITLE_INSET: f32 = 4.;

pub fn initials(name: &str) -> String {
    let mut words = name.split_whitespace();
    let first = words.next();
    let last = words.last();
    [first, last]
        .into_iter()
        .flatten()
        .filter_map(|word| word.chars().next())
        .flat_map(char::to_uppercase)
        .collect()
}

fn on_branch_lane(color: LaneColor) -> bool {
    matches!(color, LaneColor::Current | LaneColor::Upstream)
}

impl HistoryGraph {
    pub(super) fn age(&self, commit: &GitCommit) -> String {
        format_relative(
            commit.timestamp.saturating_mul(1000),
            (self.now)(),
            &self.clock.tz,
            self.clock.text.as_ref(),
        )
    }

    pub(super) fn measure_ages(&mut self, window: &Window) {
        let minute = (self.now)().div_euclid(MINUTE_MS);
        if self.ages_measured_at == Some(minute) {
            return;
        }
        self.age_width = widest_text(
            window,
            AGE_TEXT,
            self.rows.iter().map(|row| self.age(&row.commit)),
        );
        self.ages_measured_at = Some(minute);
    }

    pub(super) fn measure_names(&mut self, window: &Window) {
        if self.names_measured {
            return;
        }
        let names = self.rows.iter().map(|row| row.commit.author.clone());
        self.name_width = widest_text(window, ROW_TEXT, names).min(AUTHOR_NAME_MAX);
        self.names_measured = true;
    }

    fn row_background(&self, theme: &Theme, active: bool, hovered: bool) -> Hsla {
        if active {
            theme.bg.blend(theme.fill_selected)
        } else if hovered {
            theme.bg.blend(theme.fill_subtle)
        } else {
            theme.bg
        }
    }

    fn author_width(&self) -> f32 {
        if self.wide {
            AVATAR + AUTHOR_GAP + self.name_width
        } else {
            AVATAR
        }
    }

    pub(super) fn render_row(
        &self,
        index: usize,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let row = &self.rows[index];
        let head = row.item.kind == NodeKind::Head;
        let active = self.selected.as_deref() == Some(row.commit.sha.as_str());
        let hovered = self.hovered == Some(index);
        let background = self.row_background(theme, active, hovered);
        let graph = row.graph.clone();
        let graph_width = row.graph.width.max(self.graph_width);
        let title_color = if self.branch.is_none() || on_branch_lane(row.graph.node.color) {
            theme.text
        } else {
            theme.text_secondary
        };
        let title = if row.commit.subject.is_empty() {
            row.commit.short_sha.clone()
        } else {
            row.commit.subject.clone()
        };
        let labels = commit_labels(&row.item.refs, self.branch.as_deref());
        let title_area = self.pane_width
            - graph_width
            - TITLE_INSET
            - (COLUMN_GAP + self.author_width())
            - (COLUMN_GAP + self.age_width)
            - COLUMN_GAP;
        let title_weight = if head {
            FontWeight::SEMIBOLD
        } else {
            window.text_style().font_weight
        };
        let title_need = weighted_width(window, ROW_TEXT, title_weight, &title).min(TITLE_MIN);
        let plan = plan(
            labels.len(),
            !self.wide,
            title_area - title_need,
            |slot| named_width(window, &labels[slot]),
            |hidden| more_width(window, hidden),
        );
        let name = row_name(&row.commit, &labels);
        div()
            .id(("history-row", index))
            .debug_selector(move || format!("history-row-{index}"))
            .named(Role::Button, name)
            .aria_toggled(if active {
                gpui::Toggled::True
            } else {
                gpui::Toggled::False
            })
            .reachable(minicode_outline(theme))
            .relative()
            .children(minicode_ui::locator::surface(
                cx,
                row_surface(index),
                row_title(&row.commit),
            ))
            .flex()
            .h(px(GRAPH_ROW_PX))
            .w_full()
            .min_w_0()
            .items_center()
            .pr(px(COLUMN_GAP))
            .text_color(theme.text)
            .text_step(ROW_TEXT)
            .group(ROW_FILL_GROUP)
            .child(
                row_fill()
                    .when(active, |fill| fill.bg(theme.fill_selected))
                    .when(!active, |fill| {
                        fill.group_hover(ROW_FILL_GROUP, |style| style.bg(theme.fill_subtle))
                    }),
            )
            .tooltip(minicode_ui::tooltip::tooltip(row_title(&row.commit)))
            .on_hover(
                cx.listener(move |graph, hovering: &bool, _, cx| graph.hover(index, *hovering, cx)),
            )
            .on_click(
                cx.listener(move |graph, event: &ClickEvent, _, cx| graph.open(index, event, cx)),
            )
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| paint_graph(&graph, bounds, background, window),
                )
                .flex_shrink_0()
                .w(px(graph_width))
                .h(px(GRAPH_ROW_PX)),
            )
            .child(
                div()
                    .ml(px(TITLE_INSET))
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .overflow_hidden()
                    .child(
                        div()
                            .debug_selector(move || format!("history-title-{index}"))
                            .min_w_0()
                            .truncate()
                            .text_color(title_color)
                            .when(head, |title| title.font_weight(title_weight))
                            .child(title),
                    )
                    .children(render_labels(index, &labels, plan, theme)),
            )
            .child(self.author_column(index, &row.commit, theme, cx))
            .child(
                div()
                    .debug_selector(move || format!("history-age-{index}"))
                    .flex_shrink_0()
                    .ml(px(COLUMN_GAP))
                    .w(px(self.age_width))
                    .flex()
                    .justify_end()
                    .whitespace_nowrap()
                    .text_step(AGE_TEXT)
                    .text_color(theme.text_tertiary)
                    .child(self.age(&row.commit)),
            )
    }

    fn author_column(
        &self,
        index: usize,
        commit: &GitCommit,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let column = div()
            .flex_shrink_0()
            .ml(px(COLUMN_GAP))
            .w(px(self.author_width()));
        if commit.author.is_empty() {
            return column.into_any_element();
        }
        let ring = minicode_outline(theme);
        let sha = commit.sha.clone();
        column
            .child(
                div()
                    .id(("history-author", index))
                    .debug_selector(move || format!("history-author-{index}"))
                    .named(Role::Button, format!("{}, commit author", commit.author))
                    .map(|button| match self.author_focus(&commit.sha) {
                        Some(focus) => button.track_button(focus).focus_visible(move |style| {
                            style.outline(ring.width, ring.offset, ring.color)
                        }),
                        None => button.reachable(ring),
                    })
                    .aria_expanded(self.author_popup_open(&commit.sha))
                    .tooltip(minicode_ui::tooltip::tooltip(commit.author.clone()))
                    .relative()
                    .flex()
                    .max_w_full()
                    .items_center()
                    .gap(px(AUTHOR_GAP))
                    .rounded_full()
                    .on_click(cx.listener(move |graph, _, _, cx| {
                        cx.stop_propagation();
                        graph.toggle_author(&sha, cx);
                    }))
                    .children(self.author_anchor(&commit.sha).map(|anchor| anchor.probe()))
                    .child(avatar_or_text(
                        initials(&commit.author),
                        self.author_avatar(commit),
                        AVATAR,
                        AVATAR_TEXT,
                        theme,
                    ))
                    .when(self.wide, |author| {
                        author.child(
                            div()
                                .debug_selector(move || format!("history-author-name-{index}"))
                                .min_w_0()
                                .truncate()
                                .text_color(theme.text_secondary)
                                .child(commit.author.clone()),
                        )
                    }),
            )
            .into_any_element()
    }
}

pub(super) fn row_name(commit: &GitCommit, labels: &[CommitLabel]) -> String {
    match labels.is_empty() {
        true => row_title(commit),
        false => format!("{}, {}", row_title(commit), spoken_labels(labels)),
    }
}

fn widest_text(window: &Window, step: TextStep, texts: impl Iterator<Item = String>) -> f32 {
    texts
        .collect::<HashSet<String>>()
        .iter()
        .map(|text| text_width(window, step, text))
        .fold(0., f32::max)
}

pub(super) fn text_width(window: &Window, step: TextStep, text: &str) -> f32 {
    weighted_width(window, step, window.text_style().font_weight, text)
}

pub(super) fn weighted_width(
    window: &Window,
    step: TextStep,
    weight: FontWeight,
    text: &str,
) -> f32 {
    let run = TextRun {
        len: text.len(),
        font: Font {
            weight,
            ..window.text_style().font()
        },
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    window
        .text_system()
        .shape_line(text.to_owned().into(), step.px(), &[run], None)
        .width
        .ceil()
        .as_f32()
}
