use gpui::{
    AnyElement, App, ClickEvent, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    Role, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
    px,
};
use minicode_app_client::rules::appearance::Paint;
use minicode_app_client::rules::inbox::{
    StatusGlyph, StatusTone, format_relative_time, gitlab_attention_label, item_key, item_ref,
    kind_label, label_color, status_mark,
};
use minicode_connection::minicode_protocol::inbox::{InboxItem, InboxLabel};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::row_fill::{ROW_FILL_GROUP, row_fill};
use minicode_ui::{forge_mark, paint_color, tabular_nums};

use minicode_app_client::rules::appearance::ProjectMark;
use minicode_app_core::project_mark::{MarkPlace, project_mark};
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_10, PX_11, PX_13, TextStep, TypeScaled};

pub const MARK: f32 = 14.;
pub const ESTIMATED_HEIGHT: f32 = 82.;
const STATUS_ICON: f32 = 12.;
const META_TEXT: TextStep = PX_11;
const TITLE_TEXT: TextStep = PX_13;
const TITLE_LINE: f32 = 17.875;
const DOT: f32 = 6.;
const CARD_BORDER: f32 = 1.;
const LABEL_LIMIT: usize = 2;
const COMPACT_LABEL_WIDTH: f32 = 80.;

pub fn status_glyph(glyph: StatusGlyph) -> HugeIcon {
    match glyph {
        StatusGlyph::Draft => HugeIcon::GitPullRequestDraft,
        StatusGlyph::Merged => HugeIcon::GitMerge,
        StatusGlyph::Completed => HugeIcon::CheckCircle,
        StatusGlyph::ClosedPr => HugeIcon::GitPullRequestClosed,
        StatusGlyph::ClosedIssue => HugeIcon::CircleX,
        StatusGlyph::OpenPr => HugeIcon::GitPullRequest,
        StatusGlyph::OpenIssue => HugeIcon::CircleDot,
    }
}

pub fn status_ink(tone: StatusTone, theme: &Theme) -> Hsla {
    match tone {
        StatusTone::Tertiary => theme.text_tertiary,
        StatusTone::Command => theme.command,
        StatusTone::Failed => theme.failed,
        StatusTone::Done => theme.done,
    }
}

pub fn label_chip(label: &InboxLabel, compact: bool, theme: &Theme) -> impl IntoElement + use<> {
    let dot = label_color(&label.color).map(|color| {
        div()
            .flex_none()
            .size(px(DOT))
            .rounded_full()
            .bg(paint_color(&Paint::Custom(color)))
    });
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(4.))
        .rounded(RADIUS_DESKTOP.xs)
        .px(px(6.))
        .py(px(1.))
        .bg(theme.fill_hover)
        .text_color(theme.text_tertiary)
        .text_step(if compact { PX_10 } else { META_TEXT })
        .when(compact, |chip| chip.max_w(px(COMPACT_LABEL_WIDTH)))
        .children(dot)
        .child(div().min_w_0().truncate().child(label.name.clone()))
}

fn related_text(count: usize) -> String {
    format!(
        "{count} related {}",
        if count == 1 { "thread" } else { "threads" }
    )
}

pub struct CardState<'a> {
    pub item: &'a InboxItem,
    pub active: bool,
    pub related: usize,
    pub unseen: bool,
    pub mark: Option<&'a ProjectMark>,
    pub now_ms: i64,
}

