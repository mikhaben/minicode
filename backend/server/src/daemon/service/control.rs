use std::time::Duration;

use super::status::{ServiceStatus, status_of};
use super::{
    Action, FORWARD_WITHIN, ServiceError, check_loaded_without_file, check_ownership,
    check_registered, lock_service, service_host, tree_refusal, unavailable,
};
use crate::daemon::cli::{CliError, Place};
use crate::daemon::endpoint::{self, BootRecord, DataDir};
use crate::daemon::fault::{self, FaultRecord};
use crate::daemon::lifecycle::{self, cli_options, generation_of, held};
use crate::daemon::payload::{self, Damage, native_target};
use minicode_client::{Client, ClientOptions, Endpoint, EndpointRecord};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::fs::{FileLock, LockError};
use minicode_platform::payload::read_payload;
use minicode_platform::service::{ServiceHost, ServiceSpec, service_path};
use minicode_protocol::PROTOCOL_GENERATION;

pub(crate) const BOOT_WITHIN: Duration = FORWARD_WITHIN;

const SERVING_POLL: Duration = Duration::from_millis(200);

pub(crate) fn boot_overdue(boot: &BootRecord, now_ms: i64) -> bool {
    let within = i64::try_from(BOOT_WITHIN.as_millis()).unwrap_or(i64::MAX);
    now_ms.saturating_sub(boot.at) > within
}

pub(crate) enum BridgeStart {
    Absent,
    Running,
    Activated(FileLock),
}

pub(crate) async fn bridge_start(place: &Place) -> Result<BridgeStart, ServiceError> {
    let host = service_host()?;
    let lock = lock_service(&host, "bridge")?;
    if check_registered(&host, place, Action::Bridge)? {
        check_loaded_without_file(&host).await?;
        return Ok(BridgeStart::Absent);
    }
    let running = held(&place.data.lock()).map_err(|error| match error {
        CliError::Usage(message)
        | CliError::Config(message)
        | CliError::NotRunning(message)
        | CliError::Failed(message) => unavailable("data_dir_unreadable", message),
    })?;
    if running {
        return Ok(BridgeStart::Running);
    }
    host.start_existing().await?;
    Ok(BridgeStart::Activated(lock))
}

pub(super) async fn start(place: &Place, clear_stop: bool) -> Result<ServiceStatus, ServiceError> {
    let host = service_host()?;
    let _service_lock = lock_service(&host, "service start")?;
    start_locked(place, &host, clear_stop).await
}

pub(super) async fn stop(place: &Place) -> Result<ServiceStatus, ServiceError> {
    let host = service_host()?;
    let _service_lock = lock_service(&host, "service stop")?;
    let data = &place.data;
    let wrote = lifecycle::request_stop(data)
        .map_err(|message| unavailable("data_dir_unusable", message))?;
    if let Err(error) = stop_now(place, &host).await {
        if wrote {
            let _ = lifecycle::clear_stop(data);
        }
        return Err(error);
    }
    Ok(status_of(place, Some(&host), None).await)
}

pub(super) async fn restart(place: &Place) -> Result<ServiceStatus, ServiceError> {
    let host = service_host()?;
    let _service_lock = lock_service(&host, "service restart")?;
    if lifecycle::stop_requested(&place.data) {
        return Err(lifecycle::stopped_refusal(&place.data).into());
    }
    stop_now(place, &host).await?;
    start_locked(place, &host, false).await
}

async fn start_locked(
    place: &Place,
    host: &ServiceHost,
    clear_stop: bool,
) -> Result<ServiceStatus, ServiceError> {
    let data = &place.data;
    if clear_stop {
        lifecycle::clear_stop(data).map_err(|message| unavailable("data_dir_unusable", message))?;
    } else if lifecycle::stop_requested(data) {
        return Err(lifecycle::stopped_refusal(data).into());
    }
    let unit_missing = check_registered(host, place, Action::Start)?;
    let active = match payload::active(data) {
        Ok(Some(active)) => active,
        Ok(None) => {
            return Err(unavailable(
                "not_installed",
                format!(
                    "no build is installed in {}; install one with `minicode-host service \
                     install`",
                    data.root().display()
                ),
            ));
        }
        Err(Damage(damage)) => {
            return Err(unavailable(
                "not_installed",
                format!("the installed build can't be started: {damage}"),
            ));
        }
    };
    data.check_tree().map_err(tree_refusal)?;
    match FileLock::acquire(&data.lock()) {
        Ok(lock) => {
            check_ownership(data, place.namespace, &lock)?;
            fault::reset(data.root()).map_err(|error| {
                unavailable(
                    "data_dir_unusable",
                    format!("cannot reset the failed-start count: {error}"),
                )
            })?;
            lock.release();
        }
        Err(LockError::Held { .. }) => {
            wait_serving(data, None, minicode_kernel::now_ms(), boot_deadline())
                .await
                .map_err(|why| not_started(data, None, why))?;
            return Ok(status_of(place, Some(host), None).await);
        }
        Err(error) => return Err(unavailable("data_dir_unreadable", error.to_string())),
    }
    let since = minicode_kernel::now_ms();
    if unit_missing {
        if host.loaded().await? {
            host.unload().await?;
        }
        let spec = active_spec(place, host, &active.runtime)?;
        host.load(&host.render(&spec)).await?;
    } else {
        host.start().await?;
    }
    wait_serving(data, Some(&active.build.build_id), since, boot_deadline())
        .await
        .map_err(|why| not_started(data, Some(&active.build.build_id), why))?;
    Ok(status_of(place, Some(host), None).await)
}

