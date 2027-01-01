use minicode_kernel::LogCause;
use std::borrow::Cow;
use std::io;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::net::TcpListener;
use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;

use super::cli::Place;
use super::endpoint::{self, BootPhase, DataDir, Ownership};
use super::fault::{self, FAULT_EXIT, Fault};
use super::lifecycle::StopRequests;
use super::maintenance::Maintenance;
use super::payload::{self, build_label, build_version};
use super::{compose, lifecycle, logging};
use crate::transport::lan::{self, LanConfig, LanNetwork, MachineLan, SyntheticLan};
use crate::transport::{self, Transport, TransportConfig, bind_loopback, bind_socket};
use minicode_client::EndpointRecord;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{ClientId, Clock, GuardConfig, testing};
use minicode_platform::fs::{FileLock, LockError};
use minicode_platform::http::HyperHttp;
use minicode_platform::process::LoginEnvironment;
use minicode_platform::process::git::GitRunner;
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::{Namespace, PROTOCOL_GENERATION};
use minicode_remote::gateway::BridgeGateway;
use minicode_runtime::backend::BootInfo;
use minicode_runtime::backend::blobs::Blobs;
use minicode_runtime::backend::meta::load_identity;
use minicode_runtime::blobs::BlobStore;
use minicode_runtime::storage::{HomeVolume, Storage, SyntheticVolume};
use minicode_runtime::{
    ClientRequests, Clients, DesktopPresence, GrantVerifier, ModuleContext, Registry, TopicItem,
    WorkFence, start_modules,
};

const ENDPOINT_WRITTEN: &str = "serve.endpoint_written";

const BEFORE_BIND: &str = "serve.before_bind";

const BEFORE_STORE_OPEN: &str = "serve.before_store_open";
const LOCK_TAKEN: &str = "serve.lock_taken";

const BOOT_FAILED: &str = "boot_failed";

const SERVICE_LOG: &str = "service.log";

const FAIL_SERVE_BUILD_ENV: &str = "MINICODE_TEST_FAIL_SERVE_BUILD";

const MIGRATE_THEN_FAIL_BUILD_ENV: &str = "MINICODE_TEST_MIGRATE_THEN_FAIL_BUILD";

enum Boot {
    Fault(Fault),
    Unrecorded(Fault),
    Failed(Cow<'static, str>, String),
    Cap(Fault),
}

#[derive(Default)]
struct Counted {
    done: AtomicBool,
    reset: bool,
}

impl Counted {
    fn yes(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }

