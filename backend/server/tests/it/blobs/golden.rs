use minicode_protocol::blobs::{BlobReadParams, BlobsRead, BlobsUpload};
use minicode_protocol::sessions::{SessionTopic, SessionTopicParams, SessionView, SessionsSend};
use serde_json::json;

use super::chunk;
use crate::flow::{Flow, Follower, command, create, idle, texts};
use crate::support::golden::{Recorder, assert_golden};

const IMAGE: &[u8] = b"\x89PNG\r\n\x1a\ngolden-image";
const IMAGE_ID: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const PARTIAL_ID: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";

#[tokio::test(flavor = "multi_thread")]
async fn attachments() {
    let flow = Flow::start(&["blobs/image_turn.jsonl"]);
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

    recorder.step("upload the image in chunks, one sent twice");
    for (offset, end) in [(0, 8), (0, 8), (8, 16), (16, 20)] {
        let part = chunk(IMAGE_ID, offset, 20, &IMAGE[offset as usize..end]);
        client.call::<BlobsUpload>(part).await.unwrap();
    }

    recorder.step("read it back in two pieces");
    let mut offset = 0;
    for length in [Some(12), None] {
        let params = BlobReadParams {
            app: None,
            id: IMAGE_ID.to_owned(),
            offset,
            length,
        };
        offset = client.call::<BlobsRead>(params).await.unwrap().offset;
    }

    recorder.step("send it on a turn");
    let params = json!({ "sessionId": session, "text": "What is in this picture?",
        "attachments": [{ "blobId": IMAGE_ID, "name": "shot.png", "mimeType": "image/png",
            "kind": "image", "size": 20 }] });
    command::<SessionsSend>(&client, "send-1", params)
        .await
        .unwrap();
    follower
        .until("the turn to settle idle with the reply", |value| {
            idle(value) && texts(value, "assistant") == ["A tiny PNG."]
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

    recorder.step("read a blob that is still uploading");
    client
        .call::<BlobsUpload>(chunk(PARTIAL_ID, 0, 20, &IMAGE[..8]))
        .await
        .unwrap();
    let params = BlobReadParams {
        app: None,
        id: PARTIAL_ID.to_owned(),
        offset: 0,
        length: None,
    };
    client.call::<BlobsRead>(params).await.unwrap_err();

    assert_golden("blobs", "attachments_g7", &recorder);
}
