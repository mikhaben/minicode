use minicode_kernel::LimitExceeded;
use minicode_kernel::error::BackendError;

pub(crate) const MAX_URL_BYTES: usize = 8192;

pub(crate) const REDIRECTS: [u16; 5] = [301, 302, 303, 307, 308];

pub(crate) fn within_url_bytes(raw: &str) -> Result<(), BackendError> {
    if raw.len() > MAX_URL_BYTES {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "max_url_bytes",
                limit: MAX_URL_BYTES as u64,
                actual: raw.len() as u64,
            },
            "The URL is too long:",
        ));
    }
    Ok(())
}

pub(crate) fn names_user(raw: &str) -> bool {
    raw.split_once("://").is_some_and(|(_, rest)| {
        rest.split(['/', '\\', '?', '#'])
            .next()
            .is_some_and(|authority| authority.contains('@'))
    })
}

pub(crate) fn climbs(raw: &str) -> bool {
    raw.split(['?', '#'])
        .next()
        .unwrap_or_default()
        .split('/')
        .any(|part| {
            ["..", "%2e%2e", "%2e.", ".%2e"]
                .iter()
                .any(|form| part.eq_ignore_ascii_case(form))
        })
}
