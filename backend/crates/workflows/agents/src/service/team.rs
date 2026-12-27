use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use minicode_kernel::{CommandId, SessionId};
use minicode_protocol::AppId;
use minicode_protocol::agent::{AgentErrorCode, AgentReply};
use minicode_protocol::sessions::{
    AgentMessage, AgentMessageKind, AttrValue, Coordination, DeliveryPolicy,
};
use minicode_sessions::agents::AgentMode;
use minicode_sessions::agents::grants::TurnGrant;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::actions::{self, from_backend};
use crate::contract::{AgentAction, AgentFailure};
use crate::receipts;
use crate::service::{AgentService, NO_TURN, text};
use crate::store::team::{
    TEAM_ATTR_BYTES, TEAM_CHECKS_COMMAND_BYTES, TEAM_CHECKS_SUMMARY_BYTES, TEAM_CLAIM_BYTES,
    TEAM_CLAIMS_MAX, TEAM_COMMIT_BYTES, TEAM_DEPENDENCIES_MAX, TEAM_DEPENDENCY_BYTES,
    TEAM_NAME_BYTES, TEAM_READ_LIMIT_DEFAULT, TEAM_READ_LIMIT_MAX, TEAM_SUMMARY_BYTES,
    TeamReadQuery, TeamReadResult, normalize_claim_path, valid_team_name,
};
use crate::store::{AgentStore, Route};

use super::coordination::check_size;

pub(crate) fn validate_team_name(raw: &str) -> Result<String, AgentFailure> {
    let trimmed = raw.trim();
    if trimmed.len() > TEAM_NAME_BYTES {
        return Err(limit_error(
            "Team name is too long",
            "team_name_bytes",
            TEAM_NAME_BYTES,
            trimmed.len(),
        ));
    }
    if !valid_team_name(trimmed) {
        return Err(AgentFailure::new(
            AgentErrorCode::InvalidInput,
            "team must be 1 to 64 ASCII characters of a-z, 0-9, _ and -, starting with a letter \
             or digit",
        ));
    }
    Ok(trimmed.to_owned())
}

impl AgentService {
    pub(super) async fn team_list(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let filter = match input.get("team").and_then(Value::as_str) {
            Some(raw) => Some(validate_team_name(raw)?),
            None => None,
        };
        let viewer = grant.session_id.clone();
        let mode = grant.mode;
        let filter_owned = filter.clone();
        let groups =
            self.sessions
                .store()
                .read(move |conn| {
                    Ok(AgentStore::new(conn).team_groups_for(
                        &viewer,
                        mode,
                        filter_owned.as_deref(),
                    )?)
                })
                .await?;
        self.guard(grant)?;
        let Some(teams) = groups else {
            return Err(not_in_team());
        };
        if mode == AgentMode::Own && filter.is_some() && teams.is_empty() {
            return Err(AgentFailure::new(
                AgentErrorCode::NotFound,
                "Team was not found",
            ));
        }
        Ok(json!({ "teams": teams }))
    }

