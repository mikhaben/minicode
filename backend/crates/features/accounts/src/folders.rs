use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use minicode_harness::api::AccountFolder;
use minicode_harness::data_folders::{DataFolders, normalize};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{LimitExceeded, testing};
use minicode_protocol::HarnessId;
use minicode_protocol::providers::{
    FolderInspection, FolderProblem, ProviderDataFolder, ProvidersInspectFolder,
    ProvidersSetDataFolder,
};
use minicode_protocol::settings::SettingChange;
use minicode_runtime::Registrar;

use super::error::AccountsError;
use super::journal::{JournalEntry, JournalPlace, OpId, OperationKind};
use super::manager::AccountsGuard;
use super::operations::Pool;
use super::places::{Place, places};
use super::records::{Credential, matches};
use super::slots::slot;
use super::{AccountsChanged, AccountsModule, Provider};

pub(crate) const DATA_FOLDERS_V1: &str = "data-folders-v1";

const AFTER_RELEASE_NOTED: &str = "accounts.folder.after_release_noted";

const DATA_FOLDER_CHARS: u64 = 4096;

fn changeable(folders: &DataFolders, harness: HarnessId) -> Result<AccountFolder, BackendError> {
    if let Some(folder) = folders.account_folder(harness) {
        return Ok(folder);
    }
    Err(if folders.knows(harness) {
        BackendError::new(
            ErrorCode::BadRequest,
            format!(
                "{}'s data folder follows its own rule and can't be changed",
                harness.as_str()
            ),
        )
        .with_reason("folder_fixed")
    } else {
        BackendError::new(
            ErrorCode::BadRequest,
            format!("{} keeps no data folder here", harness.as_str()),
        )
        .with_reason("unknown_harness")
    })
}

fn folder_path(raw: &str, home: &Path) -> Result<PathBuf, BackendError> {
    let chars = raw.chars().count() as u64;
    if chars > DATA_FOLDER_CHARS {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "data_folder_chars",
                limit: DATA_FOLDER_CHARS,
                actual: chars,
            },
            "The folder path is too long:",
        ));
    }
    normalize(raw, home).ok_or_else(|| {
        BackendError::new(
            ErrorCode::BadRequest,
            "A data folder is an absolute path or one starting with ~/",
        )
        .with_reason("invalid_path")
    })
}

async fn inspect(folder: &AccountFolder, path: &Path) -> FolderInspection {
    let shown = path.display().to_string();
    let problem = |error| FolderInspection {
        path: shown.clone(),
        found: Vec::new(),
        error: Some(error),
    };
    match tokio::fs::metadata(path).await {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return problem(FolderProblem::NotADirectory),
        Err(_) => return problem(FolderProblem::NotFound),
    }
    let mut found = Vec::new();
    for marker in folder.markers {
        if tokio::fs::symlink_metadata(path.join(marker)).await.is_ok() {
            found.push((*marker).to_owned());
        }
    }
    FolderInspection {
        path: shown,
        error: found.is_empty().then_some(FolderProblem::NoMarkers),
        found,
    }
}

#[cfg(test)]
pub(crate) async fn release_folder(
    pool: &Pool,
    held: &AccountsGuard,
    old: &Path,
) -> Result<(), AccountsError> {
    let noted = note_release(pool, held, old).await?;
    finish_release(pool, noted).await
}

struct NotedRelease(Vec<(Provider, OpId, Vec<JournalEntry>)>);

