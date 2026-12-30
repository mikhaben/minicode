use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Receiver;

use minicode_connection::link::{ConnectInfo, InfoError, InfoFuture};
use minicode_connection::minicode_protocol::sessions::{
    ProjectsAdd, ProjectsOpenParams, SessionCreateParams, SessionsCreate,
};
use serde_json::json;

use super::*;
use crate::support::process_group::ProcessGroup;
use crate::support::proxy::Proxy;

const BUILD_AND_START_WAIT: Duration = Duration::from_secs(900);
const DRIVER_WAIT: Duration = Duration::from_secs(30);
const PREFIX: &str = "wire-daemon ";
const SCENARIOS: [&str; 5] = ["turn", "approval", "paused", "turn", "turn"];
const PAUSE: &str = "wire.append.first";

struct Ready {
    port: u16,
    project: PathBuf,
}

struct Driver {
    process: ProcessGroup,
    lines: Receiver<String>,
}

fn frontend() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

impl Driver {
    fn start() -> (Driver, Ready) {
        Self::start_with(&[])
    }

    fn start_with(args: &[&str]) -> (Driver, Ready) {
        let mut process = ProcessGroup::spawn(
            Command::new("node")
                .arg(frontend().join("desktop/scripts/wire-daemon.mts"))
                .args(args)
                .current_dir(frontend())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit()),
        )
        .expect("start the isolated daemon driver")
        .with_settle(DRIVER_WAIT);
        let lines = process.lines(PREFIX);
        let mut driver = Driver { process, lines };
        let ready = driver.line(BUILD_AND_START_WAIT, "ready");
        let field = |name: &str| {
            ready
                .split(' ')
                .find_map(|field| field.strip_prefix(name))
                .unwrap_or_else(|| panic!("the driver's ready line names no {name} ({ready})"))
                .to_owned()
        };
        let ready = Ready {
            port: field("port=").parse().expect("the daemon's port"),
            project: PathBuf::from(field("project=")),
        };
        (driver, ready)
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
}

fn ask(driver: &Mutex<Driver>, command: &str) -> String {
    driver
        .lock()
        .expect("driver")
        .ask(command)
        .unwrap_or_else(|problem| panic!("{command}: {problem}"))
}

struct Minted {
    url: String,
    driver: Arc<Mutex<Driver>>,
}

impl ConnectInfoSource for Minted {
    fn connect_info(&self) -> InfoFuture {
        let (url, driver) = (self.url.clone(), self.driver.clone());
        Box::pin(async move {
            let ticket =
                tokio::task::spawn_blocking(move || driver.lock().expect("driver").ask("ticket"))
                    .await
                    .map_err(|error| InfoError::Unavailable(format!("minting a ticket: {error}")))?
                    .map_err(InfoError::Unavailable)?;
            Ok(ConnectInfo { url, ticket })
        })
    }
}

fn paused_after_first_delta(turn: &str) -> String {
    let mut paused = false;
    let mut lines = Vec::new();
    for line in turn.lines() {
        lines.push(line.to_owned());
        if !paused && line.contains("\"text_delta\"") {
            lines.push(json!({ "pause": PAUSE }).to_string());
            paused = true;
        }
    }
    assert!(paused, "turn.jsonl has no text delta to pause after");
    lines.join("\n") + "\n"
}

fn write_scenarios(ready: &Ready) {
    let source = frontend().join("backend/server/tests/scenarios/flow");
    let read = |name: &str| {
        std::fs::read_to_string(source.join(format!("{name}.jsonl")))
            .unwrap_or_else(|error| panic!("read the {name} scenario: {error}"))
    };
    let turn = read("turn");
    let paused = paused_after_first_delta(&turn);
    let approval = read("approval");
    let folder = ready
        .project
        .parent()
        .expect("the daemon's test root")
        .join("fake/claude/scenario");
    for (index, name) in SCENARIOS.iter().enumerate() {
        let text = match *name {
            "approval" => &approval,
            "paused" => &paused,
            _ => &turn,
        };
        std::fs::write(folder.join(format!("{}.jsonl", index + 1)), text)
            .expect("write a fake Claude scenario");
    }
}

