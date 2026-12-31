use std::iter;

use super::incoming::{bubble_surface, incoming_bubble_id};
use super::*;
use gpui::StyledText;
use minicode_app_client::rules::agent_rows::report_status;
use minicode_app_client::rules::agent_talk::{
    TalkTone, has_more_lines, talk_preview, talk_tone, without_done_status,
};
use minicode_app_client::rules::session_turns::{is_report, sent_at};
use minicode_app_client::rules::time::format_locale_date_time;
use minicode_connection::minicode_protocol::sessions::{AgentMessageKind, TurnState};
use minicode_ui::focus::ButtonStop;
use minicode_ui::type_scale::TypeScaled;

pub(crate) const UNREAD: &str = "Not read yet";
const SHOWN_SENDERS: usize = 4;
const TALK_MAX: f32 = 640.;
const TALK_GAP: f32 = 12.;
const TALK_PAD_Y: f32 = 6.;
const HEAD_GAP: f32 = 8.;
const HEAD_BELOW: f32 = 1.;
const PLATE_PAD_Y: f32 = 7.;
const PLATE_PAD_X: f32 = 12.;
const LINE_GAP: f32 = 8.;
const EARLIER_GAP: f32 = 9.;
const TONE_ICON: f32 = 14.;
const TOOL_GAP: f32 = 2.;
const HEADING_PULL: f32 = -4.;

pub(crate) struct Talk<'a> {
    pub(crate) id: String,
    pub(crate) message: &'a AgentMessage,
    pub(crate) turn: Option<&'a UserTurnView>,
    pub(crate) state: Option<PendingAgentState>,
    pub(crate) alone: Option<String>,
}

#[derive(Default)]
pub(crate) struct Discard {
    pub(crate) button: Option<AnyElement>,
    pub(crate) error: Option<AnyElement>,
}

struct TalkGroup<'a> {
    talks: Vec<Talk<'a>>,
}

impl<'a> TalkGroup<'a> {
    fn newest(&self) -> &Talk<'a> {
        &self.talks[self.talks.len() - 1]
    }

    fn uncertain(&self) -> bool {
        self.newest().state == Some(PendingAgentState::Uncertain)
    }

    fn urgent(&self) -> bool {
        self.uncertain() || talk_tone(self.newest().message) == TalkTone::Failed
    }
}

fn group_talks(talks: Vec<Talk>) -> Vec<TalkGroup> {
    let mut order: Vec<TalkGroup> = Vec::new();
    let mut places: HashMap<(String, Option<String>), usize> = HashMap::new();
    for (at, talk) in talks.into_iter().enumerate() {
        let key = (talk.message.from.clone(), talk.alone.clone());
        let mut talks = places
            .insert(key, at)
            .map(|earlier| std::mem::take(&mut order[earlier].talks))
            .unwrap_or_default();
        talks.push(talk);
        order.push(TalkGroup { talks });
    }
    order.retain(|group| !group.talks.is_empty());
    order.sort_by_key(|group| !group.urgent());
    order
}

#[derive(PartialEq, Eq)]
enum TalkBlock {
    Other,
    Silent,
    Talk,
}

fn talk_block(block: &UserBlock) -> TalkBlock {
    let messages = &block.agent_messages;
    if messages.is_empty()
        || block.draft
        || block.handoff.is_some()
        || messages.iter().any(|message| {
            message.automation.is_some()
                || message.job.is_some()
                || sticky_note_delivery_id(message).is_some()
        })
    {
        TalkBlock::Other
    } else if messages.iter().any(is_incoming_message) {
        TalkBlock::Talk
    } else {
        TalkBlock::Silent
    }
}

fn sent_without_receipt(block: &UserBlock) -> bool {
    block.started_at.is_none()
        && (block.dispatched_at.is_some()
            || block
                .turn
                .as_ref()
                .is_some_and(|turn| turn.state == TurnState::Submitted))
}

#[derive(Default)]
pub(super) struct TalkRuns {
    joined: HashMap<String, String>,
    ends_waiting: bool,
}

impl TalkRuns {
    pub(super) fn joined(&self, block_id: &str) -> bool {
        self.joined.contains_key(block_id)
    }

    pub(super) fn head<'a>(&'a self, block_id: &'a str) -> &'a str {
        self.joined.get(block_id).map_or(block_id, String::as_str)
    }
}

