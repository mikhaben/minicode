use super::*;
use bytes::Bytes;
use hyper::http::Method;
use minicode_platform::http::HttpOutcome;
use minicode_testkit::http::FakeHttp;

#[tokio::test]
async fn a_browser_account_hold_reaches_the_signin_failure() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    let listener = Listener::bind(0, "/callback", "held-state".into(), Landing::Page)
        .await
        .unwrap();
    let port = listener.port().unwrap();
    let http = FakeHttp::default();
    let (_sender, receiver) = mpsc::channel(1);
    let waiting = tokio::spawn(async move {
        wait(
            &http,
            Provider::Claude,
            Waiter::Loopback(listener, receiver),
            &Pkce::new(),
            format!("http://localhost:{port}/callback"),
        )
        .await
        .err()
        .unwrap()
    });
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream
        .write_all(b"GET /callback?state=held-state&error=account_on_hold HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).await.unwrap();
    let failure = waiting.await.unwrap();
    assert_eq!(failure.reason, "account_on_hold");
    assert_eq!(
        failure.message,
        super::super::provider_error::Restriction::OnHold.message()
    );
}

#[tokio::test]
async fn a_pasted_https_callback_keeps_the_http_redirect_and_closes_the_listener() {
    let listener = Listener::bind(0, "/callback", "current".into(), Landing::Page)
        .await
        .unwrap();
    let port = listener.port().unwrap();
    let redirect = format!("http://localhost:{port}/callback");
    let https = format!("https://localhost:{port}/callback");
    let pkce = Pkce {
        state: "current".into(),
        ..Pkce::new()
    };
    let (sender, receiver) = mpsc::channel(1);
    assert!(
        paste::parse(
            &format!("{https}?code=bad%&state=current"),
            "current",
            &redirect,
            true
        )
        .is_err()
    );
    sender
        .try_send(
            paste::parse(
                &format!("{https}?code=valid&state=current"),
                "current",
                &redirect,
                true,
            )
            .unwrap(),
        )
        .unwrap();
    let grant = wait(
        &FakeHttp::default(),
        Provider::Claude,
        Waiter::Loopback(listener, receiver),
        &pkce,
        redirect.clone(),
    )
    .await
    .unwrap();
    assert_eq!(grant.code, "valid");
    assert_eq!(grant.redirect, redirect);
    assert_eq!(grant.verifier, pkce.verifier);
    assert!(
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn cancelling_the_wait_closes_the_callback_listener() {
    let listener = Listener::bind(0, "/callback", "current".into(), Landing::Page)
        .await
        .unwrap();
    let port = listener.port().unwrap();
    let (_sender, receiver) = mpsc::channel(1);
    let cancel = CancellationToken::new();
    cancel.cancel();
    let ended = granted(
        &FakeHttp::default(),
        Provider::Claude,
        Waiter::Loopback(listener, receiver),
        &Pkce::new(),
        format!("http://localhost:{port}/callback"),
        SIGNIN_TIMEOUT,
        &cancel,
    )
    .await;
    assert!(matches!(ended, Err(Ended::Cancelled)));
    assert!(
        tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_err()
    );
}

#[test]
fn claude_restriction_guidance_is_not_applied_to_codex_callbacks() {
    let failure = Failure::provider(Provider::Codex, "account_on_hold", Some("billing_error"));
    assert_eq!(failure.reason, "provider_refused");
    assert!(!failure.message.contains("Claude"));
    assert_eq!(
        failure.message,
        "The provider ended the sign-in: account_on_hold (billing_error)"
    );
    assert_eq!(
        Failure::provider(Provider::Claude, "access_denied", Some("billing_error")).reason,
        "billing_error"
    );
}

#[tokio::test(start_paused = true)]
async fn signin_device_code_expires_after_15_minutes() {
    let http = FakeHttp::default();
    let interval = Duration::from_secs(3);
    let polls = DEVICE_CODE_MS / interval.as_millis() as u64;
    for _ in 0..polls {
        http.script(
            Method::POST,
            "https://auth.openai.com/api/accounts/deviceauth/token",
            Ok(HttpOutcome::Response {
                status: 403,
                body: Bytes::new(),
                headers: Vec::new(),
            }),
        );
    }
    let code = DeviceCode {
        user_code: "U".into(),
        device_auth_id: "D".into(),
        interval,
    };
    let started = tokio::time::Instant::now();
    let Err(ended) = granted(
        &http,
        Provider::Codex,
        Waiter::Device(code),
        &Pkce::new(),
        CODEX_DEVICE_REDIRECT.to_owned(),
        Duration::from_millis(DEVICE_CODE_MS),
        &CancellationToken::new(),
    )
    .await
    else {
        panic!("a device code never granted gave a code");
    };
    assert!(matches!(
        ended,
        Ended::Expired { after, then } if after.as_secs() == 900 && then == BROWSER_EXPIRED
    ));
    assert_eq!(started.elapsed(), Duration::from_millis(DEVICE_CODE_MS));
}

#[tokio::test]
async fn signin_busy_port_is_port_in_use() {
    let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = held.local_addr().unwrap().port();
    let Err(error) = Listener::bind(port, "/auth/callback", "s".into(), Landing::Page).await else {
        panic!("bound a busy port");
    };
    let refused = port_error(port, error);
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::Unavailable, Some("port_in_use"))
    );
    assert!(
        refused.message.contains(&port.to_string()),
        "{}",
        refused.message
    );
}

