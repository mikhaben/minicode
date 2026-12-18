use super::*;
use minicode_protocol::history::{FoldersReorder, FoldersReorderParams};

async fn upsert(client: &Client, folder: SessionFolder) -> Result<FoldersState, CallError> {
    client
        .call::<FoldersUpsert>(FoldersUpsertParams { folder, app: None })
        .await
}

async fn delete(client: &Client, project: &HostProject, id: &str) -> FoldersState {
    client
        .call::<FoldersDelete>(FoldersDeleteParams {
            app: None,
            project_id: project.id.clone(),
            folder_id: id.to_owned(),
        })
        .await
        .unwrap()
}

async fn folder_state(client: &Client, project: &HostProject) -> FoldersState {
    let mut topic = client
        .subscribe::<FoldersTopic>(
            FoldersTopicParams {
                app: None,
                project_id: project.id.clone(),
            },
            None,
        )
        .await
        .unwrap();
    next_folders(&mut topic).await
}

#[tokio::test]
async fn folder_reorder_rejects_a_stale_drag_after_an_append_or_move() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let project = &host.fixture.project;
    for member_moved in [false, true] {
        let saved = upsert(&client, folder("a", project, 0, &["hidden", "b", "c"]))
            .await
            .unwrap();
        let drag = FoldersReorderParams {
            project_id: project.id.clone(),
            folder_id: "a".to_owned(),
            session_ids: vec!["hidden".to_owned(), "c".to_owned(), "b".to_owned()],
            expected_revision: saved.revision,
            app: None,
        };
        let expected = if member_moved {
            upsert(&client, folder("d", project, 1, &["hidden"]))
                .await
                .unwrap();
            owned(&[("a", &["b", "c"]), ("d", &["hidden"])])
        } else {
            host.organization
                .folders()
                .assign(AppId::MINICODE, &project.id, "new", Some("a"), None)
                .await
                .unwrap();
            owned(&[("a", &["hidden", "b", "c", "new"])])
        };
        let fresh = folder_state(&client, project).await;
        assert_eq!(layout(&fresh), expected);
        assert_eq!(fresh.revision, saved.revision + 1);
        let result = client.call::<FoldersReorder>(drag).await;
        assert_eq!(folder_state(&client, project).await, fresh);
        assert_eq!(
            refusal(result),
            (
                ErrorCode::Conflict,
                Some("stale_folder_revision".to_owned())
            )
        );
    }
    check.assert_clean();
}

#[tokio::test]
async fn folder_reorder_changes_only_the_current_members_order() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let minibot = host.client_of("bot", &check, AppId::new("minibot")).await;
    let project = &host.fixture.project;
    let other_project = add_project(&host.fixture, "other").await;
    let gone = create(&client, "create-gone", project).await.unwrap();
    let target = SessionFolder {
        name: "Original title".to_owned(),
        color_index: Some(2),
        collapsed: true,
        ..folder("target", project, 1, &[&gone, "hidden", "b", "c"])
    };
    upsert(&client, target).await.unwrap();
    let sibling = folder("sibling", project, 0, &["s"]);
    upsert(&client, sibling.clone()).await.unwrap();
    client
        .request(minicode_client::RawRequest {
            method: SessionsDelete::NAME.to_owned(),
            params: json!({ "projectId": project.id, "sessionId": gone }),
            command_id: Some(CommandId("delete-gone".to_owned())),
            env: None,
        })
        .await
        .unwrap();
    let before = folder_state(&client, project).await;
    assert_eq!(
        layout(&before),
        owned(&[("sibling", &["s"]), ("target", &["hidden", "b", "c"])])
    );
    let other = upsert(&client, folder("other", &other_project, 0, &["foreign"]))
        .await
        .unwrap();
    let bot = upsert(&minibot, folder("target", project, 0, &["bot-member"]))
        .await
        .unwrap();
    let drag = FoldersReorderParams {
        project_id: project.id.clone(),
        folder_id: "target".to_owned(),
        session_ids: vec!["hidden".to_owned(), "c".to_owned(), "b".to_owned()],
        expected_revision: before.revision,
        app: Some(AppId::MINICODE),
    };
    for members in [
        vec!["hidden", "b", "b"],
        vec!["b", "c"],
        vec!["hidden", "b", "c", "extra"],
        vec!["hidden", "c", "foreign"],
        vec!["hidden", "c", "s"],
    ] {
        let invalid = FoldersReorderParams {
            session_ids: members.into_iter().map(str::to_owned).collect(),
            ..drag.clone()
        };
        assert_eq!(
            refusal(client.call::<FoldersReorder>(invalid).await),
            (ErrorCode::BadRequest, Some("invalid_params".to_owned()))
        );
    }
    for (folder_id, code, reason) in [
        ("missing", ErrorCode::NotFound, "folder_not_found"),
        ("other", ErrorCode::BadRequest, "folder_in_other_project"),
    ] {
        let invalid = FoldersReorderParams {
            folder_id: folder_id.to_owned(),
            ..drag.clone()
        };
        assert_eq!(
            refusal(client.call::<FoldersReorder>(invalid).await),
            (code, Some(reason.to_owned()))
        );
    }
    assert_eq!(folder_state(&client, project).await, before);
    let after = client.call::<FoldersReorder>(drag.clone()).await.unwrap();
    assert_eq!(after.revision, before.revision + 1);
    assert_eq!(
        after.folders,
        [
            sibling,
            SessionFolder {
                session_ids: drag.session_ids.clone(),
                ..before.folders[1].clone()
            },
        ]
    );
    assert_eq!(folder_state(&client, project).await, after);
    assert_eq!(folder_state(&client, &other_project).await, other);
    assert_eq!(folder_state(&minibot, project).await, bot);
    assert_eq!(
        refusal(client.call::<FoldersReorder>(drag.clone()).await),
        (
            ErrorCode::Conflict,
            Some("stale_folder_revision".to_owned())
        )
    );
    let identical = FoldersReorderParams {
        expected_revision: after.revision,
        ..drag
    };
    assert_eq!(
        client.call::<FoldersReorder>(identical).await.unwrap(),
        after
    );
    assert_eq!(folder_state(&client, project).await, after);
    check.assert_clean();
}

