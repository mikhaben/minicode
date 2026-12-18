use std::net::{Ipv4Addr, TcpListener};

use minicode_platform::fs::ensure_private_dir;
use serde_json::{Value, json};

use super::{assert_exit, json_line, read_json, stderr, stdout};
use crate::support::daemon::{DAEMON_WAIT, Daemon, DaemonOptions, wait_for_file};
use crate::support::{alive, gone_within};

fn pid_of(line: &Value) -> u32 {
    u32::try_from(line["pid"].as_u64().expect("a pid")).unwrap()
}

fn failures(daemon: &Daemon) -> u64 {
    read_json(&daemon.data("server/starts.json"))["failures"]
        .as_u64()
        .unwrap()
}

#[test]
fn start_names_the_socket_path_limit() {
    let daemon = Daemon::new(DaemonOptions::default());
    let limit = if cfg!(target_os = "macos") { 104 } else { 108 };
    let root = daemon.sandbox().root();
    let socket_tail = "/server/host.sock".len();
    let name = "d".repeat(limit - root.as_os_str().len() - 1 - socket_tail);
    let data = root.join(name);
    let started = daemon
        .command()
        .args(["start", "--namespace", "dev", "--data-dir"])
        .arg(&data)
        .args(["--port", "0"])
        .output()
        .unwrap();
    assert_exit(&started, 1);
    let expected = format!("socket_path_bytes={limit}, asked for {}", limit + 1);
    assert!(stderr(&started).contains(&expected), "{}", stderr(&started));
}

#[test]
fn a_detached_daemon_outlives_its_starter_and_a_second_serve_exits_78() {
    let daemon = Daemon::new(DaemonOptions::default());
    let started = daemon.cli(&["start"]);
    assert_exit(&started, 0);
    let line = json_line(&started);
    assert_eq!(line["running"], true);
    let pid = pid_of(&line);
    assert!(alive(pid), "the daemon died with its starter");
    assert_eq!(daemon.endpoint().pid, pid);

    let second = daemon.cli(&["serve"]);
    assert_exit(&second, 78);
    let refusal = format!("already running (pid {pid})");
    assert!(stderr(&second).contains(&refusal), "{}", stderr(&second));
    assert!(stderr(&second).contains("lock_held"), "{}", stderr(&second));
    assert!(!daemon.data("server/fault.json").exists());

    let status = json_line(&daemon.cli(&["status"]));
    assert_eq!(
        (status["running"].clone(), pid_of(&status)),
        (json!(true), pid)
    );
    assert_eq!(status.get("fault"), None);

    let stopped = daemon.cli(&["stop"]);
    assert_exit(&stopped, 0);
    assert_eq!(stdout(&stopped), "stopped\n");
    assert!(
        gone_within(pid, DAEMON_WAIT),
        "the daemon still runs after stop"
    );
    assert_eq!(json_line(&daemon.cli(&["status"]))["running"], false);
}

#[test]
fn status_and_stop_round_trip() {
    let mut daemon = Daemon::new(DaemonOptions::default());
    let idle = daemon.cli(&["status"]);
    assert_exit(&idle, 0);
    assert_eq!(
        json_line(&idle),
        json!({ "running": false, "namespace": "dev" })
    );
    let nothing = daemon.cli(&["stop"]);
    assert_exit(&nothing, 0);
    assert_eq!(stdout(&nothing), "stopped\n");

    daemon.launch();
    let record = daemon.endpoint();
    let status = json_line(&daemon.cli(&["status"]));
    assert_eq!(
        status,
        json!({
            "running": true,
            "pid": daemon.pid(),
            "bootId": record.boot_id,
            "namespace": "dev",
            "socket": daemon.data("server/host.sock"),
            "port": record.port,
            "protocol": minicode_protocol::PROTOCOL_GENERATION,
            "build": "dev",
        })
    );

    let stopped = daemon.cli(&["stop"]);
    assert_exit(&stopped, 0);
    assert!(daemon.wait_exited().success());
    assert!(!daemon.data("server/endpoint.json").exists());
    assert!(!daemon.data("server/host.sock").exists());
    assert_eq!(json_line(&daemon.cli(&["status"]))["running"], false);
}

