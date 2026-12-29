use std::collections::HashSet;

use minicode_kernel::LogCause;
use minicode_protocol::sessions::{
    AgentMessage, Block, DeliveryPolicy, HostSession, QueuedMessage, Session,
};
use minicode_protocol::settings::FollowUpBehavior;
use minicode_transcript::agent_app::{AgentTextSize, BatchPart, is_partial_batch_text};
use minicode_transcript::turns::since_reset;

use super::SessionCore;
use super::agents::split_report;
use super::report_dispatch::{
    REPORT_WAKE_PREFIX, batched_report, deliverable_messages, filter_deliverable_messages,
    legacy_same_attempt, passive_reports, plain_report_row, pure_queued_report,
    waits_for_independent_turn,
};
use crate::agents::reports::{add_report_capacity, batch_part_text, delivery_text, exceeds_packet};
use crate::decide::CommandContext;
use crate::errors::SessionError;
use crate::store::SessionStore;

#[derive(Default)]
struct QueuedGroup {
    ids: Vec<String>,
    messages: Vec<AgentMessage>,
    woken: Vec<String>,
    wakes: bool,
    cut: bool,
}

fn queued_report_run<'a>(value: &'a HostSession, head: &QueuedMessage) -> &'a [QueuedMessage] {
    let queue = &value.session.queued_messages;
    let Some(at) = queue.iter().position(|entry| entry.id == head.id) else {
        return &[];
    };
    let behind = &queue[at + 1..];
    let pure = pure_queued_report(value, head);
    let legacy = (!pure).then(|| legacy_same_attempt(value, head)).flatten();
    if !pure && legacy.is_none() {
        return &[];
    }
    let end = behind.iter().position(|entry| {
        if pure {
            !pure_queued_report(value, entry)
        } else {
            legacy_same_attempt(value, entry) != legacy
        }
    });
    &behind[..end.unwrap_or(behind.len())]
}

fn packet_rows(run: &[QueuedMessage]) -> usize {
    let mut size = AgentTextSize::default();
    run.iter()
        .position(|entry| {
            add_report_capacity(&mut size, &entry.agent_messages);
            exceeds_packet(&size, 0)
        })
        .unwrap_or(run.len())
        .max(1)
}

pub(super) fn cut_packet(id: &str, text: &str, messages: &[AgentMessage]) -> bool {
    is_partial_batch_text(text) || split_report(id, messages)
}

fn report_wake(id: &str) -> bool {
    id.starts_with(REPORT_WAKE_PREFIX)
}

fn delivery_ids(messages: &[AgentMessage]) -> impl Iterator<Item = &str> {
    messages
        .iter()
        .filter_map(|message| message.delivery_id.as_deref())
}

struct Following {
    messages: Vec<AgentMessage>,
    wakes: bool,
    own_packet: bool,
}

struct Packet<'a> {
    messages: &'a [AgentMessage],
    ids: HashSet<&'a str>,
}

