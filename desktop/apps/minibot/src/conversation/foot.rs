use super::*;
use gpui::Role;
use minibot_native::routines::CLOCK;
use minibot_native::settings::ui::tooltip;
use minicode_app_client::rules::message_foot::{turn_foot, user_foot};
use minicode_app_client::rules::session_turns::UserTurnView;
use minicode_app_client::rules::time::{format_clock, format_locale_date_time};
use minicode_connection::minicode_protocol::blobs::{BlobReadResult, BlobsRead};
use minicode_connection::minicode_protocol::workspace::{FileBytes, FilesReadBytes};
use minicode_ui::code_block::COPIED_FOR;
use minicode_ui::draft_files::clipboard::{copy_message, with_folder_paths};

const ICON: f32 = 14.;
const BUTTON_PAD: f32 = 4.;
const GAP: f32 = 4.;
const TEXT: TextStep = PX_12;
pub const COPY_MESSAGE: &str = "Copy message";
pub const COPY_RESPONSE: &str = "Copy response";
pub const COPIED: &str = "Copied";
const NOT_CONNECTED: &str = "this chat's machine is not connected";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum FootKind {
    Sent,
    Incoming,
    Reply,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Foot {
    pub(super) turn: String,
    pub(super) kind: FootKind,
    pub(super) copy: bool,
    pub(super) time: Option<String>,
    pub(super) full: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CopyState {
    Copied(String),
    Failed { turn: String, message: String },
}

pub(super) fn user_item(
    user: &UserTurnView,
    kind: FootKind,
    context: &super::items::TurnContext,
) -> Option<Item> {
    let foot = user_foot(user)?;
    if !foot.copy && foot.sent_at.is_none() {
        return None;
    }
    let dates = context.dates.as_ref();
    Some(Item::Foot(Foot {
        turn: user.id.clone(),
        kind,
        copy: foot.copy,
        time: foot
            .sent_at
            .map(|at| format_clock(at, CLOCK, &context.tz, dates)),
        full: foot
            .sent_at
            .map(|at| format_locale_date_time(at, &context.tz, dates)),
    }))
}

pub(super) fn agent_item(
    agent: &AgentTurnView,
    context: &super::items::TurnContext,
) -> Option<Item> {
    let foot = turn_foot(agent, CLOCK, &context.tz, context.dates.as_ref())?;
    if foot.copy.is_none() && foot.finished.is_none() {
        return None;
    }
    Some(Item::Foot(Foot {
        turn: agent.id.clone(),
        kind: FootKind::Reply,
        copy: foot.copy.is_some(),
        time: foot.finished,
        full: None,
    }))
}

fn copy_source(turn: &Turn) -> (String, Vec<Attachment>) {
    match turn {
        Turn::User(user) => (
            with_folder_paths(&user.copy_text, &user.block.attachments),
            user.block.attachments.clone(),
        ),
        Turn::Agent(agent) => (agent.copy_text.clone(), Vec::new()),
    }
}

pub(super) fn copy_label(copied: bool, kind: FootKind) -> &'static str {
    match (copied, kind) {
        (true, _) => COPIED,
        (false, FootKind::Reply) => COPY_RESPONSE,
        (false, FootKind::Sent | FootKind::Incoming) => COPY_MESSAGE,
    }
}

pub(super) fn foot(
    t: &MiniTokens,
    foot: &Foot,
    state: Option<&CopyState>,
    cx: &mut Context<Conversation>,
) -> AnyElement {
    let copied = matches!(state, Some(CopyState::Copied(turn)) if *turn == foot.turn);
    let failed = match state {
        Some(CopyState::Failed { turn, message }) if *turn == foot.turn => Some(message.clone()),
        _ => None,
    };
    let label = copy_label(copied, foot.kind);
    let sent = foot.kind == FootKind::Sent;
    let copy = foot.copy.then(|| {
        let selector = format!("{}-copy", foot.turn);
        let group = SharedString::from(selector.clone());
        let turn = foot.turn.clone();
        let hover = t.sunk;
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .group(group.clone())
            .p(px(BUTTON_PAD))
            .rounded_full()
            .hover(move |style| style.bg(hover))
            .tooltip(tooltip(label, t))
            .named(Role::Button, label)
            .pressable(t)
            .cursor_pointer()
            .on_click(cx.listener(move |conversation, _, _, cx| {
                cx.stop_propagation();
                conversation.copy_turn(&turn, cx);
            }))
            .child(
                Icon::new(
                    if copied {
                        LucideIcon::Check
                    } else {
                        LucideIcon::Copy
                    },
                    px(ICON),
                    t.ink3,
                )
                .group_hover_color(group, t.ink2),
            )
    });
    let time = foot.time.clone().map(|time| {
        let selector = format!("{}-time", foot.turn);
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .flex_none()
            .whitespace_nowrap()
            .when_some(foot.full.clone(), |time, full| {
                time.tooltip(tooltip(full, t))
            })
            .child(time)
    });
    let failed = failed.map(|message| {
        let selector = format!("{}-copy-failed", foot.turn);
        div()
            .debug_selector(move || selector.clone())
            .min_w_0()
            .truncate()
            .text_color(t.attn)
            .child(message)
    });
    let selector = format!("{}-foot", foot.turn);
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .items_center()
        .min_w_0()
        .gap(px(GAP))
        .when(sent, |row| row.justify_end())
        .when(!sent && foot.copy, |row| row.ml(px(-BUTTON_PAD)))
        .text_step(TEXT)
        .text_color(t.ink3)
        .children(copy)
        .children(time)
        .children(failed)
        .into_any_element()
}

impl Conversation {
    pub(super) fn copy_turn(&mut self, turn_id: &str, cx: &mut Context<Conversation>) {
        let Some((text, files)) = self
            .turns
            .iter()
            .find(|turn| turn.id() == turn_id)
            .map(copy_source)
        else {
            return;
        };
        let machine = self.live.read(cx).machine();
        let turn = turn_id.to_owned();
        self.copy_task = Some(cx.spawn(async move |conversation, cx| {
            let copied = match machine {
                Some((machines, id)) => {
                    copy_message(
                        text,
                        files,
                        |params| {
                            cx.update(|cx| machines.read(cx).request::<BlobsRead>(&id, params, cx))
                        },
                        |params| {
                            cx.update(|cx| {
                                machines.read(cx).request::<FilesReadBytes>(&id, params, cx)
                            })
                        },
                    )
                    .await
                }
                None => {
                    copy_message(
                        text,
                        files,
                        |_| std::future::ready(Err::<BlobReadResult, _>(NOT_CONNECTED)),
                        |_| std::future::ready(Err::<FileBytes, _>(NOT_CONNECTED)),
                    )
                    .await
                }
            };
            let _gone = conversation.update(cx, |conversation, cx| {
                conversation.show_copied(turn, copied, cx)
            });
        }));
    }

    fn show_copied(
        &mut self,
        turn: String,
        copied: Result<gpui::ClipboardItem, String>,
        cx: &mut Context<Conversation>,
    ) {
        match copied {
            Ok(item) => {
                cx.write_to_clipboard(item);
                self.copy_state = Some(CopyState::Copied(turn.clone()));
                self.copy_reset = Some(cx.spawn(async move |conversation, cx| {
                    cx.background_executor().timer(COPIED_FOR).await;
                    let _gone = conversation.update(cx, |conversation, cx| {
                        if conversation.copy_state == Some(CopyState::Copied(turn)) {
                            conversation.copy_state = None;
                            cx.notify();
                        }
                    });
                }));
            }
            Err(message) => {
                self.copy_state = Some(CopyState::Failed { turn, message });
                self.copy_reset = None;
            }
        }
        cx.notify();
    }
}
