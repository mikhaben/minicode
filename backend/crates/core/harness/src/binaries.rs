use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::admission::{AccountGatePort, OccupantOwner, run_workflow, stopped};
use super::api::{BinarySpec, HarnessDescriptor};
use super::data_folders::DataFolders;
use minicode_kernel::env::is_scrubbed;
use minicode_kernel::error::{BackendError, ErrorCode, LimitInfo};
use minicode_kernel::{EnvMap, GuardConfig};
use minicode_platform::process::{
    BinaryError, BinaryQuery, LoginEnvironment, binary_dir_first, binary_version, resolve_binary,
};
use minicode_protocol::HarnessId;
use minicode_protocol::settings::{SettingChange, SettingKey};
use minicode_runtime::settings::SettingsService;

const HARNESS_PARENT: &str = "MINICODE_HARNESS_PARENT";

const CLI_PREFIX: &str = "MINICODE_CLI_";

const HOST_MARKER: &str = "MINICODE_HOST";

pub fn child_environment(inherited: &EnvMap, native_place: &[&str], binary: &Path) -> EnvMap {
    let mut env = scrubbed_environment(inherited, native_place);
    env.0.insert(HOST_MARKER.into(), "1".into());
    binary_dir_first(&mut env, binary);
    env
}

pub fn scrubbed_environment(inherited: &EnvMap, native_place: &[&str]) -> EnvMap {
    let mut env = inherited.clone();
    env.0.retain(|key, _| !dropped(key, native_place));
    env
}

fn dropped(key: &OsStr, native_place: &[&str]) -> bool {
    if is_scrubbed(key) {
        return true;
    }
    let Some(key) = key.to_str() else {
        return false;
    };
    key.get(..CLI_PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(CLI_PREFIX))
        || key == HARNESS_PARENT
        || native_place.contains(&key)
}

pub fn native_place_variables<'a>(
    descriptors: impl IntoIterator<Item = &'a HarnessDescriptor>,
) -> Vec<&'static str> {
    descriptors
        .into_iter()
        .filter_map(|descriptor| descriptor.account_folder)
        .flat_map(|folder| folder.place_env.iter().copied())
        .collect()
}

pub async fn harness_binary(
    id: HarnessId,
    spec: Option<&BinarySpec>,
    native_place: &[&str],
    settings: &SettingsService,
    login: &LoginEnvironment,
    guard: &GuardConfig,
) -> Result<PathBuf, BackendError> {
    let paths = settings
        .values(vec![SettingKey::ProvidersBinaryPaths])
        .await?;
    let configured = paths.into_iter().find_map(|change| match change {
        SettingChange::ProvidersBinaryPaths(paths) => paths.get(&id).cloned(),
        _ => None,
    });
    let configured = configured
        .map(|path| path.trim().to_owned())
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    binary_at(id, spec, native_place, configured.as_deref(), login, guard).await
}

pub async fn binary_at(
    id: HarnessId,
    spec: Option<&BinarySpec>,
    native_place: &[&str],
    configured: Option<&Path>,
    login: &LoginEnvironment,
    guard: &GuardConfig,
) -> Result<PathBuf, BackendError> {
    let query = match spec {
        Some(spec) => BinaryQuery {
            name: spec.name,
            also: spec.also,
            configured,
            version_names_itself: spec.version_names_itself,
            markers: spec.markers,
            package_names: spec.package_names,
            help_markers: spec.help_markers,
            native_place,
        },
        None => BinaryQuery {
            name: id.as_str(),
            also: &[],
            configured,
            version_names_itself: false,
            markers: &[],
            package_names: &[],
            help_markers: &[],
            native_place,
        },
    };
    resolve_binary(query, login, guard).await.map_err(|error| {
        let reason = match error {
            BinaryError::Refused(refused) => return refused,
            BinaryError::NotFound { .. } => "harness_not_installed",
            BinaryError::PathDisabled | BinaryError::TestMap(_) => "harness_lookup_disabled",
            BinaryError::NotAbsolute { .. }
            | BinaryError::WrongName { .. }
            | BinaryError::Invalid { .. }
            | BinaryError::Version { .. }
            | BinaryError::Probe { .. }
            | BinaryError::ProbeOutput { .. }
            | BinaryError::ManifestOutput { .. } => "harness_binary_invalid",
        };
        if let BinaryError::ProbeOutput { limit, .. } | BinaryError::ManifestOutput { limit, .. } =
            &error
        {
            let mut wire = BackendError::new(ErrorCode::LimitExceeded, error.to_string());
            wire.limit = Some(Box::new(LimitInfo::from(*limit)));
            return wire.with_reason(reason);
        }
        BackendError::new(ErrorCode::Unavailable, error.to_string()).with_reason(reason)
    })
}

