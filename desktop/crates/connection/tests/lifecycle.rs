use std::path::PathBuf;

use minicode_connection::fake_service::{
    Build, FakeService, NEWER, OLDER, OTHER_GENERATION, Service, UNREADABLE_IDENTITY, app_bundle,
};
use minicode_connection::link::{ConnectInfo, ConnectInfoSource, InfoError, RefusalReason};
use minicode_connection::local::{LocalAction, LocalFailure, LocalHost, LocalPolicy, LocalPorts};
use minicode_connection::payload::Env;
use minicode_desktop_service::{LifecyclePaths, Namespace, Order, Reason, State, UpdateOutcome};
use tempfile::TempDir;

const TWIN: Build = Build {
    id: "twin-build",
    version: "0.1.1",
    committed_at: 1,
    protocol: 1,
};

const UNORDERED_NEXT: Build = Build {
    id: "unordered-next-build",
    version: "0.3.0",
    committed_at: 0,
    protocol: 1,
};

struct Machine {
    root: TempDir,
    fake: FakeService,
    runtime: tokio::runtime::Runtime,
}

impl Machine {
    fn new(service: Service, installed: Build) -> Self {
        let root = tempfile::tempdir().expect("a temp root");
        let fake = FakeService::default();
        fake.shared(root.path(), service, installed);
        Self {
            root,
            fake,
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .expect("a runtime"),
        }
    }

    fn data(&self) -> PathBuf {
        self.root.path().join("data")
    }

    fn app(&self, name: &str, bundle: Build, policy: LocalPolicy) -> LocalHost {
        let base = self.root.path().join(name);
        let exe = app_bundle(&base, name, "app", bundle);
        let ports = LocalPorts::bundled(
            LifecyclePaths::new(
                Namespace::Prod,
                self.data(),
                self.root.path().join("intent/host-intent.json"),
            ),
            &exe,
            name,
            &Env {
                host_bin: None,
                appdir: None,
                root: base.clone(),
            },
            self.fake.source(),
        );
        LocalHost::new(ports, policy, self.runtime.handle().clone())
    }

    fn connect(&self, app: &LocalHost) -> Result<ConnectInfo, InfoError> {
        self.runtime.block_on(app.connect_info())
    }

    fn act(
        &self,
        app: &LocalHost,
        action: LocalAction,
    ) -> Result<Option<UpdateOutcome>, LocalFailure> {
        self.runtime.block_on(app.act(action))
    }

    fn status(&self, app: &LocalHost) -> minicode_desktop_service::ServiceStatus {
        self.runtime
            .block_on(app.inspect(true))
            .expect("the status reads")
    }

    fn install_attempts(&self) -> usize {
        self.fake
            .calls()
            .iter()
            .filter(|call| call.starts_with("service install"))
            .count()
    }

    #[cfg(target_os = "macos")]
    fn signed(&self, app: &str, installed: &str, bundled: &str) {
        let current = self.data().join("current");
        std::fs::create_dir_all(current.join("darwin-arm64")).expect("the current folder");
        std::fs::write(current.join("darwin-arm64/Info.plist"), "").expect("a bundle marker");
        std::fs::write(current.join("identity"), installed).expect("the installed identity");
        let payload = self.root.path().join(format!(
            "{app}/Applications/{app}.app/Contents/Resources/host-payload"
        ));
        std::fs::write(payload.join("identity"), bundled).expect("the bundled identity");
    }

    fn installs(&self) -> usize {
        self.fake
            .calls()
            .iter()
            .filter(|call| call.starts_with("installed from"))
            .count()
    }
}

#[track_caller]
fn refused(answer: Result<ConnectInfo, InfoError>, reason: RefusalReason) -> String {
    match answer {
        Err(InfoError::Refused(refusal)) if refusal.reason == reason => refusal.message,
        other => panic!("expected a {reason:?} refusal, got {other:?}"),
    }
}

#[test]
fn two_apps_share_one_daemon_and_the_second_changes_nothing() {
    let machine = Machine::new(Service::Absent, OLDER);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    let minibot = machine.app("Mini", NEWER, LocalPolicy::ProbeFirst);
    machine
        .connect(&minicode)
        .expect("Minicode installs and connects");
    let mutated = machine.fake.mutations();
    assert_eq!(mutated, ["service install --replace-other-generation"]);
    machine.connect(&minibot).expect("MiniBot attaches");
    assert_eq!(
        machine.fake.mutations(),
        mutated,
        "{:?}",
        machine.fake.calls()
    );
    assert_eq!(machine.fake.serving().as_deref(), Some(NEWER.id));
}

