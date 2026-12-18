use std::process::{Command, Output, Stdio};
use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

use serde::Deserialize;

use minicode_kernel::service_budget as budget;

use super::{HostConfig, HostError, namespace::Namespace};

#[derive(Deserialize)]
pub struct Endpoint {
    pub port: u16,
    pub namespace: Namespace,
    pub build: String,
}

pub fn endpoint(config: &HostConfig) -> Result<Option<Endpoint>, HostError> {
    let path = config.data_dir.join("server/endpoint.json");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(HostError::new("unavailable", error.to_string())),
    };
    let endpoint: Endpoint = serde_json::from_slice(&bytes)
        .map_err(|error| HostError::new("unavailable", format!("{}: {error}", path.display())))?;
    if endpoint.namespace != config.namespace || endpoint.port == 0 {
        return Err(HostError::new(
            "unavailable",
            format!("{} has an invalid port or namespace", path.display()),
        ));
    }
    Ok(Some(endpoint))
}

pub fn cli(config: &HostConfig, args: &[&str]) -> Result<Output, HostError> {
    let mut command = Command::new(&config.bin);
    command
        .args(["--namespace", config.namespace.as_str(), "--data-dir"])
        .arg(&config.data_dir)
        .args(args)
        .stdin(Stdio::null());
    run_command(&mut command, cli_deadline(args)).map_err(|error| {
        if error.reason == "timeout" {
            return error;
        }
        HostError::new(
            if error.reason == "not_installed" {
                "not_installed"
            } else {
                "unavailable"
            },
            format!("{}: {}", config.bin.display(), error.message),
        )
    })
}

const CLI_MARGIN: Duration = Duration::from_secs(5);
const CLI_CALL_WITHIN: Duration = Duration::from_secs(15);

fn cli_deadline(args: &[&str]) -> Duration {
    CLI_MARGIN
        + match args {
            ["stop", ..] => Duration::from_secs(budget::STOP_DAEMON_SECONDS),
            ["service", "status", ..] => budget::SERVICE_STATUS_WITHIN,
            ["service", "install", ..] => budget::SERVICE_INSTALL_WITHIN,
            ["service", "start", ..] => budget::SERVICE_START_WITHIN,
            ["service", "restart", ..] => budget::SERVICE_RESTART_WITHIN,
            ["service", "stop", ..] => budget::SERVICE_STOP_WITHIN,
            _ => CLI_CALL_WITHIN - CLI_MARGIN,
        }
}

pub fn refusal(output: &Output) -> HostError {
    let text = String::from_utf8_lossy(&output.stderr);
    let wire: Option<serde_json::Value> = serde_json::from_str(text.trim()).ok();
    let message = wire
        .as_ref()
        .and_then(|wire| wire["message"].as_str())
        .map(str::to_owned);
    let reason = wire
        .as_ref()
        .and_then(|wire| wire["reason"].as_str().or(wire["code"].as_str()))
        .map(str::to_owned);
    match (reason, message) {
        (Some(reason), Some(message)) => HostError::new(
            match reason.as_str() {
                "service_install_running" | "daemon_starting" => "busy",
                other => other,
            },
            message,
        ),
        _ => HostError::new(
            "unavailable",
            format!("minicode-host exited {}: {}", output.status, text.trim()),
        ),
    }
}

