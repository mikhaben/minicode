use minicode_client::Step;
use minicode_protocol::backend::NoParams;
use minicode_protocol::remote::{MachineIdParams, MachinesRemove, MachinesTopic};

use crate::support::daemon::{Daemon, DaemonOptions};

#[tokio::test(flavor = "multi_thread")]
async fn machines_send_the_saved_list_then_each_change() {
    let mut daemon = Daemon::start(DaemonOptions::default());
    daemon.stop();
    {
        let db = rusqlite::Connection::open(daemon.data("db/host.db")).unwrap();
        db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        db.execute(
            "INSERT INTO machines (id, name, ssh_target, ssh_port, environment_id, target, \
             created_at) VALUES ('m1', 'box', 'user@box', NULL, 'env-box', \
             'aarch64-apple-darwin', 1)",
            [],
        )
        .unwrap();
    }
    daemon.restart();
    let client = daemon.connect().await;
    let mut machines = client
        .subscribe::<MachinesTopic>(NoParams {})
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = machines.next().await else {
        panic!("the machines topic opened with something else than a snapshot");
    };
    assert_eq!(
        data.iter()
            .map(|machine| machine.id.as_str())
            .collect::<Vec<_>>(),
        ["m1"]
    );
    client
        .call::<MachinesRemove>(MachineIdParams { id: "m1".into() })
        .await
        .unwrap();
    loop {
        let Step::Event { data, .. } = machines.next().await else {
            panic!("the machines topic went on with something else than an event");
        };
        if data.is_empty() {
            break;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_bound_client_cannot_see_machines() {
    use minicode_kernel::error::ErrorCode;
    use minicode_protocol::ServerFrame;
    use serde_json::json;

    use crate::transport::auth::{paired_mobile, paired_web};
    use crate::transport::{req, sub};

    let daemon = Daemon::start(DaemonOptions::default());
    for mut device in [
        paired_web(&daemon, "browser-machines").await,
        paired_mobile(&daemon, "phone-machines").await,
    ] {
        for (id, topic, params) in [
            (1, "machines", json!({})),
            (2, "ssh.setup", json!({"jobId": "job-1"})),
        ] {
            device.send(&sub(id, topic, params, None)).await;
            let ServerFrame::End {
                id: ended, error, ..
            } = device.frame().await
            else {
                panic!("expected {topic} to end");
            };
            let error = error.unwrap();
            assert_eq!(
                (ended, error.code, error.reason.as_deref()),
                (id, ErrorCode::Forbidden, Some("device_direct_only"))
            );
        }
        for (id, method, params) in [
            (
                3,
                "ssh.setup.run",
                json!({"jobId": "job-2", "target": "user@box"}),
            ),
            (4, "machines.describe", json!({"id": "m1"})),
            (
                5,
                "machines.reconnect",
                json!({"id": "m1", "jobId": "job-3"}),
            ),
            (6, "machines.update", json!({"id": "m1", "jobId": "job-4"})),
            (7, "machines.disconnect", json!({"id": "m1"})),
            (8, "machines.connect", json!({"id": "m1"})),
            (9, "machines.retry", json!({})),
        ] {
            device.send(&req(id, method, params, None)).await;
            let error = device.res(id).await.0.unwrap_err();
            assert_eq!(
                (error.code, error.reason.as_deref()),
                (ErrorCode::Forbidden, Some("device_direct_only")),
                "{method}"
            );
        }
    }
    let client = daemon.connect().await;
    let mut machines = client
        .subscribe::<MachinesTopic>(NoParams {})
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = machines.next().await else {
        panic!("the machines topic opened with something else than a snapshot");
    };
    assert!(data.is_empty());
    client
        .call::<minicode_protocol::remote::MachinesRetry>(NoParams {})
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn disconnect_and_connect_round_trip() {
    use minicode_protocol::remote::{
        MachineConnection, MachineEventKind, MachinesConnect, MachinesDisconnect,
    };

    let mut daemon = Daemon::start(DaemonOptions::default());
    daemon.stop();
    {
        let db = rusqlite::Connection::open(daemon.data("db/host.db")).unwrap();
        db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
        db.execute(
            "INSERT INTO machines (id, name, ssh_target, ssh_port, environment_id, target, \
             created_at) VALUES ('m1', 'box', 'user@box', NULL, 'env-box', \
             'aarch64-apple-darwin', 1)",
            [],
        )
        .unwrap();
    }
    daemon.restart();
    let client = daemon.connect().await;
    let disconnected = client
        .call::<MachinesDisconnect>(MachineIdParams { id: "m1".into() })
        .await
        .unwrap();
    assert_eq!(disconnected.connection, MachineConnection::Disconnected);
    drop(client);
    daemon.stop();
    daemon.restart();
    let client = daemon.connect().await;
    let mut machines = client
        .subscribe::<MachinesTopic>(NoParams {})
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = machines.next().await else {
        panic!("the machines topic opened with something else than a snapshot");
    };
    assert_eq!(
        data.iter()
            .map(|machine| (machine.id.as_str(), machine.connection))
            .collect::<Vec<_>>(),
        [("m1", MachineConnection::Disconnected)]
    );
    client
        .call::<MachinesConnect>(MachineIdParams { id: "m1".into() })
        .await
        .unwrap();
    let machine = loop {
        let Step::Event { data, .. } = machines.next().await else {
            panic!("the machines topic went on with something else than an event");
        };
        if data[0].connection != MachineConnection::Disconnected {
            break data[0].clone();
        }
    };
    assert_eq!(machine.connection, MachineConnection::Offline);
    assert_eq!(
        machine
            .history
            .iter()
            .map(|event| event.event)
            .collect::<Vec<_>>(),
        [MachineEventKind::Connected, MachineEventKind::Disconnected]
    );

    let webview = daemon.connect_webview("tauri://localhost").await.unwrap();
    let refused = webview
        .call::<MachinesRemove>(MachineIdParams { id: "m1".into() })
        .await;
    let error = crate::support::server_error(refused);
    assert_eq!(error.reason.as_deref(), Some("socket_only"));
}
