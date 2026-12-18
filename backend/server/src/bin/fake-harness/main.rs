#![allow(clippy::print_stdout, reason = "the tests read pids from stdout")]

use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::Duration;

use minicode_host::process::{CommandSpec, LoginEnvironment, TRACK_INTERVAL};
use minicode_host::{EnvMap, GuardConfig};
use tokio::io::AsyncBufReadExt;
use tokio::signal::unix::{SignalKind, signal};

mod service;

use self::service::{service_manager, service_payload};

const LIFETIME: Duration = Duration::from_secs(30);

const IDLE: Duration = TRACK_INTERVAL.saturating_mul(4);

fn main() -> ExitCode {
    let mut argv = std::env::args_os();
    let invoked = argv.next();
    let args: Vec<OsString> = argv.collect();
    if invoked
        .as_deref()
        .and_then(|path| Path::new(path).file_name())
        == Some(std::ffi::OsStr::new("tailscale"))
    {
        tailscale(&args);
    }
    if let Some(tool) = invoked
        .as_deref()
        .and_then(|path| Path::new(path).file_name())
        .and_then(|name| name.to_str())
        .filter(|name| ["launchctl", "systemctl", "loginctl"].contains(name))
    {
        service_manager(tool, &args);
    }
    if invoked
        .as_deref()
        .and_then(|path| Path::new(path).file_name())
        == Some(std::ffi::OsStr::new("login-shell"))
        && args.first().is_some_and(|arg| arg == "-l")
        && args.iter().any(|arg| arg == "-c")
    {
        login_shell();
    }
    if invoked
        .as_deref()
        .and_then(|path| Path::new(path).file_name())
        == Some(std::ffi::OsStr::new("startup-guard"))
        && args.first().is_some_and(|arg| arg == "guard")
    {
        startup_guard();
    }
    if invoked
        .as_deref()
        .and_then(|path| Path::new(path).file_name())
        == Some(std::ffi::OsStr::new("gh"))
    {
        if args.first().is_some_and(|arg| arg == "release")
            && args.get(1).is_some_and(|arg| arg == "download")
        {
            release_download(&args);
        }
        std::process::exit(minicode_testkit::gh::run(&args));
    }
    if invoked
        .as_deref()
        .and_then(|path| Path::new(path).file_name())
        == Some(std::ffi::OsStr::new("fake-shell"))
        && args.is_empty()
    {
        std::process::exit(minicode_testkit::shell::run());
    }
    if invoked
        .as_deref()
        .and_then(|path| Path::new(path).file_name())
        == Some(std::ffi::OsStr::new("ps"))
        && args.first().is_some_and(|arg| arg == "-o")
    {
        std::process::exit(minicode_testkit::shell::ps(&args));
    }
    if invoked
        .as_deref()
        .and_then(|path| Path::new(path).file_name())
        .is_some_and(|name| name == "git" || name == "runner-tool")
    {
        command_report(&args);
    }
    match args.split_first() {
        Some((first, rest)) if first == "service-payload" => service_payload(rest),
        Some((first, rest)) if first == "proc" => proc_mode(rest),
        _ => std::process::exit(minicode_testkit::fake::run(invoked.as_deref(), &args)),
    }
}

