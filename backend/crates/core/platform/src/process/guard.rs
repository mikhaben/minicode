use std::ffi::OsString;
use std::future::poll_fn;
use std::io::{self, Write};
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::sync::mpsc;
use std::task::Poll;
use std::time::Duration;

use tokio::process::{Child, Command};
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::oneshot;
use tokio::time::{Instant, sleep, sleep_until};
#[cfg(not(target_os = "macos"))]
use tokio::time::{MissedTickBehavior, interval_at};

use super::unix::{KEYBOARD, POLL, STOPS, Tree};
use super::{GUARD_FD_ENV, HARNESS_NOFILE_ENV, HARNESS_UMASK_ENV, TRACK_INTERVAL, TTY_MODE};
use crate::{
    SIGCONT, SIGHUP, SIGKILL, SIGTERM, absorb, adopt_orphans, die_by, reap_adopted, send_group,
    unblock,
};

const MISUSE: i32 = 2;
const CANNOT_START: i32 = 127;

const TRACK_BEFORE: &str = "guard.track.before";
const TRACK_AFTER: &str = "guard.track.after";

const GUARD_GRACE: Duration = Duration::from_secs(1);

#[cfg(target_os = "macos")]
mod timer;

#[allow(
    unsafe_code,
    reason = "edition 2024 makes environment writes unsafe; this runs before any thread exists"
)]
pub fn enter_guard() {
    let mask = std::env::var(HARNESS_UMASK_ENV)
        .ok()
        .and_then(|text| rustix::fs::RawMode::from_str_radix(&text, 8).ok());
    if let Some(mask) = mask {
        rustix::process::umask(rustix::fs::Mode::from_raw_mode(mask));
    }
    let soft = std::env::var(HARNESS_NOFILE_ENV)
        .ok()
        .and_then(|text| text.parse::<u64>().ok());
    if let Some(soft) = soft {
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        let limit = getrlimit(Resource::Nofile);
        let _ = setrlimit(
            Resource::Nofile,
            Rlimit {
                current: Some(limit.maximum.map_or(soft, |hard| soft.min(hard))),
                maximum: limit.maximum,
            },
        );
    }
    unsafe {
        std::env::remove_var(HARNESS_UMASK_ENV);
        std::env::remove_var(HARNESS_NOFILE_ENV);
    }
}

pub fn run_guard(args: Vec<OsString>) -> ! {
    let (ready, handled) = mpsc::channel();
    let joined = std::thread::Builder::new()
        .name("mc-guard".into())
        .spawn(move || guard(args, &ready))
        .map(|thread| {
            if handled.recv().is_ok()
                && let Err(error) = unblock_handled()
            {
                report(&format!("cannot unblock signals: {error}"));
            }
            thread.join()
        });
    match joined {
        Ok(Ok(Ending::Code(code))) => std::process::exit(code),
        Ok(Ok(Ending::Signal(signal))) => die_by(signal),
        Ok(Err(_)) | Err(_) => {
            send_group(std::process::id(), SIGKILL);
            std::process::exit(MISUSE)
        }
    }
}

struct Invocation {
    tty: bool,
    program: OsString,
    args: Vec<OsString>,
}

fn split(args: Vec<OsString>) -> Option<Invocation> {
    let mut words = args.into_iter().peekable();
    let tty = words.next_if(|word| word == TTY_MODE).is_some();
    words.next_if(|word| word == "--");
    let program = words.next()?;
    Some(Invocation {
        tty,
        program,
        args: words.collect(),
    })
}

fn report(message: &str) {
    let _ = writeln!(io::stderr(), "guard: {message}");
}

enum Ending {
    Code(i32),
    Signal(i32),
}

fn unblock_handled() -> io::Result<()> {
    unblock(&KEYBOARD)?;
    unblock(&STOPS)
}

