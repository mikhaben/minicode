use std::collections::{BTreeMap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::WORK_TERMINAL;
use super::ledger::{Ledger, Registration};
use super::output::{Answers, Output, Phase, TerminalInput, not_running};
use super::shell::{self, TEST_SHELL_ENV};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{EnvMap, GuardConfig, LimitExceeded, testing};
use minicode_platform::fs::paths::{canonical_path, expand_home};
use minicode_platform::passwd_entry;
use minicode_platform::process::binaries::is_executable;
use minicode_platform::process::{CommandSpec, SupervisedTty, group_args, spawn_on_tty};
use minicode_platform::pty::{
    self, PtyError, PtyEvents, PtyHandle, PtyPair, PtySize, ResizeOutcome,
};
use minicode_protocol::AppId;
use minicode_protocol::terminals::{
    TerminalCreateParams, TerminalCreated, TerminalExit, TerminalKillReason, TerminalKilled,
    TerminalList, TerminalStatus, TerminalSummary,
};
use minicode_runtime::paths::{PathLifecycle, Reservation, TerminalsInPath};
use minicode_runtime::{TopicItem, TopicStream, WorkFence, WorkLease};

pub(crate) const EXITED_TERMINALS: usize = 128;

pub(crate) const MAX_RUNNING_TERMINALS: usize = 32;

pub(crate) const MAX_SIDE: u32 = 65535;

const MIN_SIDE: u16 = 2;

const EXIT_DRAIN: Duration = Duration::from_millis(200);

const BEFORE_SPAWN: &str = "terminals.create.before_spawn";

const AFTER_SPAWN: &str = "terminals.create.after_spawn";

const BEFORE_RELEASE: &str = "terminals.exit.before_release";

pub struct TerminalDeps {
    pub guard: GuardConfig,
    pub home: PathBuf,
    pub login: Arc<minicode_platform::process::LoginEnvironment>,
    pub lifecycle: Arc<PathLifecycle>,
    pub fence: WorkFence,
}

#[derive(Clone)]
pub struct TerminalManager {
    inner: Arc<Inner>,
}

struct Inner {
    deps: TerminalDeps,
    registry: Mutex<Registry>,
    list: watch::Sender<TopicItem>,
    creating: watch::Sender<usize>,
    closing: CancellationToken,
}

#[derive(Default)]
struct Registry {
    lists: BTreeMap<AppId, watch::Sender<TopicItem>>,
    terminals: Vec<Arc<Terminal>>,
    exited: VecDeque<String>,
    revision: u64,
    supervisors: Vec<JoinHandle<()>>,
    closed: bool,
}

struct Terminal {
    app: Option<AppId>,
    id: String,
    cwd: PathBuf,
    shell: PathBuf,
    output: Arc<Output>,
    pty: PtyHandle,
    ledger: Arc<Mutex<Ledger>>,
    guard_group: u32,
    kill: CancellationToken,
    discard: AtomicBool,
}

impl TerminalManager {
    pub fn new(deps: TerminalDeps) -> TerminalManager {
        TerminalManager {
            inner: Arc::new(Inner {
                deps,
                registry: Mutex::new(Registry::default()),
                list: watch::Sender::new(list_item(0, Vec::new())),
                creating: watch::Sender::new(0),
                closing: CancellationToken::new(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Registry> {
        self.inner
            .registry
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn check_open(&self) -> Result<(), BackendError> {
        if self.inner.closing.is_cancelled() {
            return Err(stopping());
        }
        Ok(())
    }

    pub(crate) async fn create(
        &self,
        params: TerminalCreateParams,
    ) -> Result<TerminalCreated, BackendError> {
        let (cols, rows) = dimensions(params.cols, params.rows)?;
        let _creating = self.begin_create()?;
        let fence = self.inner.deps.fence.clone();
        let terminal_id = uuid::Uuid::new_v4().to_string();
        let lease = fence.admit(WORK_TERMINAL, &terminal_id).await?;
        let (cwd, reservation) = self.place(&params.cwd)?;
        let shell = self.resolve_shell(params.shell.as_deref()).await?;
        let path = self
            .inner
            .deps
            .login
            .get_cancellable(&self.inner.closing)
            .await
            .map_err(|_| stopping())?
            .0
            .get(OsStr::new("PATH"))
            .cloned();
        let env = shell::shell_env(
            self.inner.deps.login.inherited(),
            params.env.as_ref(),
            path.as_deref(),
            &self.inner.deps.home,
            &cwd,
        );
        if testing::pause_armed(BEFORE_SPAWN) {
            let _ = tokio::task::spawn_blocking(|| testing::pause(BEFORE_SPAWN)).await;
        }
        self.check_open()?;
        let (terminal, tty, closed) =
            self.spawn(&terminal_id, &cwd, &shell, (cols, rows), env, params.app)?;
        if testing::pause_armed(AFTER_SPAWN) {
            let _ = tokio::task::spawn_blocking(|| testing::pause(AFTER_SPAWN)).await;
        }
        self.register(terminal, tty, closed, lease);
        drop(reservation);
        Ok(TerminalCreated { terminal_id })
    }

    fn begin_create(&self) -> Result<Creating, BackendError> {
        let registry = self.lock();
        if registry.closed {
            return Err(stopping());
        }
        let running = registry
            .terminals
            .iter()
            .filter(|terminal| !matches!(terminal.output.phase(), Phase::Exited(_)))
            .count();
        let asked = running + *self.inner.creating.borrow() + 1;
        if asked > MAX_RUNNING_TERMINALS {
            return Err(BackendError::limit(
                LimitExceeded {
                    name: "terminals_running",
                    limit: MAX_RUNNING_TERMINALS as u64,
                    actual: asked as u64,
                },
                "too many terminals are running:",
            ));
        }
        self.inner.creating.send_modify(|creating| *creating += 1);
        Ok(Creating {
            inner: Arc::clone(&self.inner),
        })
    }

    fn place(&self, requested: &str) -> Result<(PathBuf, Reservation), BackendError> {
        let home = &self.inner.deps.home;
        let input = expand_home(requested, home);
        let input = std::path::absolute(&input).unwrap_or(input);
        let cwd = match std::fs::metadata(&input) {
            Ok(metadata) if metadata.is_dir() => std::fs::canonicalize(&input),
            _ => std::fs::canonicalize(home),
        }
        .or_else(|_| std::fs::canonicalize(home))
        .map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot open the home folder {}: {error}", home.display()),
            )
        })?;
        let reservation = self.inner.deps.lifecycle.reserve_spawn(&cwd)?;
        Ok((cwd, reservation))
    }

    async fn resolve_shell(&self, requested: Option<&str>) -> Result<PathBuf, BackendError> {
        let deps = &self.inner.deps;
        let requested = requested.filter(|shell| !shell.is_empty());
        if deps.login.test_mode() {
            let named = requested.map(PathBuf::from).or_else(|| {
                deps.login
                    .inherited()
                    .0
                    .get(OsStr::new(TEST_SHELL_ENV))
                    .map(PathBuf::from)
            });
            return test_shell(named);
        }
        if let Some(shell) = requested {
            let shell = PathBuf::from(shell);
            if !is_executable(&shell) {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    format!(
                        "the terminal's shell {} is not an executable file",
                        shell.display()
                    ),
                ));
            }
            return Ok(shell);
        }
        let account = tokio::task::spawn_blocking(passwd_entry)
            .await
            .ok()
            .and_then(|entry| entry.shell);
        let env_shell = deps.login.inherited().0.get(OsStr::new("SHELL"));
        shell::default_shell(env_shell.map(OsString::as_os_str), account.clone()).ok_or_else(|| {
            BackendError::new(
                ErrorCode::Unavailable,
                format!(
                    "no usable shell for the terminal: $SHELL {}, the account's {}, /bin/zsh, \
                     /bin/bash and /bin/sh are each missing, not executable or a nologin shell",
                    env_shell.map_or("unset".into(), |shell| shell.to_string_lossy()),
                    account
                        .as_deref()
                        .map_or("none".into(), Path::to_string_lossy),
                ),
            )
        })
    }

    fn spawn(
        &self,
        terminal_id: &str,
        cwd: &Path,
        shell: &Path,
        (cols, rows): (u16, u16),
        env: EnvMap,
        app: Option<AppId>,
    ) -> Result<(Arc<Terminal>, SupervisedTty, oneshot::Receiver<()>), BackendError> {
        let PtyPair { master, slave } = pty::open(PtySize { cols, rows }).map_err(pty_failed)?;
        let output = Output::new(cols, rows);
        let (closed_tx, closed_rx) = oneshot::channel();
        let events = PtyEvents {
            output: Box::new({
                let output = Arc::clone(&output);
                move |batch: &[u8]| output.push(batch)
            }),
            closed: Box::new(move |_| {
                let _ = closed_tx.send(());
            }),
        };
        let name: String = terminal_id.chars().take(8).collect();
        let pty = master.start(&name, events).map_err(pty_failed)?;
        let tty = slave.open_fd().map_err(pty_failed)?;
        let spec = CommandSpec {
            program: shell.to_owned(),
            args: shell::login_args(shell),
            cwd: cwd.to_owned(),
            env,
        };
        let tty = spawn_on_tty(spec, &self.inner.deps.guard, tty).map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("cannot start the terminal's shell: {error}"),
            )
        })?;
        drop(slave);
        let terminal = Arc::new(Terminal {
            app,
            id: terminal_id.to_owned(),
            cwd: cwd.to_owned(),
            shell: shell.to_owned(),
            output,
            pty,
            ledger: Arc::default(),
            guard_group: tty.identity().pgid,
            kill: CancellationToken::new(),
            discard: AtomicBool::new(false),
        });
        Ok((terminal, tty, closed_rx))
    }

    fn register(
        &self,
        terminal: Arc<Terminal>,
        tty: SupervisedTty,
        closed: oneshot::Receiver<()>,
        lease: WorkLease,
    ) {
        let mut registry = self.lock();
        registry.terminals.push(Arc::clone(&terminal));
        registry
            .supervisors
            .retain(|supervisor| !supervisor.is_finished());
        let supervisor = tokio::spawn(supervise(self.clone(), terminal, tty, closed, lease));
        registry.supervisors.push(supervisor);
        self.publish(&mut registry);
    }

    fn exited(&self, terminal: &Arc<Terminal>) {
        let mut registry = self.lock();
        if terminal.discard.load(Ordering::Acquire) {
            registry
                .terminals
                .retain(|listed| !Arc::ptr_eq(listed, terminal));
        } else {
            for dropped in retain_exited(&mut registry.exited, terminal.id.clone()) {
                tracing::warn!(
                    event = "terminals.exited_dropped",
                    subsystem = "terminals",
                    "exited_terminals={EXITED_TERMINALS} reached; dropping the earliest exited terminal {dropped}"
                );
                registry.terminals.retain(|listed| listed.id != dropped);
            }
        }
        self.publish(&mut registry);
    }

    pub(crate) async fn resize(
        &self,
        terminal_id: &str,
        cols: u32,
        rows: u32,
    ) -> Result<TerminalSummary, BackendError> {
        let (cols, rows) = dimensions(cols, rows)?;
        let terminal = self
            .lock()
            .terminals
            .iter()
            .find(|terminal| terminal.id == terminal_id)
            .filter(|terminal| terminal.output.phase() == Phase::Running)
            .cloned()
            .ok_or_else(|| not_running(terminal_id))?;
        let outcome = terminal
            .pty
            .resize(PtySize { cols, rows })
            .await
            .map_err(|_| not_running(terminal_id))?
            .map_err(|error| {
                BackendError::new(ErrorCode::Unavailable, error.to_string())
                    .with_reason("terminal_resize_failed")
            })?;
        let mut registry = self.lock();
        if outcome == ResizeOutcome::Applied {
            let applied = terminal.pty.applied_size();
            terminal.output.resize(applied.cols, applied.rows);
        }
        self.publish(&mut registry);
        Ok(summary(&terminal))
    }

    pub(crate) fn kill(&self, terminal_id: &str) -> TerminalKilled {
        let mut registry = self.lock();
        let Some(terminal) = registry
            .terminals
            .iter()
            .find(|terminal| terminal.id == terminal_id)
            .cloned()
        else {
            return TerminalKilled {
                reason: Some(TerminalKillReason::UnknownTerminal),
            };
        };
        terminal.discard.store(true, Ordering::Release);
        match terminal.output.phase() {
            Phase::Exited(_) => {
                registry
                    .terminals
                    .retain(|listed| !Arc::ptr_eq(listed, &terminal));
                registry.exited.retain(|id| *id != terminal.id);
                self.publish(&mut registry);
                TerminalKilled { reason: None }
            }
            Phase::Stopping => TerminalKilled {
                reason: Some(TerminalKillReason::AlreadyStopping),
            },
            Phase::Running => {
                if terminal.output.stop() {
                    terminal.kill.cancel();
                }
                TerminalKilled { reason: None }
            }
        }
    }

    pub(crate) async fn status(&self, terminal_id: &str) -> TerminalStatus {
        let terminal = self.find(terminal_id);
        let Some(terminal) =
            terminal.filter(|terminal| !matches!(terminal.output.phase(), Phase::Exited(_)))
        else {
            return TerminalStatus {
                running: false,
                foreground_process: None,
            };
        };
        let foreground = match terminal.pty.foreground_pgid() {
            Some(group) if group != terminal.guard_group => self.command_line(group).await,
            _ => None,
        };
        TerminalStatus {
            running: true,
            foreground_process: foreground.as_deref().and_then(shell::foreground_label),
        }
    }

    async fn command_line(&self, group: u32) -> Option<String> {
        let args = tokio::task::spawn_blocking(move || group_args(group))
            .await
            .ok()??;
        let line = args
            .iter()
            .map(|arg| arg.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ");
        let line = line.trim();
        (!line.is_empty()).then(|| line.to_owned())
    }

    fn find(&self, terminal_id: &str) -> Option<Arc<Terminal>> {
        self.lock()
            .terminals
            .iter()
            .find(|terminal| terminal.id == terminal_id)
            .cloned()
    }

    pub(crate) fn list(&self, app: Option<AppId>) -> watch::Receiver<TopicItem> {
        let Some(app) = app else {
            return self.inner.list.subscribe();
        };
        let mut registry = self.lock();
        let terminals = registry
            .terminals
            .iter()
            .filter(|terminal| terminal.app == Some(app))
            .map(|terminal| summary(terminal))
            .collect();
        let first = list_item(registry.revision, terminals);
        registry
            .lists
            .entry(app)
            .or_insert_with(|| watch::Sender::new(first))
            .subscribe()
    }

    pub(crate) fn authorize(&self, id: &str, app: Option<AppId>) -> Result<(), BackendError> {
        if let Some(app) = app
            && !self
                .find(id)
                .is_some_and(|terminal| terminal.app == Some(app))
        {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("no terminal {id}"),
            ));
        }
        Ok(())
    }

    pub(crate) fn open(
        &self,
        terminal_id: &str,
        cursor: Option<&str>,
        input_stream: Option<&str>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let terminal = self.find(terminal_id).ok_or_else(|| {
            BackendError::new(ErrorCode::NotFound, format!("no terminal {terminal_id}"))
        })?;
        let (stream, input_state) = match input_stream {
            Some(id) => {
                let (registration, state) = Registration::open(&terminal.ledger, id)?;
                (Some(registration), Some(state))
            }
            None => (None, None),
        };
        let answers = Arc::new(Answers::default());
        let input = Arc::new(TerminalInput {
            terminal_id: terminal.id.clone(),
            output: Arc::clone(&terminal.output),
            pty: terminal.pty.clone(),
            stream,
            answers: Arc::clone(&answers),
        });
        let (first, stream) = terminal.output.open(cursor, input, answers, input_state)?;
        Ok((first, Box::new(stream)))
    }

    pub(crate) fn running_in(&self, path: &Path) -> Vec<String> {
        let root = canonical_path(path);
        self.lock()
            .terminals
            .iter()
            .filter(|terminal| !matches!(terminal.output.phase(), Phase::Exited(_)))
            .filter(|terminal| inside(&root, &terminal.cwd))
            .map(|terminal| terminal.id.clone())
            .collect()
    }

    pub(crate) async fn close(&self) {
        self.inner.closing.cancel();
        self.lock().closed = true;
        let mut creating = self.inner.creating.subscribe();
        let _ = creating.wait_for(|creating| *creating == 0).await;
        let supervisors = {
            let mut registry = self.lock();
            for terminal in &registry.terminals {
                terminal.discard.store(true, Ordering::Release);
                if terminal.output.stop() {
                    terminal.kill.cancel();
                }
            }
            std::mem::take(&mut registry.supervisors)
        };
        for supervisor in supervisors {
            let _ = supervisor.await;
        }
    }

    fn publish(&self, registry: &mut Registry) {
        registry.revision += 1;
        for (app, list) in &registry.lists {
            let terminals = registry
                .terminals
                .iter()
                .filter(|terminal| terminal.app == Some(*app))
                .map(|terminal| summary(terminal))
                .collect();
            list.send_replace(list_item(registry.revision, terminals));
        }
        let terminals = registry
            .terminals
            .iter()
            .map(|terminal| summary(terminal.as_ref()))
            .collect();
        self.inner
            .list
            .send_replace(list_item(registry.revision, terminals));
    }
}

