use super::*;

pub(crate) fn addressed<'a>(
    action: &'a str,
    mode: AgentMode,
    app: AppId,
    input: &mut Map<String, Value>,
) -> Result<&'a str, AgentFailure> {
    if !matches!(action, "sessions.send" | "sessions.ask") {
        return Ok(action);
    }
    let invalid = |message| AgentFailure::new(AgentErrorCode::InvalidInput, message);
    let to = input.remove("to");
    if to.is_some() && input.contains_key("sessionId") {
        return Err(invalid("Choose one target with --to or --sessionId"));
    }
    let parent = to.as_ref().and_then(Value::as_str) == Some("parent");
    if action == "sessions.ask" {
        if let Some(to) = to.filter(|_| !parent) {
            input.insert("sessionId".to_owned(), to);
        }
        return Ok(action);
    }
    if app == AppId::MINICODE {
        let delivery = input.get("mode").and_then(Value::as_str);
        let child_target = !parent && (to.is_some() || input.contains_key("sessionId"));
        if matches!(delivery, Some("queue" | "interrupt"))
            && (!child_target || mode != AgentMode::Orchestrate)
        {
            return Err(AgentFailure::new(
                AgentErrorCode::Forbidden,
                "Only a parent can queue or interrupt a follow-up to its attached child",
            ));
        }
        if delivery == Some("passive") && mode == AgentMode::Operator {
            return Err(AgentFailure::new(
                AgentErrorCode::Forbidden,
                "sessions send --mode applies only to attached parent and child sessions. Run \
                 minicode-cli help sessions send for this session's fields.",
            ));
        }
        if delivery.is_some() && !matches!(delivery, Some("passive" | "queue" | "interrupt")) {
            return Err(invalid("Delivery mode must be passive, queue or interrupt"));
        }
        if mode == AgentMode::Own && !parent {
            return Err(AgentFailure::new(
                AgentErrorCode::Forbidden,
                "This session can send only to its attached parent",
            )
            .with_data(json!({"permission":"start-agents"})));
        }
        if let Some(to) = to {
            let key = if mode == AgentMode::Operator {
                "sessionId"
            } else {
                "to"
            };
            input.insert(key.to_owned(), to);
        }
        return Ok(action);
    }
    if parent {
        if mode == AgentMode::Operator {
            return Err(invalid(
                "Operator sessions target a session id with --to or --sessionId",
            ));
        }
        input.insert("to".to_owned(), Value::String("parent".to_owned()));
        return Ok(action);
    }
    if mode == AgentMode::Own {
        return Err(AgentFailure::new(
            AgentErrorCode::Forbidden,
            "This session can send only to its attached parent",
        )
        .with_data(json!({"permission":"start-agents"})));
    }
    if let Some(to) = to {
        input.insert("sessionId".to_owned(), to);
    }
    Ok(action)
}
