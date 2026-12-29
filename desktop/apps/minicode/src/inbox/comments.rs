use gpui::Role;
use gpui::{
    AnyElement, App, Context, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, canvas, div, linear_color_stop,
    linear_gradient, prelude::FluentBuilder, px,
};
use minicode_app_client::rules::inbox::{format_relative_time, review_state_label, updated_ms};
use minicode_app_client::rules::inbox_media::avatar_url;
use minicode_connection::minicode_protocol::inbox::{InboxComment, InboxCommit, InboxThread};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::redraw::redraw_next_frame;

use crate::inbox::detail::{InboxDetail, ReplyTarget};
use crate::inbox::media::avatar;
use minicode_source_control::changes::spinner;
use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TypeScaled};

pub const CLAMPED_BODY: f32 = 180.;
const CLAMP_SLACK: f32 = 48.;
const RAIL: f32 = 20.;
const GAP: f32 = 12.;
const FADE_FROM: f32 = 0.6;
pub const SHOW_MORE: &str = "Show more";

pub fn clamp_fade(theme: &Theme) -> (f32, Hsla, Hsla) {
    let card = theme.bg.blend(theme.fill_subtle);
    (
        (CLAMPED_BODY * (1. - FADE_FROM)).round(),
        card.opacity(0.),
        card,
    )
}
pub const SHOW_LESS: &str = "Show less";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TimelineItem {
    Comment(Box<InboxComment>),
    Commits {
        author: String,
        commits: Vec<InboxCommit>,
    },
}

pub fn is_review_event(comment: &InboxComment) -> bool {
    comment.kind == "review" && comment.body.trim().is_empty() && comment.replies.is_empty()
}

pub fn timeline(thread: &InboxThread) -> Vec<TimelineItem> {
    let mut entries = thread
        .comments
        .iter()
        .map(|comment| (updated_ms(&comment.created_at), Some(comment), None))
        .chain(
            thread
                .commits
                .iter()
                .map(|commit| (updated_ms(&commit.committed_date), None, Some(commit))),
        )
        .collect::<Vec<_>>();
    entries.sort_by_key(|(at, _, _)| *at);
    let mut items = Vec::<TimelineItem>::new();
    for (_, comment, commit) in entries {
        if let Some(comment) = comment {
            items.push(TimelineItem::Comment(Box::new(comment.clone())));
            continue;
        }
        let Some(commit) = commit else {
            continue;
        };
        match items.last_mut() {
            Some(TimelineItem::Commits { author, commits }) if *author == commit.author => {
                commits.push(commit.clone())
            }
            _ => items.push(TimelineItem::Commits {
                author: commit.author.clone(),
                commits: vec![commit.clone()],
            }),
        }
    }
    items
}

pub fn activity_counts(thread: &InboxThread) -> String {
    let comments = thread
        .comments
        .iter()
        .filter(|comment| !is_review_event(comment))
        .map(|comment| 1 + comment.replies.len())
        .sum::<usize>();
    let commits = thread.commits.len();
    let comments = if comments == 1 {
        "1 comment".to_owned()
    } else {
        format!("{comments} comments")
    };
    match commits {
        0 => comments,
        1 => format!("{comments} · 1 commit"),
        _ => format!("{comments} · {commits} commits"),
    }
}

fn location(comment: &InboxComment) -> String {
    let path = comment.path.trim();
    match comment.line {
        _ if path.is_empty() => String::new(),
        Some(line) if line > 0 => format!("{path}:{line}"),
        _ => path.to_owned(),
    }
}

fn rail(first: bool, last: bool, lead: f32, node: AnyElement, theme: &Theme) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .w(px(RAIL))
        .child(
            div()
                .flex_none()
                .w(px(1.))
                .h(px(lead))
                .when(!first, |line| line.bg(theme.fill_control)),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .size(px(RAIL))
                .items_center()
                .justify_center()
                .child(node),
        )
        .when(!last, |rail| {
            rail.child(div().flex_1().w(px(1.)).bg(theme.fill_control))
        })
}

