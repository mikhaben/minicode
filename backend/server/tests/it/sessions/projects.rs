use std::path::Path;

use minicode_client::{CallError, Step};
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_organization::{OrganizationModule, catalog};
use minicode_platform::store::{ModuleSchema, Store};
use minicode_protocol::sessions::{
    HostProject, ProjectUpdateParams, ProjectsAdd, ProjectsList, ProjectsListParams, ProjectsOpen,
    ProjectsOpenParams, ProjectsTopic, ProjectsTopicParams, ProjectsUpdate,
};
use minicode_runtime::Module;
use minicode_runtime::backend::SCHEMA as BACKEND_SCHEMA;
use minicode_runtime::settings::SCHEMA as SETTINGS_SCHEMA;
use minicode_sessions::SCHEMA as SESSIONS_SCHEMA;

use super::Host;
use crate::client::SchemaCheck;

async fn open(client: &minicode_client::Client, cwd: &str) -> Result<HostProject, BackendError> {
    match client
        .call::<ProjectsOpen>(ProjectsOpenParams {
            app: None,
            cwd: cwd.to_owned(),
        })
        .await
    {
        Ok(project) => Ok(project),
        Err(CallError::Server(error)) => Err(error),
        Err(other) => panic!("projects.open {cwd:?} failed in transit: {other}"),
    }
}

async fn add(client: &minicode_client::Client, cwd: &str) -> Result<HostProject, BackendError> {
    match client
        .call::<ProjectsAdd>(ProjectsOpenParams {
            app: None,
            cwd: cwd.to_owned(),
        })
        .await
    {
        Ok(project) => Ok(project),
        Err(CallError::Server(error)) => Err(error),
        Err(other) => panic!("projects.add {cwd:?} failed in transit: {other}"),
    }
}

#[tokio::test]
async fn open_registers_a_folder_once_by_its_real_path() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let root = host.fixture.sandbox.root();
    std::fs::create_dir(root.join("zeta")).unwrap();
    std::fs::create_dir(root.join("alpha")).unwrap();
    std::os::unix::fs::symlink(root.join("zeta"), root.join("link")).unwrap();
    let real = std::fs::canonicalize(root.join("zeta")).unwrap();

    let zeta = open(&client, root.join("zeta").to_str().unwrap())
        .await
        .unwrap();
    assert_eq!(zeta.cwd, real.to_str().unwrap());
    assert_eq!(zeta.name, "zeta");
    for spelling in [
        root.join("link").to_str().unwrap().to_owned(),
        format!("{}/", root.join("zeta").display()),
        format!("{}/../zeta", root.join("alpha").display()),
    ] {
        assert_eq!(open(&client, &spelling).await.unwrap(), zeta, "{spelling}");
    }
    let alpha = open(&client, root.join("alpha").to_str().unwrap())
        .await
        .unwrap();

    let names: Vec<String> = client
        .call::<ProjectsList>(ProjectsListParams::default())
        .await
        .unwrap()
        .into_iter()
        .map(|project| project.name)
        .collect();
    assert_eq!(names, ["alpha", "project", "zeta"]);
    assert_ne!(alpha.id, zeta.id);
    check.assert_clean();
}

#[tokio::test]
async fn open_refuses_what_is_not_an_absolute_existing_folder() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let root = host.fixture.sandbox.root();
    let file = root.join("notes.txt");
    std::fs::write(&file, "x").unwrap();

    let cases = [
        (
            "relative/dir".to_owned(),
            ErrorCode::BadRequest,
            Some("path_not_absolute"),
        ),
        (
            format!("{}/a\u{0}b", root.display()),
            ErrorCode::BadRequest,
            Some("path_not_absolute"),
        ),
        (
            root.join("missing").display().to_string(),
            ErrorCode::NotFound,
            Some("path_not_found"),
        ),
        (
            file.display().to_string(),
            ErrorCode::BadRequest,
            Some("not_a_directory"),
        ),
        (
            file.join("below").display().to_string(),
            ErrorCode::BadRequest,
            Some("not_a_directory"),
        ),
    ];
    for (cwd, code, reason) in cases {
        let error = open(&client, &cwd).await.unwrap_err();
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (code, reason),
            "{cwd:?}: {}",
            error.message
        );
    }
    let projects = client
        .call::<ProjectsList>(ProjectsListParams::default())
        .await
        .unwrap();
    assert_eq!(projects.len(), 1, "{projects:?}");
    check.assert_clean();
}