    fn count(&self, data: &DataDir, owned: bool) -> io::Result<Option<Fault>> {
        if self.reset && owned {
            fault::reset(data.root())?;
        }
        let cap = fault::begin_start(data.root(), minicode_kernel::now_ms())?;
        if cap.is_none() {
            self.done.store(true, Ordering::SeqCst);
        }
        Ok(cap)
    }
}

fn stays_stopped(data: &DataDir) -> bool {
    let stopped = data.stop_request().exists();
    if stopped {
        eprintln!(
            "minicode-host: {} exists, so the daemon stays stopped; `minicode-host start \
             --clear-stop` or Start in the app removes it",
            data.stop_request().display()
        );
    }
    stopped
}

pub(crate) fn run(place: &Place, reset_start_count: bool) -> ExitCode {
    let data = &place.data;
    if let Err(error) = data.check_tree().and_then(|()| data.ensure_private_tree()) {
        if let Some(fault) = error.fault() {
            return fault::refuse_unrecorded(&fault);
        }
        eprintln!("minicode-host: {error}");
        return ExitCode::FAILURE;
    }
    if stays_stopped(data) {
        return ExitCode::SUCCESS;
    }
    let lock = match FileLock::acquire(&data.lock()) {
        Ok(lock) => lock,
        Err(LockError::Held { pid }) => return fault::refuse_unrecorded(&Fault::lock_held(pid)),
        Err(error) => {
            eprintln!("minicode-host: {error}");
            return ExitCode::FAILURE;
        }
    };
    testing::pause(LOCK_TAKEN);
    if stays_stopped(data) {
        lock.release();
        return ExitCode::SUCCESS;
    }
    let counted = Counted {
        done: AtomicBool::new(false),
        reset: reset_start_count,
    };
    let unknown = match data.ownership_locked(place.namespace, &lock) {
        Ownership::Other(owner) => {
            lock.release();
            return fault::refuse_unrecorded(&other_namespace(&owner, place.namespace));
        }
        Ownership::Unknown(why) => Some(why),
        known @ (Ownership::Ours | Ownership::Fresh | Ownership::ForeignDatabase) => {
            let owned = known != Ownership::ForeignDatabase;
            match counted.count(data, owned) {
                Ok(None) => None,
                Ok(Some(cap)) => {
                    report(data, &cap);
                    lock.release();
                    return ExitCode::SUCCESS;
                }
                Err(error) => {
                    eprintln!(
                        "minicode-host: cannot count this start in the data directory: {error}"
                    );
                    lock.release();
                    return ExitCode::FAILURE;
                }
            }
        }
    };
    note_boot(data, BootPhase::OpeningStore);
    if let Err(error) = payload::identity() {
        let code = failed(
            data,
            &counted,
            &error.cause(),
            &format!("cannot read this build's payload: {error}"),
        );
        end_boot(data);
        lock.release();
        return code;
    }
    let quiet_stderr =
        minicode_platform::fs::restart_stderr_file(&data.logs().join(SERVICE_LOG)).unwrap_or(false);
    let boot_id = uuid::Uuid::new_v4().to_string();
    let code = match logging::init(logging::Init {
        logs_dir: &data.logs(),
        build: build_label(),
        boot_id: &boot_id,
        quiet_stderr,
    }) {
        Ok(()) => {
            if unknown.is_some() {
                tracing::warn!(
                    event = "daemon.ownership",
                    subsystem = "daemon",
                    outcome = "unknown",
                    "which namespace owns this data directory isn't known yet; faults are only \
                     printed until its database says"
                );
            }
            let code = run_logged(place, &counted, boot_id);
            logging::shutdown();
            code
        }
        Err(error) => failed(
            data,
            &counted,
            &error.cause(),
            &format!("cannot open the log: {error}"),
        ),
    };
    end_boot(data);
    lock.release();
    code
}

fn note_boot(data: &DataDir, phase: BootPhase) {
    if let Err(error) = endpoint::write_boot(data, phase) {
        eprintln!(
            "minicode-host: cannot write {}: {error}",
            data.boot().display()
        );
    }
}

fn end_boot(data: &DataDir) {
    if let Err(error) = endpoint::remove_own_boot(data) {
        eprintln!(
            "minicode-host: cannot remove {}: {error}",
            data.boot().display()
        );
    }
}

fn other_namespace(owner: &str, namespace: Namespace) -> Fault {
    Fault::namespace_mismatch(format!(
        "the database belongs to namespace {owner}; namespace {} cannot use it",
        namespace.as_str()
    ))
}

fn run_logged(place: &Place, counted: &Counted, boot_id: String) -> ExitCode {
    let data = &place.data;
    tracing::info!(
        event = "daemon.start",
        outcome = "ok",
        namespace = place.namespace.as_str(),
    );
    minicode_platform::process::raise_nofile_limit();
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            return failed(
                data,
                counted,
                &error.cause(),
                &format!("cannot start the runtime: {error}"),
            );
        }
    };
    let served = runtime.block_on(boot_and_serve(place, counted, boot_id));
    drop(runtime);
    match served {
        Ok(()) => {
            tracing::info!(event = "daemon.stop", outcome = "ok");
            ExitCode::SUCCESS
        }
        Err(Boot::Fault(fault)) => refuse(data, counted, &fault),
        Err(Boot::Unrecorded(fault)) => refuse(data, &Counted::default(), &fault),
        Err(Boot::Failed(cause, message)) => failed(data, counted, &cause, &message),
        Err(Boot::Cap(cap)) => {
            report(data, &cap);
            ExitCode::SUCCESS
        }
    }
}

