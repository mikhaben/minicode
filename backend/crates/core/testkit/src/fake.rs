use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;
use tokio::sync::mpsc;

use super::fake_http::{self, Exchange, FakeHttp, OPENCODE_PASSWORD_ENV, OPENCODE_USER};
use super::scenario::{
    self, FakeLogRecord, GRANDCHILD_LIFETIME, LOG_CWD_ENV, LOG_ENV, LOGGED_ENV_ENV, MISMATCH_EXIT,
    SCENARIO_ENV, Step, VERSION_ENV,
};
use minicode_harness::api::{HOOKS_PROBE_ENV, MODEL_CATALOG_ENV, TEXT_RUN_ENV};
use minicode_kernel::testing;

const SETUP_EXIT: i32 = 2;

const VERSION_LINE: &str = "2.0.0 (Claude Code)";

const MCP_LIST: &str = "No MCP servers configured. Use `claude mcp add` to add a server.";

const HELP: &str = "fake-harness: a test fake standing in for pi-coding-agent\n\
                    usage: pi --mode rpc [options]\n";

pub fn run(invoked: Option<&OsStr>, args: &[OsString]) -> i32 {
    if !testing::test_mode() {
        return fail(SETUP_EXIT, "runs only with MINICODE_TEST=1");
    }
    let vars = Vars::new(invoked);
    let args: Vec<String> = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    match args.first().map(String::as_str) {
        Some("--version") => version(&vars),
        Some("--help") => help(),
        Some("mcp") if args.get(1).is_some_and(|arg| arg == "list") => mcp_list(),
        Some("grandchild") => grandchild(&args[1..]),
        _ if std::env::var(HOOKS_PROBE_ENV).as_deref() == Ok("1") => {
            fail(SETUP_EXIT, "the fake lists no edit hooks")
        }
        _ if vars.name.as_deref() == Some("ssh")
            && std::env::var_os(BRIDGE_ROOT_ENV).is_some()
            && std::env::var_os(BRIDGE_LOCAL_ENV).is_some() =>
        {
            routed_ssh(&vars, args)
        }
        _ if vars.name.as_deref() == Some("ssh")
            && std::env::var_os(BRIDGE_ROOT_ENV).is_some()
            && runs_bridge(&args) =>
        {
            bridge(BRIDGE_ROOT_ENV)
        }
        _ => replay(&vars, args),
    }
}

pub const BRIDGE_HOST_ENV: &str = "MINICODE_FAKE_BRIDGE_HOST";
pub const BRIDGE_ROOT_ENV: &str = "MINICODE_FAKE_BRIDGE_ROOT";
pub const BRIDGE_LOCAL_ENV: &str = "MINICODE_FAKE_BRIDGE_LOCAL_ROOT";
pub const SSH_CONFIG_ENV: &str = "MINICODE_FAKE_SSH_CONFIG";

fn routed_ssh(vars: &Vars, args: Vec<String>) -> i32 {
    let asks_config = args.iter().any(|arg| arg == "-G");
    let local = args.iter().any(|arg| arg.starts_with("ProxyCommand="));
    let refused = vars
        .get(SCENARIO_ENV)
        .is_some_and(|scenario| Path::new(&scenario).is_file());
    if !asks_config && (!runs_bridge(&args) || (local && refused)) {
        return replay(vars, args);
    }
    let log = match Log::open(vars.get(LOG_ENV)) {
        Ok(log) => log,
        Err(error) => return fail(SETUP_EXIT, &error),
    };
    log.write(&started(args, false, false));
    if asks_config {
        let config = std::env::var(SSH_CONFIG_ENV).unwrap_or_else(|_| "hostname box".to_owned());
        return match emit(&config) {
            Ok(()) => 0,
            Err(error) => fail(1, &format!("stdout: {error}")),
        };
    }
    bridge(if local {
        BRIDGE_LOCAL_ENV
    } else {
        BRIDGE_ROOT_ENV
    })
}

