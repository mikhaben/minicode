use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use minicode_platform::fs::open_regular;
use minicode_platform::fs::paths::canonical_path;
use minicode_platform::user_files::{rename_no_replace, same_file};

pub(super) fn find_registration(registry: &Path, worktree: &Path) -> io::Result<PathBuf> {
    let mut matched = None;
    for entry in fs::read_dir(registry)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() && points_to(&entry.path(), &entry.path(), worktree)? {
            if matched.is_some() {
                return Err(io::Error::other(
                    "Multiple Git worktree records name this folder",
                ));
            }
            matched = Some(entry.path());
        }
    }
    matched.ok_or_else(|| io::Error::other("The Git worktree record could not be verified"))
}

fn points_to(record: &Path, original: &Path, worktree: &Path) -> io::Result<bool> {
    Ok(read(record, "gitdir")?.is_some_and(|link| {
        canonical_path(&original.join(link.trim_end())) == canonical_path(&worktree.join(".git"))
    }))
}

fn read(record: &Path, name: &str) -> io::Result<Option<String>> {
    let Some(mut file) = open_regular(&record.join(name))? else {
        return Ok(None);
    };
    let mut value = String::new();
    file.read_to_string(&mut value)?;
    Ok(Some(value))
}

pub(super) fn forget_registration(
    record: &Path,
    worktree: &Path,
    branch_ref: &str,
    marker: Option<&str>,
) -> io::Result<()> {
    let metadata = fs::symlink_metadata(record)?;
    if !metadata.is_dir() {
        return Err(io::Error::other(
            "The Git worktree record is no longer a directory",
        ));
    }
    let root = record
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| io::Error::other("The Git worktree registry has no parent"))?
        .join(format!(".minicode-record-{}", uuid::Uuid::new_v4()));
    fs::DirBuilder::new().mode(0o700).create(&root)?;
    let parked = root.join("record");
    if let Err(error) = rename_no_replace(record, &parked) {
        let _ = fs::remove_dir(&root);
        return Err(error);
    }
    let verified = (|| {
        if !same_file(&metadata, &fs::symlink_metadata(&parked)?)
            || !points_to(&parked, record, worktree)?
            || read(&parked, "HEAD")?.as_deref().map(str::trim_end)
                != Some(&format!("ref: {branch_ref}"))
        {
            return Err(io::Error::other("The Git worktree record changed"));
        }
        require_absent(&parked.join("locked"), "The Git worktree record is locked")?;
        if let Some(marker) = marker {
            let name = format!("minicode-removal-{marker}");
            if read(&parked, &name)?.as_deref() != Some(marker) {
                return Err(io::Error::other(
                    "The reviewed Git worktree record was replaced",
                ));
            }
        } else {
            require_absent(
                worktree,
                "The working folder is present. Refresh and review it again.",
            )?;
        }
        Ok(())
    })();
    if let Err(error) = verified {
        rename_no_replace(&parked, record).map_err(|restore| {
            io::Error::other(format!(
                "{error}; Git record retained at {}: {restore}",
                parked.display()
            ))
        })?;
        let _ = fs::remove_dir(&root);
        return Err(error);
    }
    fs::remove_dir_all(&parked)?;
    let _ = fs::remove_dir(&root);
    Ok(())
}

pub(super) fn require_absent(path: &Path, present: &str) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(io::Error::other(present.to_owned())),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}