fn layout(state: &FoldersState) -> Vec<(String, Vec<String>)> {
    state
        .folders
        .iter()
        .map(|folder| (folder.id.clone(), folder.session_ids.clone()))
        .collect()
}

fn owned(rows: &[(&str, &[&str])]) -> Vec<(String, Vec<String>)> {
    rows.iter()
        .map(|(id, members)| {
            (
                (*id).to_owned(),
                members.iter().map(|member| (*member).to_owned()).collect(),
            )
        })
        .collect()
}

#[tokio::test]
async fn folders_are_project_scoped_ordered_and_exclusive() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let fixture = &host.fixture;
    let (a, b) = (fixture.project.clone(), add_project(fixture, "b").await);
    save(
        fixture,
        &session_of(fixture, &a, "a", "A", 100, vec![user("u", "a")]),
    )
    .await;
    save(
        fixture,
        &session_of(fixture, &b, "b", "B", 100, vec![user("u", "b")]),
    )
    .await;

    let red = SessionFolder {
        name: " Red ".to_owned(),
        custom_color: Some("#AA0000".to_owned()),
        collapsed: true,
        ..folder("red", &a, 2, &["a", "blank", "blank"])
    };
    let state = upsert(&client, red).await.unwrap();
    assert_eq!(state.revision, 1);
    assert_eq!(
        state.folders,
        [SessionFolder {
            name: "Red".to_owned(),
            custom_color: Some("#aa0000".to_owned()),
            collapsed: true,
            ..folder("red", &a, 2, &["a", "blank"])
        }]
    );
    let blue = SessionFolder {
        color_index: Some(1),
        ..folder("blue", &b, 0, &["b"])
    };
    let saved = upsert(&client, blue.clone()).await.unwrap();
    assert_eq!(saved.folders, std::slice::from_ref(&blue));

    let folders = host.organization.folders();
    let foreign = folders
        .assign(AppId::MINICODE, &a.id, "b", Some("red"), None)
        .await;
    let error = foreign.unwrap_err();
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::BadRequest, Some("session_in_other_project"))
    );
    let stolen = SessionFolder {
        id: "red".to_owned(),
        ..blue
    };
    assert_eq!(
        refusal(upsert(&client, stolen).await),
        (
            ErrorCode::BadRequest,
            Some("folder_in_other_project".to_owned())
        )
    );
    let missing = folders
        .assign(AppId::MINICODE, &a.id, "a", Some("missing"), None)
        .await;
    assert_eq!(missing.unwrap_err().code, ErrorCode::NotFound);

    let state = upsert(&client, folder("top", &a, 0, &["a"])).await.unwrap();
    assert_eq!(
        layout(&state),
        owned(&[("top", &["a"]), ("red", &["blank"])])
    );
    folders
        .assign(AppId::MINICODE, &a.id, "blank", None, None)
        .await
        .unwrap();
    assert_eq!(
        layout(&FoldersState {
            revision: 0,
            folders: folders.list(AppId::MINICODE, &a.id).await.unwrap()
        }),
        owned(&[("top", &["a"])])
    );
    let state = delete(&client, &a, "top").await;
    assert!(state.folders.is_empty());
    assert!(fixture.find("a").await.is_some());
    let blank_name = SessionFolder {
        name: " ".to_owned(),
        ..folder("x", &a, 0, &["a"])
    };
    assert_eq!(
        refusal(upsert(&client, blank_name).await).0,
        ErrorCode::BadRequest
    );
    let unknown = folder(
        "x",
        &HostProject {
            id: "missing".to_owned(),
            cwd: "/".to_owned(),
            name: "missing".to_owned(),
            ..HostProject::default()
        },
        0,
        &[],
    );
    assert_eq!(
        refusal(upsert(&client, unknown).await).0,
        ErrorCode::NotFound
    );
    check.assert_clean();
}

