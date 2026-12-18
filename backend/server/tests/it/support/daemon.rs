use std::ffi::OsString;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use minicode_client::{
    CallError, Client, ClientOptions, ConnectError, Endpoint, EndpointRecord, FrameObserver,
    RawRequest, Step, Subscription, read_endpoint,
};
use minicode_platform::fs::FileLock;
use minicode_protocol::auth::{AuthTicket, AuthTicketParams};
use minicode_protocol::binary::InputKind;
use minicode_protocol::{AppId, ClientKind, Method, Topic, Welcome};
use rustix::process::{Pid, Signal, kill_process};
use serde::Serialize;
use serde_json::Value;

use super::sandbox::Sandbox;
use super::schema::{SchemaRef, assert_payload};
use super::{FAKE, HOST};
use crate::client::SchemaCheck;

pub const DAEMON_WAIT: Duration = Duration::from_secs(10);

const POLL: Duration = Duration::from_millis(20);

const HARNESSES: [&str; 5] = ["claude", "codex", "opencode", "pi", "agy"];

#[derive(Default)]
pub struct DaemonOptions {
    pub env: Vec<(String, String)>,
}

pub struct Daemon {
    sandbox: Arc<Sandbox>,
    data_dir: PathBuf,
    opts: DaemonOptions,
    git: Vec<(String, OsString)>,
    child: Option<Child>,
}

impl Daemon {
    pub fn new(opts: DaemonOptions) -> Daemon {
        let parent = opts
            .env
            .iter()
            .rev()
            .find(|(key, _)| key == "MINICODE_TEST_ROOT")
            .map(|(_, value)| Path::new(value));
        let sandbox = match parent {
            Some(parent) => Sandbox::new_in(parent),
            None => Sandbox::new(),
        };
        Self::in_sandbox(opts, Arc::new(sandbox))
    }

    pub fn in_sandbox(opts: DaemonOptions, sandbox: Arc<Sandbox>) -> Daemon {
        let boundary = opts
            .env
            .iter()
            .rev()
            .find(|(key, _)| key == "MINICODE_TEST_ROOT")
            .map(|(_, root)| Path::new(root));
        if let Some(boundary) = boundary
            && boundary.canonicalize().unwrap() != sandbox.root().canonicalize().unwrap()
        {
            let pause = boundary.join("pause");
            std::fs::create_dir_all(&pause).unwrap();
            std::os::unix::fs::symlink(pause, sandbox.root().join("pause")).unwrap();
        }
        let links = sandbox.root().join("harness-bin");
        std::fs::create_dir(&links).expect("create the harness links' folder");
        for id in HARNESSES {
            std::os::unix::fs::symlink(FAKE, links.join(id)).expect("link the fake");
        }
        let git = sandbox.isolated_git();
        let data_dir = sandbox.root().join("data");
        Daemon {
            sandbox,
            data_dir,
            git,
            opts,
            child: None,
        }
    }

    pub fn start(opts: DaemonOptions) -> Daemon {
        let mut daemon = Daemon::new(opts);
        daemon.launch();
        daemon
    }

