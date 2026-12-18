use minicode_app_client::rules::session_turns::{agent_envelope, is_agent_steer};
use minicode_protocol::sessions::{QueueStatus, QueuedMessage, Session};
use minicode_protocol::settings::FollowUpBehavior;

pub const QUEUED: &str = "Queued";
pub const PAUSED: &str = "Paused";
pub const STEERED: &str = "Steered";
pub const DELIVERY_UNCERTAIN: &str = "Delivery uncertain";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuedCopy {
    pub text: String,
    pub note: String,
}

pub fn queued_message_copy(message: &QueuedMessage, paused: bool) -> QueuedCopy {
    let mut note = QUEUED.to_owned();
    if paused {
        note.push_str(&format!(" · {PAUSED}"));
    }
    if message.follow_up == Some(FollowUpBehavior::Steer) {
        note.push_str(&format!(" · {STEERED}"));
    }
    QueuedCopy {
        text: agent_envelope(&message.agent_messages)
            .map_or_else(|| message.text.clone(), |envelope| envelope.body),
        note,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueuedAutomation {
    pub name: String,
    pub body: String,
    pub note: Option<String>,
    pub discardable: bool,
}

pub fn queue_paused(session: &Session) -> bool {
    session.queue_status == Some(QueueStatus::Paused)
}

pub fn agent_steers(message: &QueuedMessage, session: &Session) -> bool {
    is_agent_steer(message.follow_up, &message.agent_messages, session.busy)
}

pub fn queued_automation(message: &QueuedMessage, session: &Session) -> Option<QueuedAutomation> {
    let envelope = agent_envelope(&message.agent_messages)?;
    let automation = envelope.automation?;
    let uncertain = session.uncertain_queue_ids.contains(&message.id);
    let steering = agent_steers(message, session) && !uncertain;
    let paused = queue_paused(session);
    let note = if uncertain {
        Some(DELIVERY_UNCERTAIN.to_owned())
    } else if steering {
        None
    } else if paused {
        Some(format!("{QUEUED} · {PAUSED}"))
    } else {
        Some(QUEUED.to_owned())
    };
    Some(QueuedAutomation {
        name: automation.name,
        body: envelope.body,
        note,
        discardable: uncertain || (paused && !steering),
    })
}