async fn update(
    client: &minicode_client::Client,
    params: ProjectUpdateParams,
) -> Result<HostProject, BackendError> {
    match client.call::<ProjectsUpdate>(params).await {
        Ok(project) => Ok(project),
        Err(CallError::Server(error)) => Err(error),
        Err(other) => panic!("projects.update failed in transit: {other}"),
    }
}

async fn next_projects(
    projects: &mut minicode_client::Subscription<ProjectsTopic>,
) -> Vec<HostProject> {
    let step = tokio::time::timeout(crate::support::test_module::WAIT, projects.next())
        .await
        .expect("the projects topic went quiet")
        .expect("the projects topic closed")
        .unwrap();
    match step {
        Step::Snapshot { data, .. } | Step::Event { data, .. } => data,
        _ => panic!("the projects topic sent something else than a value"),
    }
}

#[tokio::test]
async fn update_sets_and_clears_fields() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("fields", &check).await;
    let root = host.fixture.sandbox.root();
    std::fs::create_dir(root.join("app")).unwrap();
    let app = add(&client, root.join("app").to_str().unwrap())
        .await
        .unwrap();
    let change = |params: ProjectUpdateParams| ProjectUpdateParams {
        project_id: app.id.clone(),
        ..params
    };
    let set = update(
        &client,
        change(ProjectUpdateParams {
            label: Some("  My app  ".into()),
            mascot: Some("cat-2".into()),
            color_index: Some(63),
            archived: Some(true),
            ..ProjectUpdateParams::default()
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        set,
        HostProject {
            label: Some("My app".into()),
            mascot: Some("cat-2".into()),
            color_index: Some(63),
            archived: true,
            ..app.clone()
        }
    );
    let custom = update(
        &client,
        change(ProjectUpdateParams {
            custom_color: Some("#0a1b2c".into()),
            ..ProjectUpdateParams::default()
        }),
    )
    .await
    .unwrap();
    assert_eq!(
        (
            custom.color_index,
            custom.custom_color.as_deref(),
            custom.label.as_deref()
        ),
        (None, Some("#0a1b2c"), Some("My app"))
    );
    let listed = client
        .call::<ProjectsList>(ProjectsListParams::default())
        .await
        .unwrap();
    assert!(listed.contains(&custom), "{listed:?}");

    let refusals = [
        (
            ProjectUpdateParams {
                label: Some(" ".into()),
                ..ProjectUpdateParams::default()
            },
            ErrorCode::BadRequest,
            "invalid_label",
        ),
        (
            ProjectUpdateParams {
                label: Some("a\u{7}".into()),
                ..ProjectUpdateParams::default()
            },
            ErrorCode::BadRequest,
            "invalid_label",
        ),
        (
            ProjectUpdateParams {
                label: Some("é".repeat(101)),
                ..ProjectUpdateParams::default()
            },
            ErrorCode::LimitExceeded,
            "invalid_label",
        ),
        (
            ProjectUpdateParams {
                label: Some("x".into()),
                clear_label: true,
                ..ProjectUpdateParams::default()
            },
            ErrorCode::BadRequest,
            "invalid_label",
        ),
        (
            ProjectUpdateParams {
                mascot: Some("Cat".into()),
                ..ProjectUpdateParams::default()
            },
            ErrorCode::BadRequest,
            "invalid_mascot",
        ),
        (
            ProjectUpdateParams {
                mascot: Some("c".repeat(33)),
                ..ProjectUpdateParams::default()
            },
            ErrorCode::BadRequest,
            "invalid_mascot",
        ),
        (
            ProjectUpdateParams {
                color_index: Some(64),
                ..ProjectUpdateParams::default()
            },
            ErrorCode::LimitExceeded,
            "invalid_color",
        ),
        (
            ProjectUpdateParams {
                custom_color: Some("#0A1B2C".into()),
                ..ProjectUpdateParams::default()
            },
            ErrorCode::BadRequest,
            "invalid_color",
        ),
        (
            ProjectUpdateParams {
                custom_color: Some("0a1b2c".into()),
                ..ProjectUpdateParams::default()
            },
            ErrorCode::BadRequest,
            "invalid_color",
        ),
        (
            ProjectUpdateParams {
                color_index: Some(1),
                custom_color: Some("#000000".into()),
                ..ProjectUpdateParams::default()
            },
            ErrorCode::BadRequest,
            "invalid_color",
        ),
        (
            ProjectUpdateParams {
                color_index: Some(1),
                clear_color: true,
                archived: Some(false),
                ..ProjectUpdateParams::default()
            },
            ErrorCode::BadRequest,
            "invalid_color",
        ),
    ];
    for (params, code, reason) in refusals {
        let error = update(&client, change(params.clone())).await.unwrap_err();
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (code, Some(reason)),
            "{params:?}"
        );
        if code == ErrorCode::LimitExceeded {
            let limit = if reason == "invalid_label" {
                "label_chars=100, asked for 101"
            } else {
                "color_index=63, asked for 64"
            };
            assert!(error.message.ends_with(limit), "{}", error.message);
        }
    }
    let unknown = update(
        &client,
        ProjectUpdateParams {
            project_id: "missing".into(),
            archived: Some(true),
            ..ProjectUpdateParams::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(unknown.reason.as_deref(), Some("project_not_found"));

    let cleared = update(
        &client,
        change(ProjectUpdateParams {
            clear_label: true,
            clear_mascot: true,
            clear_color: true,
            archived: Some(false),
            ..ProjectUpdateParams::default()
        }),
    )
    .await
    .unwrap();
    assert_eq!(cleared, app);
    assert_eq!(
        serde_json::to_value(&cleared).unwrap(),
        serde_json::json!({"id": app.id, "cwd": app.cwd, "name": "app"})
    );
}

#[tokio::test]
async fn identity_and_icon_round_trip_and_invalid_icon_is_not_saved() {
    use minicode_protocol::sessions::ProjectIdentity;
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("identity", &check).await;
    let project_id = host.fixture.project.id.clone();
    let columns = host.fixture.rows("SELECT name FROM pragma_table_info('organization_projects') WHERE name IN ('identity', 'icon') ORDER BY name").await;
    assert_eq!(
        columns,
        vec![vec![Some("icon".into())], vec![Some("identity".into())]]
    );
    let change = |params: ProjectUpdateParams| ProjectUpdateParams {
        project_id: project_id.clone(),
        ..params
    };
    update(
        &client,
        change(ProjectUpdateParams {
            identity: Some(ProjectIdentity::Icon),
            icon: Some("rocket".into()),
            mascot: Some("cat".into()),
            ..Default::default()
        }),
    )
    .await
    .unwrap();
    let listed = client
        .call::<ProjectsList>(ProjectsListParams::default())
        .await
        .unwrap();
    let project = listed.iter().find(|p| p.id == project_id).unwrap();
    assert_eq!(project.identity, Some(ProjectIdentity::Icon));
    assert_eq!(project.icon.as_deref(), Some("rocket"));
    assert_eq!(project.mascot.as_deref(), Some("cat"));
    let error = update(
        &client,
        change(ProjectUpdateParams {
            icon: Some("Rocket!".into()),
            ..Default::default()
        }),
    )
    .await
    .unwrap_err();
    assert_eq!(error.reason.as_deref(), Some("invalid_params"));
    assert!(
        error.message.contains("icon") && error.message.contains("Rocket!"),
        "{error:?}"
    );
    let cleared = update(
        &client,
        change(ProjectUpdateParams {
            identity: Some(ProjectIdentity::None),
            clear_icon: true,
            ..Default::default()
        }),
    )
    .await
    .unwrap();
    assert_eq!(cleared.icon, None);
    assert_eq!(cleared.identity, Some(ProjectIdentity::None));
    assert_eq!(cleared.mascot.as_deref(), Some("cat"));
    check.assert_clean();
}

#[tokio::test]
async fn the_projects_topic_pushes_updates() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("topic", &check).await;
    let root = host.fixture.sandbox.root();
    std::fs::create_dir(root.join("one")).unwrap();
    std::fs::create_dir(root.join("two")).unwrap();
    let one = open(&client, root.join("one").to_str().unwrap())
        .await
        .unwrap();
    let listed = client
        .call::<ProjectsList>(ProjectsListParams::default())
        .await
        .unwrap();
    let mut projects = client
        .subscribe::<ProjectsTopic>(ProjectsTopicParams::default(), None)
        .await
        .unwrap();
    assert_eq!(next_projects(&mut projects).await, listed);
    let archived = update(
        &client,
        ProjectUpdateParams {
            project_id: one.id.clone(),
            archived: Some(true),
            ..ProjectUpdateParams::default()
        },
    )
    .await
    .unwrap();
    let list = || client.call::<ProjectsList>(ProjectsListParams::default());
    let after_update = next_projects(&mut projects).await;
    assert!(after_update.contains(&archived), "{after_update:?}");
    assert_eq!(after_update, list().await.unwrap());
    let two = open(&client, root.join("two").to_str().unwrap())
        .await
        .unwrap();
    let after_open = next_projects(&mut projects).await;
    assert!(after_open.contains(&two), "{after_open:?}");
    assert_eq!(after_open, list().await.unwrap());
}

fn unlisted_on_wire(project: &HostProject) -> Option<serde_json::Value> {
    serde_json::to_value(project)
        .unwrap()
        .get("unlisted")
        .cloned()
}

#[tokio::test]
async fn a_folder_registered_for_work_is_unlisted() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("execution", &check).await;
    let root = host.fixture.sandbox.root();
    std::fs::create_dir(root.join("looked up")).unwrap();
    std::fs::create_dir(root.join("launched")).unwrap();
    let looked = open(&client, root.join("looked up").to_str().unwrap())
        .await
        .unwrap();
    let launched = host
        .module
        .core()
        .open_project(root.join("launched").to_str().unwrap().to_owned())
        .await
        .unwrap();

    let listed = client
        .call::<ProjectsList>(ProjectsListParams::default())
        .await
        .unwrap();
    let wire = |id: &str| {
        let project = listed.iter().find(|project| project.id == id).unwrap();
        unlisted_on_wire(project)
    };
    assert_eq!(
        wire(&looked.id),
        Some(serde_json::json!(true)),
        "{listed:?}"
    );
    assert_eq!(
        wire(&launched.id),
        Some(serde_json::json!(true)),
        "{listed:?}"
    );
    assert_eq!(wire(&host.fixture.project.id), None, "{listed:?}");
    check.assert_clean();
}

