use minicode_protocol::sessions::{
    SessionTopic, SessionTopicParams, SessionView, SessionsListParams, SessionsListTopic,
};

use super::{Flow, Follower, create, idle, send, texts};
use crate::support::golden::{Recorder, assert_golden};

#[tokio::test(flavor = "multi_thread")]
async fn claude_first_turn() {
    let flow = Flow::start(&["flow/turn.jsonl"]);
    let recorder = Recorder::new();
    let root = flow.daemon.sandbox().root();
    recorder.alias(&root.display().to_string(), "<root>");
    let real = root.canonicalize().unwrap();
    recorder.alias(&real.display().to_string(), "<root>");
    recorder.step("connect");
    let client = flow.daemon.connect_observed(recorder.observer()).await;
    let watcher = flow.daemon.connect().await;

    recorder.step("open the project");
    let project = flow.open_project(&client).await;
    recorder.step("create a Claude session");
    let session = create(&client, "create-1", &project).await;
    let mut follower = Follower::new(&watcher, &session).await;
    recorder.step("send a prompt");
    send(&client, "send-1", &session, "Say hello")
        .await
        .unwrap();
    follower
        .until("the turn to settle idle with the reply", |value| {
            idle(value) && texts(value, "assistant") == ["Hello, world."]
        })
        .await;

    recorder.step("read the transcript");
    let params = SessionTopicParams {
        app: None,
        session_id: session.clone(),
        view: SessionView::Full,
        window: None,
    };
    let mut transcript = client.subscribe::<SessionTopic>(params).await.unwrap();
    transcript.next().await;
    drop(transcript);
    recorder
        .wait_for("the transcript's end", 1, |frame| frame["t"] == "end")
        .await;

    recorder.step("list the project's sessions");
    let params = SessionsListParams {
        app: None,
        project_id: project.id.clone(),
        accept_unchanged: None,
        filter: None,
        known: None,
    };
    let mut list = client.subscribe::<SessionsListTopic>(params).await.unwrap();
    list.next().await;
    drop(list);
    recorder
        .wait_for("the list's end", 2, |frame| frame["t"] == "end")
        .await;

    assert_golden("flow", "claude_first_turn_g7", &recorder);
}