impl Transcript {
    pub(super) fn draws_talks(&self, block: &UserBlock) -> Option<bool> {
        (talk_block(block) == TalkBlock::Talk).then(|| !self.talk_runs.joined(&block.id))
    }

    pub(crate) fn ends_with_waiting_talks(&self) -> bool {
        self.talk_runs.ends_waiting
    }

    fn block_state(&self, block: &UserBlock) -> Option<PendingAgentState> {
        let waits = !incoming::acknowledged(block)
            && (sent_without_receipt(block)
                || block
                    .agent_messages
                    .iter()
                    .any(|message| message.delivery_id.is_some()));
        waits.then(|| {
            if self.agent_deliveries.is_uncertain(&block.id) {
                PendingAgentState::Uncertain
            } else {
                PendingAgentState::AwaitingAcceptance
            }
        })
    }

    pub(super) fn message_state(
        &self,
        block: &UserBlock,
        message: &AgentMessage,
    ) -> Option<PendingAgentState> {
        self.block_state(block)
            .filter(|_| message.delivery_id.is_some() || sent_without_receipt(block))
    }

    pub(super) fn sync_talk_runs(&mut self, turns: &[Turn]) -> Vec<usize> {
        let mut joined = HashMap::new();
        let mut heads: HashMap<&str, usize> = HashMap::new();
        let mut run: Option<(usize, Option<PendingAgentState>)> = None;
        for (at, turn) in turns.iter().enumerate() {
            let rows = self.row_start(at)..self.row_start(at + 1);
            if rows
                .clone()
                .any(|row| self.answered_before_row.contains_key(&row))
            {
                run = None;
            }
            match turn {
                Turn::Agent(agent) => {
                    if !agent.continues || agent.compact || !self.feed_items(agent).is_empty() {
                        run = run
                            .filter(|_| at + 1 == turns.len() && self.feed_items(agent).is_empty());
                    }
                }
                Turn::User(user) => match talk_block(&user.block) {
                    TalkBlock::Silent => {}
                    TalkBlock::Other => run = None,
                    TalkBlock::Talk => {
                        let state = self.block_state(&user.block);
                        let head = run
                            .filter(|(_, last)| {
                                *last == state
                                    && state != Some(PendingAgentState::Uncertain)
                                    && !self.pending.has_handoff(user)
                            })
                            .map(|(head, _)| head);
                        if let Some(head) = head
                            && let Turn::User(first) = &turns[head]
                        {
                            joined.insert(user.block.id.clone(), first.block.id.clone());
                            heads.insert(user.block.id.as_str(), head);
                        }
                        run = Some((head.unwrap_or(at), state));
                    }
                },
            }
        }
        self.talk_runs.ends_waiting =
            run.is_some_and(|(_, state)| state == Some(PendingAgentState::AwaitingAcceptance));
        let mut rows = Vec::new();
        if joined != self.talk_runs.joined {
            let mut last_head = 0;
            for (at, turn) in turns.iter().enumerate() {
                let Turn::User(user) = turn else { continue };
                let id = user.block.id.as_str();
                let now = joined.contains_key(id);
                if now != self.talk_runs.joined(id) {
                    rows.push(self.row_start(at));
                    rows.push(self.row_start(heads.get(id).copied().unwrap_or(last_head)));
                }
                if !now && talk_block(&user.block) == TalkBlock::Talk {
                    last_head = at;
                }
            }
            self.talk_runs.joined = joined;
        }
        rows
    }

    fn talk_run(&self, index: usize) -> impl Iterator<Item = &UserTurnView> {
        let turns = self.turns();
        let first = turns.get(index).and_then(|turn| match turn {
            Turn::User(user) => Some(user.as_ref()),
            Turn::Agent(_) => None,
        });
        let rest = turns
            .get(index + 1..)
            .unwrap_or_default()
            .iter()
            .filter_map(|turn| match turn {
                Turn::User(user) if talk_block(&user.block) != TalkBlock::Silent => {
                    Some(user.as_ref())
                }
                _ => None,
            })
            .take_while(|user| self.talk_runs.joined(&user.block.id));
        first.into_iter().chain(rest)
    }

