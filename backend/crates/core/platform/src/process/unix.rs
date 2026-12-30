use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::process::ExitStatusExt;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use tokio::process::Command;
use tokio::time::{Instant, sleep};

use super::{
    CommandSpec, ExitInfo, GUARD_FD_ENV, HARNESS_UMASK_ENV, KILL_GRACE, ProcessError, TTY_MODE,
    user_umask,
};
use crate::{Proc, SIGHUP, SIGKILL, SIGTERM, read_proc, send_group, set_mask, still_runs};
use minicode_kernel::{GuardConfig, ProcessIdentity};

pub(crate) const POLL: Duration = Duration::from_millis(20);

const MEMBERS_EXIT_WITHIN: Duration = Duration::from_secs(1);

pub(crate) const KEYBOARD: [i32; 5] = [
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGTSTP,
    libc::SIGTTIN,
    libc::SIGTTOU,
];

pub(crate) const STOPS: [i32; 2] = [SIGHUP, SIGTERM];

pub(crate) struct Launched {
    pub(crate) child: tokio::process::Child,
    pub(crate) identity: ProcessIdentity,
    pub(crate) parent: io::PipeWriter,
}

pub(crate) fn launch(
    spec: &CommandSpec,
    guard: &GuardConfig,
    tty: Option<OwnedFd>,
) -> Result<Launched, ProcessError> {
    launch_with_status(spec, guard, tty, None, None, None)
}

