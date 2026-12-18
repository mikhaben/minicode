use minicode_client::CallError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::AppId;
use minicode_protocol::context::{CommandsList, CommandsListParams};

use crate::flow::{Flow, create};
use crate::support::daemon::TestClient;

async fn commands(client: &TestClient, session: &str) -> Result<usize, CallError> {
    let params = CommandsListParams {
        app: None,
        session_id: session.to_owned(),
    };
    client
        .call::<CommandsList>(params)
        .await
        .map(|listed| listed.len())
}

#[tokio::test(flavor = "multi_thread")]
async fn another_apps_session_commands_are_not_found() {
    let flow = Flow::start(&[]);
    let minicode = flow.daemon.connect().await;
    let project = flow.open_project(&minicode).await;
    let session = create(&minicode, "create-1", &project).await;
    commands(&minicode, &session).await.unwrap();

    let minibot = flow.daemon.connect_app(AppId::new("minibot")).await;
    let missing = "00000000-0000-7000-8000-000000000000";
    let (Err(CallError::Server(foreign)), Err(CallError::Server(absent))) = (
        commands(&minibot, &session).await,
        commands(&minibot, missing).await,
    ) else {
        panic!("another app's session answered its commands");
    };
    assert_eq!(foreign.code, ErrorCode::NotFound);
    assert_eq!(foreign.message.replace(&session, missing), absent.message);
}