impl<'a> Packet<'a> {
    fn new(messages: &'a [AgentMessage]) -> Packet<'a> {
        let ids = delivery_ids(messages).collect();
        Packet { messages, ids }
    }

    fn shares(&self, messages: &[AgentMessage]) -> bool {
        delivery_ids(messages).any(|id| self.ids.contains(id))
    }

    fn continues_batch(&self, session: &Session) -> bool {
        let queue = &session.queued_messages;
        let at = queue
            .iter()
            .position(|entry| self.shares(&entry.agent_messages))
            .unwrap_or(0);
        let ahead = queue[..at]
            .iter()
            .rfind(|entry| batched_report(session, &entry.agent_messages));
        if let Some(entry) = ahead {
            return is_partial_batch_text(&entry.text);
        }
        let blocks = since_reset(&session.blocks);
        let end = blocks
            .iter()
            .rposition(
                |block| matches!(&**block, Block::User(user) if self.shares(&user.agent_messages)),
            )
            .unwrap_or(blocks.len());
        blocks[..end]
            .iter()
            .rev()
            .find_map(|block| match &**block {
                Block::User(user) if batched_report(session, &user.agent_messages) => {
                    Some(is_partial_batch_text(&user.text))
                }
                _ => None,
            })
            .unwrap_or(false)
    }
}

impl SessionCore {
    async fn queued_group(
        &self,
        session_id: &str,
        head: &QueuedMessage,
    ) -> Result<QueuedGroup, SessionError> {
        let mut group = QueuedGroup::default();
        let Some(state) = self.state.sessions.get(session_id) else {
            return Ok(group);
        };
        let mut size = AgentTextSize::default();
        add_report_capacity(&mut size, &head.agent_messages);
        let mut run = queued_report_run(&state.value, head);
        while !run.is_empty() {
            let (rows, rest) = run.split_at(packet_rows(run));
            run = rest;
            let offered: Vec<Vec<AgentMessage>> =
                rows.iter().map(|row| row.agent_messages.clone()).collect();
            let (ledger, watcher) = (self.agents.clone(), session_id.to_owned());
            let kept = SessionStore::read(&self.store, move |conn| {
                offered
                    .into_iter()
                    .map(|messages| {
                        deliverable_messages(conn, ledger.as_deref(), &watcher, messages)
                    })
                    .collect::<Result<Vec<_>, _>>()
            })
            .await?;
            for (row, messages) in rows.iter().zip(kept) {
                if !messages.is_empty() {
                    add_report_capacity(&mut size, &messages);
                    if exceeds_packet(&size, 0) {
                        group.cut = true;
                        return Ok(group);
                    }
                    group.cut |= split_report(&row.id, &messages);
                    group.wakes |= report_wake(&row.id) || !passive_reports(&messages);
                    if report_wake(&row.id) {
                        group
                            .woken
                            .extend(delivery_ids(&messages).map(str::to_owned));
                    }
                }
                group.ids.push(row.id.clone());
                group.messages.extend(messages);
            }
        }
        Ok(group)
    }

    pub(super) async fn report_can_wait(&self, session_id: &str, head: &QueuedMessage) -> bool {
        waits_for_independent_turn(head)
            && self
                .queued_group(session_id, head)
                .await
                .is_ok_and(|group| !group.wakes)
    }

    pub(super) async fn prepare_queued_reports(
        &mut self,
        session_id: &str,
        text: &mut String,
        ctx: &mut CommandContext,
    ) -> Result<(), SessionError> {
        let Some(head) = ctx.queued_message_id.as_deref().and_then(|id| {
            let queue = &self
                .state
                .sessions
                .get(session_id)?
                .value
                .session
                .queued_messages;
            queue.iter().find(|entry| entry.id == id)
        }) else {
            return Ok(());
        };
        let mut group = self.queued_group(session_id, head).await?;
        if group.ids.is_empty() {
            return Ok(());
        }
        group.cut |= split_report(&head.id, &ctx.messages);
        if report_wake(&head.id) {
            group
                .woken
                .extend(delivery_ids(&ctx.messages).map(str::to_owned));
        }
        let mut messages = ctx.messages.clone();
        messages.append(&mut group.messages);
        let (ledger, watcher) = (self.agents.clone(), session_id.to_owned());
        let messages = SessionStore::read(&self.store, move |conn| {
            filter_deliverable_messages(conn, ledger.as_deref(), &watcher, messages)
        })
        .await?;
        *text = self
            .batch_text(
                session_id,
                &messages,
                &delivery_text(&messages),
                0,
                group.cut,
            )
            .await;
        if let Some(actor) =
            crate::provenance::primary_message(&messages).map(crate::provenance::sender)
        {
            ctx.queued_actor = Some(actor);
        }
        ctx.queued_report_ids = group.ids;
        ctx.messages = messages;
        if !group.woken.is_empty() {
            self.runtime
                .entry(session_id.to_owned())
                .or_default()
                .woken_reports = group.woken;
        }
        Ok(())
    }

    pub(super) fn wake_withdrawn(
        &self,
        session_id: &str,
        offered: &[AgentMessage],
        kept: &[AgentMessage],
    ) -> bool {
        let kept: HashSet<&str> = delivery_ids(kept).collect();
        let woken = self
            .runtime
            .get(session_id)
            .is_some_and(|runtime| runtime.woken_reports.iter().any(|id| kept.contains(&**id)));
        let (left, gone): (Vec<_>, Vec<_>) = offered.iter().partition(|message| {
            message
                .delivery_id
                .as_deref()
                .is_none_or(|id| kept.contains(id))
        });
        let wakes = |message: &&AgentMessage| message.policy != Some(DeliveryPolicy::Passive);
        !woken && !left.iter().any(wakes) && gone.iter().any(wakes)
    }

