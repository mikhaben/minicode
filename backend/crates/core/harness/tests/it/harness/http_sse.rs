use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine as _;
use futures::StreamExt;
use hyper::Method;
use minicode_harness::shared::http_sse::{BasicAuth, HttpError, LoopbackHttp, MAX_HTTP_BYTES};
use minicode_harness::shared::sse::{SseDecoder, SseEvent};
use serde_json::{Value, json};

const PATIENCE: Duration = Duration::from_secs(5);

fn event(event: Option<&str>, data: &str, id: Option<&str>) -> SseEvent {
    SseEvent {
        event: event.map(str::to_owned),
        data: data.to_owned(),
        id: id.map(str::to_owned),
    }
}

fn decode_all(chunks: &[&[u8]]) -> Vec<SseEvent> {
    let mut decoder = SseDecoder::new(MAX_HTTP_BYTES);
    chunks
        .iter()
        .flat_map(|chunk| decoder.push(chunk).expect("decode"))
        .collect()
}

#[test]
fn multi_line_data_is_one_event() {
    assert_eq!(
        decode_all(&[b"data: first\ndata: second\n\n"]),
        vec![event(None, "first\nsecond", None)]
    );
}

#[test]
fn crlf_and_cr_endings_work_across_chunks() {
    assert_eq!(
        decode_all(&[b"data: a\r", b"\ndata: b\r\n\r", b"\n", b"data: c\r\r"]),
        vec![event(None, "a\nb", None), event(None, "c", None)]
    );
}

#[test]
fn comments_names_and_ids_follow_the_spec() {
    let stream = b": keepalive\n\
        event: session.idle\nid: 7\nretry: 10\nunknown: x\ndata:{\"a\":1}\n\n\
        :another comment\ndata\n\n\
        event: ignored\n\n\
        data:  two spaces\n\n";
    assert_eq!(
        decode_all(&[stream]),
        vec![
            event(Some("session.idle"), "{\"a\":1}", Some("7")),
            event(None, "", Some("7")),
            event(None, " two spaces", Some("7")),
        ]
    );
}

#[test]
fn a_utf8_character_split_across_chunks_arrives_whole() {
    let bytes = "data: привіт\n\n".as_bytes();
    let split = "data: п".len() - 1;
    assert_eq!(
        decode_all(&[&bytes[..split], &bytes[split..]]),
        vec![event(None, "привіт", None)]
    );
}

#[test]
fn a_leading_byte_order_mark_is_ignored() {
    assert_eq!(
        decode_all(&[b"\xEF\xBB", b"\xBFdata: x\n\n"]),
        vec![event(None, "x", None)]
    );
}

#[test]
fn an_event_over_the_cap_is_an_error_naming_it() {
    let mut decoder = SseDecoder::new(16);
    assert_eq!(
        decoder.push(b"data: 0123456789\n").expect("under the cap"),
        vec![]
    );
    let error = decoder
        .push(b"data: 0123456789\n\n")
        .expect_err("over the cap");
    assert!(
        matches!(&error, HttpError::TooLarge(limit) if limit.name == "sse_event_bytes" && limit.limit == 16)
    );
    assert!(
        error
            .to_string()
            .starts_with("sse_event_bytes=16, asked for "),
        "{error}"
    );
}

#[test]
fn an_unfinished_event_is_not_dispatched() {
    assert_eq!(decode_all(&[b"data: half\n"]), vec![]);
}

#[test]
fn a_non_loopback_base_is_refused() {
    let error = LoopbackHttp::new("http://example.com", None).expect_err("not loopback");
    assert!(matches!(error, HttpError::NotLoopback { ref base } if base == "http://example.com"));
    assert!(LoopbackHttp::new("http://127.0.0.1:4096", None).is_ok());
}

#[test]
fn debug_never_prints_the_password() {
    let auth = BasicAuth {
        user: "opencode".into(),
        password: "s3cret-value".into(),
    };
    assert_eq!(format!("{auth:?}"), "BasicAuth(opencode, …)");
    let http = LoopbackHttp::new("http://127.0.0.1:4096", Some(auth)).expect("loopback");
    assert!(!format!("{http:?}").contains("s3cret-value"));
}

const USER: &str = "opencode";
const PASSWORD: &str = "per-process-password";

fn authorized(headers: &HeaderMap) -> bool {
    let expected = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{USER}:{PASSWORD}"))
    );
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        == Some(expected.as_str())
}

async fn echo_auth(headers: HeaderMap) -> Response {
    let Some(value) = headers.get(header::AUTHORIZATION) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let token = value
        .to_str()
        .ok()
        .and_then(|v| v.strip_prefix("Basic "))
        .unwrap_or_default();
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(token)
        .unwrap_or_default();
    axum::Json(json!({"decoded": String::from_utf8_lossy(&decoded)})).into_response()
}

async fn health(headers: HeaderMap) -> Response {
    if !authorized(&headers) {
        return (StatusCode::UNAUTHORIZED, "Unauthorized").into_response();
    }
    axum::Json(json!({"healthy": true})).into_response()
}