    pub(super) async fn team_update(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        if !["summary", "commit", "dependencies", "claims", "checks"]
            .iter()
            .any(|key| input.contains_key(*key))
        {
            return Err(AgentFailure::new(
                AgentErrorCode::InvalidInput,
                "Supply at least one of --summary, --commit, --dependencies, --claims or --checks",
            ));
        }
        let session_id = grant.session_id.clone();
        let membership = self
            .sessions
            .store()
            .read(move |conn| Ok(AgentStore::new(conn).active_team_of(&session_id)?))
            .await?;
        let Some((parent_id, team)) = membership else {
            return Err(not_in_team());
        };
        if self.sessions.is_retiring(&SessionId(parent_id.clone())) {
            return Err(not_in_team());
        }
        let mut changes: BTreeMap<String, Option<AttrValue>> = BTreeMap::new();
        if let Some(raw) = input.get("summary").and_then(Value::as_str) {
            let trimmed = raw.trim();
            if trimmed.contains('\0') {
                return Err(AgentFailure::new(
                    AgentErrorCode::InvalidInput,
                    "summary must not contain NUL bytes",
                ));
            }
            if trimmed.len() > TEAM_SUMMARY_BYTES {
                return Err(limit_error(
                    "Team summary is too long",
                    "team_summary_bytes",
                    TEAM_SUMMARY_BYTES,
                    trimmed.len(),
                ));
            }
            changes.insert(
                "team.summary".to_owned(),
                (!trimmed.is_empty()).then(|| AttrValue::Text(trimmed.to_owned())),
            );
        }
        if let Some(raw) = input.get("commit").and_then(Value::as_str) {
            let trimmed = raw.trim();
            if trimmed.contains(['\0', '\n', '\r']) {
                return Err(AgentFailure::new(
                    AgentErrorCode::InvalidInput,
                    "commit must be a single line without control characters",
                ));
            }
            if trimmed.len() > TEAM_COMMIT_BYTES {
                return Err(limit_error(
                    "Team commit reference is too long",
                    "team_commit_bytes",
                    TEAM_COMMIT_BYTES,
                    trimmed.len(),
                ));
            }
            changes.insert(
                "team.commit".to_owned(),
                (!trimmed.is_empty()).then(|| AttrValue::Text(trimmed.to_owned())),
            );
        }
        if let Some(items) = input.get("dependencies").and_then(Value::as_array) {
            if items.len() > TEAM_DEPENDENCIES_MAX {
                return Err(limit_error(
                    "Too many team dependencies",
                    "team_dependencies",
                    TEAM_DEPENDENCIES_MAX,
                    items.len(),
                ));
            }
            let mut normalized = Vec::with_capacity(items.len());
            for item in items {
                let text = item.as_str().map(str::trim).unwrap_or_default();
                if text.is_empty() || text.contains(['\0', '\n', '\r']) {
                    return Err(AgentFailure::new(
                        AgentErrorCode::InvalidInput,
                        "Each dependency must be non-empty single-line text",
                    ));
                }
                if text.len() > TEAM_DEPENDENCY_BYTES {
                    return Err(limit_error(
                        "A team dependency entry is too long",
                        "team_dependency_bytes",
                        TEAM_DEPENDENCY_BYTES,
                        text.len(),
                    ));
                }
                if !normalized.iter().any(|existing| existing == text) {
                    normalized.push(text.to_owned());
                }
            }
            if normalized.is_empty() {
                changes.insert("team.dependencies".to_owned(), None);
            } else {
                let encoded = encode_bounded_attr(&normalized)?;
                changes.insert(
                    "team.dependencies".to_owned(),
                    Some(AttrValue::Text(encoded)),
                );
            }
        }
        if let Some(items) = input.get("claims").and_then(Value::as_array) {
            if items.len() > TEAM_CLAIMS_MAX {
                return Err(limit_error(
                    "Too many team claims",
                    "team_claims",
                    TEAM_CLAIMS_MAX,
                    items.len(),
                ));
            }
            let mut normalized = Vec::with_capacity(items.len());
            for item in items {
                let raw = item.as_str().unwrap_or_default();
                if raw.trim().len() > TEAM_CLAIM_BYTES {
                    return Err(limit_error(
                        "A claimed path is too long",
                        "team_claim_bytes",
                        TEAM_CLAIM_BYTES,
                        raw.trim().len(),
                    ));
                }
                let Some(path) = normalize_claim_path(raw) else {
                    return Err(AgentFailure::new(
                        AgentErrorCode::InvalidInput,
                        format!(
                            "Invalid claimed path {raw:?}: use a clean relative path without .. \
                             or control characters"
                        ),
                    ));
                };
                if !normalized.iter().any(|existing| existing == &path) {
                    normalized.push(path);
                }
            }
            if normalized.is_empty() {
                changes.insert("team.claims".to_owned(), None);
            } else {
                let encoded = encode_bounded_attr(&normalized)?;
                changes.insert("team.claims".to_owned(), Some(AttrValue::Text(encoded)));
            }
        }
        if let Some(checks) = input.get("checks").and_then(Value::as_object) {
            let cleaned = validate_checks(checks)?;
            let encoded = encode_bounded_attr(&cleaned)?;
            changes.insert("team.checks".to_owned(), Some(AttrValue::Text(encoded)));
        }
        let now_ms = i64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis(),
        )
        .unwrap_or(i64::MAX);
        changes.insert("team.updated_at".to_owned(), Some(AttrValue::Int(now_ms)));

        self.guard(grant)?;
        self.attributes
            .patch(
                grant.app,
                &SessionId(grant.session_id.clone()),
                CommandId(Uuid::new_v4().to_string()),
                changes,
            )
            .await
            .map_err(from_backend)?;

