use std::process::Command;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};

use anyhow::{Context, Result};
use rustix::process::{Pid, Signal};
use tokio::signal::unix::{SignalKind, signal};

pub(crate) type Step<'a> = (&'a str, &'a dyn Fn() -> Result<bool>);

static RUNNING: AtomicU32 = AtomicU32::new(0);
static RECEIVED: AtomicI32 = AtomicI32::new(0);

pub(crate) fn forward_signals() -> Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .build()
        .context("starting the signal runtime")?;
    let (mut term, mut int, mut hup) = runtime
        .block_on(async {
            Ok::<_, std::io::Error>((
                signal(SignalKind::terminate())?,
                signal(SignalKind::interrupt())?,
                signal(SignalKind::hangup())?,
            ))
        })
        .context("handling TERM, INT and HUP")?;
    std::thread::spawn(move || {
        runtime.block_on(async move {
            loop {
                let received = tokio::select! {
                    _ = term.recv() => Signal::TERM,
                    _ = int.recv() => Signal::INT,
                    _ = hup.recv() => Signal::HUP,
                };
                RECEIVED.store(received.as_raw(), Ordering::SeqCst);
                signal_running(received);
            }
        });
    });
    Ok(())
}

pub(crate) fn run(command: &mut Command) -> Result<bool> {
    if received().is_some() {
        return Ok(false);
    }
    let mut child = command
        .spawn()
        .with_context(|| format!("starting {command:?}"))?;
    RUNNING.store(child.id(), Ordering::SeqCst);
    if let Some(received) = received() {
        signal_running(received);
    }
    let status = child.wait();
    RUNNING.store(0, Ordering::SeqCst);
    Ok(status
        .with_context(|| format!("waiting for {command:?}"))?
        .success())
}

pub(crate) fn run_steps(steps: &[Step<'_>]) -> Result<bool> {
    for (name, step) in steps {
        println!("xtask check: {name}");
        let passed = step()?;
        if let Some(received) = received() {
            println!(
                "xtask check: stopped by {} during {name}",
                signal_name(received)
            );
            return Ok(false);
        }
        if !passed {
            println!("xtask check: failed at {name}");
            return Ok(false);
        }
    }
    println!("xtask check: ok");
    Ok(true)
}

fn received() -> Option<Signal> {
    Signal::from_named_raw(RECEIVED.load(Ordering::SeqCst))
}

fn signal_running(received: Signal) {
    let running = RUNNING.load(Ordering::SeqCst);
    if let Some(pid) = i32::try_from(running).ok().and_then(Pid::from_raw) {
        let _ = rustix::process::kill_process(pid, received);
    }
}

fn signal_name(received: Signal) -> &'static str {
    match received {
        Signal::TERM => "SIGTERM",
        Signal::INT => "SIGINT",
        _ => "SIGHUP",
    }
}

#[cfg(test)]
mod tests;