#[test]
fn minibot_never_installs_or_starts_an_absent_service() {
    let machine = Machine::new(Service::Absent, OLDER);
    let minibot = machine.app("Mini", NEWER, LocalPolicy::ProbeFirst);
    let message = refused(machine.connect(&minibot), RefusalReason::NotInstalled);
    assert_eq!(message, "Choose Install and Start to use this Mac.");
    assert!(
        machine.fake.mutations().is_empty(),
        "{:?}",
        machine.fake.calls()
    );
}

#[test]
fn minicode_starts_a_stopped_service_on_connect_without_lifting_a_stop() {
    let machine = Machine::new(Service::Stopped, NEWER);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    machine
        .connect(&minicode)
        .expect("connect starts the service");
    assert_eq!(machine.fake.mutations(), ["service start"]);
}

#[test]
fn an_older_app_never_downgrades_the_installed_build() {
    let machine = Machine::new(Service::Running, NEWER);
    let older = machine.app("Minicode", OLDER, LocalPolicy::InstallOnConnect);
    machine
        .connect(&older)
        .expect("an older app of the same protocol connects");
    assert!(
        machine.fake.mutations().is_empty(),
        "{:?}",
        machine.fake.calls()
    );
    let confirmed = machine
        .act(&older, LocalAction::Update { force: true })
        .expect_err("even a confirmed update cannot downgrade");
    assert_eq!(confirmed.reason, "older_build");
    assert_eq!(machine.fake.serving().as_deref(), Some(NEWER.id));
}

#[test]
fn a_stop_holds_against_the_other_apps_launch_until_a_start() {
    let machine = Machine::new(Service::Running, OLDER);
    let minibot = machine.app("Mini", NEWER, LocalPolicy::ProbeFirst);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    machine.act(&minibot, LocalAction::Stop).expect("Stop");
    assert!(machine.fake.stop_requested());
    refused(machine.connect(&minicode), RefusalReason::Stopped);
    refused(machine.connect(&minibot), RefusalReason::Stopped);
    assert_eq!(
        machine.fake.mutations(),
        ["service stop"],
        "a connect on a held stop attempts no install or start"
    );
    let automatic = machine.act(&minicode, LocalAction::Update { force: false });
    assert!(
        matches!(&automatic, Err(failure) if failure.reason == "stopped"),
        "{automatic:?}"
    );
    assert_eq!(machine.installs(), 0, "{:?}", machine.fake.calls());
    assert_eq!(machine.fake.serving(), None);
    machine.act(&minicode, LocalAction::Start).expect("Start");
    assert!(!machine.fake.stop_requested());
    machine
        .connect(&minibot)
        .expect("a started service connects");
}

#[test]
fn an_idle_daemon_of_another_generation_is_replaced_on_connect() {
    let machine = Machine::new(Service::Running, OTHER_GENERATION);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    machine
        .connect(&minicode)
        .expect("the idle daemon is replaced");
    assert_eq!(
        machine.fake.mutations(),
        ["service install --replace-other-generation"]
    );
    assert_eq!(machine.fake.serving().as_deref(), Some(NEWER.id));
}

#[test]
fn a_busy_daemon_of_another_generation_waits_for_the_users_update() {
    let machine = Machine::new(Service::Running, OTHER_GENERATION);
    machine.fake.working(3);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    refused(machine.connect(&minicode), RefusalReason::ProtocolMismatch);
    assert_eq!(
        machine.fake.serving().as_deref(),
        Some(OTHER_GENERATION.id),
        "running work is not interrupted without confirmation"
    );
    let updated = machine.act(&minicode, LocalAction::Update { force: true });
    assert_eq!(updated, Ok(Some(UpdateOutcome::Installed)));
    assert_eq!(machine.fake.serving().as_deref(), Some(NEWER.id));
}

#[test]
fn a_newer_build_waits_for_running_work_and_reads_as_update_ready() {
    let machine = Machine::new(Service::Running, OLDER);
    machine.fake.working(2);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    machine
        .connect(&minicode)
        .expect("connect keeps the busy daemon");
    assert_eq!(machine.fake.serving().as_deref(), Some(OLDER.id));
    assert!(machine.status(&minicode).update_ready());
    let waiting = machine.act(&minicode, LocalAction::Update { force: false });
    assert_eq!(waiting, Ok(Some(UpdateOutcome::WaitingForWork)));
    machine.fake.working(0);
    let installed = machine.act(&minicode, LocalAction::Update { force: false });
    assert_eq!(installed, Ok(Some(UpdateOutcome::Installed)));
    assert_eq!(machine.fake.serving().as_deref(), Some(NEWER.id));
}

