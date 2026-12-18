use minicode_app_client::rules::agent_rows::{AgentRowOutcome, report_status};
use minicode_app_client::rules::session_turns::{EnvelopeKind, agent_envelope};
use minicode_app_client::rules::work_status::WorkStatus;
use minicode_protocol::sessions::{ActorKind, AgentMessage, AgentMessageKind, AgentMessageStatus};

use crate::rules::agent_status::{AgentStatusKind, AgentStatusView, AgentTone};

pub const SHAPE_IDS: [&str; 10] = [
    "circle", "squircle", "triangle", "bean", "arch", "blob", "flower", "star", "drop", "pill",
];
pub const FACE_COLOR_COUNT: usize = 5;
pub const TASK_TONE_COUNT: usize = 4;
const SENDER_FALLBACK: &str = "Another session";
const FNV_OFFSET: u32 = 0x811c_9dc5;
const FNV_PRIME: u32 = 0x0100_0193;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mascot {
    pub shape: &'static str,
    pub color: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentReceipt {
    pub session_id: String,
    pub title: String,
    pub mascot: Mascot,
    pub view: AgentStatusView,
    pub body: Option<String>,
    pub copy_text: String,
}

fn first_unit(letter: char) -> u16 {
    let mut units = [0_u16; 2];
    letter.encode_utf16(&mut units)[0]
}

pub fn session_tone(session_id: &str) -> usize {
    session_id
        .chars()
        .map(|letter| usize::from(first_unit(letter)))
        .sum::<usize>()
        % TASK_TONE_COUNT
}

pub(crate) fn mascot_at(index: usize) -> Mascot {
    let index = index % (SHAPE_IDS.len() * FACE_COLOR_COUNT);
    Mascot {
        shape: SHAPE_IDS[index / FACE_COLOR_COUNT],
        color: index % FACE_COLOR_COUNT,
    }
}

pub(crate) fn mascot_index(session_id: &str) -> usize {
    let hash = session_id.chars().fold(FNV_OFFSET, |hash, letter| {
        (hash ^ u32::from(first_unit(letter))).wrapping_mul(FNV_PRIME)
    });
    hash as usize % (SHAPE_IDS.len() * FACE_COLOR_COUNT)
}

pub fn agent_mascot(session_id: &str) -> Mascot {
    mascot_at(mascot_index(session_id))
}

fn user_origin(message: &AgentMessage) -> bool {
    message
        .origin
        .as_ref()
        .is_some_and(|origin| origin.kind == ActorKind::User)
}

fn settled(message: &AgentMessage) -> bool {
    message.kind == AgentMessageKind::Outcome && message.status == Some(AgentMessageStatus::Settled)
}

pub fn report_agent_status(messages: &[&AgentMessage]) -> AgentStatusView {
    let statuses: Vec<_> = messages
        .iter()
        .map(|message| {
            report_status(message).or_else(|| {
                let stopped_notice = message.kind == AgentMessageKind::Notice
                    && message.status == Some(AgentMessageStatus::Stopped);
                stopped_notice
                    .then(|| {
                        report_status(&AgentMessage {
                            kind: AgentMessageKind::Outcome,
                            ..(*message).clone()
                        })
                    })
                    .flatten()
            })
        })
        .collect();
    let labels: Vec<&str> = statuses
        .iter()
        .flatten()
        .map(|status| status.label.as_str())
        .collect();
    let label = if labels.is_empty() {
        "Report".to_owned()
    } else {
        labels.join(" · ")
    };
    let need = messages
        .iter()
        .any(|message| message.kind == AgentMessageKind::Attention);
    let failed = statuses.iter().flatten().any(|status| status.failed);
    let done = messages
        .iter()
        .any(|message| settled(message) && !user_origin(message));
    let stopped = messages.iter().any(|message| {
        matches!(
            message.status,
            Some(AgentMessageStatus::Stopped | AgentMessageStatus::Interrupted)
        )
    });
    let answered = messages
        .iter()
        .any(|message| settled(message) && user_origin(message));
    let outcome = if failed {
        Some(AgentRowOutcome::Failed)
    } else if done {
        Some(AgentRowOutcome::Done)
    } else if stopped {
        Some(AgentRowOutcome::Stopped)
    } else if answered {
        Some(AgentRowOutcome::Answered)
    } else {
        None
    };
    let tone = if need {
        AgentTone::Need
    } else if failed {
        AgentTone::Failed
    } else if done {
        AgentTone::Done
    } else if stopped {
        AgentTone::Stopped
    } else {
        AgentTone::Quiet
    };
    AgentStatusView {
        kind: if need {
            AgentStatusKind::Waiting
        } else {
            AgentStatusKind::Ended
        },
        work: WorkStatus {
            key: "report".to_owned(),
            label,
            live: false,
            wave: false,
        },
        tone,
        outcome,
        tag: None,
    }
}

fn delivered_body(message: &AgentMessage) -> bool {
    message.kind == AgentMessageKind::Outcome
        && matches!(
            message.status,
            Some(AgentMessageStatus::Settled | AgentMessageStatus::Failed)
        )
        && !user_origin(message)
        && !message.interim
        && !message.truncated
        && !message.historical
}

pub fn agent_receipts(messages: &[AgentMessage]) -> Option<Vec<AgentReceipt>> {
    if agent_envelope(messages)?.kind != EnvelopeKind::Report {
        return None;
    }
    let mut groups: Vec<(String, Vec<&AgentMessage>)> = Vec::new();
    for message in messages {
        let sender = message
            .automation
            .as_ref()
            .map_or(&message.from, |automation| &automation.id);
        match groups.iter_mut().find(|(known, _)| known == sender) {
            Some((_, group)) => group.push(message),
            None => groups.push((sender.clone(), vec![message])),
        }
    }
    Some(
        groups
            .into_iter()
            .map(|(session_id, messages)| {
                let view = report_agent_status(&messages);
                let body = messages
                    .iter()
                    .filter(|message| delivered_body(message))
                    .map(|message| message.body.as_str())
                    .collect::<Vec<_>>()
                    .join("\n\n");
                let title = messages[0]
                    .automation
                    .as_ref()
                    .map_or(SENDER_FALLBACK.to_owned(), |automation| {
                        automation.name.clone()
                    });
                let copy_text = if body.is_empty() {
                    format!("{title} · {}", view.work.label)
                } else {
                    body.clone()
                };
                AgentReceipt {
                    mascot: agent_mascot(&session_id),
                    session_id,
                    title,
                    view,
                    body: Some(body).filter(|body| !body.is_empty()),
                    copy_text,
                }
            })
            .collect(),
    )
}
