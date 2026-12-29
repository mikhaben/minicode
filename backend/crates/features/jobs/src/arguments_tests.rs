use super::*;

#[test]
fn env_validation_refuses_unsent_inline_and_secret_names() {
    let mut env = BTreeMap::new();
    env.insert("RUSTFLAGS".to_owned(), "-Dwarnings".to_owned());
    let err = validate_env(&env, &["FOO".to_owned()]).unwrap_err();
    assert_eq!(err.reason.as_deref(), Some("env_not_sent"));
    assert!(err.message.contains("--env FOO"));

    env.insert("GITHUB_TOKEN".to_owned(), "abc".to_owned());
    let err = validate_env(&env, &[]).unwrap_err();
    assert_eq!(err.reason.as_deref(), Some("secret_env_refused"));
    assert!(err.message.contains("GITHUB_TOKEN"));

    let mut cli_env = BTreeMap::new();
    cli_env.insert("MINICODE_CLI_TOKEN".to_owned(), "xyz".to_owned());
    let err = validate_env(&cli_env, &[]).unwrap_err();
    assert_eq!(err.reason.as_deref(), Some("secret_env_refused"));
}

#[test]
fn argument_rewriting_allows_system_paths_regexes_and_refuses_local_paths() {
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().join("repo");
    fs::create_dir_all(&checkout).unwrap();
    let sub = checkout.join("scripts/check.sh");
    let argv = vec![
        "/bin/zsh".to_owned(),
        "-c".to_owned(),
        "grep /foo/ README.md".to_owned(),
        sub.display().to_string(),
        "--filter=/bar/".to_owned(),
    ];
    let rewritten =
        rewrite_arguments(&argv, &checkout, &checkout, &[], None, "$WORKSPACE").unwrap();
    assert_eq!(rewritten[0], "/bin/zsh");
    assert_eq!(rewritten[2], "grep /foo/ README.md");
    assert_eq!(rewritten[3], "$WORKSPACE/scripts/check.sh");
    assert_eq!(rewritten[4], "--filter=/bar/");

    let bad_inline = vec![
        "/bin/zsh".to_owned(),
        "-c".to_owned(),
        "cat /Users/alice/secret.txt".to_owned(),
    ];
    let err =
        rewrite_arguments(&bad_inline, &checkout, &checkout, &[], None, "$WORKSPACE").unwrap_err();
    assert_eq!(err.reason.as_deref(), Some("local_paths"));

    let bad_arg = vec!["cargo".to_owned(), "/var/custom/file".to_owned()];
    let err =
        rewrite_arguments(&bad_arg, &checkout, &checkout, &[], None, "$WORKSPACE").unwrap_err();
    assert_eq!(err.reason.as_deref(), Some("local_paths"));

    let sibling = dir.path().join("repo-old/a.txt");
    let sibling_argv = vec![
        "/bin/sh".to_owned(),
        "-c".to_owned(),
        format!("cat {}", sibling.display()),
    ];
    let err = rewrite_arguments(&sibling_argv, &checkout, &checkout, &[], None, "$WORKSPACE")
        .unwrap_err();
    assert_eq!(err.reason.as_deref(), Some("local_paths"));

    let env_argv = vec![
        format!("CONFIG={}", sub.display()),
        "cargo".to_owned(),
        "test".to_owned(),
    ];
    let rewritten =
        rewrite_arguments(&env_argv, &checkout, &checkout, &[], None, "$WORKSPACE").unwrap();
    assert_eq!(rewritten[0], "CONFIG=$WORKSPACE/scripts/check.sh");

    let bad_env = vec!["CONFIG=/var/custom/file".to_owned(), "cargo".to_owned()];
    let err =
        rewrite_arguments(&bad_env, &checkout, &checkout, &[], None, "$WORKSPACE").unwrap_err();
    assert_eq!(err.reason.as_deref(), Some("local_paths"));

    let shell_ops = vec![
        "/bin/sh".to_owned(),
        "-c".to_owned(),
        format!(
            "cd {}&& make >{}/out.log",
            checkout.display(),
            checkout.display()
        ),
    ];
    let rewritten =
        rewrite_arguments(&shell_ops, &checkout, &checkout, &[], None, "$WORKSPACE").unwrap();
    assert_eq!(rewritten[2], "cd $WORKSPACE&& make >$WORKSPACE/out.log");
}

