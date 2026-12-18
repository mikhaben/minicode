use super::*;

#[test]
fn bridge_arguments_request_ssh_compression() {
    let target = validate_target("user@example.test", None).unwrap();
    for mux in [Mux::Alone, Mux::Through(Path::new("/unused/control"))] {
        let args = ssh_args(&target, Prompting::Nobody, mux, Some(&bridge_command()));
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "-o" && pair[1] == "Compression=yes")
        );
    }
}

#[test]
fn every_run_clears_forwardings_leaves_host_key_checking_to_the_user_and_sets_its_password_tries() {
    assert_eq!(Prompting::of(None), Prompting::Nobody);
    let route = PromptRoute {
        job_id: "job".into(),
        client: minicode_kernel::ClientId("d1".into()),
        connection: 0,
        machine_id: None,
    };
    assert_eq!(
        Prompting::of(Some(&Answers::Client(route))),
        Prompting::Client
    );
    assert_eq!(
        Prompting::of(Some(&Answers::Held(Password::new("p:", "hunter2")))),
        Prompting::Held
    );

    let target = validate_target("user@example.test", Some(2222)).unwrap();
    let control = Path::new("/unused/control");
    for (prompting, batch, tries) in [
        (
            Prompting::Nobody,
            "BatchMode=yes",
            "NumberOfPasswordPrompts=3",
        ),
        (
            Prompting::Client,
            "BatchMode=no",
            "NumberOfPasswordPrompts=3",
        ),
        (Prompting::Held, "BatchMode=no", "NumberOfPasswordPrompts=1"),
    ] {
        for mux in [Mux::Alone, Mux::Master(control), Mux::Through(control)] {
            let args = ssh_args(&target, prompting, mux, Some(&bridge_command()));
            let options: Vec<String> = args
                .windows(2)
                .filter(|pair| pair[0] == "-o")
                .map(|pair| pair[1].to_string_lossy().into_owned())
                .collect();
            assert!(options.iter().any(|option| option == batch), "{args:?}");
            let all_tries: Vec<&String> = options
                .iter()
                .filter(|option| option.starts_with("NumberOfPasswordPrompts="))
                .collect();
            assert_eq!(all_tries, [tries], "{args:?}");
            assert!(
                options
                    .iter()
                    .any(|option| option == "ClearAllForwardings=yes"),
                "{args:?}"
            );
            assert!(
                args.iter().all(|arg| !arg
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .contains("stricthostkeychecking")),
                "{args:?}"
            );
        }
    }
}

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Scratch {
        let path = Path::new("/tmp").join(format!("mc-ssh-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir(&path).unwrap();
        Scratch(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn assert_limit(error: &BackendError, message: &str) {
    assert_eq!(error.code, ErrorCode::LimitExceeded, "{}", error.message);
    assert_eq!(error.message, message);
}

#[test]
fn a_target_is_refused_past_its_bytes_or_when_ssh_would_misread_it() {
    let host = "h".repeat(255);
    assert_eq!(
        validate_target(&format!(" {host} "), Some(22))
            .unwrap()
            .target,
        host
    );
    assert_limit(
        &validate_target(&format!("{host}h"), None).unwrap_err(),
        "The SSH target is too long: ssh_target_bytes=255, asked for 256",
    );
    for (target, port) in [
        ("-oProxyCommand=sh", None),
        ("", None),
        ("me@you@host", None),
        ("@host", None),
        ("me@", None),
        ("host;rm", None),
        ("host", Some(0)),
    ] {
        let error = validate_target(target, port).unwrap_err();
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::BadRequest, Some("invalid_target")),
            "{target:?} {port:?}"
        );
    }
    assert!(validate_target("me@[::1]", Some(2222)).is_ok());
}

#[test]
fn a_control_path_past_its_bytes_is_refused_naming_the_limit() {
    let scratch = Scratch::new();
    let runner = |path_bytes: usize| {
        let pad = path_bytes - 21 - scratch.0.as_os_str().len() - 1;
        let data = scratch.0.join("d".repeat(pad));
        std::fs::create_dir_all(&data).unwrap();
        let askpass = Askpass::new(&data, PathBuf::from("/nonexistent"), data.join("sock"));
        let login = Arc::new(LoginEnvironment::inherited_only(EnvMap::default()));
        let guard = GuardConfig {
            guard_exe: PathBuf::from("/nonexistent"),
            admission: None,
        };
        SshRunner::new(guard, login, askpass)
    };
    let fits = runner(86).control_path().unwrap();
    assert_eq!(fits.as_os_str().len(), 86);
    let error = runner(87).control_path().unwrap_err();
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert!(
        error
            .message
            .ends_with("is too long for a Unix socket: ssh_control_path_bytes=86, asked for 87"),
        "{}",
        error.message
    );
}

async fn printing(scratch: &Scratch, bytes: usize) -> (tokio::process::Child, ChildStdout) {
    let file = scratch.0.join(format!("out-{bytes}"));
    std::fs::write(&file, vec![b'x'; bytes]).unwrap();
    let mut child = tokio::process::Command::new("/bin/cat")
        .arg(&file)
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    (child, stdout)
}

#[tokio::test]
async fn output_past_its_bytes_is_refused_naming_the_limit() {
    let scratch = Scratch::new();
    let (mut child, mut stdout) = printing(&scratch, 65_536).await;
    assert_eq!(read_stdout(&mut stdout).await.unwrap().len(), 65_536);
    child.wait().await.unwrap();

    let (mut child, mut stdout) = printing(&scratch, 65_537).await;
    let failure = read_stdout(&mut stdout).await.unwrap_err();
    assert_limit(
        &SshError::new(failure).to_backend("the check"),
        "the check printed too much: ssh_output_bytes=65536, asked for 65537",
    );
    child.wait().await.unwrap();

    let (mut child, mut stdout) = printing(&scratch, 65_537 + BRIDGE_READY_LINE.len()).await;
    let failure = read_to_ready(&mut stdout).await.unwrap_err();
    assert_limit(
        &SshError::new(failure).to_backend("the bridge"),
        "the bridge printed too much: ssh_output_bytes=65536, asked for 65537",
    );
    let _ = child.kill().await;
}
