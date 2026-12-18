use super::*;
use minicode_protocol::sessions::{Coordination, DeliveryPolicy};

impl AgentService {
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
        let force = input.get("mode").and_then(Value::as_str) == Some("interrupt");
        let queued = input.get("mode").is_some_and(|mode| mode == "queue");
        if (force || queued) && (grant.mode != AgentMode::Orchestrate || named.is_none()) {
            return Err(AgentFailure::new(
                AgentErrorCode::Forbidden,
                "Only a parent can queue or interrupt a follow-up to its attached child",
            ));
        }
        let wake = addressed || kind != Coordination::Finding;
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
        let message_kind = if !addressed {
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
            coordination: (!addressed).then_some(kind),
            queue_after_turn: queued,
            attempt_id: Some(grant.run_id.clone()),
            policy: Some(if wake {
                DeliveryPolicy::Wake
            } else {
                DeliveryPolicy::Passive
            }),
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
        let result = self.sessions.store().write(move |tx| {
            let mut store = AgentStore::new(tx);
            let sender = &grant.session_id;
            let destination = match (question.as_deref(), named) {
                (Some(id), _) => store.question_source(sender, id)?,
                (_, Some(id)) => Some((id, exchange)),
                _ => store.creation(sender)?.and_then(|c| c.parent_id).map(|id| (id, exchange)),
            };
            let Some((target, exchange)) = destination else {
                return Ok(Err(AgentFailure::new(
                    AgentErrorCode::NotFound,
                    "No attached recipient or open coordination question",
                )));
            };
            if resolver.resolve(grant.token.expose()).as_ref() != Some(&grant)
                || sessions.is_retiring(&SessionId(sender.clone())) || sessions.is_retiring(&SessionId(target.clone())) {
                return Ok(Err(AgentFailure::new(AgentErrorCode::Unauthorized, NO_TURN)));
            }
            if !store.attached_pair(sender, &target)? {
                return Ok(Err(AgentFailure::new(AgentErrorCode::Forbidden, "Sessions are not an attached parent and child")));
            }
            if let Some(run) = &interrupted
                && !store.confirmed_child_stop(&target, sender, run)? {
                return Ok(Err(AgentFailure::blocked("stale_run","The child's turn did not record this parent as the actor that stopped it")));
            }
            message.to.clone_from(&target);
            message.exchange_id = exchange;
            if let Err(failure) = check_size(&message) {
                return Ok(Err(failure));
            }
            if !store.enqueue_coordination(&message, &delivery, &grant.run_id)? {
                return Ok(Err(AgentFailure::new(AgentErrorCode::StaleRequest, "This coordination request already has a delivery")));
            }
            let mut result = json!({"sessionId":target,"deliveryId":delivery,"requestId":request,"deliveryState":"stored"});
            if queued_assignment {
                result["queueId"] = json!(minicode_sessions::agents::reports::followup_queue_id(&delivery));
            }
            if let Some(id) = message.question_id {
                if kind == Coordination::Answer {
                    tx.execute("UPDATE agent_batches SET state='superseded' WHERE delivery_id=?1 AND state='pending'", [&id])?;
                }
                result["questionId"] = json!(id);
            }
            let reply = AgentReply::success(&request, result.clone());
            receipts::finish(tx, sender, &request, &json!(reply).to_string())?;
            Ok(Ok(result))
        }).await??;
        self.sessions.reports_ready().await;
        Ok(result)
    }
}

fn check_size(message: &AgentMessage) -> Result<(), AgentFailure> {
    let chars = agent_turn_text(std::slice::from_ref(message))
        .chars()
        .count();
    let max = minicode_sessions::command::PROMPT_CHARS;
    if chars as u64 > max {
        return Err(AgentFailure::new(
            AgentErrorCode::Limit,
            format!(
                "Shorten the message or share a readable input file and submit the changed payload with a new request ID. The escaped envelope exceeds the limit: report_chars={max}, asked for {chars}"
            ),
        ));
    }
    Ok(())
}
