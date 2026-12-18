use gpui::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    RenderOnce, Role, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use minicode_app_client::rules::inbox::format_relative_time;
use minicode_app_client::rules::linked_activity::{
    ActivityEntry, CardStatus, EntryKind, SHOWN_ENTRIES, TerminalState, UpdateCard, agent_label,
    entry_label, kind_label, open_label, terminal_label, terminal_state, update_summary,
};
use minicode_connection::minicode_protocol::sessions::WorkItemKind;
use minicode_theme::{RADIUS_DESKTOP, SHADOW_PANEL, Theme};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::notice::{ENTRANCE_TRAVEL, entrance};
use minicode_ui::popover::{frost, frost_border};

use crate::workspace::Workspace;
use minicode_ui::a11y::Named;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::spinner::loader;
use minicode_ui::type_scale::{PX_11, PX_12, PX_13, TypeScaled};

pub const TITLE: &str = "GitHub activity";
pub const CLEAN_UP: &str = "Clean up this session";
pub const ARCHIVE: &str = "Archive session";
pub const DELETE: &str = "Delete…";
pub const NO_MESSAGE: &str = "No message";
const WIDTH: f32 = 320.;
const TOP: f32 = 48.;
const INSET: f32 = 12.;
const ENTRIES_HEIGHT: f32 = 208.;

#[derive(IntoElement)]
struct SlideIn {
    session: String,
    notice: Stateful<Div>,
}

impl RenderOnce for SlideIn {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let progress = entrance(
            SharedString::from(format!("linked-activity-notice-{}", self.session)),
            window,
            cx,
        );
        self.notice.top(px(TOP) - ENTRANCE_TRAVEL * (1. - progress))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeAction {
    Dismiss,
    OpenItem,
    OpenEntry(usize),
    Agent,
    Open,
    Archive,
    Delete,
}

fn entry_icon(kind: EntryKind) -> HugeIcon {
    match kind {
        EntryKind::Commit => HugeIcon::GitBranch,
        EntryKind::Review => HugeIcon::Check,
        EntryKind::Comment | EntryKind::ReviewComment => HugeIcon::MessageSquare,
    }
}

fn act(
    session: &str,
    action: NoticeAction,
    cx: &mut Context<Workspace>,
) -> impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static {
    let workspace = cx.entity().downgrade();
    let session = session.to_owned();
    move |_, window, cx| {
        cx.stop_propagation();
        let _ = workspace.update(cx, |workspace, cx| {
            workspace.linked_notice_action(&session, action, window, cx)
        });
    }
}

fn entry_row(
    session: &str,
    index: usize,
    entry: &ActivityEntry,
    now_ms: i64,
    theme: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let hover = theme.fill_subtle;
    let text = if entry.text.is_empty() {
        NO_MESSAGE.to_owned()
    } else {
        entry.text.clone()
    };
    div()
        .id(SharedString::from(format!("linked-entry-{index}")))
        .named(Role::Button, SharedString::from(entry_label(entry)))
        .flex()
        .w_full()
        .items_start()
        .gap(px(8.))
        .px(px(12.))
        .py(px(8.))
        .when(index > 0, |row| {
            row.border_t_1().border_color(theme.stroke_separator)
        })
        .when(!entry.url.is_empty(), |row| {
            row.reachable(minicode_outline(theme))
                .cursor_pointer()
                .hover(move |row| row.bg(hover))
                .on_click(act(session, NoticeAction::OpenEntry(index), cx))
        })
        .child(div().mt(px(2.)).child(Icon::new(
            entry_icon(entry.kind),
            px(14.),
            theme.text_tertiary,
        )))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .text_step(PX_11)
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_secondary)
                                .child(entry_label(entry)),
                        )
                        .when(!entry.author.is_empty(), |line| {
                            line.child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(theme.text_tertiary)
                                    .child(format!("@{}", entry.author)),
                            )
                        })
                        .child(
                            div()
                                .ml_auto()
                                .flex_none()
                                .text_color(theme.text_faint)
                                .child(format_relative_time(&entry.created_at, now_ms)),
                        ),
                )
                .child(
                    div()
                        .mt(px(2.))
                        .line_clamp(2)
                        .text_step(PX_12)
                        .line_height(px(19.5))
                        .text_color(theme.text_tertiary)
                        .child(text),
                ),
        )
        .into_any_element()
}

fn cleanup_icon(id: &'static str, icon: HugeIcon, busy: bool, ink: gpui::Hsla) -> AnyElement {
    if busy {
        loader(id, px(12.), ink)
    } else {
        Icon::new(icon, px(12.), ink).into_any_element()
    }
}

