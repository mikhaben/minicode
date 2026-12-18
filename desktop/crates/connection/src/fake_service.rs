use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Output};
use std::sync::{Arc, Mutex};

use minicode_desktop_service::service::HelperIdentity;
use minicode_desktop_service::{HostConfig, HostError, LifecyclePaths, Namespace, ServiceTools};
use serde_json::{Value, json};

use crate::local::{LocalPorts, ToolSource};

pub mod contract;

pub const FAKE_PORT: u16 = 49_517;
pub const OLDER: Build = Build {
    id: "older-build",
    version: "0.1.0",
    committed_at: 1,
    protocol: 1,
};
pub const NEWER: Build = Build {
    id: "newer-build",
    version: "0.2.0",
    committed_at: 2,
    protocol: 1,
};
pub const OTHER_GENERATION: Build = Build {
    id: "other-generation-build",
    version: "0.0.9",
    committed_at: 0,
    protocol: 0,
};
pub const UNREADABLE_IDENTITY: &str = "unreadable";
const PID: u32 = 4242;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Build {
    pub id: &'static str,
    pub version: &'static str,
    pub committed_at: i64,
    pub protocol: u32,
}

impl Build {
    fn value(&self) -> Value {
        json!({
            "buildId": self.id,
            "version": self.version,
            "protocol": self.protocol,
            "stamp": { "committedAt": self.committed_at, "commit": self.id, "dirty": false },
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Service {
    Absent,
    Stopped,
    Held,
    Starting,
    Running,
    Vanishing,
    Failed,
    Damaged,
}

#[derive(Default)]
struct Daemon {
    installed: Option<Value>,
    running: Option<(String, u32)>,
    booting: bool,
    vanishing: bool,
    fault: Option<String>,
    stop_requested: bool,
    damage: Option<String>,
    work: u32,
    last_install: Option<Value>,
    failing: Vec<String>,
    refusing: Vec<String>,
    low_disk: bool,
    stop_fails: bool,
    unloaded: bool,
    stuck: bool,
    locked: bool,
    calls: Vec<String>,
}

impl Daemon {
    fn installed_protocol(&self) -> Option<u32> {
        self.installed
            .as_ref()
            .and_then(|build| build["protocol"].as_u64())
            .and_then(|protocol| u32::try_from(protocol).ok())
    }

    fn state(&self) -> &'static str {
        match () {
            _ if self.running.is_some() => "running",
            _ if self.booting => "starting",
            _ if self.installed.is_none() || self.damage.is_some() => "not_installed",
            _ if self.stop_requested => "stopped",
            _ if self.fault.is_some() => "failed",
            _ => "stopped",
        }
    }

    fn status(&self, caller: Option<u32>, candidate: Option<&Path>) -> Value {
        let mut status = json!({
            "namespace": "prod",
            "state": self.state(),
            "installed": self.installed.is_some() && self.damage.is_none(),
            "loaded": self.installed.is_some() && !self.unloaded,
            "stopRequested": self.stop_requested,
        });
        let fields = status.as_object_mut().expect("an object");
        if self.running.is_some() || self.booting {
            fields.insert("pid".into(), json!(PID));
        }
        if self.booting {
            fields.insert("phase".into(), json!("opening_store"));
            fields.insert("overdue".into(), json!(self.stuck));
        }
        if let Some(fault) = &self.fault {
            fields.insert(
                "fault".into(),
                json!({ "reason": "synthetic", "message": fault }),
            );
        }
        if let Some(damage) = &self.damage {
            fields.insert("damage".into(), json!(damage));
        }
        if let Some(installed) = &self.installed {
            fields.insert("installedBuild".into(), installed.clone());
        }
        if let Some((build, protocol)) = &self.running {
            fields.insert(
                "runningBuild".into(),
                json!({ "buildId": build, "protocol": protocol }),
            );
            if Some(*protocol) == caller.or(self.installed_protocol()) {
                fields.insert("runningWork".into(), json!(self.work));
            }
        }
        if let Some(last) = &self.last_install {
            fields.insert("lastInstall".into(), last.clone());
        }
        if let Some(root) = candidate {
            match read_build(root) {
                Some(build) => {
                    let reference = self
                        .running
                        .as_ref()
                        .map(|(_, protocol)| *protocol)
                        .or(self.installed_protocol());
                    fields.insert(
                        "candidate".into(),
                        json!({
                            "build": {
                                "buildId": build["buildId"],
                                "version": build["version"],
                                "protocol": build["protocol"],
                            },
                            "order": order(&build, self.installed.as_ref()),
                            "protocolDiffers": reference
                                .is_some_and(|protocol| Some(u64::from(protocol)) != build["protocol"].as_u64()),
                        }),
                    );
                }
                None => {
                    fields.insert(
                        "candidateError".into(),
                        json!(format!("{} holds no payload", root.display())),
                    );
                }
            }
        }
        status
    }
}

fn order(candidate: &Value, installed: Option<&Value>) -> &'static str {
    let Some(installed) = installed else {
        return "newer";
    };
    let stamp = |build: &Value| build["stamp"]["committedAt"].as_i64();
    if candidate["buildId"] == installed["buildId"]
        || (candidate["version"] == installed["version"]
            && candidate["stamp"]["commit"] == installed["stamp"]["commit"])
    {
        return "same";
    }
    match (stamp(candidate), stamp(installed)) {
        (Some(a), Some(b)) if a > b => "newer",
        (Some(a), Some(b)) if a < b => "older",
        _ => "unordered",
    }
}

fn read_build(root: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(root.join("version.json")).ok()?).ok()
}

#[derive(Clone, Default)]
pub struct FakeService(Arc<Mutex<Daemon>>);

fn mutates(call: &str) -> bool {
    let verb = call.strip_prefix("service ").unwrap_or(call);
    ["install", "start", "stop", "restart"]
        .iter()
        .any(|mutating| verb.split(' ').next() == Some(mutating))
}

fn exited(code: i32, stdout: &str) -> Output {
    Output {
        status: ExitStatus::from_raw(code << 8),
        stdout: stdout.as_bytes().to_vec(),
        stderr: Vec::new(),
    }
}

fn refused(code: i32, wire: &str, reason: &str, message: &str) -> Output {
    Output {
        stderr: json!({ "code": wire, "reason": reason, "message": message })
            .to_string()
            .into_bytes(),
        ..exited(code, "")
    }
}

fn target() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "darwin-arm64",
        ("linux", "x86_64") => "linux-x64",
        ("linux", "aarch64") => "linux-arm64",
        other => panic!("no payload target for {other:?}"),
    }
}

