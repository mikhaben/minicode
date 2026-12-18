use std::path::{Path, PathBuf};

use minicode_desktop_service::LifecyclePaths;
use tokio::runtime::{Handle, Runtime};

use super::{FAKE_PORT, FakeService, NEWER, OLDER, Service, app_bundle, target};
use crate::link::{ConnectInfoSource, InfoError, RefusalReason};
use crate::local::{LocalAction, LocalHost, ToolSource};
use crate::payload::Env;

pub type Factory<'a> = &'a dyn Fn(LifecyclePaths, &Path, &Env, ToolSource, Handle) -> LocalHost;

#[derive(Clone, Copy)]
pub struct Bundle<'a> {
    pub app: &'a str,
    pub executable: &'a str,
}

struct Machine {
    fake: FakeService,
    host: LocalHost,
    payload_host: PathBuf,
}

fn runtime() -> Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("a runtime")
}

fn machine(
    base: &Path,
    case: &str,
    bundle: Bundle,
    service: Service,
    runtime: &Runtime,
    factory: Factory,
) -> Machine {
    let root = base.join(case);
    let fake = FakeService::default();
    let paths = fake.shared(&root, service, OLDER);
    let exe = app_bundle(&root, bundle.app, bundle.executable, NEWER);
    let env = Env {
        host_bin: None,
        appdir: None,
        root: root.clone(),
    };
    let host = factory(paths, &exe, &env, fake.source(), runtime.handle().clone());
    let payload_host = exe
        .parent()
        .and_then(Path::parent)
        .expect("the bundle's Contents")
        .join("Resources/host-payload")
        .join(target())
        .join("minicode-host");
    Machine {
        fake,
        host,
        payload_host,
    }
}

fn no_mutation(machine: &Machine, case: &str) {
    assert_eq!(
        machine.fake.mutations(),
        Vec::<String>::new(),
        "{case}: {:?}",
        machine.fake.calls()
    );
}

fn connects(machine: &Machine, runtime: &Runtime, case: &str) {
    let info = runtime
        .block_on(machine.host.connect_info())
        .unwrap_or_else(|error| panic!("{case}: {error:?} after {:?}", machine.fake.calls()));
    assert_eq!(info.url, format!("ws://127.0.0.1:{FAKE_PORT}/ws"), "{case}");
    assert_eq!(info.ticket, "synthetic-ticket", "{case}");
}

pub fn preview_attaches_only(base: &Path, bundle: Bundle, factory: Factory) {
    let runtime = runtime();
    let older = machine(
        base,
        "running-older",
        bundle,
        Service::Running,
        &runtime,
        factory,
    );
    connects(&older, &runtime, "a running older service");
    no_mutation(&older, "a running older service with a newer candidate");

    for (case, service, reason) in [
        ("absent", Service::Absent, RefusalReason::NotInstalled),
        ("stopped", Service::Stopped, RefusalReason::Stopped),
        ("held", Service::Held, RefusalReason::Stopped),
        ("failed", Service::Failed, RefusalReason::StartFailed),
        ("damaged", Service::Damaged, RefusalReason::NotInstalled),
        ("vanishing", Service::Vanishing, RefusalReason::Stopped),
    ] {
        let machine = machine(base, case, bundle, service, &runtime, factory);
        let answer = runtime.block_on(machine.host.connect_info());
        assert!(
            matches!(&answer, Err(InfoError::Refused(refusal)) if refusal.reason == reason),
            "{case}: {answer:?}"
        );
        no_mutation(&machine, case);
    }

    for (case, service, action) in [
        ("install", Service::Absent, LocalAction::Start),
        ("repair", Service::Damaged, LocalAction::Start),
        (
            "update",
            Service::Running,
            LocalAction::Update { force: true },
        ),
    ] {
        let machine = machine(base, case, bundle, service, &runtime, factory);
        runtime
            .block_on(machine.host.act(action))
            .unwrap_or_else(|error| panic!("{case}: {error:?} after {:?}", machine.fake.calls()));
        let installed = format!("installed from {}", machine.payload_host.display());
        assert!(
            machine.fake.calls().contains(&installed),
            "{case} installs the bundled payload: {:?}",
            machine.fake.calls()
        );
        let mutated = machine.fake.mutations().len();
        connects(&machine, &runtime, case);
        assert_eq!(
            machine.fake.mutations().len(),
            mutated,
            "{case}: connecting after the action mutates nothing"
        );
    }
}

pub fn release_updates_on_connect(base: &Path, bundle: Bundle, factory: Factory) {
    let runtime = runtime();
    let older = machine(
        base,
        "release-running-older",
        bundle,
        Service::Running,
        &runtime,
        factory,
    );
    connects(
        &older,
        &runtime,
        "a release app over a running older service",
    );
    assert!(
        older
            .fake
            .mutations()
            .iter()
            .any(|call| call == "service install --replace-other-generation"),
        "the release identity updates a running older service: {:?}",
        older.fake.calls()
    );
    assert_eq!(older.fake.serving().as_deref(), Some(NEWER.id));
}
