use super::Gated;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use minicode_git::checkpoints::CheckpointError;
use minicode_git::checkpoints::service::CheckpointService;
use minicode_git::git::GitService;
use minicode_testkit::gh::{GhCall, GhRule, LOG_ENV, SCENARIO_ENV};
use minicode_testkit::scenario::{FakeLogRecord, read_log};

use super::Place;
use crate::support::daemon::wait_for_file;
use crate::support::{FAKE, alive};

fn service_with_git(place: &Place, binary: &Path, extra: &[(&str, OsString)]) -> CheckpointService {
    let mut env = vec![("MINICODE_GIT_BINARY", binary.as_os_str().to_owned())];
    env.extend(extra.iter().cloned());
    let runner = place.repo.runner_with(&env);
    let home = place.repo.sandbox.home().to_owned();
    CheckpointService::new(&place.data, GitService::new(runner, home.clone()), home)
}

fn fake_link(place: &Place, name: &str) -> PathBuf {
    let dir = place.repo.sandbox.root().join(format!("{name}-bin"));
    std::fs::create_dir_all(&dir).unwrap();
    let link = dir.join(name);
    std::os::unix::fs::symlink(FAKE, &link).unwrap();
    link
}

#[tokio::test]
async fn a_staged_rename_destination_is_not_in_head() {
    let place = Place::new().await;
    place.commit(&[("a.txt", "head\n")]).await;
    place.repo.git(&["mv", "a.txt", "b.txt"]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place.edit("s1", &[("b.txt", Some("agent\n"))]).await;
    place.repo.git(&["reset", "-q", "--", "b.txt"]).await;
    place.write(".gitignore", "b.txt\n");
    let files = place.files("s1").await;
    let reviewed = files.iter().find(|file| file.relative == "b.txt");
    assert!(
        reviewed.is_some_and(|file| file.undoable),
        "the session's edit of b.txt left review: {files:?}"
    );
}

#[tokio::test]
async fn git_that_cannot_start_never_reads_as_untracked() {
    let place = Place::new().await;
    place.commit(&[("a.txt", "head\n")]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    let missing = place.repo.sandbox.root().join("no-git-here");
    let broken = service_with_git(&place, &missing, &[]);
    let a = ["a.txt".to_owned()];
    broken.prepare("s1", place.root(), &a).await.unwrap();
    place.write("a.txt", "agent\n");
    broken.capture("s1", place.root(), &a).await.unwrap();
    let status = broken.status("s1", &place.cwd()).await;
    assert!(status.is_err(), "the review read no Git: {status:?}");
    let settled = broken.settle("s1", place.root(), Vec::new()).await;
    assert!(settled.is_err(), "the settlement read no Git: {settled:?}");
}

#[tokio::test]
async fn a_malformed_cat_file_answer_fails() {
    let place = Place::new().await;
    place.commit(&[("a.txt", "head\n")]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place.edit("s1", &[("a.txt", Some("agent\n"))]).await;
    let reporter = fake_link(&place, "gh");
    let scenario = place.repo.sandbox.root().join("malformed-git.json");
    let root = std::fs::canonicalize(place.root()).unwrap();
    let rules = [
        GhRule {
            args: vec![
                "--no-pager".to_owned(),
                "rev-parse".to_owned(),
                "--show-toplevel".to_owned(),
            ],
            stdout: format!("{}\n", root.display()),
            stderr: String::new(),
            exit: 0,
        },
        GhRule {
            args: vec![
                "--no-pager".to_owned(),
                "rev-parse".to_owned(),
                "--verify".to_owned(),
                "HEAD".to_owned(),
            ],
            stdout: format!("{}\n", "a".repeat(40)),
            stderr: String::new(),
            exit: 0,
        },
        GhRule {
            args: vec!["--no-pager".to_owned(), "diff".to_owned()],
            stdout: String::new(),
            stderr: String::new(),
            exit: 0,
        },
        GhRule {
            args: vec!["--no-pager".to_owned(), "ls-files".to_owned()],
            stdout: String::new(),
            stderr: String::new(),
            exit: 0,
        },
        GhRule {
            args: vec![
                "--no-pager".to_owned(),
                "cat-file".to_owned(),
                "--batch-check".to_owned(),
            ],
            stdout: "malformed\n".to_owned(),
            stderr: String::new(),
            exit: 0,
        },
    ];
    std::fs::write(&scenario, serde_json::to_vec(&rules).unwrap()).unwrap();
    let malformed = service_with_git(
        &place,
        &reporter,
        &[
            (SCENARIO_ENV, scenario.into_os_string()),
            (
                LOG_ENV,
                place
                    .repo
                    .sandbox
                    .root()
                    .join("malformed-git.log")
                    .into_os_string(),
            ),
        ],
    );
    let status = malformed.status("s1", &place.cwd()).await;
    assert!(
        matches!(&status, Err(CheckpointError::Git(message)) if message.contains("batch-check")),
        "the review read a malformed answer: {status:?}"
    );
}

#[tokio::test]
async fn nested_correction_ownership_process_count_depends_on_repositories() {
    let place = Place::new().await;
    place
        .commit(&[
            ("one/app.txt", "A\n"),
            ("two/app.txt", "A\n"),
            ("three/deep/app.txt", "A\n"),
        ])
        .await;
    let parent = place.root().parent().unwrap();
    let cwd = parent.display().to_string();
    place.service.ensure("s1", parent).await.unwrap();
    place
        .edit_in(
            "s1",
            parent,
            &[
                ("repository/one/app.txt", Some("B\n")),
                ("repository/two/app.txt", Some("B\n")),
                ("repository/three/deep/app.txt", Some("B\n")),
            ],
        )
        .await;
    let reporter = fake_link(&place, "gh");
    let scenario = place.repo.sandbox.root().join("ownership-rules.json");
    let log = place.repo.sandbox.root().join("ownership-calls.jsonl");
    let root = std::fs::canonicalize(place.root()).unwrap();
    let rules = [
        GhRule {
            args: vec![
                "--no-pager".to_owned(),
                "rev-parse".to_owned(),
                "--show-toplevel".to_owned(),
            ],
            stdout: format!("{}\n", root.display()),
            stderr: String::new(),
            exit: 0,
        },
        GhRule {
            args: vec![
                "--no-pager".to_owned(),
                "rev-parse".to_owned(),
                "--verify".to_owned(),
                "HEAD".to_owned(),
            ],
            stdout: format!("{}\n", "a".repeat(40)),
            stderr: String::new(),
            exit: 0,
        },
        GhRule {
            args: vec!["--no-pager".to_owned(), "diff".to_owned()],
            stdout: String::new(),
            stderr: String::new(),
            exit: 0,
        },
        GhRule {
            args: vec!["--no-pager".to_owned(), "ls-files".to_owned()],
            stdout: "one/app.txt\0two/app.txt\0three/deep/app.txt\0".to_owned(),
            stderr: String::new(),
            exit: 0,
        },
    ];
    std::fs::write(&scenario, serde_json::to_vec(&rules).unwrap()).unwrap();
    let service = service_with_git(
        &place,
        &reporter,
        &[
            (SCENARIO_ENV, scenario.into_os_string()),
            (LOG_ENV, log.clone().into_os_string()),
        ],
    );
    assert_eq!(service.status("s1", &cwd).await.unwrap().files.len(), 3);
    let calls: Vec<GhCall> = std::fs::read_to_string(log)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let ownership = calls
        .iter()
        .filter(|call| {
            call.args
                .ends_with(&["rev-parse".to_owned(), "--show-toplevel".to_owned()])
        })
        .count();
    assert_eq!(
        ownership, 1,
        "one owning repository across three directories: {calls:?}"
    );
}

#[tokio::test]
async fn the_git_ceiling_cancels_and_reaps_before_failing() {
    let place = Place::new().await;
    place.commit(&[("a.txt", "head\n")]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place.edit("s1", &[("a.txt", Some("agent\n"))]).await;
    let sandbox = place.repo.sandbox.root().to_owned();
    let point = "checkpoints.git.held";
    let scenario = sandbox.join("held.jsonl");
    std::fs::write(&scenario, format!("{{\"pause\": \"{point}\"}}\n")).unwrap();
    let log = sandbox.join("held-log.jsonl");
    let held_git = fake_link(&place, "held-git");
    let extra = [
        ("MINICODE_FAKE_SCENARIO", scenario.into_os_string()),
        ("MINICODE_FAKE_LOG", log.clone().into_os_string()),
        ("MINICODE_TEST_PAUSE", OsString::from(point)),
    ];
    let held = service_with_git(&place, &held_git, &extra);
    let reached = sandbox.join(format!("pause/{point}.reached"));
    tokio::time::pause();
    let cwd = place.cwd();
    let reading = tokio::spawn(async move { held.status("s1", &cwd).await });
    tokio::task::spawn_blocking(move || wait_for_file(&reached))
        .await
        .unwrap();
    let error = reading.await.unwrap().unwrap_err();
    assert!(
        matches!(&error, CheckpointError::GitTimeout { command } if command == "rev-parse"),
        "{error:?}"
    );
    let started: Vec<u32> = read_log(&log)
        .unwrap()
        .into_iter()
        .filter_map(|record| match record {
            FakeLogRecord::Started { pid, .. } => Some(pid),
            _ => None,
        })
        .collect();
    assert_eq!(started.len(), 1, "{started:?}");
    assert!(!alive(started[0]), "the timed-out Git still runs");
}
