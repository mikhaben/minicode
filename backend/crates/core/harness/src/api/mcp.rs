use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::future::BoxFuture;

use minicode_kernel::EnvMap;
use minicode_kernel::error::BackendError;
use minicode_protocol::context::McpConnection;

pub const MCP_LIST_LIMIT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpCall {
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub limit: Duration,
    pub label: String,
}

pub trait McpPlace: Send + Sync {
    fn run(&self, call: McpCall) -> BoxFuture<'_, Result<String, BackendError>>;

    fn home(&self) -> Option<&Path>;

    fn env(&self) -> &EnvMap;
}

pub trait McpConfig: Send + Sync {
    fn discover(
        &self,
        place: &dyn McpPlace,
        project: &Path,
    ) -> Result<Vec<McpConnection>, BackendError>;

    fn list<'a>(
        &'a self,
        _place: &'a dyn McpPlace,
        _project: &'a Path,
    ) -> Option<BoxFuture<'a, Result<String, BackendError>>> {
        None
    }
}