fn started(args: Vec<String>, text_run: bool, catalog: bool) -> FakeLogRecord {
    FakeLogRecord::Started {
        pid: std::process::id(),
        args,
        env: logged_env(),
        text_run,
        catalog,
        cwd: std::env::var_os(LOG_CWD_ENV)
            .and_then(|_| std::env::current_dir().ok())
            .map(|cwd| cwd.to_string_lossy().into_owned()),
    }
}

fn runs_bridge(args: &[String]) -> bool {
    args.last()
        .is_some_and(|command| command.ends_with(" bridge"))
}

fn bridge(root: &str) -> i32 {
    use std::os::unix::process::CommandExt;

    let (Some(host), Some(root)) = (
        std::env::var_os(BRIDGE_HOST_ENV).map(PathBuf::from),
        std::env::var_os(root).map(PathBuf::from),
    ) else {
        return fail(SETUP_EXIT, "the bridge needs its host and root");
    };
    if !host.is_absolute() || !root.is_absolute() {
        return fail(SETUP_EXIT, "the bridge's host and root must be absolute");
    }
    let error = Command::new(&host)
        .args(["bridge", "--namespace", "dev", "--port", "0", "--data-dir"])
        .arg(root.join("data"))
        .env_clear()
        .env("HOME", root.join("home"))
        .env("TMPDIR", root.join("tmp"))
        .env("PATH", "/usr/bin:/bin")
        .env("LANG", "C.UTF-8")
        .env("MINICODE_TEST", "1")
        .env("MINICODE_TEST_ROOT", &root)
        .current_dir(&root)
        .exec();
    fail(
        SETUP_EXIT,
        &format!("cannot run {}: {error}", host.display()),
    )
}

struct Vars {
    name: Option<String>,
}

impl Vars {
    fn new(invoked: Option<&OsStr>) -> Vars {
        let name = invoked
            .and_then(|path| Path::new(path).file_name())
            .map(|name| name.to_string_lossy().into_owned());
        Vars { name }
    }

    fn get(&self, base: &str) -> Option<OsString> {
        self.name
            .as_ref()
            .and_then(|name| std::env::var_os(scenario::for_name(base, name)))
            .or_else(|| std::env::var_os(base))
    }
}

fn version(vars: &Vars) -> i32 {
    let line = vars.get(VERSION_ENV).map_or_else(
        || VERSION_LINE.to_owned(),
        |line| line.to_string_lossy().into_owned(),
    );
    match emit(&line) {
        Ok(()) => 0,
        Err(error) => fail(1, &format!("stdout: {error}")),
    }
}

fn help() -> i32 {
    match emit(HELP.trim_end()) {
        Ok(()) => 0,
        Err(error) => fail(1, &format!("stdout: {error}")),
    }
}

fn mcp_list() -> i32 {
    match emit(MCP_LIST) {
        Ok(()) => 0,
        Err(error) => fail(1, &format!("stdout: {error}")),
    }
}

fn logged_env() -> BTreeMap<String, String> {
    let Some(names) = std::env::var_os(LOGGED_ENV_ENV) else {
        return BTreeMap::new();
    };
    let names = names.to_string_lossy();
    let names: BTreeSet<&str> = names.split(',').map(str::trim).collect();
    std::env::vars_os()
        .filter_map(|(name, value)| {
            let name = name.into_string().ok()?;
            names
                .contains(name.as_str())
                .then(|| (name, value.to_string_lossy().into_owned()))
        })
        .collect()
}

