use std::process::{Command, Stdio};
use std::time::Duration;

use tokio::signal::unix::{SignalKind, signal};

use super::*;

const LIFETIME: Duration = Duration::from_secs(30);

const JOB_STOP: Duration = Duration::from_secs(20);

const JOB_POLL: Duration = Duration::from_millis(20);

pub(super) fn service_manager(tool: &str, args: &[OsString]) -> ! {
    use std::io::Write;
    assert!(
        minicode_kernel::testing::test_mode(),
        "the fake service manager requires test mode"
    );
    let dir = PathBuf::from(
        std::env::var_os("MINICODE_FAKE_SERVICE_DIR").expect("MINICODE_FAKE_SERVICE_DIR"),
    );
    minicode_kernel::testing::require_contained(&dir).expect("isolated service state");
    let args: Vec<String> = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let mut call = vec![tool.to_owned()];
    call.extend(args.iter().cloned());
    let mut calls = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("calls.jsonl"))
        .expect("service calls");
    writeln!(
        calls,
        "{}",
        serde_json::to_string(&call).expect("service call")
    )
    .expect("record service call");
    let state_path = dir.join("state.json");
    let mut state: serde_json::Value = std::fs::read(&state_path)
        .ok()
        .map(|bytes| serde_json::from_slice(&bytes).expect("service state JSON"))
        .unwrap_or_else(|| serde_json::json!({ "loaded": false }));
    let loaded = state["loaded"] == true;
    let fail_load = || std::fs::remove_file(dir.join("fail-load")).is_ok();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let code = match (tool, words.as_slice()) {
        ("launchctl", ["print", target]) if target.matches('/').count() == 1 => {
            let mut out = std::io::stdout().lock();
            for pid in 0..4096u32 {
                writeln!(
                    out,
                    "\t\t   {pid:>5}      - \tapplication.com.example.app{pid}.{pid}"
                )
                .expect("domain listing");
            }
            0
        }
        ("launchctl", ["print", _]) => {
            if loaded {
                0
            } else {
                113
            }
        }
        ("launchctl", ["bootout", "--wait", _] | ["bootout", _]) => {
            if loaded {
                stop_job(&mut state);
                state["loaded"] = false.into();
                0
            } else {
                eprintln!("Boot-out failed: 3: No such process");
                3
            }
        }
        ("launchctl", ["bootstrap", _, plist]) => {
            if loaded || fail_load() {
                eprintln!("Bootstrap failed: 5: Input/output error");
                5
            } else {
                state["loaded"] = true.into();
                state["unit"] = (*plist).into();
                start_job(&mut state);
                0
            }
        }
        ("launchctl", ["enable", _]) => 0,
        ("launchctl", ["kickstart", rest @ ..]) => {
            if !loaded {
                113
            } else {
                if rest.first() == Some(&"-k") {
                    stop_job(&mut state);
                }
                if !job_alive(&state) {
                    start_job(&mut state);
                }
                0
            }
        }
        ("systemctl", ["--user", "show", _, "--property=LoadState", "--value"]) => {
            let unit = systemd_unit_file();
            println!("{}", if unit.exists() { "loaded" } else { "not-found" });
            0
        }
        ("systemctl", ["--user", "stop", _] | ["--user", "disable", "--now", _]) => {
            stop_job(&mut state);
            0
        }
        ("systemctl", ["--user", "daemon-reload"]) => 0,
        ("systemctl", ["--user", "enable", "--now", _] | ["--user", "start", _]) => {
            if words[1] == "enable" && fail_load() {
                eprintln!("Failed to enable unit: Unit file minicode-host.service is masked.");
                1
            } else {
                state["unit"] = systemd_unit_file().to_string_lossy().into_owned().into();
                if !job_alive(&state) {
                    start_job(&mut state);
                }
                0
            }
        }
        ("loginctl", ["enable-linger", ..]) => 0,
        ("loginctl", ["show-user", _, "--property=Linger", "--value"]) => {
            println!("yes");
            0
        }
        _ => panic!("unexpected fake {tool} call: {args:?}"),
    };
    std::fs::write(
        &state_path,
        serde_json::to_vec(&state).expect("service state"),
    )
    .expect("write service state");
    std::process::exit(code)
}

fn systemd_unit_file() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").expect("HOME"))
        .join(".config/systemd/user/minicode-host.service")
}

fn job_alive(state: &serde_json::Value) -> bool {
    let (Some(pid), Some(started)) = (
        state["job"]["pid"].as_u64(),
        state["job"]["started"].as_str(),
    ) else {
        return false;
    };
    u32::try_from(pid)
        .ok()
        .and_then(minicode_platform::process::started_at)
        .is_some_and(|now| now == started)
}

