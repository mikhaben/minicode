use axum::Json;
use axum::extract::State;
use axum::extract::rejection::JsonRejection;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use std::sync::atomic::Ordering;

use super::App;
use super::auth::{TicketBinding, cookie_secure, cookie_token};
use crate::auth::DeviceId;
use minicode_kernel::LimitExceeded;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::Namespace;
use minicode_protocol::auth::{DeviceKind, PairRequest, PairResponse, WebviewTicket};

pub(super) const HTTP_BODY_BYTES: usize = 4096;

pub(super) fn pairing_base(base: &str, namespace: Namespace) -> Result<String, BackendError> {
    let insecure = || {
        BackendError::new(
            ErrorCode::BadRequest,
            "pairing base must be an absolute HTTPS origin",
        )
        .with_reason("pairing_base_insecure")
    };
    let parsed = url::Url::parse(base).map_err(|_| insecure())?;
    let authority = base
        .split_once("://")
        .map(|(_, authority)| authority)
        .ok_or_else(insecure)?;
    if authority.contains('\\')
        || authority
            .split_once('/')
            .is_some_and(|(_, path)| !path.is_empty())
    {
        return Err(insecure());
    }
    let loopback = match parsed.host() {
        Some(url::Host::Domain("localhost")) => true,
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        _ => false,
    };
    if parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || !(parsed.scheme() == "https"
            || (parsed.scheme() == "http" && loopback && namespace == Namespace::Dev))
    {
        return Err(insecure());
    }
    Ok(parsed.origin().ascii_serialization())
}

#[derive(Clone)]
struct Refusal(String);

fn auth_error(status: StatusCode, error: BackendError) -> Response {
    let reason = error
        .reason
        .clone()
        .unwrap_or_else(|| error.code.as_str().to_owned());
    let mut response = (status, Json(error)).into_response();
    response.extensions_mut().insert(Refusal(reason));
    response
}

pub(super) async fn wrong_auth_method() -> Response {
    auth_error(
        StatusCode::METHOD_NOT_ALLOWED,
        BackendError::new(ErrorCode::BadRequest, "auth routes require POST"),
    )
}

fn json_body<T>(
    body: Result<Json<T>, JsonRejection>,
    headers: &HeaderMap,
) -> Result<T, (StatusCode, BackendError)> {
    body.map(|Json(body)| body).map_err(|error| {
        if error.status() == StatusCode::PAYLOAD_TOO_LARGE {
            let length = headers
                .get(header::CONTENT_LENGTH)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<u64>().ok());
            let error = match length {
                Some(actual) => BackendError::limit(
                    LimitExceeded {
                        name: "http_body_bytes",
                        limit: HTTP_BODY_BYTES as u64,
                        actual,
                    },
                    "auth JSON body is too large",
                ),
                None => BackendError::new(
                    ErrorCode::LimitExceeded,
                    format!("http_body_bytes={HTTP_BODY_BYTES}, asked for >{HTTP_BODY_BYTES}"),
                ),
            };
            (StatusCode::PAYLOAD_TOO_LARGE, error)
        } else {
            (
                StatusCode::BAD_REQUEST,
                BackendError::new(ErrorCode::BadRequest, "invalid auth JSON body"),
            )
        }
    })
}

pub(super) async fn pair(
    State(app): State<App>,
    headers: HeaderMap,
    body: Result<Json<PairRequest>, JsonRejection>,
) -> Response {
    let started = tokio::time::Instant::now();
    let failures = &app.shared.failures;
    let response = pair_device(&app, headers, body).await;
    let status = response.status().as_u16();
    let duration_ms = super::elapsed_ms(started);
    match response.extensions().get::<Refusal>() {
        None => tracing::info!(
            event = "auth.pair.completed",
            outcome = "paired",
            status,
            duration_ms
        ),
        Some(Refusal(reason)) if failures.pairing() => tracing::info!(
            event = "auth.pair.completed",
            outcome = "refused",
            reason = reason.as_str(),
            status,
            duration_ms,
        ),
        Some(_) => {}
    }
    response
}

