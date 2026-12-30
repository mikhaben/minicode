use super::*;

pub(crate) async fn install(o: InstallOptions) -> Result<ServiceStatus, ServiceError> {
    let pre_deadline = tokio::time::Instant::now() + PRE_WITHIN;
    let place = &o.place;
    let data = &place.data;
    let Identity::Release(payload) = payload::identity().map_err(payload_failure)? else {
        return Err(unavailable(
            "payload_missing",
            "this minicode-host isn't part of a release payload; build one with cargo xtask \
             payload",
        ));
    };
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
    if let Some(expected) = &o.expect_build
        && expected.as_str() != payload.build_id()
    {
        return Err(BackendError::new(
            ErrorCode::Conflict,
            format!(
                "expected build {expected}, but this payload is build {}",
                payload.build_id()
            ),
        )
        .with_reason("build_mismatch")
        .into());
    }
    payload::verify_target(payload, target).map_err(payload_failure)?;
    if data.root().to_str().is_none() {
        return Err(unavailable(
            "data_dir_not_utf8",
            format!(
                "{} isn't UTF-8, which a unit file can't name",
                data.root().display()
            ),
        ));
    }
    data.check_tree().map_err(tree_refusal)?;
    let host = service_host()?;
    let _service_lock = lock_service(&host, "service install")?;
    if let Some(installed) = payload::installed_build(data) {
        order::check_installed_order(payload, &installed, o.allow_unordered)?;
    }
    if lifecycle::stop_requested(data) && !o.clear_stop {
        return Err(lifecycle::stopped_refusal(data).into());
    }
    let unit_missing = check_registered(&host, place, Action::Install)?;
    let running = tokio::time::timeout_at(pre_deadline, discover(place))
        .await
        .map_err(|_| pre_expired())??;
    if let Some(Running::Answering(client)) = &running {
        let standing = order::check_running_order(payload, client, o.allow_unordered)?;
        let intact = payload::active(data).is_ok() && !unit_missing;
        if standing == Standing::Same && intact && host.loaded().await.unwrap_or(false) {
            if o.clear_stop {
                lifecycle::clear_stop(data)
                    .map_err(|message| unavailable("data_dir_unusable", message))?;
            }
            let recorded = payload::record_serving_as_good(data, payload.build_id());
            let mut status = status::status_of(place, Some(&host), None).await;
            status.notes.extend(recorded);
            status.notes.push(format!(
                "build {} already serves under the service; nothing was changed",
                payload.build_id()
            ));
            return Ok(status);
        }
    }
    let discovered = running.is_some();
    let running = tokio::time::timeout_at(
        pre_deadline,
        pre_check(place, running, o.expect_environment.as_deref()),
    )
    .await
    .map_err(|_| pre_expired())?
    .map_err(|error| outcome::refused(data, payload.build_id(), error))?;
    if let (false, Running::Answering(client)) = (discovered, &running) {
        order::check_running_order(payload, client, o.allow_unordered)?;
    }
    tokio::time::timeout_at(pre_deadline, host.prepare())
        .await
        .map_err(|_| pre_expired())??;
    install_prepared(
        &o,
        payload,
        target,
        &host,
        unit_missing,
        running,
        pre_deadline,
    )
    .await
    .map_err(|mut error| {
        if let Some(effect) = host.preparation_effect() {
            error.error.message = format!("{}; {effect}", error.error.message);
        }
        error
    })
}

fn pre_expired() -> ServiceError {
    let error = expired("install's checks", PRE_WITHIN, "install_pre_ms");
    noted(error, "nothing was installed")
}

enum Ready {
    Answering {
        client: Client,
        installed: Installed,
    },
    OtherGeneration(Installed),
    Idle(FileLock),
}

#[derive(Default)]
struct Progress {
    touched: bool,
    stopped: bool,
}