fn release_download(args: &[OsString]) -> ! {
    use std::io::Write;
    assert!(
        minicode_kernel::testing::test_mode(),
        "fake gh requires test mode"
    );
    let arg = |flag: &str| -> PathBuf {
        PathBuf::from(
            args.get(
                args.iter()
                    .position(|arg| arg == flag)
                    .expect("download flag")
                    + 1,
            )
            .expect("download flag value"),
        )
    };
    let directory = arg("--dir");
    minicode_kernel::testing::require_contained(&directory).expect("isolated download directory");
    let source =
        PathBuf::from(std::env::var_os("MINICODE_FAKE_RELEASE_FILE").expect("release file"));
    minicode_kernel::testing::require_contained(&source).expect("isolated release source");
    let log = PathBuf::from(std::env::var_os("MINICODE_FAKE_RELEASE_LOG").expect("release log"));
    minicode_kernel::testing::require_contained(&log).expect("isolated release log");
    let mut calls = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .expect("release log");
    writeln!(
        calls,
        "{}",
        serde_json::to_string(
            &args
                .iter()
                .map(|arg| arg.to_string_lossy())
                .collect::<Vec<_>>()
        )
        .expect("download args")
    )
    .expect("record download");
    std::fs::copy(source, directory.join(arg("--pattern"))).expect("fake release download");
    if let Some(socket) = std::env::var_os("MINICODE_FAKE_RELEASE_SOCKET") {
        use std::io::Read;
        let socket = PathBuf::from(socket);
        minicode_kernel::testing::require_contained(&socket).expect("isolated release socket");
        let mut stream = std::os::unix::net::UnixStream::connect(socket).expect("release signal");
        stream.write_all(b"ready\n").expect("release ready");
        let mut release = [0];
        stream.read_exact(&mut release).expect("release wait");
    }
    if let Ok(stderr) = std::env::var("MINICODE_FAKE_RELEASE_STDERR") {
        eprint!("{stderr}");
        std::process::exit(1);
    }
    std::process::exit(0);
}

fn tailscale(args: &[OsString]) -> ! {
    use std::io::Write;
    assert!(
        minicode_kernel::testing::test_mode(),
        "fake tailscale requires test mode"
    );
    let cwd = std::env::current_dir().expect("fake tailscale cwd");
    minicode_kernel::testing::require_contained(&cwd).expect("isolated tailscale cwd");
    let args: Vec<_> = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let mut calls = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(cwd.join("tailscale-calls.jsonl"))
        .expect("tailscale calls");
    writeln!(
        calls,
        "{}",
        serde_json::to_string(&args).expect("tailscale args")
    )
    .expect("record tailscale call");
    let config: serde_json::Value = serde_json::from_str(
        &std::env::var("MINICODE_FAKE_TAILSCALE").expect("tailscale scenario"),
    )
    .expect("tailscale scenario JSON");
    let command = match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["status", "--json"] => "status",
        ["serve", "status", "--json"] => "serveStatus",
        ["serve", "--bg", "--https=443", _] => "serve",
        _ => panic!("unexpected fake tailscale args: {args:?}"),
    };
    if config["failCommand"] == command {
        eprint!("{}", config["stderr"].as_str().expect("failure stderr"));
        std::process::exit(1);
    }
    if config["macApp"] == true && std::env::var("TAILSCALE_BE_CLI").as_deref() != Ok("1") {
        println!(
            "The Tailscale GUI failed to start: The operation couldn’t be completed. (Tailscale.CLIError error 3.)"
        );
        std::process::exit(0);
    }
    if command != "serve" {
        let mut reply = match &config[command] {
            serde_json::Value::String(text) => text.clone(),
            value => value.to_string(),
        };
        if reply.contains("{port}") {
            let endpoint = cwd.join("data/server/endpoint.json");
            minicode_kernel::testing::require_contained(&endpoint).expect("isolated endpoint");
            let endpoint: serde_json::Value =
                serde_json::from_slice(&std::fs::read(endpoint).expect("endpoint bytes"))
                    .expect("endpoint JSON");
            reply = reply.replace("{port}", &endpoint["port"].to_string());
        }
        println!("{reply}");
    }
    std::process::exit(0)
}

