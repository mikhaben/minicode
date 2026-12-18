use minicode_kernel::LogCause;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use minicode_platform::fs::write_atomic;

pub(crate) const FAULT_EXIT: u8 = 78;

pub(crate) const RESTART_CAP: u32 = 5;

pub(crate) const RESET_AFTER: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    pub reason: &'static str,
    pub message: String,
}

impl Fault {
    pub(crate) fn lock_held(pid: Option<u32>) -> Fault {
        Fault {
            reason: "lock_held",
            message: match pid {
                Some(pid) => format!("already running (pid {pid})"),
                None => {
                    "already running (another process holds the data directory's lock)".to_owned()
                }
            },
        }
    }

    pub(crate) fn port_in_use(port: u16) -> Fault {
        Fault {
            reason: "port_in_use",
            message: format!(
                "port {port} on 127.0.0.1 is in use by another process; stop that process or \
                 choose another port with --port"
            ),
        }
    }

    pub(crate) fn invalid_namespace_config(message: String) -> Fault {
        Fault {
            reason: "invalid_namespace_config",
            message,
        }
    }

    pub(crate) fn namespace_mismatch(message: String) -> Fault {
        Fault {
            reason: "namespace_mismatch",
            message,
        }
    }

    pub(crate) fn data_dir_not_owned(message: String) -> Fault {
        Fault {
            reason: "data_dir_not_owned",
            message,
        }
    }

    pub(crate) fn data_dir_not_private(message: String) -> Fault {
        Fault {
            reason: "data_dir_not_private",
            message,
        }
    }

    pub(crate) fn test_failure(variable: &str, build: &str) -> Fault {
        Fault {
            reason: "test_failure",
            message: format!("{variable} names this build, {build}"),
        }
    }

    fn restart_cap(starts: &Starts, data_dir: &Path) -> Fault {
        let last = starts.last_reason.as_deref().unwrap_or("none recorded");
        Fault {
            reason: "restart_cap",
            message: format!(
                "the daemon failed to start {} times in a row (last reason: {last}); fix the \
                 cause, then use Start or Update in the app, or run `{} service install`, which \
                 resets the count",
                starts.failures,
                super::endpoint::DataDir::new(data_dir.to_owned())
                    .launcher()
                    .display()
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FaultRecord {
    pub reason: String,
    pub message: String,
    pub at: i64,
    pub build: String,
}

pub(crate) fn refuse_unrecorded(fault: &Fault) -> std::process::ExitCode {
    eprintln!("minicode-host: {} (fault {})", fault.message, fault.reason);
    std::process::ExitCode::from(FAULT_EXIT)
}

pub(crate) fn record(data_dir: &Path, fault: &Fault, build: &str) -> io::Result<()> {
    let record = FaultRecord {
        reason: fault.reason.to_owned(),
        message: fault.message.clone(),
        at: minicode_kernel::now_ms(),
        build: build.to_owned(),
    };
    let json = serde_json::to_vec(&record).map_err(io::Error::other)?;
    write_atomic(&fault_path(data_dir), &json)
}

pub(crate) fn read(data_dir: &Path) -> Option<FaultRecord> {
    let text = std::fs::read_to_string(fault_path(data_dir)).ok()?;
    serde_json::from_str(&text).ok()
}

pub(crate) fn clear(data_dir: &Path) -> io::Result<()> {
    super::endpoint::remove_if_present(&fault_path(data_dir))
}

fn fault_path(data_dir: &Path) -> PathBuf {
    data_dir.join("server").join("fault.json")
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Starts {
    pub failures: u32,
    pub first_at: Option<i64>,
    pub last_reason: Option<String>,
}

pub fn begin_start(data_dir: &Path, now_ms: i64) -> io::Result<Option<Fault>> {
    let mut starts = read_starts(data_dir);
    if starts.failures >= RESTART_CAP {
        return Ok(Some(Fault::restart_cap(&starts, data_dir)));
    }
    if starts.failures == 0 {
        starts.first_at = Some(now_ms);
    }
    starts.failures += 1;
    write_starts(data_dir, &starts)?;
    Ok(None)
}

pub fn note_failure(data_dir: &Path, reason: &str) -> io::Result<()> {
    let mut starts = read_starts(data_dir);
    starts.last_reason = Some(reason.to_owned());
    write_starts(data_dir, &starts)
}

pub fn reset(data_dir: &Path) -> io::Result<()> {
    write_starts(data_dir, &Starts::default())
}

pub async fn reset_after_serving(data_dir: PathBuf) {
    tokio::time::sleep(RESET_AFTER).await;
    match reset(&data_dir) {
        Ok(()) => tracing::info!(
            event = "daemon.starts_reset",
            subsystem = "daemon",
            outcome = "ok",
            "served for {} s; the failed-start count is 0",
            RESET_AFTER.as_secs()
        ),
        Err(error) => tracing::warn!(
            error_kind = %error.cause(),
            event = "daemon.starts_reset",
            subsystem = "daemon",
            outcome = "error",
            "cannot reset the failed-start count: {error}"
        ),
    }
}

pub fn read_starts(data_dir: &Path) -> Starts {
    std::fs::read_to_string(starts_path(data_dir))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_starts(data_dir: &Path, starts: &Starts) -> io::Result<()> {
    let json = serde_json::to_vec(starts).map_err(io::Error::other)?;
    write_atomic(&starts_path(data_dir), &json)
}

fn starts_path(data_dir: &Path) -> PathBuf {
    data_dir.join("server").join("starts.json")
}
