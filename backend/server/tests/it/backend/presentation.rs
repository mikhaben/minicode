use minicode_protocol::presentation::{
    PresentationIntent, PresentationIntents, PresentationIntentsParams, SessionViewParams,
};
use serde_json::json;

use super::{event, snapshot};
use crate::flow::agents::{cli, operator_turn, release};
use crate::flow::{Flow, create};
use crate::support::fake::Fake;

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_focus_reaches_presentation_subscribers() {
    let fake = Fake::claude(&["agents/operator.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", "agents.operator_turn")]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (_operator, env) = operator_turn(&flow, &client, &project).await;
    let other = create(&client, "create-other", &project).await;
    let mut intents = client
        .subscribe::<PresentationIntents>(PresentationIntentsParams::default())
        .await
        .unwrap();
    snapshot(&mut intents).await;

    let (focused, ok) = cli(
        &flow,
        &env,
        "sessions.focus",
        json!({ "sessionId": other }),
        None,
    )
    .await;
    assert!(ok, "{focused}");
    let (intent, _) = event(&mut intents).await;
    assert_eq!(
        intent,
        PresentationIntent::FocusSession(SessionViewParams { session_id: other })
    );
    release(&flow, "agents.operator_turn");
}