    pub(super) fn received_talks(&self, index: usize, paint: &Paint) -> Option<AnyElement> {
        let mut seen = HashSet::new();
        let mut talks = Vec::new();
        for turn in self.talk_run(index) {
            let block = &turn.block;
            let messages = &block.agent_messages;
            for (at, message) in messages.iter().enumerate() {
                if !is_incoming_message(message) {
                    continue;
                }
                if let Some(delivery) = message.delivery_id.as_deref()
                    && (!self.agent_deliveries.shows_block(delivery, block)
                        || !seen.insert(delivery))
                {
                    continue;
                }
                let state = self.message_state(block, message);
                talks.push(Talk {
                    id: incoming_bubble_id(&turn.id, at, messages.len(), message),
                    message,
                    turn: Some(turn),
                    state,
                    alone: (state == Some(PendingAgentState::Uncertain)).then(|| block.id.clone()),
                });
            }
        }
        let heading = talks
            .iter()
            .any(|talk| talk.state == Some(PendingAgentState::AwaitingAcceptance))
            .then(|| talk_heading(UNREAD, None, paint.theme));
        self.agent_talks(talks, heading, &mut HashMap::new(), paint)
    }

    pub(crate) fn agent_talks(
        &self,
        talks: Vec<Talk>,
        heading: Option<AnyElement>,
        discards: &mut HashMap<String, Discard>,
        paint: &Paint,
    ) -> Option<AnyElement> {
        let scope = talks.first()?.id.clone();
        let theme = paint.theme;
        let mut groups = group_talks(talks);
        let all = format!("{scope}-senders");
        let found = groups
            .iter()
            .skip(SHOWN_SENDERS)
            .any(|group| self.found_in(group, paint).is_some());
        let folded = (groups.len() > SHOWN_SENDERS + 1 && !found && !self.expanded.contains(&all))
            .then(|| groups.split_off(SHOWN_SENDERS).len());
        let bubbles: Vec<AnyElement> = groups
            .into_iter()
            .map(|group| {
                let discard = group
                    .newest()
                    .alone
                    .as_ref()
                    .and_then(|alone| discards.remove(alone))
                    .unwrap_or_default();
                self.agent_bubble(group, discard, paint)
            })
            .collect();
        let rest = folded.map(|count| {
            quiet_text_button(
                format!("{scope}-more-senders"),
                format!("{count} more agents"),
                None,
                false,
                (all, true),
                paint,
            )
        });
        let chat = paint.layout == TranscriptLayout::Chat;
        Some(
            div()
                .flex()
                .flex_col()
                .items_start()
                .min_w_0()
                .gap(px(TALK_GAP))
                .py(px(TALK_PAD_Y))
                .px(px(if chat { USER_PAD_RIGHT } else { FULL_PAD }))
                .text_color(theme.text)
                .children(heading)
                .children(bubbles)
                .children(rest)
                .into_any_element(),
        )
    }

    fn found_in(&self, group: &TalkGroup, paint: &Paint) -> Option<usize> {
        let find = paint.find?;
        let current = find.current_block.as_deref()?;
        group.talks.iter().rposition(|talk| {
            talk.turn.is_some_and(|turn| turn.block.id == current)
                && !find.marks(current).colored(&talk.message.body).is_empty()
        })
    }

