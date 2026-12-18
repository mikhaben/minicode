use minicode_protocol::sessions::{
    Block, NoticeKind, QueuePause, QueueStatus, SessionStatus, SessionsCreate, SessionsEditLastTurn,
};
use serde_json::json;

use super::{Flow, Follower, command, send};
use crate::support::daemon::{Daemon, wait_for_file};
use crate::support::fake::{Fake, stdin};

const BEFORE_REWIND: &str = "sessions.edit.before_rewind";

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_daemon_gives_an_edit_back_paused_and_sends_nothing() {
    let pi = Fake::new("pi", &["pi/edit-held.jsonl"]).with_catalog("pi/catalog.jsonl");
    let mut options = pi.options();
    options
        .env
        .push(("MINICODE_TEST_PAUSE".to_owned(), BEFORE_REWIND.to_owned()));
    let daemon = Daemon::start(options);
    let project_dir = daemon.sandbox().root().join("project");
    std::fs::create_dir(&project_dir).unwrap();
    let mut flow = Flow {
        daemon,
        fake: pi,
        project_dir,
    };
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let params = json!({ "projectId": project.id, "harness": "pi",
        "model": "pi:openai/gpt-5", "runtimeMode": "supervised" });
    let id = command::<SessionsCreate>(&client, "create", params)
        .await
        .unwrap()
        .session_id;
    let mut follower = Follower::new(&client, &id).await;
    send(&client, "first", &id, "Original").await.unwrap();
    follower
        .until("the first turn settles", |value| {
            value.status == SessionStatus::Idle && value.session.blocks.len() >= 2
        })
        .await;
    let params = json!({ "sessionId": id, "text": "Replacement" });
    command::<SessionsEditLastTurn>(&client, "edit", params)
        .await
        .unwrap();
    wait_for_file(
        &flow
            .daemon
            .sandbox()
            .root()
            .join(format!("pause/{BEFORE_REWIND}.reached")),
    );
    drop(follower);
    drop(client);
    flow.daemon.kill9();

    flow.daemon.restart();
    let client = flow.daemon.connect_desktop(None).await;
    let follower = Follower::new(&client, &id).await;
    let value = &follower.value;
    let Block::User(first) = &*value.session.blocks[0] else {
        panic!("{:?}", value.session.blocks);
    };
    assert_eq!(first.text, "Original");
    assert!(
        matches!(&*value.session.blocks[1], Block::Assistant(reply) if reply.text == "Done."),
        "{:?}",
        value.session.blocks
    );
    assert!(
        matches!(&**value.session.blocks.last().unwrap(), Block::System(system)
            if system.notice == Some(NoticeKind::Error)),
        "{:?}",
        value.session.blocks
    );
    assert_eq!(value.status, SessionStatus::Idle);
    assert_eq!(value.session.queued_messages[0].text, "Replacement");
    assert_eq!(value.session.queue_status, Some(QueueStatus::Paused));
    assert_eq!(value.session.queue_pause, Some(QueuePause::Edit));
    assert_eq!(flow.fake.starts().len(), 1, "boot opened a process");
    assert!(
        !stdin(&flow.fake.log())
            .iter()
            .any(|line| line.to_string().contains("Continue from where")),
        "boot sent a continue"
    );
}