fn replay(vars: &Vars, args: Vec<String>) -> i32 {
    let pid = std::process::id();
    let catalog = std::env::var(MODEL_CATALOG_ENV).as_deref() == Ok("1");
    let log_path = if catalog {
        vars.get(scenario::CATALOG_LOG_ENV)
            .or_else(|| vars.get(LOG_ENV))
    } else {
        vars.get(LOG_ENV)
    };
    let log = match Log::open(log_path) {
        Ok(log) => log,
        Err(error) => return fail(SETUP_EXIT, &error),
    };
    let marker = std::env::var(TEXT_RUN_ENV).ok();
    let text_run = scenario::is_text_run(marker.as_deref(), &args);
    log.write(&started(args.clone(), text_run, catalog));
    let configured = if catalog {
        vars.get(scenario::CATALOG_SCENARIO_ENV)
            .or_else(|| vars.get(SCENARIO_ENV))
    } else {
        vars.get(SCENARIO_ENV)
    };
    let Some(mut path) = configured.map(PathBuf::from) else {
        return fail(SETUP_EXIT, &format!("{SCENARIO_ENV} is not set"));
    };
    if path.is_dir() {
        path = match directory_scenario(&path, log.path.as_deref(), pid, text_run, catalog) {
            Ok(path) => path,
            Err((code, message)) => return fail(code, &message),
        };
    }
    let steps = match scenario::load(&path) {
        Ok(steps) => steps,
        Err(error) => return fail(SETUP_EXIT, &format!("scenario {}: {error}", path.display())),
    };
    let stdin = read_stdin(log.clone(), pid, scenario::stdin_line_limit(&steps));
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return fail(1, &format!("tokio runtime: {error}")),
    };
    runtime.block_on(play(steps, args, stdin, log, pid))
}

fn directory_scenario(
    dir: &Path,
    log: Option<&Path>,
    pid: u32,
    text: bool,
    catalog: bool,
) -> Result<PathBuf, (i32, String)> {
    let Some(log) = log else {
        return Err((MISMATCH_EXIT, format!("directory scenarios need {LOG_ENV}")));
    };
    let records =
        scenario::read_log(log).map_err(|error| (SETUP_EXIT, format!("{LOG_ENV}: {error}")))?;
    let starts: Vec<u32> = records
        .iter()
        .filter_map(|record| match record {
            FakeLogRecord::Started {
                pid,
                text_run,
                catalog: discovered,
                ..
            } if *text_run == text && *discovered == catalog => Some(*pid),
            _ => None,
        })
        .collect();
    let start = starts
        .iter()
        .rposition(|started| *started == pid)
        .ok_or_else(|| (SETUP_EXIT, format!("{LOG_ENV} has no start of pid {pid}")))?;
    if text || catalog {
        let lane = if catalog { "catalog" } else { "text" };
        let numbered = dir.join(format!("{lane}-{}.jsonl", start + 1));
        return if numbered.is_file() {
            Ok(numbered)
        } else if catalog && dir.join("catalog.jsonl").is_file() {
            Ok(dir.join("catalog.jsonl"))
        } else {
            Err((
                SETUP_EXIT,
                format!("{lane} run {} has no {}", start + 1, numbered.display()),
            ))
        };
    }
    let numbered = dir.join(format!("{}.jsonl", start + 1));
    if numbered.is_file() {
        return Ok(numbered);
    }
    let default = dir.join("default.jsonl");
    if default.is_file() {
        return Ok(default);
    }
    Err((
        SETUP_EXIT,
        format!(
            "start {} has neither {} nor {}",
            start + 1,
            numbered.display(),
            default.display()
        ),
    ))
}

