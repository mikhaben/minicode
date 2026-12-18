use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use minicode_platform::fs::ensure_private_dir;
use serde_json::json;

use super::super::assert_exit;
use super::{assert_untouched, current_build, message, wire_error};
use crate::support::service::{Build, ServiceFixture};

const ELSEWHERE: &str = "00000000-0000-4000-8000-000000000000";

async fn environment_of(fixture: &ServiceFixture) -> String {
    fixture
        .daemon()
        .connect()
        .await
        .welcome()
        .environment_id
        .clone()
}

fn install_expecting(
    fixture: &ServiceFixture,
    build: &Build,
    environment: &str,
) -> std::process::Output {
    fixture.install_with(build, &["--expect-environment", environment], &[])
}

fn tree(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path.clone());
            }
            found.push(path);
        }
    }
    found.sort();
    found
}

#[tokio::test]
async fn an_install_expecting_the_machine_s_environment_installs() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    assert_exit(&fixture.install(&a, &[]), 0);
    let environment = environment_of(&fixture).await;

    assert_exit(&install_expecting(&fixture, &b, &environment), 0);
    assert_eq!(fixture.answering().await, b.id);
}

#[tokio::test]
async fn an_install_expecting_another_environment_changes_and_records_nothing() {
    let fixture = ServiceFixture::new();
    let (a, b) = (fixture.payload("a"), fixture.payload("b"));
    assert_exit(&fixture.install(&a, &[]), 0);
    let environment = environment_of(&fixture).await;
    let serving = fixture.daemon().endpoint();
    let recorded = std::fs::read(fixture.daemon().data("server/last-install.json")).unwrap();
    let before = fixture.calls().len();

    let refused = install_expecting(&fixture, &b, ELSEWHERE);
    assert_exit(&refused, 1);
    let error = wire_error(&refused);
    assert_eq!(error["reason"], "environment_mismatch", "{error}");
    assert_eq!(
        error["current"],
        json!({ "environmentId": environment }),
        "{error}"
    );
    assert!(
        message(&refused).contains(ELSEWHERE) && message(&refused).contains(&environment),
        "the refusal names the expected and the found id: {}",
        message(&refused)
    );
    assert_untouched(&fixture.calls()[before..]);
    assert_eq!(
        fixture.daemon().endpoint().pid,
        serving.pid,
        "the daemon kept serving"
    );
    assert_eq!(fixture.answering().await, a.id);
    assert_eq!(current_build(&fixture), a.id);
    assert_eq!(
        std::fs::read(fixture.daemon().data("server/last-install.json")).unwrap(),
        recorded,
        "a refused environment is not recorded"
    );
}

#[tokio::test]
async fn an_install_expecting_an_environment_refuses_a_data_folder_without_a_database() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    let data = fixture.daemon().data_dir();
    let before = tree(&data);
    let calls = fixture.calls().len();

    let refused = install_expecting(&fixture, &a, ELSEWHERE);
    assert_exit(&refused, 1);
    let error = wire_error(&refused);
    assert_eq!(error["reason"], "environment_unknown", "{error}");
    assert!(error.get("current").is_none(), "{error}");
    assert_eq!(
        tree(&data),
        before,
        "nothing was written to the data folder"
    );
    assert_untouched(&fixture.calls()[calls..]);

    assert_exit(&fixture.install(&a, &[]), 0);
    assert_eq!(fixture.answering().await, a.id);
}

#[tokio::test]
async fn an_install_expecting_an_environment_refuses_a_database_of_another_program() {
    let fixture = ServiceFixture::new();
    let a = fixture.payload("a");
    let data = fixture.daemon().data_dir();
    ensure_private_dir(&data.join("db")).unwrap();
    let db = data.join("db/host.db");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("CREATE TABLE metadata (key TEXT, value TEXT);")
        .unwrap();
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o600)).unwrap();

    let refused = install_expecting(&fixture, &a, ELSEWHERE);
    assert_exit(&refused, 1);
    assert_eq!(wire_error(&refused)["reason"], "environment_unknown");
    assert!(!fixture.daemon().data("server/last-install.json").exists());

    let unflagged = fixture.install(&a, &[]);
    assert_eq!(
        wire_error(&unflagged)["reason"],
        "update_refused",
        "without the flag the rehearsal refuses as before"
    );
}
