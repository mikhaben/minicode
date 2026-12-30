use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use serde_json::{Value, json};

use super::acp::{self, AgentCapabilities};
use super::core_ask::{error_detail, remote_failure};
use super::managed;
use super::session::Shared;
use minicode_harness::api::{HarnessError, TurnAttachment, is_auth_failure};
use minicode_harness::shared::attachments::{FolderMime, inline_image, local_path, path_text};
use minicode_harness::shared::jsonrpc::RpcError;
use minicode_kernel::lock;

pub(super) const SETUP_TIMEOUT: Duration = Duration::from_secs(90);
pub(super) const CLOSE_TIMEOUT: Duration = Duration::from_millis(500);
pub(super) const NAME: &str = "Antigravity ACP server";

const MAX_POISONED_CONVERSATIONS: usize = 256;

#[derive(Clone, Default)]
pub(super) struct PoisonedConversations {
    ids: Arc<Mutex<VecDeque<String>>>,
}

impl PoisonedConversations {
    pub(super) fn remember(&self, id: &str) {
        let mut ids = lock(&self.ids);
        if ids.iter().any(|existing| existing == id) {
            return;
        }
        if ids.len() >= MAX_POISONED_CONVERSATIONS {
            ids.pop_front();
        }
        ids.push_back(id.to_owned());
    }

    pub(super) fn contains(&self, id: &str) -> bool {
        lock(&self.ids).iter().any(|existing| existing == id)
    }
}

pub(super) async fn authenticate_with_key(shared: &Shared) -> Result<(), HarnessError> {
    shared
        .request(
            "authenticate",
            json!({"methodId": managed::KEY_METHOD}),
            SETUP_TIMEOUT,
        )
        .await
        .map(drop)
        .map_err(|error| match error {
            RpcError::Remote { .. } => managed::key_refused(),
            other => setup_error(other),
        })
}

pub(super) async fn new_session(
    shared: &Shared,
    params: &Value,
) -> Result<(String, Value), HarnessError> {
    let result = shared
        .request("session/new", params.clone(), SETUP_TIMEOUT)
        .await
        .map_err(setup_error)?;
    let session = acp::str_field(&result, "sessionId")
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| HarnessError::Protocol {
            message: "agy did not return a session id".into(),
        })?
        .to_owned();
    Ok((session, result))
}

pub(super) enum Reopen {
    Missing(String),
    Failed(HarnessError),
}

pub(super) enum Fork {
    Fallback,
    Failed(HarnessError),
}

fn forked_id(result: &Value, source: &str) -> Option<String> {
    acp::str_field(result, "sessionId")
        .filter(|id| !id.trim().is_empty() && *id != source)
        .map(str::to_owned)
}

fn is_auth_rpc_error(error: &RpcError) -> bool {
    matches!(
        error,
        RpcError::Remote {
            code,
            message,
            data,
            ..
        } if *code == Some(acp::AUTH_REQUIRED)
            || is_auth_failure(message)
            || error_detail(data.as_deref()).is_some_and(is_auth_failure)
    )
}

pub(super) async fn fork_session(
    shared: &Shared,
    capabilities: &AgentCapabilities,
    params: &Value,
    id: &str,
) -> Result<(String, Value), Fork> {
    if !capabilities.fork || shared.is_poisoned(id) {
        return Err(Fork::Fallback);
    }
    let mut fork_params = params.clone();
    fork_params["sessionId"] = Value::from(id);
    match shared
        .request("session/fork", fork_params.clone(), SETUP_TIMEOUT)
        .await
    {
        Ok(result) => {
            return forked_id(&result, id)
                .map(|session| (session, result))
                .ok_or(Fork::Fallback);
        }
        Err(error) if is_auth_rpc_error(&error) => return Err(Fork::Failed(setup_error(error))),
        Err(error @ RpcError::Closed { .. }) => return Err(Fork::Failed(setup_error(error))),
        Err(_) => {}
    }
    if !capabilities.resume {
        return Err(Fork::Fallback);
    }
    if let Err(error) = shared
        .request("session/resume", fork_params.clone(), SETUP_TIMEOUT)
        .await
    {
        return if is_auth_rpc_error(&error) || matches!(error, RpcError::Closed { .. }) {
            Err(Fork::Failed(setup_error(error)))
        } else {
            Err(Fork::Fallback)
        };
    }
    let outcome = shared
        .request("session/fork", fork_params, SETUP_TIMEOUT)
        .await;
    if capabilities.close {
        let _ = shared
            .request("session/close", json!({"sessionId": id}), CLOSE_TIMEOUT)
            .await;
    }
    match outcome {
        Ok(result) => forked_id(&result, id)
            .map(|session| (session, result))
            .ok_or(Fork::Fallback),
        Err(error) if is_auth_rpc_error(&error) || matches!(error, RpcError::Closed { .. }) => {
            Err(Fork::Failed(setup_error(error)))
        }
        Err(_) => Err(Fork::Fallback),
    }
}

