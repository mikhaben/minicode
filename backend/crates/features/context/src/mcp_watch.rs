use minicode_kernel::LogCause;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::HarnessId;
use minicode_protocol::context::{McpConnection, McpHealth, McpHealthState, McpServer, McpServers};
use minicode_protocol::settings::SettingKey;
use minicode_runtime::TopicItem;
use minicode_runtime::settings::SettingsService;

use super::mcp::McpService;

const HEALTH_EVERY: Duration = Duration::from_secs(15 * 60);

#[derive(Clone)]
pub(crate) struct McpWatches {
    inner: Arc<Inner>,
}

struct Inner {
    mcp: McpService,
    settings: SettingsService,
    folders: tokio::sync::Mutex<Folders>,
    asked: Notify,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    stop: CancellationToken,
}

#[derive(Default)]
struct Folders {
    watches: HashMap<PathBuf, Watch>,
    probes: Probes,
    reading: bool,
}

struct Watch {
    sender: watch::Sender<TopicItem>,
    revision: u64,
    state: State,
    wake: Arc<Notify>,
    watching: bool,
}

#[derive(Default)]
struct State {
    servers: Vec<McpConnection>,
    health: Option<Health>,
    attempt: Option<Attempt>,
}

struct Health {
    provider: HarnessId,
    statuses: Vec<(String, McpHealth)>,
    checked_at: i64,
}

struct Attempt {
    at: Instant,
    servers: Vec<McpConnection>,
    error: Option<String>,
}

#[derive(Default)]
struct Probes {
    waiting: VecDeque<PathBuf>,
    running: Option<(PathBuf, bool)>,
}

impl Probes {
    fn ask(&mut self, folder: &Path, forced: bool) {
        if let Some((running, again)) = &mut self.running
            && running == folder
        {
            *again |= forced;
            return;
        }
        let waiting = self.waiting.iter().position(|waiting| waiting == folder);
        match (waiting, forced) {
            (Some(_), false) => {}
            (Some(at), true) => {
                if let Some(folder) = self.waiting.remove(at) {
                    self.waiting.push_front(folder);
                }
            }
            (None, false) => self.waiting.push_back(folder.to_owned()),
            (None, true) => self.waiting.push_front(folder.to_owned()),
        }
    }

    fn start(&mut self) -> Option<PathBuf> {
        let next = self.waiting.pop_front()?;
        self.running = Some((next.clone(), false));
        Some(next)
    }

    fn finish(&mut self) {
        if let Some((folder, true)) = self.running.take() {
            self.waiting.push_front(folder);
        }
    }

    fn pending(&self, folder: &Path) -> bool {
        self.running
            .as_ref()
            .is_some_and(|(running, _)| running == folder)
            || self.waiting.iter().any(|waiting| waiting == folder)
    }
}

impl State {
    fn stale(&self) -> bool {
        self.attempt.as_ref().is_none_or(|attempt| {
            attempt.servers != self.servers || attempt.at.elapsed() >= HEALTH_EVERY
        })
    }
}

impl Watch {
    fn new(servers: Vec<McpConnection>) -> Result<Watch, BackendError> {
        let state = State {
            servers,
            ..State::default()
        };
        Ok(Watch {
            sender: watch::Sender::new(item(&state, 1)?),
            revision: 1,
            state,
            wake: Arc::default(),
            watching: false,
        })
    }

    fn publish(&mut self) {
        self.revision += 1;
        match item(&self.state, self.revision) {
            Ok(item) => {
                self.sender.send_replace(item);
            }
            Err(error) => tracing::warn!(
                error_kind = %error.cause(),
                event = "context.mcp_watch",
                subsystem = "context",
                outcome = "error",
                "the MCP servers can't be encoded: {error}"
            ),
        }
    }
}

impl McpWatches {
    pub(crate) fn new(mcp: McpService, settings: SettingsService) -> McpWatches {
        McpWatches {
            inner: Arc::new(Inner {
                mcp,
                settings,
                folders: tokio::sync::Mutex::default(),
                asked: Notify::new(),
                tasks: Mutex::default(),
                stop: CancellationToken::new(),
            }),
        }
    }