pub(super) fn launch_with_status(
    spec: &CommandSpec,
    guard: &GuardConfig,
    tty: Option<OwnedFd>,
    status: Option<&io::PipeWriter>,
    done: Option<&io::PipeWriter>,
    mask: Option<u32>,
) -> Result<Launched, ProcessError> {
    if !spec.cwd.is_dir() {
        return Err(ProcessError::MissingCwd {
            cwd: spec.cwd.clone(),
        });
    }
    let (reader, writer) = io::pipe().map_err(|source| ProcessError::Os {
        what: "guard pipe",
        source,
    })?;
    let fd = reader.as_raw_fd();
    let controls_tty = tty.is_some();
    let mut command = Command::new(&guard.guard_exe);
    command.arg("guard");
    if controls_tty {
        command.arg(TTY_MODE);
    }
    command
        .arg("--")
        .arg(&spec.program)
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .env_clear()
        .envs(&spec.env.0)
        .env(GUARD_FD_ENV, fd.to_string());
    if let Some(mask) = mask.or_else(user_umask) {
        command.env(HARNESS_UMASK_ENV, format!("{mask:o}"));
    }
    if let Some(soft) = super::user_nofile() {
        command.env(super::HARNESS_NOFILE_ENV, soft.to_string());
    }
    let status_fd = status.map(AsRawFd::as_raw_fd);
    command.env_remove(super::startup::STATUS_FD_ENV);
    if let Some(fd) = status_fd {
        command.env(super::startup::STATUS_FD_ENV, fd.to_string());
    }
    let done_fd = done.map(AsRawFd::as_raw_fd);
    command.env_remove(super::startup::DONE_FD_ENV);
    if let Some(fd) = done_fd {
        command.env(super::startup::DONE_FD_ENV, fd.to_string());
    }
    match tty {
        Some(tty) => {
            let copy = || {
                tty.try_clone().map_err(|source| ProcessError::Os {
                    what: "terminal descriptor",
                    source,
                })
            };
            command.stdin(copy()?).stdout(copy()?).stderr(tty);
        }
        None => {
            command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
        }
    }
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            if controls_tty {
                rustix::process::ioctl_tiocsctty(BorrowedFd::borrow_raw(0))?;
                set_mask(libc::SIG_BLOCK, &KEYBOARD)?;
                set_mask(libc::SIG_BLOCK, &STOPS)?;
            }
            if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            if let Some(fd) = status_fd
                && libc::fcntl(fd, libc::F_SETFD, 0) == -1
            {
                return Err(io::Error::last_os_error());
            }
            if let Some(fd) = done_fd
                && libc::fcntl(fd, libc::F_SETFD, 0) == -1
            {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn().map_err(|source| ProcessError::Spawn {
        program: guard.guard_exe.clone(),
        source,
    })?;
    drop(command);
    drop(reader);
    let pid = child.id().ok_or_else(|| missing("guard pid"))?;
    Ok(Launched {
        child,
        identity: ProcessIdentity {
            pid,
            pgid: pid,
            started_at: started_at(pid).ok().flatten().unwrap_or_default(),
        },
        parent: writer,
    })
}

pub(crate) fn new_session(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

const BUSY_ATTEMPTS: u32 = 4;
const BUSY_STEP: Duration = Duration::from_millis(20);

pub(crate) async fn retry_text_file_busy<T>(
    mut spawn: impl FnMut() -> io::Result<T>,
) -> io::Result<T> {
    for attempt in 1..BUSY_ATTEMPTS {
        match spawn() {
            Err(error) if error.raw_os_error() == Some(libc::ETXTBSY) => {
                sleep(BUSY_STEP * attempt).await;
            }
            settled => return settled,
        }
    }
    spawn()
}

fn missing(what: &'static str) -> ProcessError {
    ProcessError::Os {
        what,
        source: io::Error::other("missing right after spawn"),
    }
}

pub(crate) fn exit_info(status: ExitStatus) -> ExitInfo {
    ExitInfo {
        code: status.code(),
        signal: status.signal(),
    }
}

pub(crate) fn kill_if_same(identity: &ProcessIdentity) -> Result<bool, ProcessError> {
    let unknown = |source| ProcessError::Os {
        what: "process tree",
        source,
    };
    if started_at(identity.pid).map_err(unknown)?.as_deref() != Some(identity.started_at.as_str()) {
        return Ok(false);
    }
    let walk = crate::walk(identity.pid, identity.pgid, &[], &[]).map_err(unknown)?;
    let mut refused = None;
    for victim in walk.live {
        if let Err(error) = signal_checked(victim.pid, false, SIGKILL) {
            refused.get_or_insert(error);
        }
    }
    send_group(identity.pgid, SIGKILL);
    match refused.or_else(|| walk.unread.into_iter().next().map(|(_, error)| error)) {
        Some(error) => Err(unknown(error)),
        None => Ok(true),
    }
}

pub(crate) fn started_at(pid: u32) -> io::Result<Option<String>> {
    Ok(read_proc(pid)?.map(|proc| proc.started_at))
}

pub(crate) struct Tree {
    root: u32,
    pgid: u32,
    seen: Vec<Proc>,
    unknown: Vec<Proc>,
    bare: Vec<u32>,
    unread: Vec<u32>,
}

impl Tree {
    pub(crate) fn capture(root: u32, pgid: u32) -> Tree {
        let mut tree = Tree {
            root,
            pgid,
            seen: Vec::new(),
            unknown: Vec::new(),
            bare: Vec::new(),
            unread: Vec::new(),
        };
        tree.track();
        tree
    }

    pub(crate) fn track(&mut self) {
        let _ = self.track_checked();
    }

    pub(crate) fn track_checked(&mut self) -> io::Result<()> {
        let known: Vec<Proc> = self.seen.iter().chain(&self.unknown).cloned().collect();
        match crate::walk(self.root, self.pgid, &known, &self.bare) {
            Ok(walk) => {
                self.unread = walk.unread.iter().map(|(pid, _)| *pid).collect();
                self.unread.sort_unstable();
                self.unread.dedup();
                self.unknown = known
                    .into_iter()
                    .filter(|proc| self.unread.contains(&proc.pid))
                    .collect();
                self.bare = self
                    .unread
                    .iter()
                    .copied()
                    .filter(|pid| {
                        *pid != self.root && !self.unknown.iter().any(|proc| proc.pid == *pid)
                    })
                    .collect();
                self.seen = walk.live;
                match walk.unread.into_iter().next() {
                    Some((pid, error)) => Err(io::Error::new(
                        error.kind(),
                        format!("cannot tell whether process {pid} still runs: {error}"),
                    )),
                    None => Ok(()),
                }
            }
            Err(error) => {
                self.seen.clear();
                self.unknown.clear();
                for proc in known {
                    match still_runs(&proc) {
                        Ok(true) => self.seen.push(proc),
                        Ok(false) => {}
                        Err(_) => self.unknown.push(proc),
                    }
                }
                self.unread = self.unknown.iter().map(|proc| proc.pid).collect();
                self.unread.extend(&self.bare);
                Err(error)
            }
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.seen.is_empty() && self.unread.is_empty()
    }

    pub(crate) fn signal_outside_group(&self, signal: i32) {
        for proc in self.seen.iter().filter(|proc| proc.pgid != self.pgid) {
            let _ = signal_proc(proc, signal);
        }
    }

    pub(crate) fn signal_all(&self, signal: i32) {
        for proc in &self.seen {
            let _ = signal_proc(proc, signal);
        }
    }

    pub(crate) fn kill(&mut self) {
        self.kill_each(None);
        send_group(self.pgid, SIGKILL);
    }

    pub(crate) fn kill_each(&mut self, spare: Option<u32>) {
        for _ in 0..2 {
            self.track();
            for proc in self.seen.iter().filter(|proc| Some(proc.pid) != spare) {
                let _ = signal_proc(proc, SIGKILL);
            }
        }
    }

    pub(crate) fn kill_each_checked(&mut self, spare: Option<u32>) -> io::Result<()> {
        let mut walked = Ok(());
        for _ in 0..2 {
            walked = self.track_checked();
            for proc in self.seen.iter().filter(|proc| Some(proc.pid) != spare) {
                signal_proc(proc, SIGKILL)?;
            }
        }
        walked
    }
}

pub(super) struct DirectGroup {
    pub(super) child: tokio::process::Child,
    pub(super) group: DirectGroupSignal,
    ownership_lost: bool,
}

pub(super) struct DirectGroupSignal {
    pgid: Option<u32>,
}

impl DirectGroupSignal {
    fn signal(&mut self) -> io::Result<()> {
        self.signal_with(signal_checked)
    }

    fn signal_with(
        &mut self,
        send: impl FnOnce(u32, bool, i32) -> io::Result<()>,
    ) -> io::Result<()> {
        if let Some(pgid) = self.pgid {
            send(pgid, true, SIGKILL)?;
            self.pgid = None;
        }
        Ok(())
    }

    pub(super) async fn terminate(&mut self) -> io::Result<()> {
        let cleanup = settle_group_signal(self.signal()).await;
        if cleanup.is_ok() {
            self.pgid = None;
        }
        cleanup
    }
}

impl DirectGroup {
    pub(super) fn new(mut child: tokio::process::Child) -> io::Result<Self> {
        let Some(pid) = child.id() else {
            let _ = child.start_kill();
            return Err(io::Error::other("missing direct child pid"));
        };
        Ok(Self {
            child,
            group: DirectGroupSignal { pgid: Some(pid) },
            ownership_lost: false,
        })
    }

    fn signal(&mut self) -> io::Result<()> {
        if self.ownership_lost {
            return Err(io::Error::other("owned child wait state is unknown"));
        }
        self.group.signal()
    }

    fn observe_exit_for_test(&self) -> io::Result<()> {
        if minicode_kernel::testing::fault("command.direct.exit_before_cleanup") {
            let pid = self
                .group
                .pgid
                .ok_or_else(|| io::Error::other("missing owned group"))?;
            let raw = libc::pid_t::try_from(pid).map_err(io::Error::other)?;
            let id = rustix::process::Pid::from_raw(raw)
                .ok_or_else(|| io::Error::other("invalid owned child"))?;
            let status = rustix::process::waitid(
                rustix::process::WaitId::Pid(id),
                rustix::process::WaitIdOptions::EXITED | rustix::process::WaitIdOptions::NOWAIT,
            )?
            .ok_or_else(|| io::Error::other("missing child exit observation"))?;
            let root = minicode_kernel::testing::test_root().map_err(io::Error::other)?;
            std::fs::write(
                root.join("command-owned-exit"),
                format!(
                    "{pid} {}\n",
                    status
                        .exit_status()
                        .ok_or_else(|| io::Error::other("child did not exit normally"))?
                ),
            )?;
            minicode_kernel::testing::pause("command.direct.before_cleanup_signal");
        }
        Ok(())
    }

    async fn reap(&mut self, cleanup: io::Result<()>) -> io::Result<ExitStatus> {
        if cleanup.as_ref().is_err_and(signal_ownership_unknown) {
            self.ownership_lost = true;
            self.group.pgid = None;
        }
        if cleanup.is_err() && !self.ownership_lost {
            let _ = self.child.start_kill();
        }
        let reaped = self.child.wait().await;
        self.group.pgid = None;
        self.ownership_lost = reaped.is_err();
        cleanup.and(reaped)
    }

    pub(super) async fn terminate(&mut self) -> io::Result<ExitStatus> {
        self.observe_exit_for_test()?;
        let cleanup = self.signal();
        self.finish_signal(cleanup).await
    }

    pub(super) async fn wait(&mut self) -> io::Result<ExitStatus> {
        self.observe_exit_for_test()?;
        let observed = match self.group.pgid {
            Some(pid) => wait_unreaped(pid).await,
            None => Ok(()),
        };
        if let Err(error) = &observed
            && (error.raw_os_error() == Some(libc::ECHILD)
                || error.kind() == io::ErrorKind::InvalidData)
        {
            self.ownership_lost = true;
            self.group.pgid = None;
        }
        let cleanup = self.signal();
        let reaped = self.finish_signal(cleanup).await;
        observed.and(reaped)
    }

    async fn finish_signal(&mut self, cleanup: io::Result<()>) -> io::Result<ExitStatus> {
        let cleanup = settle_group_signal(cleanup).await;
        if cleanup.is_ok() {
            self.group.pgid = None;
        }
        self.reap(cleanup).await
    }
}

impl Drop for DirectGroup {
    fn drop(&mut self) {
        let _ = self.signal();
    }
}

pub(super) fn direct_command(command: &mut Command, mask: u32) {
    command.process_group(0);
    unsafe {
        command.pre_exec(move || {
            libc::umask(mask as libc::mode_t);
            Ok(())
        });
    }
}

fn signal_proc(proc: &Proc, signal: i32) -> io::Result<()> {
    signal_proc_with(proc, signal, still_runs, signal_checked)
}

fn signal_proc_with(
    proc: &Proc,
    signal: i32,
    identity: impl FnOnce(&Proc) -> io::Result<bool>,
    send: impl FnOnce(u32, bool, i32) -> io::Result<()>,
) -> io::Result<()> {
    if identity(proc)? {
        send(proc.pid, false, signal)?;
    }
    Ok(())
}

pub(super) fn signal_checked(pid: u32, group: bool, signal: i32) -> io::Result<()> {
    let pid = libc::pid_t::try_from(pid).map_err(io::Error::other)?;
    if pid <= 1 {
        return Err(io::Error::other("invalid owned process id"));
    }
    if unsafe { libc::kill(if group { -pid } else { pid }, signal) } == -1 {
        let error = io::Error::last_os_error();
        let mut completion = None;
        let completed = group_failure_completed(group, signal, &error, || {
            let evidence = crate::owned_group_sigkill_completion(pid as u32);
            let done = matches!(&evidence, crate::GroupCompletion::Complete);
            completion = Some(evidence);
            done
        });
        if error.raw_os_error() != Some(libc::ESRCH) && !completed {
            let failure = SignalFailure::new(pid as u32, group, signal, error, completion);
            return Err(io::Error::new(failure.source.kind(), failure));
        }
    }
    Ok(())
}

pub(super) fn drop_checked(identity: &ProcessIdentity) {
    if matches!(exit_ready_unreaped(identity.pid), Ok(true)) {
        let _ = signal_checked(identity.pgid, true, SIGKILL);
    }
}

pub(super) async fn stop_checked(
    identity: &ProcessIdentity,
    stop: impl FnOnce(),
    escalate: impl Future<Output = ()>,
) -> io::Result<()> {
    let ProcessIdentity { pid, pgid, .. } = *identity;
    if exit_ready_unreaped(pid)? {
        return Ok(());
    }
    let mut tree = Tree::capture(pid, pgid);
    stop();
    let deadline = Instant::now() + KILL_GRACE;
    tokio::pin!(escalate);
    loop {
        let guard_done = exit_ready_unreaped(pid)?;
        tree.track();
        if guard_done && tree.is_empty() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            break;
        }
        tokio::select! {
            () = sleep(POLL) => {}
            () = &mut escalate => return tree.kill_each_checked(Some(pid)),
        }
    }
    kill_tree_checked(tree, pgid).await
}

pub(super) fn kill_checked(identity: &ProcessIdentity, stop: impl FnOnce()) -> io::Result<()> {
    let ProcessIdentity { pid, pgid, .. } = *identity;
    if exit_ready_unreaped(pid)? {
        return Ok(());
    }
    let mut tree = Tree::capture(pid, pgid);
    stop();
    tree.kill_each_checked(Some(pid))
}

async fn kill_tree_checked(mut tree: Tree, pgid: u32) -> io::Result<()> {
    let mut walked = Ok(());
    for _ in 0..2 {
        walked = tree.track_checked();
        for proc in &tree.seen {
            signal_proc(proc, SIGKILL)?;
        }
    }
    settle_group_signal(signal_checked(pgid, true, SIGKILL)).await?;
    walked
}

pub(super) fn exit_ready_unreaped(pid: u32) -> io::Result<bool> {
    Ok(exit_unreaped(pid)?.is_some())
}

pub(super) fn exit_unreaped(pid: u32) -> io::Result<Option<bool>> {
    let raw = libc::pid_t::try_from(pid).map_err(io::Error::other)?;
    let id = rustix::process::Pid::from_raw(raw)
        .ok_or_else(|| io::Error::other("invalid owned child"))?;
    match rustix::process::waitid(
        rustix::process::WaitId::Pid(id),
        rustix::process::WaitIdOptions::EXITED
            | rustix::process::WaitIdOptions::NOWAIT
            | rustix::process::WaitIdOptions::NOHANG,
    )? {
        None => Ok(None),
        Some(status) if status.exited() => Ok(Some(false)),
        Some(status) if status.killed() || status.dumped() => Ok(Some(true)),
        Some(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unknown owned child wait status",
        )),
    }
}

pub(super) async fn wait_unreaped(pid: u32) -> io::Result<()> {
    wait_unreaped_with(pid, true).await
}

pub(super) async fn watch_unreaped(pid: u32) -> io::Result<()> {
    wait_unreaped_with(pid, false).await
}

async fn wait_unreaped_with(pid: u32, fault_point: bool) -> io::Result<()> {
    let mut changed = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::child())?;
    loop {
        match exit_ready_unreaped(pid) {
            Ok(true) => return Ok(()),
            Ok(false) => {
                if fault_point && minicode_kernel::testing::fault("command.wait.observe_pending") {
                    let root = minicode_kernel::testing::test_root().map_err(io::Error::other)?;
                    std::fs::write(root.join("command-wait-pending"), pid.to_string())?;
                    minicode_kernel::testing::pause("command.wait.before_notification");
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                tokio::task::yield_now().await;
                continue;
            }
            Err(error) => return Err(error),
        }
        if changed.recv().await.is_none() {
            return Err(io::Error::other("owned child exit notification closed"));
        }
    }
}

fn group_failure_completed(
    group: bool,
    signal: i32,
    error: &io::Error,
    confirm: impl FnOnce() -> bool,
) -> bool {
    group && signal == SIGKILL && error.raw_os_error() == Some(libc::EPERM) && confirm()
}

#[cfg(test)]
mod tests;

#[derive(Debug, thiserror::Error)]
#[error("{description}")]
struct SignalFailure {
    description: String,
    pid: u32,
    group: bool,
    signal: i32,
    #[source]
    source: io::Error,
    completion: Option<crate::GroupCompletion>,
}

impl SignalFailure {
    fn new(
        pid: u32,
        group: bool,
        signal: i32,
        source: io::Error,
        completion: Option<crate::GroupCompletion>,
    ) -> Self {
        let mut failure = Self {
            description: String::new(),
            pid,
            group,
            signal,
            source,
            completion,
        };
        failure.describe();
        failure
    }

    fn describe(&mut self) {
        let detail = self
            .completion
            .as_ref()
            .map(|evidence| format!("; completion confirmation: {evidence}"))
            .unwrap_or_default();
        self.description = format!(
            "cannot signal owned {} {} with signal {}: {}{detail}",
            if self.group { "group" } else { "process" },
            self.pid,
            self.signal,
            self.source
        );
    }

    fn await_anchor(&self) -> Option<crate::GroupExitAnchor> {
        if self.group
            && self.signal == SIGKILL
            && self.source.raw_os_error() == Some(libc::EPERM)
            && let Some(
                crate::GroupCompletion::AwaitExit(anchor)
                | crate::GroupCompletion::MembersExiting(anchor),
            ) = &self.completion
            && anchor.pid == self.pid
        {
            Some(*anchor)
        } else {
            None
        }
    }
}

fn signal_ownership_unknown(error: &io::Error) -> bool {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<SignalFailure>())
        .is_some_and(|failure| {
            matches!(
                failure.completion,
                Some(crate::GroupCompletion::Refused {
                    ownership_unknown: true,
                    ..
                })
            )
        })
}

