use minicode_kernel::LogCause;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::broadcast::error::RecvError;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use super::{CoreMsg, SessionCore};
use crate::decide;
use crate::park::Kickoff;
use crate::ports::{CheckpointChanged, CheckpointHooks};
use crate::store::SessionStore;
use async_trait::async_trait;
use minicode_display::tool_title::is_edit_tool;
use minicode_harness::api::{
    CallEnd, EditGate, EditReceipt, GATE_BUDGET, GateCall, HarnessEvent, HarnessSignal, TurnOutcome,
};
use minicode_kernel::error::BackendError;
use minicode_kernel::testing;
use minicode_platform::fs::paths::resolve_abs;
use minicode_platform::store::Store;
use minicode_protocol::checkpoints::CheckpointStatus;

const SETTLE_JOB: &str = "sessions.checkpoint.settle_job";

enum Job {
    Settle(Vec<String>),
    Refresh,
}

pub(crate) struct JobOutcome {
    failure: Option<String>,
    status: Option<CheckpointStatus>,
}

struct Queue {
    tail: CancellationToken,
    pending: usize,
    settle: Option<TurnOutcome>,
}

impl Default for Queue {
    fn default() -> Queue {
        let tail = CancellationToken::new();
        tail.cancel();
        Queue {
            tail,
            pending: 0,
            settle: None,
        }
    }
}

struct Ensuring {
    run_id: String,
    kickoff: Option<Kickoff>,
}

#[derive(Default)]
pub(crate) struct Checkpoints {
    queues: HashMap<String, Queue>,
    ensuring: HashMap<String, Ensuring>,
    ensured: HashMap<String, String>,
    edited: HashMap<String, BTreeSet<String>>,
    settling: HashMap<String, String>,
}

impl Checkpoints {
    pub fn holds(&self, session_id: &str, run_id: &str) -> bool {
        self.ensuring
            .get(session_id)
            .is_some_and(|ensuring| ensuring.run_id == run_id)
    }

    pub fn release(&mut self, session_id: &str) {
        self.ensuring.remove(session_id);
        self.ensured.remove(session_id);
        self.edited.remove(session_id);
        self.settling.remove(session_id);
    }
}

fn snapshot_folder(cwd: &str) -> bool {
    let cwd = cwd.trim();
    !cwd.is_empty() && cwd != "~"
}

fn edit_paths(event: &HarnessEvent) -> Option<(Vec<String>, bool)> {
    let (kind, title, preview, paths, completed) = match event {
        HarnessEvent::ToolStarted {
            kind,
            title,
            preview,
            paths,
            ..
        } => (kind, Some(title.as_str()), preview, paths, false),
        HarnessEvent::ToolUpdated {
            kind,
            title,
            status,
            preview,
            paths,
            ..
        } => {
            let completed = matches!(status.as_deref(), Some("completed" | "success"));
            (kind, title.as_deref(), preview, paths, completed)
        }
        _ => return None,
    };
    if !is_edit_tool(
        kind.as_deref(),
        title,
        preview.as_ref().map(|preview| preview.kind),
    ) {
        return None;
    }
    let mut seen = HashSet::new();
    let named: Vec<String> = paths
        .iter()
        .chain(preview.as_ref().and_then(|preview| preview.path.as_ref()))
        .filter(|path| !path.is_empty() && seen.insert(path.as_str()))
        .cloned()
        .collect();
    (!named.is_empty()).then_some((named, completed))
}