impl TerminalsInPath for TerminalManager {
    fn terminals_in_path<'a>(&'a self, path: &'a Path) -> BoxFuture<'a, Vec<String>> {
        async move { self.running_in(path) }.boxed()
    }
}

struct Creating {
    inner: Arc<Inner>,
}

impl Drop for Creating {
    fn drop(&mut self) {
        self.inner
            .creating
            .send_modify(|creating| *creating = creating.saturating_sub(1));
    }
}

async fn supervise(
    manager: TerminalManager,
    terminal: Arc<Terminal>,
    mut tty: SupervisedTty,
    closed: oneshot::Receiver<()>,
    lease: WorkLease,
) {
    let exited = tokio::select! {
        exit = tty.wait() => Some(exit),
        () = terminal.kill.cancelled() => None,
    };
    let exit = match exited {
        Some(exit) => exit,
        None => tty.hang_up().await,
    };
    let _ = tokio::time::timeout(EXIT_DRAIN, closed).await;
    let pty = terminal.pty.clone();
    let _ = tokio::task::spawn_blocking(move || pty.shutdown()).await;
    if testing::pause_armed(BEFORE_RELEASE) {
        let _ = tokio::task::spawn_blocking(|| testing::pause(BEFORE_RELEASE)).await;
    }
    drop(lease);
    terminal.output.exited(TerminalExit {
        code: exit.code,
        signal: exit.signal,
    });
    manager.exited(&terminal);
}