#[tokio::test]
async fn the_folders_topic_sends_each_change_once() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let project = host.fixture.project.clone();
    let mut topic = client
        .subscribe::<FoldersTopic>(
            FoldersTopicParams {
                app: None,
                project_id: project.id.clone(),
            },
            None,
        )
        .await
        .unwrap();
    let first = next_folders(&mut topic).await;
    assert_eq!(first, FoldersState::default());

    let saved = upsert(&client, folder("f", &project, 0, &["s"]))
        .await
        .unwrap();
    assert_eq!(next_folders(&mut topic).await, saved);
    assert_eq!(delete(&client, &project, "missing").await, saved);
    let folders = host.organization.folders();
    folders
        .assign(AppId::MINICODE, &project.id, "s", Some("f"), None)
        .await
        .unwrap();
    let deleted = delete(&client, &project, "f").await;
    assert_eq!(deleted.revision, saved.revision + 1);
    assert_eq!(next_folders(&mut topic).await, deleted);

    let mut unknown = client
        .subscribe::<FoldersTopic>(
            FoldersTopicParams {
                app: None,
                project_id: "missing".to_owned(),
            },
            None,
        )
        .await
        .unwrap();
    match unknown.next().await.unwrap().unwrap() {
        Step::End { reason, .. } => assert_eq!(reason, EndReason::NotFound),
        other => panic!("an unknown project's folders opened with {other:?}"),
    }
    check.assert_clean();
}

#[tokio::test]
async fn deleting_a_folder_member_bumps_the_folders_revision() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let project = host.fixture.project.clone();
    let kept = create(&client, "create-kept", &project).await.unwrap();
    let gone = create(&client, "create-gone", &project).await.unwrap();
    let saved = upsert(&client, folder("f", &project, 0, &[&kept, &gone]))
        .await
        .unwrap();
    let mut topic = client
        .subscribe::<FoldersTopic>(
            FoldersTopicParams {
                app: None,
                project_id: project.id.clone(),
            },
            None,
        )
        .await
        .unwrap();
    assert_eq!(next_folders(&mut topic).await, saved);

    client
        .request(minicode_client::RawRequest {
            method: SessionsDelete::NAME.to_owned(),
            params: json!({ "projectId": project.id, "sessionId": gone }),
            command_id: Some(CommandId("delete-gone".to_owned())),
            env: None,
        })
        .await
        .unwrap();
    let after = next_folders(&mut topic).await;
    assert_eq!(after.revision, saved.revision + 1);
    assert_eq!(layout(&after), owned(&[("f", &[kept.as_str()])]));
    check.assert_clean();
}

async fn next_folders(topic: &mut minicode_client::Subscription<FoldersTopic>) -> FoldersState {
    let step = tokio::time::timeout(WAIT, topic.next())
        .await
        .expect("the folders topic went quiet")
        .expect("the folders topic closed")
        .unwrap();
    match step {
        Step::Snapshot { data, cursor } | Step::Event { data, cursor } => {
            assert!(cursor.ends_with(&format!(".{}", data.revision)), "{cursor}");
            data
        }
        other => panic!("the folders topic sent {other:?}"),
    }
}