pub(crate) fn forward_changes(
    hooks: Arc<dyn CheckpointHooks>,
    store: Store,
    outbox: mpsc::Sender<CoreMsg>,
) {
    let mut changes = hooks.changes();
    tokio::spawn(async move {
        loop {
            let change = tokio::select! {
                () = outbox.closed() => return,
                change = changes.recv() => change,
            };
            let resync = match change {
                Ok(CheckpointChanged { session_id, cwd }) => vec![(session_id, cwd)],
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(
                        event = "sessions.checkpoint",
                        subsystem = "sessions",
                        outcome = "error",
                        "{missed} checkpoint changes were dropped before the sessions read them \
                         (checkpoint_changes=1024); every session with a checkpoint is read again"
                    );
                    resync_ids(&*hooks, &store)
                        .await
                        .into_iter()
                        .map(|session_id| (session_id, None))
                        .collect()
                }
                Err(RecvError::Closed) => return,
            };
            for (session_id, cwd) in resync {
                let message = CoreMsg::CheckpointChanged { session_id, cwd };
                if outbox.send(message).await.is_err() {
                    return;
                }
            }
        }
    });
}

pub(crate) async fn sweep_orphans(hooks: &dyn CheckpointHooks, store: &Store) {
    let ids = match hooks.ids().await {
        Ok(ids) => ids,
        Err(error) => {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "sessions.checkpoint_sweep",
                subsystem = "sessions",
                outcome = "error",
                "cannot list the checkpoints to sweep: {error}"
            );
            return;
        }
    };
    let orphans = SessionStore::read(store, move |conn| {
        let mut orphans = Vec::new();
        for id in ids {
            if SessionStore::summary(conn, &id)?.is_none() {
                orphans.push(id);
            }
        }
        Ok(orphans)
    })
    .await;
    let orphans = match orphans {
        Ok(orphans) => orphans,
        Err(error) => {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "sessions.checkpoint_sweep",
                subsystem = "sessions",
                outcome = "error",
                "cannot read which checkpoints have a session: {error}"
            );
            return;
        }
    };
    for id in orphans {
        match hooks.forget(&id).await {
            Ok(()) => tracing::info!(
                event = "sessions.checkpoint_sweep",
                subsystem = "sessions",
                outcome = "removed",
                session = %id,
                "removed the checkpoint of a session that no longer exists"
            ),
            Err(error) => tracing::warn!(
                error_kind = %error.cause(),
                event = "sessions.checkpoint_sweep",
                subsystem = "sessions",
                outcome = "error",
                session = %id,
                "cannot remove the checkpoint of a session that no longer exists: {error}"
            ),
        }
    }
}

async fn resync_ids(hooks: &dyn CheckpointHooks, store: &Store) -> Vec<String> {
    let mut ids = BTreeSet::new();
    match hooks.ids().await {
        Ok(found) => ids.extend(found),
        Err(error) => tracing::warn!(
            error_kind = %error.cause(),
            event = "sessions.checkpoint",
            subsystem = "sessions",
            outcome = "error",
            "cannot list the checkpoints to read again: {error}"
        ),
    }
    match SessionStore::read(store, SessionStore::reviewed).await {
        Ok(found) => ids.extend(found),
        Err(error) => tracing::warn!(
            error_kind = %error.cause(),
            event = "sessions.checkpoint",
            subsystem = "sessions",
            outcome = "error",
            "cannot list the sessions with a stored review to read again: {error}"
        ),
    }
    ids.into_iter().collect()
}

async fn run_job(
    hooks: Arc<dyn CheckpointHooks>,
    session_id: String,
    cwd: String,
    job: Job,
) -> JobOutcome {
    match job {
        Job::Settle(paths) => {
            if testing::pause_armed(SETTLE_JOB) {
                let _ = tokio::task::spawn_blocking(|| testing::pause(SETTLE_JOB)).await;
            }
            let failure = match hooks.settle(&session_id, Path::new(&cwd), paths).await {
                Ok(notice) => notice,
                Err(error) => Some(format!("Checkpoint failed: {error}")),
            };
            JobOutcome {
                failure,
                status: read_back(&*hooks, &session_id, &cwd).await,
            }
        }
        Job::Refresh => JobOutcome {
            failure: None,
            status: read_back(&*hooks, &session_id, &cwd).await,
        },
    }
}