async fn install_prepared(
    o: &InstallOptions,
    payload: &Payload,
    target: &str,
    host: &ServiceHost,
    unit_missing: bool,
    running: Running,
    pre_deadline: tokio::time::Instant,
) -> Result<ServiceStatus, ServiceError> {
    let place = &o.place;
    let data = &place.data;
    let ready = tokio::time::timeout_at(
        pre_deadline,
        prepare_install(o, payload, target, host, unit_missing, running),
    )
    .await
    .map_err(|_| pre_expired())??;
    let spec = ServiceSpec {
        data_dir: data.root().to_owned(),
        port: place.port,
        program: payload::service_program(data, target, payload.is_bundled(target)),
        path_env: service_path(std::env::var_os("PATH").as_deref(), host.home()),
    };
    let before = payload::active(data)
        .ok()
        .flatten()
        .map(|active| active.runtime);
    let good = payload::last_good(data);
    let mut progress = Progress::default();
    let forward_deadline = tokio::time::Instant::now() + FORWARD_WITHIN;
    let forwarded = tokio::time::timeout_at(
        forward_deadline,
        forward(
            o,
            payload,
            target,
            host,
            &spec,
            ready,
            &mut progress,
            forward_deadline,
        ),
    )
    .await;
    let error = match forwarded {
        Ok(Ok(status)) => return Ok(status),
        Ok(Err(error)) => error,
        Err(_) => expired("the install", FORWARD_WITHIN, "install_forward_ms"),
    };
    if !progress.touched || lifecycle::stop_requested(data) {
        return Err(error);
    }
    let ended = recover_after(
        data,
        target,
        host,
        &spec,
        (before.as_deref(), good),
        error,
        &progress,
    )
    .await;
    let (outcome, error) = match ended {
        Ok(error) => (Outcome::RolledBack, error),
        Err(error) => (Outcome::Failed, error),
    };
    let mut last = LastInstall::now(payload.build_id(), outcome);
    last.reason.clone_from(&error.error.reason);
    last.message = Some(error.error.message.clone());
    Err(match outcome::record(data, &last) {
        Ok(()) => error,
        Err(why) => noted(
            error,
            &format!("cannot record {}: {why}", data.last_install().display()),
        ),
    })
}

async fn recover_after(
    data: &DataDir,
    target: &str,
    host: &ServiceHost,
    spec: &ServiceSpec,
    (before, good): (Option<&Path>, Option<PathBuf>),
    error: ServiceError,
    progress: &Progress,
) -> Result<ServiceError, ServiceError> {
    let recovered = tokio::time::timeout(RECOVER_WITHIN, async {
        match recover(data, target, host, spec, before, good).await {
            Ok(serving) => Ok(serving),
            Err(left) => Err((left, host.loaded().await.ok())),
        }
    })
    .await;
    match recovered {
        Ok(Ok(serving)) => Ok(noted(error, &serving)),
        Ok(Err((left, loaded))) => {
            let error = if left.store_refused {
                ServiceError {
                    error: error.error.with_reason("rollback_blocked"),
                    exit: error.exit,
                }
            } else {
                error
            };
            Err(after(noted(error, &left.message), progress.stopped, loaded))
        }
        Err(_) => {
            let left = expired(
                "going back to the last good build",
                RECOVER_WITHIN,
                "install_recover_ms",
            );
            Err(after(
                noted(error, &left.error.message),
                progress.stopped,
                None,
            ))
        }
    }
}

async fn discover(place: &Place) -> Result<Option<Running>, ServiceError> {
    let data = &place.data;
    if data.lock().parent().is_some_and(|folder| !folder.exists()) {
        return Ok(None);
    }
    running(data, place.namespace).await.map(Some)
}

async fn pre_check(
    place: &Place,
    running: Option<Running>,
    expected_environment: Option<&str>,
) -> Result<Running, ServiceError> {
    let data = &place.data;
    if let Some(expected) = expected_environment
        && !data.db().exists()
    {
        preflight::check_environment(data, expected, None)?;
    }
    data.ensure_private_tree().map_err(tree_refusal)?;
    let running = match running {
        Some(running) => running,
        None => self::running(data, place.namespace).await?,
    };
    let mut environment = None;
    let checked = Store::check_reading(&data.db(), &compose::schemas(), |conn| {
        environment = Some(recorded_environment(conn));
    });
    if let Some(expected) = expected_environment {
        preflight::check_environment(data, expected, environment)?;
    }
    if let Err(error) = checked {
        let serving = matches!(running, Running::Answering(_) | Running::OtherGeneration(_));
        return Err(update_refused(data, &error, serving));
    }
    preflight::check_free_disk(data)?;
    Ok(running)
}

