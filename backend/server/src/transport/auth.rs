use std::sync::MutexGuard;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::http::{HeaderMap, StatusCode, header};

use crate::auth::DeviceId;
use crate::auth::secrets::{Issued, SecretPolicy, SecretStore};
use minicode_kernel::Clock;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::Namespace;
use minicode_protocol::auth::WebviewTicket;

pub const TICKET_TTL_MS: i64 = 30_000;

pub const TICKETS_OUTSTANDING: usize = 64;

pub(crate) const WEBVIEW_PROTOCOL: &str = "minicode.1";

const TICKET_PREFIX: &str = "ticket.";

const ORIGINS: [&str; 3] = [
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
];

const DEV_ORIGINS: [&str; 4] = [
    "http://localhost:1420",
    "http://127.0.0.1:1420",
    "http://localhost:1430",
    "http://127.0.0.1:1430",
];

pub const REFUSALS_RECORDED: u64 = 7 * 12 * 2;

#[derive(Default)]
pub struct Failures {
    tickets: AtomicU64,
    upgrades: AtomicU64,
    pairings: AtomicU64,
    recorded: AtomicU64,
}

impl Failures {
    pub(crate) fn ticket(&self) -> bool {
        self.tickets.fetch_add(1, Ordering::Relaxed);
        self.record()
    }

    pub(crate) fn upgrade(&self) -> bool {
        self.upgrades.fetch_add(1, Ordering::Relaxed);
        self.record()
    }

    pub fn pairing(&self) -> bool {
        self.pairings.fetch_add(1, Ordering::Relaxed);
        self.record()
    }

    fn record(&self) -> bool {
        self.recorded.fetch_add(1, Ordering::Relaxed) < REFUSALS_RECORDED
    }

