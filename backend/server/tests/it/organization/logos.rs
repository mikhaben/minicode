use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use minicode_client::{CallError, Step};
use minicode_kernel::error::ErrorCode;
use minicode_protocol::AppId;
use minicode_protocol::sessions::{
    ProjectIdentity, ProjectLogoParams, ProjectLogoSetParams, ProjectLogoType, ProjectsList,
    ProjectsListParams, ProjectsLogoClear, ProjectsLogoGet, ProjectsLogoSet, ProjectsTopic,
    ProjectsTopicParams,
};

use crate::flow::Flow;

const MINIBOT: AppId = AppId::new("minibot");
const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"/>"#;

#[tokio::test(flavor = "multi_thread")]
async fn a_logo_set_on_the_machine_reaches_every_client_of_its_app_by_revision_and_clears() {
    let flow = Flow::start(&[]);
    let minicode = flow.daemon.connect().await;
    let reader = flow.daemon.connect().await;
    let minibot = flow.daemon.connect_app(MINIBOT).await;
    let project = flow.open_project(&minicode).await;
    flow.open_project(&minibot).await;
    let mut topic = reader
        .subscribe::<ProjectsTopic>(ProjectsTopicParams::default())
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = topic.next().await else {
        panic!("expected the projects snapshot");
    };
    assert!(data.iter().all(|listed| listed.logo_revision.is_none()));

    let saved = minicode
        .call::<ProjectsLogoSet>(ProjectLogoSetParams {
            project_id: project.id.clone(),
            content_type: ProjectLogoType::Svg,
            data: STANDARD.encode(SVG),
            app: None,
        })
        .await
        .unwrap();
    assert_eq!(saved.identity, Some(ProjectIdentity::Logo));
    let revision = saved.logo_revision.clone().expect("a revision");
    let published = loop {
        let Step::Event { data, .. } = topic.next().await else {
            panic!("expected a projects event");
        };
        if let Some(found) = data.into_iter().find(|listed| listed.id == project.id)
            && found.logo_revision.is_some()
        {
            break found;
        }
    };
    assert_eq!(published.logo_revision.as_deref(), Some(revision.as_str()));
    let logo = reader
        .call::<ProjectsLogoGet>(ProjectLogoParams {
            project_id: project.id.clone(),
            app: None,
        })
        .await
        .unwrap();
    assert_eq!(
        (
            logo.revision,
            logo.content_type,
            STANDARD.decode(logo.data).unwrap()
        ),
        (revision, ProjectLogoType::Svg, SVG.to_vec())
    );
    let listed = minibot
        .call::<ProjectsList>(ProjectsListParams::default())
        .await
        .unwrap();
    assert!(listed.iter().all(|listed| listed.logo_revision.is_none()));

    let cleared = minicode
        .call::<ProjectsLogoClear>(ProjectLogoParams {
            project_id: project.id.clone(),
            app: None,
        })
        .await
        .unwrap();
    assert_eq!(cleared.logo_revision, None);
    let missing = reader
        .call::<ProjectsLogoGet>(ProjectLogoParams {
            project_id: project.id.clone(),
            app: None,
        })
        .await;
    let Err(CallError::Server(error)) = missing else {
        panic!("a cleared logo was read: {missing:?}");
    };
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::NotFound, Some("logo_not_found"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_logo_over_two_mebibytes_is_refused_with_the_limit_and_its_size() {
    let flow = Flow::start(&[]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let mut svg = SVG.to_vec();
    svg.resize(2 * 1024 * 1024 + 3, b' ');
    let refused = client
        .call::<ProjectsLogoSet>(ProjectLogoSetParams {
            project_id: project.id.clone(),
            content_type: ProjectLogoType::Svg,
            data: STANDARD.encode(&svg),
            app: None,
        })
        .await;
    let Err(CallError::Server(error)) = refused else {
        panic!("an oversized logo was kept: {refused:?}");
    };
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert!(
        error
            .message
            .ends_with(&format!("logo_bytes=2097152, asked for {}", svg.len())),
        "{}",
        error.message
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_logo_of_an_image_type_this_daemon_does_not_know_is_refused_naming_the_known_ones() {
    let flow = Flow::start(&[]);
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let refused = client
        .call::<ProjectsLogoSet>(ProjectLogoSetParams {
            project_id: project.id.clone(),
            content_type: ProjectLogoType::Unknown,
            data: STANDARD.encode(SVG),
            app: None,
        })
        .await;
    let Err(CallError::Server(error)) = refused else {
        panic!("a logo of an unknown type was kept: {refused:?}");
    };
    assert_eq!(
        (error.code, error.reason.as_deref(), error.message.as_str()),
        (
            ErrorCode::BadRequest,
            Some("invalid_logo"),
            "A project logo must be image/png, image/jpeg, image/gif, image/webp or image/svg+xml."
        )
    );
}
