use super::*;

fn fake_tailscale(
    config: serde_json::Value,
) -> (
    crate::support::daemon::Daemon,
    crate::support::sandbox::Sandbox,
) {
    use crate::support::daemon::{Daemon, DaemonOptions};
    let binaries = crate::support::sandbox::Sandbox::new();
    let binary = binaries.root().join("tailscale");
    std::os::unix::fs::symlink(crate::support::FAKE, &binary).unwrap();
    let daemon = Daemon::start(DaemonOptions {
        env: vec![
            ("MINICODE_LOG".into(), "minicode_host=trace".into()),
            (
                "MINICODE_TAILSCALE_BINARY".into(),
                binary.to_string_lossy().into_owned(),
            ),
            ("MINICODE_FAKE_TAILSCALE".into(), config.to_string()),
        ],
    });
    (daemon, binaries)
}

fn tailscale_calls(daemon: &crate::support::daemon::Daemon) -> Vec<serde_json::Value> {
    std::fs::read_to_string(daemon.sandbox().root().join("tailscale-calls.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[tokio::test]
async fn tailscale_sets_unconfigured_443_and_reuses_its_exact_proxy() {
    use minicode_protocol::auth::{AuthPairingCreate, PairingCreateParams};
    for serve_status in [
        serde_json::Value::Null,
        json!({}),
        json!({"TCP":{"443":{"HTTPS":true}},"Web":{"host.tail.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:{port}"}}}}}),
    ] {
        let already_configured = serve_status.get("TCP").is_some();
        let (daemon, _binaries) = fake_tailscale(json!({
            "status":{"Self":{"DNSName":"  host.tail.ts.net.  "}}, "serveStatus":serve_status,
        }));
        let result = daemon
            .connect()
            .await
            .call::<AuthPairingCreate>(PairingCreateParams {
                base: None,
                tailscale: Some(true),
            })
            .await
            .unwrap();
        assert_eq!(
            result.link,
            format!("https://host.tail.ts.net/pair#code={}", result.code)
        );
        let mut expected = vec![
            json!(["status", "--json"]),
            json!(["serve", "status", "--json"]),
        ];
        if !already_configured {
            expected.push(json!([
                "serve",
                "--bg",
                "--https=443",
                format!("http://127.0.0.1:{}", daemon.endpoint().port)
            ]));
        }
        assert_eq!(tailscale_calls(&daemon), expected);
    }
}

#[tokio::test]
async fn funnel_mapping_refused() {
    use minicode_protocol::auth::{AuthPairingCreate, PairingCreateParams};
    for (funnel, refused) in [
        (json!({"host.tail.ts.net:443":true}), true),
        (json!({"host.tail.ts.net:443":false}), false),
        (json!({"other.tail.ts.net:443":true}), false),
    ] {
        let (daemon, _binaries) = fake_tailscale(json!({
            "status":{"Self":{"DNSName":"host.tail.ts.net."}},
            "serveStatus":{
                "TCP":{"443":{"HTTPS":true}},
                "Web":{"host.tail.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:{port}"}}}},
                "AllowFunnel":funnel,
            },
        }));
        let result = daemon
            .connect()
            .await
            .call::<AuthPairingCreate>(PairingCreateParams {
                base: None,
                tailscale: Some(true),
            })
            .await;
        if refused {
            let CallError::Server(error) = result.unwrap_err() else {
                panic!("expected server refusal");
            };
            assert_eq!(error.code, ErrorCode::Conflict);
            assert_eq!(error.reason.as_deref(), Some("tailscale_funnel_enabled"));
            assert!(error.message.contains("tailscale funnel --https=443 off"));
        } else {
            assert!(result.is_ok());
        }
        assert_eq!(
            tailscale_calls(&daemon),
            vec![
                json!(["status", "--json"]),
                json!(["serve", "status", "--json"])
            ]
        );
    }
}

#[tokio::test]
async fn tailscale_refuses_other_443_mappings_without_overwriting() {
    use minicode_protocol::auth::{AuthPairingCreate, PairingCreateParams};
    for config in [
        json!({"TCP":{"443":{"HTTPS":true}},"Web":{"host.tail.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:9999"}}}}}),
        json!({"TCP":{"443":{"TCPForward":"127.0.0.1:9999"}}}),
        json!({"Web":{"other.tail.ts.net:443":{"Handlers":{"/":{"Path":"/some/files"}}}}}),
    ] {
        let (daemon, _binaries) = fake_tailscale(
            json!({"status":{"Self":{"DNSName":"host.tail.ts.net."}},"serveStatus":config}),
        );
        let error = daemon
            .connect()
            .await
            .call::<AuthPairingCreate>(PairingCreateParams {
                base: None,
                tailscale: Some(true),
            })
            .await
            .unwrap_err();
        let CallError::Server(error) = error else {
            panic!("server rejection expected")
        };
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::Conflict, Some("tailscale_port_taken"))
        );
        assert!(
            error.message.contains("9999") || error.message.contains("/some/files"),
            "{}",
            error.message
        );
        assert_eq!(
            tailscale_calls(&daemon),
            vec![
                json!(["status", "--json"]),
                json!(["serve", "status", "--json"])
            ]
        );
    }
}

