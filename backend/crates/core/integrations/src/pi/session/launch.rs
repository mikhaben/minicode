use super::*;

pub(super) enum StartError {
    Spawn(HarnessError),
    Init(String),
    TimedOut(String),
}

pub(super) async fn start(
    spawner: &Spawner,
    launched: &Launched,
    resume: Option<&str>,
    link: &Link,
) -> Result<Arc<Process>, StartError> {
    let config = &launched.config;
    let mode = (!spawner.isolated)
        .then(|| extension::permission_mode(config))
        .flatten();
    let written = match mode {
        Some(_) => Some(extension::write_extension(&spawner.state_dir).map_err(StartError::Spawn)?),
        None => None,
    };
    let checkpoints = match (&spawner.edits, spawner.isolated) {
        (Some(_), false) => {
            Some(extension::write_checkpoints(&spawner.state_dir).map_err(StartError::Spawn)?)
        }
        _ => None,
    };
    let args = protocol::spawn_args(&SpawnInput {
        app_instructions: launched.instructions.as_deref(),
        model: config.model.as_deref(),
        resume,
        isolated: spawner.isolated,
        permission_extension: written.as_ref().map(Written::path),
        checkpoint_extension: checkpoints.as_ref().map(Written::path),
        ..SpawnInput::default()
    });
    let mut env = spawner.env.clone();
    if let Some(mode) = mode {
        env.0.insert(MODE_ENV.into(), mode.into());
    }
    let spec = CommandSpec {
        program: spawner.binary.clone(),
        args: args.into_iter().map(Into::into).collect(),
        cwd: spawner.cwd.clone(),
        env,
    };
    let child = minicode_platform::process::spawn(spec, &spawner.guard)
        .map_err(|error| StartError::Spawn(minicode_harness::shared::spawn_error(error)))?;
    let identity = child.identity().clone();
    let (stdin, stdout, stderr, handle) = child.into_parts();
    let stdin = stdin.ok_or_else(|| {
        StartError::Spawn(HarnessError::Spawn {
            message: "Pi started without a stdin pipe".into(),
        })
    })?;
    let rpc = PiRpc::start(stdin);
    let (ops, ops_rx) = mpsc::unbounded_channel();
    let (exit_tx, exit) = watch::channel(None);
    let (marks_tx, marks) = watch::channel(Marks::default());
    let mut core = Core::new();
    core.objectives = Arc::clone(&link.objectives);
    let process = Arc::new(Process {
        rpc,
        core: Mutex::new(core),
        ops,
        stop: link.stop.child_token(),
        exit,
        marks,
        launched: launched.clone(),
        identity,
        edits: spawner.edits.clone(),
    });
    let reader = JsonlReader::new(stdout, HARNESS_LINE_BYTES);
    let stdout = futures::stream::unfold(reader, |mut reader| async {
        match reader.next_value().await {
            Ok(Some(item)) => Some((item, reader)),
            Ok(None) | Err(_) => None,
        }
    });
    let codec = PiCodec {
        failure: None,
        process: Arc::clone(&process),
        stdout: Box::pin(stdout),
        ops: ops_rx,
        exit: exit_tx,
        marks: marks_tx,
        session_exit: Arc::clone(&link.exit),
        extension: written,
        checkpoints,
    };
    let driven = Driven {
        handle,
        stderr,
        stop: process.stop.clone(),
        signals: link.signals.clone(),
        tail: Tail::default(),
    };
    tokio::spawn(tracing::Instrument::in_current_span(driver::drive(
        driven, codec,
    )));
    let limit = if spawner.isolated { TEXT_INIT } else { INIT };
    let failure = match process
        .rpc
        .request(json!({"type": "get_state"}), limit)
        .await
    {
        Ok(data) => {
            let state = protocol::session_state(&data);
            match state.session_id.clone() {
                Some(id) => {
                    process.core().adopt(id, state);
                    if resume != Some(process.core().session_id.as_str()) {
                        let reset = lock(&link.objectives).clear();
                        if let Some(HarnessSignal::Event(event)) = reset {
                            let _ = process.ops.send(Op::EmitAny(vec![event]));
                        }
                    }
                    return Ok(process);
                }
                None => Some("Pi reported no session id in get_state".to_owned()),
            }
        }
        Err(RpcError::Closed { .. }) => None,
        Err(error @ RpcError::Timeout { .. }) => {
            process.retire().await;
            return Err(StartError::TimedOut(error.to_string()));
        }
        Err(error) => Some(error.to_string()),
    };
    process.retire().await;
    let message = failure.unwrap_or_else(|| {
        process
            .core()
            .exit_message
            .clone()
            .unwrap_or_else(|| "Pi exited before it answered get_state".into())
    });
    Err(StartError::Init(message))
}

pub(super) fn start_failed(error: StartError) -> HarnessError {
    match error {
        StartError::Spawn(error) => error,
        StartError::TimedOut(message) => HarnessError::StartTimedOut { message },
        StartError::Init(message) if protocol::asks_sign_in(&message) => {
            HarnessError::NotAuthenticated { hint: message }
        }
        StartError::Init(message) => HarnessError::Spawn { message },
    }
}