async fn read_back(
    hooks: &dyn CheckpointHooks,
    session_id: &str,
    cwd: &str,
) -> Option<CheckpointStatus> {
    match hooks.status(session_id, cwd).await {
        Ok(status) => Some(status),
        Err(error) => {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "sessions.checkpoint",
                subsystem = "sessions",
                outcome = "error",
                session = %session_id,
                "cannot read the session's checkpoint review: {error}"
            );
            None
        }
    }
}

impl SessionCore {
    fn hooks(&self) -> Option<Arc<dyn CheckpointHooks>> {
        self.hooks.clone()
    }

    fn checkpoint_folder(&self, session_id: &str) -> Option<String> {
        let state = self.state.sessions.get(session_id)?;
        let session = &state.value.session;
        let cwd = &session.cwd;
        (snapshot_folder(cwd) && session.inbox_ask.is_none()).then(|| cwd.clone())
    }

    pub(super) fn ensure_before(&mut self, session_id: &str, kickoff: Kickoff) -> Option<Kickoff> {
        if matches!(kickoff, Kickoff::Compact(_)) {
            return Some(kickoff);
        }
        let Some(hooks) = self.hooks() else {
            return Some(kickoff);
        };
        let Some(run_id) = self.running(session_id).map(|run| run.id.clone()) else {
            return Some(kickoff);
        };
        if self.checkpoints.ensured.get(session_id) == Some(&run_id) {
            return Some(kickoff);
        }
        let Some(cwd) = self.checkpoint_folder(session_id) else {
            self.checkpoints
                .ensured
                .insert(session_id.to_owned(), run_id);
            return Some(kickoff);
        };
        self.checkpoints.edited.remove(session_id);
        if let Some(ensuring) = self.checkpoints.ensuring.get_mut(session_id)
            && ensuring.run_id == run_id
        {
            ensuring.kickoff = Some(kickoff);
            return None;
        }
        let ensuring = Ensuring {
            run_id: run_id.clone(),
            kickoff: Some(kickoff),
        };
        self.checkpoints
            .ensuring
            .insert(session_id.to_owned(), ensuring);
        let (session, outbox) = (session_id.to_owned(), self.outbox.clone());
        tokio::spawn(async move {
            let notice = match hooks.ensure(&session, Path::new(&cwd)).await {
                Ok(notice) => notice,
                Err(error) => Some(format!("Checkpoint unavailable: {error}")),
            };
            let ensured = CoreMsg::CheckpointEnsured {
                session_id: session,
                run_id,
                notice,
            };
            let _ = outbox.send(ensured).await;
        });
        None
    }

    pub(super) async fn checkpoint_ensured(
        &mut self,
        session_id: &str,
        run_id: String,
        notice: Option<String>,
    ) {
        let Some(ensuring) = self.checkpoints.ensuring.remove(session_id) else {
            return;
        };
        if ensuring.run_id != run_id {
            self.checkpoints
                .ensuring
                .insert(session_id.to_owned(), ensuring);
            return;
        }
        let Some(run) = self.running(session_id).filter(|run| run.id == run_id) else {
            return;
        };
        let cancelled = run.cancelled;
        self.checkpoints
            .ensured
            .insert(session_id.to_owned(), run_id.clone());
        if let Some(notice) = notice {
            self.checkpoint_notice(session_id, &run_id, notice).await;
        }
        if self.state.closing || cancelled {
            self.settle(session_id, TurnOutcome::Cancelled).await;
            return;
        }
        if let Some(kickoff) = ensuring.kickoff {
            self.kick(session_id, kickoff).await;
        }
    }

    pub(super) fn edit_gate(&self, session_id: &str) -> Option<Arc<dyn EditGate>> {
        let hooks = self.hooks()?;
        let cwd = self.checkpoint_folder(session_id)?;
        Some(Arc::new(SessionEditGate {
            hooks,
            session_id: session_id.to_owned(),
            cwd: PathBuf::from(cwd),
        }))
    }