#[derive(Clone)]
pub struct HarnessBinaries {
    settings: SettingsService,
    login: Arc<LoginEnvironment>,
    guard: GuardConfig,
    gate: Option<Arc<dyn AccountGatePort>>,
    specs: Arc<BTreeMap<HarnessId, BinarySpec>>,
    native_place: Arc<[&'static str]>,
    folders: Option<DataFolders>,
}

impl HarnessBinaries {
    pub fn new<'a>(
        settings: SettingsService,
        login: Arc<LoginEnvironment>,
        guard: GuardConfig,
        gate: Option<Arc<dyn AccountGatePort>>,
        descriptors: impl IntoIterator<Item = &'a HarnessDescriptor>,
    ) -> HarnessBinaries {
        let descriptors: Vec<&HarnessDescriptor> = descriptors.into_iter().collect();
        HarnessBinaries {
            settings,
            login,
            guard,
            gate,
            specs: Arc::new(
                descriptors
                    .iter()
                    .map(|descriptor| (descriptor.id, descriptor.binary))
                    .collect(),
            ),
            native_place: native_place_variables(descriptors).into(),
            folders: None,
        }
    }

    pub fn with_data_folders(mut self, folders: DataFolders) -> HarnessBinaries {
        self.folders = Some(folders);
        self
    }

    pub fn data_folders(&self) -> Option<&DataFolders> {
        self.folders.as_ref()
    }

    pub async fn resolve(&self, id: HarnessId) -> Result<PathBuf, BackendError> {
        self.checking(id, "binary check", |guard| async move {
            harness_binary(
                id,
                self.specs.get(&id),
                &self.native_place,
                &self.settings,
                &self.login,
                &guard,
            )
            .await
        })
        .await
        .unwrap_or_else(|| Err(stopped()))
    }

    pub async fn resolve_at(
        &self,
        id: HarnessId,
        configured: Option<&Path>,
    ) -> Result<PathBuf, BackendError> {
        self.checking(id, "binary check", |guard| async move {
            binary_at(
                id,
                self.specs.get(&id),
                &self.native_place,
                configured,
                &self.login,
                &guard,
            )
            .await
        })
        .await
        .unwrap_or_else(|| Err(stopped()))
    }

    pub async fn version(&self, id: HarnessId, path: &Path) -> Result<String, BinaryError> {
        self.checking(id, "version check", |guard| async move {
            binary_version(path, &self.login, &guard, &self.native_place).await
        })
        .await
        .unwrap_or_else(|| Err(BinaryError::Refused(stopped())))
    }

    async fn checking<T, F, Fut>(&self, id: HarnessId, what: &str, check: F) -> Option<T>
    where
        F: FnOnce(GuardConfig) -> Fut,
        Fut: Future<Output = T>,
    {
        let owner = |stop| OccupantOwner::Probe {
            id: OccupantOwner::new_id(),
            label: format!("{} {what}", id.as_str()),
            stop,
        };
        run_workflow(self.gate(), &self.guard, id, owner, check).await
    }

    pub(crate) fn gate(&self) -> Option<&dyn AccountGatePort> {
        self.gate.as_deref()
    }

    pub async fn environment(&self, binary: &Path) -> EnvMap {
        child_environment(&self.login.get().await, &self.native_place, binary)
    }

    pub fn guard(&self) -> &GuardConfig {
        &self.guard
    }
}