async fn play(
    steps: Vec<Step>,
    args: Vec<String>,
    mut stdin: mpsc::UnboundedReceiver<String>,
    log: Log,
    pid: u32,
) -> i32 {
    let mut ignoring_sigterm = false;
    let mut grandchildren: Vec<Child> = Vec::new();
    let mut matched_line: Option<(String, Value)> = None;
    let mut matched_uuid: Option<Value> = None;
    let mut input_uuids = BTreeMap::new();
    let mut http: Option<FakeHttp> = None;
    let mut matched_request: Option<Exchange> = None;
    let mut inbox_id = None;
    for (index, step) in steps.into_iter().enumerate() {
        match step {
            Step::ReadStdinLines(_) if index == 0 => {}
            Step::ReadStdinLines(_) => {
                return fail(SETUP_EXIT, "read_stdin_lines must be the first step");
            }
            Step::ExpectArgsContain(wanted) => {
                if !scenario::args_contain(&args, &wanted) {
                    return mismatch(&format!("args containing {wanted:?}"), &format!("{args:?}"));
                }
            }
            Step::ExpectStdin(pattern) => {
                let expected = format!("stdin matching {pattern}");
                loop {
                    let Some(line) = stdin.recv().await else {
                        return mismatch(&expected, "the end of stdin");
                    };
                    match serde_json::from_str::<Value>(&line) {
                        Ok(got) if scenario::json_subset(&pattern, &got) => {
                            if let Some(uuid) = got.get("uuid") {
                                matched_uuid = Some(uuid.clone());
                            }
                            matched_line = Some((line, got));
                            break;
                        }
                        Ok(got) if scenario::is_context_request(&got) => {}
                        _ => return mismatch(&expected, &line),
                    }
                }
            }
            Step::BindStdinUuid(recorded) => {
                let Some(uuid) = matched_line
                    .as_ref()
                    .and_then(|(_, got)| got.get("uuid"))
                    .and_then(Value::as_str)
                else {
                    return mismatch(
                        "a string uuid on the latest matched stdin request",
                        "no uuid",
                    );
                };
                if input_uuids
                    .insert(recorded.clone(), uuid.to_owned())
                    .is_some()
                {
                    return mismatch("a unique recorded input uuid binding", &recorded);
                }
            }
            Step::ExpectStdinText(wanted) => {
                let Some(line) = stdin.recv().await else {
                    return mismatch(&format!("stdin line {wanted:?}"), "the end of stdin");
                };
                if line != wanted {
                    return mismatch(&format!("stdin line {wanted:?}"), &line);
                }
            }
            Step::EmitText(line) => {
                if let Err(error) = emit(&line) {
                    return fail(1, &format!("stdout: {error}"));
                }
            }
            Step::Emit(line) => {
                let line = match scenario::with_input_uuids(&line, &input_uuids) {
                    Ok(line) => line,
                    Err(error) => {
                        return fail(SETUP_EXIT, &format!("emit input identities: {error}"));
                    }
                };
                if let Err(error) = emit(&line) {
                    return fail(1, &format!("stdout: {error}"));
                }
            }
            Step::EchoMessage(template) => {
                let Some(message) = matched_line
                    .as_ref()
                    .and_then(|(_, got)| got.get("message"))
                    .and_then(Value::as_str)
                else {
                    return mismatch(
                        "a string message on the latest matched stdin request",
                        "no message",
                    );
                };
                let line = scenario::with_message(&template, message).to_string();
                if let Err(error) = emit(&line) {
                    return fail(1, &format!("stdout: {error}"));
                }
            }
            Step::Respond(template) => {
                let id = matched_line
                    .as_ref()
                    .and_then(|(_, got)| got.get("id").or_else(|| got.get("uuid")))
                    .or(matched_uuid.as_ref())
                    .filter(|id| !id.is_null());
                let Some(id) = id else {
                    let got = matched_line
                        .as_ref()
                        .map_or("no request", |(line, _)| line.as_str());
                    return mismatch("a request with an id before respond", got);
                };
                let response = match scenario::with_id(&template, id, matched_uuid.as_ref()) {
                    Ok(response) => response,
                    Err(error) => return fail(SETUP_EXIT, &format!("respond: {error}")),
                };
                if let Err(error) = emit(&response) {
                    return fail(1, &format!("stdout: {error}"));
                }
            }
            Step::HttpRejectUnauthenticated {} => {
                let Ok(password) = std::env::var(OPENCODE_PASSWORD_ENV) else {
                    return mismatch(
                        &format!(
                            "{OPENCODE_PASSWORD_ENV} in the environment for http_reject_unauthenticated"
                        ),
                        "no such variable",
                    );
                };
                http_server(&mut http, &log, pid).reject_unauthenticated(OPENCODE_USER, &password);
            }
            Step::HttpListen { ready_line } => {
                let port = match fake_http::port_arg(&args) {
                    Ok(port) => port,
                    Err(value) => return mismatch("a port number after --port", &value),
                };
                let port = match http_server(&mut http, &log, pid).listen(port).await {
                    Ok(port) => port,
                    Err(error) => return fail(1, &format!("http_listen on port {port}: {error}")),
                };
                if let Err(error) = emit(&ready_line.replace("{port}", &port.to_string())) {
                    return fail(1, &format!("stdout: {error}"));
                }
            }
            Step::ExpectHttp(mut expect) => {
                let server = match listening(&mut http, "expect_http") {
                    Ok(server) => server,
                    Err(code) => return code,
                };
                if let Some(Value::String(id)) = &inbox_id {
                    expect.path = expect.path.replace("$inboxId", id);
                }
                let exchange = server.next_request().await;
                if let Err(got) = exchange.check(&expect) {
                    let expected = serde_json::to_string(&expect).unwrap_or_default();
                    return mismatch(&format!("an HTTP request matching {expected}"), &got);
                }
                remember_http_inbox_id(&mut inbox_id, &exchange.record.body);
                matched_request = Some(exchange);
            }
            Step::HttpRespond { status, body } => {
                let Some(exchange) = matched_request.take() else {
                    return fail(
                        SETUP_EXIT,
                        "http_respond needs a request an earlier expect_http matched",
                    );
                };
                let body = body
                    .as_deref()
                    .map(|body| http_inbox_body(body.get(), inbox_id.as_ref()));
                if let Err(error) = exchange.respond(status, body.as_deref()) {
                    return fail(SETUP_EXIT, &format!("http_respond: {error}"));
                }
            }
            Step::SseWait { path } => match listening(&mut http, "sse_wait") {
                Ok(server) => server.sse_wait(&path).await,
                Err(code) => return code,
            },
            Step::SseEmit(data) => {
                let server = match listening(&mut http, "sse_emit") {
                    Ok(server) => server,
                    Err(code) => return code,
                };
                let data = match &inbox_id {
                    Some(id) => data.get().replace("\"$inboxId\"", &id.to_string()),
                    None => data.get().to_owned(),
                };
                if server.sse_emit(&data) == 0 {
                    return mismatch(&format!("an open event stream for {data}"), "none");
                }
            }
            Step::SseClose {} => match listening(&mut http, "sse_close") {
                Ok(server) => server.sse_close(),
                Err(code) => return code,
            },
            Step::SseHold {} => match listening(&mut http, "sse_hold") {
                Ok(server) => server.sse_hold(),
                Err(code) => return code,
            },
            Step::Pause(point) => {
                let held = tokio::task::spawn_blocking(move || testing::pause(&point)).await;
                if let Err(error) = held {
                    return fail(1, &format!("pause: {error}"));
                }
            }
            Step::Exit(code) => {
                if let Some(server) = &http {
                    server.flush().await;
                }
                return code;
            }
            Step::IgnoreSigterm {} => {
                if let Err(error) = ignore_sigterm(None) {
                    return fail(1, &format!("ignore_sigterm: {error}"));
                }
                ignoring_sigterm = true;
            }
            Step::SpawnGrandchild { setsid } => {
                match spawn_grandchild(setsid, ignoring_sigterm, &log) {
                    Ok(grandchild) => {
                        let fake_grandchild = grandchild.id();
                        eprintln!(
                            "{}",
                            serde_json::json!({ "fake_grandchild": fake_grandchild })
                        );
                        log.write(&FakeLogRecord::Grandchild {
                            pid,
                            fake_grandchild,
                        });
                        grandchildren.push(grandchild);
                    }
                    Err(error) => return fail(1, &format!("spawn_grandchild: {error}")),
                }
            }
            Step::KillGrandchildren {} => {
                for mut grandchild in grandchildren.drain(..) {
                    let killed = grandchild.kill().and_then(|()| grandchild.wait());
                    if let Err(error) = killed {
                        return fail(1, &format!("kill_grandchildren: {error}"));
                    }
                }
            }
            Step::WriteHomeFile { path, text } => {
                if let Err(error) = write_home_file(&path, &text) {
                    return fail(1, &format!("write_home_file {}: {error}", path.display()));
                }
            }
        }
    }
    while stdin.recv().await.is_some() {}
    0
}