pub fn card(
    state: CardState<'_>,
    theme: &Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let CardState {
        item,
        active,
        related,
        unseen,
        mark,
        now_ms,
    } = state;
    let (glyph, tone, status) = status_mark(item);
    let kind = kind_label(item);
    let time = format_relative_time(&item.updated_at, now_ms);
    let attention = if item.provider.as_str() == "gitlab" {
        gitlab_attention_label(item.attention_reason.as_deref().unwrap_or_default())
    } else {
        String::new()
    };
    let reference = item_ref(item);
    let source = if item.repo.is_empty() {
        minicode_app_client::rules::paths::project_name(&item.project_path).to_owned()
    } else {
        item.repo.clone()
    };
    let aria = format!(
        "{} {} {reference}: {}{}{}{}",
        status.label(),
        kind.to_lowercase(),
        item.title,
        if attention.is_empty() {
            String::new()
        } else {
            format!(", {attention}")
        },
        if unseen { ", new" } else { "" },
        if related > 0 {
            format!(", {}", related_text(related))
        } else {
            String::new()
        },
    );
    let meta = if attention.is_empty() {
        format!("{kind} · {reference}")
    } else {
        format!("{kind} · {reference} · {attention}")
    };
    let hover = theme.fill_subtle;
    let hover_text = theme.text;
    let trailing = (related > 0 || !time.is_empty() || unseen).then(|| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .when(related > 0, |row| {
                row.child(
                    div()
                        .id("related")
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .text_step(META_TEXT)
                        .text_color(theme.text_tertiary)
                        .tooltip(minicode_ui::tooltip::tooltip(related_text(related)))
                        .child(Icon::new(
                            HugeIcon::MessageMultiple,
                            px(STATUS_ICON),
                            theme.text_tertiary,
                        ))
                        .font_features(tabular_nums())
                        .child(related.to_string()),
                )
            })
            .when(!time.is_empty(), |row| {
                row.child(
                    div()
                        .text_step(META_TEXT)
                        .text_color(theme.text_tertiary)
                        .font_features(tabular_nums())
                        .child(time.clone()),
                )
            })
            .when(unseen, |row| {
                row.child(div().size(px(DOT)).rounded_full().bg(theme.text))
            })
    });
    let project = mark.and_then(|mark| project_mark(mark, px(MARK), MarkPlace::Leading, cx));
    let labels = item
        .labels
        .iter()
        .take(LABEL_LIMIT)
        .map(|label| label_chip(label, true, theme))
        .collect::<Vec<_>>();
    div()
        .id(SharedString::from(format!("inbox-card-{}", item_key(item))))
        .relative()
        .children(minicode_ui::locator::locator(
            cx,
            minicode_ui::locator::Target::Press,
            Some(format!("inbox-card-{}", item_key(item)).into()),
            aria.clone().into(),
        ))
        .named(Role::Button, SharedString::from(aria))
        .flex()
        .flex_col()
        .w_full()
        .rounded(RADIUS_DESKTOP.sm)
        .group(ROW_FILL_GROUP)
        .px(px(10. + CARD_BORDER))
        .py(px(8. + CARD_BORDER))
        .cursor_pointer()
        .child(row_fill().rounded(RADIUS_DESKTOP.sm).map(|fill| {
            if active {
                fill.bg(theme.fill_selected)
            } else {
                fill.group_hover(ROW_FILL_GROUP, move |fill| fill.bg(hover))
            }
        }))
        .map(|card| {
            if active {
                card.text_color(theme.text)
            } else {
                card.text_color(theme.text_secondary)
                    .hover(move |card| card.text_color(hover_text))
            }
        })
        .reachable(minicode_outline(theme))
        .on_click(on_click)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .child(forge_mark(
                            item.provider.as_str(),
                            px(MARK),
                            if active {
                                theme.text
                            } else {
                                theme.text_secondary
                            },
                        ))
                        .child(Icon::new(
                            status_glyph(glyph),
                            px(STATUS_ICON),
                            status_ink(tone, theme),
                        ))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_step(META_TEXT)
                                .text_color(theme.text_tertiary)
                                .child(meta),
                        ),
                )
                .children(trailing),
        )
        .child(
            div()
                .mt(px(4.))
                .truncate()
                .text_step(TITLE_TEXT)
                .line_height(px(TITLE_LINE))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.text)
                .child(item.title.clone()),
        )
        .child(
            div()
                .mt(px(4.))
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(8.))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .text_step(META_TEXT)
                        .text_color(theme.text_tertiary)
                        .children(project)
                        .child(div().min_w_0().truncate().child(source)),
                )
                .when(!labels.is_empty(), |row| {
                    row.child(
                        div()
                            .flex()
                            .flex_none()
                            .min_w_0()
                            .items_center()
                            .gap(px(4.))
                            .children(labels),
                    )
                }),
        )
        .into_any_element()
}
