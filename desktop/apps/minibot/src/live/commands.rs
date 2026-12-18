use super::*;

pub(super) fn profile_event(
    step: Result<Step<MinibotProfileTopic>, CommandError>,
) -> Option<Event> {
    match step {
        Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
            Some(Event::Profile(Box::new(data)))
        }
        Ok(Step::End { reason, .. }) => Some(Event::SessionEnded(format!(
            "minibot.profile ended: {reason:?}"
        ))),
        Ok(_) => None,
        Err(error) => Some(Event::SessionEnded(format!("minibot.profile: {error}"))),
    }
}

pub(super) fn session_event(step: Result<Step<SessionTopic>, CommandError>) -> Option<Event> {
    match step {
        Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
            if let SessionSync::Snapshot { value, .. } = &data {
                eprintln!(
                    "home opened revision={} blocks={}",
                    value.revision,
                    value.session.blocks.len()
                );
            }
            Some(Event::Session(Box::new(data)))
        }
        Ok(Step::End { reason, .. }) => Some(Event::FeedEnded(reason.as_str().to_owned())),
        Ok(_) => None,
        Err(error) => Some(Event::FeedEnded(read_failure_reason(&error))),
    }
}

pub(super) fn read_failure_reason(error: &CommandError) -> String {
    match error {
        CommandError::Server(wire) => wire
            .reason
            .clone()
            .unwrap_or_else(|| wire.code.as_str().to_owned()),
        CommandError::Failed { reason, .. } => reason.clone(),
        other => other.to_string(),
    }
}

pub(super) fn settings_event(step: Result<Step<SettingsTopic>, CommandError>) -> Option<Event> {
    let follow_up = match step {
        Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
            match data.settings.sessions_follow_up_behavior {
                FollowUpBehavior::Unknown => FollowUp::Unavailable(FOLLOW_UP_UNAVAILABLE.into()),
                known => FollowUp::Known(known),
            }
        }
        Ok(Step::End { reason, .. }) => {
            FollowUp::Unavailable(format!("Follow-up setting unavailable ({reason:?})"))
        }
        Ok(_) => return None,
        Err(error) => FollowUp::Unavailable(format!("Follow-up setting unavailable ({error})")),
    };
    Some(Event::FollowUp(follow_up))
}

pub(super) fn follow<T: Topic>(
    mut subscription: LinkSubscription<T>,
    event: fn(Result<Step<T>, CommandError>) -> Option<Event>,
    cx: &mut Context<Live>,
) -> Task<()> {
    cx.spawn(async move |this, cx| {
        while let Some(step) = subscription.next().await {
            let Some(event) = event(step) else { continue };
            if this.update(cx, |live, cx| live.apply(event, cx)).is_err() {
                return;
            }
        }
    })
}

fn report<R: 'static>(
    answer: Task<Result<R, CommandError>>,
    send_id: Option<(String, FollowUpMethod)>,
    machine: (Entity<Machines>, MachineId),
    cx: &mut Context<Live>,
) {
    cx.spawn(async move |this, cx| {
        let outcome = match (answer.await, send_id) {
            (Ok(_), Some((send_id, _))) => CommandOutcome::Sent { send_id },
            (Ok(_), None) => return,
            (Err(CommandError::Uncertain { command_id }), Some((send_id, method))) => {
                CommandOutcome::Uncertain {
                    send_id,
                    command_id,
                    method,
                }
            }
            (Err(error), send_id) => {
                if let CommandError::Uncertain { command_id } = &error {
                    let (machines, id) = &machine;
                    machines.update(cx, |machines, _| machines.discard(id, command_id));
                }
                CommandOutcome::Failed {
                    send_id: send_id.map(|(send_id, _)| send_id),
                    message: error.to_string(),
                }
            }
        };
        let _closed = this.update(cx, |live, cx| live.apply(Event::Command(outcome), cx));
    })
    .detach();
}

fn report_request<R: 'static>(
    answer: Task<Result<R, CommandError>>,
    request_id: String,
    method: RequestMethod,
    cx: &mut Context<Live>,
) {
    cx.spawn(async move |this, cx| {
        let outcome = match answer.await {
            Ok(_) => RequestOutcome::Accepted,
            Err(CommandError::Uncertain { command_id }) => {
                RequestOutcome::Uncertain { command_id, method }
            }
            Err(CommandError::Server(wire))
                if wire
                    .reason
                    .as_deref()
                    .is_some_and(|reason| GONE_REASONS.contains(&reason)) =>
            {
                RequestOutcome::Gone
            }
            Err(CommandError::Server(wire)) if wire.reason.as_deref() == Some(SESSION_WORKING) => {
                RequestOutcome::Refused(SESSION_WORKING.to_owned())
            }
            Err(error) => RequestOutcome::Refused(error.to_string()),
        };
        let event = Event::Request {
            request_id,
            outcome,
        };
        let _closed = this.update(cx, |live, cx| live.apply(event, cx));
    })
    .detach();
}