#[test]
fn relative_includes_and_spaces_or_unicode_names_pack_and_rewrite() {
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().join("repo");
    let staging = dir.path().join("staging");
    let fixtures = checkout.join("fixtures");
    fs::create_dir_all(&fixtures).unwrap();
    fs::write(fixtures.join("data.bin"), b"abc").unwrap();
    let spaced = checkout.join("test data café.json");
    fs::write(&spaced, b"{}").unwrap();

    let prepared = prepare_includes(
        &["fixtures".to_owned(), "test data café.json".to_owned()],
        &checkout,
        None,
        dir.path(),
        &staging,
    )
    .unwrap();
    assert_eq!(prepared[0].name, "inc-0");
    assert_eq!(prepared[1].name, "inc-1");
    assert_eq!(
        prepared[1].remote_rel,
        ".minicode-includes/inc-1/test data café.json"
    );

    let argv = vec![
        "tool".to_owned(),
        "fixtures/data.bin".to_owned(),
        "--input=fixtures/data.bin".to_owned(),
        "DATA=test data café.json".to_owned(),
    ];
    let rewritten =
        rewrite_arguments(&argv, &checkout, &checkout, &prepared, None, "$WORKSPACE").unwrap();
    assert_eq!(
        rewritten[1],
        "$WORKSPACE/.minicode-includes/inc-0/fixtures/data.bin"
    );
    assert_eq!(
        rewritten[2],
        "--input=$WORKSPACE/.minicode-includes/inc-0/fixtures/data.bin"
    );
    assert_eq!(
        rewritten[3],
        "DATA=$WORKSPACE/.minicode-includes/inc-1/test data café.json"
    );
}

#[test]
fn bare_folder_and_shell_words_are_not_rewritten_while_dot_slash_and_bare_files_are() {
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().join("repo");
    let staging = dir.path().join("staging");
    fs::create_dir_all(checkout.join("test")).unwrap();
    fs::write(checkout.join("test/a.txt"), b"x").unwrap();
    fs::create_dir_all(checkout.join("build")).unwrap();
    fs::write(checkout.join("build/out.txt"), b"y").unwrap();
    fs::write(checkout.join("config.json"), b"{}").unwrap();

    let prepared = prepare_includes(
        &[
            "test".to_owned(),
            "build".to_owned(),
            "config.json".to_owned(),
        ],
        &checkout,
        None,
        dir.path(),
        &staging,
    )
    .unwrap();

    let cargo_test = vec!["cargo".to_owned(), "test".to_owned()];
    let out = rewrite_arguments(
        &cargo_test,
        &checkout,
        &checkout,
        &prepared,
        None,
        "$WORKSPACE",
    )
    .unwrap();
    assert_eq!(out, vec!["cargo", "test"]);

    let shell_bare = vec![
        "/bin/sh".to_owned(),
        "-c".to_owned(),
        "make build".to_owned(),
    ];
    let out = rewrite_arguments(
        &shell_bare,
        &checkout,
        &checkout,
        &prepared,
        None,
        "$WORKSPACE",
    )
    .unwrap();
    assert_eq!(out[2], "make build");

    let dot_slash = vec![
        "/bin/sh".to_owned(),
        "-c".to_owned(),
        "ls ./build".to_owned(),
    ];
    let out = rewrite_arguments(
        &dot_slash,
        &checkout,
        &checkout,
        &prepared,
        None,
        "$WORKSPACE",
    )
    .unwrap();
    assert_eq!(out[2], "ls $WORKSPACE/.minicode-includes/inc-1/build");

    let bare_file = vec![
        "tool".to_owned(),
        "config.json".to_owned(),
        "./build".to_owned(),
    ];
    let out = rewrite_arguments(
        &bare_file,
        &checkout,
        &checkout,
        &prepared,
        None,
        "$WORKSPACE",
    )
    .unwrap();
    assert_eq!(
        out,
        vec![
            "tool",
            "$WORKSPACE/.minicode-includes/inc-2/config.json",
            "$WORKSPACE/.minicode-includes/inc-1/build"
        ]
    );
}

#[test]
fn prepare_includes_preserves_executable_bit() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().join("repo");
    let staging = dir.path().join("staging");
    let unpack = dir.path().join("unpack");
    fs::create_dir_all(&checkout).unwrap();
    let script = dir.path().join("run.sh");
    fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    let prepared = prepare_includes(
        &[script.display().to_string()],
        &checkout,
        None,
        dir.path(),
        &staging,
    )
    .unwrap();
    assert_eq!(prepared.len(), 1);
    let archive = fs::File::open(&prepared[0].archive_path).unwrap();
    let mut tar = tar::Archive::new(archive);
    tar.unpack(&unpack).unwrap();
    let mode = fs::metadata(unpack.join("run.sh"))
        .unwrap()
        .permissions()
        .mode();
    assert_ne!(mode & 0o111, 0, "expected executable bit to be preserved");
}

#[test]
fn prepare_includes_rejects_other_git_repo_and_secrets() {
    let dir = tempfile::tempdir().unwrap();
    let checkout = dir.path().join("repo");
    let other = dir.path().join("other");
    let staging = dir.path().join("staging");
    fs::create_dir_all(&checkout).unwrap();
    fs::create_dir_all(other.join(".git")).unwrap();
    fs::write(other.join("data.txt"), "hello").unwrap();

    let err = prepare_includes(
        &[other.join("data.txt").display().to_string()],
        &checkout,
        None,
        dir.path(),
        &staging,
    )
    .unwrap_err();
    assert_eq!(err.reason.as_deref(), Some("include_other_repo"));

    let secret = checkout.join(".env.local");
    fs::write(&secret, "SECRET=1").unwrap();
    let err = prepare_includes(
        &[secret.display().to_string()],
        &checkout,
        None,
        dir.path(),
        &staging,
    )
    .unwrap_err();
    assert_eq!(err.reason.as_deref(), Some("secret_file_refused"));
}
