use minicode_client::Step;
use minicode_protocol::HarnessId;
use minicode_protocol::automations::Acknowledged;
use minicode_protocol::context::{McpCwdParams, McpRefresh, McpServers, McpTopic};
use minicode_protocol::sessions::{ProjectsOpen, ProjectsOpenParams};

use crate::support::daemon::{Daemon, DaemonOptions};

fn config(servers: &[&str]) -> String {
    let entries: Vec<String> = servers
        .iter()
        .map(|name| {
            format!(
                "      \"{name}\": {{ \"type\": \"remote\", \"url\": \"https://{name}.invalid\" }}"
            )
        })
        .collect();
    format!(
        "{{\n  // kept as written\n  \"$schema\": \"https://opencode.ai/config.json\",\n  \"mcp\": {{\n    \"servers\": {{\n{}\n    }}\n  }},\n}}\n",
        entries.join(",\n")
    )
}

fn claude_lister(daemon: &Daemon, runs: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let claude = daemon.sandbox().root().join("harness-bin/claude");
    std::fs::remove_file(&claude).unwrap();
    let runs = runs.display();
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo "2.0.0 (Claude Code)"; exit 0; fi
if [ "$1" = "mcp" ] && [ "$2" = "list" ]; then
  echo listed >> '{runs}'
  n=0
  while read -r _; do n=$((n + 1)); done < '{runs}'
  printf '%s\n' 'Checking MCP server health...' '' \
    "docs: npx docs-server - ✓ Connected (run $n)" \
    'notes: https://notes.invalid/mcp (HTTP) - ⚠ Needs authentication' \
    'gone: npx gone - ✗ Failed to connect'
  exit 0
fi
exit 1
"#
    );
    std::fs::write(&claude, script).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn health(servers: &McpServers) -> Vec<(String, String)> {
    servers
        .servers
        .iter()
        .map(|server| {
            let state = server
                .health
                .as_ref()
                .map_or("-".to_owned(), |health| format!("{:?}", health.state));
            (server.connection.name.clone(), state)
        })
        .collect()
}

#[tokio::test]
async fn the_mcp_topic_serves_servers_at_once_then_claudes_health() {
    let mut daemon = Daemon::new(DaemonOptions::default());
    let runs = daemon.sandbox().root().join("claude-mcp-runs");
    claude_lister(&daemon, &runs);
    let project = daemon.sandbox().root().join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join(".mcp.json"),
        r#"{"mcpServers": {"docs": {"command": "npx"}, "notes": {"url": "https://notes.invalid/mcp"}}}"#,
    )
    .unwrap();
    std::fs::write(project.join("opencode.json"), config(&["extra"])).unwrap();
    daemon.launch();
    let client = daemon.connect().await;
    let cwd = project.display().to_string();
    let listed = || std::fs::read_to_string(&runs).map_or(0, |log| log.lines().count());

    let mut topic = client
        .subscribe::<McpTopic>(McpCwdParams { cwd: cwd.clone() })
        .await
        .unwrap();
    let Step::Snapshot { data: first, .. } = topic.next().await else {
        panic!("the mcp topic opened with something else than a snapshot");
    };
    assert_eq!(
        health(&first),
        [("docs", "-"), ("notes", "-"), ("extra", "-")]
            .map(|(name, state)| (name.to_owned(), state.to_owned()))
    );
    assert_eq!(first.checked_at, None);
    let Step::Event { data: checked, .. } = topic.next().await else {
        panic!("the mcp topic went on with something else than an event");
    };
    assert_eq!(
        health(&checked),
        [
            ("docs", "Connected"),
            ("notes", "NeedsAuth"),
            ("extra", "-"),
            ("gone", "Failed")
        ]
        .map(|(name, state)| (name.to_owned(), state.to_owned()))
    );
    let docs = checked.servers[0].health.as_ref().unwrap();
    assert_eq!(docs.status, "✓ Connected (run 1)");
    let gone = &checked.servers[3].connection;
    assert_eq!(
        (
            gone.provider,
            gone.scope.as_str(),
            gone.config_path.as_str()
        ),
        (HarnessId::new("claude"), "local", "")
    );
    assert!(checked.checked_at.is_some());
    assert_eq!(checked.health_error, None);
    assert_eq!(listed(), 1);
    drop(topic);

    let mut again = client
        .subscribe::<McpTopic>(McpCwdParams { cwd })
        .await
        .unwrap();
    let Step::Snapshot { data: cached, .. } = again.next().await else {
        panic!("the mcp topic opened with something else than a snapshot");
    };
    assert_eq!(
        cached, checked,
        "a later subscriber starts from the last health"
    );
    daemon.stop();
}