fn create_session(flow: &mut Flow, project_id: &str) -> String {
    let params = serde_json::from_value::<SessionCreateParams>(json!({
        "projectId": project_id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised",
    }))
    .expect("create params");
    flow.call::<SessionsCreate>(params).session_id
}

#[gpui::test]
#[ignore = "C-NATIVE-WIRE: needs node and an isolated daemon built from backend/"]
fn an_edited_file_saves_to_the_isolated_daemons_disk_and_git_sees_it(cx: &mut TestAppContext) {
    use minicode_connection::minicode_protocol::git::{GitFileDiffMethod, GitFileDiffParams};
    use minicode_editor::{EditKind, Selection};
    use minicode_files::saver::SaveStatus;
    let (driver, ready) = Driver::start_with(&["--git-project"]);
    let driver = Arc::new(Mutex::new(driver));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let proxy = runtime.block_on(Proxy::start(ready.port));
    let source = Arc::new(Minted {
        url: proxy.url(),
        driver: driver.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let root = ready.project.display().to_string();
    let project = flow.call::<ProjectsAdd>(ProjectsOpenParams {
        cwd: root.clone(),
        app: None,
    });
    let session = create_session(&mut flow, &project.id);
    flow.open(&session);
    let path = format!("{root}/src/hello.ts");
    let opened = path.clone();
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.tree_event(
            &minicode_files::tree::TreeEvent::Open {
                path: opened,
                pin: true,
            },
            window,
            cx,
        )
    });
    let (editor, saver) = flow.until("the editor opens hello.ts", |workspace, cx| {
        let file = workspace.decks.active_file()?;
        let (pane, _) = workspace.editors.get(&file.id)?;
        let pane = pane.read(cx);
        Some((pane.editor()?.clone(), pane.saver()?.clone()))
    });
    editor.update(flow.cx, |editor, cx| {
        editor.update_model(cx, |model| {
            let end = model.len();
            let line = "export const edited = 2;\n";
            model.edit(
                vec![(end..end, line.to_owned())],
                Selection::new(end + line.len(), end + line.len()),
                EditKind::Input,
            )
        })
    });
    saver.update(flow.cx, |saver, cx| saver.save(false, cx));
    let status = flow.until("the save settles", |_, cx| {
        let status = saver.read(cx).status().clone();
        (status != SaveStatus::Saving).then_some(status)
    });
    assert_eq!(status, SaveStatus::Saved);
    let written = editor.read_with(flow.cx, |editor, _| editor.model().text_for_disk());
    let hex = ask(&driver, "file src/hello.ts");
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex"))
        .collect::<Vec<_>>();
    assert_eq!(String::from_utf8(bytes).expect("utf-8"), written);
    assert!(written.contains("edited = 2"), "{written}");
    let diff = flow.call::<GitFileDiffMethod>(GitFileDiffParams {
        cwd: root,
        relative: "src/hello.ts".into(),
        staged: false,
    });
    assert_eq!(
        (diff.original.as_str(), diff.current.as_str()),
        ("export const hello = 1;\n", written.as_str())
    );
}

#[gpui::test]
#[ignore = "C-NATIVE-WIRE: needs node and an isolated daemon built from backend/"]
fn a_dock_terminal_echoes_ok_from_an_isolated_daemons_shell(cx: &mut TestAppContext) {
    let (driver, ready) = Driver::start();
    let driver = Arc::new(Mutex::new(driver));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let proxy = runtime.block_on(Proxy::start(ready.port));
    let source = Arc::new(Minted {
        url: proxy.url(),
        driver: driver.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let project = flow.call::<ProjectsAdd>(ProjectsOpenParams {
        cwd: ready.project.display().to_string(),
        app: None,
    });
    let session = create_session(&mut flow, &project.id);
    flow.open(&session);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        workspace.open_terminal(None, window, cx)
    });
    let pane = flow.until("the dock starts a shell", |workspace, cx| {
        let terminals = workspace.terminals().read(cx);
        let dock = terminals.dock()?;
        let pane = terminals.pane(&dock.pane.active_file_id)?;
        pane.read(cx).binding().map(|_| pane.clone())
    });
    pane.update(flow.cx, |pane, cx| pane.write(b"echo ok\n", cx));
    flow.until("the shell answers ok", |workspace, cx| {
        dock_text(workspace, cx)?
            .lines()
            .any(|line| line.trim_end() == "ok")
            .then_some(())
    });
}

