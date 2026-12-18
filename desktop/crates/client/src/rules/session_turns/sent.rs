use super::*;
use crate::rules::follow_up::{SentPlace, can_steer, sent_place};

pub fn is_compacting_session(host: &HostSession) -> bool {
    host.status == SessionStatus::Running
        && host.run_id.as_deref().is_some_and(|run_id| {
            host.session
                .blocks
                .iter()
                .rev()
                .find_map(|block| match block.as_ref() {
                    Block::User(user)
                        if user.turn.as_ref().is_some_and(|turn| turn.run_id == run_id) =>
                    {
                        Some(user)
                    }
                    _ => None,
                })
                .is_some_and(is_compaction_turn)
        })
}

pub fn session_sent_place(
    host: &HostSession,
    busy: bool,
    behavior: Option<FollowUpBehavior>,
    editing: bool,
) -> SentPlace {
    let harness =
        crate::rules::requests::running_turn_harness(host).unwrap_or(&host.session.harness);
    if busy
        && !editing
        && behavior == Some(FollowUpBehavior::Steer)
        && can_steer(harness)
        && (*harness != host.session.harness || is_compacting_session(host))
    {
        SentPlace::QueueFirst
    } else {
        sent_place(busy, behavior, harness, editing)
    }
}

pub fn held_place(message: &SendingMessage, host: &HostSession) -> SentPlace {
    session_sent_place(
        host,
        host.session.busy,
        Some(message.follow_up.unwrap_or(FollowUpBehavior::Steer)),
        message.method == SendingMethod::EditLastTurn,
    )
}

impl Turns {
    pub fn with_sent_prompts(
        mut self,
        prompts: &[Arc<UserTurnView>],
        promoted: &std::collections::HashSet<String>,
    ) -> Self {
        if prompts.is_empty() && promoted.is_empty() {
            return self;
        }
        let mut list: Vec<_> = self
            .list
            .iter()
            .filter(|turn| match turn {
                Turn::User(user) => !promoted.contains(&user.block.id),
                Turn::Agent(agent) => !agent
                    .user
                    .as_ref()
                    .is_some_and(|user| promoted.contains(&user.id)),
            })
            .cloned()
            .collect();
        for prompt in prompts {
            if !list.iter().any(|turn| turn.id() == prompt.id) {
                list.push(Turn::User(prompt.clone()));
            }
        }
        self.list = Arc::new(list);
        self.has_sent_prompts = true;
        self
    }
}
