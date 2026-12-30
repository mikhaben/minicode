use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use minicode_harness::api::{DiffHunk, EditReceipt, GateCall, Written};
use minicode_kernel::{EnvMap, GuardConfig};
use minicode_platform::process::LoginEnvironment;
use minicode_platform::process::git::GitRunner;

use crate::checkpoints::CheckpointService;
use crate::git::GitService;

struct TestRepo {
    _root: tempfile::TempDir,
    home: PathBuf,
    repo: PathBuf,
    data: PathBuf,
}

impl TestRepo {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let repo = root.path().join("repo");
        let data = root.path().join("checkpoints");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let config = root.path().join("empty-config");
        std::fs::write(&config, b"").unwrap();
        let run_git = |args: &[&str]| {
            let status = Command::new("/usr/bin/git")
                .current_dir(&repo)
                .env("HOME", &home)
                .env("GIT_CONFIG_GLOBAL", &config)
                .env("GIT_CONFIG_SYSTEM", &config)
                .env("GIT_AUTHOR_NAME", "Test")
                .env("GIT_AUTHOR_EMAIL", "test@example.com")
                .env("GIT_COMMITTER_NAME", "Test")
                .env("GIT_COMMITTER_EMAIL", "test@example.com")
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "git {args:?}");
        };
        run_git(&["init", "-q"]);
        std::fs::write(repo.join("README.md"), "base\n").unwrap();
        run_git(&["add", "README.md"]);
        run_git(&["commit", "-q", "-m", "init"]);

        Self {
            _root: root,
            home,
            repo,
            data,
        }
    }

    fn service_with_git(&self, git_binary: &Path) -> CheckpointService {
        let config = self._root.path().join("empty-config");
        let mut env = EnvMap::default();
        for (key, value) in [
            ("HOME", self.home.as_os_str()),
            ("MINICODE_TEST_ROOT", self._root.path().as_os_str()),
            ("GIT_CONFIG_GLOBAL", config.as_os_str()),
            ("GIT_CONFIG_SYSTEM", config.as_os_str()),
            ("MINICODE_GIT_BINARY", git_binary.as_os_str()),
            ("MINICODE_TEST", std::ffi::OsStr::new("1")),
        ] {
            env.0.insert(key.into(), value.to_owned());
        }
        let runner = GitRunner::with_user_umask(
            Arc::new(LoginEnvironment::new(None, true).with_inherited(env)),
            GuardConfig {
                guard_exe: self._root.path().join("unused-guard"),
                admission: None,
            },
            0o022,
        )
        .unwrap();
        CheckpointService::new(
            &self.data,
            GitService::new(runner, self.home.clone()),
            self.home.clone(),
        )
    }

    fn service(&self) -> CheckpointService {
        self.service_with_git(Path::new("/usr/bin/git"))
    }

    fn cwd(&self) -> String {
        self.repo.to_string_lossy().into_owned()
    }
}

fn acp_no_old_receipt(path: &Path, new_text: &str) -> EditReceipt {
    EditReceipt {
        path: path.to_string_lossy().into_owned(),
        original: None,
        written: Written::AcpDiff {
            diffs: vec![DiffHunk {
                old: None,
                new: new_text.to_owned(),
            }],
        },
    }
}

#[tokio::test]
async fn gate_after_releases_call_and_treats_failed_git_lookup_as_no_proof() {
    let fixture = TestRepo::new();
    let service = fixture.service();
    let broken = fixture.service_with_git(&fixture._root.path().join("missing-git"));
    let cwd = fixture.cwd();
    let sid = "gate-after-git-fail";
    let file = fixture.repo.join("new.txt");

    service.ensure(sid, &fixture.repo).await.unwrap();

    std::fs::write(&file, "hello").unwrap();
    service
        .gate_before(
            sid,
            &fixture.repo,
            GateCall {
                call_id: "c1".into(),
                paths: vec![file.to_string_lossy().into_owned()],
            },
        )
        .await
        .unwrap();

    broken
        .gate_after(
            sid,
            &fixture.repo,
            "c1",
            vec![acp_no_old_receipt(&file, "hello")],
        )
        .await
        .expect("failed git lookup must degrade to no proof instead of aborting gate_after");

    let status_after_c1 = service.status(sid, &cwd).await.unwrap();
    let entry_c1 = status_after_c1
        .files
        .iter()
        .find(|entry| entry.relative == "new.txt")
        .expect("new.txt listed after c1");
    assert!(
        !entry_c1.undoable,
        "failed git proof on first edit must leave file honestly not undoable: {entry_c1:?}"
    );

    tokio::time::timeout(
        Duration::from_secs(2),
        service.gate_before(
            sid,
            &fixture.repo,
            GateCall {
                call_id: "c2".into(),
                paths: vec![file.to_string_lossy().into_owned()],
            },
        ),
    )
    .await
    .expect("first call's reservation must be released even when git lookup fails")
    .unwrap();
    std::fs::write(&file, "hello world").unwrap();
    service
        .gate_after(
            sid,
            &fixture.repo,
            "c2",
            vec![EditReceipt {
                path: file.to_string_lossy().into_owned(),
                original: Some("hello".into()),
                written: Written::AcpDiff {
                    diffs: vec![DiffHunk {
                        old: Some("hello".into()),
                        new: "hello world".into(),
                    }],
                },
            }],
        )
        .await
        .unwrap();
    service
        .settle(sid, &fixture.repo, Vec::new())
        .await
        .unwrap();
    service
        .undo(sid, &cwd, Some("new.txt"), None)
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "hello");
}

#[tokio::test]
async fn turn_start_records_incomplete_scan_when_untracked_listing_fails() {
    let fixture = TestRepo::new();
    let service = fixture.service();
    let cwd = fixture.cwd();
    let sid = "turn-start-untracked-fail";
    let existing = fixture.repo.join("existing_empty.txt");
    std::fs::write(&existing, "").unwrap();

    let index = fixture.repo.join(".git/index");
    let saved_index = std::fs::read(&index).unwrap();
    std::fs::write(&index, b"corrupt-index").unwrap();
    service.ensure(sid, &fixture.repo).await.unwrap();
    std::fs::write(&index, saved_index).unwrap();

    std::fs::write(&existing, "hello").unwrap();
    service
        .gate_before(
            sid,
            &fixture.repo,
            GateCall {
                call_id: "c1".into(),
                paths: vec![existing.to_string_lossy().into_owned()],
            },
        )
        .await
        .unwrap();
    service
        .gate_after(
            sid,
            &fixture.repo,
            "c1",
            vec![acp_no_old_receipt(&existing, "hello")],
        )
        .await
        .unwrap();
    service
        .settle(sid, &fixture.repo, Vec::new())
        .await
        .unwrap();

    let status = service.status(sid, &cwd).await.unwrap();
    let entry = status
        .files
        .iter()
        .find(|entry| entry.relative == "existing_empty.txt")
        .expect("existing_empty.txt listed");
    assert!(
        !entry.undoable,
        "incomplete turn-start scan must not infer Missing and delete an existing empty file: {entry:?}"
    );
}