fn claude_printing(daemon: &Daemon, runs: &std::path::Path, output: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let claude = daemon.sandbox().root().join("harness-bin/claude");
    std::fs::remove_file(&claude).unwrap();
    let (runs, output) = (runs.display(), output.display());
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then echo "2.1.296 (Claude Code)"; exit 0; fi
if [ "$1" = "mcp" ] && [ "$2" = "list" ]; then
  echo listed >> '{runs}'
  while IFS= read -r line; do printf '%s\n' "$line"; done < '{output}'
  exit 0
fi
exit 1
"#
    );
    std::fs::write(&claude, script).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn statuses(servers: &McpServers) -> Vec<(String, String, String)> {
    servers
        .servers
        .iter()
        .map(|server| {
            let (state, status) = server
                .health
                .as_ref()
                .map_or(("-".to_owned(), ""), |health| {
                    (format!("{:?}", health.state), health.status.as_str())
                });
            (server.connection.name.clone(), state, status.to_owned())
        })
        .collect()
}

#[tokio::test]
async fn every_status_claude_prints_has_its_state_and_full_text() {
    let mut daemon = Daemon::new(DaemonOptions::default());
    let root = daemon.sandbox().root().to_owned();
    let (runs, output) = (root.join("claude-mcp-runs"), root.join("claude-mcp-list"));
    claude_printing(&daemon, &runs, &output);
    let printed = [
        (
            "fine",
            "npx fine-server - ✔ Connected",
            "Connected",
            "✔ Connected",
        ),
        (
            "oauth",
            "https://oauth.invalid/mcp (HTTP) - ! Needs authentication",
            "NeedsAuth",
            "! Needs authentication",
        ),
        (
            "toolless",
            "npx toolless - ! Connected · tools fetch failed — tools/list - timed out",
            "Failed",
            "! Connected · tools fetch failed — tools/list - timed out",
        ),
        (
            "setup",
            "npx setup - - Not configured",
            "NotConfigured",
            "- Not configured",
        ),
        (
            "voice",
            "http://127.0.0.1:9/mcp (HTTP) - ✘ Failed to connect — HTTP 404: Not Found",
            "Failed",
            "✘ Failed to connect — HTTP 404: Not Found",
        ),
        (
            "unapproved",
            "http://127.0.0.1:9/mcp (HTTP) - ✘ Failed to connect — Not approved for this project - approve it via /mcp first",
            "Failed",
            "✘ Failed to connect — Not approved for this project - approve it via /mcp first",
        ),
        (
            "broken",
            "npx broken - ✘ Connection error",
            "Failed",
            "✘ Connection error",
        ),
        (
            "waiting",
            "npx waiting - ⏸ Pending approval (run `claude` to approve)",
            "Pending",
            "⏸ Pending approval (run `claude` to approve)",
        ),
        (
            "off",
            "npx off - ⊘ Disabled for this project (re-enable via /mcp)",
            "Disabled",
            "⊘ Disabled for this project (re-enable via /mcp)",
        ),
        (
            "older",
            "npx older - ✓ Connected",
            "Connected",
            "✓ Connected",
        ),
        (
            "olderauth",
            "https://older.invalid/mcp (HTTP) - ⚠ Needs authentication",
            "NeedsAuth",
            "⚠ Needs authentication",
        ),
        (
            "olderfail",
            "npx olderfail - ✗ Failed to connect",
            "Failed",
            "✗ Failed to connect",
        ),
        (
            "dashed",
            "npx dashed-server - --stdio - ✔ Connected",
            "Connected",
            "✔ Connected",
        ),
        (
            "socket",
            "WebSocket server (open Claude /mcp for status)",
            "Unknown",
            "WebSocket server (open Claude /mcp for status)",
        ),
    ];
    let lines: Vec<String> = printed
        .iter()
        .map(|(name, detail, _, _)| format!("{name}: {detail}"))
        .collect();
    std::fs::write(
        &output,
        format!("Checking MCP server health…\n\n{}\n", lines.join("\n")),
    )
    .unwrap();
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    daemon.launch();
    let client = daemon.connect().await;

    let mut topic = client
        .subscribe::<McpTopic>(McpCwdParams {
            cwd: project.display().to_string(),
        })
        .await
        .unwrap();
    let Step::Snapshot { .. } = topic.next().await else {
        panic!("the mcp topic opened with something else than a snapshot");
    };
    let Step::Event { data: checked, .. } = topic.next().await else {
        panic!("the mcp topic went on with something else than an event");
    };
    let expected: Vec<(String, String, String)> = printed
        .iter()
        .map(|(name, _, state, status)| {
            (
                (*name).to_owned(),
                (*state).to_owned(),
                (*status).to_owned(),
            )
        })
        .collect();
    assert_eq!(statuses(&checked), expected);
    daemon.stop();
}

