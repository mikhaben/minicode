use serde_json::json;

use super::ServiceError;
use crate::daemon::fault::FAULT_EXIT;
use minicode_client::Client;
use minicode_kernel::build_order::{self, Build, BuildOrder, Standing};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::payload::{Payload, VersionFile};

pub(crate) fn order_of(version: &VersionFile) -> BuildOrder {
    BuildOrder {
        version: Some(version.version.clone()),
        committed_at: version.stamp.as_ref().map(|stamp| stamp.committed_at),
    }
}

fn clean_commit(version: &VersionFile) -> Option<&str> {
    version
        .stamp
        .as_ref()
        .filter(|stamp| !stamp.dirty)
        .map(|stamp| stamp.commit.as_str())
}

pub(crate) fn standing_of(candidate: &VersionFile, other: &VersionFile) -> Standing {
    let (ours, theirs) = (order_of(candidate), order_of(other));
    build_order::standing(
        &Build {
            build_id: &candidate.build_id,
            order: &ours,
            clean_commit: clean_commit(candidate),
        },
        &Build {
            build_id: &other.build_id,
            order: &theirs,
            clean_commit: clean_commit(other),
        },
    )
}

pub(super) fn check_installed_order(
    candidate: &Payload,
    installed: &VersionFile,
    allow_unordered: bool,
) -> Result<Standing, ServiceError> {
    let order = order_of(installed);
    let other = Build {
        build_id: &installed.build_id,
        order: &order,
        clean_commit: clean_commit(installed),
    };
    check_order(candidate, &other, "installed", allow_unordered)
}

pub(super) fn check_running_order(
    candidate: &Payload,
    client: &Client,
    allow_unordered: bool,
) -> Result<Standing, ServiceError> {
    let welcome = client.welcome();
    let order = BuildOrder {
        version: welcome.version.clone(),
        committed_at: welcome.stamp.as_ref().map(|stamp| stamp.committed_at),
    };
    let other = Build {
        build_id: &welcome.build,
        order: &order,
        clean_commit: welcome
            .stamp
            .as_ref()
            .filter(|stamp| !stamp.dirty)
            .map(|stamp| stamp.commit.as_str()),
    };
    check_order(candidate, &other, "running", allow_unordered)
}

fn check_order(
    candidate: &Payload,
    other: &Build<'_>,
    which: &str,
    allow_unordered: bool,
) -> Result<Standing, ServiceError> {
    let ours = order_of(&candidate.version);
    let standing = build_order::standing(
        &Build {
            build_id: candidate.build_id(),
            order: &ours,
            clean_commit: clean_commit(&candidate.version),
        },
        other,
    );
    let reason = match standing {
        Standing::Older => "older_build",
        Standing::Unordered if !allow_unordered => "unordered_build",
        Standing::Same | Standing::Newer | Standing::Unordered => return Ok(standing),
    };
    let other_build = other.build_id;
    let describe = |order: &BuildOrder, build: &str| {
        json!({
            "version": order.version,
            "committedAt": order.committed_at,
            "buildId": build,
        })
    };
    let message = if reason == "older_build" {
        format!(
            "build {} is older than the {which} build {other_build}; nothing was installed. \
             Install a build of a newer commit",
            candidate.build_id()
        )
    } else {
        format!(
            "build {} can't be ordered against the {which} build {other_build} (a build without \
             a version or a commit stamp, or another commit with the same version and commit \
             time); nothing was installed. Pass --allow-unordered to replace it anyway",
            candidate.build_id()
        )
    };
    Err(ServiceError {
        error: BackendError::new(ErrorCode::Unavailable, message)
            .with_reason(reason)
            .with_current(json!({
                "installed": describe(other.order, other_build),
                "candidate": describe(&ours, candidate.build_id()),
            })),
        exit: FAULT_EXIT,
    })
}
