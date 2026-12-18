use std::path::Path;
use std::sync::Arc;

use minicode_harness::api::{Harness, HarnessRegistry};
use minicode_integrations::{antigravity, claude, codex, opencode, pi};
use minicode_kernel::error::ErrorCode;
use minicode_protocol::Namespace;
use minicode_protocol::backend::{
    BackendDescribe, BackendIdentity, BackendIdentityParams, BackendIdentitySet, HarnessInfo,
    NoParams, Platform,
};

use crate::support::daemon::{Daemon, DaemonOptions};
use crate::support::server_error;

#[tokio::test]
async fn describes_this_daemon_to_the_socket_and_the_webview() {
    let daemon = Daemon::start(DaemonOptions::default());
    let socket = daemon.connect().await;
    let description = socket.call::<BackendDescribe>(NoParams {}).await.unwrap();
    let welcome = socket.welcome();
    assert_eq!(
        (
            &description.environment_id,
            &description.boot_id,
            &description.build,
            description.namespace,
            &description.capabilities
        ),
        (
            &welcome.environment_id,
            &welcome.boot_id,
            &welcome.build,
            Namespace::Dev,
            &welcome.capabilities
        )
    );
    let platform = match std::env::consts::OS {
        "macos" => Platform::Darwin,
        "linux" => Platform::Linux,
        other => panic!("no platform for {other}"),
    };
    assert_eq!(
        (description.platform, description.arch.as_str()),
        (platform, std::env::consts::ARCH)
    );
    assert_eq!(
        description.host_name,
        rustix::system::uname().nodename().to_string_lossy()
    );
    assert_eq!(Path::new(&description.home_dir), daemon.sandbox().home());
    assert_eq!(
        Path::new(&description.default_cwd),
        daemon.sandbox().root().canonicalize().unwrap()
    );

    let webview = daemon.connect_webview("tauri://localhost").await.unwrap();
    assert_eq!(
        webview.call::<BackendDescribe>(NoParams {}).await.unwrap(),
        description
    );
}

fn change() -> BackendIdentityParams {
    BackendIdentityParams::default()
}

