use minicode_protocol::sessions::{QueueStatus, QueuedMessage, Session};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitMode {
    Dispatch,
    Steer,
}

pub fn queued_head(session: &Session) -> Option<&QueuedMessage> {
    session.queued_messages.first()
}

pub(crate) fn is_editing_queued_head(session: &Session) -> bool {
    queued_head(session)
        .is_some_and(|head| session.editing_queued_message_id.as_deref() == Some(head.id.as_str()))
}

pub fn dequeue_queued_message(session: &mut Session, id: &str) {
    session.queued_messages.retain(|message| message.id != id);
    if session.queued_messages.is_empty() {
        session.queue_status = None;
    }
    if session.editing_queued_message_id.as_deref() == Some(id) {
        session.editing_queued_message_id = None;
    }
}

pub(crate) fn can_dispatch_queued_head(session: &Session) -> bool {
    !session.busy
        && session.usage_limit.is_none()
        && !matches!(
            session.queue_status,
            Some(QueueStatus::Paused | QueueStatus::Resuming)
        )
        && queued_head(session).is_some()
        && !is_editing_queued_head(session)
}

pub fn queued_message_for_submit<'s>(
    session: &'s Session,
    id: &str,
    mode: SubmitMode,
) -> Option<&'s QueuedMessage> {
    let message = session
        .queued_messages
        .iter()
        .find(|message| message.id == id)?;
    match mode {
        SubmitMode::Steer => Some(message),
        SubmitMode::Dispatch => (queued_head(session).map(|head| head.id.as_str()) == Some(id)
            && can_dispatch_queued_head(session))
        .then_some(message),
    }
}

#[cfg(test)]
mod tests {
    use minicode_integrations::claude;

    use super::*;

    fn new_session() -> Session {
        crate::session::test_session(claude::ID, "/tmp/project", Vec::new())
    }

    fn queued(id: &str, text: &str) -> QueuedMessage {
        QueuedMessage {
            id: id.to_owned(),
            text: text.to_owned(),
            attachments: Vec::new(),
            note_card: None,
            ci_context: None,
            follow_up: None,
            ..QueuedMessage::default()
        }
    }

    fn chat(edit: impl FnOnce(&mut Session)) -> Session {
        let mut session = new_session();
        session.queued_messages = vec![queued("a", "first"), queued("b", "second")];
        session.queue_status = Some(QueueStatus::Active);
        edit(&mut session);
        session
    }

    fn unchanged(_: &mut Session) {}

    fn ids(session: &Session) -> Vec<&str> {
        session
            .queued_messages
            .iter()
            .map(|message| message.id.as_str())
            .collect()
    }

    #[test]
    fn only_an_edited_head_is_held() {
        let editing =
            |id: &'static str| chat(move |s| s.editing_queued_message_id = Some(id.into()));
        assert!(!can_dispatch_queued_head(&editing("a")));
        assert!(can_dispatch_queued_head(&editing("b")));
    }

    #[test]
    fn taking_the_last_message_clears_the_queue_status() {
        let mut one = chat(|s| s.queued_messages = vec![queued("a", "a")]);
        dequeue_queued_message(&mut one, "a");
        assert!(one.queued_messages.is_empty());
        assert_eq!(one.queue_status, None);
    }

    #[test]
    fn sending_the_head_keeps_a_hold_on_another_message() {
        let mut next = chat(|s| s.editing_queued_message_id = Some("b".into()));
        dequeue_queued_message(&mut next, "a");
        assert_eq!(ids(&next), ["b"]);
        assert_eq!(next.editing_queued_message_id.as_deref(), Some("b"));
        assert_eq!(next.queue_status, Some(QueueStatus::Active));
        dequeue_queued_message(&mut next, "b");
        assert_eq!(next.editing_queued_message_id, None);
    }

    #[test]
    fn a_dispatch_takes_only_the_idle_head() {
        let idle = chat(unchanged);
        let head = queued_message_for_submit(&idle, "a", SubmitMode::Dispatch);
        assert_eq!(head.map(|message| &*message.id), Some("a"));
        assert_eq!(
            queued_message_for_submit(&chat(unchanged), "b", SubmitMode::Dispatch),
            None
        );
        assert_eq!(
            queued_message_for_submit(&chat(|s| s.busy = true), "a", SubmitMode::Dispatch),
            None
        );
    }

    #[test]
    fn a_steer_takes_any_queued_message() {
        let busy = chat(|s| s.busy = true);
        let steered = queued_message_for_submit(&busy, "b", SubmitMode::Steer);
        assert_eq!(steered.map(|message| &*message.id), Some("b"));
        let paused = chat(|s| s.queue_status = Some(QueueStatus::Paused));
        let steered = queued_message_for_submit(&paused, "a", SubmitMode::Steer);
        assert_eq!(steered.map(|message| &*message.id), Some("a"));
        assert_eq!(
            queued_message_for_submit(&chat(unchanged), "missing", SubmitMode::Steer),
            None
        );
    }
}
