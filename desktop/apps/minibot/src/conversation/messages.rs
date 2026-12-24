use super::*;
use gpui::Role;
use minibot_native::pressable::Pressable;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_12, PX_13, PX_15, TypeScaled};

pub(crate) fn bubble(t: &MiniTokens) -> gpui::Div {
    div()
        .max_w(relative(USER_BUBBLE_SHARE))
        .px(px(16.))
        .py(px(12.))
        .rounded(t.r_lg)
        .text_step(PX_15)
        .line_height(px(22.5))
}

pub(super) fn user_message(
    t: &MiniTokens,
    text: Option<AnyElement>,
    attached: &[File],
    open: &OpenPhoto,
    open_file: &OpenFile,
    cx: &App,
) -> AnyElement {
    div()
        .relative()
        .children(minicode_ui::locator::surface(
            cx,
            "conversation-bubble",
            "Message",
        ))
        .flex()
        .flex_col()
        .items_end()
        .gap(px(SENT_GAP))
        .when(!attached.is_empty(), |column| {
            column.child(photos::files_with_open(
                &files::look(t),
                attached,
                Variant::Sent,
                open,
                Some(open_file),
            ))
        })
        .children(text.map(|text| {
            bubble(t)
                .bg(t.user)
                .text_color(t.user_ink)
                .rounded_br(t.r_tail)
                .child(text)
        }))
        .into_any_element()
}

pub(super) fn receipt_look(t: &MiniTokens) -> MarkdownLook {
    MarkdownLook {
        text_size: receipts::BODY_TEXT,
        line_height: receipts::BODY_TEXT.line_height(receipts::BODY_LINE),
        ..MarkdownLook::minibot(t)
    }
}

pub(super) fn bot_message(
    id: &str,
    document: &Document,
    look: Rc<MarkdownLook>,
    selection: &minicode_ui::text_selection::Selection,
    links: Rc<minicode_ui::feed_links::ReplyLinks>,
    cwd: Option<String>,
    open_path: crate::file_preview::OpenPathFn,
) -> AnyElement {
    div()
        .debug_selector({
            let id = id.to_owned();
            move || format!("selectable-reply-{id}")
        })
        .w_full()
        .min_w_0()
        .child(
            Markdown::new(
                SharedString::from(format!("reply-{id}")),
                document.blocks().to_vec(),
                look,
            )
            .selectable(selection.clone(), format!("reply-{id}"))
            .link_root(cwd.as_deref(), None)
            .link_references(links)
            .web_context_menu()
            .on_code_path(move |path, window, cx| open_path(path, window, cx))
            .on_copy(|code, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(code.to_owned()))
            }),
        )
        .into_any_element()
}