fn stop_job(state: &mut serde_json::Value) {
    use rustix::process::{Pid, Signal, kill_process};
    if job_alive(state) {
        let pid = state["job"]["pid"]
            .as_u64()
            .and_then(|pid| i32::try_from(pid).ok())
            .and_then(Pid::from_raw)
            .expect("job pid");
        let _ = kill_process(pid, Signal::TERM);
        let deadline = std::time::Instant::now() + JOB_STOP;
        while job_alive(state) && std::time::Instant::now() < deadline {
            std::thread::sleep(JOB_POLL);
        }
        if job_alive(state) {
            let _ = kill_process(pid, Signal::KILL);
            while job_alive(state) {
                std::thread::sleep(JOB_POLL);
            }
        }
    }
    state["job"] = serde_json::Value::Null;
}

#[allow(
    clippy::zombie_processes,
    reason = "the job outlives this call, as a service manager's does; the fake exits right after, \
              and the job's new parent reaps it"
)]
fn start_job(state: &mut serde_json::Value) {
    let unit = PathBuf::from(state["unit"].as_str().expect("a loaded unit"));
    let text = std::fs::read_to_string(&unit).expect("read the unit file");
    let (arguments, path) = if unit.extension().is_some_and(|ext| ext == "plist") {
        launchd_job(&text)
    } else {
        systemd_job(&text)
    };
    let program = PathBuf::from(&arguments[0]);
    minicode_kernel::testing::require_contained(&program).expect("an isolated service program");
    let data_dir = arguments
        .iter()
        .position(|argument| argument == "--data-dir")
        .map(|at| PathBuf::from(&arguments[at + 1]))
        .expect("the unit names its data directory");
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(data_dir.join("logs/service.log"))
        .and_then(|log| Ok((log.try_clone()?, log)));
    let (stdout, stderr) = match log {
        Ok((stdout, stderr)) => (Stdio::from(stdout), Stdio::from(stderr)),
        Err(_) => (Stdio::null(), Stdio::null()),
    };
    use std::os::unix::process::CommandExt;
    let mut command = if std::env::var("MINICODE_FAKE_SERVICE_PAYLOAD").as_deref() == Ok("1") {
        let executable = std::fs::canonicalize(std::env::current_exe().expect("fake executable"))
            .expect("canonical fake executable");
        let mut command = Command::new(executable);
        command.arg("service-payload").arg(&program);
        command
    } else {
        Command::new(&program)
    };
    let child = command
        .args(&arguments[1..])
        .env("PATH", path)
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(stdout)
        .stderr(stderr)
        .process_group(0)
        .spawn()
        .expect("start the service's program");
    let started = minicode_platform::process::started_at(child.id()).expect("the job's start time");
    state["job"] = serde_json::json!({ "pid": child.id(), "started": started });
}

