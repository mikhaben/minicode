use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::fault::Fault;
use minicode_client::{EndpointRecord, read_endpoint};
use minicode_platform::fs::{FileLock, FsError, check_private, ensure_private_dir, write_atomic};
use minicode_platform::store::{Immutable, read_immutable};
use minicode_protocol::Namespace;
use minicode_runtime::backend::meta::recorded_namespace;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataDir {
    root: PathBuf,
}

impl DataDir {
    pub fn new(root: PathBuf) -> DataDir {
        DataDir { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn server(&self) -> PathBuf {
        self.root.join("server")
    }

    pub(crate) fn lock(&self) -> PathBuf {
        self.server().join("lock")
    }

    pub(crate) fn endpoint(&self) -> PathBuf {
        self.server().join("endpoint.json")
    }

    pub(crate) fn socket(&self) -> PathBuf {
        self.server().join("host.sock")
    }

    pub(crate) fn lan_identity(&self) -> PathBuf {
        self.server().join("lan-identity.json")
    }

    pub(crate) fn stop_request(&self) -> PathBuf {
        self.server().join("stop-request")
    }

    pub(crate) fn boot(&self) -> PathBuf {
        self.server().join("boot.json")
    }

    pub(crate) fn last_install(&self) -> PathBuf {
        self.server().join("last-install.json")
    }

    pub(crate) fn db(&self) -> PathBuf {
        self.root.join("db").join("host.db")
    }

    pub(crate) fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub(crate) fn host_log(&self) -> PathBuf {
        self.logs().join(super::logging::FILE_NAME)
    }

    pub(crate) fn runtime(&self) -> PathBuf {
        self.root.join("runtime")
    }

    pub(crate) fn runtime_good(&self) -> PathBuf {
        self.root.join("runtime-good")
    }

    pub(crate) fn agent_cli(&self) -> PathBuf {
        self.root.join("agent-cli")
    }

    pub(crate) fn models(&self) -> PathBuf {
        self.root.join("models")
    }

    pub(crate) fn minibot(&self) -> PathBuf {
        self.root.join("minibot")
    }

    pub(crate) fn bin(&self) -> PathBuf {
        self.root.join("bin")
    }

    pub(crate) fn current(&self) -> PathBuf {
        self.root.join("current")
    }

    pub(crate) fn launcher(&self) -> PathBuf {
        self.bin().join("minicode-host")
    }

    pub(crate) fn ensure_private_tree(&self) -> Result<(), TreeError> {
        for folder in [
            self.root.clone(),
            self.server(),
            self.root.join("db"),
            self.logs(),
        ] {
            ensure_private_dir(&folder).map_err(|source| TreeError::Create {
                path: folder.clone(),
                source,
            })?;
            check_private(&folder).map_err(TreeError::NotPrivate)?;
        }
        minicode_platform::fs::open_private_file(&self.db()).map_err(TreeError::NotPrivate)?;
        Ok(())
    }

    pub(crate) fn check_tree(&self) -> Result<(), TreeError> {
        for folder in [
            self.root.clone(),
            self.server(),
            self.root.join("db"),
            self.logs(),
        ] {
            match check_private(&folder) {
                Ok(()) => {}
                Err(FsError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(TreeError::NotPrivate(error)),
            }
        }
        minicode_platform::fs::open_private_file(&self.db()).map_err(TreeError::NotPrivate)?;
        Ok(())
    }
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum TreeError {
    #[error("cannot create {}: {source}", path.display())]
    Create { path: PathBuf, source: io::Error },
    #[error("the data directory is not private: {0}")]
    NotPrivate(FsError),
}

impl TreeError {
    pub(crate) fn fault(&self) -> Option<Fault> {
        match self {
            TreeError::NotPrivate(FsError::NotOwner { .. }) => {
                Some(Fault::data_dir_not_owned(self.to_string()))
            }
            TreeError::NotPrivate(
                FsError::Symlink { .. }
                | FsError::InsecurePermissions { .. }
                | FsError::InsecureAcl { .. }
                | FsError::NotRegular { .. },
            ) => Some(Fault::data_dir_not_private(self.to_string())),
            TreeError::NotPrivate(FsError::Io { .. }) | TreeError::Create { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Ownership {
    Ours,
    Fresh,
    ForeignDatabase,
    Other(String),
    Unknown(String),
}

impl DataDir {
    fn wal(&self) -> PathBuf {
        self.root.join("db").join("host.db-wal")
    }

    pub(crate) fn ownership_locked(&self, namespace: Namespace, _held: &FileLock) -> Ownership {
        let wal = match std::fs::symlink_metadata(self.wal()) {
            Ok(_) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => {
                return Ownership::Unknown(format!(
                    "cannot inspect {}: {error}",
                    self.wal().display()
                ));
            }
        };
        match read_immutable(&self.db(), recorded_namespace) {
            Ok(Immutable::Missing | Immutable::Empty) if wal => Ownership::Unknown(format!(
                "only {} can record who owns {}",
                self.wal().display(),
                self.root.display()
            )),
            Ok(Immutable::Missing | Immutable::Empty) => Ownership::Fresh,
            Ok(Immutable::Foreign { .. }) => Ownership::ForeignDatabase,
            Ok(Immutable::Minicode(Some(owner))) if owner == namespace.as_str() => Ownership::Ours,
            Ok(Immutable::Minicode(Some(owner))) => Ownership::Other(owner),
            Ok(Immutable::Minicode(None)) => {
                Ownership::Unknown(format!("{} records no namespace yet", self.db().display()))
            }
            Err(error) => {
                Ownership::Unknown(format!("cannot read {}: {error}", self.db().display()))
            }
        }
    }
}

pub(crate) fn write(data: &DataDir, record: &EndpointRecord) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(record).map_err(io::Error::other)?;
    write_atomic(&data.endpoint(), &json)
}

pub(crate) fn read(data: &DataDir) -> Option<EndpointRecord> {
    read_endpoint(&data.endpoint()).ok()
}

pub(crate) fn remove_if(data: &DataDir, boot_id: &str) -> io::Result<()> {
    if read(data).is_some_and(|record| record.boot_id == boot_id) {
        remove_if_present(&data.endpoint())?;
    }
    Ok(())
}

pub(crate) fn remove_if_present(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BootPhase {
    OpeningStore,
    StartingModules,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct BootRecord {
    pub pid: u32,
    pub phase: BootPhase,
    pub at: i64,
}

pub(crate) fn write_boot(data: &DataDir, phase: BootPhase) -> io::Result<()> {
    let record = BootRecord {
        pid: std::process::id(),
        phase,
        at: minicode_kernel::now_ms(),
    };
    let json = serde_json::to_vec(&record).map_err(io::Error::other)?;
    write_atomic(&data.boot(), &json)
}

pub(crate) fn read_boot(data: &DataDir) -> Option<BootRecord> {
    let bytes = std::fs::read(data.boot()).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub(crate) fn remove_own_boot(data: &DataDir) -> io::Result<()> {
    if read_boot(data).is_some_and(|record| record.pid == std::process::id()) {
        remove_if_present(&data.boot())?;
    }
    Ok(())
}
