use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use minicode_kernel::build_order::BuildOrder;
use minicode_kernel::error::BackendError;
use minicode_platform::process::LoginEnvironment;
use minicode_platform::store::{ModuleSchema, Store};
use minicode_protocol::remote::{
    MachineConnection, MachineIdParams, MachinesConnect, MachinesDisconnect,
};
use minicode_remote::RemoteModule;
use minicode_remote::askpass::Askpass;
use minicode_remote::ssh::SshRunner;
use minicode_remote::upload::{PayloadSource, PreparedArchive};
use minicode_runtime::Module;
use minicode_runtime::backend::SCHEMA as BACKEND_SCHEMA;
use minicode_testkit::fake::{BRIDGE_HOST_ENV, BRIDGE_LOCAL_ENV, BRIDGE_ROOT_ENV, SSH_CONFIG_ENV};
use minicode_testkit::scenario::{self, LOG_ENV, SCENARIO_ENV};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::gateway::{gateway_desktop, until_connected};
use super::keeper::keeping;
use crate::remote_agents::reached_daemon;
use crate::support::daemon::{Daemon, DaemonOptions};
use crate::support::fake::{Start, starts};
use crate::support::sandbox::Sandbox;
use crate::support::{FAKE, HOST, alive, gone_within, guard, kill};

const PROBE: &str = "MINICODE_KEEPER_LOCAL_PROBE";
const STALLED: &str = "remote.local.stalled";
const DIRECT: &str = "user user\nhostname box\nport 22\nproxyusefdpass no";
const KEY_REFUSED: &str = "{\"expect_args_contain\": [\"Host key verification failed\"]}\n";
const LOGIN_REFUSED: &str = "{\"expect_args_contain\": [\"Permission denied (publickey)\"]}\n";

fn on_mac() -> bool {
    std::env::consts::OS == "macos"
}

fn route(start: &Start) -> &'static str {
    let has = |wanted: &str| start.args.iter().any(|arg| arg.starts_with(wanted));
    if has("-G") {
        "config"
    } else if has("ProxyCommand=") {
        "local"
    } else {
        "saved"
    }
}

fn logged(log: &Path) -> Vec<Start> {
    starts(&scenario::read_log(log).unwrap())
}

fn routes(log: &Path) -> Vec<&'static str> {
    logged(log).iter().map(route).collect()
}

