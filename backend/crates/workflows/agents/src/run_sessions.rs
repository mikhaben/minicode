use minicode_protocol::automations::{
    AUTOMATION_ATTRIBUTES, RUN_AUTOMATION_ID, RUN_AUTOMATION_NAME,
};
use minicode_protocol::sessions::{ActorKind, AttrValue, AutomationSender, HostSession, TurnState};

use crate::store::{LatestTurn, Outcome, exchange_of, is_terminal, outcome_message, turn_record};

pub(crate) const NOTHING_TO_REPORT: &str = "Finished with nothing to report";

pub(crate) fn reported_outcome(saved: &HostSession, turn: &LatestTurn) -> Option<Outcome> {
    if !is_terminal(turn.state) {
        return None;
    }
    let mut outcome = outcome_message(saved, &turn.anchor, turn.state);
    let Some(automation) = run_of(saved) else {
        return Some(outcome);
    };
    if turn.state != TurnState::Settled || !started_by_its_run(saved, &turn.anchor, &automation.id)
    {
        return None;
    }
    outcome.message.automation = Some(automation);
    outcome.message.origin = None;
    if outcome.message.body.trim().is_empty() {
        outcome.message.body = NOTHING_TO_REPORT.to_owned();
    }
    Some(outcome)
}

fn run_of(saved: &HostSession) -> Option<AutomationSender> {
    let values = saved.attributes.get(AUTOMATION_ATTRIBUTES)?;
    let text = |key: &str| match values.get(key) {
        Some(AttrValue::Text(text)) => Some(text.clone()),
        _ => None,
    };
    Some(AutomationSender {
        id: text(RUN_AUTOMATION_ID)?,
        name: text(RUN_AUTOMATION_NAME).unwrap_or_default(),
    })
}

fn started_by_its_run(saved: &HostSession, anchor: &str, automation: &str) -> bool {
    let Some(exchange) = exchange_of(saved, anchor) else {
        return false;
    };
    turn_record(saved, &exchange)
        .and_then(|turn| turn.provenance.as_ref())
        .is_some_and(|started| {
            started.exchange_id == exchange
                && started.initiated_by.kind == ActorKind::Automation
                && started.initiated_by.automation_id.as_deref() == Some(automation)
        })
}