async fn prepare_install(
    o: &InstallOptions,
    payload: &Payload,
    target: &str,
    host: &ServiceHost,
    unit_missing: bool,
    running: Running,
) -> Result<Ready, ServiceError> {
    let place = &o.place;
    let data = &place.data;
    if unit_missing {
        check_loaded_without_file(host).await?;
    }
    match running {
        Running::Answering(client) => {
            let reserved = match reserve(data, &client, payload.build_id()).await {
                Ok(()) => true,
                Err(error)
                    if o.interrupt_work
                        && error.error.reason.as_deref() == Some("running_work") =>
                {
                    false
                }
                Err(error) => return Err(error),
            };
            match prepare(payload, data, target).await {
                Ok(installed) => Ok(Ready::Answering { client, installed }),
                Err(mut error) => {
                    if reserved && let Some(note) = release(data, &client).await {
                        error.error.message = format!("{}; {note}", error.error.message);
                    }
                    Err(error)
                }
            }
        }
        Running::OtherGeneration(_) if o.replace_other_generation => {
            if !o.interrupt_work {
                check_other_generation_idle(place).await?;
            }
            Ok(Ready::OtherGeneration(
                prepare(payload, data, target).await?,
            ))
        }
        Running::OtherGeneration(supported) => Err(BackendError::new(
            ErrorCode::Unsupported,
            format!(
                "the running daemon speaks protocol generation {supported:?}, and this build \
                 speaks {PROTOCOL_GENERATION}; stop it with `{} stop`, then install again",
                data.launcher().display()
            ),
        )
        .with_reason("protocol_mismatch")
        .into()),
        Running::Unreachable(why) => Err(unavailable(
            "daemon_unreachable",
            format!(
                "another process holds {} but no daemon answered ({why}); the daemon, the \
                 service and the runtime were left alone. A daemon that is still starting \
                 answers in a moment; otherwise stop it where it runs, in its terminal or its \
                 service manager, then install again",
                data.lock().display()
            ),
        )),
        Running::None(lock) => {
            check_ownership(data, place.namespace, &lock)?;
            Ok(Ready::Idle(lock))
        }
    }
}

async fn check_other_generation_idle(place: &Place) -> Result<(), ServiceError> {
    let data = &place.data;
    match lifecycle::running_work_through_launcher(place).await {
        Ok(0) => Ok(()),
        Ok(total) => Err(BackendError::new(
            ErrorCode::Busy,
            format!(
                "the running daemon of another protocol generation runs {total} piece(s) of \
                 work; nothing was installed. Install again once it is idle, or pass \
                 --interrupt-work"
            ),
        )
        .with_reason("running_work")
        .into()),
        Err(why) => Err(unavailable(
            "daemon_unreachable",
            format!(
                "cannot ask the running daemon of another protocol generation for its running \
                 work through {}: {why}; nothing was installed",
                data.launcher().display()
            ),
        )),
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "the forward path's wait for the new build ends at the install's own forward deadline"
)]
async fn forward(
    o: &InstallOptions,
    payload: &Payload,
    target: &str,
    host: &ServiceHost,
    spec: &ServiceSpec,
    ready: Ready,
    progress: &mut Progress,
    deadline: tokio::time::Instant,
) -> Result<ServiceStatus, ServiceError> {
    let place = &o.place;
    let data = &place.data;
    let mut notes = Vec::new();
    let mut unloaded = false;
    let (installed, data_lock) = match ready {
        Ready::Answering { client, installed } => {
            let lock = stop_running(data, client, &installed, progress).await?;
            progress.stopped = true;
            (installed, lock)
        }
        Ready::OtherGeneration(installed) => {
            progress.touched = true;
            lifecycle::stop_through_launcher(place)
                .await
                .map_err(|why| unavailable("daemon_stop_failed", why))?;
            let lock = lifecycle::acquire_within(&data.lock())
                .await
                .map_err(|why| unavailable("daemon_stop_failed", why))?;
            progress.stopped = true;
            (installed, lock)
        }
        Ready::Idle(lock) => {
            progress.touched = true;
            unloaded = host.unload().await?;
            check_port(place.port)?;
            (prepare(payload, data, target).await?, lock)
        }
    };
    if o.clear_stop {
        lifecycle::clear_stop(data).map_err(|message| unavailable("data_dir_unusable", message))?;
    }
    let activation_ms = minicode_kernel::now_ms();
    fault::reset(data.root()).map_err(|error| {
        unavailable(
            "data_dir_unusable",
            format!("cannot reset the failed-start count: {error}"),
        )
    })?;
    payload::activate(data, &installed.path, target)
        .map_err(|error| unavailable("runtime_unusable", error.message))?;
    notes.extend(payload::remove_replaced_records(data));
    if installed.reused {
        notes.push(format!(
            "reused the installed runtime {}",
            installed.path.display()
        ));
    } else {
        let mut keep = vec![installed.path.as_path()];
        keep.extend(installed.previous.as_deref());
        notes.extend(payload::prune(data, &keep));
    }
    notes.extend(
        installed
            .absent
            .iter()
            .map(|name| format!("{name} is not in this payload; only {target} was installed")),
    );
    unloaded |= host.unload().await?;
    if unloaded {
        notes.push(format!(
            "unloaded the service registered as {LABEL} / {UNIT}, whatever it ran, and loaded \
             this build's"
        ));
    }
    data_lock.release();
    host.load(&host.render(spec)).await?;
    control::wait_serving(data, Some(payload.build_id()), activation_ms, deadline)
        .await
        .map_err(|why| control::not_started(data, Some(payload.build_id()), why))?;
    notes.extend(payload::record_good(data, &installed.path));
    let last = LastInstall::now(payload.build_id(), Outcome::Installed);
    if let Err(error) = outcome::record(data, &last) {
        notes.push(format!(
            "cannot record {}: {error}",
            data.last_install().display()
        ));
    }
    let mut status = status::status_of(place, Some(host), None).await;
    notes.append(&mut status.notes);
    status.notes = notes;
    Ok(status)
}

