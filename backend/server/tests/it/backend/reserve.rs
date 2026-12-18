use minicode_client::CallError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::backend::{
    BackendReleaseUpdate, BackendReserveUpdate, BackendStatusTopic, NoParams, ReleaseUpdateResult,
    ReserveDeclined, ReserveUpdateParams, ReserveUpdateResult, RunningWork,
};

use super::{event, snapshot};
use crate::support::catalogs::StartupCatalogs;
use crate::support::daemon::{Daemon, DaemonOptions, TestClient};

const BUILD: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const NEXT_BUILD: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

async fn reserve(client: &TestClient, build_id: &str) -> Result<ReserveUpdateResult, CallError> {
    client
        .call::<BackendReserveUpdate>(ReserveUpdateParams {
            build_id: build_id.to_owned(),
        })
        .await
}

#[track_caller]
fn assert_refused(result: Result<impl std::fmt::Debug, CallError>, code: ErrorCode) {
    match result {
        Err(CallError::Server(error)) => assert_eq!(error.code, code, "{error:?}"),
        other => panic!("expected {code:?}, got {other:?}"),
    }
}

#[tokio::test]
async fn reserve_and_release_answer_as_the_fence_decides() {
    let catalogs = StartupCatalogs::new();
    let daemon = Daemon::start(catalogs.options(DaemonOptions::default()));
    let client = daemon.connect().await;
    catalogs.started().await;
    let held = reserve(&client, BUILD).await.unwrap();
    assert!(!held.reserved, "{held:?}");
    assert_eq!(held.reason, Some(ReserveDeclined::RunningWork));
    assert_eq!(held.running.unwrap().kinds.get("catalog"), Some(&4));
    assert_eq!(
        held.holders
            .iter()
            .filter(|holder| holder.kind == "catalog" && !holder.label.is_empty())
            .count(),
        4,
        "{:?}",
        held.holders
    );
    catalogs.settle(&daemon, &client).await;
    let mut status = client
        .subscribe::<BackendStatusTopic>(NoParams {})
        .await
        .unwrap();
    assert!(!snapshot(&mut status).await.0.update_reserved);

    assert_eq!(
        reserve(&client, BUILD).await.unwrap(),
        ReserveUpdateResult {
            reserved: true,
            reason: None,
            running: None,
            holders: Vec::new(),
        }
    );
    assert!(event(&mut status).await.0.update_reserved);
    assert_eq!(
        reserve(&client, NEXT_BUILD).await.unwrap(),
        ReserveUpdateResult {
            reserved: false,
            reason: Some(ReserveDeclined::AlreadyReserved),
            running: Some(RunningWork::default()),
            holders: Vec::new(),
        }
    );

    assert_eq!(
        client
            .call::<BackendReleaseUpdate>(NoParams {})
            .await
            .unwrap(),
        ReleaseUpdateResult { released: true }
    );
    assert!(!event(&mut status).await.0.update_reserved);
    assert!(reserve(&client, NEXT_BUILD).await.unwrap().reserved);
    client
        .call::<BackendReleaseUpdate>(NoParams {})
        .await
        .unwrap();

    let upper = BUILD.to_uppercase();
    let short = &BUILD[1..];
    let long = format!("{BUILD}0");
    let not_hex = BUILD.replace('0', "g");
    for bad in ["", upper.as_str(), short, long.as_str(), not_hex.as_str()] {
        assert_refused(reserve(&client, bad).await, ErrorCode::BadRequest);
    }

    let webview = daemon.connect_webview("tauri://localhost").await.unwrap();
    assert_refused(reserve(&webview, BUILD).await, ErrorCode::Forbidden);
    assert_refused(
        webview.call::<BackendReleaseUpdate>(NoParams {}).await,
        ErrorCode::Forbidden,
    );
    assert!(reserve(&client, BUILD).await.unwrap().reserved);
}

#[tokio::test]
async fn a_reservation_goes_with_the_connection_that_made_it() {
    let catalogs = StartupCatalogs::new();
    let daemon = Daemon::start(catalogs.options(DaemonOptions::default()));
    let watcher = daemon.connect().await;
    catalogs.settle(&daemon, &watcher).await;
    let mut status = watcher
        .subscribe::<BackendStatusTopic>(NoParams {})
        .await
        .unwrap();
    assert!(!snapshot(&mut status).await.0.update_reserved);
    let installer = daemon.connect().await;
    assert!(reserve(&installer, BUILD).await.unwrap().reserved);
    assert!(event(&mut status).await.0.update_reserved);
    drop(installer);
    assert!(!event(&mut status).await.0.update_reserved);
    assert!(reserve(&watcher, NEXT_BUILD).await.unwrap().reserved);
}