pub(super) fn run(
    machines: &Entity<Machines>,
    id: &MachineId,
    command: Command,
    cx: &mut Context<Live>,
) {
    let machine = (machines.clone(), id.clone());
    let on = machines.read(cx);
    match command {
        Command::Send {
            send_id,
            method,
            session_id,
            text,
            attachments,
        } => {
            let sent = Some((send_id, method));
            match method {
                FollowUpMethod::Steer => {
                    let params = SessionSteerParams {
                        session_id,
                        text,
                        attachments,
                        presentation: None,
                        undo_ms: None,
                        app: None,
                    };
                    report(
                        on.request::<SessionsSteer>(id, params, cx),
                        sent,
                        machine,
                        cx,
                    );
                }
                FollowUpMethod::Queue => {
                    let params = SessionQueueParams {
                        session_id,
                        text,
                        attachments,
                        presentation: None,
                        follow_up: None,
                        undo_ms: None,
                        app: None,
                    };
                    report(
                        on.request::<SessionsQueue>(id, params, cx),
                        sent,
                        machine,
                        cx,
                    );
                }
                FollowUpMethod::Send | FollowUpMethod::EditLastTurn => {
                    let params = SessionSendParams {
                        session_id,
                        text,
                        attachments,
                        ..Default::default()
                    };
                    report(
                        on.request::<SessionsSend>(id, params, cx),
                        sent,
                        machine,
                        cx,
                    );
                }
            }
        }
        Command::Retry {
            send_id,
            method,
            command_id,
        } => {
            let sent = Some((send_id, method));
            match method {
                FollowUpMethod::Steer => {
                    let answer = on.retry::<SessionsSteer>(id, command_id, cx);
                    report(answer, sent, machine, cx);
                }
                FollowUpMethod::Queue => {
                    let answer = on.retry::<SessionsQueue>(id, command_id, cx);
                    report(answer, sent, machine, cx);
                }
                FollowUpMethod::Send | FollowUpMethod::EditLastTurn => {
                    let answer = on.retry::<SessionsSend>(id, command_id, cx);
                    report(answer, sent, machine, cx);
                }
            }
        }
        Command::Reconnect => on.reconnect(id),
        Command::ReadBlob { blob_id, size } => {
            let (machines, id) = machine;
            cx.spawn(async move |this, cx| {
                let read = read_blob(&blob_id, Some(size), MAX_ATTACHMENT_BYTES, |params| {
                    this.update(cx, |_, cx| {
                        machines.read(cx).request::<BlobsRead>(&id, params, cx)
                    })
                    .ok()
                });
                let Some(result) = read.await else {
                    return;
                };
                let svg = cx.update(|cx| cx.svg_renderer());
                let result = match result {
                    Ok(blob) => {
                        cx.background_spawn(async move { decoded_image(blob, svg) })
                            .await
                    }
                    Err(error) => Err(error),
                };
                let _closed = this.update(cx, |live, cx| {
                    live.apply(Event::Image { blob_id, result }, cx)
                });
            })
            .detach();
        }
        Command::MarkSeen {
            project_id,
            session_id,
        } => {
            let params = SessionMarkSeenParams {
                project_id,
                session_id,
                app: None,
            };
            let answer = on.request::<SessionsMarkSeen>(id, params, cx);
            cx.spawn(async move |this, cx| {
                if let Ok(result) = answer.await {
                    let _closed =
                        this.update(cx, |live, cx| live.apply(Event::Seen(result.seen_at), cx));
                }
            })
            .detach();
        }
        Command::Cancel { session_id, run_id } => {
            let params = SessionCancelParams {
                session_id,
                run_id,
                agents: None,
                app: None,
            };
            let answer = on.request::<SessionsCancel>(id, params, cx);
            report_request(answer, STOP.to_owned(), RequestMethod::Cancel, cx);
        }
        Command::Approve {
            session_id,
            run_id,
            request_id,
            decision,
        } => {
            let params = SessionApproveParams {
                session_id,
                run_id,
                request_id: RequestId(request_id.clone()),
                decision,
                app: None,
            };
            let answer = on.request::<SessionsApprove>(id, params, cx);
            report_request(answer, request_id, RequestMethod::Approve, cx);
        }
        Command::Answer {
            session_id,
            run_id,
            request_id,
            reply,
        } => {
            let params = SessionAnswerParams {
                session_id,
                run_id,
                request_id: RequestId(request_id.clone()),
                reply,
                app: None,
            };
            let answer = on.request::<SessionsAnswer>(id, params, cx);
            report_request(answer, request_id, RequestMethod::Answer, cx);
        }
        Command::RetryRequest {
            request_id,
            method: RequestMethod::Approve,
            command_id,
        } => {
            let answer = on.retry::<SessionsApprove>(id, command_id, cx);
            report_request(answer, request_id, RequestMethod::Approve, cx);
        }
        Command::RetryRequest {
            request_id,
            method: RequestMethod::Answer,
            command_id,
        } => {
            let answer = on.retry::<SessionsAnswer>(id, command_id, cx);
            report_request(answer, request_id, RequestMethod::Answer, cx);
        }
        Command::QueueRemove {
            session_id,
            queue_id,
        } => {
            let key = queue_key(&queue_id);
            let params = SessionQueueRemoveParams {
                session_id,
                queue_id,
                expected: None,
                app: None,
            };
            let answer = on.request::<SessionsQueueRemove>(id, params, cx);
            report_request(answer, key, RequestMethod::QueueRemove, cx);
        }
        Command::QueueResume { session_id } => {
            let params = SessionQueueResumeParams {
                session_id,
                app: None,
            };
            let answer = on.request::<SessionsQueueResume>(id, params, cx);
            report_request(
                answer,
                QUEUE_RESUME.to_owned(),
                RequestMethod::QueueResume,
                cx,
            );
        }
        Command::RetryRequest {
            request_id,
            method: RequestMethod::QueueRemove,
            command_id,
        } => {
            let answer = on.retry::<SessionsQueueRemove>(id, command_id, cx);
            report_request(answer, request_id, RequestMethod::QueueRemove, cx);
        }
        Command::RetryRequest {
            request_id,
            method: RequestMethod::QueueResume,
            command_id,
        } => {
            let answer = on.retry::<SessionsQueueResume>(id, command_id, cx);
            report_request(answer, request_id, RequestMethod::QueueResume, cx);
        }
        Command::UsageLimit { session_id, change } => {
            let params = SessionUsageLimitUpdateParams {
                session_id,
                dismiss: change == LimitChange::Dismiss,
                resume_at_reset: match change {
                    LimitChange::ResumeAtReset(resume) => Some(resume),
                    LimitChange::Dismiss => None,
                },
                resets_at: None,
                app: None,
            };
            let answer = on.request::<SessionsUsageLimitUpdate>(id, params, cx);
            report_request(
                answer,
                USAGE_LIMIT.to_owned(),
                RequestMethod::UsageLimit,
                cx,
            );
        }
        Command::Archive {
            project_id,
            session_id,
            stop_working,
        } => {
            let params = SessionUpdateParams {
                project_id,
                session_id,
                title: None,
                archived: Some(true),
                stop_working: stop_working.then_some(true),
                linked_work_item: None,
                fallback_models: None,
                attributes: Default::default(),
                expected_revision: None,
                app: None,
            };
            let answer = on.request::<SessionsUpdate>(id, params, cx);
            report_request(answer, ARCHIVE.to_owned(), RequestMethod::Archive, cx);
        }
        Command::RetryRequest {
            request_id,
            method: RequestMethod::Cancel,
            command_id,
        } => {
            let answer = on.retry::<SessionsCancel>(id, command_id, cx);
            report_request(answer, request_id, RequestMethod::Cancel, cx);
        }
        Command::RetryRequest {
            request_id,
            method: RequestMethod::Archive,
            command_id,
        } => {
            let answer = on.retry::<SessionsUpdate>(id, command_id, cx);
            report_request(answer, request_id, RequestMethod::Archive, cx);
        }
        Command::RetryRequest {
            request_id,
            method: RequestMethod::UsageLimit,
            command_id,
        } => {
            let answer = on.retry::<SessionsUsageLimitUpdate>(id, command_id, cx);
            report_request(answer, request_id, RequestMethod::UsageLimit, cx);
        }
    }
}
