use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;

use minicode_harness::api::HarnessRegistry;
use minicode_harness::api::accounts::{LiveGuard, require_inside, test_root};
use minicode_harness::data_folders::DataFolders;
use minicode_kernel::error::BackendError;
use minicode_kernel::{Clock, EnvMap, testing};
use minicode_platform::http::HttpClient;

use super::Provider;
use super::error::AccountsError;

const MANAGER_LOCK: &str = ".minicode/credentials.lock";

pub struct AccountsEnv {
    pub home: PathBuf,
    pub data_dir: PathBuf,
    pub variables: EnvMap,
    pub clock: Clock,
    pub http: Arc<dyn HttpClient>,
    pub test_mode: bool,
    pub harnesses: HarnessRegistry,
    pub folders: DataFolders,
}

pub const OPENCODE_GO_INTEGRATION: &str = "opencode-go";

#[derive(Clone, PartialEq, Eq)]
pub struct OpencodeEntry {
    pub id: String,
    pub label: String,
    pub active: bool,
    pub key: Option<String>,
}

impl fmt::Debug for OpencodeEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpencodeEntry")
            .field("id", &self.id)
            .field("active", &self.active)
            .finish_non_exhaustive()
    }
}

#[async_trait]
pub trait OpencodeKeys: Send + Sync {
    async fn open(&self) -> Result<Box<dyn OpencodeKeyStore>, BackendError>;
}

#[async_trait]
pub trait OpencodeKeyStore: Send + Sync {
    async fn list(&self) -> Result<Vec<OpencodeEntry>, BackendError>;
    async fn activate(&self, id: &str) -> Result<(), BackendError>;
    async fn create(
        &self,
        label: &str,
        key: &str,
        activate: bool,
    ) -> Result<OpencodeEntry, BackendError>;
    async fn remove(&self, id: &str) -> Result<(), BackendError>;
    async fn close(self: Box<Self>);
}

impl fmt::Debug for AccountsEnv {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountsEnv")
            .field("home", &self.home)
            .field("data_dir", &self.data_dir)
            .field("test_mode", &self.test_mode)
            .finish_non_exhaustive()
    }
}

pub(crate) fn pool_root_of(data_dir: &Path) -> PathBuf {
    data_dir.join("accounts")
}

impl AccountsEnv {
    pub(crate) fn pool_root(&self) -> PathBuf {
        pool_root_of(&self.data_dir)
    }

    pub(crate) fn manager_lock_path(&self) -> Result<PathBuf, AccountsError> {
        let path = self.home.join(MANAGER_LOCK);
        self.guard_live(&path)?;
        Ok(path)
    }

    pub(crate) fn native_folder(&self, provider: Provider) -> Option<PathBuf> {
        Some(self.folders.effective(provider.harness())?.path)
    }

    pub(crate) fn login_place_folder(&self, id: &str) -> Option<PathBuf> {
        let harness = self.harnesses.for_login_place(id)?.descriptor().id;
        Some(self.folders.effective(harness)?.path)
    }

    pub(crate) fn live_guard(&self) -> LiveGuard {
        LiveGuard {
            home: self.home.clone(),
            isolated: self.test_mode || testing::test_mode(),
        }
    }

    pub(crate) fn guard_pool(&self, path: &Path) -> Result<(), AccountsError> {
        if !self.live_guard().isolated {
            return Ok(());
        }
        let root = test_root(path)?;
        Ok(require_inside(path, &root, "the test root")?)
    }

    pub(crate) fn guard_live(&self, path: &Path) -> Result<(), AccountsError> {
        Ok(self.live_guard().check(path)?)
    }
}
