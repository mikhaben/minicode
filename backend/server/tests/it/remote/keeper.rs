use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use minicode_kernel::build_order::BuildOrder;
use minicode_kernel::error::BackendError;
use minicode_kernel::{Clock, ManualClock};
use minicode_platform::process::LoginEnvironment;
use minicode_platform::store::Store;
use minicode_protocol::Namespace;
use minicode_remote::RemoteModule;
use minicode_remote::askpass::Askpass;
use minicode_remote::machines::Machines;
use minicode_remote::setup::RemoteService;
use minicode_remote::ssh::SshRunner;
use minicode_remote::upload::{PayloadSource, PreparedArchive};
use minicode_runtime::backend::SCHEMA as BACKEND_SCHEMA;
use minicode_runtime::backend::blobs::Blobs;
use minicode_runtime::settings::{KnownIds, SettingsService};
use minicode_runtime::{
    ClientRequests, Clients, DesktopPresence, Module, ModuleContext, ModuleWorkers, Registry,
    Running, WorkFence, start_modules,
};
use minicode_testkit::scenario::{self, LOG_ENV, SCENARIO_ENV};
use tokio_util::sync::CancellationToken;

use crate::support::sandbox::Sandbox;
use crate::support::{FAKE, HOST};

const PROBE: &str = "MINICODE_KEEPER_PROBE";

const LOGIN_READ_STALE_MS: i64 = 10_000;

struct NoPayload;

impl PayloadSource for NoPayload {
    fn build_id(&self) -> Result<String, BackendError> {
        Ok("test-build".to_owned())
    }