struct Left {
    message: String,
    store_refused: bool,
}

impl From<String> for Left {
    fn from(message: String) -> Left {
        Left {
            message,
            store_refused: false,
        }
    }
}

async fn recover(
    data: &DataDir,
    target: &str,
    host: &ServiceHost,
    spec: &ServiceSpec,
    before: Option<&Path>,
    good: Option<PathBuf>,
) -> Result<String, Left> {
    host.unload()
        .await
        .map_err(|error| format!("going back, the service didn't unload: {}", error.message))?;
    let lock = lifecycle::acquire_within(&data.lock())
        .await
        .map_err(|why| format!("going back, the data directory's lock wasn't free: {why}"))?;
    let current = payload::active(data)
        .ok()
        .flatten()
        .map(|active| active.runtime);
    let runtime = match good {
        Some(good) => {
            payload::activate(data, &good, target).map_err(|error| {
                format!(
                    "cannot activate the last good runtime {} again: {}",
                    good.display(),
                    error.message
                )
            })?;
            good
        }
        None => match current {
            Some(current) if before == Some(current.as_path()) => current,
            Some(current) => {
                return Err(format!(
                    "no last good runtime is recorded to go back to, so {} stays active",
                    current.display()
                )
                .into());
            }
            None => {
                return Err("no runtime was active before, so none was put back"
                    .to_owned()
                    .into());
            }
        },
    };
    let (build, bundled) = match read_payload(&runtime) {
        Ok(Some(installed)) => (
            installed.build_id().to_owned(),
            installed.is_bundled(target),
        ),
        _ => {
            return Err(format!(
                "{} holds no payload, so it wasn't started again",
                runtime.display()
            )
            .into());
        }
    };
    let spec = ServiceSpec {
        program: payload::service_program(data, target, bundled),
        ..spec.clone()
    };
    let since = minicode_kernel::now_ms();
    fault::reset(data.root())
        .map_err(|error| format!("going back, cannot reset the failed-start count: {error}"))?;
    lock.release();
    host.load(&host.render(&spec)).await.map_err(|error| {
        format!(
            "cannot load the previous build {build} again: {}",
            error.message
        )
    })?;
    match control::wait_serving(data, Some(&build), since, control::boot_deadline()).await {
        Ok(_) => Ok(match payload::record_good(data, &runtime) {
            None => format!("the previous build {build} is serving again"),
            Some(why) => format!("the previous build {build} is serving again, but {why}"),
        }),
        Err(NotServing::Fault(fault)) => Err(Left {
            store_refused: fault.reason == "schema_newer",
            message: format!(
                "the previous build {build} didn't start either: {} (fault {}). {}",
                fault.message,
                fault.reason,
                reset_advice(data)
            ),
        }),
        Err(why) => Err(format!(
            "the previous build didn't start either: {}",
            control::not_started(data, Some(&build), why).error.message
        )
        .into()),
    }
}