fn terminal(
    session: &str,
    state: TerminalState,
    cleaning: Option<NoticeAction>,
    theme: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let ring = minicode_outline(theme);
    let (icon, ink) = match state {
        TerminalState::PrMerged => (HugeIcon::GitMerge, theme.command),
        TerminalState::PrClosed => (HugeIcon::GitPullRequestClosed, theme.done),
        TerminalState::IssueClosed => (HugeIcon::Check, theme.done),
    };
    let (strong, soft) = (theme.fill_strong, theme.failed_soft);
    div()
        .border_t_1()
        .border_color(theme.stroke_separator)
        .px(px(12.))
        .py(px(10.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_step(PX_11)
                .child(Icon::new(icon, px(14.), ink))
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child(terminal_label(state)),
                )
                .child(div().text_color(theme.text_tertiary).child(CLEAN_UP)),
        )
        .child(
            div()
                .mt(px(8.))
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .id("linked-archive")
                        .named(Role::Button, ARCHIVE)
                        .tooltip(minicode_ui::tooltip::tooltip(ARCHIVE))
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .rounded(RADIUS_DESKTOP.sm)
                        .bg(theme.fill_control)
                        .px(px(8.))
                        .py(px(4.))
                        .text_step(PX_11)
                        .font_weight(FontWeight::MEDIUM)
                        .map(|button| match cleaning {
                            Some(_) => button.opacity(0.4),
                            None => button
                                .reachable(ring)
                                .cursor_pointer()
                                .hover(move |button| button.bg(strong))
                                .on_click(act(session, NoticeAction::Archive, cx)),
                        })
                        .child(cleanup_icon(
                            "linked-archive-busy",
                            HugeIcon::Archive,
                            cleaning == Some(NoticeAction::Archive),
                            theme.text,
                        ))
                        .child(div().truncate().child(ARCHIVE)),
                )
                .child(
                    div()
                        .id("linked-delete")
                        .named(Role::Button, "Delete session")
                        .tooltip(minicode_ui::tooltip::tooltip("Delete session"))
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .rounded(RADIUS_DESKTOP.sm)
                        .px(px(8.))
                        .py(px(4.))
                        .text_step(PX_11)
                        .text_color(theme.failed)
                        .map(|button| match cleaning {
                            Some(_) => button.opacity(0.4),
                            None => button
                                .reachable(ring)
                                .cursor_pointer()
                                .hover(move |button| button.bg(soft))
                                .on_click(act(session, NoticeAction::Delete, cx)),
                        })
                        .child(cleanup_icon(
                            "linked-delete-busy",
                            HugeIcon::Trash2,
                            cleaning == Some(NoticeAction::Delete),
                            theme.failed,
                        ))
                        .child(div().truncate().child(DELETE)),
                ),
        )
        .into_any_element()
}