fn guard(args: Vec<OsString>, ready: &mpsc::Sender<()>) -> Ending {
    let mut done = match super::startup::done_inherited() {
        Ok(done) => done,
        Err(error) => {
            report(&format!("cannot adopt the completion receipt: {error}"));
            return Ending::Code(MISUSE);
        }
    };
    let ending = start(args, ready, &mut done);
    certify(&mut done);
    ending
}

fn certify(done: &mut Option<OwnedFd>) {
    if let Some(fd) = done.take()
        && let Err(error) = super::startup::report_done(fd)
    {
        report(&format!("cannot report completion: {error}"));
    }
}

fn start(args: Vec<OsString>, ready: &mpsc::Sender<()>, done: &mut Option<OwnedFd>) -> Ending {
    let Some(Invocation { tty, program, args }) = split(args) else {
        report("usage: guard [--tty] -- <program> <args…>");
        return Ending::Code(MISUSE);
    };
    let spawner = if tty {
        if !controls_terminal() {
            report(
                "tty mode needs the guard to control its terminal; the guard is started only by \
                 platform::process::spawn_on_tty",
            );
            return Ending::Code(MISUSE);
        }
        if let Err(error) = absorb(&KEYBOARD) {
            report(&format!("cannot absorb keyboard signals: {error}"));
            return Ending::Code(MISUSE);
        }
        "platform::process::spawn_on_tty"
    } else {
        "platform::process::spawn"
    };
    let parent = match parent_pipe(spawner) {
        Ok(parent) => parent,
        Err(message) => {
            report(&message);
            return Ending::Code(MISUSE);
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            report(&format!("cannot start a runtime: {error}"));
            return Ending::Code(MISUSE);
        }
    };
    runtime.block_on(supervise(program, args, parent, tty, ready, done))
}

fn controls_terminal() -> bool {
    let stdin = io::stdin();
    rustix::termios::isatty(&stdin)
        && rustix::termios::tcgetsid(&stdin).ok() == Some(rustix::process::getpid())
}

#[allow(
    unsafe_code,
    reason = "the guard adopts its inherited pipe descriptor by number"
)]
fn parent_pipe(spawner: &str) -> Result<OwnedFd, String> {
    let not_spawned = format!("the guard is started only by {spawner}");
    let value = std::env::var(GUARD_FD_ENV)
        .map_err(|_| format!("{GUARD_FD_ENV} is not set; {not_spawned}"))?;
    let fd: RawFd = value
        .parse()
        .map_err(|_| format!("{GUARD_FD_ENV}={value} is not a descriptor; {not_spawned}"))?;
    if unsafe { libc::getsid(0) != libc::getpid() } {
        return Err(format!(
            "the guard must lead its own session; {not_spawned}"
        ));
    }
    if fd <= 2 || unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
        return Err(format!(
            "{GUARD_FD_ENV}={fd} is not an open pipe; {not_spawned}"
        ));
    }
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

#[allow(
    unsafe_code,
    reason = "a checked startup receipt reports the target's exec errno from std's fork path"
)]
fn report_exec_errors(command: &mut Command) {
    unsafe {
        command.pre_exec(|| Ok(()));
    }
}