async fn session(headers: HeaderMap, body: String) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let directory = headers
        .get("x-opencode-directory")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let body: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    axum::Json(json!({"directory": directory, "body": body})).into_response()
}

async fn fail() -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, "e".repeat(800)).into_response()
}

async fn events(headers: HeaderMap) -> Response {
    if !authorized(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let chunks: Vec<Result<Vec<u8>, std::io::Error>> = vec![
        Ok(b"data: {\"type\":\"server.connected\"}\n\n: ping\n\nevent: x\ndata: \xD0".to_vec()),
        Ok(b"\xBF\n\n".to_vec()),
        Ok(b"data: unfinished\n".to_vec()),
    ];
    Response::builder()
        .header(header::CONTENT_TYPE, "text/event-stream")
        .body(Body::from_stream(futures::stream::iter(chunks)))
        .expect("response")
}

async fn serve() -> String {
    let app = Router::new()
        .route("/echo-auth", get(echo_auth))
        .route("/global/health", get(health))
        .route("/session", post(session))
        .route("/fail", get(fail))
        .route("/empty", get(|| async { StatusCode::NO_CONTENT }))
        .route("/event", get(events))
        .route(
            "/slow",
            get(|| async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                "late"
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://127.0.0.1:{port}")
}

fn client(base: &str) -> LoopbackHttp {
    LoopbackHttp::new(
        base,
        Some(BasicAuth {
            user: USER.into(),
            password: PASSWORD.into(),
        }),
    )
    .expect("loopback")
}

#[tokio::test]
async fn the_basic_header_decodes_to_user_and_password() {
    let base = serve().await;
    let body = client(&base)
        .json(Method::GET, "/echo-auth", &[], None, PATIENCE)
        .await
        .expect("json");
    assert_eq!(
        body,
        Some(json!({"decoded": "opencode:per-process-password"}))
    );
}

#[tokio::test]
async fn the_unauthenticated_probe_sends_no_credentials() {
    let base = serve().await;
    let http = client(&base);
    let (status, body) = http
        .request(Method::GET, "/global/health", &[], None, PATIENCE, false)
        .await
        .expect("request");
    assert_eq!(status, 401);
    assert_eq!(body, Some(Value::String("Unauthorized".into())));
    let (status, body) = http
        .request(Method::GET, "/global/health", &[], None, PATIENCE, true)
        .await
        .expect("request");
    assert_eq!((status, body), (200, Some(json!({"healthy": true}))));
}

#[tokio::test]
async fn headers_and_body_reach_the_server() {
    let base = serve().await;
    let body = client(&base)
        .json(
            Method::POST,
            "/session",
            &[("x-opencode-directory", "/work/a")],
            Some(&json!({"title": "t"})),
            PATIENCE,
        )
        .await
        .expect("json");
    assert_eq!(
        body,
        Some(json!({"directory": "/work/a", "body": {"title": "t"}}))
    );
}

#[tokio::test]
async fn a_server_error_keeps_the_start_of_its_body() {
    let base = serve().await;
    let error = client(&base)
        .json(Method::GET, "/fail", &[], None, PATIENCE)
        .await
        .expect_err("500");
    match error {
        HttpError::Status { status, body } => {
            assert_eq!(status, 500);
            assert_eq!(body, "e".repeat(500));
        }
        other => panic!("expected Status, got {other:?}"),
    }
}

#[tokio::test]
async fn no_content_is_none() {
    let base = serve().await;
    let body = client(&base)
        .json(Method::GET, "/empty", &[], None, PATIENCE)
        .await
        .expect("json");
    assert_eq!(body, None);
}

#[tokio::test]
async fn a_request_past_its_timeout_names_the_limit() {
    let base = serve().await;
    let error = client(&base)
        .json(Method::GET, "/slow", &[], None, Duration::from_millis(100))
        .await
        .expect_err("timeout");
    assert!(matches!(error, HttpError::Timeout { limit_ms: 100 }));
}

#[tokio::test]
async fn an_event_stream_delivers_events_in_order_then_ends() {
    let base = serve().await;
    let stream = client(&base).events("/event", &[]).await.expect("events");
    let got: Vec<SseEvent> = tokio::time::timeout(PATIENCE, stream.collect::<Vec<_>>())
        .await
        .expect("the stream never ended")
        .into_iter()
        .map(|item| item.expect("event"))
        .collect();
    assert_eq!(
        got,
        vec![
            event(None, "{\"type\":\"server.connected\"}", None),
            event(Some("x"), "п", None),
        ]
    );
}

#[tokio::test]
async fn an_event_stream_refused_by_the_server_is_an_error() {
    let base = serve().await;
    let error = LoopbackHttp::new(&base, None)
        .expect("loopback")
        .events("/event", &[])
        .await
        .err()
        .expect("401");
    assert!(matches!(error, HttpError::Status { status: 401, .. }));
}
