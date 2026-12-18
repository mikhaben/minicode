use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rusqlite::{Connection, OptionalExtension, Row, params};

use minicode_platform::checkpoint_files::open_seen;
use minicode_platform::fs::{check_private, ensure_private_dir, sync_dir, write_atomic};
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::accounts::AccountIdentity;

use super::Provider;
use super::env::AccountsEnv;
use super::error::AccountsError;
use super::records::{Credential, HarnessMark, Record, RecordKind};
mod restriction;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SecretSlot {
    Credential,
    Tracked,
    Shell,
}

impl SecretSlot {
    fn file_name(self) -> &'static str {
        match self {
            SecretSlot::Credential => "credential.json",
            SecretSlot::Tracked => "tracked.json",
            SecretSlot::Shell => "shell.json",
        }
    }
}

#[derive(Clone)]
pub struct AccountStore {
    env: Arc<AccountsEnv>,
    store: Store,
}

const RECORD_COLUMNS: &str = "id, provider, kind, identity_key, identity, created_at, parked_at, \
     expires_at, token_place_ids, refresh_uncertain, refresh_retried, refreshed_at, op_id, \
     token_owner, token_fingerprint, harness_marks";

impl AccountStore {
    pub fn new(env: Arc<AccountsEnv>, store: Store) -> AccountStore {
        AccountStore { env, store }
    }

    pub(crate) async fn records(&self, provider: Provider) -> Result<Vec<Record>, AccountsError> {
        let sql = format!(
            "SELECT {RECORD_COLUMNS} FROM account_records WHERE provider = ?1 \
             ORDER BY created_at, id"
        );
        Ok(self
            .store
            .read(move |conn| {
                let mut statement = conn.prepare(&sql)?;
                let rows = statement.query_map([provider.as_str()], |row| Ok(decode(row)))?;
                let mut records = Vec::new();
                for row in rows {
                    records.push(row??);
                }
                Ok(records)
            })
            .await?)
    }

    pub(crate) async fn record(
        &self,
        provider: Provider,
        id: &str,
    ) -> Result<Option<Record>, AccountsError> {
        let id = id.to_owned();
        Ok(self
            .store
            .read(move |conn| read_record(conn, provider, &id))
            .await?)
    }

    pub(crate) async fn save(&self, record: &Record) -> Result<(), AccountsError> {
        let record = record.clone();
        Ok(self
            .store
            .write(move |tx| {
                let encode = |what: &str, value: Result<String, serde_json::Error>| {
                    value.map_err(|_| StoreError::Decode {
                        what: format!("{what} of account {}", record.id),
                    })
                };
                let identity = record
                    .identity
                    .as_ref()
                    .map(|identity| encode("the identity", serde_json::to_string(identity)))
                    .transpose()?;
                let places = encode(
                    "the token places",
                    serde_json::to_string(&record.token_place_ids),
                )?;
                let marks = encode(
                    "the harness marks",
                    serde_json::to_string(&record.harness_marks),
                )?;
                tx.execute(
                    &format!(
                        "INSERT INTO account_records ({RECORD_COLUMNS}) VALUES \
                         (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16) \
                         ON CONFLICT (id) DO UPDATE SET provider = excluded.provider, \
                         kind = excluded.kind, identity_key = excluded.identity_key, \
                         identity = excluded.identity, created_at = excluded.created_at, \
                         parked_at = excluded.parked_at, expires_at = excluded.expires_at, \
                         token_place_ids = excluded.token_place_ids, \
                         refresh_uncertain = excluded.refresh_uncertain, \
                         refresh_retried = excluded.refresh_retried, \
                         refreshed_at = excluded.refreshed_at, op_id = excluded.op_id, \
                         token_owner = excluded.token_owner, \
                         token_fingerprint = excluded.token_fingerprint, \
                         harness_marks = excluded.harness_marks"
                    ),
                    params![
                        record.id,
                        record.provider.as_str(),
                        record.kind.as_str(),
                        record.identity_key,
                        identity,
                        record.created_at,
                        record.parked_at,
                        record.expires_at,
                        places,
                        record.refresh_uncertain,
                        record.refresh_retried,
                        record.refreshed_at,
                        record.op_id,
                        record.token_owner,
                        record.token_fingerprint,
                        marks,
                    ],
                )?;
                Ok(())
            })
            .await?)
    }

    pub(crate) async fn remove(&self, provider: Provider, id: &str) -> Result<(), AccountsError> {
        let id = id.to_owned();
        Ok(self
            .store
            .write(move |tx| {
                tx.execute(
                    "DELETE FROM account_records WHERE provider = ?1 AND id = ?2",
                    params![provider.as_str(), id],
                )?;
                Ok(())
            })
            .await?)
    }

    pub(crate) async fn remove_usage(&self, source: String) -> Result<(), AccountsError> {
        Ok(self
            .store
            .write(move |tx| {
                tx.execute("DELETE FROM account_usage WHERE source = ?1", [source])?;
                Ok(())
            })
            .await?)
    }