pub(super) fn service_payload(args: &[OsString]) -> ExitCode {
    use minicode_platform::fs::{FileLock, write_atomic};
    use minicode_protocol::{ClientFrame, Namespace, PROTOCOL_GENERATION, ServerFrame, Welcome};

    assert!(minicode_kernel::testing::test_mode());
    let at = args
        .iter()
        .position(|arg| arg == "--data-dir")
        .expect("data directory argument");
    let data = PathBuf::from(&args[at + 1]);
    minicode_kernel::testing::require_contained(&data).expect("isolated fake payload");
    let program = PathBuf::from(&args[0]);
    assert_eq!(args[1], "serve");
    let target = minicode_platform::payload::native_target().expect("native target");
    let bundled = data
        .join("current")
        .join(target.name)
        .join(minicode_platform::payload::BUNDLE_INFO)
        .is_file();
    let runs = if bundled {
        let bundle = format!("{}/Minicode.app/Contents/MacOS/minicode-host", target.name);
        assert_eq!(program, data.join("current").join(&bundle));
        bundle
    } else {
        assert_eq!(program, data.join("bin/minicode-host"));
        format!("{}/minicode-host", target.name)
    };
    let launcher = std::fs::read_to_string(data.join("bin/minicode-host")).expect("launcher");
    assert!(launcher.contains(&format!("exec \"$BASE/current/{runs}\" \"$@\"")));
    let version: serde_json::Value = serde_json::from_slice(
        &std::fs::read(data.join("current/version.json")).expect("installed version"),
    )
    .expect("version JSON");
    let welcome = Welcome {
        protocol: PROTOCOL_GENERATION,
        boot_id: uuid::Uuid::new_v4().to_string(),
        environment_id: uuid::Uuid::new_v4().to_string(),
        namespace: Namespace::Prod,
        build: version["buildId"]
            .as_str()
            .expect("installed build")
            .to_owned(),
        methods: Vec::new(),
        topics: Vec::new(),
        capabilities: Vec::new(),
        device: None,
        connection_id: None,
        version: Some(
            version["version"]
                .as_str()
                .expect("installed release version")
                .to_owned(),
        ),
        stamp: None,
        lan: None,
    };
    let _lock = FileLock::acquire(&data.join("server/lock")).expect("payload lock");
    let state =
        PathBuf::from(std::env::var_os("MINICODE_FAKE_SERVICE_DIR").expect("fake state directory"));
    minicode_kernel::testing::require_contained(&state).expect("isolated payload signals");
    write_atomic(
        &state.join("payload.json"),
        &serde_json::to_vec(&serde_json::json!({
            "program": program, "arguments": args[1..], "build": welcome.build,
            "pid": std::process::id(),
        }))
        .expect("payload signal JSON"),
    )
    .expect("record payload signal");
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("payload runtime")
        .block_on(async {
            let socket = data.join("server/host.sock");
            let listener = tokio::net::UnixListener::bind(&socket).expect("payload socket");
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))
                .expect("private payload socket");
            let record = minicode_client::EndpointRecord {
                pid: std::process::id(),
                boot_id: welcome.boot_id.clone(),
                namespace: welcome.namespace,
                socket,
                port: 0,
                protocol: welcome.protocol,
                build: welcome.build.clone(),
            };
            write_atomic(
                &data.join("server/endpoint.json"),
                &serde_json::to_vec(&record).expect("endpoint JSON"),
            )
            .expect("publish endpoint");
            let router = axum::Router::new().route(
                minicode_protocol::WS_PATH,
                axum::routing::get(move |upgrade: axum::extract::ws::WebSocketUpgrade| {
                    let welcome = welcome.clone();
                    let state = state.clone();
                    async move {
                        upgrade
                            .protocols(["minicode.1"])
                            .on_upgrade(move |mut socket| async move {
                                use axum::extract::ws::Message;
                                use std::io::Write;
                                let Some(Ok(Message::Text(hello))) = socket.recv().await else {
                                    return;
                                };
                                assert!(matches!(
                                    serde_json::from_str::<ClientFrame>(&hello)
                                        .expect("hello frame"),
                                    ClientFrame::Hello(_)
                                ));
                                let mut log = std::fs::OpenOptions::new()
                                    .create(true)
                                    .append(true)
                                    .open(state.join("payload-hellos.jsonl"))
                                    .expect("payload hello log");
                                writeln!(log, "{hello}").expect("record hello");
                                let answer = serde_json::to_string(&ServerFrame::Welcome(welcome))
                                    .expect("welcome JSON");
                                if socket.send(Message::Text(answer.into())).await.is_err() {
                                    return;
                                }
                                while let Some(Ok(message)) = socket.recv().await {
                                    if matches!(message, Message::Close(_)) {
                                        break;
                                    }
                                }
                            })
                    }
                }),
            );
            let mut term = signal(SignalKind::terminate()).expect("payload termination signal");
            tokio::select! {
                result = axum::serve(listener, router) => result.expect("payload serve"),
                _ = term.recv() => {},
                _ = tokio::time::sleep(LIFETIME) => {},
            }
        });
    ExitCode::SUCCESS
}

fn launchd_job(plist: &str) -> (Vec<String>, String) {
    let decode = |value: &str| {
        value
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&quot;", "\"")
            .replace("&apos;", "'")
            .replace("&amp;", "&")
    };
    let array = plist
        .split_once("<key>ProgramArguments</key><array>")
        .and_then(|(_, rest)| rest.split_once("</array>"))
        .map(|(array, _)| array)
        .expect("the plist's ProgramArguments");
    let arguments = array
        .split("</string>")
        .filter_map(|item| item.strip_prefix("<string>"))
        .map(decode)
        .collect();
    let path = plist
        .split_once("<key>PATH</key><string>")
        .and_then(|(_, rest)| rest.split_once("</string>"))
        .map(|(path, _)| decode(path))
        .expect("the plist's PATH");
    (arguments, path)
}

fn systemd_job(unit: &str) -> (Vec<String>, String) {
    let words = |line: &str| -> Vec<String> {
        let mut words = Vec::new();
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            if c != '"' {
                continue;
            }
            let mut word = String::new();
            loop {
                match chars.next().expect("a closed quote") {
                    '"' => break,
                    '\\' => word.push(match chars.next().expect("an escape") {
                        'n' => '\n',
                        other => other,
                    }),
                    doubled @ ('%' | '$') => {
                        chars.next();
                        word.push(doubled);
                    }
                    other => word.push(other),
                }
            }
            words.push(word);
        }
        words
    };
    let line = |key: &str| {
        unit.lines()
            .find_map(|line| line.strip_prefix(key))
            .expect("the unit's line")
    };
    let path = words(line("Environment="))
        .pop()
        .and_then(|assignment| assignment.strip_prefix("PATH=").map(str::to_owned))
        .expect("the unit's PATH");
    (words(line("ExecStart=")), path)
}
