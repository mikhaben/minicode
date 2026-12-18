use minicode_protocol::AppId;
use minicode_protocol::checkpoints::{
    CheckpointFileParams, CheckpointLocation, CheckpointSelection, CheckpointsFileDiff,
    CheckpointsKeep, CheckpointsStatus, CheckpointsUndo,
};
use minicode_protocol::sessions::{ProjectsOpen, ProjectsOpenParams, SessionStatus};

use super::golden::{WRITE, fill_repository};
use crate::flow::{Follower, create, send};
use crate::support::daemon::{Daemon, wait_for_file};
use crate::support::fake::Fake;
use crate::workspace::fixtures::Repository;

#[tokio::test(flavor = "multi_thread")]
async fn another_apps_checkpoint_view_is_not_found() {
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
    let daemon = Daemon::start(options);
    let root = daemon.sandbox().root().to_owned();
    let minicode = daemon.connect().await;
    let opened = repository.root.display().to_string();
    let project = minicode
        .call::<ProjectsOpen>(ProjectsOpenParams {
            cwd: opened,
            app: None,
        })
        .await
        .unwrap();
    let cwd = project.cwd.clone();
    let session = create(&minicode, "create", &project).await;
    let mut follower = Follower::new(&minicode, &session).await;
    send(&minicode, "edit", &session, "Edit the files")
        .await
        .unwrap();
    let pause = root.join("pause");
    wait_for_file(&pause.join(format!("{WRITE}.reached")));
    repository.write("a.txt", "agent-a\n");
    repository.write("new.txt", "created\n");
    std::fs::write(pause.join(format!("{WRITE}.release")), b"").unwrap();
    follower
        .until("the turn settles with its review", |value| {
            value.status == SessionStatus::Idle
                && value
                    .checkpoint
                    .as_ref()
                    .is_some_and(|status| status.files.len() == 2)
        })
        .await;

    let location = |session_id: &str| CheckpointLocation {
        app: None,
        session_id: session_id.to_owned(),
        cwd: cwd.clone(),
    };
    let selection = |relative: Option<&str>| CheckpointSelection {
        app: None,
        session_id: session.clone(),
        cwd: cwd.clone(),
        relative: relative.map(str::to_owned),
        expected_revision: None,
    };
    let diff_of = |session_id: &str| CheckpointFileParams {
        app: None,
        session_id: session_id.to_owned(),
        cwd: cwd.clone(),
        relative: "a.txt".to_owned(),
    };
    let minibot = daemon.connect_app(AppId::new("minibot")).await;
    let missing = "00000000-0000-7000-8000-000000000000";
    let status = |id| minibot.call::<CheckpointsStatus>(location(id));
    assert_eq!(
        status(&session).await.unwrap(),
        status(missing).await.unwrap()
    );
    let foreign = minibot.call::<CheckpointsFileDiff>(diff_of(&session)).await;
    let absent = minibot.call::<CheckpointsFileDiff>(diff_of(missing)).await;
    let (
        Err(minicode_client::CallError::Server(foreign)),
        Err(minicode_client::CallError::Server(absent)),
    ) = (foreign, absent)
    else {
        panic!("another app's checkpoint answered its diff");
    };
    assert_eq!(foreign.reason.as_deref(), Some("no_checkpoint"));
    assert_eq!(
        (foreign.code, foreign.message),
        (absent.code, absent.message)
    );
    let undone = minibot
        .call::<CheckpointsUndo>(selection(Some("a.txt")))
        .await
        .unwrap();
    assert!(undone.files.is_empty());
    let kept = minibot
        .call::<CheckpointsKeep>(selection(None))
        .await
        .unwrap();
    assert!(kept.files.is_empty());

    assert_eq!(repository.read("a.txt"), "agent-a\n");
    let own = minicode
        .call::<CheckpointsStatus>(location(&session))
        .await
        .unwrap();
    assert_eq!(own.files.len(), 2, "{own:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn undo_of_a_claude_edit_restores_the_file() {
    const ORIGINAL: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\n";
    let repository = Repository::new().await;
    repository.write("a.txt", ORIGINAL);
    repository.commit_all("initial").await;
    let fake = Fake::claude(&["checkpoints/edit_undo.jsonl"]);
    let real = repository.root.canonicalize().unwrap();
    fill_repository(&fake, &real);
    let mut options = fake.options();
    options.env.extend(repository.daemon_env());
    options
        .env
        .push(("MINICODE_TEST_PAUSE".into(), WRITE.into()));
    let daemon = Daemon::start(options);
    let pause = daemon.sandbox().root().join("pause");
    let client = daemon.connect().await;
    let opened = repository.root.display().to_string();
    let project = client
        .call::<ProjectsOpen>(ProjectsOpenParams {
            cwd: opened,
            app: None,
        })
        .await
        .unwrap();
    let session = create(&client, "create", &project).await;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "edit", &session, "Edit the file")
        .await
        .unwrap();
    wait_for_file(&pause.join(format!("{WRITE}.reached")));
    repository.write("a.txt", &ORIGINAL.replace("two", "TWO"));
    std::fs::write(pause.join(format!("{WRITE}.release")), b"").unwrap();
    let settled = follower
        .until("the turn settles with its review", |value| {
            value.status == SessionStatus::Idle
                && value
                    .checkpoint
                    .as_ref()
                    .is_some_and(|status| status.files.len() == 1)
        })
        .await
        .clone();
    let review = settled.checkpoint.unwrap();
    assert_eq!(review.files[0].undo_block, None, "{review:?}");

    let left = client
        .call::<CheckpointsUndo>(CheckpointSelection {
            app: None,
            session_id: session.clone(),
            cwd: project.cwd.clone(),
            relative: None,
            expected_revision: Some(review.revision),
        })
        .await
        .unwrap();
    assert!(left.files.is_empty(), "{left:?}");
    assert_eq!(repository.read("a.txt"), ORIGINAL);
}
