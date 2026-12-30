use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use minicode_kernel::{EnvMap, GuardConfig};
use minicode_platform::process::LoginEnvironment;
use minicode_platform::process::git::GitRunner;

use super::{bundle, cleanup_stale_job_refs, is_secret_path, sha256_file, snapshot};

fn test_git() -> GitRunner {
    let mut env = EnvMap::default();
    if let Some(path) = std::env::var_os("PATH") {
        env.0.insert("PATH".into(), path);
    }
    let login = Arc::new(LoginEnvironment::inherited_only(env));
    let guard = GuardConfig {
        guard_exe: std::env::current_exe().unwrap(),
        admission: None,
    };
    GitRunner::with_user_umask(login, guard, 0o022)
        .unwrap()
        .without_path_refresh()
}

fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "tester@localhost")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "tester@localhost")
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn init_repo(dir: &Path) {
    run_git(dir, &["init", "-q"]);
    fs::write(dir.join(".gitignore"), "ignored.txt\n").unwrap();
    fs::write(dir.join("tracked.txt"), "v1\n").unwrap();
    fs::write(dir.join("keep.txt"), "keep\n").unwrap();
    run_git(dir, &["add", "-A"]);
    run_git(dir, &["commit", "-q", "-m", "initial"]);
}

#[test]
fn secret_path_rule_matches_expected_names_and_allows_env_example() {
    for secret in [
        ".env",
        ".env.local",
        "dir/.env.production",
        "cert.pem",
        "signing.p12",
        "private.key",
        "app.mobileprovision",
        "id_rsa",
        "id_ed25519.pub",
        "credentials.json",
        "credentials-prod.json",
        "google-services.json",
        "google-services-dev.json",
    ] {
        assert!(is_secret_path(Path::new(secret)), "{secret}");
    }
    for ok in [
        ".env.example",
        "src/main.rs",
        "config.json",
        "README.md",
        "keystore.txt",
    ] {
        assert!(!is_secret_path(Path::new(ok)), "{ok}");
    }
}

#[tokio::test]
async fn snapshot_handles_normal_checkout_worktree_repeat_unknown_have_and_preserves_index() {
    let git = test_git();
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);

    let clean = snapshot(&git, &repo, "job-clean").await.unwrap();
    assert!(!clean.dirty);
    let head = run_git(&repo, &["rev-parse", "HEAD"]).trim().to_owned();
    assert_eq!(clean.commit, head);

    fs::write(repo.join("ignored.txt"), "must not arrive\n").unwrap();
    fs::write(repo.join("tracked.txt"), "unstaged change\n").unwrap();
    fs::write(repo.join("staged.txt"), "staged\n").unwrap();
    run_git(&repo, &["add", "staged.txt"]);
    fs::write(repo.join("untracked.txt"), "new\n").unwrap();
    fs::remove_file(repo.join("keep.txt")).unwrap();

    let status_before = run_git(&repo, &["status", "--porcelain=v2"]);
    let index_path = repo.join(".git/index");
    let index_before = sha256_file(&index_path).unwrap();

    let snap1 = snapshot(&git, &repo, "job-dirty-1").await.unwrap();
    let snap2 = snapshot(&git, &repo, "job-dirty-2").await.unwrap();
    assert!(snap1.dirty);
    assert_eq!(snap1.commit, snap2.commit);

    assert_eq!(run_git(&repo, &["status", "--porcelain=v2"]), status_before);
    assert_eq!(sha256_file(&index_path).unwrap(), index_before);

    let bundles = dir.path().join("bundles");
    let bundled = bundle(
        &git,
        &snap1,
        "job-dirty-1",
        &[
            "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef".to_owned(),
            head.clone(),
        ],
        &bundles,
    )
    .await
    .unwrap()
    .expect("bundle created");
    assert!(bundled.bytes > 0);
    assert_eq!(
        run_git(&repo, &["for-each-ref", "refs/minicode/jobs"]).trim(),
        ""
    );

    let already = bundle(
        &git,
        &snap1,
        "job-dirty-2",
        std::slice::from_ref(&snap1.commit),
        &bundles,
    )
    .await
    .unwrap();
    assert!(already.is_none());

    let worktree = dir.path().join("wt");
    run_git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "wt-branch",
            worktree.to_str().unwrap(),
        ],
    );
    fs::write(worktree.join("wt-file.txt"), "hello\n").unwrap();
    let wt_status_before = run_git(&worktree, &["status", "--porcelain=v2"]);
    let wt_snap = snapshot(&git, &worktree, "job-wt").await.unwrap();
    assert!(wt_snap.dirty);
    assert_eq!(
        run_git(&worktree, &["status", "--porcelain=v2"]),
        wt_status_before
    );

    run_git(&repo, &["update-ref", "refs/minicode/jobs/stale", &head]);
    cleanup_stale_job_refs(&git, &repo).await;
    assert_eq!(
        run_git(&repo, &["for-each-ref", "refs/minicode/jobs"]).trim(),
        ""
    );
}

#[tokio::test]
async fn snapshot_refuses_staged_env_non_git_and_no_commits() {
    let git = test_git();
    let dir = tempfile::tempdir().unwrap();

    let plain = dir.path().join("plain");
    fs::create_dir_all(&plain).unwrap();
    let err = snapshot(&git, &plain, "j1").await.unwrap_err();
    assert_eq!(err.reason.as_deref(), Some("not_a_git_repo"));

    let empty = dir.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    run_git(&empty, &["init", "-q"]);
    let err = snapshot(&git, &empty, "j2").await.unwrap_err();
    assert_eq!(err.reason.as_deref(), Some("no_commits"));

    let repo = dir.path().join("secret-repo");
    fs::create_dir_all(&repo).unwrap();
    init_repo(&repo);
    fs::write(repo.join(".env"), "API_KEY=123\n").unwrap();
    run_git(&repo, &["add", "-f", ".env"]);
    let err = snapshot(&git, &repo, "j3").await.unwrap_err();
    assert_eq!(err.reason.as_deref(), Some("secret_file_refused"));
    assert!(err.message.contains(".env"), "{}", err.message);

    run_git(&repo, &["commit", "-q", "-m", "commit env"]);
    fs::remove_file(repo.join(".env")).unwrap();
    let deleted_snap = snapshot(&git, &repo, "j4").await.unwrap();
    assert!(deleted_snap.dirty);
}
