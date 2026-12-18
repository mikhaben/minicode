use minicode_client::{CallError, Step};
use minicode_protocol::AppId;
use minicode_protocol::organization::{PinsSet, PinsSetParams, PinsTopic, PinsTopicParams};
use minicode_protocol::sessions::SessionsDelete;
use serde_json::json;

use crate::flow::{Flow, command, create};
use crate::support::daemon::TestClient;

const MINIBOT: AppId = AppId::new("minibot");

async fn pin(client: &TestClient, session: &str, pinned: bool) -> Result<Vec<String>, CallError> {
    client
        .call::<PinsSet>(PinsSetParams {
            session_id: session.to_owned(),
            pinned,
            app: None,
        })
        .await
        .map(|view| view.session_ids)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pin_is_per_app_and_leaves_with_the_session() {
    let flow = Flow::start(&[]);
    let minicode = flow.daemon.connect().await;
    let minibot = flow.daemon.connect_app(MINIBOT).await;
    let project = flow.open_project(&minicode).await;
    let session = create(&minicode, "create-1", &project).await;
    let other = create(&minicode, "create-2", &project).await;
    let params = || PinsTopicParams {
        project_id: project.id.clone(),
        app: None,
    };
    let mut pins = minicode.subscribe::<PinsTopic>(params()).await.unwrap();
    let Step::Snapshot { data, .. } = pins.next().await else {
        panic!("expected the pins snapshot");
    };
    assert!(data.session_ids.is_empty());

    assert_eq!(
        pin(&minicode, &session, true).await.unwrap(),
        [session.as_str()]
    );
    assert_eq!(
        pin(&minicode, &session, true).await.unwrap(),
        [session.as_str()]
    );
    assert_eq!(pin(&minicode, &other, true).await.unwrap().len(), 2);
    let Step::Event { data, .. } = pins.next().await else {
        panic!("expected the first pin");
    };
    assert_eq!(data.session_ids, [session.as_str()]);
    let Step::Event { data, .. } = pins.next().await else {
        panic!("expected the second pin, the repeat sending nothing");
    };
    assert_eq!(data.session_ids.len(), 2);

    let mut theirs = minibot.subscribe::<PinsTopic>(params()).await.unwrap();
    let Step::Snapshot { data, .. } = theirs.next().await else {
        panic!("expected minibot's pins snapshot");
    };
    assert!(data.session_ids.is_empty());
    let refusal = |answer: Result<Vec<String>, CallError>| match answer {
        Err(CallError::Server(error)) => error,
        other => panic!("expected a refusal, got {other:?}"),
    };
    let foreign = refusal(pin(&minibot, &session, false).await);
    let absent = refusal(pin(&minibot, "no-such-session", false).await);
    assert_eq!(
        (foreign.code, foreign.reason.clone()),
        (absent.code, absent.reason)
    );
    assert_eq!(
        foreign.message.replace(&session, "no-such-session"),
        absent.message
    );

    let own = create(&minibot, "create-3", &project).await;
    assert_eq!(pin(&minibot, &own, true).await.unwrap(), [own.as_str()]);
    command::<SessionsDelete>(
        &minicode,
        "delete-1",
        json!({ "projectId": project.id, "sessionId": session }),
    )
    .await
    .unwrap();
    let Step::Event { data, .. } = pins.next().await else {
        panic!("expected the deleted session's pin to leave");
    };
    assert_eq!(data.session_ids, [other]);
}
