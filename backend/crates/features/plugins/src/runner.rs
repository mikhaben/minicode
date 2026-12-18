use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rusqlite::Transaction;
use serde_json::json;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Notify, Semaphore, broadcast, mpsc};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{Clock, CommandId, LogCause, SessionId, testing};
use minicode_platform::process::command::{CommandError, RunOptions, run_command};
use minicode_platform::process::within_deadline;
use minicode_protocol::AppId;
use minicode_protocol::plugins::{
    EnabledPlugin, PluginBadge, PluginRunError, PluginSetting, PluginsListResult,
    PluginsSettingsSetParams,
};
use minicode_protocol::sessions::{HostSessionSummary, SessionStatus};
use minicode_protocol::settings::{SettingChange, SettingKey};
use minicode_runtime::settings::SettingsService;
use minicode_sessions::api::{SessionEvent, SessionsApi};
use minicode_sessions::ports::{AfterCommit, SettledTurn, SettledTurns};

use crate::badges::{Badges, NAMESPACE, badge_text};
use crate::discovery::{self, Scan};
use crate::listing::info;
use crate::settings::{declared, save_edit, stdin_values, with_stored};
use crate::{CommandEnvironment, CommandPlace, PluginsDeps};

pub(crate) const COMMAND_DEADLINE: Duration = Duration::from_secs(10);

pub(crate) const STDOUT_BYTES: usize = 4_096;

pub(crate) const RUNNING_COMMANDS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TurnEvent {
    Started,
    Settled,
}

