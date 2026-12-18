use minicode_kernel::error::ErrorCode;
use minicode_protocol::context::{
    Note, NoteScope, NoteUpsert, NotesList, NotesListParams, NotesSaveImage, NotesSaveImageParams,
    NotesUpsert, NotesUpsertParams,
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

fn from_block(note: NoteUpsert, session: &str, block: &str) -> NoteUpsert {
    NoteUpsert {
        source_session_id: Some(session.to_owned()),
        source_block_id: Some(block.to_owned()),
        ..note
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
async fn an_oversized_note_body_or_image_is_refused_naming_the_limit() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let note = |bytes: usize| NotesUpsertParams {
        note: NoteUpsert {
            body: "b".repeat(bytes),
            ..note("n1", "Notes")
        },
    };
    client.call::<NotesUpsert>(note(1_000_000)).await.unwrap();
    let error = server_error(client.call::<NotesUpsert>(note(1_000_001)).await);
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert_eq!(
        error.message,
        "the note body is too long: note_body_bytes=1000000, asked for 1000001"
    );

    let image = daemon.sandbox().home().join("big.png");
    std::fs::write(&image, vec![0_u8; 20 * 1024 * 1024 + 1]).unwrap();
    let save = NotesSaveImageParams {
        app: None,
        note_id: "n1".to_owned(),
        path: Some(image.to_string_lossy().into_owned()),
        blob_id: None,
    };
    let error = server_error(client.call::<NotesSaveImage>(save).await);
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert_eq!(
        error.message,
        "the image is too large: note_image_bytes=20971520, asked for 20971521"
    );
}

#[tokio::test]
async fn a_note_keeps_its_first_source() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let first = upsert(&client, from_block(note("n1", "First"), "s1", "b1")).await;
    assert_eq!(
        (
            first.source_session_id.as_deref(),
            first.source_block_id.as_deref()
        ),
        (Some("s1"), Some("b1"))
    );
    let rewritten = upsert(&client, from_block(note("n1", "Second"), "s2", "b2")).await;
    assert_eq!(rewritten.title, "Second");
    assert_eq!(
        (
            rewritten.source_session_id.as_deref(),
            rewritten.source_block_id.as_deref()
        ),
        (Some("s1"), Some("b1"))
    );
    let unsourced = upsert(&client, note("n1", "Third")).await;
    assert_eq!(
        (
            unsourced.source_session_id.as_deref(),
            unsourced.source_block_id.as_deref()
        ),
        (Some("s1"), Some("b1"))
    );
    let free = upsert(&client, from_block(note("n2", "Other"), "s2", "b2")).await;
    assert_eq!(free.source_block_id.as_deref(), Some("b2"));
}

#[tokio::test]
async fn a_second_note_for_the_same_message_is_refused() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    upsert(&client, from_block(note("n1", "First"), "s1", "b1")).await;
    let params = NotesUpsertParams {
        note: from_block(note("n2", "Second"), "s1", "b1"),
    };
    let error = server_error(client.call::<NotesUpsert>(params).await);
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::Conflict, Some("note_source_taken"))
    );
    assert!(error.message.contains("n1"), "{}", error.message);
    assert_eq!(listed(&client, None, None).await, ["n1"]);
    upsert(
        &client,
        from_block(note("n3", "Same block, other session"), "s2", "b1"),
    )
    .await;
    upsert(
        &client,
        from_block(note("n4", "Same session, other block"), "s1", "b2"),
    )
    .await;
    upsert(
        &client,
        from_block(note("n1", "Its own rewrite"), "s1", "b1"),
    )
    .await;
}

#[tokio::test]
async fn an_untitled_note_takes_its_slug_from_its_final_title_once() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    assert_eq!(upsert(&client, note("n1", "")).await.slug, "untitled");
    assert_eq!(upsert(&client, note("n2", "")).await.slug, "untitled-2");
    let typing = upsert(&client, note("n2", "Release pl")).await;
    assert_eq!(typing.slug, "untitled-2");
    let last = |id: &str, title: &str| NoteUpsert {
        finalize_slug: true,
        ..note(id, title)
    };
    assert_eq!(upsert(&client, last("n2", "")).await.slug, "untitled-2");
    let titled = upsert(&client, last("n2", "Release plan")).await;
    assert_eq!(titled.slug, "release-plan");
    assert_eq!(
        upsert(&client, last("n2", "Launch")).await.slug,
        "release-plan"
    );
    assert_eq!(
        upsert(&client, note("n3", "Release plan")).await.slug,
        "release-plan-2"
    );
    assert_eq!(
        upsert(&client, last("n3", "Other")).await.slug,
        "release-plan-2"
    );
}

#[tokio::test]
async fn a_long_source_block_id_names_the_limit() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    upsert(
        &client,
        from_block(note("n1", "At the limit"), "s1", &"b".repeat(128)),
    )
    .await;
    let params = NotesUpsertParams {
        note: from_block(note("n2", "Past it"), "s1", &"é".repeat(129)),
    };
    let error = server_error(client.call::<NotesUpsert>(params).await);
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert_eq!(
        error.message,
        "the note's source block id is too long: note_source_block_chars=128, asked for 129"
    );
    assert_eq!(listed(&client, None, None).await, ["n1"]);
}

#[tokio::test]
async fn block_without_session_is_refused() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let without_session = NoteUpsert {
        source_block_id: Some("b1".to_owned()),
        ..note("n1", "No session")
    };
    let blank_session = from_block(note("n2", "Empty session"), "", "b1");
    let empty_block = from_block(note("n3", "Empty block"), "s1", "");
    for note in [without_session, blank_session, empty_block] {
        let id = note.id.clone();
        let error = server_error(client.call::<NotesUpsert>(NotesUpsertParams { note }).await);
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::BadRequest, Some("note_source_incomplete")),
            "{id}"
        );
    }
    assert!(listed(&client, None, None).await.is_empty());
}

#[tokio::test]
async fn list_filters_by_source_and_project() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let alpha = open_project(&daemon, &client, "alpha").await;
    let beta = open_project(&daemon, &client, "beta").await;
    upsert(&client, from_block(note("machine", "Machine"), "s1", "b1")).await;
    upsert(
        &client,
        scoped(note("explicit", "Explicit machine"), NoteScope::Machine),
    )
    .await;
    upsert(
        &client,
        scoped(
            from_block(note("alpha", "Alpha"), "s1", "b2"),
            project_scope(&alpha),
        ),
    )
    .await;
    upsert(
        &client,
        scoped(
            from_block(note("beta", "Beta"), "s2", "b1"),
            project_scope(&beta),
        ),
    )
    .await;
    let mut all = listed(&client, None, None).await;
    assert_eq!(all.len(), 4);
    all.sort();
    assert_eq!(all, ["alpha", "beta", "explicit", "machine"]);
    let order = listed(&client, None, None).await;
    let keep = |ids: &[&str]| -> Vec<String> {
        order
            .iter()
            .filter(|id| ids.contains(&id.as_str()))
            .cloned()
            .collect()
    };
    assert_eq!(
        listed(&client, None, Some(&alpha)).await,
        keep(&["machine", "explicit", "alpha"])
    );
    assert_eq!(
        listed(&client, None, Some(&beta)).await,
        keep(&["machine", "explicit", "beta"])
    );
    assert_eq!(
        listed(&client, Some("s1"), None).await,
        keep(&["machine", "alpha"])
    );
    assert_eq!(
        listed(&client, Some("s1"), Some(&beta)).await,
        keep(&["machine"])
    );
    assert!(listed(&client, Some("s3"), None).await.is_empty());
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