fn stop(
    first: bool,
    last: bool,
    card: bool,
    node: AnyElement,
    body: AnyElement,
    theme: &Theme,
) -> AnyElement {
    div()
        .flex()
        .gap(px(GAP))
        .child(rail(first, last, if card { 8. } else { 0. }, node, theme))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .when(!last, |body| body.pb(px(12.)))
                .child(body),
        )
        .into_any_element()
}

fn event_line(name: &str, action: &str, time: &str, theme: &Theme) -> AnyElement {
    div()
        .flex()
        .h(px(20.))
        .min_w_0()
        .items_center()
        .gap(px(6.))
        .text_step(PX_12)
        .text_color(theme.text_tertiary)
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(name.to_owned()),
        )
        .child(div().flex_none().child(action.to_owned()))
        .when(!time.is_empty(), |line| {
            line.child(div().child("·"))
                .child(div().flex_none().child(time.to_owned()))
        })
        .into_any_element()
}

impl InboxDetail {
    fn reply_target(&self, comment: &InboxComment) -> Option<ReplyTarget> {
        let thread = comment.thread_id.trim();
        (self.item.provider.as_str() != "gitlab" && !thread.is_empty()).then(|| ReplyTarget {
            id: comment.id.clone(),
            author: if comment.author.is_empty() {
                "ghost".to_owned()
            } else {
                comment.author.clone()
            },
            thread_id: thread.to_owned(),
        })
    }

    fn comment_header(
        &self,
        comment: &InboxComment,
        nested: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let now = jiff::Timestamp::now().as_millisecond();
        let time = format_relative_time(&comment.created_at, now);
        let review = review_state_label(&comment.state);
        let name = if comment.author.is_empty() {
            "ghost"
        } else {
            comment.author.as_str()
        };
        let person = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .when(nested, |person| {
                person.child(self.person(name, &comment.author_avatar_url, 20., 10., theme))
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text)
                    .child(name.to_owned()),
            );
        let state = comment.state.trim().to_uppercase();
        let state_ink = match state.as_str() {
            "APPROVED" => Some(theme.done),
            "CHANGES_REQUESTED" => Some(theme.failed),
            _ => None,
        };
        let opens = if self.item.provider.as_str() == "gitlab" {
            "Open on GitLab"
        } else {
            "Open on GitHub"
        };
        let mut parts: Vec<AnyElement> = Vec::new();
        for (index, part) in [
            review.to_owned(),
            location(comment),
            String::new(),
            time.clone(),
        ]
        .into_iter()
        .enumerate()
        {
            let part = if index == 2 && comment.resolved {
                "Resolved".to_owned()
            } else {
                part
            };
            if part.is_empty() {
                continue;
            }
            let link = !comment.url.is_empty() && index == 3;
            let url = comment.url.clone();
            let ink = state_ink
                .or((index == 2).then_some(theme.done))
                .unwrap_or(theme.text_tertiary);
            let hover = theme.text;
            parts.push(div().child("·").into_any_element());
            parts.push(if link {
                div()
                    .id(SharedString::from(format!("comment-time-{}", comment.id)))
                    .named(Role::Button, SharedString::from(part.clone()))
                    .cursor_pointer()
                    .tooltip(minicode_ui::tooltip::tooltip(opens))
                    .reachable(minicode_outline(theme))
                    .hover(move |time| time.text_color(hover))
                    .on_click(move |_, _, cx| cx.open_url(&url))
                    .child(part)
                    .into_any_element()
            } else {
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(ink)
                    .child(part)
                    .into_any_element()
            });
        }
        if let Some(target) = self.reply_target(comment) {
            let hover = theme.text;
            parts.push(div().child("·").into_any_element());
            parts.push(
                div()
                    .id(SharedString::from(format!("comment-reply-{}", comment.id)))
                    .named(Role::Button, "Reply")
                    .cursor_pointer()
                    .hover(move |reply| reply.text_color(hover))
                    .reachable(minicode_outline(theme))
                    .on_click(cx.listener(move |detail, _, window, cx| {
                        detail.reply(target.clone(), window, cx)
                    }))
                    .child("Reply")
                    .into_any_element(),
            );
        }
        div()
            .flex()
            .flex_wrap()
            .min_w_0()
            .items_center()
            .gap_x(px(8.))
            .gap_y(px(4.))
            .text_step(PX_12)
            .text_color(theme.text_tertiary)
            .child(person)
            .children(parts)
            .into_any_element()
    }

