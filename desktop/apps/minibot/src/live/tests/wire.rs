use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use minicode_connection::link::{ConnectInfo, ConnectInfoSource, InfoError, InfoFuture};

use super::flows::*;
use super::*;
use crate::support::process_group::ProcessGroup;

const BUILD_WAIT: Duration = Duration::from_secs(900);
const ANSWER_WAIT: Duration = Duration::from_secs(60);
const DISPOSE_WAIT: Duration = Duration::from_secs(30);
const ADMIT: &str = "sessions.admit.before_commit";
const STOP_HELD: &str = "wire.minibot.running";

struct Daemon {
    process: ProcessGroup,
    lines: std::sync::mpsc::Receiver<String>,
    url: String,
}

#[derive(Clone)]
struct Control(Arc<Mutex<Daemon>>);

impl Control {
    fn start() -> Control {
        let mut process = ProcessGroup::spawn(
            std::process::Command::new("node")
                .args(["desktop/scripts/wire-daemon.mts", "--minibot"])
                .current_dir(repository())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::inherit()),
        )
        .expect("start the isolated daemon driver")
        .with_settle(DISPOSE_WAIT);
        let lines = process.lines("wire-daemon ");
        let line = process.line(&lines, BUILD_WAIT).unwrap_or_else(|problem| {
            panic!("no isolated daemon built from backend/: the driver {problem}")
        });
        let url = field(&line, "url=");
        eprintln!("C-NATIVE-WIRE minibot daemon {line}");
        Control(Arc::new(Mutex::new(Daemon {
            process,
            lines,
            url,
        })))
    }

    fn ask(&self, request: &str) -> Result<String, String> {
        let mut daemon = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let daemon = &mut *daemon;
        writeln!(daemon.process.lifeline(), "{request}").map_err(|error| error.to_string())?;
        let answer = daemon
            .process
            .line(&daemon.lines, ANSWER_WAIT)
            .map_err(|problem| format!("{request}: no answer, the driver {problem}"))?;
        match answer.split_once(' ') {
            Some(("ok", value)) => Ok(value.to_owned()),
            _ => Err(format!("{request}: {answer}")),
        }
    }

    fn must(&self, request: &str) -> String {
        self.ask(request).unwrap_or_else(|error| panic!("{error}"))
    }

    fn url(&self) -> String {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .url
            .clone()
    }
}

impl ConnectInfoSource for Control {
    fn connect_info(&self) -> InfoFuture {
        let control = self.clone();
        Box::pin(async move {
            let url = control.url();
            tokio::task::spawn_blocking(move || control.ask("ticket"))
                .await
                .map_err(|error| InfoError::Unavailable(error.to_string()))?
                .map(|ticket| ConnectInfo { url, ticket })
                .map_err(InfoError::Unavailable)
        })
    }
}

#[gpui::test]
#[ignore = "C-NATIVE-WIRE: builds the pinned backend and runs it isolated; run with --run-ignored only"]
fn the_home_session_sends_survives_a_restart_approves_and_stops(cx: &mut TestAppContext) {
    let daemon = Control::start();
    cx.executor().allow_parking();
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let id = MachineId::local();
    let source: Arc<dyn ConnectInfoSource> = Arc::new(daemon.clone());
    let machines = cx.new(|cx| {
        let mut machines = Machines::new(runtime.handle().clone(), options(None));
        machines.connect(id.clone(), source, cx);
        machines
    });
    let live = cx.new(|cx| Live::on_machine(machines, id, cx));
    until(cx, &live, "the open home over hello and welcome", open);

    send(cx, &live, "Say hello");
    until(cx, &live, "the first turn's answer", |live| {
        answered(live, "Hello, world.")
    });

    daemon.must(&format!("arm {ADMIT}"));
    until(cx, &live, "the reconnected home after arming", open);
    send(cx, &live, "Say hello");
    daemon.must(&format!("reached {ADMIT}"));
    daemon.must("stop");
    let command_id = until(cx, &live, "the uncertain send", uncertain);
    daemon.must(&format!("release {ADMIT}"));
    daemon.must("start");
    until(cx, &live, "the reconnected machine", |live| {
        matches!(live.status, Status::Open { .. }).then_some(())
    });
    live.update(cx, |live, cx| live.retry(cx));
    until(
        cx,
        &live,
        "the retried turn's answer in the resumed feed",
        |live| {
            (live.sending.is_none() && user_texts(live, "Say hello") == 2)
                .then(|| answered(live, "Hello, world."))
                .flatten()
        },
    );
    assert_eq!(
        live.read_with(cx, |live, _| user_texts(live, "Say hello")),
        2,
        "uncertain command {command_id} landed more than once"
    );

    send(cx, &live, "List the files");
    approve_and_finish(cx, &live, "Two entries.");

    send(cx, &live, "Say hello");
    until(cx, &live, "the held turn", |live| {
        running(live).then_some(())
    });
    daemon.must(&format!("reached {STOP_HELD}"));
    stop_running_turn(cx, &live);
}
