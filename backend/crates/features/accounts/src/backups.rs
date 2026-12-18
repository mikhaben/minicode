use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use minicode_platform::fs::{check_private, ensure_private_dir, sync_dir, write_atomic};

use super::Provider;
use super::env::{AccountsEnv, pool_root_of};
use super::error::AccountsError;
use super::places::place_path;
use super::slots::{BackupFile, LoginSlot, stamp};

const MANIFEST: &str = "manifest.json";

pub const KEPT_PER_PLACE: usize = 3;

pub(crate) async fn backup(
    env: &AccountsEnv,
    provider: Provider,
    place_id: &str,
    slot: &dyn LoginSlot,
    action: &str,
    accounts: &[&str],
) -> Result<String, AccountsError> {
    let files = slot.snapshot().await?;
    backup_files(env, provider, place_id, files, action, accounts).await
}

pub(crate) async fn backup_files(
    env: &AccountsEnv,
    provider: Provider,
    place_id: &str,
    files: Vec<(String, BackupFile)>,
    action: &str,
    accounts: &[&str],
) -> Result<String, AccountsError> {
    let id = uuid::Uuid::new_v4().to_string();
    let root = env.pool_root();
    let dir = root.join(provider.as_str()).join("backups").join(&id);
    env.guard_pool(&dir)?;
    let mut secure_items = BTreeMap::new();
    for (name, file) in &files {
        if !plain_name(name) {
            return Err(AccountsError::Encode {
                what: format!("the backup file name {name}"),
            });
        }
        if let BackupFile::Keychain {
            service, account, ..
        } = file
        {
            let mut item = Map::new();
            item.insert("account".to_owned(), account.as_str().into());
            item.insert("service".to_owned(), service.as_str().into());
            secure_items.insert(name.clone(), Value::Object(item));
        }
    }
    let mut manifest = Map::new();
    let mut accounts = accounts.to_vec();
    accounts.sort_unstable();
    accounts.dedup();
    manifest.insert("accountIds".to_owned(), accounts.into());
    manifest.insert("action".to_owned(), action.into());
    manifest.insert("createdAt".to_owned(), stamp(env.clock.now_ms()).into());
    if !secure_items.is_empty() {
        manifest.insert(
            "keychainItems".to_owned(),
            Value::Object(secure_items.into_iter().collect()),
        );
    }
    let path = place_path(env, provider, place_id)?;
    manifest.insert("path".to_owned(), path.to_string_lossy().into());
    manifest.insert("placeId".to_owned(), place_id.into());
    manifest.insert("provider".to_owned(), provider.as_str().into());
    manifest.insert("version".to_owned(), 1.into());
    let mut text = serde_json::to_string_pretty(&Value::Object(manifest)).map_err(|_| {
        AccountsError::Encode {
            what: format!("the manifest of backup {id}"),
        }
    })?;
    text.push('\n');
    let mut writes: Vec<(String, String)> = files
        .into_iter()
        .map(|(name, file)| {
            let bytes = match file {
                BackupFile::Text(text) => text,
                BackupFile::Keychain { bytes, .. } => bytes,
            };
            (name, bytes)
        })
        .collect();
    writes.push((MANIFEST.to_owned(), text));
    tokio::task::spawn_blocking(move || {
        private_folders(&root, &dir)?;
        for (name, bytes) in writes {
            let path = dir.join(name);
            write_atomic(&path, bytes.as_bytes())
                .map_err(|error| AccountsError::io("write", &path, error))?;
        }
        Ok::<(), AccountsError>(())
    })
    .await
    .map_err(|error| {
        AccountsError::io(
            "finish",
            PathBuf::new(),
            io::Error::other(error.to_string()),
        )
    })??;
    Ok(id)
}

fn plain_name(name: &str) -> bool {
    name != MANIFEST && Path::new(name).file_name() == Some(OsStr::new(name))
}

fn private_folders(root: &Path, folder: &Path) -> Result<(), AccountsError> {
    let mut chain = vec![folder];
    let mut current = folder;
    while current != root {
        match current.parent() {
            Some(parent) => {
                chain.push(parent);
                current = parent;
            }
            None => break,
        }
    }
    for path in chain.into_iter().rev() {
        let created = match fs::symlink_metadata(path) {
            Ok(_) => false,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                ensure_private_dir(path)
                    .map_err(|error| AccountsError::io("create", path, error))?;
                true
            }
            Err(error) => return Err(AccountsError::io("inspect", path, error)),
        };
        let meta = fs::symlink_metadata(path)
            .map_err(|error| AccountsError::io("inspect", path, error))?;
        if !meta.is_dir() {
            return Err(AccountsError::NotPrivate {
                path: path.to_owned(),
                detail: "it isn't a folder".to_owned(),
            });
        }
        check_private(path).map_err(|error| AccountsError::NotPrivate {
            path: path.to_owned(),
            detail: error.to_string(),
        })?;
        if created && let Some(parent) = path.parent() {
            sync_dir(parent).map_err(|error| AccountsError::io("sync", parent, error))?;
        }
    }
    Ok(())
}

