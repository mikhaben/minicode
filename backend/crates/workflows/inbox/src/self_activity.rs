use std::sync::{Mutex, PoisonError};

use tokio::sync::watch;

use super::helpers::same_project_path;
use minicode_kernel::Clock;
use minicode_protocol::ForgeId;
use minicode_protocol::inbox::InboxKind;

const MAX_PENDING_AGE_MS: i64 = 10 * 60_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SelfActivityTarget {
    pub provider: ForgeId,
    pub kind: Option<InboxKind>,
    pub repo: Option<String>,
    pub number: Option<u64>,
    pub project_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SelfActivityItem {
    pub provider: ForgeId,
    pub kind: InboxKind,
    pub repo: String,
    pub number: u64,
    pub project_path: String,
}

struct Pending {
    target: SelfActivityTarget,
    recorded_at: i64,
}

pub(crate) struct SelfActivity {
    clock: Clock,
    pending: Mutex<Vec<Pending>>,
    changes: watch::Sender<u64>,
}

impl SelfActivity {
    pub(crate) fn new(clock: Clock) -> SelfActivity {
        SelfActivity {
            clock,
            pending: Mutex::new(Vec::new()),
            changes: watch::Sender::new(0),
        }
    }

    fn pending(&self) -> std::sync::MutexGuard<'_, Vec<Pending>> {
        self.pending.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn record(&self, target: SelfActivityTarget) {
        let now = self.clock.now_ms();
        {
            let mut pending = self.pending();
            prune(&mut pending, now);
            pending.push(Pending {
                target,
                recorded_at: now,
            });
        }
        self.changes.send_modify(|count| *count += 1);
    }

    pub(crate) fn consume(&self, item: &SelfActivityItem) -> bool {
        let now = self.clock.now_ms();
        let mut pending = self.pending();
        prune(&mut pending, now);
        let before = pending.len();
        pending.retain(|activity| !matches(&activity.target, item));
        pending.len() != before
    }

    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }
}

fn prune(pending: &mut Vec<Pending>, now: i64) {
    let oldest = now - MAX_PENDING_AGE_MS;
    pending.retain(|activity| activity.recorded_at >= oldest);
}

fn matches(activity: &SelfActivityTarget, item: &SelfActivityItem) -> bool {
    let normalized = |value: &str| value.trim().to_lowercase();
    if activity.provider != item.provider {
        return false;
    }
    if activity.kind.is_some_and(|kind| kind != item.kind) {
        return false;
    }
    if activity.number.is_some_and(|number| number != item.number) {
        return false;
    }
    if let Some(repo) = activity.repo.as_deref().filter(|repo| !repo.is_empty())
        && normalized(repo) != normalized(&item.repo)
    {
        return false;
    }
    if let Some(path) = activity
        .project_path
        .as_deref()
        .filter(|path| !path.is_empty())
        && !same_project_path(path, &item.project_path)
    {
        return false;
    }
    activity
        .repo
        .as_deref()
        .is_some_and(|repo| !repo.is_empty())
        || activity.number.is_some()
        || activity
            .project_path
            .as_deref()
            .is_some_and(|path| !path.is_empty())
}