    fn collapsible(
        &self,
        comment: &InboxComment,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = comment.id.clone();
        let parts = self.bodies.get(&id).cloned().unwrap_or_default();
        let body = self.body(&format!("comment-{id}"), &parts, theme, cx);
        let measured = self.heights.borrow().get(&id).copied();
        let overflows = measured.is_some_and(|height| height > CLAMPED_BODY + CLAMP_SLACK);
        let expanded = self.expanded.contains(&id);
        let clamped = overflows && !expanded;
        let heights = self.heights.clone();
        let key = id.clone();
        let inner = div()
            .relative()
            .child(
                canvas(
                    move |bounds, window, _| {
                        let height = f32::from(bounds.size.height);
                        let previous = heights.borrow_mut().insert(key.clone(), height);
                        if previous != Some(height) {
                            redraw_next_frame(window);
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            .child(body);
        let hover = theme.text;
        div()
            .child(div().relative().child(inner).when(clamped, |clip| {
                let (height, from, to) = clamp_fade(theme);
                clip.max_h(px(CLAMPED_BODY)).overflow_hidden().child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .h(px(height))
                        .bg(linear_gradient(
                            180.,
                            linear_color_stop(from, 0.),
                            linear_color_stop(to, 1.),
                        )),
                )
            }))
            .when(overflows, |body| {
                body.child(
                    div()
                        .id(SharedString::from(format!("comment-more-{id}")))
                        .named(Role::Button, if expanded { SHOW_LESS } else { SHOW_MORE })
                        .mt(px(6.))
                        .text_step(PX_12)
                        .text_color(theme.text_tertiary)
                        .cursor_pointer()
                        .reachable(minicode_outline(theme))
                        .hover(move |more| more.text_color(hover))
                        .on_click(cx.listener(move |detail, _, _, cx| {
                            if !detail.expanded.remove(&id) {
                                detail.expanded.insert(id.clone());
                            }
                            cx.notify();
                        }))
                        .child(if expanded { SHOW_LESS } else { SHOW_MORE }),
                )
            })
            .into_any_element()
    }

    fn comment_card(
        &self,
        comment: &InboxComment,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let has_body = !comment.body.trim().is_empty();
        let has_replies = !comment.replies.is_empty();
        let replies = comment
            .replies
            .iter()
            .enumerate()
            .map(|(index, reply)| {
                let parts = self.bodies.get(&reply.id).cloned().unwrap_or_default();
                div()
                    .py(px(10.))
                    .when(index > 0, |reply| {
                        reply.border_t_1().border_color(theme.stroke_separator)
                    })
                    .child(self.comment_header(reply, true, theme, cx))
                    .when(!reply.body.trim().is_empty(), |row| {
                        row.child(div().mt(px(8.)).child(self.body(
                            &format!("comment-{}", reply.id),
                            &parts,
                            theme,
                            cx,
                        )))
                    })
            })
            .collect::<Vec<_>>();
        div()
            .overflow_hidden()
            .rounded(RADIUS_DESKTOP.sm)
            .border_1()
            .border_color(theme.stroke_control)
            .bg(theme.fill_subtle)
            .child(
                div()
                    .min_h(px(36.))
                    .flex()
                    .items_center()
                    .px(px(12.))
                    .py(px(6.))
                    .when(has_body || has_replies, |header| {
                        header.border_b_1().border_color(theme.stroke_separator)
                    })
                    .child(self.comment_header(comment, false, theme, cx)),
            )
            .when(has_body, |card| {
                card.child(
                    div()
                        .px(px(12.))
                        .py(px(10.))
                        .child(self.collapsible(comment, theme, cx)),
                )
            })
            .when(has_replies, |card| {
                card.child(
                    div()
                        .border_t_1()
                        .border_color(theme.stroke_separator)
                        .px(px(12.))
                        .children(replies),
                )
            })
            .into_any_element()
    }

    fn timeline_avatar(&self, login: &str, src: &str, theme: &Theme) -> AnyElement {
        let url = avatar_url(self.item.provider.as_str(), login, src);
        let name = if login.is_empty() { "ghost" } else { login };
        avatar(name, &url, 20., 10., theme)
    }

    pub(super) fn timeline_rows(item: &TimelineItem) -> usize {
        match item {
            TimelineItem::Commits { commits, .. } => 1 + commits.len(),
            TimelineItem::Comment(_) => 1,
        }
    }

    pub(super) fn timeline_row(
        &self,
        index: usize,
        sub: usize,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let timeline = self.timeline.clone();
        let item = &timeline[index];
        let first = index == 0;
        let last = index + 1 == timeline.len();
        let now = jiff::Timestamp::now().as_millisecond();
        match item {
            TimelineItem::Comment(comment) if is_review_event(comment) => {
                let state = comment.state.trim().to_uppercase();
                let (verb, icon, ink) = match state.as_str() {
                    "APPROVED" => ("approved", HugeIcon::CheckCircle, theme.done),
                    "CHANGES_REQUESTED" => ("requested changes", HugeIcon::CircleX, theme.failed),
                    "DISMISSED" => (
                        "had a review dismissed",
                        HugeIcon::MessageSquare,
                        theme.text_tertiary,
                    ),
                    _ => ("reviewed", HugeIcon::MessageSquare, theme.text_tertiary),
                };
                let name = if comment.author.is_empty() {
                    "ghost"
                } else {
                    comment.author.as_str()
                };
                let time = format_relative_time(&comment.created_at, now);
                stop(
                    first,
                    last,
                    false,
                    Icon::new(icon, px(16.), ink).into_any_element(),
                    event_line(name, verb, &time, theme),
                    theme,
                )
            }
            TimelineItem::Comment(comment) => stop(
                first,
                last,
                true,
                self.timeline_avatar(&comment.author, &comment.author_avatar_url, theme),
                self.comment_card(comment, theme, cx),
                theme,
            ),
            TimelineItem::Commits { author, commits } if sub == 0 => {
                let name = if author.is_empty() { "ghost" } else { author };
                let time = commits
                    .last()
                    .map(|commit| format_relative_time(&commit.committed_date, now))
                    .unwrap_or_default();
                let action = if commits.len() == 1 {
                    "added a commit".to_owned()
                } else {
                    format!("added {} commits", commits.len())
                };
                stop(
                    first,
                    false,
                    false,
                    self.timeline_avatar(author, "", theme),
                    event_line(name, &action, &time, theme),
                    theme,
                )
            }
            TimelineItem::Commits { commits, .. } => {
                self.commit_stop(&commits[sub - 1], last && sub == commits.len(), theme, cx)
            }
        }
    }

    fn commit_stop(&self, commit: &InboxCommit, last: bool, theme: &Theme, cx: &App) -> AnyElement {
        let url = commit.url.clone();
        let enabled = !url.is_empty();
        let hover = theme.text;
        let short = commit.oid.chars().take(7).collect::<String>();
        div()
            .flex()
            .gap(px(GAP))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .items_center()
                    .w(px(RAIL))
                    .child(div().flex_none().h(px(6.)).w(px(1.)).bg(theme.fill_control))
                    .child(
                        div()
                            .flex_none()
                            .size(px(8.))
                            .rounded_full()
                            .border(px(1.5))
                            .border_color(theme.stroke_strong),
                    )
                    .when(!last, |rail| {
                        rail.child(div().flex_1().w(px(1.)).bg(theme.fill_control))
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(!last, |body| body.pb(px(12.)))
                    .child(
                        div()
                            .id(SharedString::from(format!("commit-{}", commit.oid)))
                            .named(
                                Role::Button,
                                SharedString::from(commit.message_headline.clone()),
                            )
                            .flex()
                            .h(px(20.))
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .gap(px(12.))
                            .text_step(PX_12)
                            .tooltip(minicode_ui::tooltip::tooltip(if enabled {
                                "Open commit".to_owned()
                            } else {
                                commit.message_headline.clone()
                            }))
                            .when(enabled, |row| {
                                row.cursor_pointer()
                                    .reachable(minicode_outline(theme))
                                    .hover(move |row| row.text_color(hover))
                                    .on_click(move |_, _, cx| cx.open_url(&url))
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(theme.text_secondary)
                                    .child(commit.message_headline.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(mono_family(cx))
                                    .text_step(PX_11)
                                    .text_color(theme.text_faint)
                                    .child(short),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn pending(&self, theme: &Theme) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .border_t_1()
            .border_color(theme.stroke_separator)
            .pt(px(20.))
            .text_step(PX_12)
            .text_color(theme.text_tertiary)
            .child(spinner("inbox-comments-loading", 14., theme.text_tertiary))
            .child("Loading comments")
            .into_any_element()
    }

    pub(super) fn comments_notice(&self, theme: &Theme) -> AnyElement {
        match &self.thread.error {
            Some(error) if self.thread.data.is_none() => div()
                .text_step(PX_12)
                .text_color(theme.text_tertiary)
                .child(error.clone())
                .into_any_element(),
            _ => self.pending(theme),
        }
    }

    pub(super) fn activity_head(&self, theme: &Theme) -> AnyElement {
        let Some(thread) = &self.thread.data else {
            return div().into_any_element();
        };
        let more_on = if self.item.provider.as_str() == "gitlab" {
            "GitLab"
        } else {
            "GitHub"
        };
        div()
            .border_t_1()
            .border_color(theme.stroke_separator)
            .pt(px(20.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_step(PX_12)
                    .text_color(theme.text_tertiary)
                    .child(div().text_color(theme.text_secondary).child("Activity"))
                    .child(div().child(activity_counts(thread)))
                    .when(thread.truncated, |row| {
                        row.child(div().child(format!("Latest comments · more on {more_on}")))
                    })
                    .when(self.thread.loading, |row| {
                        row.child(spinner("inbox-thread-refreshing", 12., theme.text_faint))
                    }),
            )
            .into_any_element()
    }

    pub(super) fn thread_error(&self, theme: &Theme) -> AnyElement {
        div()
            .text_step(PX_12)
            .text_color(theme.text_tertiary)
            .children(self.thread.error.clone())
            .into_any_element()
    }

    pub(super) fn render_form(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let can_post = self.can_post(cx);
        let label = if self.posting {
            "Posting..."
        } else if self.reply_to.is_some() {
            "Reply"
        } else {
            "Comment"
        };
        let cancel_hover = theme.fill_control;
        let cancel_ink = theme.text;
        let replying = self.reply_to.as_ref().map(|target| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_step(PX_12)
                .text_color(theme.text_tertiary)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(format!("Replying to {}", target.author)),
                )
                .child(
                    div()
                        .id("cancel-reply")
                        .named(Role::Button, "Cancel reply")
                        .flex()
                        .flex_none()
                        .size(px(20.))
                        .items_center()
                        .justify_center()
                        .rounded(RADIUS_DESKTOP.sm)
                        .cursor_pointer()
                        .tooltip(minicode_ui::tooltip::tooltip("Cancel reply"))
                        .hover(move |button| button.bg(cancel_hover).text_color(cancel_ink))
                        .reachable(minicode_outline(theme))
                        .on_click(cx.listener(|detail, _, _, cx| detail.cancel_reply(cx)))
                        .child(Icon::new(HugeIcon::X, px(12.), theme.text_tertiary)),
                )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .border_t_1()
            .border_color(theme.stroke_separator)
            .pt(px(20.))
            .children(replying)
            .child(
                div()
                    .rounded(RADIUS_DESKTOP.sm)
                    .border_1()
                    .border_color(theme.stroke_control)
                    .bg(theme.fill_subtle)
                    .child(
                        div()
                            .px(px(12.))
                            .py(px(8.))
                            .pb(px(14.))
                            .text_step(PX_13)
                            .line_height(px(20.))
                            .when(self.posting, |field| field.opacity(0.4))
                            .child(self.comment.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .px(px(8.))
                            .pb(px(8.))
                            .child(
                                minicode_ui::Button::primary("inbox-comment-post", label)
                                    .disabled(!can_post)
                                    .on_click(cx.listener(|detail, _, _, cx| detail.post(cx))),
                            ),
                    ),
            )
            .children(
                self.post_error
                    .clone()
                    .map(|error| div().text_step(PX_12).text_color(theme.failed).child(error)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clamped_comment_fades_its_last_40_percent_into_the_card() {
        let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
        let (height, from, to) = clamp_fade(&theme);
        assert_eq!(height, 72.);
        assert_eq!(to, theme.bg.blend(theme.fill_subtle));
        assert_eq!(to.a, 1.);
        assert_eq!(from, to.opacity(0.));
    }

    fn comment(id: &str, at: &str, kind: &str, body: &str) -> InboxComment {
        InboxComment {
            id: id.into(),
            kind: kind.into(),
            author: "ada".into(),
            author_avatar_url: String::new(),
            body: body.into(),
            created_at: at.into(),
            url: String::new(),
            state: String::new(),
            path: String::new(),
            line: None,
            resolved: false,
            thread_id: String::new(),
            replies: Vec::new(),
        }
    }

    fn commit(oid: &str, author: &str, at: &str) -> InboxCommit {
        InboxCommit {
            oid: oid.into(),
            message_headline: oid.into(),
            author: author.into(),
            committed_date: at.into(),
            url: String::new(),
        }
    }

    #[test]
    fn the_timeline_interleaves_by_time_and_runs_one_authors_commits_together() {
        let mut first = comment("c1", "2026-01-01T10:00:00Z", "comment", "hi");
        first.replies = vec![comment("r1", "2026-01-01T10:05:00Z", "comment", "yo")];
        let thread = InboxThread {
            comments: vec![
                first.clone(),
                comment("rv", "2026-01-01T13:00:00Z", "review", " "),
            ],
            commits: vec![
                commit("a", "bo", "2026-01-01T11:00:00Z"),
                commit("b", "bo", "2026-01-01T12:00:00Z"),
                commit("c", "cy", "2026-01-01T12:30:00Z"),
            ],
            ..InboxThread::default()
        };
        let items = timeline(&thread);
        assert_eq!(items.len(), 4);
        assert_eq!(items[0], TimelineItem::Comment(Box::new(first)));
        assert!(
            matches!(&items[1], TimelineItem::Commits { author, commits } if author == "bo" && commits.len() == 2)
        );
        assert!(matches!(&items[2], TimelineItem::Commits { author, .. } if author == "cy"));
        assert!(matches!(&items[3], TimelineItem::Comment(review) if is_review_event(review)));
        assert_eq!(activity_counts(&thread), "2 comments · 3 commits");
        let single = InboxThread {
            comments: vec![comment("x", "", "comment", "hi")],
            ..InboxThread::default()
        };
        assert_eq!(activity_counts(&single), "1 comment");
    }
}