impl TurnEvent {
    fn as_str(self) -> &'static str {
        match self {
            TurnEvent::Started => "turn_started",
            TurnEvent::Settled => "turn_settled",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionContext {
    pub id: String,
    pub title: String,
    pub harness: String,
    pub provider_session_id: Option<String>,
    pub cwd: String,
    pub project_id: String,
}

impl SessionContext {
    fn of(summary: &HostSessionSummary) -> SessionContext {
        SessionContext {
            id: summary.id.clone(),
            title: summary.title.clone(),
            harness: summary.harness.as_str().to_owned(),
            provider_session_id: summary.provider_session_id.clone(),
            cwd: summary.cwd.clone(),
            project_id: summary.project_id.clone(),
        }
    }
}

pub(crate) fn stdin_line(
    event: TurnEvent,
    session: &SessionContext,
    key: &str,
    settings: &[PluginSetting],
) -> Vec<u8> {
    let mut line = json!({
        "event": event.as_str(),
        "session": {
            "id": session.id,
            "title": session.title,
            "harness": session.harness,
            "providerSessionId": session.provider_session_id,
            "cwd": session.cwd,
            "projectId": session.project_id,
        },
        "badge": { "key": key },
        "settings": stdin_values(settings),
    })
    .to_string();
    line.push('\n');
    line.into_bytes()
}

struct Settled {
    session: SessionContext,
    run_id: String,
}

#[derive(Clone)]
pub struct PluginTurns {
    active: Arc<AtomicBool>,
    sender: mpsc::UnboundedSender<Settled>,
    receiver: Arc<Mutex<Option<mpsc::UnboundedReceiver<Settled>>>>,
}

impl Default for PluginTurns {
    fn default() -> PluginTurns {
        PluginTurns::new()
    }
}

impl PluginTurns {
    pub fn new() -> PluginTurns {
        let (sender, receiver) = mpsc::unbounded_channel();
        PluginTurns {
            active: Arc::new(AtomicBool::new(false)),
            sender,
            receiver: Arc::new(Mutex::new(Some(receiver))),
        }
    }

    fn take_receiver(&self) -> Option<mpsc::UnboundedReceiver<Settled>> {
        self.receiver
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}

impl SettledTurns for PluginTurns {
    fn settled(
        &self,
        _tx: &Transaction<'_>,
        turn: &SettledTurn<'_>,
        _now: i64,
    ) -> Result<Option<AfterCommit>, rusqlite::Error> {
        if !self.active.load(Ordering::Acquire)
            || turn.stopping
            || turn.saved.app != AppId::MINICODE
        {
            return Ok(None);
        }
        let run_id = turn
            .turn
            .as_ref()
            .map(|turn| turn.run_id.clone())
            .or_else(|| turn.summary.run_id.clone());
        let Some(run_id) = run_id else {
            return Ok(None);
        };
        let settled = Settled {
            session: SessionContext::of(turn.summary),
            run_id,
        };
        let sender = self.sender.clone();
        Ok(Some(Box::new(move || {
            let _ = sender.send(settled);
        })))
    }
}

struct Active {
    id: String,
    digest: String,
    root: PathBuf,
    badges: Vec<PluginBadge>,
    settings: Vec<PluginSetting>,
}

#[derive(Debug, Clone)]
struct Job {
    event: TurnEvent,
    session: SessionContext,
    plugin: String,
    digest: String,
    root: PathBuf,
    key: String,
    command: Vec<String>,
    settings: Vec<PluginSetting>,
}

impl Job {
    fn stored_key(&self) -> String {
        format!("{}.{}", self.plugin, self.key)
    }
}

#[derive(Default)]
struct Seen {
    started: Option<String>,
    settled: Option<String>,
}

#[derive(Default)]
struct State {
    seen: HashMap<String, Seen>,
    runs: HashMap<(String, String), Option<Job>>,
    errors: BTreeMap<String, PluginRunError>,
}

pub(crate) struct Runner {
    folder: PathBuf,
    badges: Badges,
    sessions: SessionsApi,
    settings: SettingsService,
    environment: Arc<dyn CommandEnvironment>,
    clock: Clock,
    turns: PluginTurns,
    slots: Semaphore,
    stop: CancellationToken,
    reconcile: Notify,
    state: Mutex<State>,
}

fn skipped(job: &Job) {
    tracing::info!(
        event = "plugins.skipped",
        subsystem = "plugins",
        outcome = "skipped",
        session = %job.session.id,
        "a plugin's badge run was dropped because the plugin is no longer enabled"
    );
}

fn command_id() -> CommandId {
    CommandId(Uuid::new_v4().to_string())
}

async fn next_broadcast<T: Clone>(
    receiver: &mut Option<broadcast::Receiver<T>>,
) -> Result<T, RecvError> {
    match receiver {
        Some(receiver) => receiver.recv().await,
        None => std::future::pending().await,
    }
}

async fn next_settled(receiver: &mut Option<mpsc::UnboundedReceiver<Settled>>) -> Option<Settled> {
    match receiver {
        Some(receiver) => receiver.recv().await,
        None => std::future::pending().await,
    }
}

fn program_path(root: &Path, program: &str) -> PathBuf {
    let path = Path::new(program);
    if path.is_relative() && path.components().count() > 1 {
        root.join(path)
    } else {
        path.to_owned()
    }
}

pub(crate) async fn run_badge_command(
    place: CommandPlace,
    root: &Path,
    plugin: &str,
    argv: &[String],
    input: Vec<u8>,
    cancel: CancellationToken,
) -> Result<Option<String>, String> {
    let Some((program, args)) = argv.split_first() else {
        return Err("the badge's command is empty".to_owned());
    };
    let mut env = place.env;
    env.0.insert("MINICODE_PLUGIN_ID".into(), plugin.into());
    env.0
        .insert("MINICODE_PLUGIN_ROOT".into(), root.as_os_str().to_owned());
    let mut options = RunOptions {
        input: Some(input),
        max_bytes: STDOUT_BYTES,
        env,
        cancel: cancel.clone(),
        guard: place.guard,
        user_umask: place.user_umask,
        on_chunk: None,
    };
    let path = program_path(root, program);
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let running = run_command(path.as_os_str(), root, &args, &mut options);
    let (output, timed_out) = within_deadline(running, &cancel, COMMAND_DEADLINE).await;
    if timed_out {
        return Err(format!(
            "{program} ran past its {} s deadline and was stopped",
            COMMAND_DEADLINE.as_secs()
        ));
    }
    let output = output.map_err(|error| match error {
        CommandError::Missing(error) => format!("{program} can't start: {error}"),
        error => format!("{program} failed: {error}"),
    })?;
    if output.truncated {
        return Err(format!(
            "{program} printed too much: plugin_stdout_bytes={STDOUT_BYTES}, asked for {}",
            output.stdout_bytes
        ));
    }
    match output.code {
        Some(0) => {}
        Some(code) => return Err(format!("{program} exited with status {code}")),
        None => return Err(format!("{program} was ended by a signal")),
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first = stdout.lines().next().unwrap_or_default();
    if first.trim().is_empty() {
        return Ok(None);
    }
    badge_text(first)
        .map(Some)
        .map_err(|error| format!("{program} printed a line no badge shows: {}", error.message))
}

impl Runner {
    pub(crate) fn new(deps: PluginsDeps) -> Arc<Runner> {
        Arc::new(Runner {
            folder: deps.folder,
            badges: deps.badges,
            sessions: deps.sessions,
            settings: deps.settings,
            environment: deps.environment,
            clock: deps.clock,
            turns: deps.turns,
            slots: Semaphore::new(RUNNING_COMMANDS),
            stop: CancellationToken::new(),
            reconcile: Notify::new(),
            state: Mutex::new(State::default()),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) async fn edit_setting(
        &self,
        edit: PluginsSettingsSetParams,
    ) -> Result<(), BackendError> {
        let folder = self.folder.clone();
        save_edit(&self.settings, edit, move |edit| declared(&folder, edit)).await
    }

    pub(crate) async fn list(&self) -> Result<PluginsListResult, BackendError> {
        let enabled = self.enabled().await?;
        let stored = self.settings.snapshot().await?.plugins_settings;
        let scan = self.scan().await.map_err(|error| {
            BackendError::new(
                ErrorCode::Unavailable,
                format!(
                    "the plugins folder {} can't be read: {error}",
                    self.folder.display()
                ),
            )
            .with_reason("plugins_folder_unreadable")
        })?;
        self.reconcile.notify_one();
        let errors = self.state().errors.clone();
        Ok(PluginsListResult {
            folder: self.folder.display().to_string(),
            plugins: scan
                .found
                .into_iter()
                .map(|found| info(found, &enabled, &stored, &errors))
                .collect(),
            truncated: scan.truncated,
        })
    }

    async fn enabled(&self) -> Result<Vec<EnabledPlugin>, BackendError> {
        let values = self
            .settings
            .values(vec![SettingKey::PluginsEnabled])
            .await?;
        Ok(values
            .into_iter()
            .find_map(|change| match change {
                SettingChange::PluginsEnabled(enabled) => Some(enabled),
                _ => None,
            })
            .unwrap_or_default())
    }

    async fn scan(&self) -> std::io::Result<Scan> {
        let folder = self.folder.clone();
        tokio::task::spawn_blocking(move || discovery::scan(&folder))
            .await
            .map_err(std::io::Error::other)?
    }

    async fn active(&self) -> Option<Vec<Active>> {
        let enabled = match self.enabled().await {
            Ok(enabled) => enabled,
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "plugins.settings",
                    subsystem = "plugins",
                    outcome = "error",
                    "plugins.enabled can't be read, so no plugin runs"
                );
                return None;
            }
        };
        if enabled.is_empty() {
            return Some(Vec::new());
        }
        let scan = match self.scan().await {
            Ok(scan) => scan,
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "plugins.scan",
                    subsystem = "plugins",
                    outcome = "error",
                    "the plugins folder can't be read, so no plugin runs"
                );
                return None;
            }
        };
        Some(
            scan.found
                .into_iter()
                .filter_map(|found| {
                    let manifest = found.manifest.ok()?;
                    let entry = EnabledPlugin {
                        id: manifest.id.clone(),
                        digest: found.digest.clone(),
                    };
                    enabled.contains(&entry).then_some(Active {
                        id: manifest.id,
                        digest: found.digest,
                        root: found.root,
                        badges: manifest.badges,
                        settings: manifest.settings,
                    })
                })
                .collect(),
        )
    }

    pub(crate) async fn run(self: Arc<Self>, stop: CancellationToken) {
        let mut settings = Some(self.settings.changes());
        let mut boundaries = self.turns.take_receiver();
        let mut events = None;
        let mut tasks = JoinSet::new();
        self.follow(&mut events, &mut tasks).await;
        self.sweep().await;
        loop {
            tokio::select! {
                biased;
                () = stop.cancelled() => break,
                settled = next_settled(&mut boundaries) => match settled {
                    Some(settled) => self.settled(settled, &mut tasks).await,
                    None => boundaries = None,
                },
                changed = next_broadcast(&mut settings) => match changed {
                    Ok(SettingKey::PluginsEnabled) | Err(RecvError::Lagged(_)) => {
                        self.follow(&mut events, &mut tasks).await;
                        self.sweep().await;
                    }
                    Ok(_) => {}
                    Err(RecvError::Closed) => settings = None,
                },
                event = next_broadcast(&mut events) => match event {
                    Ok(SessionEvent::Changed { session_id, app, .. }) if app == AppId::MINICODE => {
                        self.changed(&session_id, &mut tasks).await;
                    }
                    Err(RecvError::Lagged(_)) => self.rescan(&mut tasks).await,
                    Ok(_) => {}
                    Err(RecvError::Closed) => events = None,
                },
                () = self.reconcile.notified() => self.sweep().await,
                Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
            }
        }
        self.stop.cancel();
        while tasks.join_next().await.is_some() {}
    }

    async fn follow(
        self: &Arc<Self>,
        events: &mut Option<broadcast::Receiver<SessionEvent>>,
        tasks: &mut JoinSet<()>,
    ) {
        let any = match self.enabled().await {
            Ok(enabled) => !enabled.is_empty(),
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "plugins.settings",
                    subsystem = "plugins",
                    outcome = "error",
                    "plugins.enabled can't be read, so no plugin runs"
                );
                false
            }
        };
        self.turns.active.store(any, Ordering::Release);
        if !any {
            *events = None;
            self.state().seen.clear();
        } else if events.is_none() {
            *events = Some(self.sessions.events());
            self.rescan(tasks).await;
        }
    }

