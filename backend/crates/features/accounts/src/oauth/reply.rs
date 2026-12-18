use super::*;

pub(super) struct Tokens {
    pub(super) access: String,
    pub(super) refresh: Option<String>,
    pub(super) expires_in: f64,
    pub(super) id_token: Option<String>,
}

pub(super) enum Classified {
    Tokens(Tokens),
    Final,
    Declined(Option<i64>),
    Rejected(Option<i64>),
    Ambiguous,
}

const FINAL_ERRORS: [&str; 6] = [
    "invalid_grant",
    "invalid_refresh_token",
    "token_expired",
    "refresh_token_expired",
    "refresh_token_invalidated",
    "refresh_token_reused",
];

pub(super) fn classify(outcome: HttpOutcome, now: i64) -> Classified {
    let (status, body, headers) = match outcome {
        HttpOutcome::Response {
            status,
            body,
            headers,
        } => (status, body, headers),
        HttpOutcome::Declined(_) => return Classified::Declined(None),
        HttpOutcome::Ambiguous(_) => return Classified::Ambiguous,
    };
    let parsed = match serde_json::from_slice::<Value>(&body) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    };
    let field = |key: &str| {
        parsed
            .as_ref()
            .and_then(|map| map.get(key))
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    if (200..300).contains(&status) {
        let expires_in = parsed
            .as_ref()
            .and_then(|map| map.get("expires_in"))
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite());
        return match (field("access_token"), expires_in) {
            (Some(access), Some(expires_in)) => Classified::Tokens(Tokens {
                access,
                refresh: field("refresh_token"),
                expires_in,
                id_token: field("id_token"),
            }),
            _ => Classified::Ambiguous,
        };
    }
    let code = field("error").or_else(|| {
        parsed
            .as_ref()
            .and_then(|map| map.get("error"))
            .and_then(|error| error.get("code"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    });
    if code.is_some_and(|code| FINAL_ERRORS.contains(&code.as_str())) {
        return Classified::Final;
    }
    if matches!(status, 400 | 401) {
        return Classified::Rejected(retry_after(&headers, now));
    }
    if status == 503 || (400..500).contains(&status) {
        Classified::Declined(retry_after(&headers, now))
    } else {
        Classified::Ambiguous
    }
}
