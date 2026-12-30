use minicode_kernel::error::ErrorCode;
use minicode_protocol::context::{
    Note, NoteScope, NoteUpsert, NotesList, NotesListParams, NotesUpsert, NotesUpsertParams,
};
use minicode_protocol::sessions::{ProjectsOpen, ProjectsOpenParams};
use serde_json::json;

use crate::support::daemon::{Daemon, DaemonOptions, TestClient};
use crate::support::server_error;

fn note(id: &str, title: &str) -> NoteUpsert {
    NoteUpsert {
        id: id.to_owned(),
        title: title.to_owned(),
        body: "Body".to_owned(),
        source_session_id: None,
        source_block_id: None,
        source_cwd: None,
        scope: None,
        finalize_slug: false,
    }
}

fn scoped(note: NoteUpsert, scope: NoteScope) -> NoteUpsert {
    NoteUpsert {
        scope: Some(scope),
        ..note
    }
}

fn project_scope(id: &str) -> NoteScope {
    NoteScope::Project {
        project_id: id.to_owned(),
    }
}

async fn upsert(client: &TestClient, note: NoteUpsert) -> Note {
    client
        .call::<NotesUpsert>(NotesUpsertParams { note })
        .await
        .unwrap()
}

async fn listed(client: &TestClient, session: Option<&str>, project: Option<&str>) -> Vec<String> {
    let params = NotesListParams {
        source_session_id: session.map(str::to_owned),
        project_id: project.map(str::to_owned),
    };
    let notes = client.call::<NotesList>(params).await.unwrap();
    notes.into_iter().map(|note| note.id).collect()
}

async fn open_project(daemon: &Daemon, client: &TestClient, name: &str) -> String {
    let cwd = daemon.sandbox().root().join(name);
    std::fs::create_dir_all(&cwd).unwrap();
    let params = ProjectsOpenParams {
        app: None,
        cwd: cwd.display().to_string(),
    };
    client.call::<ProjectsOpen>(params).await.unwrap().id
}

#[tokio::test]
async fn scope_rules() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let alpha = open_project(&daemon, &client, "alpha").await;
    let beta = open_project(&daemon, &client, "beta").await;

    let params = NotesUpsertParams {
        note: scoped(note("n1", "Nowhere"), project_scope("no-such-project")),
    };
    let error = server_error(client.call::<NotesUpsert>(params).await);
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::NotFound, Some("unknown_project"))
    );
    let params = NotesUpsertParams {
        note: scoped(note("n1", "Strange"), NoteScope::Unknown),
    };
    let error = server_error(client.call::<NotesUpsert>(params).await);
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::BadRequest, Some("unknown_note_scope"))
    );
    assert!(listed(&client, None, None).await.is_empty());

    let machine = upsert(&client, note("n1", "Machine")).await;
    assert_eq!(machine.scope, None);
    let moved = upsert(&client, scoped(note("n1", "Alpha"), project_scope(&alpha))).await;
    assert_eq!(moved.scope, Some(project_scope(&alpha)));
    let kept = upsert(&client, note("n1", "Still alpha")).await;
    assert_eq!(kept.scope, Some(project_scope(&alpha)));
    assert_eq!(
        listed(&client, None, Some(&beta)).await,
        Vec::<String>::new()
    );
    let replaced = upsert(&client, scoped(note("n1", "Beta"), project_scope(&beta))).await;
    assert_eq!(replaced.scope, Some(project_scope(&beta)));
    let back = upsert(
        &client,
        scoped(note("n1", "Machine again"), NoteScope::Machine),
    )
    .await;
    assert_eq!(back.scope, None);
    assert_eq!(listed(&client, None, Some(&alpha)).await, ["n1"]);
}

#[test]
fn scope_wire_shape() {
    let project = json!({ "kind": "project", "projectId": "p1" });
    let scope: NoteScope = serde_json::from_value(project.clone()).unwrap();
    assert_eq!(scope, project_scope("p1"));
    assert_eq!(serde_json::to_value(&scope).unwrap(), project);
    let machine = json!({ "kind": "machine" });
    assert_eq!(
        serde_json::from_value::<NoteScope>(machine.clone()).unwrap(),
        NoteScope::Machine
    );
    assert_eq!(serde_json::to_value(NoteScope::Machine).unwrap(), machine);
    let newer = json!({ "kind": "team", "teamId": "t1" });
    assert_eq!(
        serde_json::from_value::<NoteScope>(newer).unwrap(),
        NoteScope::Unknown
    );
    assert!(
        serde_json::from_value::<NoteScope>(json!({ "kind": "project", "project_id": "p1" }))
            .is_err()
    );
}