pub(super) fn limit_card(
    t: &MiniTokens,
    harness: &str,
    limit: &UsageLimit,
    disabled: bool,
    now: i64,
    live: &Entity<Live>,
) -> AnyElement {
    let notice = usage_limit_notice(
        limit,
        harness,
        now,
        ClockFormat::TwentyFourHour,
        &jiff::tz::TimeZone::system(),
        &*minicode_ui::dates::system_dates(),
    );
    let toggled = live.clone();
    let dismissed = live.clone();
    let line = |text: String| {
        div()
            .mt(px(8.))
            .text_step(FAILED_TEXT)
            .line_height(relative(1.5))
            .child(text)
    };
    div()
        .id("usage-limit")
        .debug_selector(|| "usage-limit".to_owned())
        .named(Role::Group, USAGE_LIMIT)
        .w_full()
        .min_w_0()
        .p(px(FAILED_PAD))
        .border_1()
        .border_color(t.line)
        .rounded(t.r_sm)
        .bg(t.surface)
        .text_color(t.ink2)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_color(t.ink)
                .text_step(FAILED_TEXT)
                .child(div().flex_none().child(Icon::new(
                    LucideIcon::Pause,
                    px(FAILED_ICON),
                    t.ink2,
                )))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_weight(FontWeight(600.))
                        .child(format!("{} usage limit", harness_title_text(harness))),
                )
                .child(div().text_color(t.ink3).text_step(PX_13).child(PAUSED)),
        )
        .child(line(notice.text))
        .children(
            limit
                .rotation_error
                .clone()
                .map(|reason| line(reason).text_color(t.attn)),
        )
        .when(notice.waiting, |card| {
            card.child(
                div()
                    .min_h(px(FAILED_BUTTON))
                    .mt(px(8.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .text_color(t.ink)
                    .child(notice.switch_label.clone())
                    .child(
                        Switch::new(
                            "usage-limit-resume",
                            notice.switch_label,
                            limit.resume_at_reset,
                            ToggleLook::minibot(t),
                        )
                        .disabled(disabled)
                        .on_change(move |resume, _, cx| {
                            toggled.update(cx, |live, cx| {
                                live.update_usage_limit(LimitChange::ResumeAtReset(resume), cx)
                            })
                        }),
                    ),
            )
        })
        .child(
            div()
                .mt(px(12.))
                .flex()
                .gap(px(8.))
                .children(notice.action.map(|action| {
                    div()
                        .id("usage-limit-action")
                        .debug_selector(|| "usage-limit-action".to_owned())
                        .h(px(FAILED_BUTTON))
                        .px(px(16.))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .bg(t.sunk)
                        .text_color(t.ink)
                        .text_step(FAILED_TEXT)
                        .font_weight(FontWeight(620.))
                        .whitespace_nowrap()
                        .named(gpui::Role::Button, action.label)
                        .pressable(t)
                        .cursor_pointer()
                        .on_click(move |_, _, cx| cx.open_url(action.url))
                        .child(action.label)
                }))
                .child(
                    div()
                        .id("usage-limit-dismiss")
                        .debug_selector(|| "usage-limit-dismiss".to_owned())
                        .h(px(FAILED_BUTTON))
                        .px(px(16.))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .bg(t.sunk)
                        .text_color(t.ink)
                        .text_step(FAILED_TEXT)
                        .font_weight(FontWeight(620.))
                        .whitespace_nowrap()
                        .named(gpui::Role::Button, DISMISS)
                        .when(disabled, |button| button.opacity(LIMIT_DISABLED_OPACITY))
                        .when(!disabled, |button| {
                            button
                                .pressable(t)
                                .cursor_pointer()
                                .on_click(move |_, _, cx| {
                                    dismissed.update(cx, |live, cx| {
                                        live.update_usage_limit(LimitChange::Dismiss, cx)
                                    })
                                })
                        })
                        .child(DISMISS),
                ),
        )
        .into_any_element()
}

pub(super) fn read_note(t: &MiniTokens, title: String, retry: Option<StateAction>) -> AnyElement {
    let rest = ring(t.ask_ink.opacity(QUIET_RING), QUIET_RING_WIDTH, true);
    let hover = ring(t.ask_ink.opacity(QUIET_RING_HOVER), QUIET_RING_WIDTH, true);
    div()
        .id("conversation-read-note")
        .debug_selector(|| "conversation-read-note".to_owned())
        .flex()
        .items_center()
        .gap(px(READ_NOTE_PAD))
        .py(px(READ_NOTE_PAD))
        .pr(px(READ_NOTE_PAD))
        .pl(px(READ_NOTE_PAD_LEFT))
        .rounded(t.r_lg)
        .bg(t.surface)
        .shadow(vec![ring(t.line, 1., false)])
        .text_color(t.attn)
        .text_step(READ_NOTE_TEXT)
        .child(div().flex_1().min_w_0().child(title))
        .children(retry.map(|retry| {
            let on_click = retry.on_click;
            div()
                .id(retry.id)
                .debug_selector(move || retry.id.to_owned())
                .h(px(FAILED_BUTTON))
                .px(px(16.))
                .flex()
                .items_center()
                .rounded_full()
                .shadow(vec![rest])
                .text_step(READ_NOTE_TEXT)
                .font_weight(FontWeight(620.))
                .whitespace_nowrap()
                .cursor_pointer()
                .hover(move |style| style.shadow(vec![hover.clone()]))
                .on_click(move |_, window, cx| on_click(window, cx))
                .child(retry.label)
        }))
        .into_any_element()
}

pub(super) fn note(t: &MiniTokens, text: SharedString) -> AnyElement {
    div()
        .my(px(8.))
        .flex()
        .justify_center()
        .child(
            div()
                .px(px(12.))
                .py(px(8.))
                .rounded_full()
                .bg(t.sunk)
                .text_color(t.ink3)
                .text_step(PX_12)
                .child(text),
        )
        .into_any_element()
}

pub fn pill_button(
    t: &MiniTokens,
    id: SharedString,
    label: &'static str,
    primary: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .named(gpui::Role::Button, label)
        .pressable(t)
        .px(px(16.))
        .h(px(32.))
        .flex()
        .items_center()
        .rounded_full()
        .text_step(PX_13)
        .font_weight(FontWeight(600.))
        .cursor_pointer()
        .when(primary, |button| {
            button.bg(t.ask_btn).text_color(t.ask_btn_ink)
        })
        .when(!primary, |button| button.bg(t.sunk).text_color(t.ink))
        .child(label)
}

pub(super) fn request_title(request: &TurnRequest) -> String {
    match request {
        TurnRequest::Approval(approval) => approval.title.clone(),
        TurnRequest::Question { question, .. } => question
            .title
            .clone()
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| QUESTION.to_owned()),
    }
}

