use jiff::tz::TimeZone;

use super::session_turns::{
    AgentTurnView, EnvelopeKind, TurnViewState, UserTurnView, sent_at, stopped_before_sending,
};
use super::time::{ClockFormat, DateText, format_clock, format_elapsed};
use super::turn_metrics::{TurnMetricsSummary, turn_metrics_summary};

pub fn worked_for(elapsed_ms: Option<i64>) -> String {
    format_elapsed(elapsed_ms).map_or_else(
        || "Worked".to_owned(),
        |elapsed| format!("Worked for {elapsed}"),
    )
}

#[derive(Debug, PartialEq)]
pub struct TurnFoot {
    pub copy: Option<String>,
    pub worked: String,
    pub finished: Option<String>,
    pub metrics: Option<TurnMetricsSummary>,
}

pub fn turn_foot(
    turn: &AgentTurnView,
    clock: ClockFormat,
    tz: &TimeZone,
    text: &dyn DateText,
) -> Option<TurnFoot> {
    if turn.state == TurnViewState::Running || turn.continues {
        return None;
    }
    let duration = i64::try_from(turn.duration_ms?).ok()?;
    let not_sent = stopped_before_sending(turn.user.as_ref().and_then(|user| user.turn.as_ref()));
    let copy = (!turn.copy_text.is_empty()).then(|| turn.copy_text.clone());
    if not_sent || (turn.compact && copy.is_none()) {
        return None;
    }
    Some(TurnFoot {
        copy,
        worked: worked_for(Some(duration)),
        finished: turn
            .started_at
            .map(|started| format_clock(started + duration, clock, tz, text)),
        metrics: turn
            .user
            .as_ref()
            .and_then(|user| user.turn_metrics.as_ref())
            .and_then(|metrics| turn_metrics_summary(metrics, Some(duration as f64))),
    })
}

fn hides_report(turn: &UserTurnView) -> bool {
    turn.envelope.as_ref().is_some_and(|envelope| {
        envelope.kind == EnvelopeKind::Report
            && envelope.automation.is_none()
            && envelope.job.is_none()
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserFoot {
    pub copy: bool,
    pub sent_at: Option<i64>,
}

pub fn user_foot(turn: &UserTurnView) -> Option<UserFoot> {
    if hides_report(turn) {
        return None;
    }
    Some(UserFoot {
        copy: !turn.copy_text.trim().is_empty() || !turn.block.attachments.is_empty(),
        sent_at: sent_at(&turn.block),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use minicode_protocol::sessions::{Attachment, AutomationSender, Block, UserBlock};

    use super::*;
    use crate::rules::session_turns::{AgentEnvelope, UserMessage};

    fn user(text: &str, attachments: Vec<Attachment>) -> UserTurnView {
        let block = UserBlock {
            id: "u1".into(),
            text: text.into(),
            attachments,
            started_at: Some(5),
            accepted_at: Some(4),
            ..UserBlock::default()
        };
        UserTurnView {
            local: false,
            id: "user:u1".into(),
            block: UserMessage::new(Arc::new(Block::User(block))).expect("a user block"),
            copy_text: text.into(),
            note_block_id: "u1".into(),
            envelope: None,
        }
    }

    fn photo() -> Attachment {
        serde_json::from_value(serde_json::json!({
            "blobId": "b1", "name": "a.png", "mimeType": "image/png", "kind": "image", "size": 3
        }))
        .expect("an attachment")
    }

    fn envelope(kind: EnvelopeKind, automation: bool) -> Option<AgentEnvelope> {
        Some(AgentEnvelope {
            kind,
            from: "s2".into(),
            to: "s1".into(),
            automation: automation.then(|| AutomationSender {
                id: "a1".into(),
                name: "Nightly".into(),
            }),
            job: None,
            body: "Done".into(),
        })
    }

    #[test]
    fn a_message_with_words_or_files_is_copyable_and_a_blank_one_only_shows_its_time() {
        assert_eq!(
            user_foot(&user("Book it", Vec::new())),
            Some(UserFoot {
                copy: true,
                sent_at: Some(5)
            }),
            "the time is when the turn started, before when it was accepted"
        );
        let photo_only = user_foot(&user("", vec![photo()]));
        assert_eq!(photo_only.map(|foot| foot.copy), Some(true));
        let blank = user_foot(&user("  \n", Vec::new()));
        assert_eq!(blank.map(|foot| foot.copy), Some(false));
    }

    #[test]
    fn another_sessions_report_has_no_foot_unless_an_automation_sent_it() {
        let mut report = user("Done", Vec::new());
        report.envelope = envelope(EnvelopeKind::Report, false);
        assert!(hides_report(&report));
        assert_eq!(user_foot(&report), None);
        report.envelope = envelope(EnvelopeKind::Report, true);
        assert!(user_foot(&report).is_some());
        report.envelope = envelope(EnvelopeKind::Message, false);
        assert!(user_foot(&report).is_some());
    }
}