fn write(path: &Path, contents: &str) {
    std::fs::create_dir_all(path.parent().expect("a parent folder")).expect("the folder");
    std::fs::write(path, contents).expect("a synthetic file");
}

fn endpoint(data_dir: &Path, namespace: Namespace, build: &str) {
    write(
        &data_dir.join("server/endpoint.json"),
        &format!(
            "{{\"port\":{FAKE_PORT},\"namespace\":\"{}\",\"build\":\"{build}\"}}",
            namespace.as_str()
        ),
    );
}

pub fn app_bundle(root: &Path, app: &str, executable: &str, build: Build) -> PathBuf {
    let contents = root.join(format!("Applications/{app}.app/Contents"));
    let payload = contents.join("Resources/host-payload");
    write(&payload.join(target()).join("minicode-host"), "");
    write(
        &payload.join("manifest.json"),
        &format!(
            "{{\"version\":1,\"files\":{{\"{}/minicode-host\":{{}}}}}}",
            target()
        ),
    );
    write(&payload.join("version.json"), &build.value().to_string());
    contents.join("MacOS").join(executable)
}

impl FakeService {
    pub fn ports(&self, root: &Path, installed: bool, running: bool) -> LocalPorts {
        let data_dir = root.join("data");
        let bin = root.join("payload/bin/minicode-host");
        if installed {
            write(&bin, "");
        }
        if running {
            endpoint(&data_dir, Namespace::Dev, "synthetic");
            self.daemon().running = Some(("synthetic".into(), 1));
        }
        LocalPorts {
            paths: LifecyclePaths::new(
                Namespace::Dev,
                data_dir.clone(),
                root.join("intent/host-intent.json"),
            ),
            config: Ok(HostConfig {
                bin,
                namespace: Namespace::Dev,
                data_dir,
            }),
            tools: self.source(),
        }
    }