    pub(super) fn track_checkpoint(&mut self, session_id: &str, event: &HarnessEvent) {
        if self.hooks().is_none() {
            return;
        }
        let Some((paths, _)) = edit_paths(event) else {
            return;
        };
        self.checkpoints
            .edited
            .entry(session_id.to_owned())
            .or_default()
            .extend(paths);
    }

    pub(super) async fn checkpoint_changed(&mut self, session_id: &str, cwd: Option<PathBuf>) {
        if self.hooks().is_none() || self.state.closing || self.load(session_id).await.is_err() {
            return;
        }
        let Some(work) = self.checkpoint_folder(session_id) else {
            return;
        };
        if let Some(cwd) = cwd {
            let home = match work.trim().starts_with("~/").then(testing::user_home) {
                None => PathBuf::new(),
                Some(Ok(home)) => home.unwrap_or_default(),
                Some(Err(error)) => {
                    tracing::error!(
                        error_kind = %error.cause(),
                        event = "sessions.checkpoint",
                        subsystem = "sessions",
                        outcome = "error",
                        "the checkpoint change of session {session_id} isn't read: {error}"
                    );
                    return;
                }
            };
            if checkpoint_root(&work, &home) != Some(cwd) {
                return;
            }
        }
        self.enqueue(session_id, None, work, Job::Refresh);
    }

    fn enqueue(&mut self, session_id: &str, run_id: Option<String>, cwd: String, job: Job) {
        let Some(hooks) = self.hooks() else {
            return;
        };
        let queue = self
            .checkpoints
            .queues
            .entry(session_id.to_owned())
            .or_default();
        let done = CancellationToken::new();
        let previous = std::mem::replace(&mut queue.tail, done.clone());
        queue.pending += 1;
        let (session, outbox) = (session_id.to_owned(), self.outbox.clone());
        tokio::spawn(async move {
            let _done = done.drop_guard();
            previous.cancelled().await;
            let work = tokio::spawn(run_job(hooks, session.clone(), cwd.clone(), job));
            let outcome = work.await.unwrap_or_else(|error| JobOutcome {
                failure: Some(format!("the checkpoint job stopped: {error}")),
                status: None,
            });
            let report = CoreMsg::CheckpointDone {
                session_id: session,
                run_id,
                cwd,
                outcome,
            };
            let _ = outbox.send(report).await;
        });
    }

    pub(super) async fn checkpoint_done(
        &mut self,
        session_id: &str,
        run_id: Option<String>,
        cwd: String,
        outcome: JobOutcome,
    ) {
        if let Some(failure) = outcome.failure {
            match &run_id {
                Some(run_id) => {
                    self.checkpoint_notice(session_id, run_id, failure).await;
                }
                None => tracing::warn!(
                    event = "sessions.checkpoint",
                    subsystem = "sessions",
                    outcome = "error",
                    session = %session_id,
                    "a checkpoint job failed: {failure}"
                ),
            }
        }
        if let Some(status) = outcome.status {
            self.attach_checkpoint(session_id, &cwd, status).await;
        }
        let drained = self
            .checkpoints
            .queues
            .get_mut(session_id)
            .is_some_and(|queue| {
                queue.pending = queue.pending.saturating_sub(1);
                queue.pending == 0
            });
        if !drained {
            return;
        }
        let waiting = self
            .checkpoints
            .queues
            .remove(session_id)
            .and_then(|queue| queue.settle);
        if let Some(settle) = waiting {
            self.settle(session_id, settle).await;
        }
    }

    pub(super) fn defer_settle(&mut self, session_id: &str, outcome: &TurnOutcome) -> bool {
        let Some(run_id) = self.running(session_id).map(|run| run.id.clone()) else {
            return false;
        };
        if self.checkpoints.settling.get(session_id) != Some(&run_id)
            && let Some(cwd) = self.checkpoint_folder(session_id)
            && self.hooks().is_some()
        {
            self.checkpoints
                .settling
                .insert(session_id.to_owned(), run_id.clone());
            let edited = self
                .checkpoints
                .edited
                .remove(session_id)
                .unwrap_or_default();
            let job = Job::Settle(edited.into_iter().collect());
            self.enqueue(session_id, Some(run_id), cwd, job);
        }
        let Some(queue) = self
            .checkpoints
            .queues
            .get_mut(session_id)
            .filter(|queue| queue.pending > 0)
        else {
            return false;
        };
        queue.settle.get_or_insert_with(|| outcome.clone());
        true
    }