async fn settle_members(
    anchor: crate::GroupExitAnchor,
    confirm: &impl Fn(crate::GroupExitAnchor) -> crate::GroupCompletion,
) -> crate::GroupCompletion {
    let started = Instant::now();
    loop {
        match confirm(anchor) {
            crate::GroupCompletion::MembersExiting(_)
                if started.elapsed() < MEMBERS_EXIT_WITHIN =>
            {
                sleep(POLL).await;
            }
            crate::GroupCompletion::MembersExiting(_) => {
                return crate::GroupCompletion::Refused {
                    reason: io::Error::other(format!(
                        "members of group {} are still in their exit: members_exit_ms={}, asked \
                         for {}",
                        anchor.pid,
                        MEMBERS_EXIT_WITHIN.as_millis(),
                        started.elapsed().as_millis()
                    )),
                    ownership_unknown: false,
                };
            }
            completion => return completion,
        }
    }
}

pub(super) async fn settle_group_signal(result: io::Result<()>) -> io::Result<()> {
    settle_group_signal_with(result, wait_unreaped, crate::confirm_exited_group).await
}

async fn settle_group_signal_with<F: std::future::Future<Output = io::Result<()>>>(
    result: io::Result<()>,
    wait: impl FnOnce(u32) -> F,
    confirm: impl Fn(crate::GroupExitAnchor) -> crate::GroupCompletion,
) -> io::Result<()> {
    use crate::GroupCompletion;
    let Err(error) = result else { return Ok(()) };
    let Some(anchor) = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<SignalFailure>())
        .and_then(SignalFailure::await_anchor)
    else {
        return Err(error);
    };
    let kind = error.kind();
    let inner = error
        .into_inner()
        .ok_or_else(|| io::Error::other("typed signal failure lost its source"))?;
    let mut failure = match inner.downcast::<SignalFailure>() {
        Ok(failure) => failure,
        Err(inner) => return Err(io::Error::new(kind, inner)),
    };
    let completion = match wait(anchor.pid).await {
        Ok(()) => settle_members(anchor, &confirm).await,
        Err(reason) => GroupCompletion::Refused {
            reason,
            ownership_unknown: true,
        },
    };
    match completion {
        GroupCompletion::Complete => return Ok(()),
        GroupCompletion::AwaitExit(_) | GroupCompletion::MembersExiting(_) => {
            failure.completion = Some(GroupCompletion::Refused {
                reason: io::Error::other("late certificate cannot defer exit again"),
                ownership_unknown: true,
            })
        }
        refused => failure.completion = Some(refused),
    }
    failure.describe();
    Err(io::Error::new(kind, *failure))
}