    pub(crate) async fn read_secret(
        &self,
        provider: Provider,
        id: &str,
        slot: SecretSlot,
    ) -> Result<Option<Credential>, AccountsError> {
        let path = self.secret_path(provider, id, slot)?;
        let root = self.env.pool_root();
        blocking(move || {
            if !existing_private_folders(&root, &folder_of(&path, &root))? {
                return Ok(None);
            }
            read_credential(&path)
        })
        .await
    }

    pub(crate) async fn write_secret(
        &self,
        provider: Provider,
        id: &str,
        slot: SecretSlot,
        credential: &Credential,
    ) -> Result<(), AccountsError> {
        let path = self.secret_path(provider, id, slot)?;
        let root = self.env.pool_root();
        let bytes = serde_json::to_vec_pretty(credential).map_err(|_| AccountsError::Encode {
            what: format!("a credential of account {id}"),
        })?;
        blocking(move || {
            private_folders(&root, &folder_of(&path, &root))?;
            write_atomic(&path, &bytes).map_err(|error| AccountsError::io("write", &path, error))
        })
        .await
    }

    pub(crate) async fn clear_secret(
        &self,
        provider: Provider,
        id: &str,
        slot: SecretSlot,
    ) -> Result<(), AccountsError> {
        let path = self.secret_path(provider, id, slot)?;
        let root = self.env.pool_root();
        blocking(move || {
            if !existing_private_folders(&root, &folder_of(&path, &root))? {
                return Ok(());
            }
            remove_secret(&path)
        })
        .await
    }

    pub(crate) async fn account_ids(
        &self,
        provider: Provider,
    ) -> Result<Vec<String>, AccountsError> {
        let root = self.env.pool_root();
        let folder = root.join(provider.as_str());
        self.env.guard_pool(&folder)?;
        blocking(move || {
            if !existing_private_folders(&root, &folder)? {
                return Ok(Vec::new());
            }
            let entries =
                fs::read_dir(&folder).map_err(|error| AccountsError::io("read", &folder, error))?;
            let mut ids = Vec::new();
            for entry in entries {
                let entry = entry.map_err(|error| AccountsError::io("read", &folder, error))?;
                if let Some(name) = entry
                    .file_name()
                    .to_str()
                    .filter(|name| is_account_id(name))
                {
                    ids.push(name.to_owned());
                }
            }
            ids.sort();
            Ok(ids)
        })
        .await
    }

    pub(crate) async fn discard_tracked(&self) -> Result<(), AccountsError> {
        let root = self.env.pool_root();
        self.env.guard_pool(&root)?;
        blocking(move || {
            for provider in Provider::ALL {
                let folder = root.join(provider.as_str());
                if !existing_private_folders(&root, &folder)? {
                    continue;
                }
                let entries = fs::read_dir(&folder)
                    .map_err(|error| AccountsError::io("read", &folder, error))?;
                for entry in entries {
                    let entry = entry.map_err(|error| AccountsError::io("read", &folder, error))?;
                    if !entry.file_name().to_str().is_some_and(is_account_id) {
                        continue;
                    }
                    let account = entry.path();
                    let meta = fs::symlink_metadata(&account)
                        .map_err(|error| AccountsError::io("inspect", &account, error))?;
                    private_folder(&account, &meta)?;
                    remove_secret(&account.join(SecretSlot::Tracked.file_name()))?;
                }
            }
            Ok(())
        })
        .await
    }

    pub(crate) async fn write_backup_file(
        &self,
        provider: Provider,
        backup_id: &str,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<(), AccountsError> {
        let plain = Path::new(name).file_name() == Some(std::ffi::OsStr::new(name));
        if !is_account_id(backup_id) || !plain || name == "manifest.json" {
            return Err(AccountsError::Encode {
                what: format!("the backup file {name} of backup {backup_id}"),
            });
        }
        let root = self.env.pool_root();
        let path = root
            .join(provider.as_str())
            .join("backups")
            .join(backup_id)
            .join(name);
        self.env.guard_pool(&path)?;
        blocking(move || {
            private_folders(&root, &folder_of(&path, &root))?;
            write_atomic(&path, &bytes).map_err(|error| AccountsError::io("write", &path, error))
        })
        .await
    }

    fn secret_path(
        &self,
        provider: Provider,
        id: &str,
        slot: SecretSlot,
    ) -> Result<PathBuf, AccountsError> {
        if !is_account_id(id) {
            return Err(AccountsError::UnknownAccount { id: id.to_owned() });
        }
        let path = self
            .env
            .pool_root()
            .join(provider.as_str())
            .join(id)
            .join(slot.file_name());
        self.env.guard_pool(&path)?;
        Ok(path)
    }
}

fn folder_of(path: &Path, root: &Path) -> PathBuf {
    path.parent()
        .map_or_else(|| root.to_owned(), Path::to_owned)
}

fn chain<'a>(root: &Path, folder: &'a Path) -> Vec<&'a Path> {
    let mut chain = Vec::new();
    let mut current = Some(folder);
    while let Some(path) = current {
        chain.push(path);
        if path == root {
            break;
        }
        current = path.parent();
    }
    chain.reverse();
    chain
}