fn proc_mode(args: &[OsString]) -> ! {
    let Some((mode, rest)) = args.split_first() else {
        usage()
    };
    let flags: Vec<&str> = rest.iter().filter_map(|flag| flag.to_str()).collect();
    match (mode.to_str(), flags.split_first()) {
        (Some("tree"), _) => tree(&flags),
        (Some("sleeper"), _) => sleeper(&flags),
        (Some("parent"), Some((guard, flags))) if flags.contains(&"--tty") => {
            parent_on_tty(Path::new(guard))
        }
        (Some("parent"), Some((guard, flags))) => parent(
            Path::new(guard),
            flags.contains(&"--unguarded"),
            flags.contains(&"--exit-on-eof"),
        ),
        (Some("login-env"), _) => login_env(),
        (Some("fg-job"), _) => std::process::exit(minicode_testkit::shell::job()),
        (Some("spew"), _) => std::process::exit(minicode_testkit::shell::spew()),
        (Some("capped-stderr-runner"), _) => capped_stderr_runner(),
        (Some("exited-leader-runner"), _) => exited_leader_runner(),
        (Some("quiet-sleeper"), _) => quiet_sleeper(),
        (Some("cancel-exit-wait-runner"), _) => cancel_exit_wait_runner(),
        (Some("checkout-mask"), Some((guard, rest))) if rest.len() == 2 => {
            checkout_mask(guard, rest[0], rest[1])
        }
        (Some("output"), Some((out, rest))) => command_output(out, rest),
        (Some("mask"), Some((path, _))) => {
            std::fs::write(path, b"child file").expect("create mask probe");
            std::process::exit(0)
        }
        _ => usage(),
    }
}

fn usage() -> ! {
    eprintln!("usage: fake-harness proc tree|sleeper|parent <guard-exe>|login-env …");
    std::process::exit(2)
}

fn own_exe() -> PathBuf {
    std::env::current_exe().expect("the fake knows its own path")
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime")
}