pub(crate) fn dimensions(cols: u32, rows: u32) -> Result<(u16, u16), BackendError> {
    for (name, actual) in [("terminal_cols", cols), ("terminal_rows", rows)] {
        if actual > MAX_SIDE {
            return Err(BackendError::limit(
                LimitExceeded {
                    name,
                    limit: u64::from(MAX_SIDE),
                    actual: u64::from(actual),
                },
                "the terminal size is too large:",
            ));
        }
    }
    let side = |value: u32| u16::try_from(value).unwrap_or(u16::MAX).max(MIN_SIDE);
    Ok((side(cols), side(rows)))
}

fn inside(root: &Path, cwd: &Path) -> bool {
    cwd.starts_with(root)
}

fn retain_exited(exited: &mut VecDeque<String>, id: String) -> Vec<String> {
    exited.push_back(id);
    let excess = exited.len().saturating_sub(EXITED_TERMINALS);
    exited.drain(..excess).collect()
}

fn test_shell(named: Option<PathBuf>) -> Result<PathBuf, BackendError> {
    let refused = || {
        BackendError::new(
            ErrorCode::Unsupported,
            format!(
                "in test mode a terminal's shell must be the Rust fake, named by an absolute \
                 `shell` or by {TEST_SHELL_ENV}"
            ),
        )
        .with_reason("test_shell_required")
    };
    let path = named
        .filter(|path| path.is_absolute())
        .ok_or_else(refused)?;
    let real = std::fs::canonicalize(&path).map_err(|_| refused())?;
    if real.file_name() != Some(OsStr::new("fake-harness")) {
        return Err(refused());
    }
    Ok(path)
}

