use std::time::Duration;

use bytes::Bytes;
use hyper::http::Method;

use minicode_platform::http::{HttpRequest, SchemePolicy};

pub(crate) const RESPONSE_BYTES: usize = 1024 * 1024;

pub(crate) const OAUTH_BETA: &str = "oauth-2025-04-20";

pub(crate) const CLAUDE_PROFILE_URL: &str = "https://api.anthropic.com/api/oauth/profile";

pub(crate) const GOOGLE_USERINFO_URL: &str =
    "https://www.googleapis.com/oauth2/v1/userinfo?alt=json";

pub(crate) fn https(
    method: Method,
    url: impl Into<String>,
    headers: Vec<(String, String)>,
    body: Option<String>,
    timeout: Duration,
    max_bytes: usize,
) -> HttpRequest {
    HttpRequest {
        method,
        url: url.into(),
        headers,
        body: body.map(Bytes::from),
        timeout,
        max_bytes: Some(max_bytes),
        truncate: false,
        connect_to: None,
        scheme: SchemePolicy::HttpsOnly,
        accept_head: None,
    }
}

pub(crate) fn header(name: &str, value: impl Into<String>) -> (String, String) {
    (name.to_owned(), value.into())
}

pub(crate) fn bearer(token: &str) -> (String, String) {
    header("Authorization", format!("Bearer {token}"))
}

pub(crate) fn claude_profile(access: &str, timeout: Duration) -> HttpRequest {
    https(
        Method::GET,
        CLAUDE_PROFILE_URL,
        vec![
            bearer(access),
            header("Accept", "application/json"),
            header("anthropic-beta", OAUTH_BETA),
        ],
        None,
        timeout,
        RESPONSE_BYTES,
    )
}

pub(crate) fn google_userinfo(access: &str, timeout: Duration) -> HttpRequest {
    https(
        Method::GET,
        GOOGLE_USERINFO_URL,
        vec![bearer(access), header("Accept", "application/json")],
        None,
        timeout,
        RESPONSE_BYTES,
    )
}