async fn pair_device(
    app: &App,
    headers: HeaderMap,
    body: Result<Json<PairRequest>, JsonRejection>,
) -> Response {
    let mut request = match json_body(body, &headers) {
        Ok(body) => body,
        Err((status, error)) => return auth_error(status, error),
    };
    request.device.name = match crate::auth::check_name(&request.device.name) {
        Ok(name) => name,
        Err(error) => return auth_error(StatusCode::BAD_REQUEST, error),
    };
    if request.device.kind == DeviceKind::Unknown {
        return auth_error(
            StatusCode::BAD_REQUEST,
            BackendError::new(ErrorCode::BadRequest, "unknown device kind"),
        );
    }
    if let Some(key) = &request.device.key
        && let Err(error) = crate::auth::check_key(key)
    {
        return auth_error(StatusCode::BAD_REQUEST, error);
    }
    if let Some(icon) = &request.device.icon
        && let Err(error) = minicode_runtime::backend::meta::check_icon(icon)
    {
        return auth_error(StatusCode::BAD_REQUEST, error);
    }
    let cookie = if request.device.kind == DeviceKind::Web {
        match cookie_secure(
            &headers,
            app.shared.namespace,
            app.shared.port.load(Ordering::Relaxed),
        ) {
            Ok(secure) => Some(secure),
            Err(error) => return auth_error(StatusCode::FORBIDDEN, error),
        }
    } else {
        None
    };
    let Some(devices) = &app.shared.devices else {
        return auth_error(
            StatusCode::SERVICE_UNAVAILABLE,
            super::storage_unavailable(),
        );
    };
    let (host_name, identity) = match devices.machine().await {
        Ok(machine) => machine,
        Err(error) => return auth_error(StatusCode::INTERNAL_SERVER_ERROR, error),
    };
    let paired = devices
        .pair(app.shared.codes.redeem(&request.code), request.device)
        .await;
    if let Some(displaced) = paired
        .as_ref()
        .ok()
        .and_then(|paired| paired.displaced.as_ref())
    {
        app.shared.tickets.drop_for(displaced);
        app.shared.cancel_device(displaced);
    }
    match paired {
        Ok(paired) if cookie.is_some() => {
            let mut body = serde_json::json!({
                "deviceId": paired.device_id, "environmentId": app.shared.environment_id,
                "hostName": host_name,
            });
            if let Some(name) = identity.name {
                body["name"] = name.into();
            }
            if let Some(icon) = identity.icon {
                body["icon"] = icon.into();
            }
            let cookie = if cookie == Some(true) {
                format!(
                    "__Host-minicode-device={}; Secure; HttpOnly; SameSite=Strict; Path=/; Max-Age=34560000",
                    paired.device_token
                )
            } else {
                format!(
                    "minicode-device={}; HttpOnly; SameSite=Strict; Path=/; Max-Age=34560000",
                    paired.device_token
                )
            };
            ([(header::SET_COOKIE, cookie)], Json(body)).into_response()
        }
        Ok(paired) => Json(PairResponse {
            device_id: paired.device_id,
            device_token: paired.device_token,
            environment_id: app.shared.environment_id.clone(),
            host_name,
            name: identity.name,
            icon: identity.icon,
        })
        .into_response(),
        Err(error) => auth_error(
            if error.code == ErrorCode::Forbidden {
                StatusCode::UNAUTHORIZED
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            },
            error,
        ),
    }
}

pub(super) async fn device_ticket(
    State(app): State<App>,
    headers: HeaderMap,
    body: Result<Json<serde_json::Value>, JsonRejection>,
) -> Response {
    let started = tokio::time::Instant::now();
    let issued = issue_ticket(&app, headers, body).await;
    let device = issued.as_ref().ok().map(|(_, device)| device.clone());
    let outcome = issued
        .as_ref()
        .map(|_| ())
        .map_err(|(_, error)| error.clone());
    let recorded = match &outcome {
        Ok(()) => true,
        Err(_) => app.shared.failures.ticket(),
    };
    if recorded {
        super::ticket_logged("http", &outcome, device.as_ref(), started);
    }
    match issued {
        Ok((ticket, _)) => Json(ticket).into_response(),
        Err((status, error)) => auth_error(status, error),
    }
}

async fn issue_ticket(
    app: &App,
    headers: HeaderMap,
    body: Result<Json<serde_json::Value>, JsonRejection>,
) -> Result<(WebviewTicket, DeviceId), (StatusCode, BackendError)> {
    if (headers.contains_key(header::CONTENT_TYPE)
        || headers
            .get(header::CONTENT_LENGTH)
            .is_some_and(|value| value != "0")
        || headers.contains_key(header::TRANSFER_ENCODING))
        && let Err(refused) = json_body(body, &headers)
    {
        return Err(refused);
    }
    let token = if headers.contains_key(header::AUTHORIZATION) {
        headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
    } else {
        match cookie_token(
            &headers,
            app.shared.namespace,
            app.shared.port.load(Ordering::Relaxed),
        ) {
            Ok(token) => token,
            Err(error) => return Err((StatusCode::FORBIDDEN, error)),
        }
    };
    if let (Some(devices), Some(token)) = (&app.shared.devices, token) {
        match devices.authenticate(token).await {
            Ok(Some(id)) => {
                let binding = TicketBinding {
                    device: Some(id.clone()),
                };
                return app
                    .shared
                    .tickets
                    .mint_for(binding)
                    .map(|ticket| (ticket, id))
                    .map_err(|error| (StatusCode::TOO_MANY_REQUESTS, error));
            }
            Ok(None) => {}
            Err(error) => {
                let status = if error.code == ErrorCode::Forbidden {
                    StatusCode::UNAUTHORIZED
                } else {
                    StatusCode::INTERNAL_SERVER_ERROR
                };
                return Err((status, error));
            }
        }
    }
    Err((
        StatusCode::UNAUTHORIZED,
        BackendError::new(ErrorCode::Forbidden, "invalid device token")
            .with_reason("invalid_device_token"),
    ))
}