#[test]
fn a_build_that_failed_to_install_is_not_retried_by_connect() {
    let machine = Machine::new(Service::Running, OLDER);
    machine.fake.fails_to_boot(NEWER);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    machine
        .connect(&minicode)
        .expect("the previous build still serves");
    machine.connect(&minicode).expect("and still serves");
    assert_eq!(machine.installs(), 1, "{:?}", machine.fake.calls());
    let status = machine.status(&minicode);
    assert_eq!(
        status.update_failed().map(|last| last.build_id.as_str()),
        Some(NEWER.id)
    );
}

#[test]
fn an_unordered_build_installs_only_when_confirmed() {
    let machine = Machine::new(Service::Running, OLDER);
    let minicode = machine.app("Minicode", TWIN, LocalPolicy::InstallOnConnect);
    machine
        .connect(&minicode)
        .expect("connect keeps the installed build");
    assert_eq!(machine.status(&minicode).order(), Some(Order::Unordered));
    let automatic = machine.act(&minicode, LocalAction::Update { force: false });
    assert_eq!(
        automatic,
        Ok(Some(UpdateOutcome::NeedsConfirmation(Reason::Unordered)))
    );
    assert_eq!(machine.installs(), 0);
    machine
        .act(&minicode, LocalAction::Update { force: true })
        .expect("a confirmed update");
    assert_eq!(
        machine.fake.mutations().last().map(String::as_str),
        Some(
            "service install --interrupt-work --replace-other-generation --allow-unordered --clear-stop"
        )
    );
    assert_eq!(machine.fake.serving().as_deref(), Some(TWIN.id));
}

#[test]
fn a_damaged_install_is_refused_on_connect_and_repaired_by_start() {
    let machine = Machine::new(Service::Damaged, OLDER);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    let message = refused(machine.connect(&minicode), RefusalReason::NotInstalled);
    assert!(message.contains("has no runtime folder"), "{message}");
    assert!(
        machine.fake.mutations().is_empty(),
        "{:?}",
        machine.fake.calls()
    );
    machine
        .act(&minicode, LocalAction::Start)
        .expect("Repair and Start");
    assert_eq!(
        machine.fake.mutations(),
        ["service install --clear-stop --replace-other-generation"]
    );
    assert_eq!(machine.status(&minicode).state, State::Running);
}

#[test]
fn each_action_is_one_call_to_the_bundled_binary() {
    let machine = Machine::new(Service::Running, NEWER);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    machine
        .act(&minicode, LocalAction::Restart)
        .expect("Restart");
    machine.act(&minicode, LocalAction::Stop).expect("Stop");
    machine.act(&minicode, LocalAction::Start).expect("Start");
    assert_eq!(
        machine.fake.mutations(),
        [
            "service restart",
            "service stop",
            "service start --clear-stop"
        ]
    );
}

#[test]
fn a_held_service_lock_is_reported_as_busy() {
    let machine = Machine::new(Service::Running, NEWER);
    machine.fake.locked(true);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    let failure = machine
        .act(&minicode, LocalAction::Restart)
        .expect_err("another service command holds the lock");
    assert_eq!(failure.reason, "busy");
}

#[cfg(target_os = "macos")]
#[test]
fn a_changed_signing_identity_asks_before_installing_and_a_confirmed_update_installs() {
    let machine = Machine::new(Service::Running, OLDER);
    let current = machine.data().join("current");
    std::fs::create_dir_all(current.join("darwin-arm64")).expect("the current folder");
    std::fs::write(current.join("darwin-arm64/Info.plist"), "").expect("a bundle marker");
    std::fs::write(current.join("identity"), "release identity").expect("the installed identity");
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    let payload = machine
        .root
        .path()
        .join("Minicode/Applications/Minicode.app/Contents/Resources/host-payload");
    std::fs::write(payload.join("identity"), "development identity").expect("the bundled identity");
    machine
        .connect(&minicode)
        .expect("connect keeps the installed build");
    assert_eq!(machine.installs(), 0, "{:?}", machine.fake.calls());
    assert!(minicode.identity_changed());
    let automatic = machine.act(&minicode, LocalAction::Update { force: false });
    assert_eq!(
        automatic,
        Ok(Some(UpdateOutcome::NeedsConfirmation(
            Reason::IdentityChanged
        )))
    );
    let confirmed = machine.act(&minicode, LocalAction::Update { force: true });
    assert_eq!(confirmed, Ok(Some(UpdateOutcome::Installed)));
    assert_eq!(machine.fake.serving().as_deref(), Some(NEWER.id));
}

