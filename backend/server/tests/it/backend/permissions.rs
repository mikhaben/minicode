use std::path::Path;

use minicode_platform::HostOs;
use minicode_protocol::backend::{
    BackendPermissionsGet, BackendPermissionsTopic, FullDiskAccess, NoParams, Platform,
};

use super::snapshot;
use crate::support::HOST;
use crate::support::daemon::{Daemon, DaemonOptions};

#[tokio::test]
async fn a_webview_reads_this_machines_full_disk_access() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect_webview("tauri://localhost").await.unwrap();

    let report = client
        .call::<BackendPermissionsGet>(NoParams {})
        .await
        .unwrap();
    assert_eq!(
        Path::new(&report.executable).canonicalize().unwrap(),
        Path::new(HOST).canonicalize().unwrap()
    );
    let expected = match minicode_platform::host_os() {
        HostOs::Linux => (Platform::Linux, None),
        HostOs::MacOs => (Platform::Darwin, Some(FullDiskAccess::Unknown)),
    };
    assert_eq!((report.platform, report.full_disk_access), expected);

    let mut topic = client
        .subscribe::<BackendPermissionsTopic>(NoParams {})
        .await
        .unwrap();
    assert_eq!(snapshot(&mut topic).await.0, report);
}
