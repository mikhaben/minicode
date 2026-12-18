use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

use super::cli::{CliError, Place, out};
use super::endpoint::{self, Ownership};
use super::fault::{self, FAULT_EXIT};
use super::lifecycle::{self, running_line};
use crate::transport::check_socket_path;
use minicode_client::EndpointRecord;
use minicode_platform::fs::{FileLock, LockError};
use minicode_platform::process::{HARNESS_UMASK_ENV, new_session, user_umask};

pub(crate) const START_WITHIN: Duration = Duration::from_secs(10);

pub(crate) const START_POLL: Duration = Duration::from_millis(50);

pub(crate) enum Launch {
    Serving(EndpointRecord),
    Fault(String),
    Failed(String),
}

pub(crate) fn start(place: &Place, clear_stop: bool) -> Result<ExitCode, CliError> {
    if clear_stop {
        lifecycle::clear_stop(&place.data).map_err(CliError::Failed)?;
    } else if lifecycle::stop_requested(&place.data) {
        lifecycle::print_refusal(&lifecycle::stopped_refusal(&place.data));
        return Ok(ExitCode::FAILURE);
    }
    match launch(place) {
        Launch::Serving(record) => {
            out(&Value::Object(running_line(&record)).to_string());
            Ok(ExitCode::SUCCESS)
        }
        Launch::Fault(message) => {
            eprintln!("minicode-host: {message}");
            Ok(ExitCode::from(FAULT_EXIT))
        }
        Launch::Failed(message) => Err(CliError::Failed(message)),
    }
}

pub(crate) fn launch(place: &Place) -> Launch {
    let data = &place.data;
    if let Err(error) = data.check_tree().and_then(|()| data.ensure_private_tree()) {
        return match error.fault() {
            Some(fault) => Launch::Fault(fault.message),
            None => Launch::Failed(error.to_string()),
        };
    }
    if let Err(error) = check_socket_path(&data.socket()) {
        return Launch::Failed(error.to_string());
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(error) => return Launch::Failed(format!("cannot find this executable: {error}")),
    };
    let spawned_ms = minicode_kernel::now_ms();
    let mut command = Command::new(exe);
    command
        .arg("serve")
        .arg("--reset-start-count")
        .arg("--namespace")
        .arg(place.namespace.as_str())
        .arg("--data-dir")
        .arg(data.root())
        .arg("--port")
        .arg(place.port.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(mask) = user_umask() {
        command.env(HARNESS_UMASK_ENV, format!("{mask:o}"));
    }
    new_session(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return Launch::Failed(format!("cannot start the daemon: {error}")),
    };
    let pid = child.id();
    let log = data.host_log();
    let deadline = Instant::now() + START_WITHIN;
    loop {
        if let Some(record) = endpoint::read(data).filter(|record| record.pid == pid) {
            return Launch::Serving(record);
        }
        match child.try_wait() {
            Ok(Some(status)) if status.code() == Some(i32::from(FAULT_EXIT)) => {
                return Launch::Fault(refusal(place, spawned_ms));
            }
            Ok(Some(status)) => {
                return Launch::Failed(format!(
                    "the daemon exited ({status}) before it served; see {}",
                    log.display()
                ));
            }
            Ok(None) => {}
            Err(error) => return Launch::Failed(format!("cannot watch the daemon: {error}")),
        }
        if Instant::now() >= deadline {
            return Launch::Failed(format!(
                "the daemon (pid {pid}) did not serve within {} s and is still starting; see {}",
                START_WITHIN.as_secs(),
                log.display()
            ));
        }
        std::thread::sleep(START_POLL);
    }
}

fn refusal(place: &Place, spawned_ms: i64) -> String {
    let data = &place.data;
    if let Err(error) = data.check_tree()
        && let Some(fault) = error.fault()
    {
        return fault.message;
    }
    if let Some(fault) = fault::read(data.root()).filter(|fault| fault.at >= spawned_ms) {
        return fault.message;
    }
    match FileLock::acquire(&data.lock()) {
        Ok(lock) => {
            if let Ownership::Other(owner) = data.ownership_locked(place.namespace, &lock) {
                return format!(
                    "the database belongs to namespace {owner}; namespace {} cannot use it",
                    place.namespace.as_str()
                );
            }
        }
        Err(LockError::Held { .. }) => {
            return format!(
                "another process holds {}, so the daemon refused to start; a daemon may already \
                 run there: see `minicode-host status`",
                data.lock().display()
            );
        }
        Err(LockError::Io { .. }) => {}
    }
    format!(
        "the daemon refused to start and recorded no reason in this data directory; see {}, or \
         run `minicode-host serve` with the same options to see it",
        data.host_log().display()
    )
}
