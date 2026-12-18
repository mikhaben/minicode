mod support;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use minicode_connection::link::{
    CommandError, ConnectInfo, ConnectInfoSource, InfoError, InfoFuture, Link, LinkSubscription,
    MachineStatus,
};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::PROTOCOL_GENERATION;
use minicode_connection::minicode_protocol::sessions::{
    CommandReceipt, HostProject, ProjectsAdd, ProjectsOpenParams, SessionCreateParams,
    SessionUpdateParams, SessionsCreate, SessionsListEvent, SessionsListParams,
    SessionsListSnapshot, SessionsListTopic, SessionsUpdate,
};
use serde_json::json;
use support::flow::{WAIT, observed, until_open, until_sent};
use support::options;
use support::process_group::ProcessGroup;
use support::proxy::Proxy;
use tokio::runtime::Handle;
use tokio::time::timeout;

const BUILD_AND_START_WAIT: Duration = Duration::from_secs(900);
const DRIVER_WAIT: Duration = Duration::from_secs(30);
const PREFIX: &str = "wire-daemon ";

struct Driver {
    process: ProcessGroup,
    lines: Receiver<String>,
}

impl Driver {
    fn start() -> (Driver, u16, PathBuf) {
        let frontend = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/wire-daemon.mts");
        let mut process = ProcessGroup::spawn(
            Command::new("node")
                .arg(&script)
                .current_dir(&frontend)
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit()),
        )
        .expect("start the isolated daemon driver")
        .with_settle(DRIVER_WAIT);
        let lines = process.lines(PREFIX);
        let mut driver = Driver { process, lines };
        let ready = driver.line(BUILD_AND_START_WAIT, "ready");
        let mut port = None;
        let mut project = None;
        for field in ready.split(' ').skip(1) {
            if let Some(value) = field.strip_prefix("port=") {
                port = value.parse().ok();
            } else if let Some(value) = field.strip_prefix("project=") {
                project = Some(PathBuf::from(value));
            }
        }
        (
            driver,
            port.expect("the driver names the daemon's port"),
            project.expect("the driver names a project folder"),
        )
    }

    fn line(&mut self, wait: Duration, expect: &str) -> String {
        match self.process.line(&self.lines, wait) {
            Ok(line) if line.starts_with(expect) => line,
            Ok(line) => panic!("the daemon driver answered `{line}`, expected `{expect}…`"),
            Err(problem) => panic!("the daemon driver {problem}, expected `{expect}…`"),
        }
    }

    fn ask(&mut self, command: &str) -> Result<String, String> {
        writeln!(self.process.lifeline(), "{command}").map_err(|error| error.to_string())?;
        match self.process.line(&self.lines, DRIVER_WAIT) {
            Ok(line) => match line.split_once(' ') {
                Some(("ok", value)) => Ok(value.to_owned()),
                _ => Err(line),
            },
            Err(problem) => Err(format!(
                "the daemon driver did not answer {command}: it {problem}"
            )),
        }
    }

    fn run(&mut self, command: &str, expect: &str) {
        let answer = self
            .ask(command)
            .unwrap_or_else(|error| panic!("{command}: {error}"));
        assert!(answer.starts_with(expect), "{command}: {answer}");
    }
}

struct Minted {
    driver: Arc<Mutex<Driver>>,
    url: String,
}

impl ConnectInfoSource for Minted {
    fn connect_info(&self) -> InfoFuture {
        let (driver, url) = (self.driver.clone(), self.url.clone());
        Box::pin(async move {
            let answer =
                tokio::task::spawn_blocking(move || driver.lock().expect("driver").ask("ticket"))
                    .await
                    .map_err(|error| InfoError::Unavailable(error.to_string()))?;
            match answer {
                Ok(ticket) => Ok(ConnectInfo { url, ticket }),
                Err(error) => Err(InfoError::Unavailable(error)),
            }
        })
    }
}

async fn next(subscription: &mut LinkSubscription<SessionsListTopic>) -> Step<SessionsListTopic> {
    timeout(WAIT, subscription.next())
        .await
        .expect("a step arrives")
        .expect("the subscription goes on")
        .expect("the step decodes")
}

fn rename(project_id: &str, session_id: &str, title: &str) -> SessionUpdateParams {
    serde_json::from_value(
        json!({ "projectId": project_id, "sessionId": session_id, "title": title }),
    )
    .expect("update params")
}

fn upserted_title(step: Step<SessionsListTopic>, session_id: &str) -> String {
    match step {
        Step::Event {
            data: SessionsListEvent::Upsert { session },
            ..
        } if session.id == session_id => session.title,
        other => panic!("expected an upsert event for {session_id}, got {other:?}"),
    }
}