    async fn rescan(self: &Arc<Self>, tasks: &mut JoinSet<()>) {
        for id in self.running().await {
            self.changed(&SessionId(id), tasks).await;
        }
    }

    async fn running(&self) -> Vec<String> {
        let running = self
            .sessions
            .store()
            .read(|conn| {
                let mut statement = conn.prepare_cached(
                    "SELECT id FROM sessions WHERE app = ?1 AND status = 'running' ORDER BY id",
                )?;
                let rows = statement
                    .query_map([AppId::MINICODE.as_str()], |row| row.get::<_, String>(0))?;
                Ok(rows.collect::<Result<Vec<_>, rusqlite::Error>>()?)
            })
            .await;
        running.unwrap_or_else(|error| {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "plugins.read_session",
                subsystem = "plugins",
                outcome = "error",
                "the running sessions can't be read"
            );
            Vec::new()
        })
    }

    async fn sweep(&self) {
        let Some(active) = self.active().await else {
            return;
        };
        let ids: HashSet<String> = active.into_iter().map(|plugin| plugin.id).collect();
        self.state().errors.retain(|plugin, _| ids.contains(plugin));
        let held = self
            .sessions
            .store()
            .read(|conn| {
                let mut statement = conn.prepare_cached(
                    "SELECT a.session_id, a.key FROM session_attributes a \
                     JOIN sessions s ON s.id = a.session_id \
                     WHERE a.namespace = ?1 AND s.app = ?2",
                )?;
                let rows = statement.query_map(
                    rusqlite::params![NAMESPACE, AppId::MINICODE.as_str()],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
                )?;
                Ok(rows.collect::<Result<Vec<_>, rusqlite::Error>>()?)
            })
            .await;
        let held = match held {
            Ok(held) => held,
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "plugins.reconcile",
                    subsystem = "plugins",
                    outcome = "error",
                    "the sessions holding plugin badges can't be read"
                );
                return;
            }
        };
        for (session, key) in held {
            let Some((plugin, _)) = key.split_once('.') else {
                continue;
            };
            if !ids.contains(plugin) {
                self.clear(&session, &key).await;
            }
        }
    }

    async fn clear(&self, session: &str, key: &str) {
        let cleared = self
            .badges
            .clear(
                AppId::MINICODE,
                &SessionId(session.to_owned()),
                command_id(),
                key,
            )
            .await;
        if let Err(error) = cleared {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "plugins.badge",
                subsystem = "plugins",
                outcome = "error",
                session,
                "a plugin badge can't be removed"
            );
        }
    }

    async fn changed(self: &Arc<Self>, id: &SessionId, tasks: &mut JoinSet<()>) {
        let summary = match self.sessions.summary_any_app(id).await {
            Ok(Some(summary)) => summary,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "plugins.read_session",
                    subsystem = "plugins",
                    outcome = "error",
                    session = %id,
                    "a changed session can't be read"
                );
                return;
            }
        };
        let running = summary
            .run_id
            .clone()
            .filter(|_| summary.status == SessionStatus::Running);
        {
            let mut state = self.state();
            let seen = state.seen.entry(id.0.clone()).or_default();
            let Some(run) = running else {
                return;
            };
            if seen.started.as_deref() == Some(run.as_str())
                || seen.settled.as_deref() == Some(run.as_str())
            {
                return;
            }
            seen.started = Some(run);
        }
        self.boundary(TurnEvent::Started, SessionContext::of(&summary), tasks)
            .await;
    }

    async fn settled(self: &Arc<Self>, settled: Settled, tasks: &mut JoinSet<()>) {
        self.state()
            .seen
            .entry(settled.session.id.clone())
            .or_default()
            .settled = Some(settled.run_id);
        self.boundary(TurnEvent::Settled, settled.session, tasks)
            .await;
    }

    async fn boundary(
        self: &Arc<Self>,
        event: TurnEvent,
        session: SessionContext,
        tasks: &mut JoinSet<()>,
    ) {
        let Some(active) = self.active().await else {
            return;
        };
        self.clear_inactive(&session.id, &active).await;
        for plugin in active {
            for badge in plugin.badges {
                let job = Job {
                    event,
                    session: session.clone(),
                    plugin: plugin.id.clone(),
                    digest: plugin.digest.clone(),
                    root: plugin.root.clone(),
                    key: badge.key,
                    command: badge.command,
                    settings: plugin.settings.clone(),
                };
                self.queue(job, tasks);
            }
        }
    }

    async fn clear_inactive(&self, session: &str, active: &[Active]) {
        let id = SessionId(session.to_owned());
        let summary = match self.sessions.summary_any_app(&id).await {
            Ok(Some(summary)) => summary,
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "plugins.read_session",
                    subsystem = "plugins",
                    outcome = "error",
                    session,
                    "a session's plugin badges can't be read"
                );
                return;
            }
        };
        let stale: Vec<String> = summary
            .attributes
            .get(NAMESPACE)
            .into_iter()
            .flat_map(|keys| keys.keys())
            .filter(|key| {
                key.split_once('.')
                    .is_some_and(|(plugin, _)| !active.iter().any(|active| active.id == plugin))
            })
            .cloned()
            .collect();
        for key in stale {
            self.clear(session, &key).await;
        }
    }

    fn queue(self: &Arc<Self>, job: Job, tasks: &mut JoinSet<()>) {
        let slot = (job.session.id.clone(), job.stored_key());
        {
            let mut state = self.state();
            if let Some(queued) = state.runs.get_mut(&slot) {
                *queued = Some(job);
                tracing::info!(
                    event = "plugins.queued",
                    subsystem = "plugins",
                    outcome = "queued",
                    session = %slot.0,
                    "a plugin's badge run waits for the run before it"
                );
                return;
            }
            state.runs.insert(slot.clone(), None);
        }
        let runner = Arc::clone(self);
        tasks.spawn(async move { runner.drive(slot, job).await });
    }

    async fn drive(self: Arc<Self>, slot: (String, String), first: Job) {
        let mut job = first;
        loop {
            self.run_one(&job).await;
            let next = {
                let mut state = self.state();
                let next = state.runs.get_mut(&slot).and_then(Option::take);
                if next.is_none() {
                    state.runs.remove(&slot);
                }
                next
            };
            match next {
                Some(next) => job = next,
                None => return,
            }
        }
    }

    async fn run_one(&self, job: &Job) {
        let Ok(_permit) = self.slots.acquire().await else {
            return;
        };
        if self.stop.is_cancelled() {
            return;
        }
        if !self.still_enabled(job).await {
            skipped(job);
            return;
        }
        let outcome = self.execute(job).await;
        if self.stop.is_cancelled() {
            return;
        }
        if !self.still_enabled(job).await {
            skipped(job);
            return;
        }
        let session = SessionId(job.session.id.clone());
        let key = job.stored_key();
        let written = match &outcome {
            Ok(Some(text)) => {
                self.badges
                    .set(AppId::MINICODE, &session, command_id(), &key, text)
                    .await
            }
            Ok(None) | Err(_) => {
                self.badges
                    .clear(AppId::MINICODE, &session, command_id(), &key)
                    .await
            }
        };
        if let Err(error) = &written {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "plugins.badge",
                subsystem = "plugins",
                outcome = "error",
                session = %session,
                "a plugin badge can't be written"
            );
        }
        let result = match (outcome, written) {
            (Err(message), _) => Err(message),
            (Ok(_), Err(error)) => Err(format!("the session refused badge {key}: {error}")),
            (Ok(_), Ok(_)) => Ok(()),
        };
        let mut state = self.state();
        match result {
            Ok(()) => {
                if state
                    .errors
                    .get(&job.plugin)
                    .is_some_and(|error| error.badge_key == job.key)
                {
                    state.errors.remove(&job.plugin);
                }
            }
            Err(message) => {
                tracing::warn!(
                    event = "plugins.run",
                    subsystem = "plugins",
                    outcome = "error",
                    session = %session,
                    "a plugin's badge command failed"
                );
                state.errors.insert(
                    job.plugin.clone(),
                    PluginRunError {
                        at: self.clock.now_ms(),
                        badge_key: job.key.clone(),
                        message,
                    },
                );
            }
        }
    }

    async fn execute(&self, job: &Job) -> Result<Option<String>, String> {
        testing::require_contained(&job.root).map_err(|error| error.to_string())?;
        let stored = self
            .settings
            .snapshot()
            .await
            .map_err(|error| format!("the plugin's settings can't be read: {error}"))?
            .plugins_settings;
        let settings = with_stored(job.settings.clone(), stored.get(&job.plugin));
        let place = self.environment.place().await;
        run_badge_command(
            place,
            &job.root,
            &job.plugin,
            &job.command,
            stdin_line(job.event, &job.session, &job.key, &settings),
            self.stop.child_token(),
        )
        .await
    }

    async fn still_enabled(&self, job: &Job) -> bool {
        let enabled = match self.enabled().await {
            Ok(enabled) => enabled,
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "plugins.settings",
                    subsystem = "plugins",
                    outcome = "error",
                    "plugins.enabled can't be read, so a run's result is dropped"
                );
                return false;
            }
        };
        let (root, name) = (job.root.clone(), job.plugin.clone());
        let Ok(found) =
            tokio::task::spawn_blocking(move || discovery::read_plugin(&root, &name)).await
        else {
            return false;
        };
        found.manifest.is_ok()
            && found.digest == job.digest
            && enabled.contains(&EnabledPlugin {
                id: job.plugin.clone(),
                digest: job.digest.clone(),
            })
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use minicode_kernel::EnvMap;

    use super::*;

    fn script(dir: &Path, name: &str, body: &str) {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn place() -> CommandPlace {
        CommandPlace {
            env: EnvMap::default(),
            guard: None,
            user_umask: 0o022,
        }
    }

    fn session() -> SessionContext {
        SessionContext {
            id: "s1".to_owned(),
            title: "Title".to_owned(),
            harness: "claude".to_owned(),
            provider_session_id: None,
            cwd: "/tmp".to_owned(),
            project_id: "p1".to_owned(),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_command_over_the_deadline_is_cancelled_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        script(dir.path(), "spin.sh", "while :; do :; done");
        let failure = run_badge_command(
            place(),
            dir.path(),
            "spin",
            &["./spin.sh".to_owned()],
            stdin_line(TurnEvent::Started, &session(), "k", &[]),
            CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(failure.contains("10 s deadline"), "{failure}");
    }

    #[test]
    fn the_stdin_line_names_the_event_the_session_and_the_badge() {
        let line = stdin_line(TurnEvent::Settled, &session(), "changes", &[]);
        let text = String::from_utf8(line).unwrap();
        assert!(text.ends_with('\n'));
        let value: serde_json::Value = serde_json::from_str(text.trim_end()).unwrap();
        assert_eq!(
            value,
            json!({ "event": "turn_settled", "session": { "id": "s1", "title": "Title",
                "harness": "claude", "providerSessionId": null, "cwd": "/tmp",
                "projectId": "p1" }, "badge": { "key": "changes" }, "settings": {} })
        );
    }

    #[test]
    fn a_relative_program_with_a_folder_runs_from_the_plugin_root() {
        let root = Path::new("/plugins/git");
        assert_eq!(program_path(root, "./a.sh"), root.join("./a.sh"));
        assert_eq!(program_path(root, "bin/a"), root.join("bin/a"));
        assert_eq!(program_path(root, "node"), PathBuf::from("node"));
        assert_eq!(
            program_path(root, "/usr/bin/env"),
            PathBuf::from("/usr/bin/env")
        );
    }
}