    pub(crate) async fn subscribe(
        &self,
        cwd: &str,
    ) -> Result<watch::Receiver<TopicItem>, BackendError> {
        let folder = self.inner.mcp.folder(cwd)?;
        let servers = self.inner.mcp.discover(cwd).await?;
        let mut folders = self.inner.folders.lock().await;
        let watch = match folders.watches.entry(folder.clone()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => entry.insert(Watch::new(servers.clone())?),
        };
        if watch.state.servers != servers {
            watch.state.servers = servers;
            watch.publish();
            if watch.watching {
                watch.wake.notify_one();
            }
        }
        let receiver = watch.sender.subscribe();
        if !watch.watching && !self.inner.stop.is_cancelled() {
            watch.watching = true;
            let (sender, wake) = (watch.sender.clone(), Arc::clone(&watch.wake));
            self.spawn(self.clone().follow(folder, sender, wake));
        }
        Ok(receiver)
    }

    pub(crate) async fn warm(&self, cwd: &Path) {
        let Ok(folder) = self.inner.mcp.folder(&cwd.to_string_lossy()) else {
            return;
        };
        let mut folders = self.inner.folders.lock().await;
        if let Entry::Vacant(entry) = folders.watches.entry(folder.clone()) {
            match Watch::new(Vec::new()) {
                Ok(watch) => {
                    entry.insert(watch);
                }
                Err(_) => return,
            }
        }
        self.ask(&mut folders, &folder, false);
    }

    pub(crate) async fn refresh(&self, cwd: &str) -> Result<(), BackendError> {
        let folder = self.inner.mcp.folder(cwd)?;
        let mut folders = self.inner.folders.lock().await;
        if let Entry::Vacant(entry) = folders.watches.entry(folder.clone()) {
            entry.insert(Watch::new(Vec::new())?);
        }
        self.ask(&mut folders, &folder, true);
        Ok(())
    }

    pub(crate) async fn stop(&self) {
        self.inner.stop.cancel();
        let tasks = std::mem::take(
            &mut *self
                .inner
                .tasks
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for task in tasks {
            let _ = task.await;
        }
    }

    fn ask(&self, folders: &mut Folders, folder: &Path, forced: bool) {
        let stale = folders
            .watches
            .get(folder)
            .is_some_and(|watch| watch.state.stale());
        if !(forced || stale) || self.inner.stop.is_cancelled() {
            return;
        }
        folders.probes.ask(folder, forced);
        self.inner.asked.notify_one();
        if !folders.reading {
            folders.reading = true;
            self.spawn(self.clone().read());
        }
    }

    fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        let task = tokio::spawn(task);
        let mut tasks = self
            .inner
            .tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        tasks.retain(|task| !task.is_finished());
        tasks.push(task);
    }

    async fn read(self) {
        loop {
            let next = self.inner.folders.lock().await.probes.start();
            let Some(folder) = next else {
                tokio::select! {
                    () = self.inner.asked.notified() => continue,
                    () = self.inner.stop.cancelled() => return,
                }
            };
            self.check(&folder).await;
            let mut folders = self.inner.folders.lock().await;
            folders.probes.finish();
            if let Some(watch) = folders.watches.get(&folder) {
                watch.wake.notify_one();
            }
        }
    }

    async fn follow(self, folder: PathBuf, sender: watch::Sender<TopicItem>, wake: Arc<Notify>) {
        let mut settings = self.inner.settings.changes();
        let mut settings_open = true;
        loop {
            let deadline = {
                let mut folders = self.inner.folders.lock().await;
                self.ask(&mut folders, &folder, false);
                next_check(&folders, &folder)
            };
            loop {
                tokio::select! {
                    () = until(deadline) => break,
                    () = wake.notified() => break,
                    changed = settings.recv(), if settings_open => match changed {
                        Ok(SettingKey::ProvidersDataFolders) | Err(RecvError::Lagged(_)) => break,
                        Ok(_) => {}
                        Err(RecvError::Closed) => settings_open = false,
                    },
                    () = sender.closed() => {
                        if self.unwatched(&folder, &sender).await {
                            return;
                        }
                    }
                    () = self.inner.stop.cancelled() => return,
                }
            }
            self.rediscover(&folder).await;
        }
    }

    async fn rediscover(&self, folder: &Path) {
        match self.inner.mcp.discover(&folder.to_string_lossy()).await {
            Ok(servers) => {
                self.update(folder, |state| {
                    let changed = state.servers != servers;
                    state.servers = servers;
                    changed
                })
                .await;
            }
            Err(error) => tracing::warn!(
                error_kind = %error.cause(),
                event = "context.mcp_watch",
                subsystem = "context",
                outcome = "error",
                "MCP discovery failed: {error}"
            ),
        }
    }