fn write_home_file(path: &Path, text: &str) -> io::Result<()> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "HOME is unset"))?;
    let path = Path::new(&home).join(path);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, text)
}

fn http_server<'a>(http: &'a mut Option<FakeHttp>, log: &Log, pid: u32) -> &'a mut FakeHttp {
    http.get_or_insert_with(|| {
        let log = log.clone();
        FakeHttp::new(move |http| log.write(&FakeLogRecord::Http { pid, http }))
    })
}

fn listening<'a>(http: &'a mut Option<FakeHttp>, step: &str) -> Result<&'a mut FakeHttp, i32> {
    http.as_mut()
        .filter(|server| server.port().is_some())
        .ok_or_else(|| fail(SETUP_EXIT, &format!("{step} needs an earlier http_listen")))
}

fn emit(line: &str) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(line.as_bytes())?;
    stdout.write_all(b"\n")?;
    stdout.flush()
}

fn mismatch(expected: &str, got: &str) -> i32 {
    eprintln!("fake-harness: expected {expected} got {got}");
    MISMATCH_EXIT
}

fn fail(code: i32, message: &str) -> i32 {
    eprintln!("fake-harness: {message}");
    code
}

fn read_stdin(log: Log, pid: u32, limit: Option<u64>) -> mpsc::UnboundedReceiver<String> {
    let (lines, lines_rx) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        let mut buf = Vec::new();
        let mut read: u64 = 0;
        loop {
            if limit.is_some_and(|limit| read >= limit) {
                return;
            }
            read += 1;
            buf.clear();
            match stdin.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            let line = buf.strip_suffix(b"\n").unwrap_or(&buf);
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let line = String::from_utf8_lossy(line).into_owned();
            log.write(&FakeLogRecord::Stdin {
                pid,
                stdin: line.clone(),
            });
            if lines.send(line).is_err() {
                return;
            }
        }
    });
    lines_rx
}