#[tokio::test]
async fn an_internal_open_reaches_subscribers() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("internal", &check).await;
    let mut projects = client
        .subscribe::<ProjectsTopic>(ProjectsTopicParams::default(), None)
        .await
        .unwrap();
    let before = next_projects(&mut projects).await;
    let root = host.fixture.sandbox.root();
    std::fs::create_dir(root.join("launched")).unwrap();
    let opened = host
        .module
        .core()
        .open_project(root.join("launched").to_str().unwrap().to_owned())
        .await
        .unwrap();
    let has = |projects: &[HostProject]| projects.iter().any(|project| project.id == opened.id);
    assert!(!has(&before));
    let after = next_projects(&mut projects).await;
    assert!(has(&after), "{after:?}");
    assert_eq!(after.len(), before.len() + 1);
}

#[tokio::test]
async fn adding_a_folder_lists_it_under_its_one_id() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("add", &check).await;
    let root = host.fixture.sandbox.root();
    let dir = |name: &str| {
        std::fs::create_dir(root.join(name)).unwrap();
        root.join(name).to_str().unwrap().to_owned()
    };
    let core = host.module.core();

    let fresh = add(&client, &dir("fresh")).await.unwrap();
    assert!(!fresh.unlisted, "{fresh:?}");

    let worked_dir = dir("worked");
    let worked = open(&client, &worked_dir).await.unwrap();
    assert!(worked.unlisted, "{worked:?}");
    let promoted = add(&client, &worked_dir).await.unwrap();
    assert_eq!(
        promoted,
        HostProject {
            unlisted: false,
            ..worked.clone()
        }
    );
    let mut listing = host.organization.listing_changes();
    listing.borrow_and_update();
    assert_eq!(add(&client, &worked_dir).await.unwrap(), promoted);
    assert!(
        !listing.has_changed().unwrap(),
        "a repeated Add listed again"
    );

    let added_first = dir("added first");
    let added = add(&client, &added_first).await.unwrap();
    let then_worked = core.open_project(added_first).await.unwrap();
    assert_eq!(
        then_worked, added,
        "work registration changed an added project"
    );

    let worked_first = dir("worked first");
    let registered = core.open_project(worked_first.clone()).await.unwrap();
    let then_added = add(&client, &worked_first).await.unwrap();
    assert_eq!(
        (then_added.id.as_str(), then_added.unlisted),
        (registered.id.as_str(), false)
    );

    let racing = dir("racing");
    let (raced_add, raced_work) =
        tokio::join!(add(&client, &racing), core.open_project(racing.clone()));
    let (raced_add, raced_work) = (raced_add.unwrap(), raced_work.unwrap());
    assert_eq!(raced_add.id, raced_work.id);
    assert!(!raced_add.unlisted, "{raced_add:?}");

    let listed = client
        .call::<ProjectsList>(ProjectsListParams::default())
        .await
        .unwrap();
    let flags: Vec<(&str, bool)> = listed
        .iter()
        .map(|project| (project.name.as_str(), project.unlisted))
        .collect();
    assert_eq!(
        flags,
        [
            ("added first", false),
            ("fresh", false),
            ("project", false),
            ("racing", false),
            ("worked", false),
            ("worked first", false),
        ]
    );
    check.assert_clean();
}

