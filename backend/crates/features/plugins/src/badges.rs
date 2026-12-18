use std::collections::BTreeMap;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{CommandId, LimitExceeded, SessionId};
use minicode_protocol::AppId;
use minicode_protocol::sessions::AttrValue;
use minicode_sessions::api::{SessionsApi, read};
use minicode_sessions::attributes::ModuleAttributes;

pub const BADGE_TEXT_CHARS: usize = 32;
pub const BADGE_KEY_BYTES: usize = 32;

pub(crate) const NAMESPACE: &str = "module:plugins";

const INVISIBLE: [(char, char); 6] = [
    ('\u{00AD}', '\u{00AD}'),
    ('\u{061C}', '\u{061C}'),
    ('\u{200B}', '\u{200F}'),
    ('\u{202A}', '\u{202E}'),
    ('\u{2060}', '\u{2069}'),
    ('\u{FEFF}', '\u{FEFF}'),
];

fn invalid(message: String) -> BackendError {
    BackendError::new(ErrorCode::BadRequest, message).with_reason("invalid_params")
}

pub(crate) fn is_key(raw: &str) -> bool {
    let mut bytes = raw.bytes();
    let first = bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit());
    let rest = bytes.all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
    });
    first && rest && raw.len() <= BADGE_KEY_BYTES
}

pub fn badge_key(raw: &str) -> Result<String, BackendError> {
    if is_key(raw) {
        return Ok(raw.to_owned());
    }
    Err(invalid(format!(
        "{raw:?} isn't a badge key: 1 to {BADGE_KEY_BYTES} of a-z, 0-9, '_' and '-', starting \
         with a letter or digit"
    )))
}

pub(crate) fn refused_in_text(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{2028}' | '\u{2029}')
        || INVISIBLE
            .iter()
            .any(|(first, last)| (*first..=*last).contains(&c))
}

pub fn badge_text(raw: &str) -> Result<String, BackendError> {
    let text = raw.trim();
    if text.is_empty() {
        return Err(invalid("A badge needs text.".to_owned()));
    }
    if let Some(refused) = text.chars().find(|c| refused_in_text(*c)) {
        return Err(invalid(format!(
            "A badge's text is one line of visible characters; it holds U+{:04X}.",
            u32::from(refused)
        )));
    }
    let chars = text.chars().count();
    if chars > BADGE_TEXT_CHARS {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "badge_text_chars",
                limit: BADGE_TEXT_CHARS as u64,
                actual: chars as u64,
            },
            "A badge's text is too long.",
        ));
    }
    Ok(text.to_owned())
}

#[derive(Clone)]
pub struct Badges {
    attributes: ModuleAttributes,
    sessions: SessionsApi,
}

impl Badges {
    pub fn new(attributes: ModuleAttributes, sessions: SessionsApi) -> Badges {
        Badges {
            attributes,
            sessions,
        }
    }

    pub async fn set(
        &self,
        owner: AppId,
        session: &SessionId,
        command_id: CommandId,
        key: &str,
        text: &str,
    ) -> Result<u64, BackendError> {
        let text = badge_text(text)?;
        self.write(owner, session, command_id, key, Some(AttrValue::Text(text)))
            .await
    }

    pub async fn clear(
        &self,
        owner: AppId,
        session: &SessionId,
        command_id: CommandId,
        key: &str,
    ) -> Result<u64, BackendError> {
        self.write(owner, session, command_id, key, None).await
    }

    async fn write(
        &self,
        owner: AppId,
        session: &SessionId,
        command_id: CommandId,
        key: &str,
        value: Option<AttrValue>,
    ) -> Result<u64, BackendError> {
        if let Some(current) = read::summary(self.sessions.store(), owner, session).await? {
            let held = current
                .attributes
                .get(NAMESPACE)
                .and_then(|keys| keys.get(key));
            if held == value.as_ref() {
                return Ok(current.revision);
            }
        }
        self.attributes
            .patch(
                owner,
                session,
                command_id,
                BTreeMap::from([(key.to_owned(), value)]),
            )
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn badge_text_trims_and_refuses_what_a_pill_cannot_show() {
        let thirty_two = "a".repeat(32);
        assert_eq!(badge_text(" captain ").unwrap(), "captain");
        assert_eq!(badge_text(&thirty_two).unwrap(), thirty_two);
        assert_eq!(badge_text(&"é".repeat(32)).unwrap(), "é".repeat(32));
        let long = badge_text(&"a".repeat(33)).unwrap_err();
        assert_eq!(long.code, ErrorCode::LimitExceeded);
        let limit = long.limit.unwrap();
        assert_eq!(
            (limit.name.as_str(), limit.actual, limit.max),
            ("badge_text_chars", 33, 32)
        );
        for refused in [
            "",
            " ",
            "a\tb",
            "a\u{1b}[31mb",
            "a\nb",
            "a\u{2028}b",
            "a\u{2029}b",
            "a\u{200B}b",
            "a\u{202E}b",
            "\u{FEFF}",
        ] {
            let error = badge_text(refused).unwrap_err();
            assert_eq!(error.code, ErrorCode::BadRequest, "{refused:?}");
        }
    }

    #[test]
    fn the_namespace_is_the_modules_own() {
        use minicode_runtime::Module;
        assert_eq!(NAMESPACE, format!("module:{}", crate::PluginsModule::ID));
    }

    #[test]
    fn badge_key_takes_the_cli_grammar_only() {
        for key in ["role", "0", "a-b_c", &"k".repeat(32)] {
            assert_eq!(badge_key(key).unwrap(), key);
        }
        for key in ["", "Role", "a.b", "-a", "_a", "a b", &"k".repeat(33)] {
            assert_eq!(
                badge_key(key).unwrap_err().code,
                ErrorCode::BadRequest,
                "{key:?}"
            );
        }
    }
}