async fn request<T>(answer: impl Future<Output = Result<T, CommandError>>, what: &str) -> T {
    timeout(WAIT, answer)
        .await
        .unwrap_or_else(|_| panic!("{what} answers within {WAIT:?}"))
        .unwrap_or_else(|error| panic!("{what}: {error}"))
}

mod connection {
    mod wire {
        use super::super::*;

        #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
        #[ignore = "C-NATIVE-WIRE: builds backend/ and runs an isolated daemon"]
        #[allow(
            clippy::print_stdout,
            reason = "the wire check prints one line per case it proved"
        )]
        async fn machines_against_an_isolated_daemon() {
            let (driver, port, folder) = tokio::task::spawn_blocking(Driver::start)
                .await
                .expect("driver start");
            let driver = Arc::new(Mutex::new(driver));
            let proxy = Proxy::start(port).await;
            let (options, sent) = observed(options());
            let source = Minted {
                driver: driver.clone(),
                url: proxy.url(),
            };
            let link = Link::spawn(&Handle::current(), Arc::new(source), options);

            until_open(&link).await;
            match link.status() {
                MachineStatus::Open { welcome } => {
                    assert_eq!(welcome.protocol, PROTOCOL_GENERATION)
                }
                other => panic!("expected an open link, got {other:?}"),
            }
            println!("1. hello/welcome at protocol {PROTOCOL_GENERATION}");

            let project: HostProject = request(
                link.request::<ProjectsAdd>(ProjectsOpenParams {
                    cwd: folder.display().to_string(),
                    app: None,
                }),
                "projects.add",
            )
            .await;
            let created: CommandReceipt = request(
                link.request::<SessionsCreate>(
                    serde_json::from_value::<SessionCreateParams>(json!({
                        "projectId": project.id, "harness": "claude",
                        "model": "claude:sonnet-5", "runtimeMode": "supervised",
                    }))
                    .expect("create params"),
                ),
                "sessions.create",
            )
            .await;
            let session = created.session_id;
            let mut list = link
                .subscribe::<SessionsListTopic>(SessionsListParams {
                    project_id: project.id.clone(),
                    accept_unchanged: None,
                    filter: None,
                    app: None,
                    known: None,
                })
                .expect("subscribe");
            match next(&mut list).await {
                Step::Snapshot {
                    data: SessionsListSnapshot::List(rows),
                    ..
                } => assert!(rows.iter().any(|row| row.id == session), "{rows:?}"),
                other => panic!("expected a sessions.list snapshot first, got {other:?}"),
            }
            request(
                link.request::<SessionsUpdate>(rename(&project.id, &session, "Before the drop")),
                "rename",
            )
            .await;
            assert_eq!(
                upserted_title(next(&mut list).await, &session),
                "Before the drop"
            );
            println!("2. sessions.list: a typed snapshot, then a typed event");

            proxy.sever().await;
            until_open(&link).await;
            assert!(
                matches!(next(&mut list).await, Step::Snapshot { .. }),
                "a resubscription answers with a snapshot"
            );
            request(
                link.request::<SessionsUpdate>(rename(&project.id, &session, "After the drop")),
                "rename",
            )
            .await;
            assert_eq!(
                upserted_title(next(&mut list).await, &session),
                "After the drop",
                "the event before the drop came again, or this one was lost"
            );
            println!(
                "3. reconnect resubscribed from the cursor without replaying or dropping events"
            );

            proxy.hold_answers(true);
            let sending = tokio::spawn({
                let (link, project, session) = (link.clone(), project.id.clone(), session.clone());
                async move {
                    link.request::<SessionsUpdate>(rename(&project, &session, "Across a restart"))
                        .await
                }
            });
            until_sent(&sent, "\"commandId\"").await;
            let stopping = driver.clone();
            tokio::task::spawn_blocking(move || {
                stopping.lock().expect("driver").run("stop", "stopped")
            })
            .await
            .expect("stop");
            proxy.hold_answers(false);
            let command_id = match timeout(WAIT, sending)
                .await
                .expect("the command settles")
                .expect("joined")
            {
                Err(CommandError::Uncertain { command_id }) => command_id,
                other => panic!("expected an uncertain command across the restart, got {other:?}"),
            };
            let starting = driver.clone();
            tokio::task::spawn_blocking(move || starting.lock().expect("driver").run("start", ""))
                .await
                .expect("start");
            until_open(&link).await;
            let retried = request(link.retry::<SessionsUpdate>(&command_id), "retry").await;
            assert_eq!(retried.session.title, "Across a restart");
            assert!(link.uncertain().is_empty());
            println!(
                "4. a command in flight across a forced restart was uncertain and retried once"
            );

            link.close();
        }
    }
}
