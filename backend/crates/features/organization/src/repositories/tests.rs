use super::*;
use minicode_kernel::{EnvMap, GuardConfig};
use minicode_platform::process::LoginEnvironment;

fn repository(root: &Path) {
    let git = root.join(".git");
    std::fs::create_dir_all(git.join("objects")).expect("objects");
    std::fs::create_dir_all(git.join("refs")).expect("refs");
    std::fs::write(git.join("HEAD"), "ref: refs/heads/main\n").expect("HEAD");
    std::fs::write(
        git.join("config"),
        "[remote \"origin\"]\nurl = git@HOST:Owner/Repo.git\n",
    )
    .expect("config");
}

fn reader(root: &Path, binary: &str, extra: &[(&str, String)]) -> Repositories {
    let global = root.join("global-git-config");
    std::fs::write(
        &global,
        "[remote \"origin\"]\nurl = git@global.invalid:owner/unrelated\n",
    )
    .expect("global remote");
    let mut env = EnvMap::default();
    for (key, value) in [
        ("MINICODE_GIT_BINARY", binary.to_owned()),
        ("HOME", root.to_string_lossy().into_owned()),
        ("GIT_CONFIG_NOSYSTEM", "1".to_owned()),
        ("GIT_CONFIG_GLOBAL", global.to_string_lossy().into_owned()),
    ] {
        env.0.insert(key.into(), value.into());
    }
    for (key, value) in extra {
        env.0.insert((*key).into(), value.into());
    }
    Repositories::new(
        GitRunner::with_user_umask(
            Arc::new(LoginEnvironment::new(None, true).with_inherited(env)),
            GuardConfig {
                guard_exe: "minicode-host".into(),
                admission: None,
            },
            0o022,
        )
        .expect("isolated git"),
    )
}

fn project(path: &Path) -> HostProject {
    serde_json::from_value(serde_json::json!({"id":path,"name":"p","cwd":path})).expect("project")
}

#[tokio::test]
async fn project_catalog_does_not_run_git_and_background_refresh_updates_cached_identity() {
    let root = tempfile::tempdir().expect("root");
    repository(root.path());
    let reader = reader(root.path(), "/usr/bin/git", &[]);
    let mut projects = [project(root.path())];
    reader.decorate(&mut projects).await;
    assert_eq!(
        projects[0].repository_key, None,
        "catalog reads return before git"
    );
    let stop = CancellationToken::new();
    assert!(reader.refresh(&stop).await);
    reader.decorate(&mut projects).await;
    assert_eq!(
        projects[0].repository_key.as_deref(),
        Some("host/owner/repo")
    );
    assert!(
        !reader.refresh(&stop).await,
        "an unchanged config reuses its cached key"
    );
    std::fs::write(
        root.path().join(".git/config"),
        "[remote \"origin\"]\nurl = file:///local/repo\n[remote \"backup\"]\nurl = https://host/owner/another.git\n",
    )
    .expect("changed remote");
    assert!(reader.refresh(&stop).await);
    reader.decorate(&mut projects).await;
    assert_eq!(
        projects[0].repository_key.as_deref(),
        Some("host/owner/another")
    );
    std::fs::write(root.path().join(".git/config"), "").expect("no remotes");
    assert!(reader.refresh(&stop).await);
    reader.decorate(&mut projects).await;
    assert_eq!(
        projects[0].repository_key, None,
        "global configuration is not a repository identity"
    );
}

#[tokio::test]
async fn repository_subfolder_keys_keep_the_relative_project_path() {
    let root = tempfile::tempdir().expect("root");
    repository(root.path());
    let a = root.path().join("packages/a");
    let b = root.path().join("packages/b");
    std::fs::create_dir_all(&a).expect("a");
    std::fs::create_dir_all(&b).expect("b");
    let reader = reader(root.path(), "/usr/bin/git", &[]);
    let mut projects = [project(root.path()), project(&a), project(&b)];
    reader.decorate(&mut projects).await;
    reader.refresh(&CancellationToken::new()).await;
    reader.decorate(&mut projects).await;
    assert_eq!(
        projects.map(|project| project.repository_key),
        [
            Some("host/owner/repo".into()),
            Some("host/owner/repo//packages/a".into()),
            Some("host/owner/repo//packages/b".into()),
        ]
    );
}

