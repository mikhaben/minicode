pub fn is_auth_failure(message: &str) -> bool {
    let text = message.to_ascii_lowercase();
    const PHRASES: [&str; 12] = [
        "authentication required",
        "not authenticated",
        "not signed in",
        "not logged in",
        "sign-in expired",
        "sign-in has expired",
        "login expired",
        "login has expired",
        "session expired",
        "session has expired",
        "please sign in",
        "please log in",
    ];
    PHRASES.iter().any(|phrase| {
        starts(&text, phrase)
            .into_iter()
            .any(|at| word_end(&text, at + phrase.len()))
    }) || starts(&text, "run ")
        .into_iter()
        .any(|at| runs_login(&text[at + "run ".len()..]))
}

fn starts(text: &str, phrase: &str) -> Vec<usize> {
    text.match_indices(phrase)
        .map(|(at, _)| at)
        .filter(|&at| at == 0 || !is_word(text.as_bytes()[at - 1]))
        .collect()
}

fn word_end(text: &str, at: usize) -> bool {
    text.as_bytes().get(at).is_none_or(|&byte| !is_word(byte))
}

fn runs_login(rest: &str) -> bool {
    let command = rest
        .char_indices()
        .find(|(_, c)| c.is_whitespace())
        .map_or(rest.len(), |(at, _)| at);
    if command == 0 {
        return false;
    }
    let Some(after) = rest[command..].strip_prefix(' ') else {
        return false;
    };
    let after = after.strip_prefix("auth ").unwrap_or(after);
    after
        .strip_prefix("login")
        .is_some_and(|tail| tail.bytes().next().is_none_or(|byte| !is_word(byte)))
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sign_in_failures_are_recognized_and_lookalikes_are_not() {
        for failure in [
            "Authentication required",
            "Error: not authenticated with the provider",
            "You are NOT SIGNED IN.",
            "not logged in",
            "Your session has expired, sign in again",
            "login expired",
            "sign-in expired",
            "Please log in to continue",
            "please sign in",
            "Run `claude login` to sign in",
            "run claude auth login",
            "Invalid API key: run 'codex login'",
            "run \"opencode auth login\"",
        ] {
            assert!(is_auth_failure(failure), "{failure}");
        }
        for other in [
            "",
            "authentication requiredness",
            "notauthenticated",
            "the sessions expired",
            "please signin",
            "run login",
            "run claude  login",
            "run claude logins",
            "rerun claude login",
            "Claude Code exited (code 1): rate limited",
        ] {
            assert!(!is_auth_failure(other), "{other}");
        }
    }
}
