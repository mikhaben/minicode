use minicode_app_client::rules::session_list::SessionRowStatus;
use minicode_connection::minicode_protocol::sessions::{
    HostSessionSummary, SessionStatus, TurnQuotaReason,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveLimit {
    Active,
    Cleared,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowLimit {
    pub resumes_at: Option<i64>,
    resets_at: Option<i64>,
}

impl RowLimit {
    pub fn waits(&self, now: i64) -> bool {
        self.resumes_at.is_some() || self.resets_at.is_none_or(|at| at > now)
    }
}

pub fn row_limit(
    session: &HostSessionSummary,
    status: SessionRowStatus,
    live: Option<LiveLimit>,
) -> Option<RowLimit> {
    if session.status == SessionStatus::Running
        || session.archived
        || session.parent_session_id.is_some()
        || matches!(status, SessionRowStatus::Sending | SessionRowStatus::Needs)
    {
        return None;
    }
    let quota = session
        .latest_turn
        .as_ref()
        .and_then(|turn| turn.quota.as_ref())
        .filter(|quota| quota.reason == TurnQuotaReason::UsageLimit);
    let limited = session.scheduled_resume_at.is_some()
        || match live {
            Some(live) => live == LiveLimit::Active,
            None => quota.is_some(),
        };
    limited.then(|| RowLimit {
        resumes_at: session.scheduled_resume_at,
        resets_at: quota.and_then(|quota| quota.resets_at),
    })
}
