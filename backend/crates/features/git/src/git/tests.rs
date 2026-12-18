use super::*;

#[tokio::test]
async fn rh_structured_read_overflow_is_a_typed_visible_limit() {
    use minicode_kernel::error::{BackendError, ErrorCode};
    use minicode_kernel::{EnvMap, GuardConfig};
    use minicode_platform::process::LoginEnvironment;
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let config = root.path().join("empty-config");
    std::fs::write(&config, b"").unwrap();
    let mut env = EnvMap::default();
    for (key, value) in [
        ("HOME", home.as_os_str()),
        ("MINICODE_TEST_ROOT", root.path().as_os_str()),
        ("GIT_CONFIG_GLOBAL", config.as_os_str()),
        ("GIT_CONFIG_SYSTEM", config.as_os_str()),
        ("MINICODE_GIT_BINARY", std::ffi::OsStr::new("/usr/bin/git")),
        ("MINICODE_TEST", std::ffi::OsStr::new("1")),
    ] {
        env.0.insert(key.into(), value.to_owned());
    }
    let runner = GitRunner::with_user_umask(
        std::sync::Arc::new(LoginEnvironment::new(None, true).with_inherited(env)),
        GuardConfig {
            guard_exe: root.path().join("unused-guard"),
            admission: None,
        },
        0o022,
    )
    .unwrap();
    let service = GitService::new(runner.clone(), home);
    let mut options = runner.options();
    options.max_bytes = 1;
    let error = service
        .read(root.path(), &["--version"], options)
        .await
        .unwrap_err();
    let error: BackendError = error.into();
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert!(
        error
            .message
            .contains("git_output_bytes=16777216, asked for "),
        "{error:?}"
    );
}

#[test]
fn repository_paths_stay_inside() {
    assert_eq!(
        resolve_repo_path(" src\\main.rs ").unwrap(),
        " src\\main.rs "
    );
    assert_eq!(resolve_repo_path("*.rs").unwrap(), "*.rs");
    for bad in [
        "",
        "/etc/passwd",
        "a/../b",
        "a/./b",
        "a//b",
        "a/",
        "..",
        "a\0b",
    ] {
        assert!(
            matches!(
                resolve_repo_path(bad),
                Err(GitServiceError::Refused {
                    reason: "path_invalid",
                    ..
                })
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn numstat_and_name_status_records_parse() {
    assert_eq!(
        numstat_records("3\t1\ta.txt\0-\t-\timg.png\0bad\0"),
        [("a.txt".to_owned(), 3, 1), ("img.png".to_owned(), 0, 0)]
    );
    assert_eq!(
        numstat_records("1\t0\tname\twith tab\0"),
        [("name\twith tab".to_owned(), 1, 0)]
    );
    assert_eq!(
        name_status_records("M\0a.txt\0A\0b.txt\0"),
        [
            ("M".to_owned(), "a.txt".to_owned()),
            ("A".to_owned(), "b.txt".to_owned())
        ]
    );
}

#[test]
fn the_signing_hint_only_adds_to_a_signing_failure() {
    let hinted = with_signing_hint(GitServiceError::Failed(
        "error: gpg failed to sign the data".to_owned(),
    ));
    assert!(matches!(&hinted, GitServiceError::Failed(message)
        if message.starts_with("error: gpg failed to sign the data\n\n")
            && message.ends_with("or an unlocked agent.")));
    let other = with_signing_hint(GitServiceError::Failed("hook failed".to_owned()));
    assert!(matches!(other, GitServiceError::Failed(message) if message == "hook failed"));
}

#[test]
fn file_diff_names_its_status_and_hides_binary_sides() {
    let root = Path::new("/r");
    let diff = diff_sides(
        root,
        "a".to_owned(),
        Side::Bytes(b"old".to_vec()),
        Side::Missing,
        false,
        false,
    );
    assert_eq!(diff.status, GitFileStatus::Deleted);
    let diff = diff_sides(
        root,
        "a".to_owned(),
        Side::Missing,
        Side::Bytes(b"new".to_vec()),
        false,
        false,
    );
    assert_eq!(diff.status, GitFileStatus::Untracked);
    let diff = diff_sides(
        root,
        "a".to_owned(),
        Side::Bytes(b"a\0b".to_vec()),
        Side::Bytes(b"c".to_vec()),
        true,
        false,
    );
    assert!(diff.binary && diff.original.is_empty() && diff.current.is_empty());
    let diff = diff_sides(
        root,
        "a".to_owned(),
        Side::Bytes(Vec::new()),
        Side::TooLarge,
        true,
        true,
    );
    assert_eq!(diff.status, GitFileStatus::Added);
    assert!(diff.too_large);
}
