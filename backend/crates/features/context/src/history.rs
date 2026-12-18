use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use futures::future::BoxFuture;

use super::notes::valid_id;
use super::paths;
use minicode_harness::api::{Harness, HistoryContext};
use minicode_kernel::error::{BackendError, ErrorCode};

pub trait ClaudePlaceRoot: Send + Sync {
    fn root(&self) -> BoxFuture<'_, Result<PathBuf, BackendError>>;
}

#[derive(Clone)]
pub struct ClaudeHistory {
    claude: Arc<dyn Harness>,
    places: Arc<dyn ClaudePlaceRoot>,
}

impl ClaudeHistory {
    pub fn new(claude: Arc<dyn Harness>, places: Arc<dyn ClaudePlaceRoot>) -> ClaudeHistory {
        ClaudeHistory { claude, places }
    }

    pub(crate) async fn shell_commands(
        &self,
        provider_session: &str,
        tool_ids: &[String],
    ) -> Result<BTreeMap<String, String>, BackendError> {
        valid_id(provider_session, "Claude provider session")?;
        if tool_ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let root = self.places.root().await?;
        paths::guard(&root, "Claude history")?;
        let reader = self.claude.history().ok_or_else(|| {
            BackendError::new(ErrorCode::Unsupported, "Claude history isn't available")
        })?;
        reader
            .shell_commands(HistoryContext { root }, provider_session, tool_ids)
            .await
            .map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot read Claude's history: {error}"),
                )
            })
    }
}