async fn supervise(
    program: OsString,
    args: Vec<OsString>,
    parent: OwnedFd,
    tty: bool,
    ready: &mpsc::Sender<()>,
    done: &mut Option<OwnedFd>,
) -> Ending {
    let kinds = if tty {
        STOPS.map(SignalKind::from_raw).to_vec()
    } else {
        vec![
            SignalKind::terminate(),
            SignalKind::interrupt(),
            SignalKind::hangup(),
        ]
    };
    let Ok(mut stops) = kinds
        .into_iter()
        .map(signal)
        .collect::<io::Result<Vec<_>>>()
    else {
        report("cannot watch signals");
        return Ending::Code(MISUSE);
    };
    if tty {
        if let Err(error) = unblock_handled() {
            report(&format!("cannot unblock signals: {error}"));
            return Ending::Code(MISUSE);
        }
        let _ = ready.send(());
    }
    let mut parent_gone = match parent_eof(parent) {
        Ok(parent_gone) => parent_gone,
        Err(error) => {
            report(&format!("cannot watch the parent pipe: {error}"));
            return Ending::Code(MISUSE);
        }
    };
    let adopted = match adopt_orphans() {
        Ok(adopted) => adopted,
        Err(error) if !tty => {
            report(&format!(
                "cannot become a child subreaper, so the program isn't started: {error}"
            ));
            return Ending::Code(MISUSE);
        }
        Err(error) => {
            report(&format!(
                "cannot become a child subreaper, so orphans are tracked by polling: {error}"
            ));
            false
        }
    };
    let status = match super::startup::inherited() {
        Ok(status) => status,
        Err(error) => {
            report(&format!("cannot adopt startup status: {error}"));
            return Ending::Code(MISUSE);
        }
    };
    let mut command = Command::new(&program);
    command
        .args(&args)
        .env_remove(GUARD_FD_ENV)
        .env_remove(super::startup::STATUS_FD_ENV)
        .env_remove(super::startup::DONE_FD_ENV);
    if status.is_some() {
        report_exec_errors(&mut command);
    }
    let mut done = done.take();
    let mut target = match super::unix::retry_text_file_busy(|| command.spawn()).await {
        Ok(target) => target,
        Err(error) => {
            if let Some(status) = status {
                let _ = super::startup::report(status, Some(&error));
            }
            report(&format!(
                "cannot start {}: {error}",
                program.to_string_lossy()
            ));
            certify(&mut done);
            return Ending::Code(CANNOT_START);
        }
    };
    let me = std::process::id();
    if let Some(status) = status
        && let Err(error) = super::startup::report(status, None)
    {
        report(&format!("cannot report startup: {error}"));
        let tree = Tree::capture(me, me);
        let _ = stop_tree(&mut target, None, tree, adopted, &mut done).await;
        return Ending::Code(MISUSE);
    }
    let mut tree = Tree::capture(me, me);
    let first_tick = Instant::now() + TRACK_INTERVAL;
    #[cfg(target_os = "macos")]
    let mut tracking = timer::Tracking::new(first_tick);
    #[cfg(not(target_os = "macos"))]
    let mut tracking = {
        let mut tracking = interval_at(first_tick, TRACK_INTERVAL);
        tracking.set_missed_tick_behavior(MissedTickBehavior::Delay);
        tracking
    };
    let status = loop {
        tokio::select! {
            status = target.wait() => break status.ok(),
            _ = &mut parent_gone => break None,
            () = any_of(&mut stops) => break None,
            _ = tracking.tick() => {
                minicode_kernel::testing::pause(TRACK_BEFORE);
                if !adopted {
                    tree.track();
                }
                minicode_kernel::testing::pause(TRACK_AFTER);
                let _ = reap_adopted(target.id());
            }
        }
    };
    let status = match (tty, status) {
        (true, Some(status)) => Some(status),
        (true, None) => hang_up_tree(&mut target, tree).await,
        (false, status) => stop_tree(&mut target, status, tree, adopted, &mut done).await,
    };
    match status {
        Some(status) => ending(status, tty),
        None => Ending::Code(1),
    }
}

