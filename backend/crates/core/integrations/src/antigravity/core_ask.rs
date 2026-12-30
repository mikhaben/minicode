use serde_json::Value;

use super::acp::{self, PermissionOption};
use super::elicitation::{self, Form};
use super::quota;
use minicode_harness::api::{
    HarnessError, HarnessEvent, QuestionDecision, UserQuestionReply, is_auth_failure,
};

#[derive(Debug)]
pub(super) struct PendingWarning {
    pub raw: String,
    pub body: String,
}

impl PendingWarning {
    pub(super) fn record(slot: &mut Option<Self>, raw: &str, body: &str) {
        if !slot.as_ref().is_some_and(|existing| existing.body == body) {
            *slot = Some(Self {
                raw: raw.to_owned(),
                body: body.to_owned(),
            });
        }
    }
}

const LOST_MODEL: &str = "Antigravity lost its model setting for this conversation: agy reported an unknown internal model key. Minicode sets the model again with your next message, so send it again.";

#[derive(Debug)]
pub(super) enum Ask {
    Approval(Vec<PermissionOption>),
    Question { id: String, options: Vec<String> },
    Form(Form),
}

impl Ask {
    pub(super) fn answer(
        &self,
        reply: &UserQuestionReply,
    ) -> Result<(Value, QuestionDecision), HarnessError> {
        match self {
            Ask::Question { id, options } => question_answer(id, options, reply),
            Ask::Form(_) if matches!(reply, UserQuestionReply::Skipped) => {
                Ok((elicitation::cancelled(), QuestionDecision::Skipped))
            }
            Ask::Form(form) => form
                .answer(reply)
                .map(|answer| (answer, QuestionDecision::Answered))
                .ok_or_else(|| HarnessError::Failed {
                    message: "Choose an option or write an answer on at least one Antigravity question, or skip the form.".to_owned(),
                }),
            Ask::Approval(_) => Err(HarnessError::Failed {
                message: "Antigravity asks for an approval on this request.".to_owned(),
            }),
        }
    }

    pub(super) fn cancelled(&self) -> Value {
        match self {
            Ask::Form(_) => elicitation::cancelled(),
            _ => acp::cancelled_outcome(),
        }
    }
}

fn question_answer(
    id: &str,
    options: &[String],
    reply: &UserQuestionReply,
) -> Result<(Value, QuestionDecision), HarnessError> {
    let (answers, custom) = match reply {
        UserQuestionReply::Skipped => {
            return Ok((acp::cancelled_outcome(), QuestionDecision::Skipped));
        }
        UserQuestionReply::Answered { answers, custom } => (answers, custom),
    };
    if custom.values().any(|text| !text.trim().is_empty()) {
        return Err(HarnessError::Failed {
            message: "Antigravity's question takes one of its own choices, not a written answer"
                .to_owned(),
        });
    }
    match answers.get(id).map(Vec::as_slice) {
        Some([chosen]) if options.contains(chosen) => {
            Ok((acp::selected(chosen), QuestionDecision::Answered))
        }
        _ => Err(HarnessError::Failed {
            message: format!(
                "Antigravity's question {id} takes exactly one of its choices: {}",
                options.join(", ")
            ),
        }),
    }
}

pub(super) fn lost_model_error() -> HarnessError {
    HarnessError::Failed {
        message: LOST_MODEL.to_owned(),
    }
}

pub(super) fn terminal_warning_error(body: &str) -> HarnessError {
    if is_auth_failure(body) {
        return HarnessError::NotAuthenticated {
            hint: acp::SIGN_IN_HINT.to_owned(),
        };
    }
    if quota::names_poisoned_conversation(body) {
        return HarnessError::ConversationLost {
            message: format!("Antigravity conversation can no longer be continued ({body})."),
        };
    }
    if quota::names_validation_required(body) {
        return HarnessError::Failed {
            message: format!(
                "Antigravity requires Google account verification ({body}). Verify or sign in again with `agy`, then try again."
            ),
        };
    }
    HarnessError::Failed {
        message: format!("Antigravity returned an error: {body}"),
    }
}

pub(super) fn continuing_error(cause: HarnessError) -> HarnessEvent {
    HarnessEvent::Error {
        auth_required: matches!(cause, HarnessError::NotAuthenticated { .. }),
        message: cause.to_string(),
        continues: true,
        unavailable: None,
    }
}

pub(super) fn remote_failure_with_warning(
    code: Option<i64>,
    message: &str,
    data: Option<&Value>,
    warning: Option<PendingWarning>,
) -> HarnessError {
    let detail = error_detail(data).or_else(|| warning.as_ref().map(|item| item.body.as_str()));
    remote_failure_detail(code, message, detail)
}

pub(super) fn error_detail(data: Option<&Value>) -> Option<&str> {
    match data? {
        Value::String(text) => Some(text.trim()).filter(|text| !text.is_empty()),
        Value::Object(fields) => fields
            .get("details")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|text| !text.is_empty()),
        _ => None,
    }
}

pub(super) fn remote_failure(
    code: Option<i64>,
    message: &str,
    data: Option<&Value>,
) -> HarnessError {
    remote_failure_detail(code, message, error_detail(data))
}

fn remote_failure_detail(code: Option<i64>, message: &str, detail: Option<&str>) -> HarnessError {
    if code == Some(acp::AUTH_REQUIRED)
        || is_auth_failure(message)
        || detail.is_some_and(is_auth_failure)
    {
        return HarnessError::NotAuthenticated {
            hint: acp::SIGN_IN_HINT.to_owned(),
        };
    }
    let body = match detail {
        Some(detail) if !message.contains(detail) => format!("{message}: {detail}"),
        _ => message.to_owned(),
    };
    if quota::names_poisoned_conversation(&body) {
        return HarnessError::ConversationLost {
            message: format!("Antigravity conversation can no longer be continued ({body})."),
        };
    }
    if quota::names_validation_required(&body) {
        return HarnessError::Failed {
            message: format!(
                "Antigravity requires Google account verification ({body}). Verify or sign in again with `agy`, then try again."
            ),
        };
    }
    HarnessError::Failed {
        message: format!("Antigravity refused the request: {body}"),
    }
}
