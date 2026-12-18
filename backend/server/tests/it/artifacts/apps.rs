use std::time::Duration;

use minicode_client::CallError;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::AppId;
use minicode_protocol::artifacts::{
    ArtifactIdParams, ArtifactsGet, ArtifactsList, ArtifactsListParams,
};

use crate::flow::{Flow, create};
use crate::support::daemon::TestClient;

const MINIBOT: AppId = AppId::new("minibot");

fn refused<T: std::fmt::Debug>(answer: Result<T, CallError>) -> BackendError {
    match answer {
        Err(CallError::Server(error)) => error,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

async fn listed(client: &TestClient, session: &str) -> usize {
    let params = ArtifactsListParams {
        app: None,
        session_id: session.to_owned(),
    };
    client
        .call::<ArtifactsList>(params)
        .await
        .unwrap()
        .artifacts
        .len()
}

async fn get(client: &TestClient, id: &str) -> Result<(), CallError> {
    let params = ArtifactIdParams {
        app: None,
        id: id.to_owned(),
    };
    client.call::<ArtifactsGet>(params).await.map(drop)
}

#[tokio::test(flavor = "multi_thread")]
async fn another_apps_artifacts_are_not_found() {
    let flow = Flow::start(&[]);
    let minicode = flow.daemon.connect().await;
    let project = flow.open_project(&minicode).await;
    let session = create(&minicode, "create-1", &project).await;
    {
        let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
        db.busy_timeout(Duration::from_secs(5)).unwrap();
        db.execute(
            "INSERT INTO artifacts (id, session_id, kind, title, body, source_cwd, created_at, \
             updated_at) VALUES ('report', ?1, 'document', 'Report', '# Report', NULL, 1, 1)",
            [&session],
        )
        .unwrap();
    }
    assert_eq!(listed(&minicode, &session).await, 1);
    get(&minicode, "report").await.unwrap();

    let minibot = flow.daemon.connect_app(MINIBOT).await;
    assert_eq!(listed(&minibot, &session).await, 0);
    let foreign = refused(get(&minibot, "report").await);
    let absent = refused(get(&minibot, "gone").await);
    assert_eq!(foreign.code, ErrorCode::NotFound);
    assert_eq!(foreign.message.replace("report", "gone"), absent.message);
}