async fn any_of(signals: &mut [Signal]) {
    poll_fn(|cx| {
        if signals
            .iter_mut()
            .any(|signal| signal.poll_recv(cx).is_ready())
        {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
}

async fn stop_tree(
    target: &mut Child,
    mut status: Option<ExitStatus>,
    mut tree: Tree,
    adopted: bool,
    done: &mut Option<OwnedFd>,
) -> Option<ExitStatus> {
    let me = std::process::id();
    let mut childless = adopted && no_child_left(target, status.as_ref());
    let mut walked = tree.track_checked().is_ok();
    if !tree.is_empty() || (adopted && !childless) {
        send_group(me, SIGTERM);
        tree.signal_outside_group(SIGTERM);
        let deadline = Instant::now() + GUARD_GRACE;
        loop {
            if status.is_none() {
                status = target.try_wait().ok().flatten();
            }
            childless = adopted && no_child_left(target, status.as_ref());
            walked = tree.track_checked().is_ok();
            if status.is_some() && tree.is_empty() && (!adopted || childless) {
                break;
            }
            if Instant::now() >= deadline {
                match tree.kill_each_checked(Some(me)) {
                    Ok(()) => {
                        if !adopted || settled(target, &mut status).await {
                            certify(done);
                        }
                        send_group(me, SIGKILL);
                    }
                    Err(error) => {
                        report(&format!("cannot kill the tree process by process: {error}"));
                        tree.kill();
                    }
                }
                walked = false;
                break;
            }
            sleep(POLL).await;
        }
    }
    if walked && tree.is_empty() && (!adopted || childless) {
        certify(done);
    }
    match status {
        Some(status) => Some(status),
        None => target.wait().await.ok(),
    }
}

fn no_child_left(target: &Child, status: Option<&ExitStatus>) -> bool {
    let left = reap_adopted(target.id());
    status.is_some() && matches!(left, Ok(true))
}

async fn settled(target: &mut Child, status: &mut Option<ExitStatus>) -> bool {
    let started = Instant::now();
    let deadline = started + GUARD_GRACE;
    let mut exits = match signal(SignalKind::child()) {
        Ok(exits) => exits,
        Err(error) => {
            report(&format!("cannot watch the tree settle: {error}"));
            return false;
        }
    };
    loop {
        if status.is_none() {
            *status = target.try_wait().ok().flatten();
        }
        match reap_adopted(target.id()) {
            Ok(true) if status.is_some() => return true,
            Ok(_) => {}
            Err(error) => {
                report(&format!("cannot tell whether the tree is gone: {error}"));
                return false;
            }
        }
        tokio::select! {
            Some(()) = exits.recv() => {}
            () = sleep_until(deadline) => {
                report(&format!(
                    "the tree did not settle after SIGKILL, so its completion isn't reported: \
                     guard_settle_ms={}, asked for {}",
                    GUARD_GRACE.as_millis(),
                    started.elapsed().as_millis()
                ));
                return false;
            }
        }
    }
}

async fn hang_up_tree(target: &mut Child, mut tree: Tree) -> Option<ExitStatus> {
    let me = std::process::id();
    tree.track();
    for signal in [SIGHUP, SIGCONT, SIGTERM] {
        send_group(me, signal);
        tree.signal_outside_group(signal);
    }
    let mut status = None;
    let deadline = Instant::now() + GUARD_GRACE;
    loop {
        if status.is_none() {
            status = target.try_wait().ok().flatten();
        }
        tree.track();
        if status.is_some() && tree.is_empty() {
            break;
        }
        if Instant::now() >= deadline {
            tree.kill_each(Some(me));
            break;
        }
        sleep(POLL).await;
    }
    match status {
        Some(status) => Some(status),
        None => target.wait().await.ok(),
    }
}

fn ending(status: ExitStatus, tty: bool) -> Ending {
    match (status.code(), status.signal()) {
        (Some(code), _) => Ending::Code(code),
        (None, Some(signal)) if tty => Ending::Code(128 + signal),
        (None, Some(signal)) => Ending::Signal(signal),
        (None, None) => Ending::Code(1),
    }
}

fn parent_eof(parent: OwnedFd) -> io::Result<oneshot::Receiver<()>> {
    let (gone, receiver) = oneshot::channel();
    std::thread::Builder::new()
        .name("mc-guard-parent".into())
        .spawn(move || {
            let mut pipe = std::fs::File::from(parent);
            let _ = io::copy(&mut pipe, &mut io::sink());
            let _ = gone.send(());
        })?;
    Ok(receiver)
}
