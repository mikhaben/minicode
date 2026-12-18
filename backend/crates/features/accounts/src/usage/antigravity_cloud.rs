use hyper::http::Method;
use serde_json::{Value, json};

use minicode_platform::http::{HttpClient, HttpOutcome, HttpRequest};
use minicode_platform::{HostOs, host_os};
use minicode_protocol::accounts::UsageFailureReason;

use super::antigravity::google_meters;
use super::{
    Brand, Miss, Read, Reply, USAGE_TIMEOUT, answered, header, https, missed, provider_failure,
    retry_from, send, success, unanswered,
};
use crate::env::AccountsEnv;
use crate::http::{RESPONSE_BYTES, bearer};
use crate::meters::Meters;

const CLOUD_CODE_URLS: [&str; 2] = [
    "https://cloudcode-pa.googleapis.com",
    "https://daily-cloudcode-pa.googleapis.com",
];
const QUOTA_SUMMARY_URLS: [&str; 2] = [
    "https://daily-cloudcode-pa.googleapis.com",
    "https://cloudcode-pa.googleapis.com",
];
const LOAD_CODE_ASSIST_PATH: &str = "/v1internal:loadCodeAssist";
const QUOTA_SUMMARY_PATH: &str = "/v1internal:retrieveUserQuotaSummary";
const SUBSCRIPTION_REQUIRED_REASON: &str = "SUBSCRIPTION_REQUIRED";
const NO_SUBSCRIPTION_MESSAGE: &str = "This Google account has no active Antigravity subscription";

pub(crate) fn antigravity_user_agent() -> String {
    let os = match host_os() {
        HostOs::MacOs => "darwin",
        HostOs::Linux => "linux",
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "amd64"
    };
    format!("antigravity/hub/2.24.0 (aidev_client; os_type={os}; arch={arch})")
}

#[derive(Debug, Clone, Default)]
pub(crate) struct CodeAssistInfo {
    pub(crate) project: Option<String>,
    pub(crate) plan: Option<String>,
}

enum CodeAssistOutcome {
    Ok(CodeAssistInfo),
    Unauthorized,
    SubscriptionRequired,
    Failed,
}

fn post_json(url: &str, access: &str, body: Value) -> HttpRequest {
    https(
        Method::POST,
        url,
        vec![
            bearer(access),
            header("Accept", "application/json"),
            header("Content-Type", "application/json"),
            header("User-Agent", antigravity_user_agent()),
        ],
        Some(body.to_string()),
        USAGE_TIMEOUT,
        RESPONSE_BYTES,
    )
}

fn load_code_assist_body() -> Value {
    json!({
        "metadata": {
            "ideType": "ANTIGRAVITY",
            "platform": "PLATFORM_UNSPECIFIED",
            "pluginType": "GEMINI",
        }
    })
}

