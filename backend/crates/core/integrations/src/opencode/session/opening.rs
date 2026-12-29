use super::*;

pub(crate) async fn open(
    req: OpenRequest,
    windows: Windows,
) -> Result<OpenedSession, HarnessError> {
    let mut env = req.env.clone();
    if let Some(grant) = &req.grant {
        apply_grant_env(&mut env, grant);
    }
    if req.disable_builtin_subagents {
        super::super::config::deny_subagents(&mut env)
            .map_err(|message| HarnessError::Spawn { message })?;
    }
    let checkpoints = match &req.edits {
        Some(edits) => {
            let plugin = super::super::gates::install(&req.state_dir, Arc::clone(edits))?;
            super::super::config::add_plugin(&mut env, &plugin.dir)
                .map_err(|message| HarnessError::Spawn { message })?;
            Some(plugin)
        }
        None => None,
    };
    let failed = |message: String| {
        if is_auth_failure(&message) {
            HarnessError::NotAuthenticated { hint: message }
        } else {
            HarnessError::Spawn { message }
        }
    };
    let stopped = || "the OpenCode server was stopped while it opened".to_owned();
    tokio::select! {
        biased;
        () = req.terminate.cancelled() => return Err(failed(stopped())),
        checked = server::require_v2(&req.binary, &req.env, &req.guard) => checked?,
    }
    let started = tokio::select! {
        biased;
        () = req.terminate.cancelled() => Err(failed(stopped())),
        started = server::start(&req.binary, &req.cwd, &env, &req.guard) => started,
    };
    let mut server = started.map_err(|error| match error {
        HarnessError::Spawn { message } => failed(message),
        other => other,
    })?;
    let client = V2::new(
        server.http.clone(),
        req.cwd.clone(),
        req.disable_builtin_subagents,
    );
    let ready = tokio::select! {
        biased;
        () = req.terminate.cancelled() => Err(stopped()),
        ready = setup(&req, &client) => ready,
    };
    let ready = match ready {
        Ok(ready) => ready,
        Err(message) => {
            server.child.terminate().await;
            return Err(failed(message));
        }
    };

    let mut objectives =
        minicode_harness::shared::objectives::Objectives::seeded(req.objectives_delivered.clone());
    let cleared = if ready.continuity == Continuity::Resumed {
        None
    } else {
        objectives.clear()
    };
    let (signals, signals_rx) = mpsc::channel(SIGNAL_CHANNEL_CAPACITY);
    let mut opening = vec![HarnessSignal::Bound {
        resume: ResumeRef(ready.session.clone()),
        model: req.config.model.clone(),
        transcript: None,
    }];
    if let Some(message) = ready.notice {
        opening.push(HarnessSignal::Event(HarnessEvent::Error {
            message,
            continues: true,
            auth_required: false,
            unavailable: None,
        }));
    }
    opening.extend(cleared);
    opening.push(HarnessSignal::InputCapability {
        supported: client.safe_input_supported(),
    });
    for signal in opening {
        let _ = signals.try_send(signal);
    }
    let (exit_tx, exit_rx) = watch::channel(None);
    let (lookups, lookups_rx) = mpsc::unbounded_channel();
    let shared = Arc::new(Shared {
        core: Mutex::new(Core {
            objectives,
            stream: Stream::new(&ready.session)
                .with_windows(windows)
                .with_native_stop(client.native_stop_supported())
                .with_direct(client.direct_supported()),
            queue: VecDeque::new(),
            exited: false,
            resync_on_accept: None,
            revision: 0,
            resync_id: 0,
            pending_lookups: 0,
            recovered: false,
        }),
        client,
        input_gate: AsyncMutex::new(()),
        session: ready.session,
        wake: Notify::new(),
        stop: req.terminate.child_token(),
        exit: exit_rx,
        lookups,
        edits: req.edits.clone(),
        _checkpoints: checkpoints,
    });
    let identity = server.identity.clone();
    let (stdin, stdout, stderr, handle) = server.child.into_parts();
    let codec = OpenCodeCodec {
        shared: Arc::clone(&shared),
        events: Events {
            stream: Some(ready.stream),
            attempts: 0,
            reconnect_at: None,
            delay: req.reconnect_delay.unwrap_or(RECONNECT_DELAY),
        },
        lookups: lookups_rx,
        stdout: Some(LineReader::new(stdout, HARNESS_LINE_BYTES)),
        _stdin: stdin,
        stream_failure: None,
        exit: exit_tx,
    };
    let driven = Driven {
        handle,
        stderr,
        stop: shared.stop.clone(),
        signals,
        tail: server.tail,
    };
    tokio::spawn(tracing::Instrument::in_current_span(driver::drive(
        driven, codec,
    )));
    Ok(OpenedSession {
        session: Arc::new(OpenCodeSession {
            _stop_on_drop: shared.stop.clone().drop_guard(),
            shared,
        }),
        signals: signals_rx,
        process: Some(identity),
        continuity: ready.continuity,
    })
}