#[test]
fn start_never_takes_a_half_written_endpoint() {
    let daemon = Daemon::new(DaemonOptions::default());
    ensure_private_dir(&daemon.data("server")).unwrap();
    std::fs::write(
        daemon.data("server/endpoint.json"),
        br#"{"pid": 1, "bootId": "#,
    )
    .unwrap();

    let started = daemon.cli(&["start"]);
    assert_exit(&started, 0);
    let pid = pid_of(&json_line(&started));
    assert_eq!(daemon.endpoint().pid, pid);
    assert_exit(&daemon.cli(&["stop"]), 0);
    assert!(gone_within(pid, DAEMON_WAIT));
}

#[tokio::test]
async fn endpoint_json_appears_only_once_both_listeners_accept() {
    let mut daemon = Daemon::start(DaemonOptions {
        env: vec![(
            "MINICODE_TEST_PAUSE".to_owned(),
            "serve.endpoint_written".to_owned(),
        )],
    });
    let pause = daemon.sandbox().root().join("pause");
    wait_for_file(&pause.join("serve.endpoint_written.reached"));

    let socket = daemon.connect().await;
    assert!(
        socket
            .welcome()
            .methods
            .iter()
            .any(|method| method == "backend.stop")
    );
    let webview = daemon.connect_webview("tauri://localhost").await.unwrap();
    assert_eq!(webview.welcome().boot_id, daemon.endpoint().boot_id);
    drop((socket, webview));

    std::fs::write(pause.join("serve.endpoint_written.release"), b"").unwrap();
    daemon.stop();
}

#[test]
fn schema_change_exits_78_and_status_shows_it() {
    let mut daemon = Daemon::start(DaemonOptions::default());
    daemon.stop();
    let db = daemon.data("db/host.db");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute("DROP TABLE _migrations", [])
        .unwrap();

    let refused = daemon.cli(&["serve"]);
    assert_exit(&refused, 78);
    assert!(
        stderr(&refused).contains(&format!("delete {} to reset", db.display())),
        "{}",
        stderr(&refused)
    );
    let fault = read_json(&daemon.data("server/fault.json"));
    assert_eq!(fault["reason"], "schema_changed");
    assert!(
        fault["message"]
            .as_str()
            .unwrap()
            .contains(&format!("delete {} to reset", db.display()))
    );
    let status = json_line(&daemon.cli(&["status"]));
    assert_eq!(status["running"], false);
    assert_eq!(status["fault"]["reason"], "schema_changed");
    let backups = daemon.data("db/backups");
    assert!(
        !backups.exists() || std::fs::read_dir(&backups).unwrap().next().is_none(),
        "a refused boot backed up the database"
    );

    for file in ["db/host.db", "db/host.db-wal", "db/host.db-shm"] {
        let _ = std::fs::remove_file(daemon.data(file));
    }
    daemon.launch();
    assert!(!daemon.data("server/fault.json").exists());
    assert_eq!(json_line(&daemon.cli(&["status"])).get("fault"), None);
    daemon.stop();
}

