use std::path::Path;

use super::*;
use minicode_protocol::blobs::{BlobUploadParams, BlobsUpload};
use minicode_protocol::sessions::Attachment;

fn attached(name: &str, blob: Option<&str>, path: Option<&Path>) -> Attachment {
    serde_json::from_value(json!({
        "blobId": blob, "path": path, "name": name, "mimeType": "image/png",
        "kind": "image", "size": 2
    }))
    .unwrap()
}

async fn answer_with(
    client: &TestClient,
    note: &str,
    action: SessionNoteAction,
    text: Option<&str>,
    files: Vec<Attachment>,
) -> Result<SessionNote, CallError> {
    client
        .call::<SessionNotesRespond>(SessionNotesRespondParams {
            note_id: note.to_owned(),
            action,
            text: text.map(str::to_owned),
            choices: Vec::new(),
            files,
            app: None,
        })
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_and_a_change_carry_files_the_agent_can_read() {
    let flow = sticky_flow(&["agents/operator.jsonl"], HELD_TURNS[0]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let (session, env) = held_turn(&flow, &client, &project, "create-sticky", "off", 1).await;
    let mut notes = Vec::new();
    for (action, input) in [
        (
            "sticky.async-ask",
            json!({ "prompt": "What do you see?", "choices": ["Black", "Spinner"] }),
        ),
        ("sticky.decide", json!({ "prompt": "Ship the player" })),
    ] {
        notes.push(id(&cli_ok(&flow, &env, action, input, None).await));
    }
    let (question, decision) = (&notes[0], &notes[1]);
    let folder = tempfile::tempdir().unwrap();
    let shot = folder.path().join("shot.png");
    std::fs::write(&shot, b"ab").unwrap();
    let local = || attached("shot.png", None, Some(&shot));
    let blob = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let missing = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    client
        .call::<BlobsUpload>(BlobUploadParams {
            id: blob.into(),
            name: "phone.png".into(),
            mime_type: "image/png".into(),
            size: 2,
            offset: 0,
            data: "YWI=".into(),
            app: None,
        })
        .await
        .unwrap();

    let many = refused(
        answer_with(
            &client,
            question,
            SessionNoteAction::Answer,
            None,
            vec![local(); 21],
        )
        .await,
    );
    assert_eq!(many.code, ErrorCode::LimitExceeded);
    assert!(
        many.message.contains("attachments=20, asked for 21"),
        "{}",
        many.message
    );
    let half = vec![
        attached("phone.png", Some(blob), None),
        attached("gone.png", Some(missing), None),
    ];
    let unknown =
        refused(answer_with(&client, question, SessionNoteAction::Answer, None, half).await);
    assert_eq!(unknown.code, ErrorCode::NotFound);
    let approved = refused(
        answer_with(
            &client,
            decision,
            SessionNoteAction::Approve,
            None,
            vec![local()],
        )
        .await,
    );
    assert_eq!(approved.reason.as_deref(), Some("session_note_action"));
    let owners = || {
        let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
        let mut rows = db
            .prepare("SELECT owner_id FROM blob_refs WHERE blob_id = ?1")
            .unwrap();
        rows.query_map([blob], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap()
    };
    assert_eq!(owners(), Vec::<String>::new());
    assert!(
        listed(&client, &session)
            .await
            .iter()
            .all(|note| note.state == SessionNoteState::Open)
    );

    let both = || vec![local(), attached("phone.png", Some(blob), None)];
    let answered = answer_with(
        &client,
        question,
        SessionNoteAction::Answer,
        Some("It stays like this"),
        both(),
    )
    .await
    .unwrap();
    assert_eq!(
        answered.response.as_deref(),
        Some("It stays like this\nshot.png\nphone.png")
    );
    assert_eq!(owners(), std::slice::from_ref(&session));
    let again = answer_with(
        &client,
        question,
        SessionNoteAction::Answer,
        Some("It stays like this"),
        both(),
    )
    .await
    .unwrap();
    assert_eq!(again, answered);
    let body = delivered_body(&flow, question);
    let lead = format!(
        "Async ask {question} answered:\nIt stays like this\n\n\
         Attached file (read from disk): {}\n\nAttached file (read from disk): \"",
        json!(shot)
    );
    assert!(body.starts_with(&lead), "{body}");
    let uploaded = body[lead.len()..].split('"').next().unwrap();
    assert_eq!(std::fs::read(uploaded).unwrap(), b"ab");
    assert!(body.ends_with("\n\nYou asked: What do you see?"), "{body}");

    let changed = answer_with(
        &client,
        decision,
        SessionNoteAction::Change,
        None,
        vec![local()],
    )
    .await
    .unwrap();
    assert_eq!(changed.state, SessionNoteState::Changed);
    assert_eq!(changed.response.as_deref(), Some("shot.png"));
    assert_eq!(
        delivered_body(&flow, decision),
        format!(
            "Decision {decision} changed:\nAttached file (read from disk): {}\n\n\
             You proposed: Ship the player",
            json!(shot)
        )
    );
    release(&flow, HELD_TURNS[0]);
}