async fn note_release(
    pool: &Pool,
    _held: &AccountsGuard,
    old: &Path,
) -> Result<NotedRelease, AccountsError> {
    let mut noted = Vec::new();
    for provider in Provider::OAUTH {
        let leaving: Vec<Place> = places(&pool.env, provider)
            .await?
            .into_iter()
            .filter(|place| place.path == old)
            .collect();
        let records = pool.records(provider).await?;
        let mut released = Vec::new();
        for place in &leaving {
            let unreadable = |_| AccountsError::PlaceUnreadable {
                message: format!(
                    "Cannot tell which login {} holds: it could not be read; fix it before \
                     changing the folder",
                    pool.label(provider, &place.id)
                ),
            };
            let target = slot(&pool.env, provider, &place.id, &records)?;
            let login = target
                .read()
                .await
                .map_err(AccountsError::from)
                .map_err(unreadable)?;
            let Some(login) = login else {
                if target
                    .unnamed_login()
                    .await
                    .map_or(true, |login| login.is_some())
                {
                    return Err(AccountsError::PlaceUnreadable {
                        message: format!(
                            "Cannot tell which account the login in {} belongs to until the next \
                             account pass names it; try again then",
                            pool.label(provider, &place.id)
                        ),
                    });
                }
                continue;
            };
            if matches!(login, Credential::Token { .. }) {
                continue;
            }
            for record in &records {
                if matches(record, &login).map_err(unreadable)? {
                    released.push((place.id.clone(), record.clone()));
                    break;
                }
            }
        }
        if released.is_empty() {
            continue;
        }
        let mut entries = Vec::new();
        for (place_id, record) in released {
            let (held, unknown) = pool.places_state(provider, &record).await?;
            let elsewhere = held
                .iter()
                .chain(&unknown)
                .any(|id| leaving.iter().all(|place| &place.id != id));
            let named_by_mark = provider == Provider::Claude && place_id.starts_with('@');
            entries.push(JournalEntry::Released {
                place_id,
                account_id: record.id,
                leaves_pool: !elsewhere && !named_by_mark,
            });
        }
        let journaled: Vec<JournalPlace> = leaving
            .iter()
            .map(|place| JournalPlace {
                place_id: place.id.clone(),
                path: place.path.to_string_lossy().into_owned(),
            })
            .collect();
        let op = pool
            .journal
            .begin(OperationKind::DataFolder, provider, &journaled)
            .await?;
        for entry in &entries {
            pool.journal.note(&op, entry.clone()).await?;
        }
        noted.push((provider, op, entries));
    }
    let _ = tokio::task::spawn_blocking(|| testing::pause(AFTER_RELEASE_NOTED)).await;
    Ok(NotedRelease(noted))
}

async fn finish_release(pool: &Pool, noted: NotedRelease) -> Result<(), AccountsError> {
    for (provider, op, entries) in noted.0 {
        for entry in entries {
            if let JournalEntry::Released {
                account_id,
                leaves_pool,
                ..
            } = entry
            {
                pool.release(provider, &account_id, leaves_pool).await?;
            }
        }
        pool.journal.finish(&op).await?;
    }
    Ok(())
}

async fn abandon_release(pool: &Pool, noted: NotedRelease) -> Result<(), AccountsError> {
    for (_, op, _) in noted.0 {
        pool.journal.finish(&op).await?;
    }
    Ok(())
}

fn problem_reason(problem: FolderProblem) -> &'static str {
    match problem {
        FolderProblem::NotFound => "not_found",
        FolderProblem::NotADirectory => "not_a_directory",
        FolderProblem::NoMarkers => "no_markers",
        FolderProblem::Unknown => "unknown",
    }
}

