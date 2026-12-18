#![allow(dead_code, reason = "each test binary uses part of the support")]

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use minicode_connection::minicode_client::ClientOptions;
use minicode_connection::minicode_protocol::{AppId, ClientKind};

pub mod flow;
pub mod mock_fault;
pub mod process_group;
pub mod proxy;

use process_group::ProcessGroup;

const SERVE_WAIT: Duration = Duration::from_secs(20);

pub struct MockServer {
    process: ProcessGroup,
    pub url: String,
    pub ticket: String,
}

impl MockServer {
    pub fn process_group(&self) -> u32 {
        self.process.id()
    }
}

fn require_node() {
    if let Err(error) = Command::new("node").arg("--version").output() {
        panic!(
            "Node is not on PATH ({error}), so the isolated mock server cannot start: install Node 24.19.0 as DEV.md says, then run `pnpm install --frozen-lockfile` at the repository root"
        );
    }
}

pub fn serve(scenario: &str) -> MockServer {
    serve_arguments(&["--scenario", scenario])
}

pub fn serve_workspace(scenario: &str, workspace: &str) -> MockServer {
    serve_arguments(&["--scenario", scenario, "--workspace", workspace])
}

pub fn serve_with_device_upgrade(scenario: &str, token: &str) -> MockServer {
    serve_arguments(&["--scenario", scenario, "--device-upgrade", token])
}

pub fn serve_fixture(scenario: &str, fixture: &str) -> MockServer {
    serve_arguments(&["--scenario", scenario, "--fixture", fixture])
}

pub fn serve_manual(scenario: &str) -> MockServer {
    serve_arguments(&["--scenario", scenario, "--clock", "manual"])
}

pub fn serve_minibot(state: &str) -> MockServer {
    serve_arguments(&["--minibot", state])
}

const PARITY_SERVING: &str = r#"
import { mockServing } from "./compare.mjs";
import { loadStates } from "./capture-baseline.mjs";
const id = process.env.PARITY_STATE;
const state = loadStates().find((candidate) => candidate.id === id);
if (!state) { console.error(`states.json has no state ${id}`); process.exit(2); }
const serving = mockServing(state);
if (serving.skip) { console.error(serving.skip); process.exit(3); }
console.log(JSON.stringify(serving.args));
"#;

pub fn serve_state(id: &str) -> MockServer {
    require_node();
    let parity = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../parity");
    let output = ProcessGroup::output_within(
        Command::new("node")
            .args(["--input-type=module", "-e", PARITY_SERVING])
            .env("PARITY_STATE", id)
            .current_dir(&parity),
        SERVE_WAIT,
    )
    .unwrap_or_else(|problem| {
        panic!(
            "node cannot read state {id}'s mock serving from desktop/parity/compare.mjs: {problem}"
        )
    });
    assert!(
        output.status.success(),
        "desktop/parity/compare.mjs cannot serve state {id}: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let arguments: Vec<String> = serde_json::from_slice(&output.stdout)
        .expect("mockServing prints its arguments as a JSON list");
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    serve_arguments(&arguments)
}

fn serve_arguments(arguments: &[&str]) -> MockServer {
    let package = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../mock-server");
    launch(&mut mock_command(&package, arguments), SERVE_WAIT)
}

pub fn mock_command(package: &Path, arguments: &[&str]) -> Command {
    require_node();
    let repository = package.join("../..");
    let repository = repository.canonicalize().unwrap_or(repository);
    let installed = std::fs::read(repository.join("node_modules/.pnpm/lock.yaml"));
    if !package.join("node_modules/tsx/package.json").is_file() || installed.is_err() {
        panic!(
            "desktop/mock-server dependencies are missing in {}: run `pnpm install` there first; tests never install",
            repository.display()
        );
    }
    let wanted = std::fs::read(repository.join("pnpm-lock.yaml")).unwrap_or_default();
    if installed.ok() != Some(wanted) {
        panic!(
            "desktop/mock-server dependencies in {} are outdated: pnpm-lock.yaml differs from node_modules/.pnpm/lock.yaml, the lockfile of its last install; run `pnpm install` there first; tests never install",
            repository.display()
        );
    }
    let mut command = Command::new("node");
    command
        .args(["--import", "tsx", "src/server.ts"])
        .args(arguments)
        .args(["--lifetime", "stdin"])
        .current_dir(package);
    command
}

pub fn launch(command: &mut Command, wait: Duration) -> MockServer {
    let mut process = ProcessGroup::spawn(command.stdout(Stdio::piped()).stderr(Stdio::inherit()))
        .unwrap_or_else(|error| panic!("cannot start the mock server {command:?}: {error}"));
    let lines = process.lines("mock-server ");
    let line = process.line(&lines, wait).unwrap_or_else(|problem| {
        panic!("the mock server {command:?} {problem} before printing its `mock-server url=… ticket=…` line")
    });
    let field = |name: &str| {
        line.split(' ')
            .find_map(|field| field.strip_prefix(name))
            .unwrap_or_else(|| panic!("the mock server printed no {name} in `{line}`"))
            .to_owned()
    };
    MockServer {
        url: field("url="),
        ticket: field("ticket="),
        process,
    }
}

pub fn options() -> ClientOptions {
    ClientOptions {
        device: None,
        version: None,
        stamp: None,
        id: "minicode-native-probe".into(),
        kind: ClientKind::Desktop,
        name: "Minicode native probe".into(),
        app: Some(AppId::MINICODE),
        grant: None,
        features: Vec::new(),
        observer: None,
    }
}