fn tree(flags: &[&str]) -> ! {
    let exit_on_eof = flags.contains(&"--exit-on-eof");
    let mut sleeper = Command::new(own_exe())
        .args(["proc", "sleeper"])
        .args(flags.iter().filter(|flag| **flag != "--exit-on-eof"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start the sleeper");
    let mut ready = String::new();
    BufReader::new(sleeper.stdout.take().expect("sleeper stdout"))
        .read_line(&mut ready)
        .expect("read the sleeper's ready line");
    println!("pids {} {}", std::process::id(), sleeper.id());
    if exit_on_eof {
        std::thread::spawn(|| {
            std::thread::sleep(LIFETIME);
            std::process::exit(0)
        });
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
    } else {
        std::thread::sleep(LIFETIME);
    }
    std::process::exit(0)
}

fn sleeper(flags: &[&str]) -> ! {
    if let Some(path) = std::env::var_os("MINICODE_FAKE_GROUP_FILE") {
        std::fs::write(
            path,
            format!(
                "{} {}\n",
                std::process::id(),
                rustix::process::getpgrp().as_raw_pid()
            ),
        )
        .expect("report sleeper group");
    }
    if flags.contains(&"--setsid") {
        let _ = rustix::process::setsid();
    }
    runtime().block_on(async {
        let _term = flags
            .contains(&"--ignore-term")
            .then(|| signal(SignalKind::terminate()).expect("handle SIGTERM"));
        let _hup = flags
            .contains(&"--ignore-hup")
            .then(|| signal(SignalKind::hangup()).expect("handle SIGHUP"));
        println!("ready");
        tokio::time::sleep(LIFETIME).await;
    });
    std::process::exit(0)
}

fn startup_guard() -> ! {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    runtime().block_on(async {
        let mut term = signal(SignalKind::terminate()).expect("guard TERM handler");
        let mut child = tokio::process::Command::new(own_exe())
            .args(["proc", "sleeper"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("startup guard child");
        let mut ready = String::new();
        tokio::io::BufReader::new(child.stdout.take().expect("guard child stdout"))
            .read_line(&mut ready)
            .await
            .expect("guard child ready");
        assert_eq!(ready, "ready\n");
        let socket = std::env::var_os("MINICODE_FAKE_LOGIN_SOCKET").expect("guard gate injection");
        let mut gate = tokio::net::UnixStream::connect(socket)
            .await
            .expect("guard gate");
        gate.write_all(
            format!(
                "pids {} {}\n",
                std::process::id(),
                child.id().expect("child pid")
            )
            .as_bytes(),
        )
        .await
        .expect("report startup guard pids");
        let liveness = std::env::var_os("MINICODE_GUARD_FD").map(|fd| {
            std::fs::File::open(Path::new("/dev/fd").join(fd)).expect("open the liveness pipe")
        });
        let parent_gone = async move {
            match liveness {
                Some(mut pipe) => {
                    let _ = tokio::task::spawn_blocking(move || {
                        use std::io::Read;
                        let mut byte = [0];
                        while matches!(pipe.read(&mut byte), Ok(read) if read > 0) {}
                    })
                    .await;
                }
                None => std::future::pending().await,
            }
        };
        let mut release = [0];
        tokio::select! {
            _ = term.recv() => {},
            _ = gate.read_exact(&mut release) => {},
            () = parent_gone => {},
            _ = tokio::time::sleep(LIFETIME) => {},
        }
        child
            .kill()
            .await
            .expect("kill and reap startup guard child");
        if let Some(fd) = std::env::var_os("MINICODE_GUARD_DONE_FD") {
            use std::io::Write;
            std::fs::OpenOptions::new()
                .write(true)
                .open(Path::new("/dev/fd").join(fd))
                .and_then(|mut done| done.write_all(b"MCD1"))
                .expect("write the completion receipt");
        }
    });
    std::process::exit(0)
}

fn login_shell() -> ! {
    use std::io::{Read, Write};
    use std::os::unix::net::UnixStream;

    std::thread::spawn(|| {
        std::thread::sleep(LIFETIME);
        std::process::exit(0)
    });
    let mut child = Command::new(own_exe())
        .args(["proc", "sleeper"])
        .env_remove("MINICODE_FAKE_LOGIN_SOCKET")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("login child");
    let mut ready = String::new();
    BufReader::new(child.stdout.take().expect("login child stdout"))
        .read_line(&mut ready)
        .expect("login child ready");
    assert_eq!(ready, "ready\n");
    let socket = std::env::var_os("MINICODE_FAKE_LOGIN_SOCKET").expect("login socket injection");
    let mut signal = UnixStream::connect(socket).expect("connect login gate");
    writeln!(signal, "pids {} {}", std::process::id(), child.id()).expect("report login pids");
    let mut release = [0];
    let _ = signal.read_exact(&mut release);
    let _ = child.kill();
    let _ = child.wait();
    let count = std::env::var_os("MINICODE_FAKE_LOGIN_COUNT")
        .map(|path| {
            let n: u32 = std::fs::read_to_string(&path)
                .ok()
                .and_then(|text| text.parse().ok())
                .unwrap_or(0)
                + 1;
            std::fs::write(path, n.to_string()).expect("record login count");
            n
        })
        .unwrap_or(1);
    if let Some(path) = std::env::var_os("MINICODE_FAKE_LOGIN_INSTALL")
        && count >= 2
    {
        std::os::unix::fs::symlink(own_exe(), path).expect("install injected fake tool");
    }
    let path =
        std::env::var("MINICODE_FAKE_LOGIN_PATH").unwrap_or_else(|_| "/fake/login/bin".into());
    println!("__MINICODE_LOGIN_ENV_BEGIN__\nPATH={path}\n__MINICODE_LOGIN_ENV_END__");
    std::process::exit(0)
}

fn capped_stderr_runner() -> ! {
    use minicode_host::process::command::{CommandError, RunOptions, run_command};
    use tokio_util::sync::CancellationToken;
    let result = runtime().block_on(async {
        let mut options = RunOptions {
            input: None,
            max_bytes: usize::MAX,
            env: EnvMap(std::env::vars_os().collect()),
            cancel: CancellationToken::new(),
            guard: None,
            user_umask: 0o022,
            on_chunk: None,
        };
        run_command(
            own_exe().as_os_str(),
            &std::env::current_dir().expect("test cwd"),
            &["proc".into(), "output".into(), "0".into(), "8388609".into()],
            &mut options,
        )
        .await
    });
    println!("{result:?}");
    std::process::exit(if matches!(result, Err(CommandError::Limit(_))) {
        0
    } else {
        1
    })
}

fn exited_leader_runner() -> ! {
    use minicode_host::process::command::{RunOptions, run_command};
    use tokio_util::sync::CancellationToken;
    let root = std::env::current_dir().expect("test cwd");
    let receipt = root.join("command-tree-pids");
    let mut pending = Vec::new();
    let result = runtime().block_on(async {
        let mut options = RunOptions {
            input: None,
            max_bytes: usize::MAX,
            env: EnvMap(std::env::vars_os().collect()),
            cancel: CancellationToken::new(),
            guard: None,
            user_umask: 0o022,
            on_chunk: Some(Box::new(move |chunk| {
                pending.extend_from_slice(chunk);
                if pending.ends_with(b"\n") {
                    std::fs::write(&receipt, &pending).expect("record tree pids");
                }
                std::ops::ControlFlow::Continue(())
            })),
        };
        run_command(
            own_exe().as_os_str(),
            &root,
            &["proc".into(), "tree".into(), "--exit-on-eof".into()],
            &mut options,
        )
        .await
    });
    println!("{result:?}");
    std::process::exit(if result.is_ok_and(|output| output.code == Some(0)) {
        0
    } else {
        1
    })
}

fn quiet_sleeper() -> ! {
    use std::os::unix::process::CommandExt;
    let error = Command::new(own_exe())
        .args(["proc", "sleeper"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .exec();
    panic!("exec Rust sleeper: {error}")
}

fn cancel_exit_wait_runner() -> ! {
    use minicode_host::process::command::{CommandError, RunOptions, run_command};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_util::sync::CancellationToken;
    let result = runtime().block_on(async {
        let socket =
            std::env::var_os("MINICODE_FAKE_CANCEL_SOCKET").expect("cancel socket injection");
        let mut control = tokio::net::UnixStream::connect(socket)
            .await
            .expect("cancel control");
        control
            .write_all(b"ready\n")
            .await
            .expect("report controller ready");
        let token = CancellationToken::new();
        let mut options = RunOptions {
            input: None,
            max_bytes: usize::MAX,
            env: EnvMap(std::env::vars_os().collect()),
            cancel: token.clone(),
            guard: None,
            user_umask: 0o022,
            on_chunk: None,
        };
        let root = std::env::current_dir().expect("test cwd");
        let exe = own_exe();
        let args = ["proc".into(), "quiet-sleeper".into()];
        let run = run_command(exe.as_os_str(), &root, &args, &mut options);
        tokio::pin!(run);
        let mut cancel = [0];
        tokio::select! {
            result = &mut run => result,
            _ = control.read_exact(&mut cancel) => { token.cancel(); run.await },
        }
    });
    println!("{result:?}");
    std::process::exit(if matches!(result, Err(CommandError::Cancelled)) {
        0
    } else {
        1
    })
}

fn command_output(out: &str, rest: &[&str]) -> ! {
    use std::io::Write;
    let out: usize = out.parse().expect("stdout bytes");
    let err: usize = rest
        .first()
        .expect("stderr bytes")
        .parse()
        .expect("stderr count");
    std::io::stdout()
        .write_all(&vec![b'x'; out])
        .expect("stdout");
    std::io::stderr()
        .write_all(&vec![b'e'; err])
        .expect("stderr");
    let bytes =
        std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink()).expect("read input");
    println!("input={bytes}");
    std::process::exit(0)
}

fn checkout_mask(guard: &str, cwd: &str, revision: &str) -> ! {
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o022));
    minicode_host::process::enter_private_umask(None);
    std::fs::write(Path::new(cwd).join(".daemon-private"), b"private").expect("daemon file");
    runtime().block_on(async {
        let login =
            LoginEnvironment::new(None, true).with_inherited(EnvMap(std::env::vars_os().collect()));
        let runner = minicode_platform::process::git::GitRunner::new(
            std::sync::Arc::new(login),
            GuardConfig {
                guard_exe: guard.into(),
                admission: None,
            },
        )
        .expect("captured user mask");
        runner
            .checked(
                Path::new(cwd),
                &["checkout", "--force", revision],
                runner.options(),
            )
            .await
            .expect("isolated checkout");
    });
    std::process::exit(0)
}

fn command_report(args: &[OsString]) -> ! {
    use std::io::{Read, Write};
    let mut input = Vec::new();
    std::io::stdin()
        .read_to_end(&mut input)
        .expect("read command input");
    let env: std::collections::BTreeMap<String, String> = std::env::vars().collect();
    let args: Vec<_> = args.iter().map(|arg| arg.to_string_lossy()).collect();
    let report = serde_json::json!({ "args": args, "env": env, "input": input });
    std::io::stdout()
        .write_all(report.to_string().as_bytes())
        .expect("command report");
    let code = std::env::var("MINICODE_FAKE_COMMAND_EXIT")
        .ok()
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    std::process::exit(code)
}

fn parent(guard: &Path, unguarded: bool, exit_on_eof: bool) -> ! {
    let exe = own_exe();
    let mut tree_args = vec!["proc", "tree", "--setsid", "--ignore-term"];
    if exit_on_eof {
        tree_args.push("--exit-on-eof");
    }
    if unguarded {
        #[allow(
            clippy::zombie_processes,
            reason = "this process SIGKILLs itself; the tree is meant to outlive it"
        )]
        let mut tree = Command::new(&exe)
            .args(&tree_args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start the tree");
        let mut line = String::new();
        BufReader::new(tree.stdout.take().expect("tree stdout"))
            .read_line(&mut line)
            .expect("read the pids line");
        print!("{line}");
        die();
    }
    runtime().block_on(async {
        let spec = CommandSpec {
            program: exe.clone(),
            args: tree_args.iter().map(OsString::from).collect(),
            cwd: std::env::current_dir().expect("cwd"),
            env: EnvMap(std::env::vars_os().collect()),
        };
        let guard = GuardConfig {
            guard_exe: guard.to_owned(),
            admission: None,
        };
        let mut child =
            minicode_host::process::spawn(spec, &guard).expect("spawn through the guard");
        let mut line = String::new();
        tokio::io::BufReader::new(&mut child.stdout)
            .read_line(&mut line)
            .await
            .expect("read the pids line");
        print!("{line}");
        tokio::time::sleep(IDLE).await;
        die();
    })
}

fn parent_on_tty(guard: &Path) -> ! {
    use rustix::fs::{Mode, OFlags};
    use rustix::io::FdFlags;
    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};

    let exe = own_exe();
    let master = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).expect("open a terminal");
    grantpt(&master).expect("grantpt");
    unlockpt(&master).expect("unlockpt");
    let slave = rustix::fs::open(
        ptsname(&master, Vec::new()).expect("ptsname").as_c_str(),
        OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .expect("open the terminal's slave side");
    rustix::io::fcntl_setfd(&master, FdFlags::empty()).expect("keep the master inheritable");
    runtime().block_on(async {
        let spec = CommandSpec {
            program: exe.clone(),
            args: ["proc", "tree", "--setsid", "--ignore-term", "--ignore-hup"]
                .map(OsString::from)
                .to_vec(),
            cwd: std::env::current_dir().expect("cwd"),
            env: EnvMap(std::env::vars_os().collect()),
        };
        let guard = GuardConfig {
            guard_exe: guard.to_owned(),
            admission: None,
        };
        let _child = minicode_host::process::spawn_on_tty(spec, &guard, slave)
            .expect("spawn on the terminal through the guard");
        let mut line = String::new();
        BufReader::new(std::fs::File::from(master))
            .read_line(&mut line)
            .expect("read the pids line");
        println!("{}", line.trim_end());
        tokio::time::sleep(IDLE).await;
        die();
    })
}

fn die() -> ! {
    let _ = rustix::process::kill_process(rustix::process::getpid(), rustix::process::Signal::KILL);
    std::process::exit(1)
}

fn login_env() -> ! {
    let test_mode = minicode_host::test_mode();
    let login = LoginEnvironment::new(None, test_mode);
    let timed_out = runtime().block_on(async {
        login.get().await;
        login.login_path_timed_out().await
    });
    println!("timed_out={timed_out}");
    std::process::exit(0)
}