    pub fn add_env(&mut self, vars: impl IntoIterator<Item = (&'static str, OsString)>) {
        self.opts.env.extend(
            vars.into_iter()
                .map(|(key, value)| (key.to_owned(), value.to_string_lossy().into_owned())),
        );
    }

    pub fn sandbox(&self) -> &Sandbox {
        &self.sandbox
    }

    pub fn data_dir(&self) -> PathBuf {
        self.data_dir.clone()
    }

    pub fn link_data_parent(&mut self) {
        let root = self.sandbox.root();
        std::fs::create_dir(root.join("real")).expect("create the link's target");
        std::os::unix::fs::symlink(root.join("real"), root.join("linked"))
            .expect("link the data directory's parent");
        self.data_dir = root.join("linked").join("data");
    }

    pub fn data(&self, relative: &str) -> PathBuf {
        self.data_dir().join(relative)
    }

    pub fn command(&self) -> Command {
        let links = self.sandbox.root().join("harness-bin");
        let binaries = HARNESSES
            .iter()
            .map(|id| format!("{id}={}", links.join(id).display()))
            .collect::<Vec<_>>()
            .join(",");
        let mut command = self.sandbox.command(HOST);
        command
            .env("MINICODE_HARNESS_BINARIES", binaries)
            .env(
                minicode_testkit::scenario::CATALOG_LOG_ENV,
                self.sandbox.root().join("catalog.log"),
            )
            .env(
                minicode_testkit::scenario::CATALOG_SCENARIO_ENV,
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/scenarios/catalog/unavailable.jsonl"),
            )
            .envs(self.git.iter().map(|(key, value)| (key, value)))
            .envs(self.opts.env.iter().map(|(key, value)| (key, value)))
            .stdin(Stdio::null());
        command
    }

    pub fn cli(&self, args: &[&str]) -> Output {
        self.command()
            .args(args)
            .args(self.place_args())
            .output()
            .expect("run minicode-host")
    }

    pub fn cli_command(&self, args: &[&str]) -> Command {
        let mut command = self.command();
        command.args(args).args(self.place_args());
        command
    }

    fn place_args(&self) -> Vec<OsString> {
        vec![
            "--namespace".into(),
            "dev".into(),
            "--data-dir".into(),
            self.data_dir().into_os_string(),
            "--port".into(),
            "0".into(),
        ]
    }

    pub fn launch(&mut self) {
        self.launch_until(None);
    }

    pub fn launch_held(&mut self, point: &str) {
        self.launch_until(Some(point));
    }

    fn launch_until(&mut self, point: Option<&str>) {
        assert!(self.child.is_none(), "launch() while the daemon runs");
        let output = File::options()
            .create(true)
            .append(true)
            .open(self.sandbox.root().join("daemon.out"))
            .expect("open the daemon's output file");
        let mut child = self
            .command()
            .arg("serve")
            .args(self.place_args())
            .stdout(output.try_clone().expect("share the daemon's output file"))
            .stderr(output)
            .spawn()
            .expect("start minicode-host serve");
        let pid = child.id();
        let deadline = Instant::now() + DAEMON_WAIT;
        let ready = || match point {
            Some(point) => self
                .sandbox
                .root()
                .join(format!("pause/{point}.reached"))
                .exists(),
            None => self
                .endpoint_record()
                .is_some_and(|record| record.pid == pid),
        };
        while !ready() {
            if let Some(status) = child.try_wait().expect("check on the daemon") {
                panic!(
                    "minicode-host serve exited ({status}) before it served:\n{}",
                    self.output()
                );
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "minicode-host serve did not reach {point:?} or publish its endpoint within {} s:\n{}",
                    DAEMON_WAIT.as_secs(),
                    self.output()
                );
            }
            std::thread::sleep(POLL);
        }
        self.child = Some(child);
    }

    pub fn pid(&self) -> u32 {
        self.child.as_ref().expect("the daemon isn't running").id()
    }

    pub fn endpoint_record(&self) -> Option<EndpointRecord> {
        read_endpoint(&self.data("server/endpoint.json")).ok()
    }

    pub fn endpoint(&self) -> EndpointRecord {
        self.endpoint_record()
            .expect("the daemon has an endpoint.json")
    }

    pub fn kill9(&mut self) {
        let mut child = self.child.take().expect("kill9() while no daemon runs");
        child.kill().expect("kill the daemon");
        child.wait().expect("reap the daemon");
    }