        let id = grant.session_id.clone();
        let parent_read = parent_id.clone();
        let team_read = team.clone();
        let (published, overlaps) = self
            .sessions
            .store()
            .read(move |conn| {
                let store = AgentStore::new(conn);
                Ok((
                    store.team_published(&id)?,
                    store.team_overlaps_for(&parent_read, &team_read)?,
                ))
            })
            .await?;
        Ok(json!({
            "sessionId": grant.session_id,
            "team": team,
            "selfReported": published,
            "overlaps": overlaps,
        }))
    }

    pub(super) async fn team_message(
        &self,
        grant: &TurnGrant,
        action: AgentAction,
        input: &Map<String, Value>,
        request: &str,
    ) -> Result<Value, AgentFailure> {
        let kind = match action {
            AgentAction::TeamSend => Coordination::Finding,
            AgentAction::TeamAsk => Coordination::Question,
            _ => unreachable!(),
        };
        let target = text(input, "to");
        if target.trim().is_empty() {
            return Err(AgentFailure::new(
                AgentErrorCode::InvalidInput,
                "to must name a live teammate's sessionId",
            ));
        }
        if target == grant.session_id {
            return Err(AgentFailure::new(
                AgentErrorCode::InvalidInput,
                "Cannot send a team message to this session itself",
            ));
        }
        let body = actions::prompt(input.get("prompt"))?;
        let exchange = self.caller_exchange(grant).await;
        let delivery = format!("team:{}:{request}", grant.session_id);
        let mut message = AgentMessage {
            version: 1,
            kind: AgentMessageKind::Notice,
            body,
            from: grant.session_id.clone(),
            to: target.clone(),
            delivery_id: Some(delivery.clone()),
            exchange_id: exchange,
            request_id: Some(request.to_owned()),
            question_id: (kind == Coordination::Question).then(|| delivery.clone()),
            coordination: Some(kind),
            queue_after_turn: false,
            attempt_id: Some(grant.run_id.clone()),
            policy: Some(DeliveryPolicy::Passive),
            ..AgentMessage::default()
        };
        check_size(&message)?;

        let resolver = self.grants.clone();
        let grant = grant.clone();
        let sessions = self.sessions.clone();
        let request = request.to_owned();
        let result = self
            .sessions
            .store()
            .write(move |tx| {
                let mut store = AgentStore::new(tx);
                let sender = &grant.session_id;
                if resolver.resolve(grant.token.expose()).as_ref() != Some(&grant)
                    || grant.app != AppId::MINICODE
                    || sessions.is_retiring(&SessionId(sender.clone()))
                    || sessions.is_retiring(&SessionId(target.clone()))
                {
                    return Ok(Err(AgentFailure::new(
                        AgentErrorCode::Unauthorized,
                        NO_TURN,
                    )));
                }
                let Some((parent_id, team)) = store.same_active_team(sender, &target)? else {
                    return Ok(Err(AgentFailure::new(
                        AgentErrorCode::NotFound,
                        "Teammate was not found in your active team",
                    )));
                };
                if sessions.is_retiring(&SessionId(parent_id)) {
                    return Ok(Err(AgentFailure::new(
                        AgentErrorCode::NotFound,
                        "Teammate was not found in your active team",
                    )));
                }
                message.to.clone_from(&target);
                if !store.enqueue_team(&message, &delivery, &grant.run_id)? {
                    return Ok(Err(AgentFailure::new(
                        AgentErrorCode::StaleRequest,
                        "This team request already has a delivery",
                    )));
                }
                let (delivery_reason, next_action) = store.admission_hint_for_route(
                    &target,
                    &delivery,
                    DeliveryPolicy::Passive,
                    false,
                    Route::Team,
                )?;
                let mut result = json!({
                    "sessionId": target,
                    "team": team,
                    "deliveryId": delivery,
                    "requestId": request,
                    "deliveryState": "stored",
                    "deliveryReason": delivery_reason,
                    "nextAction": next_action,
                });
                if let Some(qid) = message.question_id {
                    result["questionId"] = json!(qid);
                }
                let reply = AgentReply::success(&request, result.clone());
                receipts::finish(tx, sender, &request, &json!(reply).to_string())?;
                Ok(Ok(result))
            })
            .await??;
        self.sessions.reports_ready().await;
        Ok(result)
    }

    pub(super) async fn team_read(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let invalid = |msg: &str| AgentFailure::new(AgentErrorCode::InvalidInput, msg);
        let delivery_id = input.get("id").and_then(Value::as_str).map(str::to_owned);
        if delivery_id.is_some()
            && (input.contains_key("with")
                || input.contains_key("team")
                || input.contains_key("limit"))
        {
            return Err(invalid(
                "Use --id alone (with optional --maxChars) to read one team message",
            ));
        }
        let limit = input
            .get("limit")
            .and_then(Value::as_i64)
            .unwrap_or(TEAM_READ_LIMIT_DEFAULT as i64);
        if limit > TEAM_READ_LIMIT_MAX as i64 {
            return Err(limit_error(
                "Too many team messages requested",
                "team_read_limit",
                TEAM_READ_LIMIT_MAX,
                limit as usize,
            ));
        }
        if limit < 1 {
            return Err(invalid("limit must be 1 to 20"));
        }
        let (default_chars, max_allowed) = if delivery_id.is_some() {
            (4_000_i64, 16_000_i64)
        } else {
            (1_200_i64, 6_000_i64)
        };
        let max_chars = input
            .get("maxChars")
            .and_then(Value::as_i64)
            .unwrap_or(default_chars);
        if !(200..=max_allowed).contains(&max_chars) {
            return Err(AgentFailure::new(
                AgentErrorCode::InvalidInput,
                format!("maxChars must be 200 to {max_allowed}"),
            ));
        }
        let with_peer = input.get("with").and_then(Value::as_str).map(str::to_owned);
        let filter_team = match input.get("team").and_then(Value::as_str) {
            Some(raw) => Some(validate_team_name(raw)?),
            None => None,
        };
        let viewer = grant.session_id.clone();
        let mode = grant.mode;
        let outcome = self
            .sessions
            .store()
            .read(move |conn| {
                Ok(AgentStore::new(conn).team_read(&TeamReadQuery {
                    viewer: &viewer,
                    mode,
                    delivery_id: delivery_id.as_deref(),
                    with_peer: with_peer.as_deref(),
                    filter_team: filter_team.as_deref(),
                    limit: limit as usize,
                    max_chars: max_chars as usize,
                })?)
            })
            .await?;
        self.guard(grant)?;
        match outcome {
            TeamReadResult::NotInTeam => Err(not_in_team()),
            TeamReadResult::NotFound => Err(AgentFailure::new(
                AgentErrorCode::NotFound,
                "Team message was not found",
            )),
            TeamReadResult::Message(message) => Ok(message),
            TeamReadResult::Messages(messages) => Ok(json!({ "messages": messages })),
        }
    }
}

