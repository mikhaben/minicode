use minicode_kernel::error::{BackendError, ErrorCode};

use super::loopback::Callback;

fn malformed() -> BackendError {
    BackendError::new(
        ErrorCode::BadRequest,
        "Paste the complete code or callback URL from this sign-in. The current attempt is still waiting.",
    )
    .with_reason("code_malformed")
}

fn mismatch() -> BackendError {
    BackendError::new(
        ErrorCode::BadRequest,
        "This callback belongs to another sign-in. Use the current sign-in page.",
    )
    .with_reason("state_mismatch")
}

pub(super) fn valid_encoding(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        if byte <= b' ' || byte >= 127 || byte == b'\\' {
            return false;
        }
        if byte == b'%' {
            if bytes.get(at + 1).is_none_or(|v| !v.is_ascii_hexdigit())
                || bytes.get(at + 2).is_none_or(|v| !v.is_ascii_hexdigit())
            {
                return false;
            }
            at += 2;
        }
        at += 1;
    }
    true
}

pub(super) fn query(query: &str, state: &str) -> Result<Callback, BackendError> {
    if !valid_encoding(query) {
        return Err(malformed());
    }
    let mut states = Vec::new();
    let mut codes = Vec::new();
    let mut errors = Vec::new();
    let mut descriptions = Vec::new();
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        if matches!(
            key.as_ref(),
            "state" | "code" | "error" | "error_description"
        ) && !value.bytes().all(|byte| (b' '..=b'~').contains(&byte))
        {
            return Err(malformed());
        }
        if matches!(key.as_ref(), "error" | "error_description")
            && value.bytes().any(|byte| matches!(byte, b'"' | b'\\'))
        {
            return Err(malformed());
        }
        match key.as_ref() {
            "state" => states.push(value.into_owned()),
            "code" => codes.push(value.into_owned()),
            "error" => errors.push(value.into_owned()),
            "error_description" => descriptions.push(value.into_owned()),
            _ => {}
        }
    }
    if states.len() != 1 {
        return Err(malformed());
    }
    if states != [state] {
        return Err(mismatch());
    }
    if descriptions.len() > 1 {
        return Err(malformed());
    }
    match (codes.as_slice(), errors.as_slice()) {
        ([code], []) if !code.is_empty() => Ok(Callback::Code(code.clone())),
        ([], [error]) if !error.is_empty() => Ok(Callback::Error {
            code: error.clone(),
            description: descriptions.pop(),
        }),
        _ => Err(malformed()),
    }
}

pub(super) fn parse(
    raw: &str,
    state: &str,
    redirect: &str,
    loopback: bool,
) -> Result<Callback, BackendError> {
    let raw = raw.trim();
    if !raw.contains("://") && !loopback {
        let (code, given) = raw.split_once('#').ok_or_else(malformed)?;
        if code.is_empty() || !valid_encoding(code) {
            return Err(malformed());
        }
        return if given == state {
            Ok(Callback::Code(code.to_owned()))
        } else {
            Err(mismatch())
        };
    }
    if !valid_encoding(raw) || raw.contains('#') {
        return Err(malformed());
    }
    let (scheme, rest) = raw.split_once("://").ok_or_else(malformed)?;
    let (authority, target) = rest.split_once('/').ok_or_else(malformed)?;
    let expected = url::Url::parse(redirect).map_err(|_| malformed())?;
    let expected_authority = match expected.port() {
        Some(port) => format!("{}:{port}", expected.host_str().unwrap_or_default()),
        None => expected.host_str().unwrap_or_default().to_owned(),
    };
    if authority != expected_authority
        || !(scheme == expected.scheme()
            || loopback && expected.scheme() == "http" && scheme == "https")
    {
        return Err(malformed());
    }
    let (path, params) = target.split_once('?').ok_or_else(malformed)?;
    if format!("/{path}") != expected.path() {
        return Err(malformed());
    }
    query(params, state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_issued_callback_can_complete_a_loopback_attempt() {
        let redirect = "http://localhost:49152/callback";
        assert_eq!(
            parse(
                "https://localhost:49152/callback?code=a%22%5Cb&state=s",
                "s",
                redirect,
                true
            ),
            Ok(Callback::Code("a\"\\b".into()))
        );
        for raw in [
            "https://localhost:49152/callback?code=good&state=s",
            "http://localhost:49152/callback?state=s&code=good",
        ] {
            assert_eq!(
                parse(raw, "s", redirect, true),
                Ok(Callback::Code("good".into()))
            );
        }
        for raw in [
            "https://foreign.test:49152/callback?code=bad&state=s",
            "https://localhost:49153/callback?code=bad&state=s",
            "https://localhost:49152/%63allback?code=bad&state=s",
            "https://localhost:49152/x/../callback?code=bad&state=s",
            "https://localhost:49152/callback?code=bad%&state=s",
            "https://localhost:49152/callback?code=%FF&state=s",
            "https://localhost:49152/callback?code=%00&state=s",
            "https://localhost:49152/callback?code=%7F&state=s",
            "https://localhost:49152/callback?error=%00&state=s",
            "https://localhost:49152/callback?error=%22&state=s",
            "https://localhost:49152/callback?error=access_denied&error_description=%5C&state=s",
            "https://localhost:49152/callback?code=bad&state=s&state=s",
            "https://localhost:49152/callback?code=bad&error=x&state=s",
            "https://localhost:49152/callback?code=bad&state=old",
            "https://localhost:49152/callback?code=bad&state=s#fragment",
        ] {
            assert!(parse(raw, "s", redirect, true).is_err(), "{raw}");
        }
    }
}
