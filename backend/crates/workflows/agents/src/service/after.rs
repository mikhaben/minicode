use super::*;
use crate::store::waiting::Prerequisite;
use minicode_protocol::sessions::DeliveryPolicy;
use minicode_sessions::agents::reports::followup_queue_id;
use minicode_sessions::command::PROMPT_CHARS;
use minicode_transcript::agent_app::agent_turn_text;

fn invalid(message: &str) -> AgentFailure {
    AgentFailure::new(AgentErrorCode::InvalidInput, message)
}

fn after(input: &Map<String, Value>) -> Result<Vec<String>, AgentFailure> {
    let ids = input
        .get("after")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("Supply a JSON list of child session IDs"))?;
    let max = crate::store::team::TEAM_DEPENDENCIES_MAX;
    if ids.len() > max {
        return Err(AgentFailure::new(
            AgentErrorCode::Limit,
            format!(
                "Use fewer prerequisites: team_dependencies={max}, asked for {}",
                ids.len()
            ),
        ));
    }
    let mut bound = Vec::new();
    for id in ids {
        let id = id
            .as_str()
            .ok_or_else(|| invalid("Each prerequisite must be a session ID"))?
            .to_owned();
        if id.is_empty() || bound.contains(&id) {
            return Err(invalid(
                "Each prerequisite must be a distinct attached child",
            ));
        }
        bound.push(id);
    }
    Ok(bound)
}

fn task_identity(task: &mut AgentMessage, grant: &TurnGrant, request: &str) {
    task.queue_after_turn = true;
    task.attempt_id = Some(grant.run_id.clone());
    task.delivery_id = Some(format!("coord:{}:{request}", grant.session_id));
    task.policy = Some(DeliveryPolicy::Wake);
}

fn check_fit(messages: &[AgentMessage], count: usize) -> Result<(), AgentFailure> {
    let chars = agent_turn_text(messages).chars().count() + count * crate::store::OUTCOME_CHARS;
    if chars > PROMPT_CHARS as usize {
        return Err(AgentFailure::new(
            AgentErrorCode::Limit,
            format!(
                "Shorten the task and release text or use fewer prerequisites: report_chars={PROMPT_CHARS}, asked for {chars}"
            ),
        ));
    }
    Ok(())
}

fn bind(
    store: &AgentStore<'_>,
    owner: &str,
    to: &str,
    ids: &[String],
) -> Result<Vec<Prerequisite>, AgentFailure> {
    let mut bound = Vec::new();
    for id in ids {
        let Some(reference) = store.bind(owner, id).map_err(StoreError::from)? else {
            return Err(invalid(
                "Each prerequisite must be your attached child with an assignment",
            ));
        };
        if id == to {
            return Err(invalid("A session cannot wait on itself"));
        }
        if reference.blocked() {
            return Err(AgentFailure::blocked(
                "prerequisite_failed",
                format!("The assigned work on {id} did not succeed"),
            ));
        }
        bound.push(reference);
    }
    Ok(bound)
}