pub(super) fn request_card(
    t: &MiniTokens,
    shown: &Shown,
    actions: Entity<RequestActions>,
    width: f32,
    live: &Entity<Live>,
) -> AnyElement {
    let request = &shown.request;
    let command = match request {
        TurnRequest::Approval(approval) => approval.command.clone(),
        TurnRequest::Question { .. } => None,
    };
    div()
        .w_full()
        .max_w(px(width))
        .p(px(16.))
        .rounded(t.r_xl)
        .bg(t.ask)
        .text_color(t.ask_ink)
        .text_step(PX_15)
        .shadow(t.shadow.clone())
        .child(
            div()
                .my(px(ASK_TITLE_GAP))
                .font_family(t.font_display)
                .font_weight(FontWeight::SEMIBOLD)
                .text_step(ASK_TITLE)
                .line_height(relative(1.2))
                .child(request_title(request)),
        )
        .children(command.map(|command| {
            div()
                .px(px(16.))
                .py(px(12.))
                .rounded(t.r)
                .bg(t.ask2)
                .font_family(t.font_mono)
                .text_step(PX_13)
                .font_weight(FontWeight(500.))
                .child(command)
        }))
        .when(!shown.available, |card| {
            card.child(div().my(px(PARAGRAPH_GAP)).child(UNAVAILABLE))
        })
        .child(div().mt(px(16.)).child(actions))
        .children(
            shown
                .outcome
                .as_ref()
                .and_then(|outcome| operation(t, request_id(request), outcome, live)),
        )
        .into_any_element()
}

const TURN_FAILED: &str = "Turn failed";
const MESSAGE_NOT_SENT: &str = "Message not sent";
const USAGE_LIMIT: &str = "Usage limit";

pub(super) fn brief_box(t: &MiniTokens) -> AnyElement {
    div()
        .debug_selector(|| "task-brief".to_owned())
        .p(px(16.))
        .rounded(t.r)
        .bg(t.sunk)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_color(t.ink3)
                .text_step(PX_12)
                .font_weight(FontWeight::SEMIBOLD)
                .child(Icon::new(LucideIcon::GitBranch, px(14.), t.ink3))
                .child(BRIEF_LABEL),
        )
        .child(div().my(px(8.)).text_step(PX_15).child(BRIEF_UNAVAILABLE))
        .into_any_element()
}

fn failed_frame(t: &MiniTokens) -> gpui::Div {
    div()
        .w_full()
        .min_w_0()
        .p(px(FAILED_PAD))
        .border_1()
        .border_color(t.attn.opacity(FAILED_BORDER))
        .rounded(t.r_sm)
        .bg(t.attn.opacity(FAILED_FILL))
        .text_color(t.ink2)
}

fn failed_head(t: &MiniTokens) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .text_color(t.ink)
        .text_step(FAILED_TEXT)
        .child(
            div()
                .flex_none()
                .child(Icon::new(LucideIcon::CircleAlert, px(FAILED_ICON), t.attn)),
        )
}

fn failed_line(text: String) -> gpui::Div {
    div()
        .mt(px(8.))
        .text_step(FAILED_TEXT)
        .line_height(relative(1.5))
        .child(text)
}

pub(super) fn error_notice(t: &MiniTokens, text: SharedString) -> AnyElement {
    failed_frame(t)
        .child(failed_head(t).child(div().flex_1().min_w_0().text_color(t.ink2).child(text)))
        .into_any_element()
}

pub(super) fn failed_card(t: &MiniTokens, failed: &Failed, live: &Entity<Live>) -> AnyElement {
    let live = live.clone();
    let resend = failed.resend.clone();
    let disabled = failed.disabled;
    failed_frame(t)
        .id(SharedString::from(format!("turn-error-{}", failed.turn)))
        .named(
            Role::Alert,
            if failed.not_sent {
                MESSAGE_NOT_SENT
            } else {
                TURN_FAILED
            },
        )
        .child(
            failed_head(t).child(
                div()
                    .font_weight(FontWeight(600.))
                    .child(failed.title.clone()),
            ),
        )
        .child(failed_line(failed.message.clone()))
        .children(failed.detail.clone().map(failed_line))
        .children(failed.retry.map(|label| {
            div().mt(px(12.)).flex().child(
                div()
                    .id("turn-retry")
                    .debug_selector(|| "turn-retry".to_owned())
                    .h(px(FAILED_BUTTON))
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .rounded_full()
                    .bg(t.accent)
                    .text_color(t.accent_ink)
                    .text_step(FAILED_TEXT)
                    .font_weight(FontWeight(620.))
                    .whitespace_nowrap()
                    .named(gpui::Role::Button, label)
                    .when(disabled, |button| button.opacity(DISABLED_OPACITY))
                    .when(!disabled, |button| {
                        button
                            .pressable(t)
                            .cursor_pointer()
                            .on_click(move |_, _, cx| {
                                if let Some((text, attachments)) = resend.clone() {
                                    live.update(cx, |live, cx| live.resend(text, attachments, cx));
                                }
                            })
                    })
                    .child(label),
            )
        }))
        .into_any_element()
}
