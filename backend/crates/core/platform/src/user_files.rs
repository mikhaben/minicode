use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File, Metadata, Permissions};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use rustix::fs::{CWD, RenameFlags};

use crate::{EXCHANGE_UNSUPPORTED, NO_REPLACE_UNSUPPORTED};

pub fn file_mode(user_umask: u32) -> u32 {
    0o666 & !user_umask
}

pub(crate) fn dir_mode(user_umask: u32) -> u32 {
    0o777 & !user_umask
}

pub fn mode(meta: &Metadata) -> u32 {
    meta.mode() & 0o7777
}

fn set_file_mode(file: &File, mode: u32) -> io::Result<()> {
    file.set_permissions(Permissions::from_mode(mode))
}

pub fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    fs::set_permissions(path, Permissions::from_mode(mode))
}

pub fn create_new_file(path: &Path, mode: u32) -> io::Result<File> {
    let file = crate::fs::create_private_file(path)?;
    set_file_mode(&file, mode)?;
    Ok(file)
}

pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    match rustix::fs::renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        Err(errno) if NO_REPLACE_UNSUPPORTED.contains(&errno.raw_os_error()) => {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "this file system cannot rename without replacing: {}",
                    io::Error::from(errno)
                ),
            ))
        }
        Err(errno) => Err(errno.into()),
    }
}

pub fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    match rustix::fs::renameat_with(CWD, a, CWD, b, RenameFlags::EXCHANGE) {
        Ok(()) => Ok(()),
        Err(errno) if EXCHANGE_UNSUPPORTED.contains(&errno.raw_os_error()) => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!(
                "this file system cannot swap two files: {}",
                io::Error::from(errno)
            ),
        )),
        Err(errno) => Err(errno.into()),
    }
}

pub fn name_bytes(name: &OsStr) -> &[u8] {
    name.as_bytes()
}

pub fn name_from_bytes(bytes: &[u8]) -> &OsStr {
    OsStr::from_bytes(bytes)
}

pub fn owned_name(bytes: Vec<u8>) -> OsString {
    OsString::from_vec(bytes)
}

pub fn create_user_dirs(path: &Path, user_umask: u32) -> io::Result<()> {
    let mut missing = Vec::new();
    let mut current = path;
    loop {
        match fs::metadata(current) {
            Ok(meta) if meta.is_dir() => break,
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::NotADirectory,
                    format!("{} is not a folder", current.display()),
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                missing.push(current);
                match current.parent() {
                    Some(parent) => current = parent,
                    None => break,
                }
            }
            Err(error) => return Err(error),
        }
    }
    for dir in missing.into_iter().rev() {
        match DirBuilder::new().create(dir) {
            Ok(()) => set_mode(dir, dir_mode(user_umask))?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && dir.is_dir() => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

pub fn same_file(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

pub fn mtime_ms(meta: &Metadata) -> u64 {
    let ms = i128::from(meta.mtime()) * 1000 + i128::from(meta.mtime_nsec()) / 1_000_000;
    u64::try_from(ms.max(0)).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_parents_get_the_users_mode_and_existing_ones_keep_theirs() {
        let root = tempfile::tempdir().unwrap();
        set_mode(root.path(), 0o700).unwrap();
        let leaf = root.path().join("a/b/c");
        create_user_dirs(&leaf, 0o022).unwrap();
        for dir in ["a", "a/b", "a/b/c"] {
            let meta = fs::metadata(root.path().join(dir)).unwrap();
            assert_eq!(mode(&meta), 0o755, "{dir}");
        }
        assert_eq!(mode(&fs::metadata(root.path()).unwrap()), 0o700);
        create_user_dirs(&leaf, 0o022).unwrap();
    }

    #[test]
    fn a_no_replace_rename_never_replaces() {
        let root = tempfile::tempdir().unwrap();
        let (from, to) = (root.path().join("from"), root.path().join("to"));
        fs::write(&from, b"mine").unwrap();
        fs::write(&to, b"theirs").unwrap();
        let error = rename_no_replace(&from, &to).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert_eq!(fs::read(&from).unwrap(), b"mine");
        assert_eq!(fs::read(&to).unwrap(), b"theirs");
        fs::remove_file(&to).unwrap();
        fs::create_dir(&to).unwrap();
        let error = rename_no_replace(&from, &to).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        fs::remove_dir(&to).unwrap();
        rename_no_replace(&from, &to).unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"mine");
        assert!(!from.exists());
    }

    #[test]
    fn a_new_file_gets_its_mode_and_never_reuses_a_path() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("new");
        create_new_file(&path, 0o640).unwrap();
        assert_eq!(mode(&fs::metadata(&path).unwrap()), 0o640);
        let error = create_new_file(&path, 0o640).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn a_file_on_the_way_is_not_a_folder() {
        let root = tempfile::tempdir().unwrap();
        fs::write(root.path().join("file"), b"").unwrap();
        let error = create_user_dirs(&root.path().join("file/inner"), 0o022).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotADirectory);
    }
}