fn ignore_sigterm(log: Option<(Log, u32)>) -> io::Result<()> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut sigterm = signal(SignalKind::terminate())?;
    tokio::spawn(async move {
        while sigterm.recv().await.is_some() {
            if let Some((log, pid)) = &log {
                log.write(&FakeLogRecord::Ignored {
                    pid: *pid,
                    ignored: "SIGTERM".into(),
                });
            }
        }
    });
    Ok(())
}

fn spawn_grandchild(setsid: bool, ignore_sigterm: bool, log: &Log) -> io::Result<Child> {
    let mut command = Command::new(std::env::current_exe()?);
    if let Some(path) = &log.path {
        command.env(LOG_ENV, path);
    }
    command.arg("grandchild");
    if setsid {
        command.arg("--setsid");
    }
    if ignore_sigterm {
        command.arg("--ignore-sigterm");
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let pid = child.id();
    let mut ready = String::new();
    if let Some(stdout) = child.stdout.take() {
        BufReader::new(stdout).read_line(&mut ready)?;
    }
    if ready.trim() != "ready" {
        return Err(io::Error::other(format!(
            "grandchild {pid} didn't start: {ready:?}"
        )));
    }
    Ok(child)
}

fn grandchild(args: &[String]) -> i32 {
    let setsid = args.iter().any(|arg| arg == "--setsid");
    let ignore = args.iter().any(|arg| arg == "--ignore-sigterm");
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return fail(1, &format!("tokio runtime: {error}")),
    };
    runtime.block_on(async {
        if setsid && let Err(error) = new_session() {
            return fail(1, &format!("setsid: {error}"));
        }
        if ignore {
            let log = match Log::open(std::env::var_os(LOG_ENV)) {
                Ok(log) => log,
                Err(error) => return fail(SETUP_EXIT, &error),
            };
            if let Err(error) = ignore_sigterm(Some((log, std::process::id()))) {
                return fail(1, &format!("ignore_sigterm: {error}"));
            }
        }
        if let Err(error) = emit("ready") {
            return fail(1, &format!("stdout: {error}"));
        }
        tokio::time::sleep(GRANDCHILD_LIFETIME).await;
        0
    })
}

fn new_session() -> io::Result<()> {
    rustix::process::setsid().map(drop).map_err(io::Error::from)
}

#[derive(Clone)]
struct Log {
    file: Option<Arc<Mutex<File>>>,
    path: Option<PathBuf>,
}

