use std::collections::HashSet;

use minicode_kernel::LogCause;
use minicode_protocol::sessions::{AgentMessage, Block, Session};
use minicode_protocol::settings::FollowUpBehavior;
use minicode_transcript::agent_app::{AgentTextSize, BatchPart, is_partial_batch_text};
use minicode_transcript::turns::since_reset;

use super::SessionCore;
use super::report_dispatch::{
    batched_report, deliverable_messages, passive_reports, plain_report_row,
    waits_for_independent_turn,
};
use crate::agents::reports::{add_report_capacity, batch_part_text, exceeds_packet};
use crate::store::SessionStore;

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
        let ids = messages
            .iter()
            .filter_map(|message| message.delivery_id.as_deref())
            .collect();
        Packet { messages, ids }
    }

    fn shares(&self, messages: &[AgentMessage]) -> bool {
        messages.iter().any(|message| {
            message
                .delivery_id
                .as_deref()
                .is_some_and(|id| self.ids.contains(id))
        })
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
    pub(super) async fn batch_text(
        &self,
        session_id: &str,
        messages: &[AgentMessage],
        text: &str,
        used: usize,
    ) -> String {
        let part = self.batch_part(session_id, messages, used).await;
        batch_part_text(messages, text, part, used)
    }

    async fn batch_part(
        &self,
        session_id: &str,
        messages: &[AgentMessage],
        used: usize,
    ) -> Option<BatchPart> {
        let session = &self.state.sessions.get(session_id)?.value.session;
        if !batched_report(session, messages) {
            return None;
        }
        let packet = Packet::new(messages);
        let rest = self.batch_rest(session, &packet, used).await;
        rest.or_else(|| packet.continues_batch(session).then_some(BatchPart::End))
    }

    async fn batch_rest(
        &self,
        session: &Session,
        packet: &Packet<'_>,
        used: usize,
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
        unsent(size, used, &run)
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
                    wakes: !passive_reports(messages),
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
                wakes: !waits_for_independent_turn(entry),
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

fn unsent(mut size: AgentTextSize, used: usize, run: &[Following]) -> Option<BatchPart> {
    let mut run = run
        .iter()
        .filter(|next| !next.messages.is_empty())
        .peekable();
    let next = run.peek()?;
    add_report_capacity(&mut size, &next.messages);
    if !next.own_packet && !exceeds_packet(&size, used) {
        return None;
    }
    Some(if run.any(|next| next.wakes) {
        BatchPart::More
    } else {
        BatchPart::Later
    })
}
