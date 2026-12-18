#![cfg(target_os = "linux")]

use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use futures::channel::mpsc as feed;
use gpui::{App, AppContext, Task, TestAppContext};
use minicode_connection::minicode_protocol::Namespace;
use minicode_connection::minicode_protocol::notifications::{Notification, NotificationKind};
use minicode_native::notifications::host::{BANNER_TITLE, MinicodePresentation, notifier};
use minicode_notifications::AlertToggles;
use minicode_notifications::machines::{MachineNotifications, MachinePort, NotifyState, Rows};

const ENV: &str = "local";
const TITLE: &str = "synthetic-session";
const BODY: &str = "Finished the synthetic turn";
const DEADLINE: Duration = Duration::from_secs(60);

#[derive(Default)]
struct OneRow {
    claimed: RefCell<bool>,
}

fn finished() -> Notification {
    Notification {
        id: "synthetic-finished".into(),
        kind: NotificationKind::Finished,
        session_id: Some("synthetic-session-id".into()),
        project_id: None,
        category: None,
        title: TITLE.into(),
        body: Some(BODY.into()),
        created_at: 1,
        acknowledged_at: None,
        opened_at: None,
        open_consumed_at: None,
    }
}

impl MachinePort for OneRow {
    fn namespace(&self, _: &str, _: &App) -> Option<Namespace> {
        Some(Namespace::Dev)
    }

    fn claim(&self, _: &str, ids: Vec<String>, _: &App) -> Task<Result<Vec<Notification>, String>> {
        let won = ids.contains(&finished().id) && !self.claimed.replace(true);
        Task::ready(Ok(won.then(finished).into_iter().collect()))
    }

    fn consume_open(
        &self,
        _: &str,
        _: Vec<String>,
        _: &App,
    ) -> Task<Result<Vec<Notification>, String>> {
        Task::ready(Ok(Vec::new()))
    }

    fn open(&self, _: &str, _: String, _: &App) -> Task<Result<(), String>> {
        Task::ready(Ok(()))
    }

    fn focus(&self, _: &str, _: &App) {}

    fn rows(&self, _: &str, _: &App) -> Option<Rows> {
        let (sender, receiver) = feed::unbounded();
        let _ = sender.unbounded_send(vec![finished()]);
        Some(Box::pin(receiver))
    }
}

struct Monitor {
    child: Child,
    lines: mpsc::Receiver<String>,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn monitor() -> Monitor {
    let mut child = Command::new("dbus-monitor")
        .args([
            "--session",
            "type='method_call',interface='org.freedesktop.Notifications',member='Notify'",
        ])
        .stdout(Stdio::piped())
        .spawn()
        .expect("dbus-monitor starts");
    let stdout = child.stdout.take().expect("dbus-monitor's output");
    let (send, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    let monitor = Monitor { child, lines };
    let ready = monitor
        .lines
        .recv_timeout(DEADLINE)
        .expect("dbus-monitor reports its NameAcquired signal before the deadline");
    assert!(
        ready.contains("NameAcquired"),
        "dbus-monitor's first line: {ready}"
    );
    monitor
}

fn notify_call(monitor: &Monitor) -> Vec<String> {
    let start = Instant::now();
    let mut call = Vec::new();
    while let Some(left) = DEADLINE.checked_sub(start.elapsed()) {
        match monitor.lines.recv_timeout(left) {
            Ok(line) if line.contains("member=Notify") => call = vec![line],
            Ok(line) if !call.is_empty() => {
                call.push(line);
                if call.iter().any(|line| line.contains(BODY)) {
                    return call;
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    panic!(
        "no org.freedesktop.Notifications.Notify call carrying {BODY:?} within {} s; last call seen: {call:?}",
        DEADLINE.as_secs()
    )
}

#[gpui::test]
#[ignore = "desktop/scripts/docker/linux-runtime.sh runs it with a notification server on a private session bus"]
fn a_finished_turn_reaches_the_session_bus_notification_server(cx: &mut TestAppContext) {
    let bus = std::env::var("DBUS_SESSION_BUS_ADDRESS").ok();
    let check = std::env::var("MINICODE_RUNTIME_CHECK_BUS").ok();
    assert!(
        bus.is_some() && bus == check,
        "refusing to post a desktop notification: DBUS_SESSION_BUS_ADDRESS is {bus:?}, and only linux-runtime.sh's private bus, named by MINICODE_RUNTIME_CHECK_BUS ({check:?}), may be used"
    );
    let monitor = monitor();
    let notifications = cx.new(|cx| {
        let (notifier, clicks) = notifier();
        let presentation = Rc::new(MinicodePresentation::new(Rc::default(), None));
        MachineNotifications::new(
            Rc::new(OneRow::default()),
            notifier,
            presentation,
            Some(ENV.into()),
            clicks,
            cx,
        )
    });
    notifications.update(cx, |notifications, cx| {
        notifications.set_state(
            NotifyState {
                enabled: true,
                alerts: AlertToggles::ALL,
                focused: false,
                on_screen: Vec::new(),
            },
            cx,
        );
        notifications.sync(&[ENV.into()], cx);
    });
    cx.run_until_parked();
    let call = notify_call(&monitor);
    let strings: Vec<&str> = call
        .iter()
        .filter_map(|line| line.trim().strip_prefix("string \""))
        .filter_map(|value| value.strip_suffix('"'))
        .collect();
    let summary = format!("{BANNER_TITLE}: {TITLE}");
    assert_eq!(
        (strings.first(), strings.get(2), strings.get(3)),
        (Some(&BANNER_TITLE), Some(&summary.as_str()), Some(&BODY)),
        "Notify's app name, summary and body: {call:#?}"
    );
}