pub(super) async fn reopen(
    shared: &Shared,
    capabilities: &AgentCapabilities,
    params: &Value,
    id: &str,
) -> Result<Value, Reopen> {
    if shared.is_poisoned(id) {
        return Err(Reopen::Missing(
            "Antigravity conversation was poisoned".into(),
        ));
    }
    let mut params = params.clone();
    params["sessionId"] = Value::from(id);
    let method = if capabilities.resume {
        "session/resume"
    } else if capabilities.load {
        "session/load"
    } else {
        return Err(Reopen::Missing(
            "this agy offers neither session/resume nor session/load".into(),
        ));
    };
    shared.core().muted = method == "session/load";
    let reopened = shared.request(method, params, SETUP_TIMEOUT).await;
    shared.core().muted = false;
    match reopened {
        Ok(result) => Ok(result),
        Err(RpcError::Remote {
            code: Some(acp::RESOURCE_NOT_FOUND),
            message,
            ..
        }) => Err(Reopen::Missing(message)),
        Err(error) => Err(Reopen::Failed(setup_error(error))),
    }
}

pub(super) fn setup_error(error: RpcError) -> HarnessError {
    match error {
        RpcError::Remote {
            code,
            message,
            data,
            ..
        } if code == Some(acp::AUTH_REQUIRED)
            || is_auth_failure(&message)
            || error_detail(data.as_deref()).is_some_and(is_auth_failure) =>
        {
            remote_failure(code, &message, data.as_deref())
        }
        RpcError::Timeout { method, limit_ms } => HarnessError::StartTimedOut {
            message: format!(
                "agy did not answer {method} within {} s (antigravity_setup_timeout={} s)",
                limit_ms / 1000,
                limit_ms / 1000
            ),
        },
        RpcError::Remote { message, data, .. } => {
            let body = match error_detail(data.as_deref()) {
                Some(detail) if !message.contains(detail) => format!("{message}: {detail}"),
                _ => message,
            };
            HarnessError::Spawn {
                message: format!("{NAME}: {body}"),
            }
        }
        other => HarnessError::Spawn {
            message: format!("{NAME}: {other}"),
        },
    }
}

pub(super) fn separated_prefix(body: &str) -> Cow<'_, str> {
    if body.ends_with("\n\n") {
        Cow::Borrowed(body)
    } else if body.ends_with('\n') {
        Cow::Owned(format!("{body}\n"))
    } else {
        Cow::Owned(format!("{body}\n\n"))
    }
}

pub(super) fn text(body: &str) -> Value {
    json!({"type": "text", "text": body})
}

pub(super) fn attachment_block(
    attachment: &TurnAttachment,
    image: bool,
) -> Result<Value, HarnessError> {
    local_path(attachment, false)?;
    if image && let Some((mime, bytes)) = inline_image(attachment)? {
        return Ok(json!({
            "type": "image",
            "mimeType": mime,
            "data": base64::engine::general_purpose::STANDARD.encode(bytes),
        }));
    }
    Ok(text(&path_text(attachment, FolderMime::Normalized)))
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod attachment_tests;