#[tokio::test]
async fn tailscale_runs_the_macos_app_binary_as_its_cli_and_names_output_that_isnt_json() {
    use minicode_protocol::auth::{AuthPairingCreate, PairingCreateParams};
    let (daemon, _binaries) = fake_tailscale(json!({
        "macApp":true, "status":{"Self":{"DNSName":"host.tail.ts.net."}}, "serveStatus":null,
    }));
    let result = daemon
        .connect()
        .await
        .call::<AuthPairingCreate>(PairingCreateParams {
            base: None,
            tailscale: Some(true),
        })
        .await
        .unwrap();
    assert!(
        result
            .link
            .starts_with("https://host.tail.ts.net/pair#code=")
    );

    let (daemon, _binaries) = fake_tailscale(json!({
        "status":"Tailscale is stopped.", "serveStatus":null,
    }));
    let error = daemon
        .connect()
        .await
        .call::<AuthPairingCreate>(PairingCreateParams {
            base: None,
            tailscale: Some(true),
        })
        .await
        .unwrap_err();
    let CallError::Server(error) = error else {
        panic!("server rejection expected")
    };
    assert_eq!(error.reason.as_deref(), Some("tailscale_failed"));
    assert!(
        error.message.contains("Tailscale is stopped."),
        "{}",
        error.message
    );
}

#[tokio::test]
async fn tailscale_that_isnt_connected_says_what_to_do_and_changes_nothing() {
    use minicode_protocol::auth::{AuthPairingCreate, PairingCreateParams};
    for (state, says) in [
        (
            "Stopped",
            "Tailscale is turned off. Open Tailscale and connect, then try again.",
        ),
        (
            "NeedsLogin",
            "Tailscale is signed out. Open Tailscale and sign in, then try again.",
        ),
        (
            "NeedsMachineAuth",
            "This computer is waiting for approval in your Tailscale admin console.",
        ),
        (
            "Starting",
            "Tailscale is Starting. Wait until it is connected, then try again.",
        ),
    ] {
        let (daemon, _binaries) = fake_tailscale(json!({
            "status":{"BackendState":state,"Self":{"DNSName":"host.tail.ts.net."}}, "serveStatus":null,
        }));
        let error = daemon
            .connect()
            .await
            .call::<AuthPairingCreate>(PairingCreateParams {
                base: None,
                tailscale: Some(true),
            })
            .await
            .unwrap_err();
        let CallError::Server(error) = error else {
            panic!("server rejection expected")
        };
        assert_eq!(
            (error.code, error.reason.as_deref(), error.message.as_str()),
            (ErrorCode::Unavailable, Some("tailscale_failed"), says)
        );
        assert_eq!(tailscale_calls(&daemon), vec![json!(["status", "--json"])]);
    }
}

#[tokio::test]
async fn tailscale_failures_preserve_stderr_only_for_the_caller() {
    use minicode_protocol::auth::{AuthPairingCreate, PairingCreateParams};
    let stderr = "permission denied tskey-fixture-secret; sudo tailscale set --operator=$USER\n";
    for fail_command in ["status", "serveStatus", "serve"] {
        let (daemon, _binaries) = fake_tailscale(json!({
            "status":{"Self":{"DNSName":"host.tail.ts.net."}}, "serveStatus":null,
            "failCommand":fail_command,"stderr":stderr,
        }));
        let error = daemon
            .connect()
            .await
            .call::<AuthPairingCreate>(PairingCreateParams {
                base: None,
                tailscale: Some(true),
            })
            .await
            .unwrap_err();
        let CallError::Server(error) = error else {
            panic!("server rejection expected")
        };
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::Unavailable, Some("tailscale_failed"))
        );
        assert!(error.message.ends_with(stderr), "{}", error.message);
        assert!(!daemon.output().contains("tskey-fixture-secret"));
        crate::support::logs::wait_in_folder(&daemon.data("logs"), "request.failed", |record| {
            record["reason"] == "tailscale_failed"
        });
        let log = std::fs::read_to_string(daemon.data("logs/host.log")).unwrap();
        assert!(!log.contains("tskey-fixture-secret"));
        assert_eq!(
            tailscale_calls(&daemon).len(),
            match fail_command {
                "status" => 1,
                "serveStatus" => 2,
                _ => 3,
            }
        );
    }
}
