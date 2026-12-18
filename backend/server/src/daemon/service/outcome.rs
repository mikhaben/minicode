use std::io;

use serde::{Deserialize, Serialize};

use super::{ServiceError, noted};
use crate::daemon::endpoint::DataDir;
use minicode_platform::fs::write_atomic;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome {
    Installed,
    RolledBack,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LastInstall {
    pub build_id: String,
    pub at: i64,
    pub outcome: Outcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl LastInstall {
    pub(crate) fn now(build_id: &str, outcome: Outcome) -> LastInstall {
        LastInstall {
            build_id: build_id.to_owned(),
            at: minicode_kernel::now_ms() / 1000,
            outcome,
            reason: None,
            message: None,
        }
    }
}

pub(crate) fn record(data: &DataDir, last: &LastInstall) -> io::Result<()> {
    let json = serde_json::to_vec(last).map_err(io::Error::other)?;
    write_atomic(&data.last_install(), &json)
}

pub(crate) fn read(data: &DataDir) -> Option<LastInstall> {
    let bytes = std::fs::read(data.last_install()).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub(super) fn refused(data: &DataDir, build_id: &str, error: ServiceError) -> ServiceError {
    if error.error.reason.as_deref() != Some("update_refused") {
        return error;
    }
    let mut last = LastInstall::now(build_id, Outcome::Failed);
    last.reason.clone_from(&error.error.reason);
    last.message = Some(error.error.message.clone());
    match record(data, &last) {
        Ok(()) => error,
        Err(why) => noted(
            error,
            &format!("cannot record {}: {why}", data.last_install().display()),
        ),
    }
}
