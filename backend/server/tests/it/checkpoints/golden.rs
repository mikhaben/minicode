use std::path::Path;

use minicode_protocol::checkpoints::{
    CheckpointFileParams, CheckpointLocation, CheckpointSelection, CheckpointsFileDiff,
    CheckpointsKeep, CheckpointsStatus, CheckpointsUndo,
};
use minicode_protocol::sessions::{
    ProjectsOpen, ProjectsOpenParams, SessionStatus, SessionTopic, SessionTopicParams, SessionView,
};

use crate::flow::{Follower, create, send};
use crate::support::daemon::{Daemon, wait_for_file};
use crate::support::fake::Fake;
use crate::support::golden::{Recorder, assert_golden};
use crate::workspace::fixtures::Repository;

pub(super) const WRITE: &str = "checkpoints.review.write";

pub(super) fn fill_repository(fake: &Fake, root: &Path) {
    let path = fake.scenario_path(1);
    let quoted = serde_json::to_string(&root.display().to_string()).unwrap();
    let escaped = &quoted[1..quoted.len() - 1];
    let filled = std::fs::read_to_string(&path)
        .unwrap()
        .replace("$REPO", escaped);
    std::fs::write(path, filled).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn review_v3_d269() {
    let repository = Repository::new().await;
    repository.write("a.txt", "alpha\n");
    repository.commit_all("initial").await;
    let fake = Fake::claude(&["checkpoints/review.jsonl"]);
    let real = repository.root.canonicalize().unwrap();
    fill_repository(&fake, &real);
    let mut options = fake.options();
    options.env.extend(repository.daemon_env());
    options
        .env
        .push(("MINICODE_TEST_PAUSE".into(), WRITE.into()));
    let mut daemon = Daemon::start(options);
    let recorder = Recorder::new();
    let root = daemon.sandbox().root().to_owned();
    for (path, name) in [(&root, "<root>"), (&repository.root, "<repo>")] {
        recorder.alias(&path.display().to_string(), name);
        recorder.alias(&path.canonicalize().unwrap().display().to_string(), name);
    }
    let folder: String = real
        .display()
        .to_string()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    recorder.alias(&folder, "<repo-folder>");
    recorder.step("connect");
    let client = daemon.connect_observed(recorder.observer()).await;
    let watcher = daemon.connect().await;
    let opened = repository.root.display().to_string();

    recorder.step("open the repository");
    let project = client
        .call::<ProjectsOpen>(ProjectsOpenParams {
            cwd: opened,
            app: None,
        })
        .await
        .unwrap();
    assert_eq!(project.cwd, real.display().to_string());
    let cwd = project.cwd.clone();
    recorder.step("create a session");
    let session = create(&client, "create", &project).await;
    let mut follower = Follower::new(&watcher, &session).await;

    recorder.step("edit two files in one turn");
    send(&client, "edit", &session, "Edit the files")
        .await
        .unwrap();
    let pause = root.join("pause");
    wait_for_file(&pause.join(format!("{WRITE}.reached")));
    repository.write("a.txt", "agent-a\n");
    repository.write("new.txt", "created\n");
    std::fs::write(pause.join(format!("{WRITE}.release")), b"").unwrap();
    let settled = follower
        .until("the turn settles with its review", |value| {
            value.status == SessionStatus::Idle
                && value
                    .checkpoint
                    .as_ref()
                    .is_some_and(|status| status.files.len() == 2)
        })
        .await
        .clone();
    assert!(
        settled
            .checkpoint
            .unwrap()
            .files
            .iter()
            .all(|file| file.undoable)
    );

    recorder.step("read the session's review");
    let params = SessionTopicParams {
        app: None,
        session_id: session.clone(),
        view: SessionView::Full,
        window: None,
    };
    let mut topic = client.subscribe::<SessionTopic>(params).await.unwrap();
    topic.next().await;
    drop(topic);
    recorder
        .wait_for("the session read's end", 1, |frame| frame["t"] == "end")
        .await;

    let location = CheckpointLocation {
        app: None,
        session_id: session.clone(),
        cwd: cwd.clone(),
    };
    let selection = |relative: Option<&str>| CheckpointSelection {
        app: None,
        session_id: session.clone(),
        cwd: cwd.clone(),
        relative: relative.map(str::to_owned),
        expected_revision: None,
    };
    let diff_of = |relative: &str| CheckpointFileParams {
        app: None,
        session_id: session.clone(),
        cwd: cwd.clone(),
        relative: relative.to_owned(),
    };
    recorder.step("status");
    let status = client.call::<CheckpointsStatus>(location.clone()).await;
    assert_eq!(status.unwrap().files.len(), 2);
    recorder.step("file diff");
    let diff = client.call::<CheckpointsFileDiff>(diff_of("a.txt")).await;
    let diff = diff.unwrap();
    assert_eq!(
        (diff.original.as_str(), diff.current.as_str()),
        ("alpha\n", "agent-a\n")
    );
    recorder.step("keep the created file");
    let kept = client
        .call::<CheckpointsKeep>(selection(Some("new.txt")))
        .await;
    assert_eq!(kept.unwrap().files.len(), 1);
    recorder.step("undo the edited file");
    let undone = client
        .call::<CheckpointsUndo>(selection(Some("a.txt")))
        .await;
    assert!(undone.unwrap().files.is_empty());
    assert_eq!(repository.read("a.txt"), "alpha\n");
    assert_eq!(repository.read("new.txt"), "created\n");
    follower
        .until("the undo reaches the session", |value| {
            value
                .checkpoint
                .as_ref()
                .is_some_and(|status| status.files.is_empty())
        })
        .await;
    recorder.step("drop the checkpoint");
    let dropped = client.call::<CheckpointsKeep>(selection(None)).await;
    assert!(dropped.unwrap().files.is_empty());
    recorder.step("status after the drop");
    let status = client.call::<CheckpointsStatus>(location).await;
    assert!(status.unwrap().files.is_empty());
    recorder.step("refuse a diff without a checkpoint");
    let refused = client.call::<CheckpointsFileDiff>(diff_of("a.txt")).await;
    assert!(refused.is_err());
    recorder.step("refuse an invalid session id");
    let refused = client
        .call::<CheckpointsStatus>(CheckpointLocation {
            app: None,
            session_id: "../escape".to_owned(),
            cwd: cwd.clone(),
        })
        .await;
    assert!(refused.is_err());

    assert_golden("checkpoints", "review_v3_d269_g7", &recorder);
    daemon.stop();
}