fn expected(on_a_mac: &[&'static str]) -> Vec<&'static str> {
    if on_mac() {
        on_a_mac.to_vec()
    } else {
        vec!["saved"]
    }
}

struct Hub {
    daemon: Daemon,
    log: PathBuf,
    scenario: PathBuf,
}

impl Hub {
    fn new(saved: &Daemon, environment: &str, local: &Daemon, config: &str) -> Hub {
        let sandbox = Arc::new(Sandbox::new());
        let path = |path: &Path| path.to_str().unwrap().to_owned();
        let (ssh, log, scenario) = (
            sandbox.root().join("ssh"),
            sandbox.root().join("ssh.log"),
            sandbox.root().join("ssh.jsonl"),
        );
        std::os::unix::fs::symlink(FAKE, &ssh).unwrap();
        let env = vec![
            ("MINICODE_SSH_BINARY".to_owned(), path(&ssh)),
            (BRIDGE_HOST_ENV.to_owned(), HOST.to_owned()),
            (BRIDGE_ROOT_ENV.to_owned(), path(saved.sandbox().root())),
            (BRIDGE_LOCAL_ENV.to_owned(), path(local.sandbox().root())),
            (SSH_CONFIG_ENV.to_owned(), config.to_owned()),
            (scenario::for_name(LOG_ENV, "ssh"), path(&log)),
            (scenario::for_name(SCENARIO_ENV, "ssh"), path(&scenario)),
            ("MINICODE_TEST_PAUSE".to_owned(), STALLED.to_owned()),
        ];
        let mut daemon = Daemon::in_sandbox(DaemonOptions { env }, sandbox);
        daemon.launch();
        daemon.stop();
        {
            let db = rusqlite::Connection::open(daemon.data("db/host.db")).unwrap();
            db.busy_timeout(Duration::from_secs(5)).unwrap();
            db.execute(SAVED_MACHINE, [environment]).unwrap();
            db.execute(KNOWN_NAME, [environment]).unwrap();
        }
        Hub {
            daemon,
            log,
            scenario,
        }
    }
}

const SAVED_MACHINE: &str = "INSERT INTO machines (id, name, ssh_target, ssh_port, \
    environment_id, target, created_at) \
    VALUES ('m1', 'box', 'user@box', NULL, ?1, 'aarch64-apple-darwin', 1)";

const KNOWN_NAME: &str =
    "INSERT INTO metadata (key, value) VALUES ('remote.localHost.' || ?1, 'box-mac.local')";

async fn environment(daemon: &Daemon) -> String {
    daemon.connect().await.welcome().environment_id.clone()
}

async fn first_connection(config: &str, scenario: Option<&str>, elsewhere: bool) -> Vec<Start> {
    let saved = Daemon::start(DaemonOptions::default());
    let id = environment(&saved).await;
    let other = elsewhere.then(|| Daemon::start(DaemonOptions::default()));
    let mut hub = Hub::new(&saved, &id, other.as_ref().unwrap_or(&saved), config);
    if let Some(scenario) = scenario {
        std::fs::write(&hub.scenario, scenario).unwrap();
    }
    hub.daemon.launch();
    let desktop = gateway_desktop(&hub.daemon).await;
    until_connected(&desktop).await;
    let started = logged(&hub.log);
    let (serving, retired) = started.split_last().unwrap();
    assert!(alive(serving.pid), "the connected machine has no bridge");
    for start in retired {
        assert!(!alive(start.pid), "{} still runs", route(start));
    }
    started
}

#[tokio::test(flavor = "multi_thread")]
async fn a_known_mac_opens_over_the_local_network_with_its_saved_identity() {
    let started = first_connection(DIRECT, None, false).await;
    let order: Vec<&str> = started.iter().map(route).collect();
    assert_eq!(order, expected(&["config", "local"]));
    let args = &started.last().unwrap().args;
    let target = args.iter().position(|arg| arg == "--").unwrap();
    assert_eq!(args[target + 1], "user@box");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_local_key_or_login_falls_back_without_parking_the_machine() {
    for refused in [KEY_REFUSED, LOGIN_REFUSED] {
        let started = first_connection(DIRECT, Some(refused), false).await;
        let order: Vec<&str> = started.iter().map(route).collect();
        assert_eq!(order, expected(&["config", "local", "saved"]), "{refused}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stalled_local_bridge_is_stopped_before_the_saved_address_is_tried() {
    let stalled = format!("{{\"pause\": \"{STALLED}\"}}\n");
    let started = first_connection(DIRECT, Some(&stalled), false).await;
    let order: Vec<&str> = started.iter().map(route).collect();
    assert_eq!(order, expected(&["config", "local", "saved"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn another_environment_on_the_local_network_is_closed_before_the_saved_address_is_tried() {
    let started = first_connection(DIRECT, None, true).await;
    let order: Vec<&str> = started.iter().map(route).collect();
    assert_eq!(order, expected(&["config", "local", "saved"]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_configured_proxy_keeps_the_saved_route() {
    for proxy in ["proxyjump bastion", "proxycommand nc -X connect %h %p"] {
        let started = first_connection(&format!("{DIRECT}\n{proxy}"), None, false).await;
        let order: Vec<&str> = started.iter().map(route).collect();
        assert_eq!(order, expected(&["config", "saved"]), "{proxy}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_local_bridge_recovers_by_the_saved_address_and_a_restart_prefers_local_again() {
    if !on_mac() {
        return;
    }
    let remote = Daemon::start(DaemonOptions::default());
    let id = environment(&remote).await;
    let mut hub = Hub::new(&remote, &id, &remote, DIRECT);
    hub.daemon.launch();
    let desktop = gateway_desktop(&hub.daemon).await;
    until_connected(&desktop).await;
    assert_eq!(routes(&hub.log), ["config", "local"]);

    let mut changes = desktop
        .subscribe::<minicode_protocol::remote::MachinesTopic>(
            minicode_protocol::backend::NoParams {},
        )
        .await
        .unwrap();
    std::fs::write(&hub.scenario, KEY_REFUSED).unwrap();
    let local = logged(&hub.log)[1].pid;
    kill(&[local]);
    for wanted in [MachineConnection::Offline, MachineConnection::Connected] {
        loop {
            let (minicode_client::Step::Snapshot { data, .. }
            | minicode_client::Step::Event { data, .. }) = changes.next().await
            else {
                panic!("the machines topic sent something else than its list");
            };
            if data[0].connection == wanted {
                break;
            }
        }
    }
    assert!(!alive(local));
    assert_eq!(routes(&hub.log), ["config", "local", "saved"]);

    drop(changes);
    drop(desktop);
    hub.daemon.stop();
    std::fs::remove_file(&hub.scenario).unwrap();
    hub.daemon.restart();
    let desktop = gateway_desktop(&hub.daemon).await;
    until_connected(&desktop).await;
    assert_eq!(
        routes(&hub.log),
        ["config", "local", "saved", "config", "local"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disconnect_during_the_local_dial_starts_no_saved_dial() {
    if !on_mac() {
        return;
    }
    let remote = Daemon::start(DaemonOptions::default());
    let id = environment(&remote).await;
    let mut hub = Hub::new(&remote, &id, &remote, DIRECT);
    std::fs::write(&hub.scenario, format!("{{\"pause\": \"{STALLED}\"}}\n")).unwrap();
    hub.daemon.launch();
    let desktop = gateway_desktop(&hub.daemon).await;
    reached_daemon(&hub.daemon, STALLED).await;
    let machine = || MachineIdParams {
        id: "m1".to_owned(),
    };
    let disconnected = desktop.call::<MachinesDisconnect>(machine()).await.unwrap();
    assert_eq!(disconnected.connection, MachineConnection::Disconnected);
    assert_eq!(routes(&hub.log), ["config", "local"]);
    assert!(!alive(logged(&hub.log)[1].pid));

    std::fs::remove_file(&hub.scenario).unwrap();
    desktop.call::<MachinesConnect>(machine()).await.unwrap();
    until_connected(&desktop).await;
    assert_eq!(routes(&hub.log), ["config", "local", "config", "local"]);
}

struct Weighing {
    log: PathBuf,
    at: Mutex<Vec<Vec<&'static str>>>,
    weighed: watch::Sender<()>,
}

impl PayloadSource for Weighing {
    fn build_id(&self) -> Result<String, BackendError> {
        Ok("test-build".to_owned())
    }

    fn order(&self) -> BuildOrder {
        self.at.lock().unwrap().push(routes(&self.log));
        self.weighed.send_replace(());
        BuildOrder::default()
    }

    fn prepare(
        &self,
        target: &str,
        _: &CancellationToken,
    ) -> Result<PreparedArchive, BackendError> {
        panic!("a keeper prepared a payload for {target}")
    }
}

async fn weighing_case() {
    let root = minicode_kernel::testing::test_root().unwrap();
    let data = root.join("data");
    minicode_platform::fs::ensure_private_dir(&data).unwrap();
    let schema = |id, schema| ModuleSchema {
        id,
        schema,
        migrations: &[],
    };
    let store = Store::open(
        &root.join("host.db"),
        &[
            schema("backend", BACKEND_SCHEMA),
            schema("remote", <RemoteModule as Module>::SCHEMA),
        ],
    )
    .unwrap();
    let environment = std::env::var(PROBE).unwrap();
    store
        .write(move |tx| {
            tx.execute(SAVED_MACHINE, [&environment])?;
            tx.execute(KNOWN_NAME, [&environment])?;
            Ok(())
        })
        .await
        .unwrap();
    let runner = SshRunner::new(
        guard(),
        Arc::new(
            LoginEnvironment::new(None, true)
                .with_inherited(minicode_kernel::EnvMap(std::env::vars_os().collect())),
        ),
        Askpass::new(&data, PathBuf::from(HOST), root.join("askpass.sock")),
    );
    let log = root.join("ssh.log");
    let payload = Arc::new(Weighing {
        log: log.clone(),
        at: Mutex::default(),
        weighed: watch::Sender::new(()),
    });
    let mut weighed = payload.weighed.subscribe();
    let (service, workers) = keeping(store, &data, runner, payload.clone()).await;
    let mut machines = service.machines();
    machines
        .wait_for(|item| item.data.to_value()[0]["connection"] == "connected")
        .await
        .unwrap();
    assert_eq!(routes(&log), ["config", "local"]);
    let local = logged(&log)[1].pid;
    kill(&[local]);
    assert!(gone_within(local, Duration::from_secs(10)));
    weighed.changed().await.unwrap();
    assert_eq!(
        payload.at.lock().unwrap().first().unwrap(),
        &["config", "local", "saved"]
    );
    workers.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_saved_connection_decides_an_automatic_update() {
    if !on_mac() {
        return;
    }
    if std::env::var_os(PROBE).is_some() {
        weighing_case().await;
        return;
    }
    let remote = Daemon::start(DaemonOptions::default());
    let id = environment(&remote).await;
    let sandbox = Sandbox::new();
    let root = sandbox.root();
    std::os::unix::fs::symlink(FAKE, root.join("ssh")).unwrap();
    let (_, module) = module_path!().split_once("::").unwrap();
    let output = sandbox
        .command(std::env::current_exe().unwrap())
        .args([
            &format!("{module}::only_a_saved_connection_decides_an_automatic_update"),
            "--exact",
            "--test-threads=1",
        ])
        .env(PROBE, &id)
        .env("MINICODE_SSH_BINARY", root.join("ssh"))
        .env(BRIDGE_HOST_ENV, HOST)
        .env(BRIDGE_ROOT_ENV, remote.sandbox().root())
        .env(BRIDGE_LOCAL_ENV, remote.sandbox().root())
        .env(SSH_CONFIG_ENV, DIRECT)
        .env(scenario::for_name(LOG_ENV, "ssh"), root.join("ssh.log"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "the update case failed in its process\n{stdout}\n{stderr}"
    );
}
