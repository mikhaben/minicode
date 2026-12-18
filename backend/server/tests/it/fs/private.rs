use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::support::umask_022;
use minicode_platform::fs::{
    FileLock, FsError, check_private, create_private_file, ensure_private_dir, write_atomic,
};

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[test]
fn folders_and_files_are_created_private() {
    umask_022();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("data");
    let nested = root.join("server/run");
    ensure_private_dir(&nested).unwrap();
    ensure_private_dir(&nested).unwrap();
    for path in [&root, &root.join("server"), &nested] {
        assert_eq!(mode(path), 0o700, "{}", path.display());
        check_private(path).unwrap();
    }

    let endpoint = root.join("server/endpoint.json");
    fs::write(&endpoint, "an older, longer record").unwrap();
    assert_eq!(mode(&endpoint), 0o644);
    write_atomic(&endpoint, b"{}").unwrap();
    assert_eq!(fs::read(&endpoint).unwrap(), b"{}");
    assert!(!root.join("server/endpoint.json.tmp").exists());

    let created = root.join("server/blob");
    drop(create_private_file(&created).unwrap());
    let lock = root.join("server/lock");
    let _held = FileLock::acquire(&lock).unwrap();
    for path in [&endpoint, &created, &lock] {
        assert_eq!(mode(path), 0o600, "{}", path.display());
        check_private(path).unwrap();
    }
}

#[test]
fn a_folder_or_file_open_to_others_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("data");
    fs::create_dir(&folder).unwrap();
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    let file = temp.path().join("token");
    fs::write(&file, "secret").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();

    for (path, expected) in [(&folder, 0o755), (&file, 0o640)] {
        match check_private(path) {
            Err(FsError::InsecurePermissions { path: named, mode }) => {
                assert_eq!((&named, mode), (path, expected));
            }
            other => panic!("expected InsecurePermissions, got {other:?}"),
        }
    }
}

#[test]
fn a_symlinked_entry_is_refused() {
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("elsewhere");
    ensure_private_dir(&target).unwrap();
    let link = temp.path().join("link");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let file_link = temp.path().join("lock");
    std::os::unix::fs::symlink(target.join("lock"), &file_link).unwrap();

    match check_private(&link) {
        Err(FsError::Symlink { path }) => assert_eq!(path, link),
        other => panic!("expected Symlink, got {other:?}"),
    }
    assert!(FileLock::acquire(&file_link).is_err());
    assert!(create_private_file(&file_link).is_err());
    assert!(!target.join("lock").exists(), "a link was followed");
}

#[test]
fn modes_are_set_at_creation_never_afterward() {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../crates/core/platform/src/fs");
    for entry in fs::read_dir(&folder).unwrap() {
        let path = entry.unwrap().path();
        if path.file_name() == Some(std::ffi::OsStr::new("user_file.rs")) {
            continue;
        }
        let source = fs::read_to_string(&path).unwrap();
        let production = source.split("#[cfg(test)]").next().unwrap();
        for call in [".set_permissions(", "libc::chmod("] {
            assert!(
                !production.contains(call),
                "{} calls {call}",
                path.display()
            );
        }
    }
}