#[tokio::test]
async fn identity_is_set_kept_and_cleared() {
    let mut daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let before = client.call::<BackendDescribe>(NoParams {}).await.unwrap();
    assert_eq!((&before.name, &before.icon), (&None, &None));
    let longest = client
        .call::<BackendIdentitySet>(BackendIdentityParams {
            name: Some("é".repeat(100)),
            icon: Some("a".repeat(32)),
            ..change()
        })
        .await
        .unwrap();
    assert_eq!(
        (
            longest.name.unwrap().chars().count(),
            longest.icon.unwrap().len()
        ),
        (100, 32)
    );
    let saved = client
        .call::<BackendIdentitySet>(BackendIdentityParams {
            name: Some("  Studio  ".into()),
            icon: Some("laptop".into()),
            ..change()
        })
        .await
        .unwrap();
    assert_eq!(
        saved,
        BackendIdentity {
            name: Some("Studio".into()),
            icon: Some("laptop".into()),
        }
    );
    let refusals = [
        (
            BackendIdentityParams {
                name: Some("   ".into()),
                ..change()
            },
            ErrorCode::BadRequest,
            "invalid_name",
        ),
        (
            BackendIdentityParams {
                name: Some("a\u{7}b".into()),
                ..change()
            },
            ErrorCode::BadRequest,
            "invalid_name",
        ),
        (
            BackendIdentityParams {
                name: Some("x".repeat(101)),
                ..change()
            },
            ErrorCode::LimitExceeded,
            "invalid_name",
        ),
        (
            BackendIdentityParams {
                name: Some("Other".into()),
                icon: Some("Laptop".into()),
                ..change()
            },
            ErrorCode::BadRequest,
            "invalid_icon",
        ),
        (
            BackendIdentityParams {
                name: Some("line\nbreak".into()),
                ..change()
            },
            ErrorCode::BadRequest,
            "invalid_name",
        ),
        (
            BackendIdentityParams {
                name: Some("Other".into()),
                clear_name: true,
                ..change()
            },
            ErrorCode::BadRequest,
            "invalid_name",
        ),
        (
            BackendIdentityParams {
                icon: Some("a".repeat(33)),
                ..change()
            },
            ErrorCode::BadRequest,
            "invalid_icon",
        ),
        (
            BackendIdentityParams {
                icon: Some(String::new()),
                ..change()
            },
            ErrorCode::BadRequest,
            "invalid_icon",
        ),
        (
            BackendIdentityParams {
                icon: Some("laptop_2".into()),
                ..change()
            },
            ErrorCode::BadRequest,
            "invalid_icon",
        ),
        (
            BackendIdentityParams {
                icon: Some("server".into()),
                clear_icon: true,
                ..change()
            },
            ErrorCode::BadRequest,
            "invalid_icon",
        ),
        (
            BackendIdentityParams {
                name: Some("é".repeat(101)),
                ..change()
            },
            ErrorCode::LimitExceeded,
            "invalid_name",
        ),
    ];
    for (params, code, reason) in refusals {
        let error = server_error(client.call::<BackendIdentitySet>(params.clone()).await);
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (code, Some(reason)),
            "{params:?}"
        );
        if code == ErrorCode::LimitExceeded {
            assert!(
                error.message.ends_with("name_chars=100, asked for 101"),
                "{}",
                error.message
            );
        }
    }
    drop(client);
    daemon.stop();
    daemon.restart();
    let client = daemon.connect().await;
    let after = client.call::<BackendDescribe>(NoParams {}).await.unwrap();
    assert_eq!(
        (
            after.environment_id.as_str(),
            after.name.as_deref(),
            after.icon.as_deref()
        ),
        (
            before.environment_id.as_str(),
            Some("Studio"),
            Some("laptop")
        )
    );
    let renamed = client
        .call::<BackendIdentitySet>(BackendIdentityParams {
            name: Some("Desk".into()),
            ..change()
        })
        .await
        .unwrap();
    assert_eq!(
        (renamed.name.as_deref(), renamed.icon.as_deref()),
        (Some("Desk"), Some("laptop"))
    );
    let cleared = client
        .call::<BackendIdentitySet>(BackendIdentityParams {
            clear_name: true,
            clear_icon: true,
            ..change()
        })
        .await
        .unwrap();
    assert_eq!(cleared, BackendIdentity::default());
    let described = client.call::<BackendDescribe>(NoParams {}).await.unwrap();
    assert_eq!(
        (
            described.environment_id.as_str(),
            &described.name,
            &described.icon
        ),
        (before.environment_id.as_str(), &None, &None)
    );
}

#[tokio::test]
async fn advertises_machine_settings_v1() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let description = client.call::<BackendDescribe>(NoParams {}).await.unwrap();
    assert!(
        description
            .capabilities
            .iter()
            .any(|capability| capability == "machine-settings-v1"),
        "{:?}",
        description.capabilities
    );
}

#[tokio::test]
async fn lists_every_registered_harness_with_its_descriptor() {
    let daemon = Daemon::start(DaemonOptions::default());
    let client = daemon.connect().await;
    let description = client.call::<BackendDescribe>(NoParams {}).await.unwrap();
    let registry = HarnessRegistry::new([
        Arc::from(claude::harness()),
        Arc::from(codex::harness()),
        Arc::from(opencode::harness()),
        Arc::from(pi::harness()),
        Arc::from(antigravity::harness()),
    ] as [Arc<dyn Harness>; 5]);
    let expected: Vec<HarnessInfo> = registry
        .iter()
        .map(|descriptor| {
            let info = HarnessInfo::from(descriptor);
            assert_eq!(
                (
                    info.display_name.as_str(),
                    &info.access_modes,
                    info.access_fallbacks.len(),
                    info.capabilities.steer,
                    info.capabilities.rewind_by_turn_id,
                    info.capabilities.builtin_subagents,
                    info.in_place.model_settings,
                    info.in_place.instructions,
                ),
                (
                    descriptor.display_name.as_str(),
                    &descriptor.capabilities.access_modes,
                    descriptor.access_fallbacks.len(),
                    descriptor.capabilities.steer,
                    descriptor.capabilities.rewind_by_turn_id,
                    descriptor.capabilities.builtin_subagents,
                    descriptor.in_place.model_settings,
                    descriptor.in_place.instructions,
                ),
            );
            info
        })
        .collect();
    assert_eq!(description.harnesses, expected);
    let ids: Vec<&str> = description
        .harnesses
        .iter()
        .map(|harness| harness.id.as_str())
        .collect();
    assert_eq!(ids, ["antigravity", "claude", "codex", "opencode", "pi"]);
}