    pub fn shared(&self, root: &Path, service: Service, installed: Build) -> LifecyclePaths {
        let data_dir = root.join("data");
        if service != Service::Absent {
            write(&data_dir.join("bin/minicode-host"), "");
        }
        if matches!(service, Service::Running | Service::Vanishing) {
            endpoint(&data_dir, Namespace::Prod, installed.id);
        }
        let mut daemon = self.daemon();
        daemon.installed = (service != Service::Absent).then(|| installed.value());
        daemon.running = matches!(service, Service::Running | Service::Vanishing)
            .then(|| (installed.id.to_owned(), installed.protocol));
        daemon.vanishing = service == Service::Vanishing;
        daemon.booting = service == Service::Starting;
        daemon.stop_requested = service == Service::Held;
        daemon.fault = (service == Service::Failed).then(|| "synthetic fault".to_owned());
        daemon.damage = (service == Service::Damaged).then(|| {
            format!(
                "{} has no runtime folder",
                data_dir.join("current").display()
            )
        });
        LifecyclePaths::new(
            Namespace::Prod,
            data_dir,
            root.join("intent/host-intent.json"),
        )
    }

    pub fn working(&self, work: u32) {
        self.daemon().work = work;
    }

    pub fn booting(&self, booting: bool) {
        let mut daemon = self.daemon();
        daemon.booting = booting;
        if booting {
            daemon.running = None;
        }
    }

    pub fn fault(&self, fault: Option<&str>) {
        let mut daemon = self.daemon();
        daemon.fault = fault.map(str::to_owned);
        if fault.is_some() {
            daemon.running = None;
            daemon.booting = false;
        }
    }

    pub fn fails_to_boot(&self, build: Build) {
        self.daemon().failing.push(build.id.to_owned());
    }

    pub fn damaged(&self, damage: &str) {
        self.daemon().damage = Some(damage.to_owned());
    }

    pub fn refuses_store(&self, build: Build) {
        self.daemon().refusing.push(build.id.to_owned());
    }

    pub fn low_disk(&self, low: bool) {
        self.daemon().low_disk = low;
    }

    pub fn stop_fails(&self, fails: bool) {
        self.daemon().stop_fails = fails;
    }

    pub fn stuck_starting(&self, stuck: bool) {
        let mut daemon = self.daemon();
        daemon.stuck = stuck;
        daemon.booting = stuck;
        if stuck {
            daemon.running = None;
        }
    }

    pub fn unloaded(&self, unloaded: bool) {
        self.daemon().unloaded = unloaded;
    }

    pub fn locked(&self, locked: bool) {
        self.daemon().locked = locked;
    }

    pub fn serving(&self) -> Option<String> {
        self.daemon()
            .running
            .as_ref()
            .map(|(build, _)| build.clone())
    }

    pub fn stop_requested(&self) -> bool {
        self.daemon().stop_requested
    }

    pub fn source(&self) -> ToolSource {
        let source = self.clone();
        Arc::new(move || Arc::new(source.clone()) as Arc<dyn ServiceTools>)
    }

    pub fn calls(&self) -> Vec<String> {
        self.daemon().calls.clone()
    }

    pub fn mutations(&self) -> Vec<String> {
        self.calls()
            .into_iter()
            .filter(|call| mutates(call))
            .collect()
    }

    fn daemon(&self) -> std::sync::MutexGuard<'_, Daemon> {
        self.0.lock().expect("the fake daemon")
    }
}

fn payload_of(bin: &Path) -> &Path {
    bin.parent()
        .and_then(Path::parent)
        .expect("a payload folder")
}

fn caller(config: &HostConfig) -> Option<u32> {
    read_build(payload_of(&config.bin))?["protocol"]
        .as_u64()
        .and_then(|protocol| u32::try_from(protocol).ok())
}

fn serve(daemon: &mut Daemon, config: &HostConfig, build: Value) {
    let id = build["buildId"].as_str().expect("a build id").to_owned();
    let protocol = build["protocol"]
        .as_u64()
        .and_then(|protocol| u32::try_from(protocol).ok())
        .expect("a protocol");
    endpoint(&config.data_dir, config.namespace, &id);
    daemon.running = Some((id, protocol));
    daemon.booting = false;
    daemon.vanishing = false;
    daemon.fault = None;
}

