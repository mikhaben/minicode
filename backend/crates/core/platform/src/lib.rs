pub mod capacity;
pub mod checkpoint_files;
pub mod folder_access;
pub mod fs;
pub mod gpu;
pub mod http;
pub mod lan;
pub mod payload;
pub mod power;
pub mod process;
pub mod pty;
pub mod service;
pub mod store;
pub use store::{Migration, MigrationError, ModuleSchema, Step};
pub mod user_files;

#[cfg(target_os = "linux")]
#[allow(
    unsafe_code,
    reason = "Linux subreaping and the reaping of adopted orphans are libc calls"
)]
mod linux;
#[cfg(target_os = "macos")]
#[allow(
    unsafe_code,
    reason = "the macOS process table is read through libproc calls"
)]
mod macos;
pub mod path_limits;
#[allow(
    unsafe_code,
    reason = "signals, signal masks and pathconf are libc calls"
)]
mod unix;

#[cfg(target_os = "linux")]
use linux as os;
#[cfg(target_os = "macos")]
use macos as os;

pub use os::DEFAULT_LOGIN_SHELL;
pub use os::TAILSCALE_APP_BINARY;
pub(crate) use os::{
    CONSENT_DATABASE, EXCHANGE_UNSUPPORTED, HOST_OS, NO_REPLACE_UNSUPPORTED, NOFILE_SOFT_TARGET,
    Proc, adopt_orphans, confirm_exited_group, group_members, owned_group_sigkill_completion,
    process_args, read_proc, reap_adopted, walk, working_in,
};
pub(crate) use unix::{
    SIGCONT, SIGHUP, SIGKILL, SIGTERM, absorb, die_by, send, send_group, set_mask, unblock,
};
pub use unix::{ZoneFile, read_host_zone, read_zone_file};

pub fn grant_test_foreign_read_acl(path: &std::path::Path) -> std::io::Result<bool> {
    if !minicode_kernel::testing::test_mode() {
        return Err(std::io::Error::other(
            "ACL test helper requires MINICODE_TEST=1",
        ));
    }
    minicode_kernel::testing::require_contained(path).map_err(std::io::Error::other)?;
    #[cfg(target_os = "macos")]
    {
        macos::grant_test_foreign_read_acl(path)?;
        Ok(true)
    }
    #[cfg(target_os = "linux")]
    {
        Ok(false)
    }
}

pub use process::passwd_entry;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct GroupExitAnchor {
    pub(crate) pid: u32,
    pub(crate) started_at: (u64, u64),
}

#[derive(Debug)]
pub(crate) enum GroupCompletion {
    #[cfg_attr(
        target_os = "linux",
        allow(
            dead_code,
            reason = "Linux never constructs XNU completion evidence; the shared executor still handles these states"
        )
    )]
    Complete,
    #[cfg_attr(
        target_os = "linux",
        allow(
            dead_code,
            reason = "Linux never constructs XNU completion evidence; the shared executor still handles these states"
        )
    )]
    AwaitExit(GroupExitAnchor),
    #[cfg_attr(
        target_os = "linux",
        allow(
            dead_code,
            reason = "Linux never constructs XNU completion evidence; the shared executor still handles these states"
        )
    )]
    MembersExiting(GroupExitAnchor),
    Refused {
        reason: std::io::Error,
        ownership_unknown: bool,
    },
}

impl std::fmt::Display for GroupCompletion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Complete => f.write_str("completed"),
            Self::AwaitExit(anchor) => write!(
                f,
                "owned root {} is exiting; waitable exit not yet observed, identity={:?}",
                anchor.pid, anchor.started_at
            ),
            Self::MembersExiting(anchor) => write!(
                f,
                "owned root {} has exited; other members of its group are still in their exit",
                anchor.pid
            ),
            Self::Refused { reason, .. } => std::fmt::Display::fmt(reason, f),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOs {
    #[cfg_attr(
        target_os = "linux",
        allow(
            dead_code,
            reason = "a Linux build runs on Linux; tests still name both systems"
        )
    )]
    MacOs,
    #[cfg_attr(
        target_os = "macos",
        allow(
            dead_code,
            reason = "a macOS build runs on macOS; tests still name both systems"
        )
    )]
    Linux,
}

pub fn host_os() -> HostOs {
    HOST_OS
}

pub fn host_name() -> String {
    rustix::system::uname()
        .nodename()
        .to_string_lossy()
        .into_owned()
}

pub fn local_host_name() -> Option<String> {
    bonjour_name(&os::bonjour_label()?)
}

pub fn bonjour_name(name: &str) -> Option<String> {
    let name = name.to_ascii_lowercase();
    let label = name.strip_suffix(".local").unwrap_or(&name);
    let valid = (1..=63).contains(&label.len())
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    valid.then(|| format!("{label}.local"))
}

pub fn disk_usage(path: &std::path::Path) -> std::io::Result<(u64, u64)> {
    let stats = rustix::fs::statvfs(path)?;
    Ok((
        stats.f_blocks * stats.f_frsize,
        stats.f_bavail * stats.f_frsize,
    ))
}

pub fn disk_purgeable(path: &std::path::Path) -> std::io::Result<u64> {
    os::disk_purgeable(path)
}

pub(crate) fn still_runs(proc: &Proc) -> std::io::Result<bool> {
    Ok(read_proc(proc.pid)?.is_some_and(|now| now.started_at == proc.started_at))
}

fn bare_unread(pid: u32, read: std::io::Result<Option<Proc>>) -> Option<std::io::Error> {
    match read {
        Ok(None) => None,
        Ok(Some(_)) => Some(std::io::Error::other(format!(
            "process {pid} was unreadable when first seen, so what runs there now is unknown"
        ))),
        Err(error) => Some(error),
    }
}

#[derive(Debug, Default)]
pub(crate) struct Walk {
    pub(crate) live: Vec<Proc>,
    pub(crate) unread: Vec<(u32, std::io::Error)>,
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_bonjour_name_is_one_dns_label_under_local() {
        let longest = "a".repeat(63);
        for (raw, name) in [
            ("Studio-Mac", Some("studio-mac.local".to_owned())),
            ("studio.local", Some("studio.local".to_owned())),
            (longest.as_str(), Some(format!("{longest}.local"))),
        ] {
            assert_eq!(super::bonjour_name(raw), name, "{raw}");
        }
        let long = "a".repeat(64);
        for raw in [
            "",
            ".local",
            "-studio",
            "studio-",
            "studio.lan",
            "studio.local.",
            "a.studio.local",
            "studio.local.local",
            "my mac",
            "studio;id",
            "%h",
            "stüdio",
            "studio\n",
            long.as_str(),
        ] {
            assert_eq!(super::bonjour_name(raw), None, "{raw:?}");
        }
    }
}