    pub(super) fn settle_deferred(&self, session_id: &str) -> bool {
        self.checkpoints
            .queues
            .get(session_id)
            .is_some_and(|queue| queue.settle.is_some())
    }

    async fn checkpoint_notice(&mut self, session_id: &str, run_id: &str, message: String) {
        let event = HarnessSignal::Event(HarnessEvent::Error {
            message,
            continues: true,
            auth_required: false,
            unavailable: None,
        });
        let now = self.clock.now_ms();
        let decision = decide::on_signal(&mut self.state, session_id, run_id, &event, now);
        let _ = self.apply(session_id, decision).await;
    }

    async fn attach_checkpoint(&mut self, session_id: &str, cwd: &str, status: CheckpointStatus) {
        let loaded = match self.load(session_id).await {
            Ok(()) => self.flush(session_id).await,
            Err(error) => Err(error),
        };
        if loaded.is_err() {
            return;
        }
        let Some(state) = self.state.sessions.get(session_id) else {
            return;
        };
        if state.value.session.cwd != cwd {
            return;
        }
        let unchanged = match &state.value.checkpoint {
            Some(current) => *current == status,
            None => status.files.is_empty(),
        };
        if unchanged {
            return;
        }
        let mut next = state.clone();
        next.value.checkpoint = Some(status);
        next.pending.fields = true;
        let _ = self.apply(session_id, decide::save_now(next)).await;
    }
}

pub(crate) struct SessionEditGate {
    hooks: Arc<dyn CheckpointHooks>,
    session_id: String,
    cwd: PathBuf,
}

impl std::fmt::Debug for SessionEditGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionEditGate")
            .field("session_id", &self.session_id)
            .finish_non_exhaustive()
    }
}

impl SessionEditGate {
    async fn bounded(
        &self,
        gate: &'static str,
        work: impl Future<Output = Result<(), BackendError>> + Send + 'static,
    ) {
        let task = tokio::spawn(work);
        match tokio::time::timeout(GATE_BUDGET, task).await {
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(error))) => tracing::warn!(
                error_kind = %error.cause(),
                event = "checkpoints.gate",
                subsystem = "checkpoints",
                outcome = "error",
                session = %self.session_id,
                gate,
                "an edit gate failed; the edit is not undoable: {error}"
            ),
            Ok(Err(error)) => tracing::warn!(
                event = "checkpoints.gate",
                subsystem = "checkpoints",
                outcome = "error",
                session = %self.session_id,
                gate,
                "an edit gate stopped: {error}"
            ),
            Err(_) => tracing::warn!(
                event = "checkpoints.gate_budget",
                subsystem = "checkpoints",
                outcome = "timeout",
                session = %self.session_id,
                gate,
                "an edit gate took longer than gate_budget=5s; the harness goes on"
            ),
        }
    }
}

#[async_trait]
impl EditGate for SessionEditGate {
    async fn before(&self, call: GateCall) {
        let (hooks, id, cwd) = (
            self.hooks.clone(),
            self.session_id.clone(),
            self.cwd.clone(),
        );
        self.bounded(
            "before",
            async move { hooks.gate_before(&id, &cwd, call).await },
        )
        .await;
    }

    async fn granted(&self, call_id: &str) {
        let (hooks, id, cwd) = (
            self.hooks.clone(),
            self.session_id.clone(),
            self.cwd.clone(),
        );
        let call_id = call_id.to_owned();
        self.bounded("granted", async move {
            hooks.gate_granted(&id, &cwd, &call_id).await
        })
        .await;
    }