async fn boot_and_serve(place: &Place, counted: &Counted, boot_id: String) -> Result<(), Boot> {
    let data = &place.data;
    let (stop_requests, requested) = lifecycle::stop_channel();
    let stops = Stops::install(requested).map_err(|error| {
        Boot::Failed(
            error.cause(),
            format!("cannot watch SIGTERM and SIGINT: {error}"),
        )
    })?;
    let tcp = bind_loopback(place.port).await.map_err(|error| {
        if error.kind() == io::ErrorKind::AddrInUse {
            Boot::Fault(Fault::port_in_use(place.port))
        } else {
            Boot::Failed(
                error.cause(),
                format!("cannot listen on 127.0.0.1:{}: {error}", place.port),
            )
        }
    })?;
    for stale in [data.socket(), data.endpoint()] {
        endpoint::remove_if_present(&stale).map_err(|error| {
            Boot::Failed(
                error.cause(),
                format!("cannot remove {}: {error}", stale.display()),
            )
        })?;
    }
    if testing::test_mode()
        && std::env::var(FAIL_SERVE_BUILD_ENV).is_ok_and(|build| build == build_label())
    {
        return Err(Boot::Fault(Fault::test_failure(
            FAIL_SERVE_BUILD_ENV,
            build_label(),
        )));
    }
    let boot = BootInfo::new(boot_id, build_label().to_owned(), minicode_kernel::now_ms());
    testing::pause(BEFORE_STORE_OPEN);
    let store = Store::open(&data.db(), &compose::schemas()).map_err(store_failure)?;
    note_boot(data, BootPhase::StartingModules);
    if testing::test_mode()
        && std::env::var(MIGRATE_THEN_FAIL_BUILD_ENV).is_ok_and(|build| build == build_label())
    {
        let recorded = store
            .write(|tx| {
                tx.execute(
                    "INSERT INTO _migrations (module, version, name, sha256) \
                     VALUES ('test-newer', 0, 'baseline', '')",
                    [],
                )?;
                Ok(())
            })
            .await;
        if let Err(error) = recorded {
            return Err(store_failure(error));
        }
        let _ = store.close().await;
        return Err(Boot::Fault(Fault::test_failure(
            MIGRATE_THEN_FAIL_BUILD_ENV,
            build_label(),
        )));
    }
    let served = serve_store(place, counted, &store, &boot, stop_requests, tcp, stops).await;
    if let Err(error) = store.close().await {
        tracing::warn!(
            error_kind = %error.cause(),
            event = "daemon.store_close",
            subsystem = "daemon",
            outcome = "error",
            "cannot close the store: {error}"
        );
    }
    let cleaned = match &served {
        Ok(boot_id) => endpoint::remove_if(data, boot_id),
        Err(_) => Ok(()),
    }
    .and_then(|()| endpoint::remove_if_present(&data.socket()));
    if let Err(error) = cleaned {
        tracing::warn!(
            error_kind = %error.cause(),
            event = "daemon.cleanup",
            subsystem = "daemon",
            outcome = "error",
            "cannot remove the endpoint or the socket: {error}"
        );
    }
    served.map(drop)
}