fn install(daemon: &mut Daemon, config: &HostConfig, flags: &[&str]) -> Output {
    let flag = |name: &str| flags.contains(&name);
    let candidate = read_build(payload_of(&config.bin)).expect("the bundled payload's version");
    let id = candidate["buildId"]
        .as_str()
        .expect("a build id")
        .to_owned();
    let protocol = caller(config).expect("a protocol");
    match order(&candidate, daemon.installed.as_ref()) {
        "older" => {
            return refused(
                78,
                "unavailable",
                "older_build",
                "the installed build is newer",
            );
        }
        "unordered" if !flag("--allow-unordered") => {
            return refused(
                78,
                "unavailable",
                "unordered_build",
                "the builds cannot be ordered",
            );
        }
        _ => {}
    }
    if daemon.stop_requested && !flag("--clear-stop") {
        return refused(
            1,
            "unavailable",
            "stopped",
            "the daemon was stopped on this machine",
        );
    }
    if order(&candidate, daemon.installed.as_ref()) == "same"
        && daemon.running.is_some()
        && daemon.damage.is_none()
        && !daemon.unloaded
    {
        daemon.stop_requested &= !flag("--clear-stop");
        return exited(0, &daemon.status(Some(protocol), None).to_string());
    }
    if daemon.stuck {
        return refused(
            1,
            "unavailable",
            "daemon_starting",
            "the daemon opened its store but didn't answer within its 120 s boot budget",
        );
    }
    if daemon.refusing.contains(&id) {
        let message = "schema_drift: this build cannot open the database; nothing was installed";
        daemon.last_install = Some(json!({
            "buildId": id, "at": 1, "outcome": "failed", "reason": "update_refused", "message": message,
        }));
        return refused(78, "unavailable", "update_refused", message);
    }
    if daemon.low_disk {
        return refused(
            1,
            "limit_exceeded",
            "free_disk",
            "too little free space for the database backup an update writes",
        );
    }
    if let Some((_, running)) = &daemon.running {
        if *running != protocol && !flag("--replace-other-generation") {
            return refused(
                1,
                "unavailable",
                "protocol_mismatch",
                "the running daemon speaks another protocol",
            );
        }
        if daemon.work > 0 && !flag("--interrupt-work") {
            return refused(1, "busy", "running_work", "running work holds the update");
        }
    }
    daemon
        .calls
        .push(format!("installed from {}", config.bin.display()));
    daemon.stop_requested &= !flag("--clear-stop");
    daemon.work = 0;
    if daemon.failing.contains(&id) {
        let previous = daemon.installed.clone().filter(|_| daemon.damage.is_none());
        let (outcome, message) = match previous {
            Some(previous) => {
                serve(daemon, config, previous);
                (
                    "rolled_back",
                    "the new build did not boot; the previous build is serving again",
                )
            }
            None => {
                daemon.running = None;
                (
                    "failed",
                    "the new build did not boot and no previous build serves",
                )
            }
        };
        daemon.last_install = Some(json!({
            "buildId": id, "at": 1, "outcome": outcome,
            "reason": "service_not_started", "message": message,
        }));
        return refused(1, "unavailable", "service_not_started", message);
    }
    write(&config.data_dir.join("bin/minicode-host"), "");
    daemon.installed = Some(candidate.clone());
    serve(daemon, config, candidate);
    daemon.damage = None;
    daemon.unloaded = false;
    daemon.last_install = Some(json!({ "buildId": id, "at": 1, "outcome": "installed" }));
    exited(0, &daemon.status(Some(protocol), None).to_string())
}

fn run(daemon: &mut Daemon, config: &HostConfig) {
    let build = daemon
        .installed
        .as_ref()
        .and_then(|build| build["buildId"].as_str())
        .unwrap_or("synthetic")
        .to_owned();
    let protocol = daemon.installed_protocol().unwrap_or(1);
    endpoint(&config.data_dir, config.namespace, &build);
    daemon.running = Some((build, protocol));
    daemon.booting = false;
    daemon.stuck = false;
    daemon.fault = None;
}

