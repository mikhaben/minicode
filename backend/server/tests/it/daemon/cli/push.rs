use crate::daemon::{assert_exit, stderr, stdout};
use crate::support::daemon::{Daemon, DaemonOptions};
use crate::transport::auth::{device_raw, pair_for, token_ticket};
use minicode_protocol::AppId;
use serde_json::json;

const TOKEN: &str = "ExponentPushToken[cli-phone]";
const BOT_TOKEN: &str = "ExponentPushToken[cli-bot-phone]";

async fn registered(daemon: &Daemon, key: &str, app: AppId, token: &str) -> String {
    let paired = pair_for(daemon, key, app.as_str()).await;
    let ticket = token_ticket(daemon.endpoint().port, &paired.device_token).await;
    let mut raw = device_raw(daemon.endpoint().port, &ticket.ticket, None).await;
    raw.hello(key).await;
    let params = json!({ "token": token });
    raw.send(&crate::transport::req(1, "push.register", params, None))
        .await;
    raw.res(1).await.0.unwrap();
    paired.device_id
}

#[test]
fn the_switch_survives_a_restart_with_no_client_attached() {
    let mut daemon = Daemon::start(DaemonOptions::default());
    let status = |daemon: &Daemon| {
        let output = daemon.cli(&["push", "status"]);
        assert_exit(&output, 0);
        stdout(&output)
    };
    assert_eq!(
        status(&daemon),
        "phone alerts: on\nno phones registered\n",
        "the default"
    );
    assert_exit(&daemon.cli(&["push", "off"]), 0);
    assert_eq!(status(&daemon), "phone alerts: off\nno phones registered\n");
    daemon.stop();
    daemon.restart();
    assert_eq!(status(&daemon), "phone alerts: off\nno phones registered\n");
    assert_exit(&daemon.cli(&["push", "on"]), 0);
    assert_eq!(status(&daemon), "phone alerts: on\nno phones registered\n");
}

#[tokio::test]
async fn status_lists_every_apps_phones_and_no_token() {
    let daemon = Daemon::start(DaemonOptions::default());
    let phone = registered(&daemon, "cli-phone-key-0123456789", AppId::MINICODE, TOKEN).await;
    let bot = AppId::new("minibot");
    registered(&daemon, "cli-bot-key-0123456789ab", bot, BOT_TOKEN).await;
    rusqlite::Connection::open(daemon.data("db/host.db"))
        .unwrap()
        .execute(
            "UPDATE push_tokens SET last_error = 'InvalidCredentials' WHERE device_id = ?1",
            [&phone],
        )
        .unwrap();
    let output = daemon.cli(&["push", "status"]);
    assert_exit(&output, 0);
    let text = stdout(&output);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "phone alerts: on", "{text}");
    assert_eq!(lines.len(), 3, "{text}");
    let line = lines
        .iter()
        .find(|line| line.contains("last error: InvalidCredentials"))
        .unwrap_or_else(|| panic!("no last error: {text}"));
    assert!(line.starts_with("phone  minicode  registered "), "{text}");
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("phone  minibot  registered ")),
        "{text}"
    );
    assert!(!text.contains("PushToken"), "{text}");
}

#[test]
fn a_stopped_daemon_is_named_and_usage_exits_2() {
    let daemon = Daemon::new(DaemonOptions::default());
    let output = daemon.cli(&["push", "status"]);
    assert_exit(&output, 1);
    assert!(
        stderr(&output).contains("cannot connect"),
        "{}",
        stderr(&output)
    );
    for args in [vec!["push"], vec!["push", "maybe"]] {
        assert_exit(&daemon.cli(&args), 2);
    }
}
