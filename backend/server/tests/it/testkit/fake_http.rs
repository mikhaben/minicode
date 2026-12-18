use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use base64::Engine as _;
use bytes::Bytes;
use http_body_util::{BodyExt as _, Full};
use hyper::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use hyper::{Method, Request, StatusCode};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use minicode_testkit::scenario::{
    self, FakeLogRecord, HttpRecord, LOG_ENV, MISMATCH_EXIT, SCENARIO_ENV,
};
use serde_json::json;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdout, Command};

use crate::support::FAKE;
use crate::support::sandbox::Sandbox;

const DEADLINE: Duration = Duration::from_secs(10);
const PASSWORD: &str = "fake-password-7d3a";

type HttpClient = Client<HttpConnector, Full<Bytes>>;

struct Server {
    child: Child,
    stdout: BufReader<ChildStdout>,
    stderr: ChildStderr,
    log: std::path::PathBuf,
    _sandbox: Sandbox,
}

impl Server {
    fn start(scenario: &str, args: &[&str]) -> Server {
        let sandbox = Sandbox::new();
        let scenario_path = sandbox.root().join("scenario.jsonl");
        std::fs::write(&scenario_path, scenario).expect("write scenario");
        let log = sandbox.root().join("fake.log");
        let mut child = Command::from(sandbox.command(FAKE))
            .args(args)
            .env(SCENARIO_ENV, &scenario_path)
            .env(LOG_ENV, &log)
            .env("OPENCODE_SERVER_PASSWORD", PASSWORD)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("spawn fake-harness");
        Server {
            stdout: BufReader::new(child.stdout.take().expect("stdout")),
            stderr: child.stderr.take().expect("stderr"),
            child,
            log,
            _sandbox: sandbox,
        }
    }

    async fn line(&mut self) -> String {
        let mut line = String::new();
        tokio::time::timeout(DEADLINE, self.stdout.read_line(&mut line))
            .await
            .expect("a stdout line in time")
            .expect("read stdout");
        line
    }

    async fn exit(mut self) -> (ExitStatus, String, Vec<FakeLogRecord>) {
        drop(self.child.stdin.take());
        let status = tokio::time::timeout(DEADLINE, self.child.wait())
            .await
            .expect("exits in time")
            .expect("wait");
        let mut stderr = String::new();
        self.stderr
            .read_to_string(&mut stderr)
            .await
            .expect("read stderr");
        let log = scenario::read_log(&self.log).expect("read fake log");
        (status, stderr, log)
    }
}

fn client() -> HttpClient {
    Client::builder(TokioExecutor::new()).build_http()
}

fn basic(password: &str) -> String {
    let token = base64::engine::general_purpose::STANDARD.encode(format!("opencode:{password}"));
    format!("Basic {token}")
}

async fn send(
    client: &HttpClient,
    request: Request<Full<Bytes>>,
) -> (StatusCode, Option<String>, Bytes) {
    let response = tokio::time::timeout(DEADLINE, client.request(request))
        .await
        .expect("a response in time")
        .expect("a response");
    let (parts, body) = response.into_parts();
    let content_type = parts
        .headers
        .get(CONTENT_TYPE)
        .map(|value| value.to_str().expect("ascii").to_owned());
    let body = tokio::time::timeout(DEADLINE, body.collect())
        .await
        .expect("the body in time")
        .expect("the body")
        .to_bytes();
    (parts.status, content_type, body)
}