    async fn check(&self, folder: &Path) {
        self.rediscover(folder).await;
        let servers = {
            let folders = self.inner.folders.lock().await;
            match folders.watches.get(folder) {
                Some(watch) => watch.state.servers.clone(),
                None => return,
            }
        };
        let listed = self
            .inner
            .mcp
            .list(&folder.to_string_lossy(), &self.inner.stop.child_token())
            .await;
        let at = Instant::now();
        self.update(folder, |state| {
            let error = match listed {
                Ok((provider, output)) => {
                    state.health = Some(Health {
                        provider,
                        statuses: statuses(&output),
                        checked_at: minicode_kernel::now_ms(),
                    });
                    None
                }
                Err(error) => Some(error.message),
            };
            state.attempt = Some(Attempt { at, servers, error });
            true
        })
        .await;
    }

    async fn update(&self, folder: &Path, change: impl FnOnce(&mut State) -> bool) {
        let mut folders = self.inner.folders.lock().await;
        let Some(watch) = folders.watches.get_mut(folder) else {
            return;
        };
        if change(&mut watch.state) {
            watch.publish();
        }
    }

    async fn unwatched(&self, folder: &Path, sender: &watch::Sender<TopicItem>) -> bool {
        let mut folders = self.inner.folders.lock().await;
        if sender.receiver_count() > 0 {
            return false;
        }
        if let Some(watch) = folders.watches.get_mut(folder) {
            watch.watching = false;
        }
        true
    }
}

fn next_check(folders: &Folders, folder: &Path) -> Option<Instant> {
    if folders.probes.pending(folder) {
        return None;
    }
    let last = folders
        .watches
        .get(folder)
        .and_then(|watch| watch.state.attempt.as_ref())
        .map_or_else(Instant::now, |attempt| attempt.at);
    Some(last + HEALTH_EVERY)
}

async fn until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

fn item(state: &State, revision: u64) -> Result<TopicItem, BackendError> {
    let servers = McpServers {
        servers: merged(state),
        checked_at: state.health.as_ref().map(|health| health.checked_at),
        health_error: state
            .attempt
            .as_ref()
            .and_then(|attempt| attempt.error.clone()),
    };
    let data = serde_json::to_value(servers).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot encode the MCP servers: {error}"),
        )
    })?;
    Ok(TopicItem {
        data: data.into(),
        cursor: revision.to_string(),
    })
}

fn merged(state: &State) -> Vec<McpServer> {
    let health = state.health.as_ref();
    let status = |server: &McpConnection| {
        let health = health.filter(|health| health.provider == server.provider)?;
        health
            .statuses
            .iter()
            .find(|(name, _)| *name == server.name)
            .map(|(_, status)| status.clone())
    };
    let mut servers: Vec<McpServer> = state
        .servers
        .iter()
        .map(|connection| McpServer {
            connection: connection.clone(),
            health: status(connection),
        })
        .collect();
    if let Some(health) = health {
        for (name, status) in &health.statuses {
            let configured = state
                .servers
                .iter()
                .any(|server| server.provider == health.provider && server.name == *name);
            if !configured {
                servers.push(McpServer {
                    connection: McpConnection {
                        provider: health.provider,
                        name: name.clone(),
                        scope: "local".to_owned(),
                        config_path: String::new(),
                        transport: String::new(),
                        enabled: true,
                    },
                    health: Some(status.clone()),
                });
            }
        }
    }
    servers
}

fn statuses(output: &str) -> Vec<(String, McpHealth)> {
    let mut statuses: Vec<(String, McpHealth)> = Vec::new();
    for line in output.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let Some((name, detail)) = listed(line) else {
            continue;
        };
        let (head, reason) = detail
            .split_once(" — ")
            .map_or((detail, None), |(head, reason)| (head, Some(reason)));
        let status = last_part(head);
        let health = McpHealth {
            state: health_state(status),
            status: reason.map_or_else(
                || status.to_owned(),
                |reason| format!("{status} — {reason}"),
            ),
        };
        match statuses.iter_mut().find(|(known, _)| known == name) {
            Some(known) => known.1 = health,
            None => statuses.push((name.to_owned(), health)),
        }
    }
    statuses
}

fn listed(line: &str) -> Option<(&str, &str)> {
    let (name, rest) = line.split_once(':')?;
    let named = !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-');
    if !named {
        return None;
    }
    let detail = rest.trim_start_matches(js_space);
    if detail.len() == rest.len() {
        return None;
    }
    let detail = if detail.is_empty() {
        let last = rest.chars().last()?;
        if rest.chars().count() < 2 {
            return None;
        }
        &rest[rest.len() - last.len_utf8()..]
    } else {
        detail
    };
    let terminator = detail.contains(['\n', '\r', '\u{2028}', '\u{2029}']);
    (!terminator).then_some((name, detail))
}