#[cfg(unix)]
#[allow(
    unsafe_code,
    reason = "killpg targets only the CLI process group created by this function"
)]
pub fn run_command(command: &mut Command, deadline: Duration) -> Result<Output, HostError> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    use std::os::unix::process::CommandExt;
    let io_error = |error: std::io::Error| HostError::new("unavailable", error.to_string());
    let root = std::env::temp_dir().join(format!("mc-cli-{}", uuid::Uuid::new_v4()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .map_err(io_error)?;
    let result = (|| {
        let stdout = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(root.join("stdout"))
            .map_err(io_error)?;
        let stderr = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(root.join("stderr"))
            .map_err(io_error)?;
        let started = Instant::now();
        let mut child = command
            .stdout(stdout)
            .stderr(stderr)
            .process_group(0)
            .spawn()
            .map_err(|error| {
                HostError::new(
                    if error.kind() == std::io::ErrorKind::NotFound {
                        "not_installed"
                    } else {
                        "unavailable"
                    },
                    error.to_string(),
                )
            })?;
        let pid = child.id();
        let (send, receive) = std::sync::mpsc::channel();
        let waiter = std::thread::spawn(move || {
            let _ = send.send(child.wait());
        });
        let result = receive.recv_timeout(deadline.saturating_sub(started.elapsed()));
        match result {
            Ok(status) => {
                let _ = waiter.join();
                Ok(Output {
                    status: status.map_err(io_error)?,
                    stdout: std::fs::read(root.join("stdout")).map_err(io_error)?,
                    stderr: std::fs::read(root.join("stderr")).map_err(io_error)?,
                })
            }
            Err(_) => {
                unsafe {
                    libc::killpg(pid as i32, libc::SIGKILL);
                }
                let _ = waiter.join();
                Err(HostError::new(
                    "timeout",
                    format!(
                        "CLI deadline_ms={}, elapsed_ms={}",
                        deadline.as_millis(),
                        started.elapsed().as_millis()
                    ),
                ))
            }
        }
    })();
    let _ = std::fs::remove_dir_all(root);
    result
}

pub fn check(output: Output, reason: &str) -> Result<Output, HostError> {
    if output.status.success() {
        Ok(output)
    } else {
        Err(HostError::new(
            reason,
            format!(
                "minicode-host exited {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ))
    }
}

#[cfg(all(test, unix))]
mod tests {
    #![allow(clippy::unwrap_used, reason = "synthetic fixture assertions")]
    use super::*;

    #[test]
    fn each_command_outlasts_the_backends_slowest_run_of_its_verb() {
        for (args, backend, seconds) in [
            (
                &["service", "install"][..],
                budget::SERVICE_INSTALL_WITHIN,
                215,
            ),
            (
                &["service", "status", "--candidate", "/payload"],
                budget::SERVICE_STATUS_WITHIN,
                30,
            ),
            (
                &["service", "start", "--clear-stop"],
                budget::SERVICE_START_WITHIN,
                230,
            ),
            (&["service", "restart"], budget::SERVICE_RESTART_WITHIN, 315),
            (&["service", "stop"], budget::SERVICE_STOP_WITHIN, 115),
            (
                &["stop", "--hold"],
                Duration::from_secs(budget::STOP_DAEMON_SECONDS),
                55,
            ),
        ] {
            assert!(cli_deadline(args) > backend, "{args:?}");
            assert_eq!(cli_deadline(args), Duration::from_secs(seconds), "{args:?}");
        }
        assert_eq!(
            cli_deadline(&["api", "call", "auth.ticket"]),
            CLI_CALL_WITHIN
        );
    }

    #[test]
    fn a_held_service_lock_and_a_booting_daemon_read_as_busy() {
        let output = |stderr: &str| Output {
            status: std::os::unix::process::ExitStatusExt::from_raw(1 << 8),
            stdout: Vec::new(),
            stderr: stderr.as_bytes().to_vec(),
        };
        for (reason, mapped) in [
            ("service_install_running", "busy"),
            ("daemon_starting", "busy"),
            ("stopped", "stopped"),
            ("running_work", "running_work"),
        ] {
            let error = refusal(&output(&format!(
                r#"{{"code":"busy","reason":"{reason}","message":"synthetic"}}"#
            )));
            assert_eq!(
                (error.reason.as_str(), error.message.as_str()),
                (mapped, "synthetic")
            );
        }
        let plain = refusal(&output("port already in use"));
        assert_eq!(plain.reason, "unavailable");
        assert!(plain.message.contains("port already in use"));
    }

    #[test]
    fn stop_deadline_outlasts_every_backend_stop_phase_used_in_full() {
        let allowed = Duration::from_secs(10 + 20 + 20);
        assert!(cli_deadline(&["stop"]) > allowed);
    }

    #[test]
    fn cli_deadline_kills_group() {
        let root = std::env::temp_dir().join(format!("mc-cli-deadline-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg("sleep 30 & echo $! > \"$1/child\"; wait")
            .arg("test")
            .arg(&root)
            .stdin(Stdio::null());

        let error = { run_command(&mut command, Duration::from_millis(250)).unwrap_err() };
        assert_eq!(error.reason, "timeout");
        assert!(error.message.contains("deadline_ms=250"));
        assert!(error.message.contains("elapsed_ms="));
        let pid: i32 = std::fs::read_to_string(root.join("child"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();

        let state = Command::new("ps")
            .args(["-o", "stat=", "-p", &pid.to_string()])
            .output()
            .unwrap();
        let state = String::from_utf8_lossy(&state.stdout);
        assert!(
            state.trim().is_empty() || state.trim().starts_with('Z'),
            "surviving child: {state}"
        );
        let _ = std::fs::remove_dir_all(root);
    }
}