impl Log {
    fn open(path: Option<OsString>) -> Result<Self, String> {
        let Some(path) = path.map(PathBuf::from) else {
            return Ok(Self {
                file: None,
                path: None,
            });
        };
        testing::require_contained(&path).map_err(|error| error.to_string())?;
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| format!("{LOG_ENV}={}: {e}", path.display()))?;
        Ok(Self {
            file: Some(Arc::new(Mutex::new(file))),
            path: Some(path),
        })
    }

    fn write(&self, record: &FakeLogRecord) {
        let Some(file) = &self.file else { return };
        let Ok(mut line) = serde_json::to_vec(record) else {
            return;
        };
        line.push(b'\n');
        let mut file = file.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(error) = file.write_all(&line) {
            eprintln!("fake-harness: {LOG_ENV}: {error}");
        }
    }
}

fn remember_http_inbox_id(saved: &mut Option<Value>, body: &Value) {
    if let Some(id @ Value::String(_)) = body.get("id") {
        *saved = Some(id.clone());
    }
}

fn http_inbox_body(body: &str, id: Option<&Value>) -> String {
    let Some(id @ Value::String(_)) = id else {
        return body.to_owned();
    };
    let mut output = String::new();
    let mut copied = 0;
    let mut at = 0;
    let bytes = body.as_bytes();
    while at < bytes.len() {
        if bytes[at] != b'"' {
            at += 1;
            continue;
        }
        let start = at;
        at += 1;
        while at < bytes.len() {
            match bytes[at] {
                b'\\' => at += 2,
                b'"' => break,
                _ => at += 1,
            }
        }
        at += 1;
        if body.get(start..at) == Some("\"$inboxId\"") {
            output.push_str(&body[copied..start]);
            output.push_str(&id.to_string());
            copied = at;
        }
    }
    output.push_str(&body[copied..]);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_inbox_id_survives_gets_and_changes_only_for_a_string_id() {
        let mut saved = None;
        remember_http_inbox_id(&mut saved, &serde_json::json!({"id":"msg_first"}));
        for body in [
            Value::Null,
            serde_json::json!({}),
            serde_json::json!({"id":7}),
        ] {
            remember_http_inbox_id(&mut saved, &body);
            assert_eq!(saved, Some(Value::String("msg_first".into())));
        }
        remember_http_inbox_id(&mut saved, &serde_json::json!({"id":"msg_next"}));
        assert_eq!(saved, Some(Value::String("msg_next".into())));
    }

    #[test]
    fn http_inbox_body_quotes_ids_without_rewriting_literal_strings_or_spacing() {
        let id = Value::String("msg_quote\"\\\n雪".into());
        let body = "{ \"id\" : \"$inboxId\", \"nested\": [\"$inboxId\"] }";
        let expanded = http_inbox_body(body, Some(&id));
        let parsed: Value = serde_json::from_str(&expanded).expect("valid JSON");
        assert_eq!(parsed["id"], id);
        assert_eq!(parsed["nested"][0], id);
        assert!(expanded.starts_with("{ \"id\" : ") && expanded.ends_with(" }"));
        for literal in [
            r#"{ "text": "contains \"$inboxId", "unquoted": "$inboxId suffix" }"#,
            r#"{ "n": 1.00, "text": "\u0024inboxId" }"#,
        ] {
            assert_eq!(http_inbox_body(literal, Some(&id)), literal);
        }
        assert_eq!(http_inbox_body(body, None), body);
    }

    #[test]
    fn only_the_bridge_command_becomes_a_bridge() {
        let args = |command: &str| -> Vec<String> {
            ["-T", "-o", "BatchMode=yes", "--", "user@box", command]
                .iter()
                .map(|arg| (*arg).to_owned())
                .collect()
        };
        assert!(runs_bridge(&args(
            ".minicode/prod/bin/minicode-host bridge"
        )));
        assert!(!runs_bridge(&args("uname -sm")));
        assert!(!runs_bridge(&args(
            ".minicode/prod/bin/minicode-host service install --expect-build x"
        )));
        assert!(!runs_bridge(&[]));
    }
}