fn reset_advice(data: &DataDir) -> String {
    let folder = data.db().with_file_name("backups");
    let newest = std::fs::read_dir(&folder).ok().and_then(|entries| {
        entries
            .filter_map(Result::ok)
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let ms: u128 = name
                    .strip_prefix("host-")?
                    .strip_suffix("-before-migration.db")?
                    .parse()
                    .ok()?;
                Some((ms, entry.path()))
            })
            .max()
    });
    let backup = match newest {
        Some((_, path)) => format!(
            "the newest backup from before an upgrade is {}",
            path.display()
        ),
        None => format!("{} holds no backup", folder.display()),
    };
    format!(
        "If it can't open the database, {backup}, and either build needs a database reset \
         (DEV.md, Data folders)"
    )
}

pub(super) fn update_refused(data: &DataDir, error: &StoreError, serving: bool) -> ServiceError {
    let fault = serve::store_fault(error);
    let mut message = format!(
        "{}: this build cannot open {}: {error}; nothing was installed",
        fault.unwrap_or_else(|| error.kind()),
        data.db().display()
    );
    if serving {
        message.push_str(" and the running daemon keeps serving");
    }
    if fault.is_some() {
        message.push_str(". Taking this build needs a database reset (DEV.md, Data folders)");
    }
    ServiceError {
        error: BackendError::new(ErrorCode::Unavailable, message).with_reason("update_refused"),
        exit: FAULT_EXIT,
    }
}

async fn stop_running(
    data: &DataDir,
    client: Client,
    installed: &Installed,
    progress: &mut Progress,
) -> Result<FileLock, ServiceError> {
    let asked = tokio::time::timeout(
        TOOL_WITHIN,
        client.call::<BackendStop>(BackendStopParams {}),
    )
    .await;
    if let Ok(Err(CallError::Server(error))) = asked {
        let mut failure = unavailable(
            "daemon_stop_failed",
            format!("the daemon refused to stop: {}", error.message),
        );
        if let Some(note) = release(data, &client).await {
            failure.error.message = format!("{}; {note}", failure.error.message);
        }
        return Err(failure);
    }
    progress.touched = true;
    drop(client);
    lifecycle::acquire_within(&data.lock())
        .await
        .map_err(|why| {
            unavailable(
                "daemon_stop_failed",
                format!(
                    "asked the daemon to stop, but {why}; the prepared runtime {} is not in use. \
                     If the stop reached the daemon, it keeps the update reservation until it \
                     restarts, which keeps new work out: run `{} stop`, then install again",
                    installed.path.display(),
                    data.launcher().display()
                ),
            )
        })
}

async fn reserve(data: &DataDir, client: &Client, build_id: &str) -> Result<(), ServiceError> {
    let params = ReserveUpdateParams {
        build_id: build_id.to_owned(),
    };
    let answer =
        tokio::time::timeout(TOOL_WITHIN, client.call::<BackendReserveUpdate>(params)).await;
    let uncertain = |why: String| -> ServiceError {
        BackendError::new(
            ErrorCode::Unavailable,
            format!(
                "{why}; nothing was installed, and a reservation the daemon may have made is \
                 released once this command's connection closes. Install again, or run `{} stop` \
                 when the daemon doesn't answer",
                data.launcher().display()
            ),
        )
        .with_reason("reservation_uncertain")
        .uncertain()
        .into()
    };
    let result = match answer {
        Err(_) => {
            return Err(uncertain(format!(
                "the daemon didn't answer the update reservation within {} s \
                 (service_control_ms={})",
                TOOL_WITHIN.as_secs(),
                TOOL_WITHIN.as_millis()
            )));
        }
        Ok(Err(CallError::Server(error))) => return Err(error.into()),
        Ok(Err(error)) => {
            return Err(uncertain(format!(
                "the update reservation got no answer: {error}"
            )));
        }
        Ok(Ok(result)) => result,
    };
    if result.reserved {
        return Ok(());
    }
    let (reason, message) = match result.reason {
        Some(ReserveDeclined::RunningWork) => (
            "running_work",
            format!(
                "running work holds the update: {}; install again once it is idle",
                running_work(result.running.as_ref(), &result.holders)
            ),
        ),
        Some(ReserveDeclined::AlreadyReserved) => (
            "already_reserved",
            format!(
                "another update holds the daemon's reservation, which has no expiry: it clears \
                 when that update finishes or the daemon restarts. When no update is running, \
                 run `{} stop`, then install again",
                data.launcher().display()
            ),
        ),
        Some(ReserveDeclined::Unknown) | None => (
            "reservation_declined",
            "the daemon declined the update reservation".to_owned(),
        ),
    };
    Err(BackendError::new(ErrorCode::Busy, message)
        .with_reason(reason)
        .into())
}