    pub fn stop(&mut self) {
        let mut child = self.child.take().expect("stop() while no daemon runs");
        kill_process(Pid::from_child(&child), Signal::TERM).expect("send SIGTERM to the daemon");
        match wait_exit(&mut child, DAEMON_WAIT) {
            Some(status) => assert!(
                status.success(),
                "the daemon exited with {status} when stopped:\n{}",
                self.output()
            ),
            None => {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "the daemon did not exit within {} s of SIGTERM:\n{}",
                    DAEMON_WAIT.as_secs(),
                    self.output()
                );
            }
        }
    }

    pub fn restart(&mut self) {
        self.launch();
    }

    pub fn wait_exited(&mut self) -> ExitStatus {
        let mut child = self
            .child
            .take()
            .expect("wait_exited() while no daemon runs");
        match wait_exit(&mut child, DAEMON_WAIT) {
            Some(status) => status,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                panic!(
                    "the daemon did not exit within {} s:\n{}",
                    DAEMON_WAIT.as_secs(),
                    self.output()
                );
            }
        }
    }

    pub async fn connect(&self) -> TestClient {
        TestClient::connect(
            Endpoint::Socket(self.endpoint().socket),
            options("test-socket"),
        )
        .await
        .expect("connect to the daemon's socket")
    }

    pub async fn connect_observed(&self, observer: FrameObserver) -> TestClient {
        let mut opts = options("test-socket");
        opts.observer = Some(observer);
        TestClient::connect(Endpoint::Socket(self.endpoint().socket), opts)
            .await
            .expect("connect to the daemon's socket")
    }

    pub async fn connect_with(
        &self,
        features: &[&str],
        observer: Option<FrameObserver>,
    ) -> TestClient {
        let mut opts = options("test-socket");
        opts.features = features
            .iter()
            .map(|feature| (*feature).to_owned())
            .collect();
        opts.observer = observer;
        TestClient::connect(Endpoint::Socket(self.endpoint().socket), opts)
            .await
            .expect("connect to the daemon's socket")
    }

    pub async fn connect_admin(
        &self,
        features: &[&str],
        observer: Option<FrameObserver>,
    ) -> TestClient {
        let mut opts = options("test-socket");
        opts.app = None;
        opts.features = features
            .iter()
            .map(|feature| (*feature).to_owned())
            .collect();
        opts.observer = observer;
        TestClient::connect(Endpoint::Socket(self.endpoint().socket), opts)
            .await
            .expect("connect local administrator")
    }

    pub async fn connect_desktop(&self, observer: Option<FrameObserver>) -> TestClient {
        let mut opts = options("test-desktop");
        opts.kind = ClientKind::Desktop;
        opts.app = Some(AppId::MINICODE);
        opts.features = super::duties(ClientKind::Desktop);
        opts.observer = observer;
        TestClient::connect(Endpoint::Socket(self.endpoint().socket), opts)
            .await
            .expect("connect a desktop to the daemon's socket")
    }

    pub async fn connect_as(
        &self,
        kind: ClientKind,
        app: AppId,
        features: Vec<String>,
    ) -> TestClient {
        let mut opts = options("test-ui");
        opts.kind = kind;
        opts.app = Some(app);
        opts.features = features;
        TestClient::connect(Endpoint::Socket(self.endpoint().socket), opts)
            .await
            .expect("connect a client to the daemon's socket")
    }

    pub async fn connect_app(&self, app: AppId) -> TestClient {
        let mut opts = options("test-app");
        opts.kind = ClientKind::Desktop;
        opts.app = Some(app);
        TestClient::connect(Endpoint::Socket(self.endpoint().socket), opts)
            .await
            .expect("connect an app's client to the daemon's socket")
    }

    pub async fn connect_webview(&self, origin: &str) -> Result<TestClient, ConnectError> {
        let ticket = {
            let socket = self.connect().await;
            socket
                .call::<AuthTicket>(AuthTicketParams::default())
                .await
                .expect("mint a ticket")
                .ticket
        };
        TestClient::connect(
            Endpoint::Webview {
                port: self.endpoint().port,
                admission: minicode_client::Admission::Ticket(ticket),
                origin: origin.to_owned(),
            },
            options("test-webview"),
        )
        .await
    }

    pub fn output(&self) -> String {
        let printed =
            std::fs::read_to_string(self.sandbox.root().join("daemon.out")).unwrap_or_default();
        let log = std::fs::read_to_string(self.data("logs/host.log")).unwrap_or_default();
        format!("{printed}--- host.log ---\n{log}")
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            if kill_process(Pid::from_child(&child), Signal::TERM).is_ok()
                && wait_exit(&mut child, DAEMON_WAIT).is_none()
            {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
        let lock = self.data("server/lock");
        if FileLock::is_held(&lock).unwrap_or(false)
            && let Some(pid) = FileLock::holder(&lock).filter(|pid| *pid != std::process::id())
            && let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw)
        {
            let _ = kill_process(pid, Signal::TERM);
            let deadline = Instant::now() + DAEMON_WAIT;
            while FileLock::is_held(&lock).unwrap_or(false) && Instant::now() < deadline {
                std::thread::sleep(POLL);
            }
            if FileLock::is_held(&lock).unwrap_or(false) {
                let _ = kill_process(pid, Signal::KILL);
            }
        }
    }
}

pub fn wait_for_file(path: &Path) {
    wait_for_file_within(path, DAEMON_WAIT);
}

pub fn wait_for_file_within(path: &Path, within: Duration) {
    let deadline = Instant::now() + within;
    while !path.exists() {
        assert!(
            Instant::now() < deadline,
            "{} did not appear within {} s",
            path.display(),
            within.as_secs()
        );
        std::thread::sleep(POLL);
    }
}

pub fn wait_exit(child: &mut Child, limit: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait().expect("check on a child process") {
            return Some(status);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(POLL);
    }
}

