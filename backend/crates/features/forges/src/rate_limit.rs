use std::time::UNIX_EPOCH;

const RETRY_AFTER_MAX_MS: i64 = 60 * 60_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Limited {
    pub retry_at: Option<i64>,
}

pub(crate) fn parse_retry_after(header: Option<&str>, now: i64) -> Option<i64> {
    let header = header?.trim();
    if header.is_empty() {
        return None;
    }
    let delay = match header.parse::<f64>() {
        Ok(seconds) if seconds.is_finite() => (seconds * 1000.0).ceil() as i64,
        _ => {
            let at = httpdate::parse_http_date(header).ok()?;
            let at = match at.duration_since(UNIX_EPOCH) {
                Ok(since) => i64::try_from(since.as_millis()).unwrap_or(i64::MAX),
                Err(before) => -i64::try_from(before.duration().as_millis()).unwrap_or(i64::MAX),
            };
            at.saturating_sub(now)
        }
    };
    (delay > 0).then(|| delay.min(RETRY_AFTER_MAX_MS))
}

pub(crate) fn reset_within(at: i64, now: i64) -> Option<i64> {
    (at > now).then(|| at.min(now.saturating_add(RETRY_AFTER_MAX_MS)))
}