async fn serve_store(
    place: &Place,
    counted: &Counted,
    store: &Store,
    boot: &Arc<BootInfo>,
    stop_requests: StopRequests,
    tcp: TcpListener,
    stops: Stops,
) -> Result<String, Boot> {
    let data = &place.data;
    let identity = load_identity(store, place.namespace)
        .await
        .map_err(|error| {
            if error.reason.as_deref() == Some("namespace_mismatch") {
                Boot::Unrecorded(Fault::namespace_mismatch(error.message))
            } else {
                Boot::Failed(error.cause(), error.message)
            }
        })?;
    logging::set_environment(&identity.environment_id);
    if !counted.yes() {
        match counted.count(data, true) {
            Ok(None) => {}
            Ok(Some(cap)) => return Err(Boot::Cap(cap)),
            Err(error) => {
                return Err(Boot::Failed(
                    error.cause(),
                    format!("cannot count this start in the data directory: {error}"),
                ));
            }
        }
    }
    let fence = WorkFence::open(store.clone())
        .await
        .map_err(|error| Boot::Failed(error.cause(), error.message))?;
    let guard_exe = std::env::current_exe().map_err(|error| {
        Boot::Failed(
            error.cause(),
            format!("cannot find this executable: {error}"),
        )
    })?;
    let guard = GuardConfig {
        guard_exe,
        admission: None,
    };
    let login = Arc::new(LoginEnvironment::new(None, testing::test_mode()));
    let git = GitRunner::new(Arc::clone(&login), guard.clone()).map_err(|error| {
        Boot::Failed(
            error.cause(),
            format!("cannot set up the workspace's Git: {error}"),
        )
    })?;
    let clients = Clients::new();
    let clock = Clock::system();
    let devices = Arc::new(crate::auth::DeviceStore::new(store.clone(), clock.clone()));
    devices
        .sweep_expired()
        .await
        .map_err(|error| Boot::Failed(error.cause(), error.message))?;
    let http = HyperHttp::new(
        testing::test_mode(),
        std::env::var("MINICODE_TEST_PROVIDER_BASE").ok(),
    )
    .map_err(|error| Boot::Failed(error.cause(), error.to_string()))?;
    let requests = ClientRequests::new(clients.clone(), clock.clone());
    let blobs: Arc<dyn BlobStore> = Blobs::new(store.clone(), data.root(), clock.clone());
    let desktops = DesktopPresence::watch(&clients);
    let storage = machine_storage().map_err(|error| Boot::Failed(error.cause(), error.message))?;
    let compose::Composed {
        modules,
        grants,
        manager,
        remote,
        notifications,
        settings,
    } = compose::modules(&compose::Deps {
        stop: stop_requests,
        boot: Arc::clone(boot),
        store: store.clone(),
        clients: clients.clone(),
        clock: clock.clone(),
        http: Arc::new(http),
        data_dir: data.root().to_owned(),
        guard,
        git,
        login,
        socket: data.socket(),
        namespace: place.namespace,
        fence: fence.clone(),
        requests: requests.clone(),
        blobs: Arc::clone(&blobs),
        devices: Arc::clone(&devices),
        storage,
    })
    .await
    .map_err(|error| {
        Boot::Failed(
            error.cause(),
            format!("cannot compose the modules: {}", error.message),
        )
    })?;
    let mut registry = Registry::new();
    for module in &modules {
        Arc::clone(module).bind(&mut registry);
    }
    for capability in transport::api().capabilities {
        registry.capability(capability);
    }
    let jobs = registry.take_jobs();
    boot.opened(
        identity.environment_id.clone(),
        registry
            .capabilities()
            .into_iter()
            .map(str::to_owned)
            .collect(),
    );
    let ctx = ModuleContext {
        store: store.clone(),
        fence,
        clock: clock.clone(),
        data_dir: data.root().to_owned(),
        namespace: place.namespace,
        desktops,
        requests: requests.clone(),
        blobs,
    };
    if let Err(error) = notifications.start(&ctx).await {
        manager.stop().await;
        return Err(Boot::Failed(
            error.cause(),
            format!("notifications failed to start: {}", error.message),
        ));
    }
    let workers = match start_modules(modules, jobs, ctx, clients.on_attach()).await {
        Ok(workers) => workers,
        Err(error) => {
            manager.stop().await;
            return Err(Boot::Failed(
                error.cause(),
                format!("a module failed to start: {}", error.message),
            ));
        }
    };
    let gateway = Arc::new(BridgeGateway::new(
        remote,
        clients.clone(),
        requests,
        registry.relays().clone(),
    ));
    gateway.start();
    let maintenance = Maintenance {
        data: DataDir::new(data.root().to_owned()),
        store: store.clone(),
        devices: Arc::clone(&devices),
        clock: clock.clone(),
    };
    let listeners = Listeners {
        settings,
        devices: (*devices).clone(),
        tcp,
        boot_id: boot.boot_id.clone(),
        registry,
        clients,
        clock,
        environment_id: identity.environment_id,
        gateway: Arc::clone(&gateway),
        grants,
        maintenance,
    };
    let served = serve_listeners(place, listeners, stops).await;
    gateway.stop().await;
    workers.stop().await;
    manager.stop().await;
    served
}

struct Listeners {
    settings: watch::Receiver<TopicItem>,
    devices: crate::auth::DeviceStore,
    tcp: TcpListener,
    boot_id: String,
    registry: Registry,
    clients: Clients,
    clock: Clock,
    environment_id: String,
    gateway: Arc<BridgeGateway>,
    grants: Arc<dyn GrantVerifier>,
    maintenance: Maintenance,
}