#[tokio::test]
async fn a_server_added_outside_the_daemon_gets_its_health_on_the_next_subscription() {
    let mut daemon = Daemon::new(DaemonOptions::default());
    let root = daemon.sandbox().root().to_owned();
    let (runs, output) = (root.join("claude-mcp-runs"), root.join("claude-mcp-list"));
    claude_printing(&daemon, &runs, &output);
    std::fs::write(&output, "docs: npx docs - ✔ Connected\n").unwrap();
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join(".mcp.json"),
        r#"{"mcpServers": {"docs": {"command": "npx"}}}"#,
    )
    .unwrap();
    daemon.launch();
    let client = daemon.connect().await;
    let cwd = project.display().to_string();
    let listed = || std::fs::read_to_string(&runs).map_or(0, |log| log.lines().count());

    let mut first = client
        .subscribe::<McpTopic>(McpCwdParams { cwd: cwd.clone() })
        .await
        .unwrap();
    let Step::Snapshot { .. } = first.next().await else {
        panic!("the mcp topic opened with something else than a snapshot");
    };
    let Step::Event { data: checked, .. } = first.next().await else {
        panic!("the mcp topic went on with something else than an event");
    };
    assert_eq!(
        health(&checked),
        [("docs".to_owned(), "Connected".to_owned())]
    );
    assert_eq!(listed(), 1);

    std::fs::write(
        project.join(".mcp.json"),
        r#"{"mcpServers": {"docs": {"command": "npx"}, "voice": {"type": "http", "url": "http://127.0.0.1:9/mcp"}}}"#,
    )
    .unwrap();
    std::fs::write(
        &output,
        "docs: npx docs - ✔ Connected\nvoice: http://127.0.0.1:9/mcp (HTTP) - ✘ Failed to connect — HTTP 404\n",
    )
    .unwrap();
    let mut second = client
        .subscribe::<McpTopic>(McpCwdParams { cwd })
        .await
        .unwrap();
    let Step::Snapshot { data: found, .. } = second.next().await else {
        panic!("the mcp topic opened with something else than a snapshot");
    };
    assert_eq!(
        health(&found),
        [("docs", "Connected"), ("voice", "-")]
            .map(|(name, state)| (name.to_owned(), state.to_owned()))
    );
    let rechecked = loop {
        let Step::Event { data, .. } = second.next().await else {
            panic!("the mcp topic went on with something else than an event");
        };
        if data
            .servers
            .iter()
            .any(|server| server.connection.name == "voice" && server.health.is_some())
        {
            break data;
        }
    };
    assert_eq!(
        health(&rechecked),
        [("docs", "Connected"), ("voice", "Failed")]
            .map(|(name, state)| (name.to_owned(), state.to_owned()))
    );
    assert_eq!(listed(), 2);
    drop(first);
    daemon.stop();
}

struct GatedLister {
    runs: std::path::PathBuf,
    folder: std::path::PathBuf,
    gate: std::path::PathBuf,
}

impl GatedLister {
    fn install(daemon: &Daemon) -> GatedLister {
        use std::os::unix::fs::PermissionsExt;
        let root = daemon.sandbox().root().to_owned();
        let folder = root.join("claude-mcp");
        std::fs::create_dir(&folder).unwrap();
        let (runs, gate) = (folder.join("runs"), folder.join("gate"));
        let made = std::process::Command::new("/usr/bin/mkfifo")
            .arg(&gate)
            .status()
            .unwrap();
        assert!(made.success());
        let fake = folder.join("claude");
        std::os::unix::fs::symlink(crate::support::FAKE, &fake).unwrap();
        let claude = root.join("harness-bin/claude");
        std::fs::remove_file(&claude).unwrap();
        let script = format!(
            r#"#!/bin/sh
if [ "$1" = "mcp" ] && [ "$2" = "list" ]; then
  echo listed >> '{runs}'
  n=0
  while read -r _; do n=$((n + 1)); done < '{runs}'
  : > '{folder}/started-'"$n"
  read -r _ < '{gate}'
  printf '%s\n' "docs: npx docs - ✔ Connected (run $n)"
  exit 0
fi
exec '{fake}' "$@"
"#,
            runs = runs.display(),
            folder = folder.display(),
            gate = gate.display(),
            fake = fake.display(),
        );
        std::fs::write(&claude, script).unwrap();
        std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
        GatedLister { runs, folder, gate }
    }

