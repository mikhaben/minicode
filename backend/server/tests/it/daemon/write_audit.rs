#![allow(unsafe_code, reason = "macOS per-process disk I/O counters")]
#![allow(
    clippy::print_stdout,
    reason = "the I/O probe reads its measurements from stdout"
)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::support::daemon::{Daemon, DaemonOptions};
use crate::support::sandbox::Sandbox;

unsafe extern "C" {
    fn clock_gettime_nsec_np(clock_id: libc::clockid_t) -> u64;
}

fn mark(pid: u32, label: &str) {
    let now = unsafe { clock_gettime_nsec_np(libc::CLOCK_MONOTONIC_RAW) };
    let mut usage: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    let result =
        unsafe { libc::proc_pid_rusage(pid as i32, libc::RUSAGE_INFO_V2, (&raw mut usage).cast()) };
    assert_eq!(result, 0, "{}", std::io::Error::last_os_error());
    println!(
        "boundary {now} {pid} idle {label} {}",
        usage.ri_diskio_byteswritten
    );
}

fn files(path: &Path) {
    let mut entries: Vec<_> = std::fs::read_dir(path)
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            files(&entry.path());
        } else if kind.is_file() {
            println!(
                "file {} {}",
                entry.metadata().unwrap().len(),
                entry.path().display()
            );
        }
    }
}

#[tokio::test]
#[ignore = "five minute isolated macOS daemon I/O measurement"]
async fn audit_five_idle_minutes() {
    let output = std::env::var("MINICODE_AUDIT_OUTPUT").expect("set MINICODE_AUDIT_OUTPUT");
    let sandbox = Arc::new(Sandbox::new_in(Path::new(&output)));
    let data = sandbox.root().canonicalize().unwrap().join("data");
    let env = vec![
        (
            "DYLD_INSERT_LIBRARIES".to_owned(),
            format!("{output}/write_trace.dylib"),
        ),
        (
            "MINICODE_AUDIT_IO_TRACE".to_owned(),
            format!("{output}/idle-io.tsv"),
        ),
        (
            "MINICODE_AUDIT_IO_ROOT".to_owned(),
            data.to_string_lossy().into_owned(),
        ),
    ];
    let mut daemon = Daemon::in_sandbox(DaemonOptions { env }, sandbox);
    daemon.launch();
    let pid = daemon.pid();
    println!("data_root {}", data.display());
    files(&data);
    mark(pid, "0");
    let mut idle = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_secs(300),
        Duration::from_secs(300),
    );
    idle.tick().await;
    mark(pid, "1");
    files(&data);
    daemon.stop();
    println!("daemon_output {}", daemon.output());
}
