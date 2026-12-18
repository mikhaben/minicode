use std::time::Duration;

use serde_json::{Value, json};

use minicode_platform::http::{HttpClient, HttpOutcome};

use super::super::identity::text;
use super::super::oauth::CODEX_CLIENT_ID;
use super::Failure;
use super::exchange::post;

const USERCODE_URL: &str = "https://auth.openai.com/api/accounts/deviceauth/usercode";
const TOKEN_URL: &str = "https://auth.openai.com/api/accounts/deviceauth/token";

pub(crate) const VERIFY_URL: &str = "https://auth.openai.com/codex/device";

const MIN_INTERVAL_S: u64 = 3;
const DEFAULT_INTERVAL_S: u64 = 5;

const CONSECUTIVE_BLIPS: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DeviceCode {
    pub user_code: String,
    pub device_auth_id: String,
    pub interval: Duration,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Granted {
    pub authorization_code: String,
    pub code_verifier: String,
}

pub(crate) async fn request_code(http: &dyn HttpClient) -> Result<DeviceCode, Failure> {
    let body = json!({ "client_id": CODEX_CLIENT_ID }).to_string();
    let answer = http
        .send(post(USERCODE_URL, "application/json", body, None))
        .await;
    let (status, body) = response(answer, "device_code_failed")?;
    if status == 401 || status == 403 {
        return Err(Failure::new(
            "device_code_disabled",
            "Device-code sign-in is off for this OpenAI workspace",
        ));
    }
    let parsed = serde_json::from_slice::<Value>(&body).ok();
    let field = |key: &str| parsed.as_ref().and_then(|value| text(value.get(key)));
    match (status, field("user_code"), field("device_auth_id")) {
        (200..=299, Some(user_code), Some(device_auth_id)) => {
            let asked = parsed
                .as_ref()
                .and_then(|value| match value.get("interval") {
                    Some(Value::Number(number)) => number.as_u64(),
                    Some(Value::String(text)) => text.trim().parse().ok(),
                    _ => None,
                });
            let seconds = asked
                .filter(|seconds| *seconds > 0)
                .unwrap_or(DEFAULT_INTERVAL_S)
                .max(MIN_INTERVAL_S);
            Ok(DeviceCode {
                user_code,
                device_auth_id,
                interval: Duration::from_secs(seconds),
            })
        }
        _ => Err(Failure::new(
            "device_code_failed",
            format!("OpenAI didn't issue a device code (HTTP {status})"),
        )),
    }
}

pub(crate) async fn wait(http: &dyn HttpClient, code: &DeviceCode) -> Result<Granted, Failure> {
    let mut blips = 0;
    loop {
        tokio::time::sleep(code.interval).await;
        match poll(http, code).await {
            Ok(Polled::Granted(granted)) => return Ok(granted),
            Ok(Polled::Waiting) => blips = 0,
            Ok(Polled::Blip(failure)) => {
                blips += 1;
                if blips >= CONSECUTIVE_BLIPS {
                    return Err(failure);
                }
            }
            Err(failure) => return Err(failure),
        }
    }
}

enum Polled {
    Granted(Granted),
    Waiting,
    Blip(Failure),
}

async fn poll(http: &dyn HttpClient, code: &DeviceCode) -> Result<Polled, Failure> {
    let body = json!({
        "device_auth_id": code.device_auth_id,
        "user_code": code.user_code,
    })
    .to_string();
    let answer = http
        .send(post(TOKEN_URL, "application/json", body, None))
        .await;
    if let Ok(HttpOutcome::Declined(why) | HttpOutcome::Ambiguous(why)) = &answer {
        return Ok(Polled::Blip(Failure::new(
            "device_poll_failed",
            format!("The sign-in couldn't reach OpenAI: {why}"),
        )));
    }
    let (status, body) = response(answer, "device_poll_failed")?;
    if status == 403 || status == 404 {
        return Ok(Polled::Waiting);
    }
    if status == 429 || status >= 500 {
        return Ok(Polled::Blip(Failure::new(
            "device_poll_failed",
            format!("OpenAI couldn't answer the device code poll (HTTP {status})"),
        )));
    }
    let parsed = serde_json::from_slice::<Value>(&body).ok();
    let field = |key: &str| parsed.as_ref().and_then(|value| text(value.get(key)));
    match (status, field("authorization_code"), field("code_verifier")) {
        (200, Some(authorization_code), Some(code_verifier)) => Ok(Polled::Granted(Granted {
            authorization_code,
            code_verifier,
        })),
        _ => Err(Failure::new(
            "device_poll_failed",
            format!("OpenAI refused the device code (HTTP {status}); ask for a new code"),
        )),
    }
}

fn response(
    answer: Result<HttpOutcome, minicode_platform::http::HttpReadLimit>,
    reason: &'static str,
) -> Result<(u16, bytes::Bytes), Failure> {
    match answer {
        Ok(HttpOutcome::Response { status, body, .. }) => Ok((status, body)),
        Ok(HttpOutcome::Declined(why) | HttpOutcome::Ambiguous(why)) => Err(Failure::new(
            reason,
            format!("The sign-in couldn't reach OpenAI: {why}"),
        )),
        Err(limit) => Err(Failure::new(
            reason,
            format!("OpenAI's {}", super::super::usage::response_limit(limit)),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use hyper::http::Method;
    use minicode_testkit::http::FakeHttp;

    fn status(
        status: u16,
        body: &str,
    ) -> Result<HttpOutcome, minicode_platform::http::HttpReadLimit> {
        Ok(HttpOutcome::Response {
            status,
            body: Bytes::from(body.to_owned()),
            headers: Vec::new(),
        })
    }

    fn code() -> DeviceCode {
        DeviceCode {
            user_code: "ABCD-1234".into(),
            device_auth_id: "dev-1".into(),
            interval: Duration::from_secs(5),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn signin_codex_polling_waits_on_403_and_404() {
        let http = FakeHttp::default();
        http.script(Method::POST, TOKEN_URL, status(403, "{}"));
        http.script(Method::POST, TOKEN_URL, status(404, "{}"));
        http.script(
            Method::POST,
            TOKEN_URL,
            status(
                200,
                r#"{"authorization_code":"auth","code_verifier":"ver"}"#,
            ),
        );
        let started = tokio::time::Instant::now();
        let granted = wait(&http, &code()).await.unwrap();
        assert_eq!(
            granted,
            Granted {
                authorization_code: "auth".into(),
                code_verifier: "ver".into()
            }
        );
        assert_eq!(started.elapsed(), Duration::from_secs(15));
        assert_eq!(http.requests().len(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn signin_codex_polling_fails_on_400() {
        let http = FakeHttp::default();
        http.script(Method::POST, TOKEN_URL, status(400, r#"{"error":"bad"}"#));
        let failure = wait(&http, &code()).await.unwrap_err();
        assert_eq!(failure.reason, "device_poll_failed");
        assert_eq!(http.requests().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_transient_poll_failure_keeps_the_code_waiting() {
        let http = FakeHttp::default();
        http.script(
            Method::POST,
            TOKEN_URL,
            Ok(HttpOutcome::Declined("connection reset".into())),
        );
        http.script(Method::POST, TOKEN_URL, status(503, "{}"));
        http.script(Method::POST, TOKEN_URL, status(429, "{}"));
        http.script(
            Method::POST,
            TOKEN_URL,
            status(
                200,
                r#"{"authorization_code":"auth","code_verifier":"ver"}"#,
            ),
        );
        let granted = wait(&http, &code()).await.unwrap();
        assert_eq!(granted.authorization_code, "auth");
        assert_eq!(http.requests().len(), 4);
    }

    #[tokio::test(start_paused = true)]
    async fn polling_through_a_dead_network_fails_after_its_consecutive_blips() {
        let http = FakeHttp::default();
        http.script(Method::POST, TOKEN_URL, status(500, "{}"));
        http.script(Method::POST, TOKEN_URL, status(403, "{}"));
        let failure = wait(&http, &code()).await.unwrap_err();
        assert_eq!(failure.reason, "device_poll_failed");
        assert_eq!(http.requests().len(), 2 + CONSECUTIVE_BLIPS);
    }

    #[tokio::test]
    async fn signin_codex_device_code_interval_and_refusal() {
        let http = FakeHttp::default();
        http.script(
            Method::POST,
            USERCODE_URL,
            status(
                200,
                r#"{"user_code":"U","device_auth_id":"D","interval":"1"}"#,
            ),
        );
        http.script(
            Method::POST,
            USERCODE_URL,
            status(200, r#"{"user_code":"U","device_auth_id":"D"}"#),
        );
        http.script(Method::POST, USERCODE_URL, status(403, "{}"));
        assert_eq!(
            request_code(&http).await.unwrap().interval,
            Duration::from_secs(3)
        );
        assert_eq!(
            request_code(&http).await.unwrap().interval,
            Duration::from_secs(5)
        );
        assert_eq!(
            request_code(&http).await.unwrap_err().reason,
            "device_code_disabled"
        );
    }
}
