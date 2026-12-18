use std::path::{Path, PathBuf};
use std::sync::Arc;

use minicode_harness::data_folders::DataFolders;

use futures::FutureExt;
use futures::future::BoxFuture;
use tokio_util::sync::CancellationToken;

use super::cli::{Cli, CliCall};
use super::paths;
use minicode_harness::api::{Harness, McpCall, McpPlace};
use minicode_kernel::EnvMap;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::HarnessId;
use minicode_protocol::context::McpConnection;

#[derive(Clone)]
pub(crate) struct McpService {
    home: Option<PathBuf>,
    variables: EnvMap,
    cli: Cli,
    harnesses: Arc<[Arc<dyn Harness>]>,
    folders: Option<DataFolders>,
}

impl McpService {
    pub(crate) fn new(
        home: Option<PathBuf>,
        variables: EnvMap,
        cli: Cli,
        harnesses: Arc<[Arc<dyn Harness>]>,
        folders: Option<DataFolders>,
    ) -> McpService {
        McpService {
            home,
            variables,
            cli,
            harnesses,
            folders,
        }
    }

    pub(crate) async fn discover(&self, cwd: &str) -> Result<Vec<McpConnection>, BackendError> {
        let project = self.project(cwd)?;
        let service = self.clone();
        tokio::task::spawn_blocking(move || {
            let cancel = CancellationToken::new();
            let mut out = Vec::new();
            for harness in service.harnesses.iter() {
                if let Some(config) = harness.mcp() {
                    let place = service.place(harness.descriptor().id, &cancel);
                    out.extend(config.discover(&place, &project)?);
                }
            }
            out.sort_by(|a, b| {
                (a.provider, &a.name, &a.scope, &a.config_path).cmp(&(
                    b.provider,
                    &b.name,
                    &b.scope,
                    &b.config_path,
                ))
            });
            Ok(out)
        })
        .await
        .map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("MCP discovery stopped: {error}"),
            )
        })?
    }

    pub(crate) async fn list(
        &self,
        cwd: &str,
        cancel: &CancellationToken,
    ) -> Result<(HarnessId, String), BackendError> {
        let project = self.project_folder(cwd).await?;
        for harness in self.harnesses.iter() {
            let Some(mcp) = harness.mcp() else {
                continue;
            };
            let id = harness.descriptor().id;
            let place = self.place(id, cancel);
            if let Some(listed) = mcp.list(&place, &project) {
                return Ok((id, listed.await?));
            }
        }
        Err(refused("Unsupported MCP provider"))
    }

    pub(crate) fn folder(&self, cwd: &str) -> Result<PathBuf, BackendError> {
        self.project(cwd)
    }

    fn place(&self, harness: HarnessId, cancel: &CancellationToken) -> HarnessCli {
        HarnessCli {
            harness,
            cli: self.cli.clone(),
            home: self.home.clone(),
            env: match &self.folders {
                Some(folders) => folders.env_for(harness, &self.variables),
                None => self.variables.clone(),
            },
            cancel: cancel.clone(),
        }
    }

    fn project(&self, cwd: &str) -> Result<PathBuf, BackendError> {
        let project = paths::expand(cwd, self.home.as_deref());
        if project.is_absolute() {
            Ok(project)
        } else {
            Err(refused("cwd must be absolute or start with ~"))
        }
    }

    async fn project_folder(&self, cwd: &str) -> Result<PathBuf, BackendError> {
        let project = self.project(cwd)?;
        paths::guard(&project, "an MCP health read")?;
        let folder = tokio::fs::metadata(&project)
            .await
            .is_ok_and(|meta| meta.is_dir());
        if folder {
            Ok(project)
        } else {
            Err(refused("Project directory does not exist"))
        }
    }
}

struct HarnessCli {
    harness: HarnessId,
    cli: Cli,
    home: Option<PathBuf>,
    env: EnvMap,
    cancel: CancellationToken,
}

impl McpPlace for HarnessCli {
    fn run(&self, call: McpCall) -> BoxFuture<'_, Result<String, BackendError>> {
        let call = CliCall {
            harness: self.harness,
            args: call.args,
            cwd: call.cwd,
            limit: call.limit,
            label: call.label,
        };
        async move { self.cli.text(call, &self.cancel).await }.boxed()
    }

    fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }

    fn env(&self) -> &EnvMap {
        &self.env
    }
}

fn refused(message: &str) -> BackendError {
    BackendError::new(ErrorCode::BadRequest, message)
}