#[gpui::test]
#[ignore = "C-NATIVE-WIRE: needs node and an isolated daemon built from backend/"]
fn the_first_flow_runs_against_an_isolated_daemon_and_survives_its_restart(
    cx: &mut TestAppContext,
) {
    let (driver, ready) = Driver::start();
    write_scenarios(&ready);
    let driver = Arc::new(Mutex::new(driver));
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let proxy = runtime.block_on(Proxy::start(ready.port));
    let source = Arc::new(Minted {
        url: proxy.url(),
        driver: driver.clone(),
    });
    let mut flow = start(cx, runtime.handle().clone(), source);
    let project = flow.call::<ProjectsAdd>(ProjectsOpenParams {
        cwd: ready.project.display().to_string(),
        app: None,
    });
    let turn = create_session(&mut flow, &project.id);
    let approval_session = create_session(&mut flow, &project.id);
    let stop = create_session(&mut flow, &project.id);
    let uncertain = create_session(&mut flow, &project.id);

    flow.open(&turn);
    flow.send("Say hello");
    flow.until("the streamed turn settles", |workspace, cx| {
        let value = live_value(workspace, cx)?;
        (value.status == SessionStatus::Idle
            && assistant_texts(value)
                .iter()
                .any(|text| text == "Hello, world."))
        .then_some(())
    });

    flow.open(&approval_session);
    flow.send("List the files");
    let approval = flow.approval();
    assert_eq!(approval.request_id.0, "perm_1");
    flow.allow(approval);
    flow.until("the approved turn settles", |workspace, cx| {
        let value = live_value(workspace, cx)?;
        (value.status == SessionStatus::Idle
            && open_view(workspace).read(cx).live().requests().is_empty()
            && assistant_texts(value)
                .iter()
                .any(|text| text == "Two entries."))
        .then_some(())
    });

    flow.open(&stop);
    flow.send("Say hello");
    flow.until_action("the paused turn offers Stop", ComposerPrimaryAction::Stop);
    flow.stop();
    flow.until("Stop ends the paused turn", |workspace, cx| {
        let value = live_value(workspace, cx)?;
        (value.status == SessionStatus::Idle
            && primary(workspace, cx) == ComposerPrimaryAction::Send)
            .then_some(())
    });

    flow.open(&uncertain);
    proxy.hold_answers(true);
    flow.send("Say hello");
    flow.until_sent("\"Say hello\"", 3);
    assert_eq!(ask(&driver, "stop"), "stopped");
    proxy.hold_answers(false);
    let local = flow.uncertain();
    flow.until("the rail shows the reconnect", |workspace, _| {
        matches!(
            workspace.shown_connection,
            ConnectionState::Connecting { .. } | ConnectionState::Offline(_)
        )
        .then_some(())
    });
    assert_eq!(ask(&driver, "start"), ready.port.to_string());
    flow.until(
        "the connection reopens after the restart",
        |workspace, _| workspace.link_open().then_some(()),
    );
    flow.retry(local);
    flow.until(
        "the retried message is in the session once",
        |workspace, cx| {
            let value = live_value(workspace, cx)?;
            (user_texts(value)
                .iter()
                .filter(|text| *text == "Say hello")
                .count()
                == 1)
                .then_some(())
        },
    );
    assert_eq!(flow.problems(), Vec::<String>::new());
}