impl AgentService {
    pub(crate) async fn check_after(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
        body: &str,
        request: &str,
    ) -> Result<(), AgentFailure> {
        if !input.contains_key("after") {
            return Ok(());
        }
        let ids = after(input)?;
        self.refuse_remote_wait(grant, &ids).await?;
        if ids.is_empty() {
            return Err(invalid(
                "sessions start --after requires at least one prerequisite",
            ));
        }
        let mut task = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Task,
            from: grant.session_id.clone(),
            to: Uuid::nil().to_string(),
            generation: Some(1),
            body: body.into(),
            request_id: Some(request.into()),
            exchange_id: self.caller_exchange(grant).await,
            ..Default::default()
        };
        task_identity(&mut task, grant, request);
        check_fit(&[task], ids.len())?;
        let owner = grant.session_id.clone();
        self.sessions
            .store()
            .read(move |conn| Ok(bind(&AgentStore::new(conn), &owner, "", &ids).map(drop)))
            .await?
    }

    async fn refuse_remote_wait(
        &self,
        grant: &TurnGrant,
        ids: &[String],
    ) -> Result<(), AgentFailure> {
        let Some(remote) = &self.remote_children else {
            return Ok(());
        };
        let caller = Self::caller_of(grant);
        for id in ids {
            if remote
                .is_remote_child(&caller, id)
                .await
                .map_err(from_backend)?
            {
                return Err(AgentFailure::new(
                    AgentErrorCode::Unsupported,
                    format!(
                        "{id} runs on another machine, and --after only orders children on this \
                         one; wait for its outcome, then send the next task"
                    ),
                )
                .with_data(json!({ "reason": "remote_child_after_unsupported" })));
            }
        }
        Ok(())
    }

    pub(super) async fn send_after(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
        request: &str,
    ) -> Result<Value, AgentFailure> {
        let target = input
            .get("to")
            .or_else(|| input.get("sessionId"))
            .and_then(Value::as_str)
            .filter(|id| *id != "parent")
            .ok_or_else(|| invalid("Target one of your attached children"))?;
        let mut named = after(input)?;
        named.push(target.to_owned());
        self.refuse_remote_wait(grant, &named).await?;
        let mode = input.get("mode").and_then(Value::as_str);
        if !(mode == Some("queue") || (mode.is_none() && after(input)?.is_empty())) {
            return Err(invalid(
                "Use --mode queue to wait or --after '[]' to release a waiting assignment",
            ));
        }
        let body = actions::prompt(input.get("prompt"))?;
        let task = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Task,
            from: grant.session_id.clone(),
            to: target.to_owned(),
            request_id: Some(request.into()),
            body,
            exchange_id: self.caller_exchange(grant).await,
            ..Default::default()
        };
        self.assign_after(grant, input, request, task, json!({"sessionId":target}))
            .await
    }

    pub(crate) async fn assign_after(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
        request: &str,
        mut task: AgentMessage,
        mut result: Value,
    ) -> Result<Value, AgentFailure> {
        let ids = after(input)?;
        task_identity(&mut task, grant, request);
        check_fit(std::slice::from_ref(&task), ids.len())?;
        let request = request.to_owned();
        let grant = grant.clone();
        let sessions = self.sessions.clone();
        let resolver = self.grants.clone();
        let result = self
            .sessions
            .store()
            .write(move |tx| {
                let owner = &grant.session_id;
                let to = task.to.clone();
                let mut store = AgentStore::new(tx);
                if resolver.resolve(grant.token.expose()).as_ref() != Some(&grant)
                    || sessions.is_retiring(&SessionId(owner.clone()))
                    || sessions.is_retiring(&SessionId(to.clone()))
                {
                    return Ok(Err(AgentFailure::new(
                        AgentErrorCode::Unauthorized,
                        NO_TURN,
                    )));
                }
                if store.parent(&to)?.as_deref() != Some(owner)
                    || !store.attached_pair(owner, &to)?
                {
                    return Ok(Err(invalid("Target one of your attached children")));
                }
                if store.tree_paused(owner)? || store.tree_paused(&to)? {
                    return Ok(Err(commands::tree_paused()));
                }
                let current = store.waiting(&to)?;
                let (delivery, waiting) = if ids.is_empty() {
                    let Some(mut assignment) = current else {
                        return Ok(Err(invalid("This session has no waiting assignment")));
                    };
                    assignment.task.body = format!("{}\n\n{}", task.body, assignment.task.body);
                    if let Err(failure) = check_fit(&assignment.packet(), 0) {
                        return Ok(Err(failure));
                    }
                    store.promote(&assignment)?;
                    (assignment.delivery, false)
                } else {
                    if current.is_some() {
                        let busy = AgentFailure::new(
                            AgentErrorCode::Busy,
                            "Release or stop the existing waiting assignment first",
                        );
                        return Ok(Err(busy.with_data(json!({"reason":"assignment_waiting"}))));
                    }
                    let bound = match bind(&store, owner, &to, &ids) {
                        Ok(bound) => bound,
                        Err(error) => return Ok(Err(error)),
                    };
                    let delivery = task
                        .delivery_id
                        .clone()
                        .ok_or(rusqlite::Error::InvalidQuery)?;
                    let held = store.admit_after(task, &delivery, bound)?;
                    (delivery, held)
                };
                let reason = if waiting {
                    "waiting_for_prerequisites"
                } else {
                    "queued_assignment"
                };
                let next = if waiting {
                    "Wait for the prerequisites or release this task explicitly."
                } else {
                    "The assignment is queued. Wait for its result."
                };
                result["after"] = json!(ids);
                result["requestId"] = json!(request);
                result["deliveryId"] = json!(delivery);
                result["queueId"] = json!(followup_queue_id(&delivery));
                result["deliveryState"] = json!(if waiting { "held" } else { "stored" });
                result["deliveryReason"] = json!(reason);
                result["workState"] = json!("queued");
                result["workReason"] = json!(reason);
                result["nextAction"] = json!(next);
                result["next"] = json!(next);
                let reply = AgentReply::success(&request, result.clone());
                receipts::finish(tx, owner, &request, &json!(reply).to_string())?;
                Ok(Ok(result))
            })
            .await??;
        self.sessions.reports_ready().await;
        Ok(result)
    }

    pub(super) async fn stop_or_archive(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
        request: &str,
        archive: bool,
    ) -> Result<Value, AgentFailure> {
        let id = if archive {
            SessionId(text(input, "sessionId"))
        } else {
            SessionId(self.target(grant, input).await?.session.id)
        };
        let coordinated = grant.app == AppId::MINICODE && grant.mode == AgentMode::Orchestrate;
        let stop_request = coordinated.then(|| request.to_owned());
        let waiting = if coordinated && !archive {
            self.guard(grant)?;
            let target = id.0.clone();
            self.sessions
                .store()
                .read(move |conn| {
                    Ok(AgentStore::new(conn)
                        .waiting(&target)?
                        .map(|task| task.delivery))
                })
                .await?
        } else {
            None
        };
        let result = async {
            const BEFORE_STOP: &str = "agents.stop_before_shutdown";
            if waiting.is_some() && minicode_kernel::testing::pause_armed(BEFORE_STOP) {
                let _ =
                    tokio::task::spawn_blocking(|| minicode_kernel::testing::pause(BEFORE_STOP))
                        .await;
            }
            let mut result = if archive {
                self.archive(grant, input, true, stop_request).await?
            } else {
                let stopped = if input.get("agents") == Some(&Value::Bool(true)) {
                    self.stop_all(grant, &id, stop_request).await?
                } else {
                    self.sessions
                        .stop_for_request(&id, grant.clone(), stop_request)
                        .await
                        .map_err(from_backend)?
                };
                let mut reply = json!({"sessionId":id.0,"stopped":stopped});
                if !stopped {
                    reply["alreadyStopped"] = Value::Bool(true);
                }
                reply
            };
            if coordinated {
                let (owner, request) = (grant.session_id.clone(), request.to_owned());
                result = self
                    .sessions
                    .store()
                    .write(move |tx| {
                        let mut store = AgentStore::new(tx);
                        if let Some(expected) = waiting
                            && let Some(delivery) =
                                store.drop_waiting(&owner, &id.0, &expected, &request)?
                        {
                            if let Some(object) = result.as_object_mut() {
                                object.remove("alreadyStopped");
                            }
                            result["dropped"] = json!([delivery]);
                        }
                        let blocked = store.finish_stop(Some((&owner, &request)), true)?;
                        if !blocked.is_empty() {
                            result["blocked"] = json!(blocked);
                        }
                        let reply = AgentReply::success(&request, result.clone());
                        receipts::finish(tx, &owner, &request, &json!(reply).to_string())?;
                        Ok(result)
                    })
                    .await?;
            }
            Ok(result)
        }
        .await;
        if coordinated && result.is_err() {
            let (owner, request) = (grant.session_id.clone(), request.to_owned());
            self.sessions
                .store()
                .write(move |tx| {
                    AgentStore::new(tx).finish_stop(Some((&owner, &request)), false)?;
                    Ok(())
                })
                .await?;
            self.sessions.reports_ready().await;
        }
        result
    }
}
