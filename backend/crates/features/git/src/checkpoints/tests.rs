use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;

use super::CheckpointError;
use super::service::resolve_cwd;
use super::store::{
    MAX_SNAPSHOT_BYTES, Manifest, Snap, State, Storage, repo_path, sha256, validate_id, worktree,
};
use minicode_platform::checkpoint_files::permission_bits;

fn mode(path: &Path) -> u32 {
    permission_bits(&fs::symlink_metadata(path).unwrap())
}

fn corrupt(error: CheckpointError) -> String {
    match error {
        CheckpointError::Corrupt(message) => message,
        other => panic!("expected a corrupt-storage error, got {other:?}"),
    }
}

fn place(dir: &Path) -> (Storage, std::path::PathBuf) {
    let work = dir.join("work");
    fs::create_dir(&work).unwrap();
    (Storage::new(&dir.join("data")), work)
}

#[test]
fn ids_and_paths_refuse_escapes() {
    for id in ["../x", "", "a/b", "a\\b", "a.b"] {
        assert!(
            matches!(validate_id(id), Err(CheckpointError::InvalidSession)),
            "{id}"
        );
    }
    validate_id("Session_1-a").unwrap();
    for path in ["", "/abs", "a/../b", "./a", "a//b", "a/.", "nul\0"] {
        assert!(
            matches!(repo_path(path), Err(CheckpointError::InvalidPath)),
            "{path:?}"
        );
    }
    assert_eq!(repo_path(" dir\\a.txt ").unwrap(), " dir\\a.txt ");
    assert_eq!(repo_path("C:/x").unwrap(), "C:/x");
    let home = Path::new("/home/u");
    assert!(matches!(
        resolve_cwd("~", home),
        Err(CheckpointError::InvalidCwd(_))
    ));
    assert!(matches!(
        resolve_cwd(" ", home),
        Err(CheckpointError::InvalidCwd(_))
    ));
    assert!(matches!(
        resolve_cwd("relative", home),
        Err(CheckpointError::InvalidCwd(_))
    ));
    assert_eq!(
        resolve_cwd("~/p/./x/..", home).unwrap(),
        Path::new("/home/u/p")
    );
}

#[test]
fn a_changed_or_missing_blob_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let (storage, work) = place(dir.path());
    fs::write(work.join("a.txt"), b"before\n").unwrap();
    let snap = storage
        .save_cas("s1", &worktree(&work, "a.txt").unwrap())
        .unwrap();
    let blob = storage.root().join("s1/blobs").join(sha256(b"before\n"));
    assert_eq!(mode(&blob), 0o600);
    let stored = storage.stored("s1", "a.txt", &snap).unwrap();
    assert_eq!(stored.bytes(), b"before\n");

    fs::write(&blob, b"BEFORE\n").unwrap();
    let message = corrupt(storage.stored("s1", "a.txt", &snap).unwrap_err());
    assert!(message.contains("differs from its record"), "{message}");
    fs::write(&blob, b"before").unwrap();
    corrupt(storage.stored("s1", "a.txt", &snap).unwrap_err());
    fs::remove_file(&blob).unwrap();
    let message = corrupt(storage.stored("s1", "a.txt", &snap).unwrap_err());
    assert!(
        message.contains("Missing checkpoint snapshot for a.txt"),
        "{message}"
    );
}

#[test]
fn a_bad_manifest_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let (storage, work) = place(dir.path());
    let mut manifest = Manifest::new(work.display().to_string());
    manifest.before.insert("a.txt".to_owned(), Snap::Missing);
    storage.write("s1", &manifest).unwrap();
    assert_eq!(storage.read("s1").unwrap(), Some(manifest.clone()));
    assert_eq!(mode(&storage.root().join("s1/manifest.json")), 0o600);
    assert_eq!(mode(&storage.root().join("s1")), 0o700);

    let path = storage.root().join("s1/manifest.json");
    let mut escaping = manifest.clone();
    escaping
        .before
        .insert("../outside".to_owned(), Snap::Missing);
    fs::write(&path, serde_json::to_vec(&escaping).unwrap()).unwrap();
    assert!(matches!(
        storage.read("s1"),
        Err(CheckpointError::InvalidPath)
    ));

    let mut other = serde_json::to_value(&manifest).unwrap();
    other["version"] = 2.into();
    fs::write(&path, other.to_string()).unwrap();
    corrupt(storage.read("s1").unwrap_err());
    let mut extra = serde_json::to_value(&manifest).unwrap();
    extra["files"] = serde_json::json!({});
    fs::write(&path, extra.to_string()).unwrap();
    corrupt(storage.read("s1").unwrap_err());
    fs::write(&path, b"{\"version\":1,").unwrap();
    corrupt(storage.read("s1").unwrap_err());

    let mut many = manifest;
    many.touched = (0..=500).map(|n| format!("f{n}")).collect();
    fs::write(&path, serde_json::to_vec(&many).unwrap()).unwrap();
    let error = minicode_kernel::error::BackendError::from(storage.read("s1").unwrap_err());
    assert_eq!(error.code, minicode_kernel::error::ErrorCode::LimitExceeded);
    assert!(
        error
            .message
            .ends_with("max_snapshot_files=500, asked for 501"),
        "{}",
        error.message
    );
}

#[test]
fn links_inside_the_storage_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (storage, work) = place(dir.path());
    let outside = dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("manifest.json"), b"{}").unwrap();
    fs::create_dir_all(storage.root()).unwrap();
    symlink(&outside, storage.root().join("s1")).unwrap();
    corrupt(storage.read("s1").unwrap_err());
    corrupt(storage.forget("s1").unwrap_err());
    assert!(outside.join("manifest.json").exists());

    fs::write(work.join("a.txt"), b"x").unwrap();
    fs::create_dir_all(storage.root().join("s2")).unwrap();
    symlink(&outside, storage.root().join("s2/blobs")).unwrap();
    corrupt(
        storage
            .save_cas("s2", &worktree(&work, "a.txt").unwrap())
            .unwrap_err(),
    );
    assert!(!outside.join(sha256(b"x")).exists());

    fs::create_dir_all(storage.root().join("not.an.id")).unwrap();
    corrupt(storage.ids().unwrap_err());
}

#[test]
fn links_in_the_project_are_skipped_and_never_written_through() {
    let dir = tempfile::tempdir().unwrap();
    let (_, work) = place(dir.path());
    let outside = dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret"), b"secret").unwrap();
    symlink(outside.join("secret"), work.join("link")).unwrap();
    symlink(&outside, work.join("dir")).unwrap();
    assert_eq!(worktree(&work, "link").unwrap(), State::Skipped);
    assert_eq!(worktree(&work, "dir/secret").unwrap(), State::Skipped);
    assert_eq!(worktree(&work, "missing/a").unwrap(), State::Missing);
    assert_eq!(fs::read(outside.join("secret")).unwrap(), b"secret");

    let limit = usize::try_from(MAX_SNAPSHOT_BYTES).unwrap();
    fs::write(work.join("at-limit"), vec![b'x'; limit]).unwrap();
    fs::write(work.join("over-limit"), vec![b'x'; limit + 1]).unwrap();
    assert!(matches!(
        worktree(&work, "at-limit").unwrap(),
        State::Contents { .. }
    ));
    assert_eq!(worktree(&work, "over-limit").unwrap(), State::Skipped);
}