impl AccountsModule {
    async fn set_data_folder(
        &self,
        harness: HarnessId,
        path: Option<String>,
    ) -> Result<ProviderDataFolder, BackendError> {
        let pool = self.ops.pool();
        let folders = &pool.env.folders;
        let rule = changeable(folders, harness)?;
        let target = match &path {
            Some(raw) => Some(folder_path(raw, folders.home())?),
            None => None,
        };
        let guard = self.ops.lock().lock().await;
        let in_effect = folders.effective(harness);
        let asked = target.as_ref().map(|target| target.display().to_string());
        if let Some(in_effect) = &in_effect
            && folders.effective_with(harness, asked.as_deref()).as_ref() == Some(in_effect)
        {
            return Ok(ProviderDataFolder {
                path: in_effect.path.display().to_string(),
                native: in_effect.native,
            });
        }
        if !pool.journal.pending().await?.is_empty() {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                "An interrupted account change is still being settled; change the folder once \
                 it is",
            )
            .with_reason("accounts_recovering"));
        }
        let Some(current) = folders.effective(harness).map(|folder| folder.path) else {
            return Err(BackendError::new(
                ErrorCode::Internal,
                "the data folder has no rule",
            ));
        };
        let fence = pool
            .occupancy
            .leases()
            .fence(std::slice::from_ref(&current))
            .await?;
        if fence.occupants().iter().all(|occupant| occupant.catalog) {
            pool.occupancy
                .stop(std::slice::from_ref(&current), false)
                .await?;
        }
        let owners: BTreeSet<String> = fence
            .occupants()
            .into_iter()
            .map(|occupant| occupant.key)
            .collect();
        if !owners.is_empty() {
            let count = owners.len();
            return Err(BackendError::new(
                ErrorCode::Conflict,
                format!(
                    "{count} running {} {}; stop {} first",
                    if count == 1 {
                        "process uses"
                    } else {
                        "processes use"
                    },
                    current.display(),
                    if count == 1 { "it" } else { "them" },
                ),
            )
            .with_reason("folder_in_use"));
        }
        if let Some(target) = &target {
            let inspected = inspect(&rule, target).await;
            if let Some(problem) = inspected.error {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    format!(
                        "{} isn't {}'s data folder ({})",
                        target.display(),
                        harness.as_str(),
                        problem_reason(problem)
                    ),
                )
                .with_reason(problem_reason(problem)));
            }
        }
        let noted = match self.ops.manager().require(&guard) {
            Ok(()) => Some(note_release(pool, &guard, &current).await?),
            Err(_) => None,
        };
        let mut configured = folders.configured_all();
        match &target {
            Some(target) => {
                configured.insert(harness, target.display().to_string());
            }
            None => {
                configured.remove(&harness);
            }
        }
        if let Err(error) = self
            .settings
            .set(SettingChange::ProvidersDataFolders(configured))
            .await
        {
            if let Some(noted) = noted {
                abandon_release(pool, noted).await?;
            }
            return Err(error);
        }
        for provider in Provider::OAUTH {
            if provider.harness() == harness {
                self.ops
                    .invalidate_usage(
                        provider,
                        &[minicode_harness::admission::NATIVE_PLACE.to_owned()],
                        false,
                    )
                    .await;
            } else if matches!(provider, Provider::Claude | Provider::Codex)
                && pool
                    .env
                    .harnesses
                    .get(harness)
                    .and_then(|descriptor| descriptor.login_place)
                    == Some(super::places::PI)
            {
                self.ops
                    .invalidate_usage(provider, &[super::places::PI.to_owned()], false)
                    .await;
            }
        }
        if let Some(noted) = noted {
            finish_release(pool, noted).await?;
        }
        drop(fence);
        for provider in Provider::OAUTH {
            self.events.publish(AccountsChanged {
                provider: provider.harness(),
            });
        }
        let now = folders
            .effective(harness)
            .ok_or_else(|| BackendError::new(ErrorCode::Internal, "the data folder has no rule"))?;
        Ok(ProviderDataFolder {
            path: now.path.display().to_string(),
            native: now.native,
        })
    }

    async fn inspect_folder(
        &self,
        harness: HarnessId,
        path: &str,
    ) -> Result<FolderInspection, BackendError> {
        let folders = &self.ops.pool().env.folders;
        let rule = changeable(folders, harness)?;
        let path = folder_path(path, folders.home())?;
        Ok(inspect(&rule, &path).await)
    }
}

pub(crate) fn folders_api(api: &mut Registrar<AccountsModule>) {
    api.capability(DATA_FOLDERS_V1);
    api.method::<ProvidersSetDataFolder, _, _>(|m, _ctx, params| async move {
        m.set_data_folder(params.harness, params.path).await
    });
    api.method::<ProvidersInspectFolder, _, _>(|m, _ctx, params| async move {
        m.inspect_folder(params.harness, &params.path).await
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const PI: AccountFolder = AccountFolder {
        env: "PI_CODING_AGENT_DIR",
        default_rel: ".pi/agent",
        first_of_list: false,
        place_env: &[],
        markers: &["auth.json", "settings.json"],
    };

    #[tokio::test]
    async fn data_folders_inspection_names_why_a_folder_isnt_the_clis() {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("missing");
        assert_eq!(
            inspect(&PI, &missing).await.error,
            Some(FolderProblem::NotFound)
        );
        let file = root.path().join("file");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(
            inspect(&PI, &file).await.error,
            Some(FolderProblem::NotADirectory)
        );
        assert_eq!(
            inspect(&PI, root.path()).await.error,
            Some(FolderProblem::NoMarkers)
        );
        std::fs::write(root.path().join("settings.json"), "{}").unwrap();
        let found = inspect(&PI, root.path()).await;
        assert_eq!(
            (found.error, found.found),
            (None, vec!["settings.json".to_owned()])
        );
    }

    #[test]
    fn data_folders_paths_are_bounded_and_absolute() {
        let home = Path::new("/home/u");
        let long = format!("/{}", "a".repeat(4096));
        let error = folder_path(&long, home).unwrap_err();
        assert!(
            error
                .message
                .ends_with("data_folder_chars=4096, asked for 4097"),
            "{}",
            error.message
        );
        assert_eq!(
            folder_path("work", home).unwrap_err().reason.as_deref(),
            Some("invalid_path")
        );
        assert_eq!(
            folder_path("~/pi", home).unwrap(),
            PathBuf::from("/home/u/pi")
        );
    }
}
