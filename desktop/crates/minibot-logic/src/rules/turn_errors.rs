use minicode_app_client::rules::labels::harness_title;
pub use minicode_app_client::rules::permissions::{FullDiskAccessBadge, full_disk_access_badge};
use minicode_app_client::rules::permissions::{full_disk_access_holder, granted_path};
use minicode_app_client::rules::session_turns::{AgentTurnView, TurnError, stopped_before_sending};
use minicode_protocol::backend::{FullDiskAccess, PermissionsReport, Platform};
use minicode_protocol::sessions::{Block, HostSession, SessionStatus};

pub fn distinct_error_detail(error: &TurnError) -> Option<&str> {
    error
        .detail
        .as_deref()
        .filter(|detail| !detail.is_empty() && *detail != error.message)
}

pub fn retryable_turn_id(value: Option<&HostSession>, ready: bool) -> Option<&str> {
    let value = value
        .filter(|value| ready && value.status != SessionStatus::Running && !value.session.busy)?;
    value
        .session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match block.as_ref() {
            Block::User(user) if user.turn.is_some() => Some(user.id.as_str()),
            _ => None,
        })
}

pub fn can_retry_turn(turn: &AgentTurnView, retryable_id: Option<&str>) -> bool {
    turn.user
        .as_ref()
        .is_some_and(|user| user.wake.is_none() && retryable_id == Some(user.id.as_str()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnErrorCard<'a> {
    pub not_sent: bool,
    pub title: String,
    pub message: &'a str,
    pub detail: Option<&'a str>,
    pub start_timed_out: bool,
    pub retry: Option<&'static str>,
}

pub fn turn_error_card<'a>(
    turn: &'a AgentTurnView,
    retryable_id: Option<&str>,
) -> Option<TurnErrorCard<'a>> {
    let not_sent = stopped_before_sending(turn.user.as_ref().and_then(|user| user.turn.as_ref()));
    if turn.error.is_none() && !not_sent {
        return None;
    }
    let harness = harness_title(&turn.harness).unwrap_or(turn.harness.as_str());
    Some(TurnErrorCard {
        not_sent,
        title: if not_sent {
            "Stopped before sending".to_owned()
        } else {
            format!("{harness} couldn't finish")
        },
        message: if not_sent {
            "The model did not receive this message."
        } else {
            turn.error
                .as_ref()
                .map_or("", |error| error.message.as_str())
        },
        detail: turn.error.as_ref().and_then(distinct_error_detail),
        start_timed_out: turn
            .error
            .as_ref()
            .is_some_and(|error| error.start_timed_out),
        retry: can_retry_turn(turn, retryable_id).then_some(if not_sent {
            "Resend"
        } else {
            "Retry"
        }),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FullDiskAccessGuide {
    pub holder: String,
    pub path: String,
    pub text: String,
}

const PANE: &str = "System Settings › Privacy & Security › Full Disk Access";

pub fn full_disk_access_guide(
    report: &PermissionsReport,
    machine: &str,
) -> Option<FullDiskAccessGuide> {
    if report.platform != Platform::Darwin || report.full_disk_access == Some(FullDiskAccess::On) {
        return None;
    }
    let holder = full_disk_access_holder(report);
    let text = if report.full_disk_access == Some(FullDiskAccess::Off) {
        format!("{holder} doesn’t have Full Disk Access on {machine}. Turn it on in {PANE}.")
    } else {
        format!("{machine} couldn’t tell whether {holder} has Full Disk Access. Check {PANE}.")
    };
    Some(FullDiskAccessGuide {
        path: granted_path(&report.executable).to_owned(),
        holder,
        text,
    })
}

pub fn full_disk_access_unread(machine: &str, message: &str) -> String {
    format!("Couldn’t check Full Disk Access on {machine}: {message}")
}