async fn organization_rows(store: &Store) -> i64 {
    store
        .read(|conn| {
            Ok(
                conn.query_row("SELECT COUNT(*) FROM organization_projects", [], |row| {
                    row.get(0)
                })?,
            )
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn membership_survives_reopening_the_store() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("reopen", &check).await;
    let root = host.fixture.sandbox.root();
    let listed = client
        .call::<ProjectsList>(ProjectsListParams::default())
        .await
        .unwrap();
    assert_eq!(listed, std::slice::from_ref(&host.fixture.project));
    assert_eq!(organization_rows(&host.fixture.store).await, 1);
    std::fs::create_dir(root.join("worked")).unwrap();
    std::fs::create_dir(root.join("added")).unwrap();
    let worked = open(&client, root.join("worked").to_str().unwrap())
        .await
        .unwrap();
    let added = add(&client, root.join("added").to_str().unwrap())
        .await
        .unwrap();

    let reopened = Store::open(
        &root.join("host.db"),
        &[
            ModuleSchema {
                id: "backend",
                schema: BACKEND_SCHEMA,
                migrations: &[],
            },
            ModuleSchema {
                id: "settings",
                schema: SETTINGS_SCHEMA,
                migrations: &[],
            },
            ModuleSchema {
                id: OrganizationModule::ID,
                schema: OrganizationModule::SCHEMA,
                migrations: &[],
            },
            ModuleSchema {
                id: "sessions",
                schema: SESSIONS_SCHEMA,
                migrations: &[],
            },
        ],
    )
    .unwrap();
    let catalog = reopened
        .read(|conn| Ok(catalog(conn, "minicode")))
        .await
        .unwrap()
        .unwrap();
    let flag = |id: &str| {
        catalog
            .iter()
            .find(|project| project.id == id)
            .map(|project| project.unlisted)
    };
    assert_eq!(flag(&worked.id), Some(true), "{catalog:?}");
    assert_eq!(flag(&added.id), Some(false), "{catalog:?}");
    assert_eq!(flag(&host.fixture.project.id), Some(false), "{catalog:?}");
    check.assert_clean();
}

#[tokio::test]
async fn a_registration_whose_caller_left_still_publishes() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("left", &check).await;
    let mut projects = client
        .subscribe::<ProjectsTopic>(ProjectsTopicParams::default(), None)
        .await
        .unwrap();
    let before = next_projects(&mut projects).await;
    let root = host.fixture.sandbox.root();
    std::fs::create_dir(root.join("left")).unwrap();
    let cwd = std::fs::canonicalize(root.join("left")).unwrap();

    let (started, held) = tokio::sync::oneshot::channel();
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let store = host.fixture.store.clone();
    let holder = tokio::spawn(async move {
        store
            .write(move |_| {
                let _ = started.send(());
                let _ = wait.recv();
                Ok(())
            })
            .await
    });
    held.await.unwrap();
    let queued = host.fixture.store.stats().writes;
    let core = host.module.core().clone();
    let path = cwd.to_str().unwrap().to_owned();
    let caller = tokio::spawn(async move { core.open_project(path).await });
    while host.fixture.store.stats().writes == queued {
        tokio::task::yield_now().await;
    }
    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled());
    let unseen = host
        .fixture
        .store
        .read(|conn| Ok(catalog(conn, "minicode")))
        .await
        .unwrap()
        .unwrap();
    assert!(
        !unseen.iter().any(|project| Path::new(&project.cwd) == cwd),
        "{unseen:?}"
    );
    release.send(()).unwrap();
    holder.await.unwrap().unwrap();

    let after = next_projects(&mut projects).await;
    let left = after
        .iter()
        .find(|project| Path::new(&project.cwd) == cwd)
        .unwrap_or_else(|| panic!("{after:?}"));
    assert!(left.unlisted, "{left:?}");
    assert_eq!(after.len(), before.len() + 1);
}