#[test]
fn signin_reads_a_pasted_code() {
    assert_eq!(
        paste::parse(" abc#s1 ", "s1", CLAUDE_CODE_REDIRECT, false),
        Ok(Callback::Code("abc".to_owned()))
    );
    assert_eq!(
        paste::parse(
            "https://console.anthropic.com/oauth/code/callback?code=abc&state=s1",
            "s1",
            CLAUDE_CODE_REDIRECT,
            false
        ),
        Ok(Callback::Code("abc".to_owned()))
    );
    assert!(paste::parse("abc", "s1", CLAUDE_CODE_REDIRECT, false).is_err());
    assert!(paste::parse("#s1", "s1", CLAUDE_CODE_REDIRECT, false).is_err());
}

fn agy_waiting() -> SignInProgress {
    let mut progress = waiting("agy-run", Provider::Antigravity, SignInFlow::Code, None);
    progress.state = SignInState::Adopting;
    progress
}

#[test]
fn a_landed_agy_sign_in_keeps_only_a_safe_detail_of_its_message() {
    let runs = Runs::default();
    let agy = Custody::Agy {
        code: None,
        check: None,
    };
    runs.claim(Provider::Antigravity, agy_waiting(), agy)
        .unwrap();
    let topic = runs.subscribe(Provider::Antigravity);
    let message = format!(
        "Signed in, but not activated: see https://accounts.example/held/{} {}",
        "a".repeat(40),
        "word ".repeat(80)
    );
    runs.finish(
        Provider::Antigravity,
        Ended::Succeeded {
            account_id: "account".to_owned(),
            reason: Some("activate_failed".to_owned()),
            error: Some(message.clone()),
        },
    );
    let last: SignInProgress = serde_json::from_value(topic.borrow().data.to_value()).unwrap();
    let shown = last.error.unwrap();
    assert!(!shown.contains("https://"), "{shown}");
    assert!(shown.chars().count() <= 240, "{shown}");
    assert_eq!(shown, runs::safe_detail(&message));
}

#[test]
fn an_agy_sign_in_deadline_comes_from_the_pool_clock() {
    if !crate::tests::rooted("signin::tests::an_agy_sign_in_deadline_comes_from_the_pool_clock") {
        return;
    }
    crate::tests::runtime().block_on(async {
        let clock = minicode_kernel::clock::ManualClock::new(1_000_000);
        let (_f, ops, _settings, _manager, _report, usage) =
            crate::tests::rotation::services_on(Arc::new(crate::tests::NoHttp), clock.clock())
                .await;
        let signin = SignInService::new(ops, 0);
        let events = crate::AccountEvents::new();
        let first = signin
            .start_agy(&usage, &events, SignInFlow::Code, None)
            .await
            .unwrap();
        assert_eq!(first.expires_at, Some(1_000_000 + 600_000));
        signin.stop().await;
    });
}