fn private_folder(path: &Path, meta: &fs::Metadata) -> Result<(), AccountsError> {
    if !meta.is_dir() {
        return Err(AccountsError::NotPrivate {
            path: path.to_owned(),
            detail: "it isn't a folder".to_owned(),
        });
    }
    check_private(path).map_err(|error| AccountsError::NotPrivate {
        path: path.to_owned(),
        detail: error.to_string(),
    })
}

fn existing_private_folders(root: &Path, folder: &Path) -> Result<bool, AccountsError> {
    for path in chain(root, folder) {
        match fs::symlink_metadata(path) {
            Ok(meta) => private_folder(path, &meta)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(AccountsError::io("inspect", path, error)),
        }
    }
    Ok(true)
}

fn remove_secret(path: &Path) -> Result<(), AccountsError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => remove_synced(path),
        Ok(_) => Err(AccountsError::NotPrivate {
            path: path.to_owned(),
            detail: "it isn't a regular file".to_owned(),
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(AccountsError::io("inspect", path, error)),
    }
}

pub(crate) fn is_account_id(id: &str) -> bool {
    uuid::Uuid::parse_str(id).is_ok_and(|parsed| parsed.hyphenated().to_string() == id)
}

fn read_record(
    conn: &Connection,
    provider: Provider,
    id: &str,
) -> Result<Option<Record>, StoreError> {
    let sql =
        format!("SELECT {RECORD_COLUMNS} FROM account_records WHERE provider = ?1 AND id = ?2");
    conn.prepare(&sql)?
        .query_row(params![provider.as_str(), id], |row| Ok(decode(row)))
        .optional()?
        .transpose()
}

fn decode(row: &Row<'_>) -> Result<Record, StoreError> {
    let id: String = row.get(0)?;
    let bad = |what: &str| StoreError::Decode {
        what: format!("{what} of account {id}"),
    };
    let provider: String = row.get(1)?;
    let kind: String = row.get(2)?;
    let identity: Option<String> = row.get(4)?;
    let places: String = row.get(8)?;
    let marks: String = row.get(15)?;
    Ok(Record {
        provider: Provider::parse(&provider).ok_or_else(|| bad("the provider"))?,
        kind: RecordKind::parse(&kind).ok_or_else(|| bad("the kind"))?,
        identity_key: row.get(3)?,
        identity: identity
            .map(|identity| serde_json::from_str::<AccountIdentity>(&identity))
            .transpose()
            .map_err(|_| bad("the identity"))?,
        created_at: row.get(5)?,
        parked_at: row.get(6)?,
        expires_at: row.get(7)?,
        token_place_ids: serde_json::from_str(&places).map_err(|_| bad("the token places"))?,
        refresh_uncertain: row.get(9)?,
        refresh_retried: row.get(10)?,
        refreshed_at: row.get(11)?,
        op_id: row.get(12)?,
        token_owner: row.get(13)?,
        token_fingerprint: row.get(14)?,
        harness_marks: serde_json::from_str::<Vec<HarnessMark>>(&marks)
            .map_err(|_| bad("the harness marks"))?,
        id,
    })
}

fn read_credential(path: &Path) -> Result<Option<Credential>, AccountsError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(AccountsError::io("inspect", path, error)),
    };
    if !meta.is_file() {
        return Err(AccountsError::NotPrivate {
            path: path.to_owned(),
            detail: "it isn't a regular file".to_owned(),
        });
    }
    check_private(path).map_err(|error| AccountsError::NotPrivate {
        path: path.to_owned(),
        detail: error.to_string(),
    })?;
    let mut file = open_seen(path, &meta, false)
        .map_err(|error| AccountsError::io("open", path, error))?
        .ok_or_else(|| AccountsError::Unreadable {
            path: path.to_owned(),
        })?;
    let mut text = String::new();
    file.read_to_string(&mut text)
        .map_err(|_| AccountsError::Unreadable {
            path: path.to_owned(),
        })?;
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|_| AccountsError::Unreadable {
            path: path.to_owned(),
        })
}

fn private_folders(root: &Path, folder: &Path) -> Result<(), AccountsError> {
    for path in chain(root, folder) {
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
        private_folder(path, &meta)?;
        if created && let Some(parent) = path.parent() {
            sync_folder(parent)?;
        }
    }
    Ok(())
}

fn remove_synced(path: &Path) -> Result<(), AccountsError> {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(AccountsError::io("remove", path, error)),
    }
    match path.parent() {
        Some(parent) => sync_folder(parent),
        None => Ok(()),
    }
}

fn sync_folder(path: &Path) -> Result<(), AccountsError> {
    sync_dir(path).map_err(|error| AccountsError::io("sync", path, error))
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, AccountsError> + Send + 'static,
) -> Result<T, AccountsError> {
    tokio::task::spawn_blocking(work).await.map_err(|error| {
        AccountsError::io(
            "finish",
            PathBuf::new(),
            io::Error::other(error.to_string()),
        )
    })?
}