fn options(name: &str) -> ClientOptions {
    ClientOptions {
        id: format!("{name}-{}", uuid::Uuid::new_v4()),
        kind: ClientKind::Cli,
        name: name.to_owned(),
        app: Some(AppId::MINICODE),
        device: None,
        version: None,
        stamp: None,
        grant: None,
        features: Vec::new(),
        observer: None,
    }
}

pub struct TestClient {
    client: Client,
    check: SchemaCheck,
}

impl TestClient {
    pub async fn connect(
        endpoint: Endpoint,
        mut opts: ClientOptions,
    ) -> Result<TestClient, ConnectError> {
        let check = SchemaCheck::default();
        let schema = check.observer();
        opts.observer = Some(match opts.observer.take() {
            Some(also) => Arc::new(move |frame| {
                schema(frame);
                also(frame);
            }),
            None => schema,
        });
        let client = Client::connect(endpoint, opts).await?;
        Ok(TestClient { client, check })
    }

    pub fn welcome(&self) -> &Welcome {
        self.client.welcome()
    }

    pub async fn call<M: Method>(&self, params: M::Params) -> Result<M::Result, CallError> {
        let value = self
            .request(RawRequest {
                method: M::NAME.to_owned(),
                params: serde_json::to_value(params).unwrap(),
                command_id: None,
                env: None,
            })
            .await?;
        assert_payload(SchemaRef::MethodResult(M::NAME), &value);
        Ok(serde_json::from_value(value).unwrap())
    }

    pub async fn request(&self, raw: RawRequest) -> Result<Value, CallError> {
        tokio::time::timeout(DAEMON_WAIT, self.client.request(raw))
            .await
            .expect("the daemon answers within the wait")
    }

    pub async fn subscribe<T: Topic>(
        &self,
        params: T::Params,
    ) -> Result<TestSubscription<T>, CallError> {
        self.subscribe_from::<T>(params, None).await
    }

    pub async fn subscribe_from<T: Topic>(
        &self,
        params: T::Params,
        cursor: Option<String>,
    ) -> Result<TestSubscription<T>, CallError> {
        let subscription =
            tokio::time::timeout(DAEMON_WAIT, self.client.subscribe::<T>(params, cursor))
                .await
                .expect("the daemon answers within the wait")?;
        Ok(TestSubscription {
            subscription,
            sent: AtomicU64::new(0),
        })
    }
}

pub struct TestSubscription<T: Topic> {
    subscription: Subscription<T>,
    sent: AtomicU64,
}

impl<T: Topic> TestSubscription<T>
where
    T::Snapshot: Serialize,
    T::Event: Serialize,
{
    pub async fn input(&self, bytes: &[u8], reply: bool) -> Result<(), CallError> {
        let kind = if reply {
            InputKind::Reply
        } else {
            InputKind::Unit(self.sent.load(Ordering::Acquire) + 1)
        };
        self.subscription
            .input(bytes::Bytes::copy_from_slice(bytes), kind)
            .await?;
        if !reply {
            self.sent.fetch_add(1, Ordering::AcqRel);
        }
        Ok(())
    }

    pub async fn unit(&self, bytes: &[u8], seq: u64) -> Result<(), CallError> {
        self.subscription
            .input(bytes::Bytes::copy_from_slice(bytes), InputKind::Unit(seq))
            .await?;
        self.sent.store(seq, Ordering::Release);
        Ok(())
    }

    pub async fn next(&mut self) -> Step<T> {
        self.next_or_quiet()
            .await
            .unwrap_or_else(|| panic!("{} went quiet", T::NAME))
    }

    pub async fn next_or_quiet(&mut self) -> Option<Step<T>> {
        let step = tokio::time::timeout(DAEMON_WAIT, self.subscription.next())
            .await
            .ok()?
            .unwrap_or_else(|| panic!("{} closed", T::NAME))
            .unwrap();
        match &step {
            Step::Snapshot { data, .. } => assert_payload(
                SchemaRef::TopicSnapshot(T::NAME),
                &serde_json::to_value(data).unwrap(),
            ),
            Step::Event { data, .. } => assert_payload(
                SchemaRef::TopicEvent(T::NAME),
                &serde_json::to_value(data).unwrap(),
            ),
            Step::Bytes { .. } | Step::Replay { .. } | Step::End { .. } => {}
        }
        Some(step)
    }
}

impl Drop for TestClient {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.check.assert_clean();
        }
    }
}