    pub(super) async fn batch_text(
        &self,
        session_id: &str,
        messages: &[AgentMessage],
        text: &str,
        used: usize,
        cut: bool,
    ) -> String {
        let part = self.batch_part(session_id, messages, used, cut).await;
        if let Some(state) = self.state.sessions.get(session_id)
            && state.value.app == minicode_protocol::AppId::MINICODE
        {
            return super::report_budget::render(
                messages,
                text,
                part,
                used,
                state.value.session.context.as_ref(),
            );
        }
        batch_part_text(messages, text, part, used)
    }

    async fn batch_part(
        &self,
        session_id: &str,
        messages: &[AgentMessage],
        used: usize,
        cut: bool,
    ) -> Option<BatchPart> {
        let session = &self.state.sessions.get(session_id)?.value.session;
        if !batched_report(session, messages) {
            return None;
        }
        let packet = Packet::new(messages);
        let rest = self.batch_rest(session, &packet, used, cut).await;
        rest.or_else(|| packet.continues_batch(session).then_some(BatchPart::End))
    }

    async fn batch_rest(
        &self,
        session: &Session,
        packet: &Packet<'_>,
        used: usize,
        cut: bool,
    ) -> Option<BatchPart> {
        let (queued, barrier) = self.following(session, packet);
        let mut size = AgentTextSize::default();
        add_report_capacity(&mut size, packet.messages);
        let ledger = self.agents.clone();
        let recipient = session.id.clone();
        let retiring = self.lifecycle.retiring.clone();
        let read = SessionStore::read(&self.store, move |conn| {
            let mut run = queued;
            for next in &mut run {
                let messages = std::mem::take(&mut next.messages);
                next.messages =
                    deliverable_messages(conn, ledger.as_deref(), &recipient, messages)?;
                next.wakes |= !passive_reports(&next.messages);
            }
            let pending = match ledger.filter(|_| !barrier) {
                Some(ledger) => {
                    ledger.deliverable(conn, &recipient, &|target| retiring.contains(target))?
                }
                None => Vec::new(),
            };
            Ok((run, pending))
        })
        .await;
        let (mut run, pending) = match read {
            Ok(read) => read,
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "sessions.report_batch",
                    subsystem = "sessions",
                    outcome = "error",
                    session_id = session.id.as_str(),
                    "cannot read which reports follow, so this input doesn't say: {error}"
                );
                return None;
            }
        };
        run.extend(
            pending
                .into_iter()
                .take_while(|report| batched_report(session, &report.messages))
                .map(|report| Following {
                    messages: report.messages,
                    wakes: !report.passive,
                    own_packet: false,
                }),
        );
        unsent(size, used, cut, &run)
    }

    fn following(&self, session: &Session, packet: &Packet<'_>) -> (Vec<Following>, bool) {
        let steers = self
            .runtime
            .get(&session.id)
            .into_iter()
            .flat_map(|runtime| runtime.steers.waiting_reports())
            .map(|messages| {
                let next = Following {
                    messages: messages.to_vec(),
                    wakes: false,
                    own_packet: true,
                };
                (next, true)
            });
        let queue = &session.queued_messages;
        let behind = queue
            .iter()
            .rposition(|entry| packet.shares(&entry.agent_messages))
            .map_or(0, |at| at + 1);
        let rows = queue[behind..].iter().map(|entry| {
            let next = Following {
                messages: entry.agent_messages.clone(),
                wakes: report_wake(&entry.id),
                own_packet: entry.follow_up == Some(FollowUpBehavior::Steer),
            };
            (next, plain_report_row(session, entry))
        });
        let mut run = Vec::new();
        for (next, plain) in steers.chain(rows) {
            if !plain || !batched_report(session, &next.messages) {
                return (run, true);
            }
            run.push(next);
        }
        (run, false)
    }
}

fn unsent(mut size: AgentTextSize, used: usize, cut: bool, run: &[Following]) -> Option<BatchPart> {
    let mut run = run
        .iter()
        .filter(|next| !next.messages.is_empty())
        .peekable();
    let next = run.peek()?;
    add_report_capacity(&mut size, &next.messages);
    if !cut && !next.own_packet && !exceeds_packet(&size, used) {
        return None;
    }
    Some(if run.any(|next| next.wakes) {
        BatchPart::More
    } else {
        BatchPart::Later
    })
}
