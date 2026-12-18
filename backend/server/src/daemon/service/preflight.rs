use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::testing;
use minicode_platform::store::StoreError;
use serde_json::json;

use super::{ServiceError, unavailable};
use crate::daemon::endpoint::DataDir;

const FREE_DISK_ENV: &str = "MINICODE_TEST_FREE_DISK_BYTES";

pub(super) fn check_free_disk(data: &DataDir) -> Result<(), ServiceError> {
    let unusable = |message: String| unavailable("free_disk_unreadable", message);
    let size = match std::fs::metadata(data.db()) {
        Ok(metadata) => metadata.len(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => {
            return Err(unusable(format!(
                "cannot read the size of {}: {error}",
                data.db().display()
            )));
        }
    };
    let mut wal = data.db().into_os_string();
    wal.push("-wal");
    let size = match std::fs::metadata(&wal) {
        Ok(metadata) => size.saturating_add(metadata.len()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => size,
        Err(error) => {
            return Err(unusable(format!(
                "cannot read the size of {}: {error}",
                std::path::Path::new(&wal).display()
            )));
        }
    };
    let need = size.saturating_add(size / 20);
    let free = match std::env::var(FREE_DISK_ENV) {
        Ok(bytes) if testing::test_mode() => bytes
            .parse()
            .map_err(|_| unusable(format!("{FREE_DISK_ENV} is not a byte count: {bytes}")))?,
        _ => {
            minicode_platform::disk_usage(data.root())
                .map_err(|error| {
                    unusable(format!(
                        "cannot read the free space of {}: {error}",
                        data.root().display()
                    ))
                })?
                .1
        }
    };
    if free >= need {
        return Ok(());
    }
    Err(BackendError::limit(
        minicode_kernel::LimitExceeded {
            name: "free_disk_bytes",
            limit: free,
            actual: need,
        },
        &format!(
            "{} has too little free space for the database backup an update writes; nothing \
             was installed and the running daemon keeps serving. Free some space, then install \
             again:",
            data.root().display()
        ),
    )
    .with_reason("free_disk")
    .into())
}

pub(super) fn check_environment(
    data: &DataDir,
    expected: &str,
    found: Option<Result<Option<String>, StoreError>>,
) -> Result<(), ServiceError> {
    let why = match found {
        Some(Ok(Some(found))) if found == expected => return Ok(()),
        Some(Ok(Some(found))) => {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                format!(
                    "expected environment {expected}, but the database in {} belongs to \
                     environment {found}; nothing was installed",
                    data.root().display()
                ),
            )
            .with_reason("environment_mismatch")
            .with_current(json!({ "environmentId": found }))
            .into());
        }
        Some(Ok(None)) => "it records no environment id".to_owned(),
        Some(Err(error)) => format!("it can't be read: {error}"),
        None => "it is missing, empty or not a Minicode database".to_owned(),
    };
    Err(unavailable(
        "environment_unknown",
        format!(
            "expected environment {expected}, but {} can't say which environment it belongs to: \
             {why}; nothing was installed",
            data.db().display()
        ),
    ))
}
