use std::collections::HashSet;

use minicode_protocol::sessions::QueuedMessage;
use minicode_protocol::settings::FollowUpBehavior;
use minicode_protocol::{HarnessId, WireError};

use minicode_kernel::js_trim;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FollowUpMethod {
    Send,
    Steer,
    Queue,
    EditLastTurn,
}

impl FollowUpMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            FollowUpMethod::Send => "sessions.send",
            FollowUpMethod::Steer => "sessions.steer",
            FollowUpMethod::Queue => "sessions.queue",
            FollowUpMethod::EditLastTurn => "sessions.editLastTurn",
        }
    }
}

pub fn follow_up_method(
    busy: bool,
    behavior: Option<FollowUpBehavior>,
    harness: Option<&HarnessId>,
    resend_edited: bool,
) -> FollowUpMethod {
    if resend_edited {
        FollowUpMethod::EditLastTurn
    } else if !busy {
        FollowUpMethod::Send
    } else if behavior == Some(FollowUpBehavior::Steer) && harness.is_none_or(can_steer) {
        FollowUpMethod::Steer
    } else {
        FollowUpMethod::Queue
    }
}

pub fn can_steer(_harness: &HarnessId) -> bool {
    true
}

pub const CONTINUE_PROMPT: &str = "Continue from where you left off.";
pub const SESSION_BUSY: &str = "session_busy";

pub struct QueueView<'a> {
    pub ids: &'a [String],
    pub running: bool,
    pub paused: bool,
}

pub fn steering_queued<'m>(
    marked: impl IntoIterator<Item = &'m str>,
    queue: &QueueView,
) -> HashSet<String> {
    if !queue.running || queue.paused {
        return HashSet::new();
    }
    marked
        .into_iter()
        .filter(|id| queue.ids.iter().any(|queued| queued == id))
        .map(str::to_owned)
        .collect()
}

pub fn queue_position(ids: &[String], id: &str) -> Option<String> {
    ids.iter()
        .position(|queued| queued == id)
        .map(|at| format!("{} of {}", at + 1, ids.len()))
}

pub const EDITING_TAG: &str = "Editing";
pub const QUEUE_WAITS_TAG: &str = "Queue waits for this edit";

pub fn queued_edit_tag(queue: &QueueView, id: &str) -> &'static str {
    let first = queue.ids.first().is_some_and(|first| first == id);
    if !queue.running && !queue.paused && first {
        QUEUE_WAITS_TAG
    } else {
        EDITING_TAG
    }
}

pub fn changed_queued_message(refusal: Option<&WireError>) -> Option<QueuedMessage> {
    let refusal =
        refusal.filter(|refusal| refusal.reason.as_deref() == Some("queued_message_changed"))?;
    serde_json::from_value((**refusal.current.as_ref()?).clone()).ok()
}

pub struct QueuedEdit<'a> {
    pub text: &'a str,
    pub files: &'a [String],
}

pub fn queued_edit_changed(before: &QueuedEdit, after: &QueuedEdit) -> bool {
    js_trim(before.text) != js_trim(after.text) || before.files != after.files
}

pub fn force_steerable(harness: &HarnessId) -> bool {
    matches!(harness.as_str(), "claude" | "opencode")
}

pub fn steer_queues(harness: &HarnessId) -> bool {
    matches!(harness.as_str(), "claude" | "opencode" | "pi")
}

pub fn queued_steers(messages: &[QueuedMessage], harness: &HarnessId) -> Vec<String> {
    if !steer_queues(harness) {
        return Vec::new();
    }
    messages
        .iter()
        .filter(|message| message.follow_up == Some(FollowUpBehavior::Steer))
        .map(|message| message.id.clone())
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SentPlace {
    Transcript,
    QueueFirst,
    QueueLast,
}

pub fn sent_place(
    busy: bool,
    behavior: Option<FollowUpBehavior>,
    harness: &HarnessId,
    resend_edited: bool,
) -> SentPlace {
    match follow_up_method(busy, behavior, Some(harness), resend_edited) {
        FollowUpMethod::Queue => SentPlace::QueueLast,
        FollowUpMethod::Steer if steer_queues(harness) => SentPlace::QueueFirst,
        _ => SentPlace::Transcript,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditHold<C> {
    Asking { connection: C },
    Held { connection: C, seen: bool },
    Unheld { elsewhere: bool },
}

pub fn edit_hold_now<C: PartialEq + Clone>(
    hold: &EditHold<C>,
    id: &str,
    connection: &C,
    editing_id: Option<&str>,
) -> EditHold<C> {
    let lost = EditHold::Unheld { elsewhere: false };
    match hold {
        EditHold::Unheld { .. } => hold.clone(),
        EditHold::Asking { connection: own }
        | EditHold::Held {
            connection: own, ..
        } if own != connection => lost,
        EditHold::Asking { .. } => hold.clone(),
        EditHold::Held { connection, .. } if editing_id == Some(id) => EditHold::Held {
            connection: connection.clone(),
            seen: true,
        },
        EditHold::Held { seen: true, .. } => lost,
        EditHold::Held { .. } => hold.clone(),
    }
}

pub const HELD_ELSEWHERE_NOTICE: &str = "Another device is editing this message.";
pub const NOT_HELD_NOTICE: &str =
    "Not held: the queue can send this message as it was before you save.";

pub fn edit_hold_notice<C>(hold: &EditHold<C>) -> Option<&'static str> {
    match hold {
        EditHold::Unheld { elsewhere: true } => Some(HELD_ELSEWHERE_NOTICE),
        EditHold::Unheld { elsewhere: false } => Some(NOT_HELD_NOTICE),
        EditHold::Asking { .. } | EditHold::Held { .. } => None,
    }
}