    pub fn flush(&self) {
        let tickets = self.tickets.swap(0, Ordering::Relaxed);
        let upgrades = self.upgrades.swap(0, Ordering::Relaxed);
        let pairings = self.pairings.swap(0, Ordering::Relaxed);
        let recorded = self.recorded.swap(0, Ordering::Relaxed);
        if tickets != 0 || upgrades != 0 || pairings != 0 {
            tracing::info!(
                event = "auth.refused.summary",
                tickets,
                upgrades,
                pairings,
                suppressed = recorded.saturating_sub(REFUSALS_RECORDED),
            );
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct TicketBinding {
    pub device: Option<DeviceId>,
}

type IssuedTickets = Issued<TicketBinding>;

pub struct Tickets(SecretStore<TicketBinding>);

impl Tickets {
    pub fn new(clock: Clock) -> Tickets {
        Tickets(SecretStore::new(
            clock,
            SecretPolicy {
                ttl_ms: TICKET_TTL_MS,
                outstanding: TICKETS_OUTSTANDING,
                limit_name: "tickets_outstanding",
                full_message: "too many unredeemed tickets",
            },
        ))
    }

    pub fn lock(&self) -> MutexGuard<'_, IssuedTickets> {
        self.0.lock()
    }

    pub fn mint(&self) -> Result<WebviewTicket, BackendError> {
        self.mint_for(TicketBinding::default())
    }

    pub fn mint_for(&self, binding: TicketBinding) -> Result<WebviewTicket, BackendError> {
        let (ticket, expires_at) = self.0.mint(binding)?;
        Ok(WebviewTicket { ticket, expires_at })
    }

    pub fn redeem(&self, ticket: &str) -> Option<TicketBinding> {
        self.0.redeem(ticket)
    }

    pub fn peek(&self, ticket: &str) -> Option<TicketBinding> {
        self.0.peek(ticket)
    }

    pub(crate) fn drop_for(&self, device: &DeviceId) {
        self.0
            .retain_values(|binding| binding.device.as_ref() != Some(device));
    }
}

pub fn offered_ticket(
    headers: &HeaderMap,
    namespace: Namespace,
    tickets: &Tickets,
) -> Result<String, StatusCode> {
    admitted_ticket(headers, namespace, tickets).map_err(|(status, _)| status)
}

pub(crate) enum Credential {
    Ticket(String),
    DeviceToken(String),
}

pub(crate) fn admitted_credential(
    headers: &HeaderMap,
    namespace: Namespace,
    tickets: &Tickets,
) -> Result<Credential, (StatusCode, &'static str)> {
    match device_token(headers)? {
        Some(token) => Ok(Credential::DeviceToken(token)),
        None => admitted_ticket(headers, namespace, tickets).map(Credential::Ticket),
    }
}

pub(crate) fn device_token(
    headers: &HeaderMap,
) -> Result<Option<String>, (StatusCode, &'static str)> {
    let Some(authorization) = headers.get(header::AUTHORIZATION) else {
        return Ok(None);
    };
    let offered = offered_protocols(headers);
    if !offered.contains(&WEBVIEW_PROTOCOL) {
        return Err((StatusCode::FORBIDDEN, "subprotocol_missing"));
    }
    if offered.iter().any(|entry| entry.starts_with(TICKET_PREFIX)) {
        return Err((StatusCode::UNAUTHORIZED, "ticket_with_token"));
    }
    authorization
        .to_str()
        .ok()
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(|token| Some(token.to_owned()))
        .ok_or((StatusCode::UNAUTHORIZED, "token_invalid"))
}

fn offered_protocols(headers: &HeaderMap) -> Vec<&str> {
    headers
        .get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .collect()
}

pub(crate) fn admitted_ticket(
    headers: &HeaderMap,
    namespace: Namespace,
    tickets: &Tickets,
) -> Result<String, (StatusCode, &'static str)> {
    let offered = offered_protocols(headers);
    if !offered.contains(&WEBVIEW_PROTOCOL) {
        return Err((StatusCode::FORBIDDEN, "subprotocol_missing"));
    }
    let mut entries = offered
        .iter()
        .filter_map(|entry| entry.strip_prefix(TICKET_PREFIX));
    match (entries.next(), entries.next()) {
        (Some(ticket), None) => {
            if !tickets
                .peek(ticket)
                .is_some_and(|binding| binding.device.is_some())
            {
                let origin = headers
                    .get(header::ORIGIN)
                    .and_then(|value| value.to_str().ok());
                if !origin.is_some_and(|origin| allowed_origin(origin, namespace)) {
                    return Err((StatusCode::FORBIDDEN, "origin_not_allowed"));
                }
            }
            Ok(ticket.to_owned())
        }
        (None, _) => Err((StatusCode::UNAUTHORIZED, "ticket_missing")),
        (Some(_), Some(_)) => Err((StatusCode::UNAUTHORIZED, "ticket_repeated")),
    }
}

pub(crate) fn allowed_origin(origin: &str, namespace: Namespace) -> bool {
    ORIGINS.contains(&origin) || (namespace == Namespace::Dev && DEV_ORIGINS.contains(&origin))
}

pub(crate) fn valid_authority(authority: &str) -> bool {
    let host = match authority.rsplit_once(':') {
        Some((host, port))
            if !port.is_empty()
                && port.bytes().all(|byte| byte.is_ascii_digit())
                && port.parse::<u16>().is_ok() =>
        {
            host
        }
        Some(_) => return false,
        None => authority,
    };
    !host.is_empty()
        && host.split('.').all(|label| {
            label
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
                && label
                    .as_bytes()
                    .last()
                    .is_some_and(u8::is_ascii_alphanumeric)
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

pub(crate) fn origin_not_allowed(headers: &HeaderMap) -> BackendError {
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("<missing>");
    BackendError::new(
        ErrorCode::Forbidden,
        format!("origin not allowed: {origin}"),
    )
    .with_reason("origin_not_allowed")
}

pub(crate) fn cookie_secure(
    headers: &HeaderMap,
    namespace: Namespace,
    port: u16,
) -> Result<bool, BackendError> {
    let denied = || origin_not_allowed(headers);
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(denied)?;
    let parsed = url::Url::parse(origin).map_err(|_| denied())?;
    if origin.strip_suffix('/').unwrap_or(origin) != parsed.origin().ascii_serialization() {
        return Err(denied());
    }
    if parsed.scheme() == "https" && parsed.host().is_some() {
        return Ok(true);
    }
    if namespace == Namespace::Dev
        && parsed.scheme() == "http"
        && matches!(parsed.host_str(), Some("localhost" | "127.0.0.1"))
        && parsed.port_or_known_default() == Some(port)
    {
        return Ok(false);
    }
    Err(denied())
}

pub(crate) fn cookie_token(
    headers: &HeaderMap,
    namespace: Namespace,
    port: u16,
) -> Result<Option<&str>, BackendError> {
    let cookies: Vec<_> = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|item| item.trim().split_once('='))
        .collect();
    if !cookies
        .iter()
        .any(|(name, _)| matches!(*name, "__Host-minicode-device" | "minicode-device"))
    {
        return Ok(None);
    }
    let secure = cookie_secure(headers, namespace, port)?;
    if headers
        .get("sec-fetch-site")
        .is_some_and(|value| value != "same-origin")
    {
        return Err(origin_not_allowed(headers));
    }
    if secure {
        let origin = headers
            .get(header::ORIGIN)
            .and_then(|value| value.to_str().ok());
        let matches = [headers.get("x-forwarded-host"), headers.get(header::HOST)]
            .into_iter()
            .flatten()
            .filter_map(|value| value.to_str().ok())
            .filter(|host| valid_authority(host))
            .any(|host| {
                url::Url::parse(&format!("https://{host}"))
                    .ok()
                    .is_some_and(|url| Some(url.origin().ascii_serialization().as_str()) == origin)
            });
        if !matches {
            return Err(origin_not_allowed(headers));
        }
    }
    let name = if secure {
        "__Host-minicode-device"
    } else {
        "minicode-device"
    };
    Ok(cookies
        .into_iter()
        .find(|(key, _)| *key == name)
        .map(|(_, token)| token))
}