struct Listed {
    dir: PathBuf,
    place_id: String,
    created_ms: i64,
    accounts: Vec<String>,
}

fn listed(folder: &Path) -> io::Result<Vec<Listed>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut backups = Vec::new();
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let dir = entry.path();
        let Ok(text) = fs::read_to_string(dir.join(MANIFEST)) else {
            continue;
        };
        let Ok(manifest) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let (Some(place_id), Some(created_ms)) = (
            manifest["placeId"].as_str(),
            manifest["createdAt"]
                .as_str()
                .and_then(|at| at.parse::<jiff::Timestamp>().ok()),
        ) else {
            continue;
        };
        let accounts = manifest["accountIds"]
            .as_array()
            .map(|ids| {
                ids.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        backups.push(Listed {
            dir,
            place_id: place_id.to_owned(),
            created_ms: created_ms.as_millisecond(),
            accounts,
        });
    }
    Ok(backups)
}

fn remove(dir: &Path) -> io::Result<()> {
    match fs::remove_dir_all(dir) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

pub(crate) async fn forget(
    env: &AccountsEnv,
    provider: Provider,
    account_id: &str,
    kept: Vec<String>,
) -> Result<(), AccountsError> {
    let folder = env.pool_root().join(provider.as_str()).join("backups");
    env.guard_pool(&folder)?;
    let account_id = account_id.to_owned();
    tokio::task::spawn_blocking(move || {
        let backups = listed(&folder).map_err(|error| AccountsError::io("list", &folder, error))?;
        let mut removed = false;
        for backup in backups {
            let holds = backup.accounts.contains(&account_id);
            if holds && !backup.accounts.iter().any(|id| kept.contains(id)) {
                remove(&backup.dir)
                    .map_err(|error| AccountsError::io("remove", &backup.dir, error))?;
                removed = true;
            }
        }
        if removed {
            sync_dir(&folder).map_err(|error| AccountsError::io("sync", &folder, error))?;
        }
        Ok(())
    })
    .await
    .map_err(|error| {
        AccountsError::io(
            "finish",
            PathBuf::new(),
            io::Error::other(error.to_string()),
        )
    })?
}

#[derive(Debug, Default)]
pub struct Pruned {
    pub removed: u64,
    pub failed: u64,
}

pub fn prune(data_dir: &Path) -> Pruned {
    let mut pruned = Pruned::default();
    let Ok(providers) = fs::read_dir(pool_root_of(data_dir)) else {
        return pruned;
    };
    for provider in providers.filter_map(Result::ok) {
        if !provider.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let Ok(backups) = listed(&provider.path().join("backups")) else {
            pruned.failed += 1;
            continue;
        };
        let mut places: BTreeMap<String, Vec<Listed>> = BTreeMap::new();
        for backup in backups {
            places
                .entry(backup.place_id.clone())
                .or_default()
                .push(backup);
        }
        for mut backups in places.into_values() {
            backups.sort_by(|a, b| (b.created_ms, &b.dir).cmp(&(a.created_ms, &a.dir)));
            for backup in backups.into_iter().skip(KEPT_PER_PLACE) {
                match remove(&backup.dir) {
                    Ok(()) => pruned.removed += 1,
                    Err(_) => pruned.failed += 1,
                }
            }
        }
    }
    pruned
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_harness::admission::NATIVE_PLACE;

    fn auth() -> (String, BackupFile) {
        ("auth.json".to_owned(), BackupFile::Text("{}".to_owned()))
    }

    #[test]
    fn a_backup_cut_short_is_never_listed_so_prune_keeps_every_complete_one() {
        if !crate::tests::rooted(
            "backups::tests::a_backup_cut_short_is_never_listed_so_prune_keeps_every_complete_one",
        ) {
            return;
        }
        crate::tests::runtime().block_on(async {
            let fixture = crate::tests::fixture();
            let env = &fixture.env;
            let mut complete = Vec::new();
            for _ in 0..KEPT_PER_PLACE {
                let id = backup_files(
                    env,
                    Provider::Codex,
                    NATIVE_PLACE,
                    vec![auth()],
                    "park",
                    &[],
                )
                .await
                .unwrap();
                complete.push(id);
            }
            let unwritable = ("x".repeat(300), BackupFile::Text("{}".to_owned()));
            backup_files(
                env,
                Provider::Codex,
                NATIVE_PLACE,
                vec![auth(), unwritable],
                "park",
                &[],
            )
            .await
            .unwrap_err();
            let folder = env.pool_root().join("codex/backups");
            assert_eq!(
                std::fs::read_dir(&folder).unwrap().count(),
                KEPT_PER_PLACE + 1
            );
            let mut listed: Vec<String> = listed(&folder)
                .unwrap()
                .into_iter()
                .map(|backup| {
                    backup
                        .dir
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect();
            listed.sort();
            complete.sort();
            assert_eq!(listed, complete, "the backup cut short is listed");
            let pruned = prune(&fixture.data);
            assert_eq!((pruned.removed, pruned.failed), (0, 0));
            for id in &complete {
                assert!(folder.join(id).join(MANIFEST).exists(), "{id} was pruned");
            }
        });
    }
}