fn summary(terminal: &Terminal) -> TerminalSummary {
    let (cols, rows) = terminal.output.size();
    TerminalSummary {
        terminal_id: terminal.id.clone(),
        cwd: terminal.cwd.to_string_lossy().into_owned(),
        shell: terminal.shell.to_string_lossy().into_owned(),
        cols,
        rows,
        running: !matches!(terminal.output.phase(), Phase::Exited(_)),
    }
}

fn list_item(revision: u64, terminals: Vec<TerminalSummary>) -> TopicItem {
    TopicItem {
        data: serde_json::to_value(TerminalList { terminals })
            .expect("a terminal list is plain data")
            .into(),
        cursor: revision.to_string(),
    }
}

fn stopping() -> BackendError {
    BackendError::new(
        ErrorCode::Unavailable,
        "terminals are stopping with the daemon",
    )
}

fn pty_failed(error: PtyError) -> BackendError {
    BackendError::new(
        ErrorCode::Unavailable,
        format!("cannot open a terminal: {error}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_at_most_128_exited_terminals_dropping_the_earliest_exit() {
        let ids: Vec<String> = (0..130).map(|n| format!("t{n}")).collect();
        let mut exited = VecDeque::new();
        let order = [1, 0].into_iter().chain(2..129);
        let mut dropped = Vec::new();
        for index in order {
            dropped.extend(retain_exited(&mut exited, ids[index].clone()));
        }
        assert_eq!(dropped, ["t1"]);
        assert_eq!(exited.len(), EXITED_TERMINALS);
        assert_eq!(exited.front().map(String::as_str), Some("t0"));
        assert!(!exited.contains(&ids[129]));
    }

    #[test]
    fn sizes_are_capped_visibly_and_raised_to_two() {
        assert_eq!(dimensions(80, 24).unwrap(), (80, 24));
        assert_eq!(dimensions(0, 1).unwrap(), (2, 2));
        assert_eq!(dimensions(65535, 65535).unwrap(), (65535, 65535));
        let error = dimensions(65536, 24).unwrap_err();
        assert_eq!(error.code, ErrorCode::LimitExceeded);
        assert!(
            error
                .message
                .ends_with("terminal_cols=65535, asked for 65536"),
            "{}",
            error.message
        );
        let limit = error.limit.unwrap();
        assert_eq!(
            (limit.name.as_str(), limit.max, limit.actual),
            ("terminal_cols", 65535, 65536)
        );
        let error = dimensions(80, 70000).unwrap_err();
        assert!(
            error
                .message
                .ends_with("terminal_rows=65535, asked for 70000")
        );
    }

    #[test]
    fn test_mode_runs_only_the_rust_fake() {
        let temp = tempfile::tempdir().unwrap();
        let fake = temp.path().join("fake-harness");
        std::fs::write(&fake, b"").unwrap();
        let link = temp.path().join("fake-shell");
        std::os::unix::fs::symlink(&fake, &link).unwrap();
        assert_eq!(test_shell(Some(link.clone())).unwrap(), link);
        for refused in [
            None,
            Some(PathBuf::from("fake-shell")),
            Some(PathBuf::from("/bin/sh")),
            Some(temp.path().join("missing")),
        ] {
            let error = test_shell(refused).unwrap_err();
            assert_eq!(
                (error.code, error.reason.as_deref()),
                (ErrorCode::Unsupported, Some("test_shell_required"))
            );
        }
    }

    #[test]
    fn terminals_in_a_path_are_found_by_real_path_and_whole_components() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let repo = home.join("repo");
        std::fs::create_dir_all(repo.join("subdir")).unwrap();
        std::fs::create_dir(home.join("repo-other")).unwrap();
        let link = home.join("alias");
        std::os::unix::fs::symlink(&repo, &link).unwrap();
        let root = canonical_path(&link);
        assert!(inside(&root, &repo.join("subdir")));
        assert!(inside(&root, &repo));
        assert!(!inside(&root, &home.join("repo-other")));
        assert!(!inside(&root, &home));
    }

    #[tokio::test]
    async fn a_failed_discovery_or_spawn_releases_the_lease_and_the_folder() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let store = minicode_platform::store::Store::open(
            &home.join("host.db"),
            &[minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: minicode_runtime::backend::SCHEMA,
                migrations: &[],
            }],
        )
        .unwrap();
        let fence = WorkFence::open(store).await.unwrap();
        std::fs::write(home.join("fake-harness"), b"").unwrap();
        let shell = home.join("fake-shell");
        std::os::unix::fs::symlink(home.join("fake-harness"), &shell).unwrap();
        let lifecycle = Arc::new(PathLifecycle::new());
        let manager = TerminalManager::new(TerminalDeps {
            guard: GuardConfig {
                guard_exe: home.join("missing-guard"),
                admission: None,
            },
            home: home.clone(),
            login: Arc::new(
                minicode_platform::process::LoginEnvironment::new(None, true)
                    .with_inherited(EnvMap::default()),
            ),
            lifecycle: Arc::clone(&lifecycle),
            fence: fence.clone(),
        });
        let params = |shell: Option<&Path>| TerminalCreateParams {
            app: None,
            cwd: home.display().to_string(),
            cols: 80,
            rows: 24,
            shell: shell.map(|shell| shell.display().to_string()),
            env: None,
        };

        let undiscovered = manager.create(params(None)).await.unwrap_err();
        assert_eq!(undiscovered.reason.as_deref(), Some("test_shell_required"));
        let unspawned = manager.create(params(Some(&shell))).await.unwrap_err();
        assert_eq!(unspawned.code, ErrorCode::Internal, "{}", unspawned.message);

        assert_eq!(fence.running().await.unwrap().get(WORK_TERMINAL), 0);
        assert!(lifecycle.reserve_removal(&home).is_ok());
        let list: TerminalList =
            serde_json::from_value(manager.list(None).borrow().data.to_value()).unwrap();
        assert!(list.terminals.is_empty());

        manager.close().await;
        let stopped = manager.create(params(Some(&shell))).await.unwrap_err();
        assert_eq!(stopped.code, ErrorCode::Unavailable);
        assert_eq!(fence.running().await.unwrap().get(WORK_TERMINAL), 0);
    }

    #[tokio::test]
    async fn a_create_holds_its_folder_against_removal() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let repo = home.join("repo");
        std::fs::create_dir_all(repo.join("subdir")).unwrap();
        std::fs::create_dir(home.join("repo-other")).unwrap();
        let store = minicode_platform::store::Store::open(
            &home.join("host.db"),
            &[minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: minicode_runtime::backend::SCHEMA,
                migrations: &[],
            }],
        )
        .unwrap();
        let fence = WorkFence::open(store).await.unwrap();
        let lifecycle = Arc::new(PathLifecycle::new());
        let manager = TerminalManager::new(TerminalDeps {
            guard: GuardConfig {
                guard_exe: PathBuf::from("/nonexistent"),
                admission: None,
            },
            home: home.clone(),
            login: Arc::new(
                minicode_platform::process::LoginEnvironment::new(None, true)
                    .with_inherited(EnvMap::default()),
            ),
            lifecycle: Arc::clone(&lifecycle),
            fence,
        });
        let (cwd, reservation) = manager
            .place(&format!("{}/subdir", repo.display()))
            .unwrap();
        assert_eq!(cwd, repo.join("subdir"));
        assert_eq!(
            lifecycle
                .reserve_removal(&repo)
                .err()
                .map(|error| error.code),
            Some(ErrorCode::Busy)
        );
        assert!(lifecycle.reserve_removal(&home.join("repo-other")).is_ok());
        drop(reservation);
        assert!(lifecycle.reserve_removal(&repo).is_ok());

        let (cwd, _held) = manager.place("~/missing-folder").unwrap();
        assert_eq!(cwd, home);
    }
}