#[tokio::test]
async fn nonrepositories_are_cached_without_probing_git_and_becoming_a_repository_invalidates_them()
{
    let root = tempfile::tempdir().expect("root");
    let reader = reader(root.path(), "/usr/bin/git", &[]);
    let mut projects = [project(root.path())];
    reader.decorate(&mut projects).await;
    reader.refresh(&CancellationToken::new()).await;
    assert!(
        !reader.state.lock().expect("state").git_checked,
        "no git invocation for a plain folder"
    );
    assert!(reader.state.lock().expect("state").paths[root.path().to_str().expect("path")].checked);
    repository(root.path());
    assert!(reader.refresh(&CancellationToken::new()).await);
    reader.decorate(&mut projects).await;
    assert_eq!(
        projects[0].repository_key.as_deref(),
        Some("host/owner/repo")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_stalled_git_read_is_bounded_and_catalog_reads_never_wait_for_it() {
    let root = tempfile::tempdir().expect("root");
    repository(root.path());
    let executable = std::env::current_exe()
        .expect("test executable")
        .parent()
        .and_then(Path::parent)
        .expect("workspace profile")
        .join("fake-harness");
    assert!(
        executable.is_file(),
        "run the backend workspace feature set to build fake-harness"
    );
    let scenario = root.path().join("held.jsonl");
    std::fs::write(&scenario, "{\"pause\":\"repository.read\"}\n{\"exit\":1}\n").expect("scenario");
    let reader = reader(
        root.path(),
        executable.to_str().expect("path"),
        &[
            ("MINICODE_TEST", "1".into()),
            (
                "MINICODE_TEST_ROOT",
                root.path().to_string_lossy().into_owned(),
            ),
            ("MINICODE_TEST_PAUSE", "repository.read".into()),
            (
                "MINICODE_FAKE_SCENARIO",
                scenario.to_string_lossy().into_owned(),
            ),
        ],
    );
    let mut projects = [project(root.path())];
    reader.decorate(&mut projects).await;
    let stop = CancellationToken::new();
    tokio::time::pause();
    let refresh = reader.refresh(&stop);
    tokio::pin!(refresh);
    let reached = root.path().join("pause/repository.read.reached");
    let started = std::time::Instant::now();
    tokio::select! {
        _ = &mut refresh => panic!("the synthetic git read ended before reaching its pause point"),
        _ = async {
            while !reached.try_exists().expect("pause signal") {
                assert!(started.elapsed() < Duration::from_secs(10), "synthetic git did not reach its pause point within 10 seconds");
                tokio::task::yield_now().await;
            }
        } => {}
    }
    {
        let decorated = reader.decorate(&mut projects);
        tokio::pin!(decorated);
        tokio::select! {
            biased;
            _ = &mut decorated => {},
            _ = tokio::task::yield_now() => panic!("catalog decoration waited for a process"),
        }
    }
    tokio::time::advance(READ_DEADLINE).await;
    tokio::time::resume();
    tokio::time::timeout(Duration::from_secs(2), refresh)
        .await
        .expect("deadline and process cleanup");
    assert_eq!(projects[0].repository_key, None);
    assert!(
        !reader.state.lock().expect("state").paths[root.path().to_str().expect("path")].checked
    );
    assert!(
        !reader.refresh(&stop).await,
        "the backoff prevents an immediate second process"
    );
    std::fs::write(root.path().join("pause/repository.read.release"), "").expect("release retry");
    tokio::time::pause();
    tokio::time::advance(FRESHNESS).await;
    tokio::time::resume();
    reader.refresh(&stop).await;
    let state = reader.state.lock().expect("state");
    let entry = &state.paths[root.path().to_str().expect("path")];
    assert!(
        entry.checked,
        "the same unchanged config is retried after a deadline"
    );
    assert!(
        entry.retry.is_none(),
        "a definitive no-remote result stops retrying"
    );
}

#[tokio::test(start_paused = true)]
async fn transient_repository_failures_back_off_but_config_changes_reset_the_delay() {
    let root = tempfile::tempdir().expect("root");
    repository(root.path());
    let reader = reader(root.path(), "/usr/bin/git", &[]);
    let path = root.path().to_str().expect("path").to_owned();
    let stamp = stamp(root.path()).await.expect("config");
    for seconds in [5, 10, 20, 40, 60, 60] {
        reader.store(path.clone(), Some(stamp.clone()), Err(()));
        let state = reader.state.lock().expect("state");
        let entry = &state.paths[&path];
        assert!(!entry.checked);
        let retry = entry.retry.as_ref().expect("retryable failure");
        assert_eq!(retry.delay, Duration::from_secs(seconds));
        assert_eq!(retry.at, Instant::now() + Duration::from_secs(seconds));
    }
    let mut changed = stamp.clone();
    changed.bytes += 1;
    reader.store(path.clone(), Some(changed.clone()), Err(()));
    assert_eq!(
        reader.state.lock().expect("state").paths[&path]
            .retry
            .as_ref()
            .expect("retry")
            .delay,
        FRESHNESS
    );
    reader.store(path.clone(), Some(changed), Ok(None));
    let state = reader.state.lock().expect("state");
    assert!(state.paths[&path].checked);
    assert!(state.paths[&path].retry.is_none());
}

#[tokio::test]
async fn missing_git_is_remembered_for_all_projects_without_login_shell_refresh() {
    let root = tempfile::tempdir().expect("root");
    let first = root.path().join("first");
    let second = root.path().join("second");
    repository(&first);
    repository(&second);
    let missing = root.path().join("missing-git");
    let reader = reader(root.path(), missing.to_str().expect("path"), &[]);
    let mut projects = [project(&first), project(&second)];
    reader.decorate(&mut projects).await;
    assert!(!reader.refresh(&CancellationToken::new()).await);
    let state = reader.state.lock().expect("state");
    assert!(state.git_missing);
    assert!(
        state
            .paths
            .values()
            .all(|entry| entry.checked && entry.key.is_none())
    );
}
