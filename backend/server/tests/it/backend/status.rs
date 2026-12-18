use minicode_protocol::backend::{
    BackendIdentityParams, BackendIdentitySet, BackendReleaseUpdate, BackendReserveUpdate,
    BackendState, BackendStatus, BackendStatusTopic, NoParams, ReserveDeclined,
    ReserveUpdateParams, RunningWork,
};

use super::{event, snapshot};
use crate::support::catalogs::StartupCatalogs;
use crate::support::daemon::{DAEMON_WAIT, Daemon, DaemonOptions};

const BUILD: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

#[tokio::test]
async fn event_only_on_change() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let boot_id = client.welcome().boot_id.clone();
    let mut status = client
        .subscribe::<BackendStatusTopic>(NoParams {})
        .await
        .unwrap();
    let (first, cursor) = tokio::time::timeout(DAEMON_WAIT, async {
        let mut current = snapshot(&mut status).await;
        while current.0.running.total != 0 {
            current = event(&mut status).await;
        }
        current
    })
    .await
    .expect("startup catalog work reaches idle");
    assert_eq!(
        (
            first.state,
            first.boot_id.as_str(),
            first.running.clone(),
            first.update_reserved
        ),
        (
            BackendState::Running,
            boot_id.as_str(),
            RunningWork::default(),
            false
        )
    );
    assert!(first.started_at > 0, "{first:?}");
    let baseline: u64 = cursor
        .strip_prefix(&format!("{boot_id}."))
        .expect("cursor names this boot")
        .parse()
        .expect("numeric status revision");

    let build_id = BUILD.to_owned();
    let reserve = || {
        client.call::<BackendReserveUpdate>(ReserveUpdateParams {
            build_id: build_id.clone(),
        })
    };
    assert!(reserve().await.unwrap().reserved);
    let (reserved, cursor) = event(&mut status).await;
    assert_eq!(
        reserved,
        BackendStatus {
            update_reserved: true,
            ..first.clone()
        }
    );
    assert_eq!(cursor, format!("{boot_id}.{}", baseline + 1));

    drop(daemon.connect().await);
    assert_eq!(
        reserve().await.unwrap().reason,
        Some(ReserveDeclined::AlreadyReserved)
    );
    client
        .call::<BackendReleaseUpdate>(NoParams {})
        .await
        .unwrap();
    let (released, cursor) = event(&mut status).await;
    assert_eq!(released, first);
    assert_eq!(cursor, format!("{boot_id}.{}", baseline + 2));
}

#[tokio::test]
async fn a_rename_is_published() {
    let catalogs = StartupCatalogs::new();
    let daemon = Daemon::start(catalogs.options(DaemonOptions::default()));
    let client = daemon.connect().await;
    catalogs.settle(&daemon, &client).await;
    let mut status = client
        .subscribe::<BackendStatusTopic>(NoParams {})
        .await
        .unwrap();
    let (first, _) = snapshot(&mut status).await;
    assert_eq!((&first.name, &first.icon), (&None, &None));
    let set = |params: BackendIdentityParams| client.call::<BackendIdentitySet>(params);
    set(BackendIdentityParams {
        name: Some("Desk".into()),
        ..BackendIdentityParams::default()
    })
    .await
    .unwrap();
    let (renamed, _) = event(&mut status).await;
    assert_eq!(
        renamed,
        BackendStatus {
            name: Some("Desk".into()),
            ..first.clone()
        }
    );
    assert!(
        set(BackendIdentityParams {
            icon: Some("Not An Icon".into()),
            ..BackendIdentityParams::default()
        })
        .await
        .is_err()
    );
    set(BackendIdentityParams {
        icon: Some("server".into()),
        ..BackendIdentityParams::default()
    })
    .await
    .unwrap();
    let (iconed, _) = event(&mut status).await;
    assert_eq!(
        iconed,
        BackendStatus {
            icon: Some("server".into()),
            ..renamed
        }
    );
    set(BackendIdentityParams {
        clear_name: true,
        clear_icon: true,
        ..BackendIdentityParams::default()
    })
    .await
    .unwrap();
    let (cleared, _) = event(&mut status).await;
    assert_eq!(cleared, first);
}
