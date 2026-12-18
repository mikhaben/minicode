use minicode_client::{CallError, Step};
use minicode_kernel::error::ErrorCode;
use minicode_protocol::AppId;
use minicode_protocol::history::{
    FoldersTopic, FoldersTopicParams, FoldersUpsert, FoldersUpsertParams, SessionFolder,
};
use minicode_protocol::organization::{PinsSet, PinsSetParams, PinsTopic, PinsTopicParams};
use minicode_protocol::sessions::{
    HostProject, ProjectUpdateParams, ProjectsList, ProjectsListParams, ProjectsOpen,
    ProjectsOpenParams, ProjectsTopic, ProjectsTopicParams, ProjectsUpdate,
};

use crate::flow::{Flow, create};
use crate::support::daemon::TestClient;

const MINIBOT: AppId = AppId::new("minibot");

async fn organize(client: &TestClient, project: &HostProject, label: &str, session: &str) {
    client
        .call::<ProjectsUpdate>(ProjectUpdateParams {
            project_id: project.id.clone(),
            label: Some(label.to_owned()),
            ..ProjectUpdateParams::default()
        })
        .await
        .unwrap();
    client
        .call::<FoldersUpsert>(FoldersUpsertParams {
            folder: SessionFolder {
                id: format!("{label}-folder"),
                project_id: project.id.clone(),
                name: label.to_owned(),
                color_index: None,
                custom_color: None,
                collapsed: false,
                sort: 0,
                session_ids: vec![session.to_owned()],
            },
            app: None,
        })
        .await
        .unwrap();
    client
        .call::<PinsSet>(PinsSetParams {
            session_id: session.to_owned(),
            pinned: true,
            app: None,
        })
        .await
        .unwrap();
}

async fn seen(
    client: &TestClient,
    project: &HostProject,
) -> (Option<String>, Vec<String>, Vec<String>) {
    let label = client
        .call::<ProjectsList>(ProjectsListParams::default())
        .await
        .unwrap()
        .into_iter()
        .find(|listed| listed.id == project.id)
        .and_then(|listed| listed.label);
    let mut projects = client
        .subscribe::<ProjectsTopic>(ProjectsTopicParams::default())
        .await
        .unwrap();
    let Step::Snapshot {
        data: published, ..
    } = projects.next().await
    else {
        panic!("expected the projects snapshot");
    };
    let published = published.into_iter().find(|listed| listed.id == project.id);
    assert_eq!(published.and_then(|listed| listed.label), label);
    let mut folders = client
        .subscribe::<FoldersTopic>(FoldersTopicParams {
            project_id: project.id.clone(),
            app: None,
        })
        .await
        .unwrap();
    let Step::Snapshot { data: folders, .. } = folders.next().await else {
        panic!("expected the folders snapshot");
    };
    let mut pins = client
        .subscribe::<PinsTopic>(PinsTopicParams {
            project_id: project.id.clone(),
            app: None,
        })
        .await
        .unwrap();
    let Step::Snapshot { data: pins, .. } = pins.next().await else {
        panic!("expected the pins snapshot");
    };
    let folders = folders
        .folders
        .into_iter()
        .map(|folder| folder.id)
        .collect();
    (label, folders, pins.session_ids)
}

#[tokio::test(flavor = "multi_thread")]
async fn one_directory_used_by_two_apps_keeps_separate_organization() {
    let flow = Flow::start(&[]);
    let minicode = flow.daemon.connect().await;
    let minibot = flow.daemon.connect_app(MINIBOT).await;
    let project = flow.open_project(&minicode).await;
    assert_eq!(flow.open_project(&minibot).await.id, project.id);
    let mine = create(&minicode, "create-1", &project).await;
    let theirs = create(&minibot, "create-2", &project).await;

    organize(&minicode, &project, "Work", &mine).await;
    organize(&minibot, &project, "Bot", &theirs).await;

    assert_eq!(
        seen(&minicode, &project).await,
        (
            Some("Work".to_owned()),
            vec!["Work-folder".to_owned()],
            vec![mine.clone()]
        )
    );
    assert_eq!(
        seen(&minibot, &project).await,
        (
            Some("Bot".to_owned()),
            vec!["Bot-folder".to_owned()],
            vec![theirs.clone()]
        )
    );
    let other = flow.daemon.sandbox().root().join("other");
    std::fs::create_dir(&other).unwrap();
    let elsewhere = minicode
        .call::<ProjectsOpen>(ProjectsOpenParams {
            cwd: other.to_string_lossy().into_owned(),
            app: None,
        })
        .await
        .unwrap();
    let elsewhere = create(&minicode, "create-3", &elsewhere).await;
    let filed = minibot
        .call::<FoldersUpsert>(FoldersUpsertParams {
            folder: SessionFolder {
                id: "unsaved".to_owned(),
                project_id: project.id.clone(),
                name: "Unsaved".to_owned(),
                color_index: None,
                custom_color: None,
                collapsed: false,
                sort: 1,
                session_ids: vec![elsewhere],
            },
            app: None,
        })
        .await;
    assert!(filed.is_ok(), "{filed:?}");
    let foreign = minibot
        .call::<PinsSet>(PinsSetParams {
            session_id: mine,
            pinned: true,
            app: None,
        })
        .await;
    let Err(CallError::Server(error)) = foreign else {
        panic!("another app's session was pinned: {foreign:?}");
    };
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::NotFound, Some("session_not_found"))
    );
}
