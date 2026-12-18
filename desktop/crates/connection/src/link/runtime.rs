use super::*;

const STALE_DIAL: Duration = Duration::from_secs(2);

impl Link {
    pub(crate) fn same_connection(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.shared, &other.shared)
    }

    pub(crate) fn answered_as(&self, environment: &str) -> bool {
        self.shared.state.borrow().environment.as_deref() == Some(environment)
    }

    pub(crate) fn open_generation(&self) -> Option<u64> {
        let state = self.shared.state.borrow();
        matches!(state.status, MachineStatus::Open { .. }).then_some(state.generation)
    }
}

pub(super) async fn run(
    shared: Arc<Shared>,
    source: Arc<dyn ConnectInfoSource>,
    options: ClientOptions,
    retries: Arc<dyn RetryTimer>,
) {
    let mut delay = FIRST_RETRY_DELAY;
    let mut attempt = 0;
    let mut online = shared.online.subscribe();
    let mut direct = true;
    let publish = |status: MachineStatus, client: Option<Client>, retry_at: Option<Instant>| {
        shared.state.send_modify(|state| {
            if let Some(client) = &client {
                state.generation += 1;
                state.environment = Some(client.welcome().environment_id.clone());
            }
            state.status = status;
            state.retry_at = retry_at;
            state.client = client;
        });
    };
    'connection: loop {
        while !*online.borrow_and_update() {
            tokio::select! {
                () = shared.closed.cancelled() => break 'connection,
                _ = online.changed() => {}
            }
            delay = FIRST_RETRY_DELAY;
        }
        let started = (shared.now)();
        let dialed = dial(&*source, &options, &mut direct);
        tokio::pin!(dialed);
        let dialed = loop {
            tokio::select! {
                biased;
                () = shared.closed.cancelled() => break 'connection,
                _ = online.changed() => {
                    if !*online.borrow_and_update() {
                        publish(MachineStatus::Reconnecting {
                            attempt,
                            reason: "disconnected".into(),
                            message: "The device went offline".into(),
                        }, None, None);
                        continue 'connection;
                    }
                }
                () = shared.path_changed.notified() => {
                    if (shared.now)().saturating_duration_since(started) >= STALE_DIAL {
                        continue 'connection;
                    }
                }
                dialed = &mut dialed => break dialed,
            }
        };
        let end = match dialed {
            Ok(client) => {
                publish(
                    MachineStatus::Open {
                        welcome: Box::new(client.welcome().clone()),
                    },
                    Some(client.clone()),
                    None,
                );
                let opened = Instant::now();
                tokio::select! {
                    () = shared.closed.cancelled() => {
                        client.close();
                        break;
                    }
                    () = client.closed() => {}
                }
                if opened.elapsed() >= STABLE_CONNECTION {
                    delay = FIRST_RETRY_DELAY;
                    attempt = 0;
                }
                if shared.unresponsive.swap(false, Ordering::SeqCst) {
                    ending(
                        "unresponsive",
                        format!(
                            "No inbound frame within {} ms of probe",
                            crate::recovery::PROBE_WITHIN.as_millis()
                        ),
                        false,
                    )
                } else {
                    closed_ending(&client.state().borrow())
                }
            }
            Err(end) => end,
        };
        let retry_at = match end {
            Ending::Fail { reason, message } => {
                publish(MachineStatus::Failed { reason, message }, None, None);
                tokio::select! {
                    () = shared.closed.cancelled() => break,
                    () = shared.redial.notified() => {}
                }
                delay = FIRST_RETRY_DELAY;
                attempt = 0;
                publish(MachineStatus::Connecting, None, None);
                continue;
            }
            Ending::Retry { reason, message } => {
                attempt += 1;
                let retry_at =
                    (*online.borrow()).then(|| Instant::now() + retry_wait(delay, fastrand::f64()));
                publish(
                    MachineStatus::Reconnecting {
                        attempt,
                        reason,
                        message,
                    },
                    None,
                    retry_at,
                );
                retry_at
            }
        };
        delay = (delay * 2).min(MAX_RETRY_DELAY);
        if let Some(retry_at) = retry_at {
            tokio::select! {
                biased;
                () = shared.closed.cancelled() => break,
                _ = online.changed() => delay = FIRST_RETRY_DELAY,
                () = shared.redial.notified() => delay = FIRST_RETRY_DELAY,
                () = retries.wait(retry_at) => {}
            }
        }
    }
    publish(
        MachineStatus::Failed {
            reason: CLOSED_REASON.into(),
            message: CLOSED_MESSAGE.into(),
        },
        None,
        None,
    );
}
