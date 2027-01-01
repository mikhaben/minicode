use super::super::askpass::Askpass;
use super::*;
use minicode_kernel::{Clock, EnvMap, GuardConfig};
use minicode_platform::{process::LoginEnvironment, store::Store};
use minicode_protocol::remote::MachineEventKind;

pub(super) struct Scratch(pub(super) std::path::PathBuf);
impl Scratch {
    pub(super) fn new() -> Self {
        let path = std::path::Path::new("/tmp")
            .join(format!("mc-rh-remote-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
struct NoPayload;
impl PayloadSource for NoPayload {
    fn build_id(&self) -> Result<String, BackendError> {
        Ok("test".into())
    }
    fn order(&self) -> BuildOrder {
        BuildOrder::default()
    }
    fn prepare(
        &self,
        _: &str,
        _: &CancellationToken,
    ) -> Result<super::super::upload::PreparedArchive, BackendError> {
        panic!("no upload allowed")
    }
}

#[tokio::test]
async fn rh_failed_machine_delete_keeps_the_cleanup_fence_and_keeper() {
    let root = Scratch::new();
    let store = Store::open(
        &root.0.join("host.db"),
        &[
            minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: minicode_runtime::backend::SCHEMA,
                migrations: &[],
            },
            minicode_platform::store::ModuleSchema {
                id: "remote",
                schema: super::super::SCHEMA,
                migrations: &[],
            },
        ],
    )
    .unwrap();
    store.write(|tx| {
        tx.execute("INSERT INTO machines VALUES ('m1','box','user@box',NULL,'env','test',1,NULL)", [])?;
        tx.execute_batch("CREATE TRIGGER refuse_delete BEFORE DELETE ON machines BEGIN SELECT RAISE(ABORT,'injected delete failure'); END;")?;
        Ok(())
    }).await.unwrap();
    let runner = SshRunner::new(
        GuardConfig {
            guard_exe: root.0.join("unused-guard"),
            admission: None,
        },
        Arc::new(LoginEnvironment::new(None, true).with_inherited(EnvMap::default())),
        Askpass::new(
            &root.0,
            root.0.join("unused-host"),
            root.0.join("askpass.sock"),
        ),
    );
    let service = RemoteService::new(
        Machines::new(store.clone(), Clock::system()),
        runner,
        Arc::new(NoPayload),
        settings_on(&store),
        Namespace::Prod,
    );
    service.state().closing.insert(
        "m1".into(),
        Closing {
            incarnation: 1,
            finished: CancellationToken::new(),
            failed: Some("unconfirmed tree".into()),
        },
    );
    service.state().parked.insert(
        "m1".into(),
        MachineProblem {
            kind: MachineProblemKind::AuthRefused,
            message: "parked".into(),
        },
    );
    let error = service.remove("m1").await.unwrap_err();
    assert!(error.message.contains("injected delete failure"));
    assert!(service.inner.machines.stored("m1").await.is_ok());
    assert_eq!(
        service.cleanup_refusal("m1").unwrap().reason.as_deref(),
        Some("ssh_cleanup_unconfirmed")
    );
    assert!(matches!(
        service.turn("m1", &CancellationToken::new()),
        Turn::Wait
    ));
    assert!(service.state().parked.contains_key("m1"));
    assert!(service.state().keepers.contains_key("m1"));
    assert!(!service.state().removing.contains("m1"));
    store
        .write(|tx| {
            tx.execute_batch("DROP TRIGGER refuse_delete")?;
            Ok(())
        })
        .await
        .unwrap();
    service.remove("m1").await.unwrap();
    assert!(service.inner.machines.stored("m1").await.is_err());
    assert!(service.cleanup_refusal("m1").is_none());
    assert!(!service.state().parked.contains_key("m1"));
    assert!(!service.state().keepers.contains_key("m1"));
    service.stop().await;
    store.close().await.unwrap();
}

pub(super) async fn service_with(root: &Scratch, disconnected: bool) -> (RemoteService, Store) {
    let store = Store::open(
        &root.0.join("host.db"),
        &[
            minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: minicode_runtime::backend::SCHEMA,
                migrations: &[],
            },
            minicode_platform::store::ModuleSchema {
                id: "remote",
                schema: super::super::SCHEMA,
                migrations: &[],
            },
            minicode_platform::store::ModuleSchema {
                id: "settings",
                schema: minicode_runtime::settings::SCHEMA,
                migrations: &[],
            },
        ],
    )
    .unwrap();
    store
        .write(move |tx| {
            tx.execute(
                "INSERT INTO machines VALUES ('m1','box','user@box',NULL,'env-1','test',1,?1)",
                [disconnected.then_some(5_i64)],
            )?;
            tx.execute(
                "INSERT INTO machines VALUES ('m2','other','user@other',NULL,'env-2','test',2,NULL)",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    (service_on(root, &store), store)
}

fn service_on(root: &Scratch, store: &Store) -> RemoteService {
    let runner = SshRunner::new(
        GuardConfig {
            guard_exe: root.0.join("unused-guard"),
            admission: None,
        },
        Arc::new(LoginEnvironment::new(None, true).with_inherited(EnvMap::default())),
        Askpass::new(
            &root.0,
            root.0.join("unused-host"),
            root.0.join("askpass.sock"),
        ),
    );
    RemoteService::new(
        Machines::new(store.clone(), Clock::system()),
        runner,
        Arc::new(NoPayload),
        settings_on(store),
        Namespace::Prod,
    )
}

fn settings_on(store: &Store) -> SettingsService {
    SettingsService::new(
        store.clone(),
        Clock::system(),
        minicode_runtime::settings::KnownIds {
            harnesses: Default::default(),
        },
    )
}

fn connection(service: &RemoteService, id: &str) -> MachineConnection {
    let value = service.machines().borrow().data.to_value();
    let machines: Vec<Machine> = serde_json::from_value(value).unwrap();
    machines
        .into_iter()
        .find(|machine| machine.id == id)
        .unwrap()
        .connection
}

#[tokio::test]
async fn a_disconnected_machine_never_dials() {
    let root = Scratch::new();
    let (service, store) = service_with(&root, true).await;
    service.load_disconnected().await.unwrap();
    service.publish().await;
    let stop = CancellationToken::new();
    assert!(matches!(service.turn("m2", &stop), Turn::Go(_)));
    service.state().attempts.clear();
    assert!(matches!(service.turn("m1", &stop), Turn::Wait));
    assert_eq!(connection(&service, "m1"), MachineConnection::Disconnected);
    assert_eq!(connection(&service, "m2"), MachineConnection::Offline);
    service.unpark(None).await;
    assert!(matches!(service.turn("m1", &stop), Turn::Wait));
    service.stop().await;

    let restarted = service_on(&root, &store);
    restarted.load_disconnected().await.unwrap();
    assert!(matches!(restarted.turn("m1", &stop), Turn::Wait));
    let Err(refused) = restarted.link_of("env-1").await else {
        panic!("a disconnected machine's environment has a link");
    };
    assert_eq!(refused.reason.as_deref(), Some(ENVIRONMENT_OFFLINE));
    restarted.stop().await;
    store.close().await.unwrap();
}

#[tokio::test]
async fn disconnect_during_a_dial_installs_no_link() {
    let root = Scratch::new();
    let (service, store) = service_with(&root, false).await;
    service.load_disconnected().await.unwrap();
    let stop = CancellationToken::new();
    let Turn::Go(attempt) = service.turn("m1", &stop) else {
        panic!("the keeper of a connectable machine may dial");
    };
    let setup = ActiveSetup {
        job_id: "job".into(),
        machine_id: Some("m1".into()),
        cancel: CancellationToken::new(),
        finished: CancellationToken::new(),
        saving: None,
    };
    let (setup_cancel, setup_finished) = (setup.cancel.clone(), setup.finished.clone());
    service.state().active = Some(setup);

    let disconnecting = tokio::spawn({
        let service = service.clone();
        async move { service.disconnect("m1").await }
    });
    attempt.cancel.cancelled().await;
    setup_cancel.cancelled().await;
    {
        let state = service.state();
        let keeper = service.may_link(&state, "m1", By::Keeper(&attempt.cancel));
        assert_eq!(
            keeper.unwrap_err().reason.as_deref(),
            Some("machine_disconnected")
        );
        let setup = service.may_link(&state, "m1", By::Setup);
        assert_eq!(
            setup.unwrap_err().reason.as_deref(),
            Some("machine_disconnected")
        );
    }
    assert!(!disconnecting.is_finished());
    service.state().attempts.remove("m1");
    attempt.finished.cancel();
    service.state().active = None;
    setup_finished.cancel();
    let machine = disconnecting.await.unwrap().unwrap();
    assert_eq!(machine.connection, MachineConnection::Disconnected);
    assert_eq!(
        machine
            .history
            .iter()
            .map(|event| event.event)
            .collect::<Vec<_>>(),
        [MachineEventKind::Disconnected]
    );
    assert!(service.state().links.is_empty());
    assert!(matches!(service.turn("m1", &stop), Turn::Wait));
    service.stop().await;
    store.close().await.unwrap();
}

#[tokio::test]
async fn connect_clears_a_parked_problem() {
    let root = Scratch::new();
    let (service, store) = service_with(&root, true).await;
    service.load_disconnected().await.unwrap();
    service.state().parked.insert(
        "m1".into(),
        MachineProblem {
            kind: MachineProblemKind::AuthRefused,
            message: "parked".into(),
        },
    );
    service.keep("m1");
    let mut changes = service.link_changes();
    let machine = service.connect("m1").await.unwrap();
    assert_eq!(machine.connection, MachineConnection::Offline);
    assert_eq!(machine.problem, None);
    assert_eq!(
        machine
            .history
            .iter()
            .map(|event| event.event)
            .collect::<Vec<_>>(),
        [MachineEventKind::Connected]
    );
    assert!(service.state().parked.is_empty());
    assert!(service.state().disconnected.is_empty());
    assert!(service.state().keepers.contains_key("m1"));
    changes.borrow_and_update();
    tokio::time::timeout(Duration::from_secs(10), changes.changed())
        .await
        .expect("the connected machine's keeper never dialed")
        .unwrap();
    let stored = service.inner.machines.stored("m1").await.unwrap();
    assert_eq!(stored.disconnected_at, None);
    service.stop().await;
    store.close().await.unwrap();
}

const PAUSED_CHILD: &str = "MINICODE_REMOTE_PAUSED_CHILD";

#[test]
fn a_disconnect_during_a_connect_is_refused_and_the_flags_agree() {
    let Some(root) = std::env::var_os(PAUSED_CHILD) else {
        let root = Scratch::new();
        let (_, module) = module_path!().split_once("::").unwrap();
        let test =
            format!("{module}::a_disconnect_during_a_connect_is_refused_and_the_flags_agree");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([test.as_str(), "--exact"])
            .env_clear()
            .env("HOME", &root.0)
            .env("MINICODE_TEST", "1")
            .env("MINICODE_TEST_ROOT", &root.0)
            .env("MINICODE_TEST_PAUSE", CONNECT_SAVED)
            .env(PAUSED_CHILD, &root.0)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "the paused run failed\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    let root = Scratch(std::path::PathBuf::from(root));
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let (service, store) = service_with(&root, true).await;
            service.load_disconnected().await.unwrap();
            let connecting = tokio::spawn({
                let service = service.clone();
                async move { service.connect("m1").await }
            });
            let pause = root.0.join("pause");
            let reached = pause.join(format!("{CONNECT_SAVED}.reached"));
            while !reached.exists() {
                assert!(
                    !connecting.is_finished(),
                    "the connect ended before its pause"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let during = service.disconnect("m1").await;
            std::fs::write(pause.join(format!("{CONNECT_SAVED}.release")), b"").unwrap();
            let machine = connecting.await.unwrap().unwrap();
            let stored = service.inner.machines.stored("m1").await.unwrap();
            assert_eq!(
                stored.disconnected_at.is_some(),
                service.state().disconnected.contains("m1"),
                "the stored flag and its mirror disagree"
            );
            let refused = during.unwrap_err();
            assert_eq!(
                (refused.code, refused.reason.as_deref()),
                (ErrorCode::Busy, Some("machine_busy"))
            );
            assert_eq!(machine.connection, MachineConnection::Offline);
            let stored = service.inner.machines.stored("m1").await.unwrap();
            assert_eq!(stored.disconnected_at, None);
            assert!(!service.state().disconnected.contains("m1"));
            assert_eq!(stored.history[0].event, MachineEventKind::Connected);
            let disconnected = service.disconnect("m1").await.unwrap();
            assert_eq!(disconnected.connection, MachineConnection::Disconnected);
            assert!(service.state().disconnected.contains("m1"));
            service.stop().await;
            store.close().await.unwrap();
        });
    std::mem::forget(root);
}

fn auth_refused() -> MachineProblem {
    MachineProblem {
        kind: MachineProblemKind::AuthRefused,
        message: "parked".into(),
    }
}

#[tokio::test(start_paused = true)]
async fn retry_ends_a_keepers_wait_and_leaves_a_parked_one_parked() {
    let root = Scratch::new();
    let (service, store) = service_with(&root, false).await;
    service.load_disconnected().await.unwrap();
    service.state().parked.insert("m2".into(), auth_refused());
    let mut changes = service.link_changes();
    changes.borrow_and_update();
    service.keep("m1");
    service.keep("m2");
    changes.changed().await.unwrap();
    let failed = tokio::time::Instant::now();
    service.retry();
    changes.changed().await.unwrap();
    assert!(
        failed.elapsed() < RETRY_FIRST / 2,
        "the keeper waited {:?} before its next attempt",
        failed.elapsed()
    );
    assert!(service.state().parked.contains_key("m2"));
    service.stop().await;
    store.close().await.unwrap();
}

#[tokio::test]
async fn a_held_password_goes_with_disconnect_remove_refusal_and_another_setup() {
    let root = Scratch::new();
    let (service, store) = service_with(&root, false).await;
    service.load_disconnected().await.unwrap();
    let held = |id: &str| service.state().passwords.contains_key(id);
    let password = || Some(Password::new("p:", "pw"));
    let never = CancellationToken::new();

    service.hold("m1", password(), &never);
    assert!(held("m1"));
    service.hold("m1", None, &never);
    assert!(!held("m1"));
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    service.hold("m1", password(), &cancelled);
    assert!(!held("m1"));

    service.hold("m1", password(), &never);
    let timeout = BackendError::new(ErrorCode::Timeout, "slow").with_reason("ssh_timeout");
    let refused = BackendError::new(ErrorCode::Unavailable, "Permission denied (password).")
        .with_reason("ssh_auth_refused");
    service.forget_refused("m1", true, &timeout);
    service.forget_refused("m1", false, &refused);
    assert!(held("m1"));
    service.forget_refused("m1", true, &refused);
    assert!(!held("m1"));

    service.hold("m1", password(), &never);
    let reconnect = service.setup(
        batch_caller(),
        box_target(),
        String::new(),
        Some("m1".into()),
        update::InstallIntent::Reconnect,
    );
    assert!(reconnect.await.is_err());
    assert!(!held("m1"));

    service.hold("m1", password(), &never);
    service.disconnect("m1").await.unwrap();
    assert!(!held("m1"));
    service.hold("m1", password(), &never);
    assert!(
        !held("m1"),
        "a setup finishing after a disconnect held a password"
    );

    service.hold("m2", password(), &never);
    service.remove("m2").await.unwrap();
    assert!(!held("m2"));
    service.stop().await;
    store.close().await.unwrap();
}

#[tokio::test]
async fn a_held_password_shows_nowhere() {
    let root = Scratch::new();
    let (service, store) = service_with(&root, false).await;
    service.load_disconnected().await.unwrap();
    let (secret, never) = ("pw-never-shown", CancellationToken::new());
    service.hold("m1", Some(Password::new("p:", secret)), &never);
    service.publish().await;
    let topic = service.machines().borrow().data.to_value().to_string();
    assert!(topic.contains("\"m1\""), "{topic}");
    assert!(!topic.contains(secret), "{topic}");
    let printed = format!("{:?}", service.state().passwords);
    assert!(
        printed.contains("<redacted>") && !printed.contains(secret),
        "{printed}"
    );
    service.stop().await;
    store.close().await.unwrap();
}

fn call_from(kind: minicode_protocol::ClientKind, features: &[&str]) -> CallContext {
    CallContext {
        client: minicode_runtime::ClientInfo {
            id: minicode_kernel::ClientId("caller".into()),
            kind,
            name: "caller".into(),
            app: Some(minicode_protocol::AppId::MINICODE),
            features: features
                .iter()
                .map(|feature| (*feature).to_owned())
                .collect(),
            connected_at: 0,
            focused_at: None,
            window: None,
            via: minicode_runtime::Via::Webview,
            device: Some("phone".into()),
        },
        connection: 1,
        env: None,
        grant: None,
        command_id: None,
        cancel: CancellationToken::new(),
    }
}

#[test]
fn a_mobile_with_the_prompt_duty_gets_its_own_prompts() {
    use minicode_protocol::ClientKind;
    let phone = call_from(ClientKind::Mobile, &[SSH_PROMPT_FEATURE]);
    assert!(Caller::of(&phone, "job").desktop);
    let bare_phone = call_from(ClientKind::Mobile, &[]);
    assert!(!Caller::of(&bare_phone, "job").desktop);
    let bare_desktop = call_from(ClientKind::Desktop, &[]);
    assert!(!Caller::of(&bare_desktop, "job").desktop);
}

fn batch_caller() -> Caller {
    Caller {
        route: PromptRoute {
            job_id: "job".into(),
            client: minicode_kernel::ClientId("d1".into()),
            connection: 0,
            machine_id: None,
        },
        desktop: false,
        cancel: CancellationToken::new(),
    }
}

fn box_target() -> SshTarget {
    SshTarget {
        target: "user@box".into(),
        port: None,
    }
}

#[test]
fn an_update_is_due_only_in_auto_mode_for_a_strictly_newer_untried_build() {
    let order = |committed_at: Option<i64>| BuildOrder {
        version: Some("0.1.0".into()),
        committed_at,
    };
    let (local, older) = (order(Some(6)), order(Some(5)));
    let auto = MachineUpdateMode::Auto;
    assert!(update_due(auto, &local, &older, false));
    for mode in [
        MachineUpdateMode::default(),
        MachineUpdateMode::Manual,
        MachineUpdateMode::Unknown,
    ] {
        assert!(!update_due(mode, &local, &older, false), "{mode:?}");
    }
    assert!(!update_due(auto, &local, &local, false));
    assert!(!update_due(auto, &older, &local, false));
    assert!(!update_due(auto, &local, &order(None), false));
    assert!(!update_due(auto, &order(None), &older, false));
    assert!(!update_due(auto, &local, &older, true));
}

#[tokio::test]
async fn an_auto_update_s_end_is_remembered_but_busy_and_cancelled_ones_are_not() {
    let root = Scratch::new();
    let (service, store) = service_with(&root, false).await;
    service.load_disconnected().await.unwrap();
    assert_eq!(service.update_mode().await, MachineUpdateMode::Manual);
    service
        .inner
        .settings
        .set(SettingChange::MachinesUpdateMode(MachineUpdateMode::Auto))
        .await
        .unwrap();
    assert_eq!(service.update_mode().await, MachineUpdateMode::Auto);

    let tried = |id: &str, build: &str| {
        service
            .state()
            .updates_tried
            .contains_key(&(id.to_owned(), build.to_owned()))
    };
    let busy = BackendError::new(ErrorCode::Busy, "work runs").with_reason("running_work");
    service.settle_update("m1", "b1", &Ok(Some(busy)));
    let cancelled =
        BackendError::new(ErrorCode::Cancelled, "cancelled").with_reason("ssh_cancelled");
    service.settle_update("m1", "b1", &Err(cancelled));
    assert!(!tried("m1", "b1"));
    let failed =
        BackendError::new(ErrorCode::Unavailable, "rolled back").with_reason("remote_setup_failed");
    service.settle_update("m1", "b1", &Err(failed));
    service.settle_update("m2", "b1", &Ok(None));
    assert!(tried("m1", "b1") && tried("m2", "b1"));
    assert!(
        !tried("m1", "b2"),
        "another build of this daemon is another update"
    );
    assert!(service.state().parked.is_empty());

    let update = service.setup(
        batch_caller(),
        box_target(),
        String::new(),
        Some("m1".into()),
        update::InstallIntent::Update,
    );
    assert!(update.await.is_err());
    assert!(!tried("m1", "b1"));
    assert!(tried("m2", "b1"));
    service.stop().await;
    store.close().await.unwrap();
}

#[tokio::test(start_paused = true)]
async fn rh_attach_wakes_backoff_once_without_bookkeeping_wakes() {
    let (attached, mut seen) = watch::channel(());
    let (changed, _) = watch::channel(());
    let stop = CancellationToken::new();
    seen.borrow_and_update();
    {
        let pause = retry_pause(&stop, &mut seen, RETRY_MAX);
        tokio::pin!(pause);
        assert!(futures::poll!(&mut pause).is_pending());
        changed.send_replace(());
        assert!(futures::poll!(&mut pause).is_pending());
        attached.send_replace(());
        assert_eq!(pause.await, Some(true));
    }
    {
        let pause = retry_pause(&stop, &mut seen, RETRY_MAX);
        tokio::pin!(pause);
        assert!(futures::poll!(&mut pause).is_pending());
        tokio::time::advance(RETRY_MAX).await;
        assert_eq!(pause.await, Some(false));
    }
    stop.cancel();
    assert_eq!(retry_pause(&stop, &mut seen, RETRY_MAX).await, None);
}

#[tokio::test]
async fn a_local_name_belongs_to_the_saved_machine_and_leaves_with_it() {
    let root = Scratch::new();
    let (service, store) = service_with(&root, false).await;
    let machines = &service.inner.machines;
    let known =
        |environment: &'static str| async move { machines.local_host(environment).await.unwrap() };
    assert!(
        !machines
            .learn_local_host("m1", "env-2", "wrong.local")
            .await
            .unwrap()
    );
    assert!(
        !machines
            .learn_local_host("gone", "env-1", "late.local")
            .await
            .unwrap()
    );
    assert_eq!((known("env-1").await, known("env-2").await), (None, None));
    for (id, environment, host) in [
        ("m1", "env-1", "old.local"),
        ("m1", "env-1", "box.local"),
        ("m2", "env-2", "other.local"),
    ] {
        assert!(
            machines
                .learn_local_host(id, environment, host)
                .await
                .unwrap()
        );
    }

    let save = |ssh: &str, environment: &str| {
        machines.save(NewMachine {
            existing: Some("m1".into()),
            name: "renamed".into(),
            ssh: SshTarget {
                target: ssh.into(),
                port: None,
            },
            environment_id: environment.into(),
            target: "aarch64-apple-darwin".into(),
        })
    };
    save("user@box", "env-1").await.unwrap();
    assert_eq!(known("env-1").await.as_deref(), Some("box.local"));
    save("user@moved", "env-1").await.unwrap();
    assert_eq!(known("env-1").await, None);
    assert!(
        machines
            .learn_local_host("m1", "env-1", "box.local")
            .await
            .unwrap()
    );
    save("user@moved", "env-3").await.unwrap();
    assert_eq!((known("env-1").await, known("env-3").await), (None, None));

    service.remove("m2").await.unwrap();
    assert_eq!(known("env-2").await, None);
    assert!(
        !machines
            .learn_local_host("m2", "env-2", "other.local")
            .await
            .unwrap()
    );
    assert_eq!(known("env-2").await, None);
    service.stop().await;
    store.close().await.unwrap();
}

#[tokio::test]
async fn only_a_known_mac_without_a_held_password_is_dialed_locally() {
    let root = Scratch::new();
    let (service, store) = service_with(&root, false).await;
    let machines = &service.inner.machines;
    let mut mac = machines.stored("m1").await.unwrap();
    mac.target = "aarch64-apple-darwin".into();
    assert_eq!(service.local_host(&mac).await, None);
    machines
        .learn_local_host("m1", "env-1", "box.local")
        .await
        .unwrap();
    let host = LocalHost::parse("box.local");
    assert_eq!(service.local_host(&mac).await, host);

    let mut linux = mac.clone();
    linux.target = "x86_64-unknown-linux-musl".into();
    assert_eq!(service.local_host(&linux).await, None);

    service.state().saved_next.insert("m1".into());
    assert_eq!(service.local_host(&mac).await, None);
    assert_eq!(service.local_host(&mac).await, host);

    service
        .state()
        .passwords
        .insert("m1".into(), Password::new("p:", "synthetic"));
    assert_eq!(service.local_host(&mac).await, None);
    assert!(service.state().passwords.contains_key("m1"));

    service.state().passwords.clear();
    machines
        .learn_local_host("m1", "env-1", "box.local; id")
        .await
        .unwrap();
    assert_eq!(service.local_host(&mac).await, None);
    service.stop().await;
    store.close().await.unwrap();
}