pub(crate) fn parse_google_plan(body: &Value) -> Option<String> {
    let paid = body.get("paidTier").and_then(Value::as_object);
    if let Some(id) = paid
        .and_then(|tier| tier.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
    {
        match id {
            "g1-pro-tier" => return Some("Google AI Pro".to_owned()),
            "g1-ultra-tier" => return Some("Google AI Ultra".to_owned()),
            "g1-ultra-lite-tier" => return Some("Google AI Ultra Lite".to_owned()),
            _ => {}
        }
    }
    let raw_name = paid
        .and_then(|tier| tier.get("name"))
        .and_then(Value::as_str)
        .or_else(|| {
            body.get("currentTier")
                .and_then(Value::as_object)
                .and_then(|tier| tier.get("name"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|name| !name.is_empty())?;
    let lowered = raw_name.to_ascii_lowercase();
    if lowered.contains("ultra lite") {
        Some("Google AI Ultra Lite".to_owned())
    } else if lowered.contains("ultra") {
        Some("Google AI Ultra".to_owned())
    } else if lowered.contains("pro") {
        Some("Google AI Pro".to_owned())
    } else {
        Some(raw_name.to_owned())
    }
}

fn parse_project(body: &Value) -> Option<String> {
    match body.get("cloudaicompanionProject") {
        Some(Value::String(project)) => {
            let trimmed = project.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
        Some(Value::Object(map)) => map
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned),
        _ => None,
    }
}

fn is_subscription_required(body: &[u8]) -> bool {
    let Ok(parsed) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    parsed
        .get("error")
        .and_then(|error| error.get("details"))
        .and_then(Value::as_array)
        .is_some_and(|details| {
            details.iter().any(|detail| {
                detail
                    .get("reason")
                    .and_then(Value::as_str)
                    .is_some_and(|reason| reason == SUBSCRIPTION_REQUIRED_REASON)
            })
        })
}

async fn load_code_assist(http: &dyn HttpClient, access: &str) -> CodeAssistOutcome {
    for base in CLOUD_CODE_URLS {
        let url = format!("{base}{LOAD_CODE_ASSIST_PATH}");
        let request = post_json(&url, access, load_code_assist_body());
        match http.send(request).await {
            Ok(HttpOutcome::Response { status, body, .. }) if success(status) => {
                if let Ok(parsed) = serde_json::from_slice::<Value>(&body) {
                    return CodeAssistOutcome::Ok(CodeAssistInfo {
                        project: parse_project(&parsed),
                        plan: parse_google_plan(&parsed),
                    });
                }
            }
            Ok(HttpOutcome::Response { status: 401, .. }) => {
                return CodeAssistOutcome::Unauthorized;
            }
            Ok(HttpOutcome::Response {
                status: 403, body, ..
            }) if is_subscription_required(&body) => {
                return CodeAssistOutcome::SubscriptionRequired;
            }
            _ => {}
        }
    }
    CodeAssistOutcome::Failed
}

pub(crate) async fn fetch_google_plan(http: &dyn HttpClient, access: &str) -> Option<String> {
    match load_code_assist(http, access).await {
        CodeAssistOutcome::Ok(info) => info.plan,
        _ => None,
    }
}

fn is_complete_gemini(meters: &Meters) -> bool {
    let has_session = meters
        .windows
        .iter()
        .any(|window| window.kind == minicode_protocol::accounts::LimitWindowKind::Session);
    let has_weekly = meters
        .windows
        .iter()
        .any(|window| window.kind == minicode_protocol::accounts::LimitWindowKind::Weekly);
    has_session && has_weekly
}

fn merge_meters(mut primary: Meters, secondary: Meters) -> Meters {
    for window in secondary.windows {
        let exists = primary
            .windows
            .iter()
            .any(|have| have.kind == window.kind && have.model == window.model);
        if !exists {
            primary.windows.push(window);
        }
    }
    for reset in secondary.resets {
        if !primary.resets.iter().any(|have| have.id == reset.id) {
            primary.resets.push(reset);
        }
    }
    primary
}

pub(super) async fn cloud_code_usage(env: &AccountsEnv, access: &str) -> (Read, Option<String>) {
    let (project, plan) = match load_code_assist(&*env.http, access).await {
        CodeAssistOutcome::Ok(info) => (info.project, info.plan),
        CodeAssistOutcome::Unauthorized => {
            return (provider_failure(Brand::Google, 401, b""), None);
        }
        CodeAssistOutcome::SubscriptionRequired => {
            return (
                missed(
                    Miss::NoUsage,
                    UsageFailureReason::NoSubscription,
                    NO_SUBSCRIPTION_MESSAGE,
                ),
                None,
            );
        }
        CodeAssistOutcome::Failed => (None, None),
    };
    let body = match &project {
        Some(project) => json!({ "project": project }),
        None => json!({}),
    };
    let mut best: Option<Meters> = None;
    let mut last_error: Option<Read> = None;
    for base in QUOTA_SUMMARY_URLS {
        let url = format!("{base}{QUOTA_SUMMARY_PATH}");
        let request = post_json(&url, access, body.clone());
        match send(env, request).await {
            Reply::Response { status, body, .. } if success(status) => {
                if let Some(meters) = serde_json::from_slice::<Value>(&body)
                    .ok()
                    .and_then(|quota| google_meters(&quota, env.clock.now_ms()))
                {
                    let combined = match best.take() {
                        Some(previous) => merge_meters(previous, meters),
                        None => meters,
                    };
                    if is_complete_gemini(&combined) {
                        return (
                            answered(Ok(combined), "Google reported no quota for this account"),
                            plan,
                        );
                    }
                    best = Some(combined);
                } else {
                    last_error = Some(missed(
                        Miss::Failed,
                        UsageFailureReason::UnexpectedResponse,
                        "Google's quota answer held no quota summary",
                    ));
                }
            }
            Reply::Response {
                status: 403, body, ..
            } if is_subscription_required(&body) => {
                return (
                    missed(
                        Miss::NoUsage,
                        UsageFailureReason::NoSubscription,
                        NO_SUBSCRIPTION_MESSAGE,
                    ),
                    plan,
                );
            }
            Reply::Response {
                status: 401,
                body,
                headers,
            } => {
                return (
                    retry_from(provider_failure(Brand::Google, 401, &body), env, &headers),
                    plan,
                );
            }
            Reply::Response {
                status,
                body,
                headers,
            } => {
                last_error = Some(retry_from(
                    provider_failure(Brand::Google, status, &body),
                    env,
                    &headers,
                ));
            }
            reply => {
                last_error = Some(unanswered(Brand::Google, reply));
            }
        }
    }
    if let Some(meters) = best {
        return (
            answered(Ok(meters), "Google reported no quota for this account"),
            plan,
        );
    }
    (
        last_error.unwrap_or_else(|| {
            missed(
                Miss::Failed,
                UsageFailureReason::UnexpectedResponse,
                "Google's quota answer held no quota summary",
            )
        }),
        plan,
    )
}
