use minicode_app_client::rules::backend_labels::MachineRelease;
use minicode_protocol::BuildStamp;

pub fn stamp(commit: &str, committed_at: &str, dirty: &str) -> Option<BuildStamp> {
    let committed_at = committed_at.parse().ok()?;
    let well_formed = commit.len() == 40 && commit.bytes().all(|byte| byte.is_ascii_hexdigit());
    well_formed.then(|| BuildStamp {
        committed_at,
        commit: commit.to_owned(),
        dirty: dirty == "true",
    })
}

pub fn app_release(version: &str) -> MachineRelease {
    MachineRelease {
        version: Some(version.to_owned()),
        stamp: stamp(
            env!("MINICODE_BUILD_COMMIT"),
            env!("MINICODE_BUILD_COMMITTED_AT"),
            env!("MINICODE_BUILD_DIRTY"),
        ),
    }
}