pub fn update_notice(
    session: &str,
    card: &UpdateCard,
    cleaning: Option<NoticeAction>,
    now_ms: i64,
    theme: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<AnyElement> {
    if card.status == CardStatus::Loading {
        return None;
    }
    let kind = kind_label(card);
    let radius = RADIUS_DESKTOP.lg;
    let (control, strong, accent_hover) =
        (theme.fill_control, theme.fill_strong, theme.accent_hover);
    let entries = card
        .entries
        .iter()
        .take(SHOWN_ENTRIES)
        .enumerate()
        .map(|(index, entry)| entry_row(session, index, entry, now_ms, theme, cx))
        .collect::<Vec<_>>();
    let agent = agent_label(card);
    let open = open_label(card);
    let ring = minicode_outline(theme);
    let notice = div()
        .id("linked-activity-notice")
        .debug_selector(|| "linked-activity-notice".into())
        .named(
            Role::Region,
            SharedString::from(format!("New activity on {kind} {}", card.number)),
        )
        .occlude()
        .absolute()
        .right(px(INSET))
        .w(px(WIDTH))
        .max_w_full()
        .rounded(radius)
        .shadow(vec![SHADOW_PANEL])
        .text_color(theme.text)
        .child(frost(radius, cx))
        .child(frost_border(radius, cx))
        .child(
            div()
                .relative()
                .overflow_hidden()
                .rounded(radius)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(2.))
                        .border_b_1()
                        .border_color(theme.stroke_separator)
                        .px(px(12.))
                        .py(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(div().size(px(8.)).flex_none().rounded_full().bg(theme.text))
                                .child(Icon::new(
                                    if card.kind == WorkItemKind::Pr {
                                        HugeIcon::GitPullRequest
                                    } else {
                                        HugeIcon::CircleDot
                                    },
                                    px(14.),
                                    theme.text_tertiary,
                                ))
                                .child(
                                    div()
                                        .truncate()
                                        .text_step(PX_12)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(TITLE),
                                ),
                        )
                        .child(
                            div()
                                .id("linked-dismiss")
                                .named(
                                    Role::Button,
                                    SharedString::from(format!(
                                        "Dismiss updates for {kind} {}",
                                        card.number
                                    )),
                                )
                                .tooltip(minicode_ui::tooltip::tooltip("Dismiss"))
                                .flex()
                                .flex_none()
                                .size(px(24.))
                                .items_center()
                                .justify_center()
                                .rounded(RADIUS_DESKTOP.sm)
                                .cursor_pointer()
                                .hover(move |button| button.bg(control))
                                .reachable(ring)
                                .on_click(act(session, NoticeAction::Dismiss, cx))
                                .child(Icon::new(HugeIcon::X, px(12.), theme.text_faint)),
                        ),
                )
                .child(
                    div()
                        .px(px(12.))
                        .py(px(10.))
                        .child(
                            div()
                                .id("linked-item")
                                .named(Role::Button, SharedString::from(card.title.clone()))
                                .cursor_pointer()
                                .reachable(ring)
                                .on_click(act(session, NoticeAction::OpenItem, cx))
                                .child(
                                    div()
                                        .text_step(PX_11)
                                        .text_color(theme.text_tertiary)
                                        .child(format!("{kind} #{} · {}", card.number, card.repo)),
                                )
                                .child(
                                    div()
                                        .mt(px(2.))
                                        .truncate()
                                        .text_step(PX_13)
                                        .font_weight(FontWeight::MEDIUM)
                                        .hover(|title| title.underline())
                                        .child(card.title.clone()),
                                ),
                        )
                        .child(
                            div()
                                .mt(px(6.))
                                .text_step(PX_11)
                                .text_color(theme.text_tertiary)
                                .child(update_summary(card)),
                        ),
                )
                .when(!entries.is_empty(), |notice| {
                    notice.child(
                        div()
                            .id("linked-entries")
                            .max_h(px(ENTRIES_HEIGHT))
                            .overflow_y_scroll()
                            .border_t_1()
                            .border_color(theme.stroke_separator)
                            .children(entries),
                    )
                })
                .children(
                    terminal_state(card).map(|state| terminal(session, state, cleaning, theme, cx)),
                )
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .border_t_1()
                        .border_color(theme.stroke_separator)
                        .px(px(12.))
                        .py(px(10.))
                        .text_step(PX_11)
                        .font_weight(FontWeight::MEDIUM)
                        .child(
                            div()
                                .id("linked-agent")
                                .named(Role::Button, agent)
                                .tooltip(minicode_ui::tooltip::tooltip(agent))
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .justify_center()
                                .rounded(RADIUS_DESKTOP.sm)
                                .bg(theme.accent)
                                .text_color(theme.on_accent)
                                .px(px(8.))
                                .py(px(4.))
                                .cursor_pointer()
                                .hover(move |button| button.bg(accent_hover))
                                .reachable(ring)
                                .on_click(act(session, NoticeAction::Agent, cx))
                                .child(div().min_w_0().truncate().child(agent)),
                        )
                        .child(
                            div()
                                .id("linked-open")
                                .named(Role::Button, open)
                                .tooltip(minicode_ui::tooltip::tooltip(open))
                                .flex()
                                .flex_1()
                                .min_w_0()
                                .justify_center()
                                .rounded(RADIUS_DESKTOP.sm)
                                .bg(theme.fill_control)
                                .px(px(8.))
                                .py(px(4.))
                                .cursor_pointer()
                                .hover(move |button| button.bg(strong))
                                .reachable(ring)
                                .on_click(act(session, NoticeAction::Open, cx))
                                .child(div().min_w_0().truncate().child(open)),
                        ),
                ),
        );
    Some(
        SlideIn {
            session: session.to_owned(),
            notice,
        }
        .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{Render, TestAppContext, VisualTestContext};

    use super::*;

    struct Frame;

    impl Render for Frame {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().relative().child(SlideIn {
                session: "s".into(),
                notice: div()
                    .id("slid")
                    .debug_selector(|| "slid".into())
                    .absolute()
                    .size(px(10.)),
            })
        }
    }

    fn top(cx: &mut VisualTestContext) -> f32 {
        cx.run_until_parked();
        f32::from(cx.debug_bounds("slid").expect("the notice").origin.y)
    }

    fn frame(cx: &mut VisualTestContext) -> usize {
        cx.update(|window, cx| window.simulate_next_frame(cx))
    }

    #[gpui::test]
    fn the_notice_slides_down_eight_pixels_into_place(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Frame);
        let first = top(cx);
        assert!((TOP - 8.0..=TOP - 4.0).contains(&first), "{first}");
        cx.executor().advance_clock(Duration::from_millis(200));
        assert!(frame(cx) > 0, "the slide asks for its next frame");
        assert_eq!(top(cx), TOP);
        assert_eq!(frame(cx), 0, "a settled notice asks for no frames");
    }

    #[gpui::test]
    fn under_reduced_motion_the_notice_draws_in_place(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let (_, cx) = cx.add_window_view(|_, _| Frame);
        assert_eq!(top(cx), TOP);
        assert_eq!(frame(cx), 0);
    }
}