async fn raw_socket(daemon: &Daemon) -> crate::transport::Raw {
    let socket = tokio::net::UnixStream::connect(daemon.endpoint().socket)
        .await
        .unwrap();
    let mut raw = crate::transport::Raw::over(Box::new(socket)).await;
    let welcome = raw.hello("have").await;
    assert!(
        welcome
            .capabilities
            .contains(&minicode_protocol::VALUE_UNCHANGED.to_owned())
    );
    raw
}

#[tokio::test]
async fn describe_and_settings_answer_unchanged_to_their_digest_and_settings_keep_it_across_a_restart()
 {
    use crate::transport::{req, sub, with_have};
    use minicode_protocol::{Outcome, ServerFrame};
    use serde_json::{Value, json};

    let describe = |id, have: &str| with_have(req(id, "backend.describe", json!({}), None), have);
    let settings = |id, have: &str| with_have(sub(id, "settings", json!({}), None), have);
    let mut daemon = Daemon::start(DaemonOptions::default());
    let mut raw = raw_socket(&daemon).await;
    raw.send(&describe(1, "")).await;
    let ServerFrame::Res {
        outcome: Outcome::Ok(described),
        digest: Some(described_digest),
        unchanged: None,
        ..
    } = raw.frame().await
    else {
        panic!("a describe with an empty have gets the description and its digest");
    };
    raw.send(&describe(2, &described_digest)).await;
    assert_eq!(
        raw.frame().await,
        ServerFrame::Res {
            id: 2,
            outcome: Outcome::Ok(Value::Null),
            digest: Some(described_digest.clone()),
            unchanged: Some(true),
        }
    );
    raw.send(&settings(3, "")).await;
    let ServerFrame::Snap {
        digest: Some(held),
        unchanged: None,
        ..
    } = raw.frame().await
    else {
        panic!("a settings sub with an empty have gets the value and its digest");
    };
    drop(raw);

    daemon.stop();
    daemon.restart();
    let mut raw = raw_socket(&daemon).await;
    raw.send(&settings(1, &held)).await;
    assert!(matches!(
        raw.frame().await,
        ServerFrame::Snap { data: Value::Null, digest: Some(digest), unchanged: Some(true), .. } if digest == held
    ));
    raw.send(&describe(2, &described_digest)).await;
    let ServerFrame::Res {
        outcome: Outcome::Ok(again),
        unchanged: None,
        ..
    } = raw.frame().await
    else {
        panic!("a restarted daemon's description names its new boot");
    };
    assert_ne!(again["bootId"], described["bootId"]);

    let change = json!({ "key": "sessions.followUpBehavior", "value": "queue" });
    raw.send(&req(3, "settings.set", change, None)).await;
    let (saved, before) = raw.res(3).await;
    saved.unwrap();
    let evt = match before.into_iter().next() {
        Some(evt) => evt,
        None => raw.frame().await,
    };
    let ServerFrame::Evt {
        id: 1,
        digest: Some(changed),
        ..
    } = evt
    else {
        panic!("a changed setting reaches the sub with its new digest");
    };
    assert_ne!(changed, held);
    raw.send(&settings(4, &held)).await;
    let ServerFrame::Snap {
        data,
        digest: Some(current),
        unchanged: None,
        ..
    } = raw.frame().await
    else {
        panic!("a held value that changed comes whole");
    };
    assert_eq!(data["settings"]["sessions.followUpBehavior"], "queue");
    assert_eq!(current, changed);
}