fn validate_checks(checks: &Map<String, Value>) -> Result<Value, AgentFailure> {
    for key in checks.keys() {
        if !matches!(key.as_str(), "status" | "summary" | "command") {
            return Err(AgentFailure::new(
                AgentErrorCode::InvalidInput,
                format!("Unknown checks field {key:?}; allowed fields: status, summary, command"),
            ));
        }
    }
    let status = checks
        .get("status")
        .and_then(Value::as_str)
        .filter(|value| matches!(*value, "pass" | "fail" | "running" | "not_run"))
        .ok_or_else(|| {
            AgentFailure::new(
                AgentErrorCode::InvalidInput,
                "checks.status must be one of pass, fail, running, not_run",
            )
        })?;
    let summary = checks
        .get("summary")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty() && !value.contains('\0'))
        .ok_or_else(|| {
            AgentFailure::new(
                AgentErrorCode::InvalidInput,
                "checks.summary must be non-empty text of at most 512 bytes",
            )
        })?;
    if summary.len() > TEAM_CHECKS_SUMMARY_BYTES {
        return Err(limit_error(
            "Team checks summary is too long",
            "team_checks_summary_bytes",
            TEAM_CHECKS_SUMMARY_BYTES,
            summary.len(),
        ));
    }
    let mut cleaned = json!({
        "status": status,
        "summary": summary,
    });
    if let Some(raw_cmd) = checks.get("command") {
        let command = raw_cmd
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty() && !value.contains(['\0', '\n', '\r']))
            .ok_or_else(|| {
                AgentFailure::new(
                    AgentErrorCode::InvalidInput,
                    "checks.command must be non-empty single-line text of at most 256 bytes",
                )
            })?;
        if command.len() > TEAM_CHECKS_COMMAND_BYTES {
            return Err(limit_error(
                "Team checks command is too long",
                "team_checks_command_bytes",
                TEAM_CHECKS_COMMAND_BYTES,
                command.len(),
            ));
        }
        cleaned["command"] = json!(command);
    }
    Ok(cleaned)
}

fn encode_bounded_attr(value: &impl serde::Serialize) -> Result<String, AgentFailure> {
    let encoded = serde_json::to_string(value).map_err(|error| {
        AgentFailure::blocked(
            "encode_failed",
            format!("Cannot encode team attribute: {error}"),
        )
    })?;
    if encoded.len() > TEAM_ATTR_BYTES {
        return Err(limit_error(
            "Encoded team attribute exceeds the session attribute budget",
            "session_attribute_value_bytes",
            TEAM_ATTR_BYTES,
            encoded.len(),
        ));
    }
    Ok(encoded)
}

fn limit_error(prefix: &str, name: &str, max: usize, actual: usize) -> AgentFailure {
    AgentFailure::new(
        AgentErrorCode::Limit,
        format!("{prefix}: {name}={max}, asked for {actual}"),
    )
}

fn not_in_team() -> AgentFailure {
    AgentFailure::new(
        AgentErrorCode::Forbidden,
        "This session is not an active member of a team",
    )
    .with_data(json!({ "reason": "not_in_team" }))
}