fn service(daemon: &mut Daemon, config: &HostConfig, args: &[&str]) -> Output {
    let verb = args.get(1).copied().unwrap_or_default();
    if daemon.locked && verb != "status" {
        return refused(
            1,
            "busy",
            "service_install_running",
            "another service command is running",
        );
    }
    let clear = args.contains(&"--clear-stop");
    let caller = caller(config);
    match verb {
        "status" => {
            let candidate = args
                .iter()
                .position(|arg| *arg == "--candidate")
                .and_then(|at| args.get(at + 1))
                .map(Path::new);
            exited(0, &daemon.status(caller, candidate).to_string())
        }
        "install" => install(daemon, config, &args[2..]),
        "start" | "restart" if daemon.stop_requested && !clear => refused(
            1,
            "unavailable",
            "stopped",
            "the daemon was stopped on this machine",
        ),
        "start" | "restart" if daemon.installed.is_none() => {
            refused(1, "unavailable", "not_installed", "no build is installed")
        }
        "start" | "restart" if daemon.damage.is_some() => refused(
            1,
            "unavailable",
            "not_installed",
            "the installed build can't be started",
        ),
        "start" | "restart" => {
            daemon.stop_requested = false;
            run(daemon, config);
            exited(0, &daemon.status(caller, None).to_string())
        }
        "stop" if daemon.stop_fails => refused(
            1,
            "unavailable",
            "stop_failed",
            "the daemon didn't stop; it still holds the lock",
        ),
        "stop" => {
            daemon.stop_requested = true;
            daemon.running = None;
            daemon.booting = false;
            exited(0, &daemon.status(caller, None).to_string())
        }
        _ => exited(64, ""),
    }
}

fn plain(daemon: &mut Daemon, config: &HostConfig, args: &[&str]) -> Output {
    match args {
        ["status"] => {
            let mut line = json!({ "running": daemon.running.is_some() || daemon.booting, "namespace": "dev" });
            let fields = line.as_object_mut().expect("an object");
            if let Some((build, protocol)) = &daemon.running {
                fields.insert("build".into(), json!(build));
                fields.insert("protocol".into(), json!(protocol));
                fields.insert("port".into(), json!(FAKE_PORT));
            }
            if let Some(fault) = &daemon.fault {
                fields.insert(
                    "fault".into(),
                    json!({ "reason": "synthetic", "message": fault }),
                );
            }
            if daemon.stop_requested {
                fields.insert("stopRequested".into(), json!(true));
            }
            exited(0, &line.to_string())
        }
        ["api", "call", "auth.ticket"] if daemon.vanishing => {
            daemon.running = None;
            exited(69, "")
        }
        ["api", "call", "auth.ticket"]
            if daemon.running.as_ref().is_some_and(|(_, running)| {
                caller(config).is_some_and(|caller| caller != *running)
            }) =>
        {
            Output {
                stderr: b"minicode-host: the daemon refused this connection: protocol_mismatch"
                    .to_vec(),
                ..exited(1, "")
            }
        }
        ["api", "call", "auth.ticket"] if daemon.running.is_some() => {
            exited(0, "{\"ticket\":\"synthetic-ticket\",\"expiresAt\":1}")
        }
        ["api", "call", "auth.ticket"] => exited(69, ""),
        ["start", rest @ ..] => {
            if daemon.stop_requested && rest != ["--clear-stop"] {
                return refused(
                    1,
                    "unavailable",
                    "stopped",
                    "the daemon was stopped on this machine",
                );
            }
            daemon.stop_requested = false;
            run(daemon, config);
            exited(0, "")
        }
        ["stop", rest @ ..] => {
            daemon.stop_requested |= rest == ["--hold"];
            daemon.running = None;
            exited(0, "stopped")
        }
        _ => exited(64, ""),
    }
}

impl ServiceTools for FakeService {
    fn process(&self, config: &HostConfig, args: &[&str]) -> Result<Output, HostError> {
        let mut daemon = self.daemon();
        daemon.calls.push(args.join(" "));
        Ok(match args.first() {
            Some(&"service") => service(&mut daemon, config, args),
            _ => plain(&mut daemon, config, args),
        })
    }

    fn helper_identity(&self, root: &Path) -> Result<HelperIdentity, HostError> {
        match std::fs::read_to_string(root.join("identity")) {
            Ok(identity) if identity == UNREADABLE_IDENTITY => Err(HostError::new(
                "unavailable",
                "codesign could not read the helper's signature",
            )),
            Ok(identity) => Ok(HelperIdentity::Signed(identity)),
            Err(_) => Ok(HelperIdentity::NotApplicable),
        }
    }
}
