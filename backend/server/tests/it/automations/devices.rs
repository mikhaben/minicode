use minicode_client::RawRequest;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::ServerFrame;
use serde_json::{Value, json};

use crate::support::daemon::{Daemon, DaemonOptions};
use crate::transport::auth::{paired_mobile, paired_web};
use crate::transport::{req, sub};

fn automation(id: &str, cwd: &str) -> Value {
    json!({
        "id": id, "name": id, "prompt": "Check", "harness": "codex", "model": "codex:test",
        "cwd": cwd, "workspaceMode": "current",
        "scheduleKind": "hourly", "minute": 0, "time": "09:00", "dayOfWeek": 1,
        "missedRunGraceMinutes": 0, "enabled": false,
        "triggers": [{
            "id": "hourly", "kind": "time", "scheduleKind": "hourly", "minute": 0,
            "time": "09:00", "dayOfWeek": 1
        }]
    })
}

fn ids(value: &Value) -> Vec<&str> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|automation| automation["id"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn a_paired_device_cannot_reach_remote_automations() {
    let daemon = Daemon::start(DaemonOptions::default());
    let here = daemon.sandbox().root().join("project");
    let here = here.to_str().unwrap();
    let there = "remote://env-box/home/me/app";
    let desktop = daemon.connect_desktop(None).await;
    for definition in [automation("here", here), automation("there", there)] {
        desktop
            .request(RawRequest {
                method: "automations.upsert".to_owned(),
                params: json!({ "automation": definition }),
                command_id: None,
                env: None,
            })
            .await
            .unwrap();
    }
    for mut device in [
        paired_web(&daemon, "browser-automations").await,
        paired_mobile(&daemon, "phone-automations").await,
    ] {
        device.send(&sub(1, "automations", json!({}), None)).await;
        let ServerFrame::Snap { data, .. } = device.frame().await else {
            panic!("expected the automations snapshot");
        };
        assert_eq!(ids(&data), ["here"]);
        let refused = [
            (
                2,
                "automations.upsert",
                json!({ "automation": automation("far", there) }),
                None,
            ),
            (
                3,
                "automations.upsert",
                json!({ "automation": automation("there", here) }),
                None,
            ),
            (4, "automations.delete", json!({"id": "there"}), None),
            (5, "automations.runs.list", json!({"id": "there"}), None),
            (
                6,
                "automations.runNow",
                json!({"id": "there"}),
                Some("run-there"),
            ),
        ];
        for (id, method, params, command_id) in refused {
            device.send(&req(id, method, params, command_id)).await;
            let error = device.res(id).await.0.unwrap_err();
            assert_eq!(
                (error.code, error.reason.as_deref()),
                (ErrorCode::Forbidden, Some("device_direct_only")),
                "{method}"
            );
        }
        device
            .send(&req(
                7,
                "automations.upsert",
                json!({ "automation": automation("here", here) }),
                None,
            ))
            .await;
        assert_eq!(device.res(7).await.0.unwrap()["id"], "here");
        device
            .send(&req(
                8,
                "automations.runs.list",
                json!({"id": "here"}),
                None,
            ))
            .await;
        assert_eq!(device.res(8).await.0.unwrap(), json!([]));
    }
    let listed = desktop
        .subscribe::<minicode_protocol::automations::AutomationsTopic>(
            minicode_protocol::automations::AutomationsTopicParams::default(),
        )
        .await
        .unwrap()
        .next()
        .await;
    let minicode_client::Step::Snapshot { data, .. } = listed else {
        panic!("expected the automations snapshot");
    };
    let mut saved: Vec<&str> = data
        .iter()
        .map(|automation| automation.definition.id.as_str())
        .collect();
    saved.sort_unstable();
    assert_eq!(saved, ["here", "there"]);
}
