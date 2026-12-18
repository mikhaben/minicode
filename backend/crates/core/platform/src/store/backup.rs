use super::{StoreError, backup_folder};
use rusqlite::Connection;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const KEEP: usize = 3;

#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("{0}")]
    Sqlite(#[from] rusqlite::Error),
}

pub(crate) fn before_migration(conn: &Connection, db: &Path) -> Result<(), StoreError> {
    copy(conn, db).map_err(|source| StoreError::Backup {
        path: db.to_owned(),
        source,
    })
}

fn list(folder: &Path) -> Result<Vec<(u128, PathBuf)>, std::io::Error> {
    let mut backups = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if let Some(ms) = entry
            .file_name()
            .to_str()
            .and_then(|name| {
                name.strip_prefix("host-")?
                    .strip_suffix("-before-migration.db")
            })
            .and_then(|ms| ms.parse::<u128>().ok())
            && entry.file_type()?.is_file()
        {
            backups.push((ms, entry.path()));
        }
    }
    backups.sort();
    Ok(backups)
}

fn copy(conn: &Connection, db: &Path) -> Result<(), BackupError> {
    copy_with(conn, db, std::fs::File::sync_all, crate::fs::sync_dir)
}

pub(super) fn copy_with(
    conn: &Connection,
    db: &Path,
    sync_file: impl FnOnce(&std::fs::File) -> std::io::Result<()>,
    sync_dir: impl Fn(&Path) -> std::io::Result<()>,
) -> Result<(), BackupError> {
    let folder = backup_folder(db);
    crate::fs::ensure_private_dir(&folder)?;
    crate::fs::check_private(&folder).map_err(std::io::Error::other)?;
    sync_dir(folder.parent().unwrap_or_else(|| Path::new(".")))?;
    for entry in fs::read_dir(&folder)? {
        let entry = entry?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(".host-backup-") && name.ends_with(".tmp"))
            && entry.file_type()?.is_file()
        {
            fs::remove_file(entry.path())?;
        }
    }
    let mut backups = list(&folder)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let ms = backups.last().map_or(now, |(last, _)| now.max(last + 1));
    let path = folder.join(format!("host-{ms}-before-migration.db"));
    let temp = folder.join(format!(".host-backup-{}.tmp", uuid::Uuid::new_v4()));
    let file = crate::fs::create_private_file(&temp)?;
    let result = (|| {
        let resolved = temp.canonicalize()?;
        let target = resolved
            .to_str()
            .ok_or_else(|| std::io::Error::other("backup path is not UTF-8"))?;
        conn.execute("VACUUM INTO ?1", [target])?;
        sync_file(&file)?;
        fs::rename(&temp, &path)?;
        sync_dir(&folder)?;
        backups.push((ms, path.clone()));
        let surplus = backups.len().saturating_sub(KEEP);
        for (_, old) in backups.into_iter().take(surplus) {
            fs::remove_file(old)?;
        }
        sync_dir(&folder)?;
        tracing::info!(event = "store.backup", subsystem = "store", path = %path.display(), "backed up the database before migrating");
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}
