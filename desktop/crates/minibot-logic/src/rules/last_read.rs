use minicode_app_client::rules::session_turns::{EnvelopeKind, Turn};

pub fn first_unread_turn(turns: &[Turn], seen_at: Option<i64>) -> Option<&Turn> {
    let Some(seen_at) = seen_at else {
        return turns
            .iter()
            .rev()
            .find(|turn| matches!(turn, Turn::Agent(_)));
    };
    turns.iter().find(|turn| match turn {
        Turn::User(user) => {
            let at = user
                .block
                .started_at
                .or(user.block.accepted_at)
                .or(user.block.dispatched_at);
            user.envelope
                .as_ref()
                .is_some_and(|envelope| envelope.kind == EnvelopeKind::Message)
                && at.unwrap_or(0) > seen_at
        }
        Turn::Agent(agent) => {
            agent.started_at.unwrap_or(0) + agent.duration_ms.unwrap_or(0) as i64 > seen_at
        }
    })
}