fn active_spec(
    place: &Place,
    host: &ServiceHost,
    runtime: &std::path::Path,
) -> Result<ServiceSpec, ServiceError> {
    let target = native_target().ok_or_else(|| {
        unavailable(
            "target_unsupported",
            format!(
                "no payload target for {}-{}",
                std::env::consts::OS,
                std::env::consts::ARCH
            ),
        )
    })?;
    let bundled = read_payload(runtime)
        .ok()
        .flatten()
        .is_some_and(|installed| installed.is_bundled(target));
    Ok(ServiceSpec {
        data_dir: place.data.root().to_owned(),
        port: place.port,
        program: payload::service_program(&place.data, target, bundled),
        path_env: service_path(std::env::var_os("PATH").as_deref(), host.home()),
    })
}

async fn stop_now(place: &Place, host: &ServiceHost) -> Result<(), ServiceError> {
    let data = &place.data;
    let other_generation = held(&data.lock()).unwrap_or(false)
        && endpoint::read(data).is_some_and(|record| generation_of(&record) != PROTOCOL_GENERATION);
    let stopped = if other_generation {
        lifecycle::stop_through_launcher(place).await
    } else {
        lifecycle::stop_daemon(place, "service stop")
            .await
            .map(drop)
            .map_err(|error| error.message)
    };
    let Err(why) = stopped else {
        return Ok(());
    };
    let ours = matches!(check_registered(host, place, Action::Stop), Ok(false));
    let unloaded = if ours {
        match host.unload().await {
            Ok(_) => String::new(),
            Err(error) => format!("; unloading the service failed too: {}", error.message),
        }
    } else {
        "; the service wasn't unloaded, since its registration isn't this data directory's"
            .to_owned()
    };
    if !held(&data.lock()).unwrap_or(true) {
        return Ok(());
    }
    Err(BackendError::new(
        ErrorCode::Unavailable,
        format!(
            "the daemon didn't stop: {why}{unloaded}; it still holds {}",
            data.lock().display()
        ),
    )
    .with_reason("stop_failed")
    .into())
}

pub(crate) async fn wait_booted(data: &DataDir) -> Result<(), ServiceError> {
    loop {
        if !held(&data.lock()).unwrap_or(false) {
            return Ok(());
        }
        let holder = FileLock::holder(&data.lock());
        if endpoint::read(data).is_some_and(|record| holder.is_none_or(|pid| pid == record.pid)) {
            return Ok(());
        }
        if endpoint::read_boot(data).is_none_or(|boot| Some(boot.pid) != holder) {
            return Ok(());
        }
        tokio::time::sleep(SERVING_POLL).await;
    }
}

pub(crate) fn boot_deadline() -> tokio::time::Instant {
    tokio::time::Instant::now() + BOOT_WITHIN
}

pub(crate) enum NotServing {
    Fault(FaultRecord),
    Exited(u32),
    TooSlow,
}

pub(crate) async fn wait_serving(
    data: &DataDir,
    build_id: Option<&str>,
    since_ms: i64,
    deadline: tokio::time::Instant,
) -> Result<EndpointRecord, NotServing> {
    let since = |fault: &FaultRecord| fault.at >= since_ms;
    let wanted = |build: &str| build_id.is_none_or(|wanted| wanted == build);
    let mut seen: Option<u32> = None;
    loop {
        let holding = held(&data.lock()).unwrap_or(false);
        if holding
            && let Some(record) = endpoint::read(data).filter(|record| wanted(&record.build))
            && answers(&record, deadline).await
        {
            return Ok(record);
        }
        if let Some(fault) =
            fault::read(data.root()).filter(|fault| since(fault) && wanted(&fault.build))
        {
            return Err(NotServing::Fault(fault));
        }
        let now = tokio::time::Instant::now();
        match (holding, FileLock::holder(&data.lock())) {
            (true, Some(pid)) => seen = Some(pid),
            (false, _) => {
                if let Some(pid) = seen {
                    return Err(fault::read(data.root())
                        .filter(since)
                        .map_or(NotServing::Exited(pid), NotServing::Fault));
                }
            }
            (true, None) => {}
        }
        if now + SERVING_POLL > deadline {
            return Err(fault::read(data.root())
                .filter(since)
                .map_or(NotServing::TooSlow, NotServing::Fault));
        }
        tokio::time::sleep(SERVING_POLL).await;
    }
}

async fn answers(record: &EndpointRecord, deadline: tokio::time::Instant) -> bool {
    if generation_of(record) != PROTOCOL_GENERATION {
        return true;
    }
    let options = ClientOptions {
        app: None,
        device: None,
        version: None,
        stamp: None,
        ..cli_options("service install")
    };
    let left = deadline.saturating_duration_since(tokio::time::Instant::now());
    let connect = Client::connect(Endpoint::Socket(record.socket.clone()), options);
    matches!(
        tokio::time::timeout(left, connect).await,
        Ok(Ok(client)) if client.welcome().build == record.build
    )
}

pub(crate) fn not_started(data: &DataDir, build_id: Option<&str>, why: NotServing) -> ServiceError {
    let logs = format!(
        "see {} and {}",
        data.host_log().display(),
        data.logs().join("service.log").display()
    );
    let build = build_id.map_or_else(|| "the daemon".to_owned(), |id| format!("build {id}"));
    let message = match why {
        NotServing::Fault(fault) => format!(
            "the daemon didn't start: {} (fault {})",
            fault.message, fault.reason
        ),
        NotServing::Exited(pid) => {
            format!("{build} (pid {pid}) exited before it answered; {logs}")
        }
        NotServing::TooSlow => format!(
            "{build} didn't answer within {} s (service_start_ms={}); {logs}",
            BOOT_WITHIN.as_secs(),
            BOOT_WITHIN.as_millis()
        ),
    };
    unavailable("service_not_started", message)
}