    async fn after(&self, call_id: &str, receipts: Vec<EditReceipt>) {
        let (hooks, id, cwd) = (
            self.hooks.clone(),
            self.session_id.clone(),
            self.cwd.clone(),
        );
        let call_id = call_id.to_owned();
        self.bounded("after", async move {
            hooks.gate_after(&id, &cwd, &call_id, receipts).await
        })
        .await;
    }

    async fn closed(&self, call_id: &str, end: CallEnd) {
        let (hooks, id, cwd) = (
            self.hooks.clone(),
            self.session_id.clone(),
            self.cwd.clone(),
        );
        let call_id = call_id.to_owned();
        self.bounded("closed", async move {
            hooks.gate_closed(&id, &cwd, &call_id, end).await
        })
        .await;
    }

    async fn receipts(&self, receipts: Vec<EditReceipt>) {
        let (hooks, id, cwd) = (
            self.hooks.clone(),
            self.session_id.clone(),
            self.cwd.clone(),
        );
        self.bounded("receipts", async move {
            hooks.gate_receipts(&id, &cwd, receipts).await
        })
        .await;
    }
}

fn checkpoint_root(cwd: &str, home: &Path) -> Option<PathBuf> {
    let trimmed = cwd.trim();
    if trimmed.is_empty() || trimmed == "~" {
        return None;
    }
    Some(resolve_abs(trimmed, home)).filter(|resolved| resolved.is_absolute())
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_protocol::sessions::{PreviewKind, ToolPreview};

    fn started(
        kind: Option<&str>,
        title: &str,
        preview: Option<&str>,
        paths: &[&str],
    ) -> HarnessEvent {
        HarnessEvent::ToolStarted {
            call_id: "c1".to_owned(),
            title: title.to_owned(),
            kind: kind.map(str::to_owned),
            status: None,
            background: false,
            preview: preview.map(|path| ToolPreview {
                path: Some(path.to_owned()),
                ..ToolPreview::new(PreviewKind::Write)
            }),
            paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            agent_model: None,
        }
    }

    fn updated(status: &str, paths: &[&str]) -> HarnessEvent {
        HarnessEvent::ToolUpdated {
            call_id: "c1".to_owned(),
            title: Some("Edit".to_owned()),
            kind: Some("edit".to_owned()),
            status: Some(status.to_owned()),
            detail: None,
            preview: None,
            paths: paths.iter().map(|path| (*path).to_owned()).collect(),
            agent_model: None,
        }
    }

    #[test]
    fn edit_events_name_each_path_once_and_complete_only_when_done() {
        let event = started(
            Some("edit"),
            "Edit",
            Some("/p/a"),
            &["/p/a", "", "/p/b", "/p/a"],
        );
        assert_eq!(
            edit_paths(&event),
            Some((vec!["/p/a".to_owned(), "/p/b".to_owned()], false))
        );
        assert_eq!(
            edit_paths(&started(Some("read"), "Read", None, &["/p/a"])),
            None
        );
        assert_eq!(
            edit_paths(&started(Some("edit"), "Edit", None, &[""])),
            None
        );
        assert_eq!(
            edit_paths(&updated("completed", &["/p/a"])),
            Some((vec!["/p/a".to_owned()], true))
        );
        assert_eq!(
            edit_paths(&updated("success", &["/p/a"])),
            Some((vec!["/p/a".to_owned()], true))
        );
        assert_eq!(
            edit_paths(&updated("pending", &["/p/a"])),
            Some((vec!["/p/a".to_owned()], false))
        );
    }

    #[test]
    fn home_and_empty_folders_are_not_snapshotted() {
        for cwd in ["", " ", "~", " ~ "] {
            assert!(!snapshot_folder(cwd), "{cwd:?}");
        }
        assert!(snapshot_folder("~/project"));
        assert!(snapshot_folder("/work"));
    }
}