#[test]
fn a_connect_removes_the_retired_stop_intent() {
    let machine = Machine::new(Service::Running, NEWER);
    let intent = machine.root.path().join("intent/host-intent.json");
    std::fs::create_dir_all(intent.parent().expect("a folder")).expect("the folder");
    std::fs::write(&intent, r#"{"stopped":true}"#).expect("an old intent");
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    machine
        .connect(&minicode)
        .expect("the old intent is not read");
    assert!(!intent.exists());
}

#[test]
fn either_app_starts_an_installed_service_no_one_stopped_without_lifting_a_stop() {
    for service in [Service::Stopped, Service::Failed] {
        for policy in [LocalPolicy::InstallOnConnect, LocalPolicy::ProbeFirst] {
            let machine = Machine::new(service, NEWER);
            let app = machine.app("App", NEWER, policy);
            machine
                .connect(&app)
                .unwrap_or_else(|error| panic!("{service:?} {policy:?}: {error:?}"));
            assert_eq!(
                machine.fake.mutations(),
                ["service start"],
                "{service:?} {policy:?}"
            );
        }
    }
}

#[test]
fn an_unordered_build_over_another_generation_asks_for_an_update_instead_of_redialing() {
    let machine = Machine::new(Service::Running, OTHER_GENERATION);
    let minicode = machine.app("Minicode", UNORDERED_NEXT, LocalPolicy::InstallOnConnect);
    let message = refused(machine.connect(&minicode), RefusalReason::ProtocolMismatch);
    assert!(
        message.contains("protocol 0 and this app speaks 1"),
        "{message}"
    );
    assert_eq!(machine.installs(), 0, "{:?}", machine.fake.calls());
    assert_eq!(machine.fake.serving().as_deref(), Some(OTHER_GENERATION.id));
    machine
        .act(&minicode, LocalAction::Update { force: true })
        .expect("the user's Update replaces it");
    machine
        .connect(&minicode)
        .expect("the updated daemon connects");
}

#[test]
fn a_build_that_rolled_back_to_another_generation_names_why_and_is_not_installed_again() {
    let machine = Machine::new(Service::Running, OTHER_GENERATION);
    machine.fake.fails_to_boot(NEWER);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    for attempt in ["the install", "the next connect"] {
        let message = refused(machine.connect(&minicode), RefusalReason::ProtocolMismatch);
        assert!(message.contains("did not boot"), "{attempt}: {message}");
    }
    assert_eq!(machine.install_attempts(), 1, "{:?}", machine.fake.calls());
    assert_eq!(machine.fake.serving().as_deref(), Some(OTHER_GENERATION.id));
}

#[test]
fn a_build_the_database_refuses_is_recorded_and_not_rehearsed_on_every_connect() {
    let machine = Machine::new(Service::Running, OTHER_GENERATION);
    machine.fake.refuses_store(NEWER);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    for attempt in ["the install", "the next connect"] {
        let message = refused(machine.connect(&minicode), RefusalReason::ProtocolMismatch);
        assert!(
            message.contains("cannot open the database"),
            "{attempt}: {message}"
        );
    }
    assert_eq!(machine.install_attempts(), 1, "{:?}", machine.fake.calls());
    let status = machine.status(&minicode);
    let failed = status.update_failed().expect("the refusal is recorded");
    assert_eq!(failed.reason.as_deref(), Some("update_refused"));
}

#[test]
fn a_transient_refusal_over_another_generation_is_named_and_not_recorded() {
    let machine = Machine::new(Service::Running, OTHER_GENERATION);
    machine.fake.low_disk(true);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    let message = refused(machine.connect(&minicode), RefusalReason::ProtocolMismatch);
    assert!(message.contains("too little free space"), "{message}");
    assert!(machine.status(&minicode).last_install.is_none());
    assert_eq!(machine.fake.serving().as_deref(), Some(OTHER_GENERATION.id));
}

#[test]
fn a_rolled_back_install_leaves_the_previous_build_serving_even_from_stopped() {
    let machine = Machine::new(Service::Stopped, OLDER);
    machine.fake.fails_to_boot(NEWER);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    machine
        .connect(&minicode)
        .expect("the previous build serves again");
    assert_eq!(machine.fake.serving().as_deref(), Some(OLDER.id));
}

#[test]
fn a_daemon_serving_over_a_damaged_install_is_not_offered_itself_and_a_repair_reinstalls() {
    let machine = Machine::new(Service::Running, NEWER);
    machine
        .fake
        .damaged("current names a build with no runtime folder");
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    let status = machine.status(&minicode);
    assert_eq!(
        (status.state, status.order()),
        (State::Running, Some(Order::Same))
    );
    machine
        .connect(&minicode)
        .expect("the serving daemon connects");
    assert!(
        machine.fake.mutations().is_empty(),
        "{:?}",
        machine.fake.calls()
    );
    machine
        .act(&minicode, LocalAction::Update { force: true })
        .expect("a confirmed update repairs");
    assert_eq!(machine.installs(), 1, "{:?}", machine.fake.calls());
    assert_eq!(machine.status(&minicode).damage, None);
}

#[test]
fn an_unloaded_unit_is_reinstalled_even_for_the_serving_build() {
    let machine = Machine::new(Service::Running, NEWER);
    machine.fake.unloaded(true);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    machine
        .act(&minicode, LocalAction::Update { force: true })
        .expect("the install loads the unit");
    assert_eq!(machine.installs(), 1, "{:?}", machine.fake.calls());
    assert_eq!(machine.status(&minicode).loaded, Some(true));
}

#[cfg(target_os = "macos")]
#[test]
fn a_changed_identity_over_another_generation_asks_for_an_update_instead_of_redialing() {
    let machine = Machine::new(Service::Running, OTHER_GENERATION);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    machine.signed("Minicode", "release identity", "development identity");
    refused(machine.connect(&minicode), RefusalReason::ProtocolMismatch);
    assert_eq!(machine.installs(), 0, "{:?}", machine.fake.calls());
    assert!(minicode.identity_changed());
}

#[cfg(target_os = "macos")]
#[test]
fn an_unreadable_bundled_identity_waits_for_confirmation_and_still_connects() {
    let machine = Machine::new(Service::Running, OLDER);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    machine.signed("Minicode", "release identity", UNREADABLE_IDENTITY);
    machine
        .connect(&minicode)
        .expect("a healthy daemon of this generation connects");
    assert_eq!(machine.installs(), 0, "{:?}", machine.fake.calls());
    assert!(minicode.identity_changed());
    let automatic = machine.act(&minicode, LocalAction::Update { force: false });
    assert_eq!(
        automatic,
        Ok(Some(UpdateOutcome::NeedsConfirmation(
            Reason::IdentityChanged
        )))
    );
}

#[test]
fn a_failed_stop_is_reported_and_the_service_keeps_serving() {
    let machine = Machine::new(Service::Running, NEWER);
    machine.fake.stop_fails(true);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    let failure = machine
        .act(&minicode, LocalAction::Stop)
        .expect_err("the stop failed");
    assert_eq!(failure.reason, "stop_failed");
    assert!(!machine.fake.stop_requested());
    assert_eq!(machine.fake.serving().as_deref(), Some(NEWER.id));
}

#[test]
fn an_app_that_connects_while_the_other_installs_waits_and_connects_after_one_install() {
    let machine = Machine::new(Service::Running, OTHER_GENERATION);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    let minibot = machine.app("Mini", NEWER, LocalPolicy::InstallOnConnect);
    machine.fake.locked(true);
    let waiting = machine.connect(&minibot);
    assert!(
        matches!(waiting, Err(InfoError::Unavailable(_))),
        "a held service lock is retried, not a final refusal: {waiting:?}"
    );
    machine.fake.locked(false);
    machine.connect(&minicode).expect("the first app installs");
    machine
        .connect(&minibot)
        .expect("the redial meets the installed build");
    assert_eq!(machine.installs(), 1, "{:?}", machine.fake.calls());
    assert_eq!(machine.fake.serving().as_deref(), Some(NEWER.id));
}

#[test]
fn a_daemon_stuck_starting_its_modules_is_retried_not_refused_as_another_generation() {
    let machine = Machine::new(Service::Running, OTHER_GENERATION);
    machine.fake.stuck_starting(true);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    let waiting = machine.connect(&minicode);
    assert!(
        matches!(waiting, Err(InfoError::Unavailable(_))),
        "a booting daemon is retried, not a final refusal: {waiting:?}"
    );
    machine.fake.stuck_starting(false);
    machine
        .connect(&minicode)
        .expect("the redial installs and connects");
    assert_eq!(machine.installs(), 1, "{:?}", machine.fake.calls());
}

#[test]
fn a_held_service_lock_on_connect_still_attaches_to_a_daemon_of_this_generation() {
    let machine = Machine::new(Service::Running, OLDER);
    machine.fake.locked(true);
    let minicode = machine.app("Minicode", NEWER, LocalPolicy::InstallOnConnect);
    machine
        .connect(&minicode)
        .expect("the running daemon of this generation connects while another install runs");
    assert_eq!(machine.installs(), 0, "{:?}", machine.fake.calls());
}
