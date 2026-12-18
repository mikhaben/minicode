use std::path::{Path, PathBuf};

use futures::FutureExt;
use futures::future::BoxFuture;
use serde_json::Value;

use minicode_harness::api::{MCP_LIST_LIMIT, McpCall, McpConfig, McpPlace};
use minicode_harness::shared::mcp::{guard, project_folders, push_json_servers, read_json};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::context::McpConnection;

pub(super) struct ClaudeMcp;

impl McpConfig for ClaudeMcp {
    fn discover(
        &self,
        place: &dyn McpPlace,
        project: &Path,
    ) -> Result<Vec<McpConnection>, BackendError> {
        discover(claude_json(place), project, place.home())
    }

    fn list<'a>(
        &'a self,
        place: &'a dyn McpPlace,
        project: &'a Path,
    ) -> Option<BoxFuture<'a, Result<String, BackendError>>> {
        Some(
            async move {
                let call = McpCall {
                    args: vec!["mcp".to_owned(), "list".to_owned()],
                    cwd: project.to_owned(),
                    limit: MCP_LIST_LIMIT,
                    label: "claude mcp list".to_owned(),
                };
                let mut output = place.run(call).await?;
                let (file, home) = (claude_json(place), place.home().map(Path::to_owned));
                let folder = project.to_owned();
                let servers =
                    tokio::task::spawn_blocking(move || discover(file, &folder, home.as_deref()))
                        .await
                        .map_err(|error| {
                            BackendError::new(
                                ErrorCode::Internal,
                                format!("MCP discovery stopped: {error}"),
                            )
                        })??;
                for server in servers {
                    let listed = output
                        .split('\n')
                        .any(|line| line.starts_with(&format!("{}:", server.name)));
                    if server.transport == "ws" && valid_name(&server.name) && !listed {
                        output.push_str(&format!(
                            "\n{}: WebSocket server (open Claude /mcp for status)",
                            server.name
                        ));
                    }
                }
                Ok(output)
            }
            .boxed(),
        )
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn claude_json(place: &dyn McpPlace) -> Option<PathBuf> {
    place
        .home()
        .map(|home| super::user_files(place.env(), home).1)
}

fn discover(
    claude_json: Option<PathBuf>,
    project: &Path,
    home: Option<&Path>,
) -> Result<Vec<McpConnection>, BackendError> {
    let mut out = Vec::new();
    if let Some(claude) = &claude_json {
        let claude = claude.clone();
        if let Some(Value::Object(config)) = read_json(&claude)? {
            servers(&mut out, "user", &claude, config.get("mcpServers"));
            let local = config
                .get("projects")
                .and_then(|projects| project_entry(projects, project))
                .and_then(|entry| entry.get("mcpServers"));
            servers(&mut out, "local", &claude, local);
        }
    }
    for folder in project_folders(project, home) {
        let path = folder.join(".mcp.json");
        if let Some(value) = read_json(&path)? {
            servers(&mut out, "project", &path, value.get("mcpServers"));
        }
    }
    Ok(out)
}

fn project_entry<'a>(projects: &'a Value, project: &Path) -> Option<&'a Value> {
    projects.get(&*project.to_string_lossy()).or_else(|| {
        guard(project, "MCP discovery").ok()?;
        let real = std::fs::canonicalize(project).ok()?;
        projects.get(&*real.to_string_lossy())
    })
}

fn servers(out: &mut Vec<McpConnection>, scope: &str, path: &Path, value: Option<&Value>) {
    if let Some(Value::Object(servers)) = value {
        push_json_servers(out, super::ID, scope, path, servers);
    }
}