pub(super) async fn setup(req: &OpenRequest, api: &V2) -> Result<Ready, String> {
    api.require_auth().await?;
    let (session, continuity, notice) = resolve(req, api).await?;
    let stream = subscribe(api).await?;
    Ok(Ready {
        session,
        continuity,
        notice,
        stream,
    })
}

pub(super) async fn resolve(
    req: &OpenRequest,
    api: &V2,
) -> Result<(String, Continuity, Option<String>), String> {
    let mut continuity = Continuity::FirstStart;
    let mut notice = None;
    if let Some(ResumeRef(stored)) = &req.resume {
        match api.get_session(stored).await {
            Ok(info) => {
                let id = session_id(&info).unwrap_or_else(|| stored.clone());
                let here = session_directory(&info).is_none_or(|dir| same_dir(&dir, &req.cwd));
                if here {
                    return Ok((id, Continuity::Resumed, None));
                }
                let moved = api.move_session(&id).await.map_err(|e| {
                    format!(
                        "OpenCode could not move session {id} into {}: {}",
                        req.cwd.display(),
                        describe(&e)
                    )
                })?;
                let moved = session_id(&moved)
                    .ok_or_else(|| "OpenCode's moved session has no id.".to_owned())?;
                return Ok((moved, Continuity::Resumed, None));
            }
            Err(error) if is_not_found(&error) => {
                if req.resume_required {
                    return Err(format!(
                        "OpenCode has no session {stored} to resume: {}",
                        describe(&error)
                    ));
                }
                continuity = Continuity::Fresh {
                    reason: FreshReason::ConversationMissing,
                };
                if !req.resume_empty {
                    notice = Some(format!(
                        "OpenCode could not resume session {stored} ({}), so a new conversation started.",
                        describe(&error)
                    ));
                }
            }
            Err(error) => {
                return Err(format!(
                    "OpenCode could not resume session {stored}: {}",
                    describe(&error)
                ));
            }
        }
    }
    let created = api
        .create_session()
        .await
        .map_err(|e| format!("OpenCode could not create a session: {}", describe(&e)))?;
    let id =
        session_id(&created).ok_or_else(|| "OpenCode session response has no id.".to_owned())?;
    Ok((id, continuity, notice))
}

pub(super) async fn subscribe(api: &V2) -> Result<SseStream, String> {
    let ms = SERVER_START_TIMEOUT.as_millis();
    let mut stream = tokio::time::timeout(SERVER_START_TIMEOUT, api.events())
        .await
        .map_err(|_| {
            format!(
                "OpenCode's event stream didn't open: opencode_start_ms={ms}, still waiting after {ms} ms"
            )
        })?
        .map_err(|e| format!("OpenCode's event stream failed: {}", describe(&e)))?;
    let connected = async {
        while let Some(event) = stream.next().await {
            let event = event.map_err(|e| format!("OpenCode's event stream failed: {e}"))?;
            let frame: Option<Value> = serde_json::from_str(&event.data).ok();
            if frame
                .as_ref()
                .and_then(|f| f.get("type"))
                .and_then(Value::as_str)
                == Some("server.connected")
            {
                return Ok(());
            }
        }
        Err("OpenCode's event stream ended before server.connected".to_owned())
    };
    tokio::time::timeout(SERVER_START_TIMEOUT, connected)
        .await
        .map_err(|_| {
            format!(
                "OpenCode's event stream sent no server.connected: opencode_start_ms={ms}, still waiting after {ms} ms"
            )
        })??;
    Ok(stream)
}

pub(super) fn same_dir(dir: &str, cwd: &Path) -> bool {
    let normalize = |text: &str| text.replace('\\', "/").trim_end_matches('/').to_owned();
    if normalize(dir) == normalize(&cwd.to_string_lossy()) {
        return true;
    }
    match (std::fs::canonicalize(dir), std::fs::canonicalize(cwd)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}
