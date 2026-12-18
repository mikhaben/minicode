use std::path::PathBuf;

use async_trait::async_trait;

use minicode_accounts::env::{
    OPENCODE_GO_INTEGRATION, OpencodeEntry, OpencodeKeyStore, OpencodeKeys,
};
use minicode_harness::binaries::HarnessBinaries;
use minicode_integrations::opencode::credentials::{CredentialEntry, CredentialServer, StartError};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::HarnessId;

pub(crate) struct OpencodeCredentialStore {
    pub binaries: HarnessBinaries,
    pub harness: HarnessId,
    pub home: PathBuf,
}

#[async_trait]
impl OpencodeKeys for OpencodeCredentialStore {
    async fn open(&self) -> Result<Box<dyn OpencodeKeyStore>, BackendError> {
        let binary = self.binaries.resolve(self.harness).await.map_err(|error| {
            let reason = if error.reason.as_deref() == Some("harness_not_installed") {
                "not_installed"
            } else {
                OPENCODE_UNAVAILABLE
            };
            BackendError::new(
                ErrorCode::Unavailable,
                format!("OpenCode: {}", error.message),
            )
            .with_reason(reason)
        })?;
        if !binary.is_file() {
            return Err(BackendError::new(
                ErrorCode::Unavailable,
                format!(
                    "OpenCode isn't installed: {} doesn't exist",
                    binary.display()
                ),
            )
            .with_reason("not_installed"));
        }
        let env = self.binaries.environment(&binary).await;
        let server = CredentialServer::start(&binary, &self.home, &env, self.binaries.guard())
            .await
            .map_err(|error| match error {
                StartError::VersionUnsupported(message) => {
                    BackendError::new(ErrorCode::Unavailable, message)
                        .with_reason("version_unsupported")
                }
                StartError::Failed(message) => failed(message),
            })?;
        Ok(Box::new(Open(server)))
    }
}

struct Open(CredentialServer);

#[async_trait]
impl OpencodeKeyStore for Open {
    async fn list(&self) -> Result<Vec<OpencodeEntry>, BackendError> {
        let entries = self.0.list(OPENCODE_GO_INTEGRATION).await.map_err(failed)?;
        Ok(entries.into_iter().map(entry).collect())
    }

    async fn activate(&self, id: &str) -> Result<(), BackendError> {
        self.0.activate(id).await.map_err(failed)
    }

    async fn create(
        &self,
        label: &str,
        key: &str,
        activate: bool,
    ) -> Result<OpencodeEntry, BackendError> {
        self.0
            .create(OPENCODE_GO_INTEGRATION, label, key, activate)
            .await
            .map(entry)
            .map_err(failed)
    }

    async fn remove(&self, id: &str) -> Result<(), BackendError> {
        self.0.remove(id).await.map_err(failed)
    }

    async fn close(self: Box<Self>) {
        self.0.stop().await;
    }
}

fn entry(entry: CredentialEntry) -> OpencodeEntry {
    OpencodeEntry {
        id: entry.id,
        label: entry.label,
        active: entry.active,
        key: entry.key,
    }
}

const OPENCODE_UNAVAILABLE: &str = "opencode_unavailable";

fn failed(message: String) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message).with_reason(OPENCODE_UNAVAILABLE)
}