    fn agent_bubble(&self, group: TalkGroup, discard: Discard, paint: &Paint) -> AnyElement {
        let theme = paint.theme;
        let chat = paint.layout == TranscriptLayout::Chat;
        let id = group.talks[0].id.clone();
        let hover = SharedString::from(format!("{id}-talk"));
        let newest = group.newest();
        let state = newest.state;
        let found = self.found_in(&group, paint);
        let earlier = group.talks.len() - 1;
        let earlier_key = format!("{id}+");
        let open = found.is_some() || self.expanded.contains(&id);
        let shows_earlier =
            found.is_some_and(|at| at < earlier) || self.expanded.contains(&earlier_key);
        let words = if open {
            let shown = if shows_earlier { 0 } else { earlier };
            div()
                .flex()
                .flex_col()
                .items_start()
                .min_w_0()
                .children((earlier > 0 && !shows_earlier).then(|| {
                    quiet_text_button(
                        format!("{id}-earlier"),
                        format!("{earlier} earlier"),
                        None,
                        false,
                        (earlier_key, true),
                        paint,
                    )
                }))
                .children(group.talks[shown..].iter().enumerate().map(|(at, talk)| {
                    div()
                        .w_full()
                        .min_w_0()
                        .when(at > 0, |body| {
                            body.mt(px(EARLIER_GAP))
                                .pt(px(EARLIER_GAP))
                                .border_t_1()
                                .border_color(theme.stroke_separator)
                        })
                        .child(self.talk_body(talk, paint))
                }))
                .child(quiet_text_button(
                    format!("{id}-more"),
                    "less".to_owned(),
                    Some(SHOW_LESS),
                    true,
                    (id.clone(), false),
                    paint,
                ))
                .into_any_element()
        } else {
            self.talk_line(&id, &group, paint)
        };
        let first_shown = if open && shows_earlier { 0 } else { earlier };
        let mut sent = HashSet::new();
        let files: Vec<AnyElement> = group.talks[first_shown..]
            .iter()
            .filter_map(|talk| Some((talk, talk.turn?)))
            .filter(|(_, turn)| !turn.block.attachments.is_empty() && sent.insert(&turn.id))
            .map(|(talk, turn)| self.sent_files(&talk.id, &turn.block.attachments, true, paint))
            .collect();
        let corners = stack::bubble_corners(chat, false, false, true, stack::StackPos::Solo);
        let ghost = state.is_some();
        let (stroke, fill) = bubble_surface(true, ghost, false, if ghost { 1. } else { 0. }, theme);
        let selector = format!("bubble-{id}");
        let outline = state.map(|state| {
            let selector = format!("bubble-{id}-pending");
            let edge = corners
                .apply(
                    div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .absolute()
                        .inset_0(),
                )
                .border_1()
                .border_dashed()
                .border_color(stroke);
            if state == PendingAgentState::Uncertain {
                edge
            } else {
                edge.named(Role::Status, state.label())
            }
        });
        let plate = corners
            .apply(
                div()
                    .debug_selector(move || selector.clone())
                    .relative()
                    .min_w_0()
                    .max_w_full(),
            )
            .when(!chat, |plate| {
                plate
                    .w_full()
                    .when(!ghost, |plate| plate.border_1().border_color(stroke))
            })
            .px(px(PLATE_PAD_X))
            .py(px(PLATE_PAD_Y))
            .bg(fill)
            .text_step(USER_TEXT)
            .line_height(px(USER_LINE))
            .children(files)
            .child(words)
            .children(outline)
            .into_any_element();
        let plate = match self.appearance.arrived_at(&id, paint) {
            Some(started) => minicode_ui::appear::appear(started, plate).into_any_element(),
            None => plate,
        };
        let Discard { button, error } = discard;
        let selector = format!("user-turn-{id}");
        div()
            .debug_selector(move || selector.clone())
            .group(hover.clone())
            .flex()
            .flex_col()
            .items_start()
            .gap(px(HEAD_BELOW))
            .min_w_0()
            .max_w_full()
            .when(chat, |talk| talk.max_w(px(TALK_MAX)))
            .when(!chat, |talk| talk.w_full())
            .child(self.talk_head(&id, &group, button, hover, paint))
            .child(plate)
            .children(error)
            .into_any_element()
    }

    fn talk_head(
        &self,
        id: &str,
        group: &TalkGroup,
        discard: Option<AnyElement>,
        hover: SharedString,
        paint: &Paint,
    ) -> AnyElement {
        let theme = paint.theme;
        let newest = group.newest();
        let from = newest.message.from.as_str();
        let tone = talk_tone(newest.message);
        let icon = match tone {
            _ if group.uncertain() => Some((HugeIcon::CircleAlert, theme.needs)),
            TalkTone::Failed => Some((HugeIcon::CircleAlert, theme.failed)),
            TalkTone::Done => Some((HugeIcon::Check, theme.done)),
            TalkTone::Stopped | TalkTone::Message => None,
        }
        .map(|(icon, ink)| Icon::new(icon, px(TONE_ICON), ink).into_any_element());
        let word = |selector: String, words: String, ink: gpui::Hsla| {
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .named(Role::Status, words.clone())
                .flex_none()
                .whitespace_nowrap()
                .text_step(PX_12)
                .font_weight(FontWeight::MEDIUM)
                .text_color(ink)
                .child(words)
        };
        let status = if group.uncertain() {
            Some(word(
                format!("{id}-pending-status"),
                PendingAgentState::Uncertain.label().to_owned(),
                theme.needs,
            ))
        } else if matches!(tone, TalkTone::Failed | TalkTone::Stopped) {
            report_status(newest.message).map(|status| {
                word(
                    format!("{id}-status"),
                    status.label,
                    if status.failed {
                        theme.failed
                    } else {
                        theme.text_tertiary
                    },
                )
            })
        } else {
            None
        };
        let updates = (group.talks.len() > 1).then(|| {
            word(
                format!("{id}-updates"),
                format!("{} updates", group.talks.len()),
                theme.text_tertiary,
            )
        });
        let clock = paint.clock;
        let sent = newest
            .state
            .is_none()
            .then_some(newest.turn)
            .flatten()
            .and_then(|turn| sent_at(&turn.block))
            .map(|at| format_locale_date_time(at, &clock.tz, clock.text.as_ref()));
        div()
            .flex()
            .items_center()
            .gap(px(HEAD_GAP))
            .max_w_full()
            .min_w_0()
            .child(self.sender_line(id, from, None, None, (icon, sent), paint))
            .children(status)
            .children(updates)
            .children(discard)
            .child(self.talk_tools(id, newest, hover, paint))
            .into_any_element()
    }

