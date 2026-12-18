use std::io;
use std::os::fd::OwnedFd;

use tokio::process::Child;
use tokio::time::{Instant, sleep, timeout};

use super::unix::{self, Launched, POLL, Tree};
use super::{CommandSpec, ExitInfo, KILL_GRACE, ProcessError};
use crate::{SIGHUP, SIGKILL, send, send_group};
use minicode_kernel::testing::{pause, pause_armed};
use minicode_kernel::{GuardConfig, ProcessIdentity};

const BEFORE_RESCUE: &str = "tty.hang_up.before_rescue";

pub struct SupervisedTty {
    identity: ProcessIdentity,
    child: Child,
    exit: Option<ExitInfo>,
    _parent: io::PipeWriter,
}

pub fn spawn_on_tty(
    spec: CommandSpec,
    guard: &GuardConfig,
    tty: OwnedFd,
) -> Result<SupervisedTty, ProcessError> {
    let Launched {
        child,
        identity,
        parent,
    } = unix::launch(&spec, guard, Some(tty))?;
    Ok(SupervisedTty {
        identity,
        child,
        exit: None,
        _parent: parent,
    })
}

impl SupervisedTty {
    pub fn identity(&self) -> &ProcessIdentity {
        &self.identity
    }

    pub async fn wait(&mut self) -> ExitInfo {
        if let Some(exit) = self.exit {
            return exit;
        }
        let pid = self.identity.pid;
        let signalled = match unix::watch_unreaped(pid).await {
            Ok(()) => unix::exit_unreaped(pid),
            Err(error) => Err(error),
        };
        if matches!(signalled, Ok(Some(true))) {
            send_group(self.identity.pgid, SIGKILL);
        }
        let exit = match self.child.wait().await {
            Ok(status) => unix::exit_info(status),
            Err(_) => ExitInfo::default(),
        };
        self.exit = Some(exit);
        exit
    }

    pub async fn hang_up(&mut self) -> ExitInfo {
        if self.exit.is_none() && !hang_up_guard(&self.identity).await {
            let _ = self.child.wait().await;
            self.exit = Some(ExitInfo::default());
        }
        self.wait().await
    }
}

impl Drop for SupervisedTty {
    fn drop(&mut self) {
        if self.exit.is_none()
            && let Ok(Some(signalled)) = unix::exit_unreaped(self.identity.pid)
        {
            if signalled {
                send_group(self.identity.pgid, SIGKILL);
            }
            let _ = self.child.try_wait();
        }
    }
}

async fn hang_up_guard(identity: &ProcessIdentity) -> bool {
    let (pid, pgid) = (identity.pid, identity.pgid);
    let guard_done = || !matches!(unix::exit_ready_unreaped(pid), Ok(false));
    if guard_done() {
        return true;
    }
    let mut tree = Tree::capture(pid, pgid);
    send(pid, SIGHUP);
    let deadline = Instant::now() + KILL_GRACE;
    loop {
        let done = guard_done();
        tree.track();
        if done && tree.is_empty() {
            return true;
        }
        if Instant::now() >= deadline {
            break;
        }
        sleep(POLL).await;
    }
    if pause_armed(BEFORE_RESCUE) {
        let _ = tokio::task::spawn_blocking(|| pause(BEFORE_RESCUE)).await;
    }
    tree.kill_each(Some(pid));
    if timeout(KILL_GRACE, unix::watch_unreaped(pid)).await.is_ok() {
        return true;
    }
    send(pid, SIGKILL);
    send_group(pgid, SIGKILL);
    false
}