pub(crate) struct Opening<'a> {
    pub objectives_delivered: Option<&'a str>,
    pub terminate: &'a CancellationToken,
    pub launched: Launched,
    pub resume: Option<&'a str>,
    pub resume_empty: bool,
    pub resume_required: bool,
}

pub(crate) struct Opened {
    pub session: Arc<PiSession>,
    pub signals: mpsc::Receiver<HarnessSignal>,
    pub process: ProcessIdentity,
    pub continuity: Continuity,
}

impl From<Opened> for OpenedSession {
    fn from(opened: Opened) -> Self {
        OpenedSession {
            session: opened.session,
            signals: opened.signals,
            process: Some(opened.process),
            continuity: opened.continuity,
        }
    }
}

pub(crate) async fn open(spawner: Spawner, opening: Opening<'_>) -> Result<Opened, HarnessError> {
    let (signals, signals_rx) = mpsc::channel(SIGNAL_CHANNEL_CAPACITY);
    let (exit, exit_rx) = watch::channel(None);
    let link = Link {
        signals,
        stop: opening.terminate.child_token(),
        exit: Arc::new(exit),
        objectives: Arc::new(Mutex::new(
            minicode_harness::shared::objectives::Objectives::seeded(
                opening.objectives_delivered.map(String::from),
            ),
        )),
    };
    let (process, notice, continuity) = launch(
        &spawner,
        &opening.launched,
        opening.resume,
        opening.resume_empty,
        opening.resume_required,
        &link,
    )
    .await?;
    bind(&link, &process, notice).await;
    let identity = process.identity.clone();
    let session = PiSession {
        _stop_on_drop: link.stop.clone().drop_guard(),
        spawner,
        link,
        current: Mutex::new(process),
        turns: tokio::sync::Mutex::new(()),
        exit: exit_rx,
    };
    Ok(Opened {
        session: Arc::new(session),
        signals: signals_rx,
        process: identity,
        continuity,
    })
}

pub(super) async fn launch(
    spawner: &Spawner,
    launched: &Launched,
    resume: Option<&str>,
    resume_empty: bool,
    resume_required: bool,
    link: &Link,
) -> Result<(Arc<Process>, Option<String>, Continuity), HarnessError> {
    let Some(id) = resume.map(str::trim).filter(|id| !id.is_empty()) else {
        let process = start(spawner, launched, None, link)
            .await
            .map_err(start_failed)?;
        return Ok((process, None, Continuity::FirstStart));
    };
    let reason = match start(spawner, launched, Some(id), link).await {
        Ok(process) => {
            let named = process.core().session_id.clone();
            if named == id {
                process.core().wrote = true;
                return Ok((process, None, Continuity::Resumed));
            }
            if resume_required {
                process.retire().await;
                return Err(HarnessError::ConversationLost {
                    message: format!("Pi could not resume session {id} (it started {named})"),
                });
            }
            let notice = (!resume_empty).then(|| lost(id, &format!("it started {named}")));
            let fresh = Continuity::Fresh {
                reason: FreshReason::OtherConversation,
            };
            return Ok((process, notice, fresh));
        }
        Err(StartError::Init(reason)) => reason,
        Err(error) => return Err(start_failed(error)),
    };
    if resume_required {
        return Err(if protocol::asks_sign_in(&reason) {
            HarnessError::NotAuthenticated { hint: reason }
        } else {
            HarnessError::ConversationLost {
                message: format!("Pi could not resume session {id} ({reason})"),
            }
        });
    }
    let process = start(spawner, launched, None, link)
        .await
        .map_err(start_failed)?;
    let notice = (!resume_empty).then(|| lost(id, &reason));
    let fresh = Continuity::Fresh {
        reason: FreshReason::ResumeFailed,
    };
    Ok((process, notice, fresh))
}

pub(super) fn lost(id: &str, reason: &str) -> String {
    format!("Pi could not resume session {id} ({reason}), so a new session started.")
}

pub(super) async fn bind(link: &Link, process: &Process, notice: Option<String>) {
    let ended = {
        let mut core = process.core();
        let mut opening = vec![HarnessSignal::Bound {
            resume: ResumeRef(core.session_id.clone()),
            model: core.model.clone(),
            transcript: core.session_file.clone(),
        }];
        opening.extend(notice.map(|message| {
            HarnessSignal::Event(HarnessEvent::Error {
                message,
                continues: true,
                auth_required: false,
                unavailable: None,
            })
        }));
        if core.exited {
            Some(opening)
        } else {
            core.bind(opening);
            None
        }
    };
    let Some(mut opening) = ended else {
        process.op(Op::Flush);
        return;
    };
    let receipt = wait_exit(&process.exit).await;
    link.exit.send_replace(Some(receipt));
    opening.push(HarnessSignal::Exited {
        code: receipt.code,
        signal: receipt.signal,
    });
    for signal in opening {
        if link.signals.send(signal).await.is_err() {
            return;
        }
    }
}