    async fn started(&self, n: usize) {
        crate::support::pause::wait_for(&self.folder.join(format!("started-{n}")), true).await;
    }

    fn release(&self) {
        use std::io::Write;
        let mut gate = std::fs::OpenOptions::new()
            .write(true)
            .open(&self.gate)
            .unwrap();
        gate.write_all(b"go\n").unwrap();
    }

    fn reads(&self) -> usize {
        std::fs::read_to_string(&self.runs).map_or(0, |log| log.lines().count())
    }
}

fn docs_project(daemon: &Daemon) -> std::path::PathBuf {
    let project = daemon.sandbox().root().join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(
        project.join(".mcp.json"),
        r#"{"mcpServers": {"docs": {"command": "npx"}}}"#,
    )
    .unwrap();
    project
}

fn docs_status(servers: &McpServers) -> String {
    servers
        .servers
        .iter()
        .find(|server| server.connection.name == "docs")
        .and_then(|server| server.health.as_ref())
        .map_or("-".to_owned(), |health| health.status.clone())
}

#[tokio::test]
async fn a_turn_reads_its_folders_health_before_a_view_opens() {
    let fake = crate::support::fake::Fake::claude(&["flow/turn.jsonl"]);
    let mut daemon = Daemon::new(fake.options());
    let lister = GatedLister::install(&daemon);
    let project = docs_project(&daemon);
    daemon.launch();
    let client = daemon.connect().await;
    let cwd = project.display().to_string();
    let opened = client
        .call::<ProjectsOpen>(ProjectsOpenParams {
            cwd: cwd.clone(),
            app: None,
        })
        .await
        .unwrap();
    let session = crate::flow::create(&client, "create-1", &opened).await;
    crate::flow::send(&client, "send-1", &session, "Say hello")
        .await
        .unwrap();

    lister.started(1).await;
    let mut topic = client
        .subscribe::<McpTopic>(McpCwdParams { cwd: opened.cwd })
        .await
        .unwrap();
    let Step::Snapshot { data: first, .. } = topic.next().await else {
        panic!("the mcp topic opened with something else than a snapshot");
    };
    assert_eq!(docs_status(&first), "-");
    lister.release();
    let Step::Event { data: checked, .. } = topic.next().await else {
        panic!("the mcp topic went on with something else than an event");
    };
    assert_eq!(docs_status(&checked), "✔ Connected (run 1)");
    assert!(checked.checked_at.is_some());
    assert_eq!(
        lister.reads(),
        1,
        "the subscription waited for the read running"
    );
    daemon.stop();
}

#[tokio::test]
async fn mcp_refresh_reads_the_health_again_however_fresh() {
    let mut daemon = Daemon::new(DaemonOptions::default());
    let lister = GatedLister::install(&daemon);
    let project = docs_project(&daemon);
    daemon.launch();
    let client = daemon.connect().await;
    let cwd = project.display().to_string();
    let refresh = || client.call::<McpRefresh>(McpCwdParams { cwd: cwd.clone() });
    let mut topic = client
        .subscribe::<McpTopic>(McpCwdParams { cwd: cwd.clone() })
        .await
        .unwrap();
    let Step::Snapshot { .. } = topic.next().await else {
        panic!("the mcp topic opened with something else than a snapshot");
    };

    lister.started(1).await;
    assert_eq!(refresh().await.unwrap(), Acknowledged::ok());
    lister.release();
    let Step::Event { data: first, .. } = topic.next().await else {
        panic!("the mcp topic went on with something else than an event");
    };
    assert_eq!(docs_status(&first), "✔ Connected (run 1)");
    lister.started(2).await;
    lister.release();
    let Step::Event { data: again, .. } = topic.next().await else {
        panic!("the mcp topic went on with something else than an event");
    };
    assert_eq!(
        docs_status(&again),
        "✔ Connected (run 2)",
        "a refresh during a read reads again after it"
    );

    assert_eq!(refresh().await.unwrap(), Acknowledged::ok());
    lister.started(3).await;
    lister.release();
    let Step::Event { data: fresh, .. } = topic.next().await else {
        panic!("the mcp topic went on with something else than an event");
    };
    assert_eq!(docs_status(&fresh), "✔ Connected (run 3)");
    daemon.stop();
}
