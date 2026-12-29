use super::*;
use minicode_protocol::sessions::{Coordination, DeliveryPolicy};

impl AgentService {
    pub(super) async fn get_delivery(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let id = text(input, "id");
        if id.trim().is_empty() {
            return Err(AgentFailure::new(
                AgentErrorCode::InvalidInput,
                "id must be a non-empty delivery ID",
            ));
        }
        let viewer = grant.session_id.clone();
        let app = grant.app;
        let found = self
            .sessions
            .store()
            .read(move |conn| Ok(AgentStore::new(conn).inspect_delivery_by_id(&id, &viewer, app)?))
            .await?;
        self.guard(grant)?;
        found.ok_or_else(|| AgentFailure::new(AgentErrorCode::NotFound, "Delivery was not found"))
    }

    pub(super) async fn coordinate(
        &self,
        grant: &TurnGrant,
        action: AgentAction,
        input: &Map<String, Value>,
        request: &str,
    ) -> Result<Value, AgentFailure> {
        let kind = match action {
            AgentAction::SessionsSend => Coordination::Finding,
            AgentAction::SessionsAsk => Coordination::Question,
            AgentAction::SessionsAnswer => Coordination::Answer,
            _ => unreachable!(),
        };
        let body = actions::prompt(input.get("prompt"))?;
        let named = input
            .get("sessionId")
            .or_else(|| input.get("to").filter(|to| *to != "parent"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let question = input
            .get("questionId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let addressed = action == AgentAction::SessionsSend && grant.app == AppId::MINICODE;
        let mode = input.get("mode").and_then(Value::as_str);
        let passive = addressed && mode == Some("passive");
        let force = mode == Some("interrupt");
        let queued = mode == Some("queue");
        if (force || queued) && (grant.mode != AgentMode::Orchestrate || named.is_none()) {
            return Err(AgentFailure::new(
                AgentErrorCode::Forbidden,
                "Only a parent can queue or interrupt a follow-up to its attached child",
            ));
        }
        let wake = (addressed && !passive) || kind != Coordination::Finding;
        if let (Some(id), Some(remote)) = (named.as_deref(), self.remote_children.as_ref()) {
            let caller = Self::caller_of(grant);
            if remote
                .is_remote_child(&caller, id)
                .await
                .map_err(from_backend)?
            {
                if matches!(
                    action,
                    AgentAction::SessionsAsk | AgentAction::SessionsAnswer
                ) {
                    return Err(AgentFailure::new(
                        AgentErrorCode::Unsupported,
                        "sessions ask and sessions answer are not supported for a remote child; \
                         use sessions send --to <id> --prompt <text>",
                    )
                    .with_data(json!({ "reason": "remote_child_use_send" })));
                }
                if passive {
                    return Err(AgentFailure::new(
                        AgentErrorCode::Unsupported,
                        "passive mode is not supported for a remote child; omit --mode or use \
                         --mode queue",
                    )
                    .with_data(json!({ "reason": "remote_child_passive_unsupported" })));
                }
                if force {
                    let stop_cmd = format!("stop:{}:{request}", grant.session_id);
                    let _ = remote
                        .stop(&caller, id, &stop_cmd)
                        .await
                        .map_err(from_backend)?;
                }
                let steer = !queued && !force;
                let send_cmd = format!("send:{}:{request}", grant.session_id);
                if let Some(result) = remote
                    .send(&caller, id, &send_cmd, &body, steer)
                    .await
                    .map_err(from_backend)?
                {
                    return Ok(result);
                }
            }
        }
        let mut child = None;
        if let Some(id) = &named {
            let mut target_input = Map::new();
            target_input.insert("sessionId".into(), json!(id));
            child = Some(self.target(grant, &target_input).await?);
        }
        let exchange = self.caller_exchange(grant).await;
        let resolver = self.grants.clone();
        let grant = grant.clone();
        let sessions = self.sessions.clone();
        let request = request.to_owned();
        let queued_assignment = addressed && queued;
        let message_kind = if !addressed || passive {
            AgentMessageKind::Notice
        } else if child.as_ref().is_some_and(|child| {
            child.status != SessionStatus::Running || force || queued_assignment
        }) {
            AgentMessageKind::Task
        } else {
            AgentMessageKind::Message
        };
        let delivery = question.as_ref().map_or_else(
            || format!("coord:{}:{request}", grant.session_id),
            |id| format!("answer:{id}"),
        );
        let policy = if wake {
            DeliveryPolicy::Wake
        } else {
            DeliveryPolicy::Passive
        };
        let mut message = AgentMessage {
            version: 1,
            kind: message_kind,
            body,
            from: grant.session_id.clone(),
            to: named.clone().unwrap_or_default(),
            delivery_id: Some(delivery.clone()),
            exchange_id: exchange.clone(),
            request_id: Some(request.clone()),
            question_id: if kind == Coordination::Question {
                Some(delivery.clone())
            } else {
                question.clone()
            },
            coordination: (!addressed || passive).then_some(kind),
            queue_after_turn: queued,
            attempt_id: Some(grant.run_id.clone()),
            policy: Some(policy),
            ..AgentMessage::default()
        };
        let interrupted = if force {
            check_size(&message)?;
            let child = child.as_ref().ok_or_else(|| {
                AgentFailure::new(
                    AgentErrorCode::Forbidden,
                    "An interrupt requires an attached child",
                )
            })?;
            self.check_tree(&child.session.id).await?;
            let run = child.run_id.as_ref().ok_or_else(|| {
                AgentFailure::blocked("stale_run", "The child has no active turn to interrupt")
            })?;
            let stopped = sessions
                .stop_child_turn(
                    &SessionId(child.session.id.clone()),
                    grant.clone(),
                    run.clone(),
                )
                .await
                .map_err(from_backend)?;
            if !stopped {
                return Err(AgentFailure::blocked(
                    "stale_run",
                    "The child's observed turn did not stop",
                ));
            }
            Some(run.clone())
        } else {
            None
        };
        let result = self
            .sessions
            .store()
            .write(move |tx| {
                let mut store = AgentStore::new(tx);
                let sender = &grant.session_id;
                let destination = match (question.as_deref(), named) {
                    (Some(id), _) => store.question_source(sender, id)?,
                    (_, Some(id)) => Some((id, exchange, crate::store::Route::Linked)),
                    _ => store
                        .creation(sender)?
                        .and_then(|c| c.parent_id)
                        .map(|id| (id, exchange, crate::store::Route::Linked)),
                };
                let Some((target, exchange, route)) = destination else {
                    return Ok(Err(AgentFailure::new(
                        AgentErrorCode::NotFound,
                        "No attached recipient or open coordination question",
                    )));
                };
                if resolver.resolve(grant.token.expose()).as_ref() != Some(&grant)
                    || sessions.is_retiring(&SessionId(sender.clone()))
                    || sessions.is_retiring(&SessionId(target.clone()))
                {
                    return Ok(Err(AgentFailure::new(
                        AgentErrorCode::Unauthorized,
                        NO_TURN,
                    )));
                }
                let effective_policy = if route == crate::store::Route::Team {
                    let Some((parent_id, _)) = store.same_active_team(sender, &target)? else {
                        return Ok(Err(AgentFailure::new(
                            AgentErrorCode::NotFound,
                            "No attached recipient or open coordination question",
                        )));
                    };
                    if sessions.is_retiring(&SessionId(parent_id)) {
                        return Ok(Err(AgentFailure::new(
                            AgentErrorCode::NotFound,
                            "No attached recipient or open coordination question",
                        )));
                    }
                    DeliveryPolicy::Passive
                } else {
                    if !store.attached_pair(sender, &target)? {
                        return Ok(Err(AgentFailure::new(
                            AgentErrorCode::Forbidden,
                            "Sessions are not an attached parent and child",
                        )));
                    }
                    policy
                };
                if message.kind == AgentMessageKind::Task
                    && (store.tree_paused(sender)? || store.tree_paused(&target)?)
                {
                    return Ok(Err(commands::tree_paused()));
                }
                if let Some(run) = &interrupted
                    && !store.confirmed_child_stop(&target, sender, run)?
                {
                    return Ok(Err(AgentFailure::blocked(
                        "stale_run",
                        "The child's turn did not record this parent as the actor that stopped it",
                    )));
                }
                message.to.clone_from(&target);
                message.exchange_id = exchange;
                message.policy = Some(effective_policy);
                if let Err(failure) = check_size(&message) {
                    return Ok(Err(failure));
                }
                let stored = if route == crate::store::Route::Team {
                    store.enqueue_team(&message, &delivery, &grant.run_id)?
                } else {
                    store.enqueue_coordination(&message, &delivery, &grant.run_id)?
                };
                if !stored {
                    return Ok(Err(AgentFailure::new(
                        AgentErrorCode::StaleRequest,
                        "This coordination request already has a delivery",
                    )));
                }
                let (delivery_reason, mut next_action) = store.admission_hint_for_route(
                    &target,
                    &delivery,
                    effective_policy,
                    queued_assignment,
                    route,
                )?;
                if addressed
                    && !queued_assignment
                    && let Some(note) = store.still_queued_note(&target, sender)?
                {
                    next_action = format!("{note} {next_action}");
                }
                let mut result = json!({
                    "sessionId": target,
                    "deliveryId": delivery,
                    "requestId": request,
                    "deliveryState": "stored",
                    "deliveryReason": delivery_reason,
                    "nextAction": next_action,
                });
                if queued_assignment {
                    result["queueId"] = json!(
                        minicode_sessions::agents::reports::followup_queue_id(&delivery)
                    );
                }
                if let Some(id) = message.question_id {
                    if kind == Coordination::Answer {
                        tx.execute(
                            "UPDATE agent_batches SET state='superseded' \
                         WHERE delivery_id=?1 AND state='pending'",
                            [&id],
                        )?;
                        store.reevaluate()?;
                    }
                    result["questionId"] = json!(id);
                }
                let reply = AgentReply::success(&request, result.clone());
                receipts::finish(tx, sender, &request, &json!(reply).to_string())?;
                Ok(Ok(result))
            })
            .await??;
        self.sessions.reports_ready().await;
        Ok(result)
    }
}

pub(super) fn check_size(message: &AgentMessage) -> Result<(), AgentFailure> {
    let chars = agent_turn_text(std::slice::from_ref(message))
        .chars()
        .count();
    let max = minicode_sessions::command::PROMPT_CHARS;
    if chars as u64 > max {
        return Err(AgentFailure::new(
            AgentErrorCode::Limit,
            format!(
                "Shorten the message or share a readable input file and submit the changed \
                 payload with a new request ID. The escaped envelope exceeds the limit: \
                 report_chars={max}, asked for {chars}"
            ),
        ));
    }
    Ok(())
}