    fn talk_tools(
        &self,
        id: &str,
        newest: &Talk,
        hover: SharedString,
        paint: &Paint,
    ) -> AnyElement {
        let theme = paint.theme;
        let actions = paint.actions;
        let body = newest.message.body.clone();
        let copied = self.copied.as_deref() == Some(id);
        let attachments = newest
            .turn
            .map(|turn| turn.block.attachments.clone())
            .unwrap_or_default();
        let ring = minicode_outline(theme);
        let revealed = {
            let hover = hover.clone();
            move |button: gpui::Stateful<gpui::Div>| {
                button
                    .opacity(0.)
                    .group_hover(hover.clone(), |style| style.opacity(1.))
                    .focus_visible(move |style| {
                        style
                            .opacity(1.)
                            .outline(ring.width, ring.offset, ring.color)
                    })
            }
        };
        let tool = |name: &str, label: &'static str, icon: HugeIcon| {
            let selector = format!("{id}-{name}");
            let group = SharedString::from(selector.clone());
            let fill = theme.fill_hover;
            revealed(
                div()
                    .id(group.clone())
                    .debug_selector(move || selector.clone())
                    .group(group.clone())
                    .p(px(MESSAGE_BUTTON_PAD))
                    .rounded(RADIUS_DESKTOP.sm)
                    .hover(move |style| style.bg(fill))
                    .tooltip(tooltip(label))
                    .named(Role::Button, label)
                    .button_stop()
                    .child(
                        Icon::new(icon, px(MESSAGE_ICON), theme.text_faint)
                            .group_hover_color(group, theme.text_secondary),
                    ),
            )
        };
        let copy = (!body.trim().is_empty() || !attachments.is_empty()).then(|| {
            let words = with_folder_paths(&body, &attachments);
            let copy = actions.copy_turn.clone();
            let row = id.to_owned();
            tool(
                "copy",
                if copied { "Copied" } else { "Copy message" },
                if copied {
                    HugeIcon::Check
                } else {
                    HugeIcon::Copy
                },
            )
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                copy(&row, &words, &attachments, window, cx);
            })
        });
        let open = self
            .senders
            .get(&newest.message.from)
            .filter(|_| newest.message.from != self.session_id)
            .map(|sender| {
                let open = actions.open_sender.clone();
                let target = sender.row_id.clone();
                tool("open", "Open session", HugeIcon::ExternalLink).on_click(
                    move |_, window, cx| {
                        cx.stop_propagation();
                        open(&target, window, cx);
                    },
                )
            });
        let note = actions
            .toggle_note
            .clone()
            .zip(newest.turn)
            .filter(|_| newest.state.is_none() && !body.is_empty())
            .map(|(toggle, turn)| {
                revealed(stack::render_note_button(
                    format!("{id}-note"),
                    turn.note_block_id.clone(),
                    body.clone(),
                    self.notes.contains_key(&turn.note_block_id),
                    self.notes_pending.contains(&turn.note_block_id),
                    theme,
                    toggle,
                ))
            });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(TOOL_GAP))
            .children(copy)
            .children(note)
            .children(open)
            .into_any_element()
    }

    fn talk_brief(&self, id: &str, talk: &Talk, paint: &Paint) -> AnyElement {
        let body = talk.message.body.trim();
        let marks = talk
            .turn
            .and_then(|turn| paint.find.map(|find| find.marks(&turn.block.id)));
        let key = format!("{}-text", talk.id).into();
        let words =
            self.message_words(&talk.id, key, body, Some(USER_CLAMP), marks.as_ref(), paint);
        let lines = self.wrapped_lines(id);
        let more = !words.linked && lines.get() > USER_CLAMP;
        div()
            .flex()
            .flex_col()
            .items_start()
            .min_w_0()
            .child(
                div()
                    .min_w_0()
                    .on_children_prepainted(count_lines(words.shown, USER_TEXT.px(), lines))
                    .child(words.element),
            )
            .children(more.then(|| self.more_button(id, paint)))
            .into_any_element()
    }

    fn more_button(&self, id: &str, paint: &Paint) -> AnyElement {
        quiet_text_button(
            format!("{id}-more"),
            "more".to_owned(),
            Some(SHOW_MORE),
            false,
            (id.to_owned(), true),
            paint,
        )
    }

    fn talk_line(&self, id: &str, group: &TalkGroup, paint: &Paint) -> AnyElement {
        let theme = paint.theme;
        let newest = group.newest();
        if newest.message.kind == AgentMessageKind::Task && group.talks.len() == 1 {
            return self.talk_brief(id, newest, paint);
        }
        let body = without_done_status(&newest.message.body);
        let line = automation_mentions::mentioned(body).map_or_else(
            || talk_preview(body),
            |mentioned| talk_preview(&mentioned.display),
        );
        let line = if line.is_empty() {
            report_status(newest.message).map_or_else(String::new, |status| status.label)
        } else {
            line
        };
        let marks = paint
            .find
            .zip(newest.turn)
            .map(|(find, turn)| find.marks(&turn.block.id));
        let lines = self.wrapped_lines(id);
        let more = group.talks.len() > 1 || has_more_lines(body) || lines.get() > 1;
        div()
            .flex()
            .items_baseline()
            .min_w_0()
            .max_w_full()
            .gap(px(LINE_GAP))
            .child(
                div()
                    .min_w_0()
                    .on_children_prepainted(count_lines(line.clone(), USER_TEXT.px(), lines))
                    .child(div().min_w_0().truncate().child(
                        StyledText::new(line.clone()).with_highlights(self.user_highlights(
                            &line,
                            marks.as_ref(),
                            theme,
                        )),
                    )),
            )
            .children(more.then(|| self.more_button(id, paint)))
            .into_any_element()
    }

    fn talk_body(&self, talk: &Talk, paint: &Paint) -> AnyElement {
        let message = talk.message;
        let body = match without_done_status(&message.body) {
            "" => message.body.trim(),
            body => body,
        };
        let marks = talk
            .turn
            .and_then(|turn| paint.find.map(|find| find.marks(&turn.block.id)));
        let key = format!("{}-text", talk.id);
        if is_report(message.kind) && message.coordination.is_none() {
            let mut documents = self.talk_documents.borrow_mut();
            let document = documents.entry(talk.id.clone()).or_default();
            if document.text() != body {
                document.set_text(body);
            }
            return document_markdown(
                key,
                document,
                marks,
                paint.look,
                paint.actions,
                self.link_root(),
            )
            .into_any_element();
        }
        self.message_words(&talk.id, key.into(), body, None, marks.as_ref(), paint)
            .element
    }
}

