use minicode_client::Step;
use minicode_protocol::text_runs::{TextCancel, TextRun, TextRunRef, TextRunStatus, TextRunTopic};
use serde_json::{Value, json};

use crate::flow::{Flow, command};
use crate::support::daemon::{TestClient, wait_for_file};
use crate::support::fake::Fake;
use crate::support::golden::{Recorder, assert_golden};

const HELD: &str = "text_runs.golden.held";

async fn read_run(client: &TestClient, recorder: &Recorder, ends: &mut usize, run_id: &str) {
    let params = TextRunRef {
        run_id: run_id.to_owned(),
    };
    let mut view = client.subscribe::<TextRunTopic>(params).await.unwrap();
    view.next().await;
    drop(view);
    *ends += 1;
    recorder
        .wait_for("the subscription's end", *ends, |frame| frame["t"] == "end")
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn claude_v2() {
    let fake = Fake::claude(&[]).with_text_runs(&["text_runs/review.jsonl"]);
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", HELD)]);
    let recorder = Recorder::new();
    let root = flow.daemon.sandbox().root().to_owned();
    recorder.alias(&root.display().to_string(), "<root>");
    let real = root.canonicalize().unwrap();
    recorder.alias(&real.display().to_string(), "<root>");
    recorder.step("connect");
    let client = flow.daemon.connect_observed(recorder.observer()).await;
    let watcher = flow.daemon.connect().await;
    let mut ends = 0;

    recorder.step("open the project");
    let project = flow.open_project(&client).await;

    recorder.step("queue a run the fake holds open");
    let review = json!({ "harness": "claude", "cwd": project.cwd, "prompt": "Review the design",
        "purpose": "review" });
    command::<TextRun>(&client, "run-1", review.clone())
        .await
        .unwrap();
    wait_for_file(&root.join("pause").join(format!("{HELD}.reached")));
    recorder.step("read the held run");
    read_run(&client, &recorder, &mut ends, "run-1").await;

    recorder.step("queue a run behind it");
    let branch = json!({ "harness": "claude", "cwd": project.cwd, "prompt": "Name this branch",
        "purpose": "branch" });
    command::<TextRun>(&client, "run-2", branch).await.unwrap();
    read_run(&client, &recorder, &mut ends, "run-2").await;
    recorder.step("cancel the queued run");
    client
        .call::<TextCancel>(TextRunRef {
            run_id: "run-2".to_owned(),
        })
        .await
        .unwrap();
    read_run(&client, &recorder, &mut ends, "run-2").await;

    recorder.step("send the first request again");
    command::<TextRun>(&client, "run-1", review.clone())
        .await
        .unwrap();
    recorder.step("reuse its id for another prompt");
    let mut other: Value = review;
    other["prompt"] = json!("Review the tests");
    command::<TextRun>(&client, "run-1", other)
        .await
        .unwrap_err();

    std::fs::write(root.join("pause").join(format!("{HELD}.release")), b"").unwrap();
    let params = TextRunRef {
        run_id: "run-1".to_owned(),
    };
    let mut follow = watcher.subscribe::<TextRunTopic>(params).await.unwrap();
    loop {
        match follow.next().await {
            Step::Snapshot { data, .. } | Step::Event { data, .. }
                if data.status == TextRunStatus::Done =>
            {
                break;
            }
            Step::Snapshot { .. } | Step::Event { .. } => {}
            other => panic!("the run's subscription ended with {other:?}"),
        }
    }
    recorder.step("read the finished run");
    read_run(&client, &recorder, &mut ends, "run-1").await;
    recorder.step("cancel the finished run");
    client
        .call::<TextCancel>(TextRunRef {
            run_id: "run-1".to_owned(),
        })
        .await
        .unwrap();

    assert_eq!(
        flow.fake.text_starts().len(),
        1,
        "the cancelled run started"
    );
    assert!(flow.fake.starts().is_empty());
    assert_golden("text_runs", "claude_v2_g7", &recorder);
}