#[test]
fn newer_database_exits_78_preserves_its_ledger_and_status_shows_it() {
    let mut daemon = Daemon::start(DaemonOptions::default());
    daemon.stop();
    let db = daemon.data("db/host.db");
    let known = minicode_host::module_schemas()
        .into_iter()
        .find(|module| module.id == "sessions")
        .unwrap()
        .migrations
        .len() as u32;
    let newer = known + 1;
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute(
            "INSERT INTO _migrations (module, version, name, sha256) VALUES ('sessions', ?1, 'future', 'future-hash')",
            [newer],
        )
        .unwrap();
    let before = std::fs::read(&db).unwrap();

    let refused = daemon.cli(&["serve"]);
    assert_exit(&refused, 78);
    let versions = format!("sessions version {newer}, this build knows {known}");
    assert!(stderr(&refused).contains(&versions), "{}", stderr(&refused));
    let fault = read_json(&daemon.data("server/fault.json"));
    assert_eq!(fault["reason"], "schema_newer");
    assert!(fault["message"].as_str().unwrap().contains(&versions));
    let status = json_line(&daemon.cli(&["status"]));
    assert_eq!(status["running"], false);
    assert_eq!(status["fault"]["reason"], "schema_newer");
    assert!(
        status["fault"]["message"]
            .as_str()
            .unwrap()
            .contains(&versions)
    );
    let backups = daemon.data("db/backups");
    assert!(
        !backups.exists() || std::fs::read_dir(&backups).unwrap().next().is_none(),
        "a newer-database refusal wrote a backup"
    );
    let row: (u32, String, String) = rusqlite::Connection::open(&db)
        .unwrap()
        .query_row(
            "SELECT version, name, sha256 FROM _migrations WHERE module = 'sessions' AND version = ?1",
            [newer],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(row, (newer, "future".to_owned(), "future-hash".to_owned()));
    assert_eq!(std::fs::read(&db).unwrap(), before);
}

#[test]
fn held_port_exits_78_before_opening_the_store() {
    let daemon = Daemon::new(DaemonOptions::default());
    let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = held.local_addr().unwrap().port().to_string();
    let output = daemon
        .command()
        .args(["serve", "--namespace", "dev", "--port", &port, "--data-dir"])
        .arg(daemon.data_dir())
        .output()
        .unwrap();
    assert_exit(&output, 78);
    assert!(
        stderr(&output).contains(&format!("port {port}")),
        "{}",
        stderr(&output)
    );
    let fault = read_json(&daemon.data("server/fault.json"));
    assert_eq!(fault["reason"], "port_in_use");
    assert!(fault["message"].as_str().unwrap().contains(&port));
    assert!(
        !daemon.data("db/host.db").exists(),
        "the store opened before the port check"
    );
}

#[test]
fn five_faulting_boots_then_the_cap_until_start_resets_it() {
    let daemon = Daemon::new(DaemonOptions::default());
    let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = held.local_addr().unwrap().port().to_string();
    for _ in 0..5 {
        let refused = daemon
            .command()
            .args(["serve", "--namespace", "dev", "--port", &port, "--data-dir"])
            .arg(daemon.data_dir())
            .output()
            .unwrap();
        assert_exit(&refused, 78);
        assert_eq!(
            read_json(&daemon.data("server/fault.json"))["reason"],
            "port_in_use"
        );
    }
    assert_eq!(failures(&daemon), 5);
    drop(held);

    let capped = daemon.cli(&["serve"]);
    assert_exit(&capped, 0);
    let fault = read_json(&daemon.data("server/fault.json"));
    assert_eq!(fault["reason"], "restart_cap");
    let message = fault["message"].as_str().unwrap();
    assert!(message.contains("last reason: port_in_use"), "{message}");
    assert!(stderr(&capped).contains(message), "{}", stderr(&capped));
    assert!(
        !daemon.data("db/host.db").exists(),
        "the capped boot opened the store"
    );
    assert_eq!(failures(&daemon), 5);

    let started = daemon.cli(&["start"]);
    assert_exit(&started, 0);
    assert_eq!(
        failures(&daemon),
        1,
        "start resets the count, its serve counts itself"
    );
    assert_eq!(json_line(&daemon.cli(&["status"])).get("fault"), None);
    assert_exit(&daemon.cli(&["stop"]), 0);
    assert_eq!(
        failures(&daemon),
        0,
        "a clean stop after serving resets the count"
    );
}

#[test]
fn a_kill_shortly_after_serving_still_counts() {
    let mut daemon = Daemon::start(DaemonOptions::default());
    daemon.kill9();
    assert_eq!(failures(&daemon), 1);
    daemon.restart();
    daemon.kill9();
    assert_eq!(failures(&daemon), 2);
    daemon.restart();
    daemon.stop();
    assert_eq!(failures(&daemon), 0);
}