pub(crate) fn talk_heading(words: &str, action: Option<AnyElement>, theme: &Theme) -> AnyElement {
    div()
        .debug_selector(|| "agent-talks-heading".to_owned())
        .flex()
        .items_center()
        .gap(px(HEAD_GAP))
        .mb(px(HEADING_PULL))
        .text_step(PX_12)
        .text_color(theme.text_tertiary)
        .children(iter::once(div().child(words.to_owned()).into_any_element()).chain(action))
        .into_any_element()
}

fn quiet_text_button(
    selector: String,
    words: String,
    label: Option<&'static str>,
    expanded: bool,
    (key, open): (String, bool),
    paint: &Paint,
) -> AnyElement {
    let theme = paint.theme;
    let (hover, strong) = (theme.fill_hover, theme.text);
    let toggle = paint.actions.toggle_row.clone();
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .flex_none()
        .mx(px(-MESSAGE_BUTTON_PAD))
        .px(px(MESSAGE_BUTTON_PAD))
        .rounded(RADIUS_DESKTOP.sm)
        .text_step(MORE_TEXT)
        .text_color(theme.text_tertiary)
        .hover(move |style| style.bg(hover).text_color(strong))
        .named(
            Role::Button,
            label.map_or_else(|| words.clone(), str::to_owned),
        )
        .aria_expanded(expanded)
        .cursor_pointer()
        .reachable(minicode_outline(theme))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            toggle(&key, open, window, cx);
        })
        .child(words)
        .into_any_element()
}
