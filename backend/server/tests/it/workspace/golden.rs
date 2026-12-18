use futures::FutureExt;
use minicode_client::Step;
use minicode_protocol::backend::{
    ClientReply, ClientRequestsTopic, ClientRespond, ClientRespondParams, NoParams,
    PendingClientRequest,
};
use minicode_protocol::sessions::{ProjectsOpen, ProjectsOpenParams};
use minicode_protocol::worktrees::{
    WorktreeReservationsParams, WorktreesCheckRemove, WorktreesCreate, WorktreesCreateParams,
    WorktreesList, WorktreesListParams, WorktreesRemove, WorktreesRemoveParams,
    WorktreesReservations,
};
use serde_json::{Value, json};

use super::fixtures::Repository;
use crate::support::daemon::{Daemon, DaemonOptions, TestClient, TestSubscription};
use crate::support::golden::{Mirror, Recorder, assert_golden};

async fn asked(requests: &mut TestSubscription<ClientRequestsTopic>) -> Vec<PendingClientRequest> {
    loop {
        if let Step::Event { data, .. } = requests.next().await
            && !data.requests.is_empty()
        {
            return data.requests;
        }
    }
}

async fn answer(desktop: &TestClient, request: &PendingClientRequest, blockers: Value) {
    desktop
        .call::<ClientRespond>(ClientRespondParams {
            request_id: request.request_id.clone(),
            reply: ClientReply::Result(json!({ "blockers": blockers })),
        })
        .await
        .unwrap();
}

fn removal(project_id: &str, path: &str) -> WorktreesRemoveParams {
    WorktreesRemoveParams {
        project_id: project_id.to_owned(),
        path: path.to_owned(),
        force: None,
        keep_sessions: None,
        app: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn worktree_remove() {
    let repository = Repository::new().await;
    repository.write("file", "initial\n");
    repository.commit_all("initial").await;
    let daemon = Daemon::start(DaemonOptions {
        env: repository.daemon_env(),
    });
    let recorder = Recorder::new();
    let root = daemon.sandbox().root().to_owned();
    for (path, name) in [(&root, "<root>"), (&repository.root, "<repo>")] {
        recorder.alias(&path.display().to_string(), name);
        recorder.alias(&path.canonicalize().unwrap().display().to_string(), name);
    }
    let setup = daemon.connect().await;
    let project = setup
        .call::<ProjectsOpen>(ProjectsOpenParams {
            app: None,
            cwd: repository.root.display().to_string(),
        })
        .await
        .unwrap()
        .id;
    let mut trees = Vec::new();
    for branch in ["first", "second"] {
        let created = setup
            .call::<WorktreesCreate>(WorktreesCreateParams {
                project_id: project.clone(),
                branch: branch.to_owned(),
                base: None,
                existing: None,
                cwd: None,
                app: None,
            })
            .await
            .unwrap();
        trees.push(created.worktree.path);
    }
    let listed = setup
        .call::<WorktreesList>(WorktreesListParams {
            project_id: project.clone(),
            app: None,
        })
        .await
        .unwrap();
    let worktrees_root = listed.default_root.unwrap();
    recorder.alias(&worktrees_root, "<worktrees>");
    let canonical_root = std::path::Path::new(&worktrees_root)
        .canonicalize()
        .unwrap();
    recorder.alias(&canonical_root.display().to_string(), "<worktrees>");

    recorder.step("follow the reservations");
    let follower = Mirror::default();
    let watcher = daemon.connect_observed(follower.observer()).await;
    let _reservations = watcher
        .subscribe::<WorktreesReservations>(WorktreeReservationsParams {})
        .await
        .unwrap();
    follower.flush(&recorder, 1).await;
    let desk = Mirror::default();
    let desktop = daemon.connect_desktop(Some(desk.observer())).await;
    let mut requests = desktop
        .subscribe::<ClientRequestsTopic>(NoParams {})
        .await
        .unwrap();
    desk.flush(&recorder, 1).await;
    let client = daemon.connect_observed(recorder.observer()).await;

    recorder.step("check the first worktree");
    let checked = client
        .call::<WorktreesCheckRemove>(removal(&project, &trees[0]))
        .await
        .unwrap();
    assert!(checked.removed, "{checked:?}");

    recorder.step("remove it while the desktop has no editor there");
    let mut removing = client
        .call::<WorktreesRemove>(removal(&project, &trees[0]))
        .boxed();
    assert!(futures::poll!(&mut removing).is_pending());
    let pending = asked(&mut requests).await;
    follower.flush(&recorder, 1).await;
    answer(&desktop, &pending[0], json!([])).await;
    let removed = removing.await.unwrap();
    assert!(removed.removed, "{removed:?}");
    follower.flush(&recorder, 1).await;
    desk.flush(&recorder, 3).await;

    recorder.step("remove the second while an editor is open in it");
    let mut removing = client
        .call::<WorktreesRemove>(removal(&project, &trees[1]))
        .boxed();
    assert!(futures::poll!(&mut removing).is_pending());
    let pending = asked(&mut requests).await;
    follower.flush(&recorder, 1).await;
    let file = format!("{}/file", trees[1]);
    answer(
        &desktop,
        &pending[0],
        json!([{ "kind": "editor", "path": file, "detail": "file (unsaved)" }]),
    )
    .await;
    let refused = removing.await.unwrap();
    assert!(!refused.removed, "{refused:?}");
    follower.flush(&recorder, 1).await;
    desk.flush(&recorder, 3).await;

    drop(client);
    assert_golden("workspace", "worktree_remove_g7", &recorder);
}