fn last_part(detail: &str) -> &str {
    let mut rest = detail;
    while let Some(at) = rest.find(" - ") {
        rest = &rest[at + " - ".len()..];
    }
    rest
}

fn health_state(status: &str) -> McpHealthState {
    let status = status.to_lowercase();
    if status.contains("auth") || sign_in(&status) {
        McpHealthState::NeedsAuth
    } else if status.contains("pending approval") {
        McpHealthState::Pending
    } else if status.contains("disabled") {
        McpHealthState::Disabled
    } else if status.contains("not configured") {
        McpHealthState::NotConfigured
    } else if status.contains("fail") || status.contains("error") {
        McpHealthState::Failed
    } else if status.contains("connected") {
        McpHealthState::Connected
    } else {
        McpHealthState::Unknown
    }
}

fn sign_in(status: &str) -> bool {
    status.match_indices("sign").any(|(at, sign)| {
        let after = &status[at + sign.len()..];
        after.starts_with("in")
            || after
                .chars()
                .next()
                .filter(|c| !matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
                .is_some_and(|c| after[c.len_utf8()..].starts_with("in"))
    })
}

fn js_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_status_claude_prints_has_its_state_and_full_text() {
        let printed = [
            (
                "fine",
                "npx fine-server - ✔ Connected",
                McpHealthState::Connected,
                "✔ Connected",
            ),
            (
                "oauth",
                "https://oauth.invalid/mcp (HTTP) - ! Needs authentication",
                McpHealthState::NeedsAuth,
                "! Needs authentication",
            ),
            (
                "toolless",
                "npx toolless - ! Connected · tools fetch failed — tools/list - timed out",
                McpHealthState::Failed,
                "! Connected · tools fetch failed — tools/list - timed out",
            ),
            (
                "setup",
                "npx setup - - Not configured",
                McpHealthState::NotConfigured,
                "- Not configured",
            ),
            (
                "voice",
                "http://127.0.0.1:9/mcp (HTTP) - ✘ Failed to connect — HTTP 404: Not Found",
                McpHealthState::Failed,
                "✘ Failed to connect — HTTP 404: Not Found",
            ),
            (
                "unapproved",
                "http://127.0.0.1:9/mcp (HTTP) - ✘ Failed to connect — Not approved for this project - approve it via /mcp first",
                McpHealthState::Failed,
                "✘ Failed to connect — Not approved for this project - approve it via /mcp first",
            ),
            (
                "broken",
                "npx broken - ✘ Connection error",
                McpHealthState::Failed,
                "✘ Connection error",
            ),
            (
                "waiting",
                "npx waiting - ⏸ Pending approval (run `claude` to approve)",
                McpHealthState::Pending,
                "⏸ Pending approval (run `claude` to approve)",
            ),
            (
                "off",
                "npx off - ⊘ Disabled for this project (re-enable via /mcp)",
                McpHealthState::Disabled,
                "⊘ Disabled for this project (re-enable via /mcp)",
            ),
            (
                "older",
                "npx older - ✓ Connected",
                McpHealthState::Connected,
                "✓ Connected",
            ),
            (
                "olderauth",
                "https://older.invalid/mcp (HTTP) - ⚠ Needs authentication",
                McpHealthState::NeedsAuth,
                "⚠ Needs authentication",
            ),
            (
                "olderfail",
                "npx olderfail - ✗ Failed to connect",
                McpHealthState::Failed,
                "✗ Failed to connect",
            ),
            (
                "dashed",
                "npx dashed-server - --stdio - ✔ Connected",
                McpHealthState::Connected,
                "✔ Connected",
            ),
            (
                "socket",
                "WebSocket server (open Claude /mcp for status)",
                McpHealthState::Unknown,
                "WebSocket server (open Claude /mcp for status)",
            ),
        ];
        let lines: Vec<String> = printed
            .iter()
            .map(|(name, detail, _, _)| format!("{name}: {detail}"))
            .collect();
        let output = format!("Checking MCP server health…\n\n{}\n", lines.join("\n"));
        let actual: Vec<(String, McpHealthState, String)> = statuses(&output)
            .into_iter()
            .map(|(name, health)| (name, health.state, health.status))
            .collect();
        let expected: Vec<(String, McpHealthState, String)> = printed
            .iter()
            .map(|(name, _, state, status)| ((*name).to_owned(), *state, (*status).to_owned()))
            .collect();
        assert_eq!(actual, expected);
    }
}
