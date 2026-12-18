use super::fixtures::Repository;
use super::removal::daemon_with_worktree;
use minicode_protocol::sessions::SessionsCreate;
use minicode_protocol::worktrees::{
    WorktreesCheckRemove, WorktreesList, WorktreesListParams, WorktreesRemove,
    WorktreesRemoveParams,
};
use minicode_protocol::{AppId, ClientKind};
use serde_json::json;
use std::path::Path;

fn keeping(project: &str, path: &str) -> WorktreesRemoveParams {
    WorktreesRemoveParams {
        project_id: project.to_owned(),
        path: path.to_owned(),
        force: Some(true),
        keep_sessions: Some(true),
        app: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn each_app_sees_and_moves_only_its_own_sessions_in_a_worktree() {
    let repo = Repository::new().await;
    repo.write("file", "initial\n");
    repo.commit_all("initial").await;
    let (daemon, minicode, project, tree) = daemon_with_worktree(&repo, Vec::new()).await;
    let session = crate::flow::command::<SessionsCreate>(
        &minicode,
        "create-in-worktree",
        json!({ "projectId": project, "harness": "claude", "model": "claude:sonnet-5",
            "runtimeMode": "supervised", "worktreeCwd": tree }),
    )
    .await
    .unwrap()
    .session_id;
    let minibot = daemon
        .connect_as(ClientKind::Desktop, AppId::new("minibot"), Vec::new())
        .await;
    let listing = WorktreesListParams {
        project_id: project.clone(),
        app: None,
    };

    let listed = minibot
        .call::<WorktreesList>(listing.clone())
        .await
        .unwrap();
    let listed = serde_json::to_string(&listed).unwrap();
    assert!(!listed.contains(&session), "{listed}");
    let checked = minibot
        .call::<WorktreesCheckRemove>(keeping(&project, &tree))
        .await
        .unwrap();
    assert!(
        !serde_json::to_string(&checked).unwrap().contains(&session),
        "{checked:?}"
    );
    let refused = minibot
        .call::<WorktreesRemove>(keeping(&project, &tree))
        .await
        .unwrap();
    assert!(!refused.removed, "{refused:?}");
    assert!(
        !serde_json::to_string(&refused).unwrap().contains(&session),
        "{refused:?}"
    );
    assert!(Path::new(&tree).exists());

    let own = minicode.call::<WorktreesList>(listing).await.unwrap();
    let in_tree = own
        .worktrees
        .iter()
        .find(|listed| listed.path == tree)
        .unwrap();
    assert_eq!(in_tree.session_ids, std::slice::from_ref(&session));
    let removed = minicode
        .call::<WorktreesRemove>(keeping(&project, &tree))
        .await
        .unwrap();
    assert!(removed.removed, "{removed:?}");
    assert_eq!(removed.session_ids, Some(vec![session]));
}

async fn bridge(daemon: &crate::support::daemon::Daemon) -> minicode_client::Client {
    minicode_client::Client::connect(
        minicode_client::Endpoint::Socket(daemon.endpoint().socket),
        minicode_client::ClientOptions {
            id: format!("bridge-{}", uuid::Uuid::new_v4()),
            kind: ClientKind::Bridge,
            name: "relay".to_owned(),
            app: None,
            device: None,
            version: None,
            stamp: None,
            grant: None,
            features: Vec::new(),
            observer: None,
        },
    )
    .await
    .unwrap()
}

async fn relayed(
    bridge: &minicode_client::Client,
    method: &str,
    params: serde_json::Value,
) -> serde_json::Value {
    bridge
        .request(minicode_client::RawRequest {
            method: method.to_owned(),
            params,
            command_id: None,
            env: None,
        })
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relayed_worktree_call_sees_and_moves_only_its_stamped_apps_sessions() {
    let repo = Repository::new().await;
    repo.write("file", "initial\n");
    repo.commit_all("initial").await;
    let (daemon, minicode, project, tree) = daemon_with_worktree(&repo, Vec::new()).await;
    let session = crate::flow::command::<SessionsCreate>(
        &minicode,
        "create-in-worktree",
        json!({ "projectId": project, "harness": "claude", "model": "claude:sonnet-5",
            "runtimeMode": "supervised", "worktreeCwd": tree }),
    )
    .await
    .unwrap()
    .session_id;
    let relay = bridge(&daemon).await;
    let listing = |app: Option<&str>| match app {
        Some(app) => json!({ "projectId": project, "app": app }),
        None => json!({ "projectId": project }),
    };
    let removing = |app: Option<&str>| {
        let mut params = json!({ "projectId": project, "path": tree, "force": true,
            "keepSessions": true });
        if let Some(app) = app {
            params["app"] = json!(app);
        }
        params
    };

    for app in [Some("minibot"), None] {
        let listed = relayed(&relay, "worktrees.list", listing(app)).await;
        assert!(!listed.to_string().contains(&session), "{app:?}: {listed}");
        let refused = relayed(&relay, "worktrees.remove", removing(app)).await;
        assert_eq!(refused["removed"], json!(false), "{app:?}: {refused}");
        assert!(
            !refused.to_string().contains(&session),
            "{app:?}: {refused}"
        );
        assert!(Path::new(&tree).exists());
    }

    let own = relayed(&relay, "worktrees.list", listing(Some("minicode"))).await;
    assert!(own.to_string().contains(&session), "{own}");
    let removed = relayed(&relay, "worktrees.remove", removing(Some("minicode"))).await;
    assert_eq!(removed["removed"], json!(true), "{removed}");
    assert_eq!(removed["sessionIds"], json!([session]));
}