async fn serve_listeners(
    place: &Place,
    listeners: Listeners,
    mut stops: Stops,
) -> Result<String, Boot> {
    let data = &place.data;
    let Listeners {
        settings,
        devices,
        tcp,
        boot_id,
        registry,
        clients,
        clock,
        environment_id,
        gateway,
        grants,
        maintenance,
    } = listeners;
    let port = tcp
        .local_addr()
        .map_err(|error| {
            Boot::Failed(
                error.cause(),
                format!("cannot read the bound port: {error}"),
            )
        })?
        .port();
    testing::pause(BEFORE_BIND);
    let socket = bind_socket(&data.socket())
        .map_err(|error| Boot::Failed(error.cause(), error.to_string()))?;
    let (version, stamp) = build_version();
    let transport = Transport::new(TransportConfig {
        tcp_connections: 128,
        devices: Some(devices),
        registry: Arc::new(registry),
        clients: clients.clone(),
        namespace: place.namespace,
        environment_id,
        boot_id: boot_id.clone(),
        build: build_label().to_owned(),
        version,
        stamp,
        clock,
        gateway: Some(gateway),
        grants: Some(grants),
    })
    .with_lan(LanConfig {
        settings,
        network: lan_network().map_err(|error| Boot::Failed(error.cause(), error.message))?,
        identity: data.lan_identity(),
        recheck: lan::RECHECK,
    });
    let shutdown = CancellationToken::new();
    let serving = tokio::spawn({
        let shutdown = shutdown.clone();
        async move { transport.serve(socket, tcp, shutdown).await }
    });
    let record = EndpointRecord {
        pid: std::process::id(),
        boot_id: boot_id.clone(),
        namespace: place.namespace,
        socket: data.socket(),
        port,
        protocol: PROTOCOL_GENERATION,
        build: build_label().to_owned(),
    };
    if let Err(error) = fault::clear(data.root()) {
        tracing::warn!(
            error_kind = %error.cause(),
            event = "daemon.fault_clear",
            subsystem = "daemon",
            outcome = "error",
            "cannot remove fault.json: {error}"
        );
    }
    let stopping = match endpoint::write(data, &record) {
        Ok(()) => {
            end_boot(data);
            if let Some(why) = payload::record_own_serving(data) {
                tracing::warn!(
                    event = "daemon.runtime_good",
                    subsystem = "daemon",
                    outcome = "error",
                    "{why}"
                );
            }
            testing::pause(ENDPOINT_WRITTEN);
            tracing::info!(
                event = "daemon.serving",
                outcome = "ok",
                namespace = place.namespace.as_str(),
                port,
            );
            let reset = tokio::spawn(fault::reset_after_serving(data.root().to_owned()));
            let maintenance = tokio::spawn(maintenance.run());
            if let Some(requester) = stops.wait().await {
                lifecycle::wait_for_requester(&clients, &requester).await;
            }
            reset.abort();
            maintenance.abort();
            Ok(boot_id)
        }
        Err(error) => Err(Boot::Failed(
            error.cause(),
            format!("cannot write {}: {error}", data.endpoint().display()),
        )),
    };
    shutdown.cancel();
    match serving.await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(
            error_kind = %error.cause(),
            event = "daemon.listeners",
            subsystem = "daemon",
            outcome = "error",
            "a listener failed: {error}"
        ),
        Err(error) => tracing::warn!(
            error_kind = minicode_kernel::cause::joined(error.is_panic()).0,
            event = "daemon.listeners",
            subsystem = "daemon",
            outcome = "error",
            "the listeners' task failed: {error}"
        ),
    }
    if stopping.is_ok()
        && let Err(error) = fault::reset(data.root())
    {
        tracing::warn!(
            error_kind = %error.cause(),
            event = "daemon.starts_reset",
            subsystem = "daemon",
            outcome = "error",
            "cannot reset the failed-start count: {error}"
        );
    }
    stopping
}

struct Stops {
    term: Signal,
    int: Signal,
    requested: mpsc::UnboundedReceiver<ClientId>,
}