pub fn running_work(running: Option<&RunningWork>, holders: &[WorkHolder]) -> String {
    let Some(running) = running else {
        return "work".to_owned();
    };
    let named: Vec<String> = running
        .kinds
        .iter()
        .filter(|(_, count)| **count > 0)
        .map(|(kind, count)| {
            let word = match kind.as_str() {
                "textRun" => "text run",
                "accountOperation" => "account operation",
                "accountRefresh" => "account refresh",
                "automationLaunch" => "automation launch",
                "report" => "agent report",
                "jobs" => "job",
                other => other,
            };
            let count = format!("{count} {word}{}", if *count == 1 { "" } else { "s" });
            let labels: Vec<&str> = holders
                .iter()
                .filter(|holder| holder.kind == *kind)
                .map(|holder| holder.label.as_str())
                .collect();
            match labels.len() {
                0 => count,
                n if n <= HOLDER_LABELS => format!("{count} ({})", labels.join(", ")),
                n => format!(
                    "{count} ({} and {} more)",
                    labels[..HOLDER_LABELS].join(", "),
                    n - HOLDER_LABELS
                ),
            }
        })
        .collect();
    if named.is_empty() {
        format!("{} piece(s) of work", running.total)
    } else {
        named.join(", ")
    }
}

pub(super) async fn release(data: &DataDir, client: &Client) -> Option<String> {
    let call = client.call::<BackendReleaseUpdate>(NoParams {});
    let why = match tokio::time::timeout(TOOL_WITHIN, call).await {
        Ok(Ok(_)) => return None,
        Ok(Err(error)) => format!("release failed: {error}"),
        Err(_) => format!(
            "release got no answer within {} s (service_control_ms={})",
            TOOL_WITHIN.as_secs(),
            TOOL_WITHIN.as_millis()
        ),
    };
    Some(format!(
        "{why}; the update reservation may remain until the daemon restarts, which keeps new work \
         out: run `{} stop`",
        data.launcher().display()
    ))
}

fn check_port(port: u16) -> Result<(), ServiceError> {
    let probe = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port));
    match probe {
        Ok(listener) => {
            drop(listener);
            Ok(())
        }
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            let fault = Fault::port_in_use(port);
            Err(ServiceError {
                error: BackendError::new(ErrorCode::Conflict, fault.message)
                    .with_reason(fault.reason),
                exit: FAULT_EXIT,
            })
        }
        Err(error) => Err(unavailable(
            "port_unusable",
            format!("cannot check 127.0.0.1:{port}: {error}"),
        )),
    }
}

async fn prepare(
    payload: &Payload,
    data: &DataDir,
    target: &str,
) -> Result<Installed, ServiceError> {
    let installed = payload::install_runtime(payload, data, target).map_err(payload_failure)?;
    let binary = installed.path.join(target).join(HOST_FILE);
    if let Err(error) = check_version(&binary, payload.build_id()).await {
        if !installed.reused {
            let _ = std::fs::remove_dir_all(&installed.path);
        }
        return Err(error);
    }
    Ok(installed)
}

async fn check_version(binary: &Path, build_id: &str) -> Result<(), ServiceError> {
    let guard_exe = std::env::current_exe().map_err(|error| {
        unavailable(
            "runtime_unusable",
            format!("cannot find this executable: {error}"),
        )
    })?;
    let guard = GuardConfig {
        guard_exe,
        admission: None,
    };
    let env = EnvMap(std::env::vars_os().collect());
    let output = run_probe(
        binary,
        &["--version"],
        &env,
        &guard,
        Path::new("/"),
        VERSION_TIMEOUT,
    )
    .await
    .map_err(|error| {
        unavailable(
            "runtime_unusable",
            format!("{} --version: {error}", binary.display()),
        )
    })?;
    let expected = format!("minicode-host {} ({build_id})", env!("CARGO_PKG_VERSION"));
    let actual = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if output.exit.code == Some(0) && actual == expected {
        return Ok(());
    }
    Err(unavailable(
        "runtime_unusable",
        format!(
            "{} --version: expected `{expected}`, actual `{actual}` ({})",
            binary.display(),
            output.exit
        ),
    ))
}