    fn order(&self) -> BuildOrder {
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

fn root() -> PathBuf {
    PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap())
}

fn ssh_starts(log: &Path) -> usize {
    scenario::read_log(log)
        .map(|records| crate::support::fake::starts(&records).len())
        .unwrap_or(0)
}

pub(super) async fn keeping(
    store: Store,
    data: &Path,
    runner: SshRunner,
    payload: Arc<dyn PayloadSource>,
) -> (RemoteService, ModuleWorkers) {
    let clock = Clock::system();
    let service = RemoteService::new(
        Machines::new(store.clone(), clock.clone()),
        runner,
        payload,
        SettingsService::new(
            store.clone(),
            clock.clone(),
            KnownIds {
                harnesses: Default::default(),
            },
        ),
        Namespace::Prod,
    );
    let module = RemoteModule::new(service.clone());
    let clients = Clients::new();
    let mut registry = Registry::new();
    Arc::clone(&module).bind(&mut registry);
    let jobs = registry.take_jobs();
    let ctx = ModuleContext {
        store: store.clone(),
        fence: WorkFence::open(store.clone()).await.unwrap(),
        clock: clock.clone(),
        data_dir: data.to_owned(),
        namespace: Namespace::Prod,
        desktops: DesktopPresence::watch(&clients),
        requests: ClientRequests::new(clients.clone(), clock.clone()),
        blobs: Blobs::new(store, data, clock),
    };
    let modules: Vec<Arc<dyn Running>> = vec![module];
    let workers = start_modules(modules, jobs, ctx, clients.on_attach())
        .await
        .unwrap();
    (service, workers)
}

async fn keeper_case() {
    let root = root();
    let data = root.join("data");
    minicode_platform::fs::ensure_private_dir(&data).unwrap();
    let store = Store::open(
        &root.join("host.db"),
        &[
            minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: BACKEND_SCHEMA,
                migrations: &[],
            },
            minicode_platform::store::ModuleSchema {
                id: "remote",
                schema: <RemoteModule as Module>::SCHEMA,
                migrations: &[],
            },
        ],
    )
    .unwrap();
    store
        .write(|tx| {
            tx.execute(
                "INSERT INTO machines (id, name, ssh_target, ssh_port, environment_id, target, \
                 created_at) VALUES ('m1', 'box', 'user@box', NULL, 'env-box', \
                 'aarch64-apple-darwin', 1)",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let socket = root.join("login.sock");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let manual = ManualClock::new(1_000_000);
    let login_clock = manual.clock();
    tokio::spawn(async move {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
        while let Ok((stream, _)) = listener.accept().await {
            let mut stream = tokio::io::BufReader::new(stream);
            let mut line = String::new();
            let _ = stream.read_line(&mut line).await;
            manual.set_ms(manual.clock().now_ms() + LOGIN_READ_STALE_MS);
            let _ = stream.into_inner().write_all(b"x").await;
        }
    });
    let ssh_log = root.join("ssh.log");
    let count = root.join("login-count");
    let mut env = minicode_kernel::EnvMap(std::env::vars_os().collect());
    for (key, value) in [
        ("MINICODE_FAKE_LOGIN_SOCKET".to_owned(), socket.clone()),
        ("MINICODE_FAKE_LOGIN_COUNT".to_owned(), count.clone()),
        (
            scenario::for_name(SCENARIO_ENV, "ssh"),
            root.join("ssh.jsonl"),
        ),
        (scenario::for_name(LOG_ENV, "ssh"), ssh_log.clone()),
    ] {
        env.0.insert(key.into(), value.into_os_string());
    }
    let login = LoginEnvironment::with_clock(Some(root.join("login-shell")), true, login_clock)
        .with_inherited(env);
    let guard = crate::support::guard();
    let runner = SshRunner::new(
        guard,
        Arc::new(login),
        Askpass::new(&data, PathBuf::from(HOST), root.join("askpass.sock")),
    );
    let (_, workers) = keeping(store, &data, runner, Arc::new(NoPayload)).await;
    let deadline = Instant::now() + Duration::from_secs(20);
    while ssh_starts(&ssh_log) < 3 {
        assert!(
            Instant::now() < deadline,
            "the keeper never tried three times"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    workers.stop().await;
    let reads: u32 = std::fs::read_to_string(&count)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(
        reads,
        1,
        "login-shell reads over {} attempts",
        ssh_starts(&ssh_log)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_keeper_reads_the_login_shell_once_across_attempts() {
    if std::env::var_os(PROBE).is_some() {
        keeper_case().await;
        return;
    }
    let sandbox = Sandbox::new();
    let root = sandbox.root();
    std::os::unix::fs::symlink(FAKE, root.join("ssh")).unwrap();
    std::os::unix::fs::symlink(FAKE, root.join("login-shell")).unwrap();
    std::fs::write(root.join("ssh.jsonl"), "{\"exit\": 255}\n").unwrap();
    let (_, module) = module_path!().split_once("::").unwrap();
    let output = sandbox
        .command(std::env::current_exe().unwrap())
        .args([
            &format!("{module}::a_keeper_reads_the_login_shell_once_across_attempts"),
            "--exact",
            "--test-threads=1",
        ])
        .env(PROBE, "1")
        .env("MINICODE_SSH_BINARY", root.join("ssh"))
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "the keeper case failed in its process\n{stdout}\n{stderr}"
    );
}

async fn item_of(raw: &mut crate::transport::Raw, id: u64) -> serde_json::Value {
    use minicode_protocol::ServerFrame;
    loop {
        match raw.frame().await {
            ServerFrame::Snap { id: of, data, .. } | ServerFrame::Evt { id: of, data, .. }
                if of == id =>
            {
                return data;
            }
            ServerFrame::End { id: of, error, .. } if of == id => {
                panic!("subscription {id} ended: {error:?}")
            }
            _ => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn accounts_and_settings_round_trip_through_a_bridge() {
    use minicode_protocol::accounts::{AccountProvider, AccountsTopic, AccountsTopicParams};
    use minicode_protocol::settings::{
        SettingKey, SettingsSet, SettingsSetParams, SettingsTopic, SettingsTopicParams,
    };
    use minicode_protocol::{ClientFrame, GATEWAY_STREAM, ServerFrame};
    use minicode_testkit::fake::{BRIDGE_HOST_ENV, BRIDGE_ROOT_ENV};
    use serde_json::json;

    use crate::support::daemon::{Daemon, DaemonOptions};
    use crate::transport::{Raw, hello, req, sub};

    let tools = Sandbox::new();
    let path = |path: &Path| path.to_str().unwrap().to_owned();
    let (security, ssh) = (tools.root().join("security"), tools.root().join("ssh"));
    for link in [&security, &ssh] {
        std::os::unix::fs::symlink(FAKE, link).unwrap();
    }
    let absent = tools.root().join("security.jsonl");
    std::fs::write(&absent, "{\"exit\": 44}\n").unwrap();
    let keychain = vec![
        ("MINICODE_SECURITY_BINARY".to_owned(), path(&security)),
        (scenario::for_name(SCENARIO_ENV, "security"), path(&absent)),
    ];
    let remote = Daemon::start(DaemonOptions {
        env: keychain.clone(),
    });
    let direct = remote.connect().await;
    let remote_env = direct.welcome().environment_id.clone();
    direct
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::SessionsFollowUpBehavior,
            value: json!("queue"),
        })
        .await
        .unwrap();

    let mut env = keychain;
    env.extend([
        ("MINICODE_SSH_BINARY".to_owned(), path(&ssh)),
        (BRIDGE_HOST_ENV.to_owned(), HOST.to_owned()),
        (BRIDGE_ROOT_ENV.to_owned(), path(remote.sandbox().root())),
        (
            "MINICODE_LOG".to_owned(),
            "minicode_remote=debug".to_owned(),
        ),
    ]);
    let mut local = Daemon::start(DaemonOptions { env });
    local.stop();
    {
        let db = rusqlite::Connection::open(local.data("db/host.db")).unwrap();
        db.busy_timeout(Duration::from_secs(5)).unwrap();
        db.execute(
            "INSERT INTO machines (id, name, ssh_target, ssh_port, environment_id, target, \
             created_at) VALUES ('m1', 'box', 'user@box', NULL, ?1, 'aarch64-apple-darwin', 1)",
            [&remote_env],
        )
        .unwrap();
    }
    local.restart();

    let stream = tokio::net::UnixStream::connect(local.endpoint().socket)
        .await
        .unwrap();
    let mut raw = Raw::over(Box::new(stream)).await;
    let ClientFrame::Hello(mut greeting) = hello("round-trip") else {
        panic!("hello");
    };
    greeting.features = vec![GATEWAY_STREAM.to_owned()];
    raw.send(&ClientFrame::Hello(greeting)).await;
    let ServerFrame::Welcome(welcome) = raw.frame().await else {
        panic!("expected welcome");
    };
    let ingress = welcome.connection_id.unwrap();
    raw.send(&sub(1, "machines", json!({}), None)).await;
    while item_of(&mut raw, 1).await[0]["connection"] != "connected" {}

    let there = |frame: ClientFrame| match frame {
        ClientFrame::Req {
            id,
            method,
            params,
            command_id,
            ..
        } => ClientFrame::Req {
            id,
            method,
            params,
            command_id,
            env: Some(remote_env.clone()),
            have: None,
        },
        ClientFrame::Sub {
            id, topic, params, ..
        } => ClientFrame::Sub {
            id,
            topic,
            params,
            cursor: None,
            env: Some(remote_env.clone()),
            have: None,
        },
        other => other,
    };
    let follow_up = json!({"keys": ["sessions.followUpBehavior"]});
    raw.send(&there(req(2, "settings.get", follow_up.clone(), None)))
        .await;
    assert_eq!(raw.res(2).await.0.unwrap()["values"][0]["value"], "queue");
    raw.send(&req(3, "settings.get", follow_up, None)).await;
    assert_eq!(raw.res(3).await.0.unwrap()["values"][0]["value"], "steer");

    let claude = AccountsTopicParams {
        provider: AccountProvider::Claude,
    };
    let snapshot = |step: minicode_client::Step<AccountsTopic>| match step {
        minicode_client::Step::Snapshot { data, .. } => serde_json::to_value(data).unwrap(),
        _ => panic!("expected the accounts snapshot"),
    };
    let remote_accounts = snapshot(
        direct
            .subscribe::<AccountsTopic>(claude.clone())
            .await
            .unwrap()
            .next()
            .await,
    );
    let local_direct = local.connect().await;
    let local_accounts = snapshot(
        local_direct
            .subscribe::<AccountsTopic>(claude)
            .await
            .unwrap()
            .next()
            .await,
    );
    assert_ne!(remote_accounts, local_accounts);
    raw.send(&there(sub(
        4,
        "accounts",
        json!({"provider": "claude"}),
        None,
    )))
    .await;
    assert_eq!(item_of(&mut raw, 4).await, remote_accounts);

    raw.send(&there(sub(5, "settings", json!({}), None))).await;
    let before = item_of(&mut raw, 5).await;
    raw.send(&there(req(
        6,
        "settings.set",
        json!({"key": "agents.disableBuiltinSubagents", "value": true}),
        None,
    )))
    .await;
    let (saved, frames) = raw.res(6).await;
    saved.unwrap();
    let changed = match frames.into_iter().find_map(|frame| match frame {
        ServerFrame::Evt { id: 5, data, .. } => Some(data),
        _ => None,
    }) {
        Some(data) => data,
        None => item_of(&mut raw, 5).await,
    };
    let state = |step: minicode_client::Step<SettingsTopic>| match step {
        minicode_client::Step::Snapshot { data, .. } => serde_json::to_value(data).unwrap(),
        _ => panic!("expected the settings snapshot"),
    };
    let remote_settings = state(
        direct
            .subscribe::<SettingsTopic>(SettingsTopicParams::default())
            .await
            .unwrap()
            .next()
            .await,
    );
    assert_eq!(changed, remote_settings);
    assert_ne!(changed["revision"], before["revision"]);
    assert_eq!(subagents_off(&direct).await, true);
    assert_eq!(subagents_off(&local_direct).await, false);

    use crate::support::logs::wait_in_folder;
    let forwarded = wait_in_folder(&local.data("logs"), "remote.forwarded", |record| {
        record["method"] == "settings.set"
    });
    assert_eq!(forwarded["connection_id"], ingress.as_str());
    assert_eq!(forwarded["request_id"], 6);
    assert_eq!(forwarded["env"], remote_env.as_str());
    let link = wait_in_folder(&local.data("logs"), "remote.link.opened", |record| {
        record["link_id"] == forwarded["link_id"]
    });
    let upstream = link["upstream_connection_id"].as_str().unwrap().to_owned();
    let committed = wait_in_folder(&remote.data("logs"), "settings.committed", |record| {
        record["key"] == "agents.disableBuiltinSubagents"
    });
    assert_eq!(committed["connection_id"], upstream.as_str());
    assert_eq!(committed["request_id"], forwarded["upstream_id"]);
    assert_eq!(committed["boot_id"], link["upstream_boot_id"]);
}

async fn subagents_off(client: &crate::support::daemon::TestClient) -> serde_json::Value {
    use minicode_protocol::settings::{SettingKey, SettingsGet, SettingsGetParams};
    let got = client
        .call::<SettingsGet>(SettingsGetParams {
            keys: vec![SettingKey::AgentsDisableBuiltinSubagents],
        })
        .await
        .unwrap();
    serde_json::to_value(got).unwrap()["values"][0]["value"].clone()
}