impl Stops {
    fn install(requested: mpsc::UnboundedReceiver<ClientId>) -> io::Result<Stops> {
        Ok(Stops {
            term: signal(SignalKind::terminate())?,
            int: signal(SignalKind::interrupt())?,
            requested,
        })
    }

    async fn wait(&mut self) -> Option<ClientId> {
        tokio::select! {
            _ = self.term.recv() => None,
            _ = self.int.recv() => None,
            Some(requester) = self.requested.recv() => Some(requester),
        }
    }
}

fn lan_network() -> Result<Arc<dyn LanNetwork>, BackendError> {
    if testing::test_mode() {
        return Ok(Arc::new(SyntheticLan::in_folder(testing::test_root()?)));
    }
    Ok(Arc::new(MachineLan))
}

fn machine_storage() -> Result<Storage, BackendError> {
    let machine = minicode_platform::host_name();
    if testing::test_mode() {
        return Ok(Storage::new(
            machine,
            Arc::new(SyntheticVolume::in_test_root()?),
        ));
    }
    let home = testing::user_home()?.ok_or_else(|| {
        BackendError::new(
            ErrorCode::Internal,
            "the daemon has no home folder, so it can't read the free space of its volume",
        )
    })?;
    Ok(Storage::new(machine, Arc::new(HomeVolume::new(home))))
}

fn store_failure(error: StoreError) -> Boot {
    if error.is_storage_full() {
        return Boot::Failed(
            Cow::Borrowed("store.storage_full"),
            format!(
                "cannot open the database because the disk is full: {error}. Free space on this \
                 machine, then start Minicode again"
            ),
        );
    }
    match store_fault(&error) {
        Some(reason) => Boot::Fault(Fault {
            reason,
            message: error.to_string(),
        }),
        None => Boot::Failed(error.cause(), format!("cannot open the database: {error}")),
    }
}

pub(crate) fn store_fault(error: &StoreError) -> Option<&'static str> {
    Some(match error {
        StoreError::UnsafeFile(_) => "database_not_private",
        StoreError::FileChanged { .. } => "database_file_changed",
        StoreError::ForeignDatabase { .. } => "foreign_database",
        StoreError::SchemaChanged { .. } => "schema_changed",
        StoreError::SchemaNewer { .. } => "schema_newer",
        StoreError::MigrationChanged { .. } => "migration_changed",
        StoreError::Migration { .. } => "migration_failed",
        StoreError::SchemaDrift { .. } => "schema_drift",
        StoreError::Backup { .. } => "backup_failed",
        StoreError::Schema { .. } => "schema_failed",
        StoreError::Sqlite(_)
        | StoreError::Io { .. }
        | StoreError::Closed
        | StoreError::Decode { .. } => return None,
    })
}

fn report(data: &DataDir, fault: &Fault) {
    eprintln!("minicode-host: {}", fault.message);
    tracing::error!(
        event = "daemon.fault",
        subsystem = "daemon",
        outcome = "error",
        reason = fault.reason,
        "{}",
        fault.message
    );
    if let Err(error) = fault::record(data.root(), fault, build_label()) {
        eprintln!("minicode-host: cannot record the fault in the data directory: {error}");
    }
}

fn refuse(data: &DataDir, counted: &Counted, fault: &Fault) -> ExitCode {
    if counted.yes() {
        report(data, fault);
        note_failure(data, fault.reason);
        return ExitCode::from(FAULT_EXIT);
    }
    tracing::error!(
        event = "daemon.fault",
        subsystem = "daemon",
        outcome = "error",
        reason = fault.reason,
        "{}",
        fault.message
    );
    fault::refuse_unrecorded(fault)
}

fn failed(data: &DataDir, counted: &Counted, cause: &str, message: &str) -> ExitCode {
    eprintln!("minicode-host: {message}");
    tracing::error!(
        event = "daemon.boot",
        subsystem = "daemon",
        outcome = "error",
        error_kind = cause,
    );
    if counted.yes() {
        note_failure(data, BOOT_FAILED);
    }
    ExitCode::FAILURE
}

fn note_failure(data: &DataDir, reason: &str) {
    if let Err(error) = fault::note_failure(data.root(), reason) {
        eprintln!("minicode-host: cannot record why this start failed: {error}");
    }
}