fn create_session(port: u16, authorization: Option<&str>) -> Request<Full<Bytes>> {
    let mut request = Request::builder()
        .method(Method::POST)
        .uri(format!(
            "http://127.0.0.1:{port}/api/session?directory=%2Fwork"
        ))
        .header(CONTENT_TYPE, "application/json");
    if let Some(authorization) = authorization {
        request = request.header(AUTHORIZATION, authorization);
    }
    request
        .body(Full::new(Bytes::from(r#"{"title":"t","extra":1}"#)))
        .expect("request")
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a free port")
        .port()
}

#[tokio::test]
async fn a_password_protected_session_and_event_stream() {
    let port = free_port();
    let mut server = Server::start(
        r#"{"http_reject_unauthenticated": {}}
{"http_listen": {"ready_line": "opencode server listening on http://127.0.0.1:{port}"}}
{"expect_http": {"method": "POST", "path": "/api/session", "query": {"directory": "/work"}, "headers": {"Content-Type": "application/json"}, "body": {"title": "t"}, "auth": {"basic_user": "opencode", "password_env": "OPENCODE_SERVER_PASSWORD"}}}
{"http_respond": {"status": 200, "body": {"id":  "ses_1"}}}
{"sse_wait": {"path": "/api/event"}}
{"sse_emit": {"type": "a"}}
{"sse_emit": {"type": "b"}}
{"sse_close": {}}"#,
        &["serve", "--hostname=127.0.0.1", &format!("--port={port}")],
    );
    assert_eq!(
        server.line().await,
        format!("opencode server listening on http://127.0.0.1:{port}\n")
    );
    let client = client();

    let (status, _, _) = send(&client, create_session(port, None)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = send(&client, create_session(port, Some(&basic("wrong")))).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, content_type, body) =
        send(&client, create_session(port, Some(&basic(PASSWORD)))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_type.as_deref(), Some("application/json"));
    assert_eq!(body, r#"{"id":  "ses_1"}"#);

    let events = Request::builder()
        .uri(format!("http://127.0.0.1:{port}/api/event"))
        .header(ACCEPT, "text/event-stream")
        .header(AUTHORIZATION, basic(PASSWORD))
        .body(Full::new(Bytes::new()))
        .expect("request");
    let (status, content_type, body) = send(&client, events).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(content_type.as_deref(), Some("text/event-stream"));
    assert_eq!(
        body,
        "data: {\"type\": \"a\"}\n\ndata: {\"type\": \"b\"}\n\n"
    );

    let (status, stderr, log) = server.exit().await;
    assert!(status.success(), "{stderr}");
    let requests: Vec<&HttpRecord> = log
        .iter()
        .filter_map(|record| match record {
            FakeLogRecord::Http { http, .. } => Some(http),
            _ => None,
        })
        .collect();
    let seen: Vec<(&str, &str, &str)> = requests
        .iter()
        .map(|http| {
            (
                http.method.as_str(),
                http.path.as_str(),
                http.query.as_str(),
            )
        })
        .collect();
    assert_eq!(
        seen,
        [
            ("POST", "/api/session", "directory=%2Fwork"),
            ("POST", "/api/session", "directory=%2Fwork"),
            ("POST", "/api/session", "directory=%2Fwork"),
            ("GET", "/api/event", ""),
        ]
    );
    assert_eq!(requests[2].body, json!({"title": "t", "extra": 1}));
    let text = serde_json::to_string(&log).expect("serialize");
    for secret in [PASSWORD.to_owned(), basic(PASSWORD), basic("wrong")] {
        assert!(!text.contains(&secret), "{secret} reached the log: {text}");
    }
}

#[tokio::test]
async fn a_wrong_password_exits_97() {
    let mut server = Server::start(
        r#"{"http_listen": {"ready_line": "listening on {port}"}}
{"expect_http": {"method": "GET", "path": "/api/info", "auth": {"basic_user": "opencode", "password_env": "OPENCODE_SERVER_PASSWORD"}}}
{"http_respond": {"status": 200, "body": {}}}"#,
        &["serve"],
    );
    let line = server.line().await;
    let port: u16 = line
        .trim()
        .strip_prefix("listening on ")
        .and_then(|port| port.parse().ok())
        .unwrap_or_else(|| panic!("no port in {line:?}"));
    let info = Request::builder()
        .uri(format!("http://127.0.0.1:{port}/api/info"))
        .header(AUTHORIZATION, basic("wrong-password-11"))
        .body(Full::new(Bytes::new()))
        .expect("request");
    let _ = tokio::time::timeout(DEADLINE, client().request(info)).await;

    let (status, stderr, _) = server.exit().await;
    assert_eq!(status.code(), Some(MISMATCH_EXIT), "{stderr}");
    assert!(
        stderr.contains(r#"with Basic credentials for "opencode" with another password"#),
        "{stderr}"
    );
    assert!(!stderr.contains("wrong-password-11"), "{stderr}");
}

#[tokio::test]
async fn exit_flushes_a_response_larger_than_the_socket_buffer() {
    let payload = "x".repeat(8 * 1024 * 1024);
    let body = serde_json::to_string(&payload).expect("json");
    let script = format!(
        r#"{{"http_listen": {{"ready_line": "listening on {{port}}"}}}}
{{"expect_http": {{"method": "GET", "path": "/large", "auth": "none"}}}}
{{"http_respond": {{"status": 200, "body": {body}}}}}
{{"exit": 0}}"#
    );
    let mut server = Server::start(&script, &["serve"]);
    let line = server.line().await;
    if line.is_empty() {
        let (_, stderr, _) = server.exit().await;
        panic!("fake failed before listening: {stderr}");
    }
    let port: u16 = line
        .trim()
        .strip_prefix("listening on ")
        .expect("port line")
        .parse()
        .expect("port");
    let request = Request::builder()
        .uri(format!("http://127.0.0.1:{port}/large"))
        .body(Full::new(Bytes::new()))
        .expect("request");
    let (status, _, received) = send(&client(), request).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        received.as_ref(),
        body.as_bytes(),
        "exit truncated the answer"
    );
    let (status, stderr, _) = server.exit().await;
    assert!(status.success(), "{stderr}");
}

#[tokio::test]
async fn exit_finishes_a_head_response_with_its_body_suppressed() {
    let mut server = Server::start(
        r#"{"http_listen": {"ready_line": "listening on {port}"}}
{"expect_http": {"method": "HEAD", "path": "/head", "auth": "none"}}
{"http_respond": {"status": 200, "body": {"answer":"unused body"}}}
{"exit": 0}"#,
        &["serve"],
    );
    let line = server.line().await;
    let port: u16 = line
        .trim()
        .strip_prefix("listening on ")
        .expect("port line")
        .parse()
        .expect("port");
    let request = Request::builder()
        .method(Method::HEAD)
        .uri(format!("http://127.0.0.1:{port}/head"))
        .body(Full::new(Bytes::new()))
        .expect("request");
    let response = tokio::time::timeout(DEADLINE, client().request(request))
        .await
        .expect("response in time")
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(hyper::header::CONTENT_LENGTH)
            .expect("content length"),
        "24"
    );
    let body = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    assert!(body.is_empty(), "HEAD returned a body");
    let (status, stderr, _) = server.exit().await;
    assert!(status.success(), "{stderr}");
}
