use minicode_protocol::sessions::{Block, NoticeKind};

const PHRASES: [&str; 14] = [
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
    "auth login",
    "login",
];

fn word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn bounded(text: &[u8], start: usize, end: usize) -> bool {
    (start == 0 || !word_byte(text[start - 1])) && (end == text.len() || !word_byte(text[end]))
}

fn has_phrase(text: &[u8], phrase: &str) -> bool {
    let phrase = phrase.as_bytes();
    text.windows(phrase.len())
        .enumerate()
        .any(|(start, window)| window == phrase && bounded(text, start, start + phrase.len()))
}

fn runs_a_login_command(text: &str, lower: &[u8]) -> bool {
    lower
        .windows(4)
        .enumerate()
        .filter(|(start, window)| *window == b"run " && bounded(lower, *start, start + 3))
        .any(|(start, _)| {
            let rest = &text[start + 4..];
            let token = rest
                .char_indices()
                .find(|(_, character)| character.is_whitespace())
                .map_or(rest.len(), |(end, _)| end);
            if token == 0 || !rest[token..].starts_with(' ') {
                return false;
            }
            let after = &lower[start + 4 + token + 1..];
            [PHRASES[12], PHRASES[13]].into_iter().any(|login| {
                after.starts_with(login.as_bytes())
                    && (after.len() == login.len() || !word_byte(after[login.len()]))
            })
        })
}

pub fn is_harness_auth_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    PHRASES[..12].iter().any(|phrase| has_phrase(bytes, phrase))
        || runs_a_login_command(message, bytes)
}

pub fn latest_turn_needs_harness_login<B: AsRef<Block>>(blocks: &[B]) -> bool {
    for block in blocks.iter().rev() {
        match block.as_ref() {
            Block::User(_) => return false,
            Block::System(system)
                if system.notice == Some(NoticeKind::Error)
                    && is_harness_auth_error(&system.text) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}
