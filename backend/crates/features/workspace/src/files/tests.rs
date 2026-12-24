use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use tokio_util::sync::CancellationToken;

use super::*;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{EnvMap, GuardConfig};
use minicode_platform::fs::paths::expand_home;
use minicode_platform::process::LoginEnvironment;

fn service_with_mask(home: &Path, user_umask: u32) -> FilesService {
    let git = GitRunner::with_user_umask(
        Arc::new(LoginEnvironment::new(None, true).with_inherited(EnvMap::default())),
        GuardConfig {
            guard_exe: PathBuf::from("minicode-host"),
            admission: None,
        },
        user_umask,
    )
    .unwrap();
    FilesService::new(git, home.to_owned())
}

fn service(home: &Path) -> FilesService {
    service_with_mask(home, 0o022)
}

fn s(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn wire(error: FilesError) -> BackendError {
    BackendError::from(error)
}

fn refused(error: FilesError, code: ErrorCode, reason: &str) -> BackendError {
    let error = wire(error);
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (code, Some(reason)),
        "{}",
        error.message
    );
    error
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn mode_of(path: &Path) -> u32 {
    minicode_platform::user_files::mode(&fs::symlink_metadata(path).unwrap())
}

fn save_probe(test: &str, points: &str) -> Option<tempfile::TempDir> {
    if std::env::var_os("MINICODE_SAVE_PROBE").is_some() {
        return None;
    }
    let root = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            &format!("files::tests::{test}"),
            "--exact",
            "--test-threads=1",
        ])
        .env("MINICODE_SAVE_PROBE", "1")
        .env("MINICODE_TEST", "1")
        .env("MINICODE_TEST_ROOT", root.path())
        .env("HOME", root.path())
        .env("MINICODE_TEST_PAUSE", points)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    Some(root)
}

fn save_pause_file(point: &str, kind: &str) -> PathBuf {
    PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap())
        .join("pause")
        .join(format!("{point}.{kind}"))
}

async fn save_reached(point: &str) {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !save_pause_file(point, "reached").exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

fn save_release(point: &str) {
    let file = save_pause_file(point, "release");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, "").unwrap();
}

#[tokio::test]
async fn overlapping_saves_with_one_preimage_have_only_one_winner() {
    if save_probe(
        "overlapping_saves_with_one_preimage_have_only_one_winner",
        "files.write.before_lock,files.write.after_read",
    )
    .is_some()
    {
        return;
    }
    let root = tempfile::tempdir_in(std::env::var_os("MINICODE_TEST_ROOT").unwrap()).unwrap();
    let path = root.path().join("file");
    fs::write(&path, "old").unwrap();
    let files = service(root.path());
    save_release("files.write.before_lock");
    let first = tokio::spawn({
        let files = files.clone();
        let path = s(&path);
        async move {
            files
                .write_text(&path, "first".into(), Some("old".into()))
                .await
        }
    });
    save_reached("files.write.after_read").await;
    fs::remove_file(save_pause_file("files.write.before_lock", "reached")).unwrap();
    let second = tokio::spawn({
        let files = files.clone();
        let path = s(&path);
        async move {
            files
                .write_text(&path, "second".into(), Some("old".into()))
                .await
        }
    });
    save_reached("files.write.before_lock").await;
    save_release("files.write.after_read");
    first.await.unwrap().unwrap();
    assert!(matches!(
        second.await.unwrap(),
        Err(FilesError::FileChanged)
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), "first");
    assert_eq!(names(root.path()), ["file"]);
}

#[tokio::test]
async fn external_write_after_initial_read_is_preserved_and_temp_removed() {
    if save_probe(
        "external_write_after_initial_read_is_preserved_and_temp_removed",
        "files.write.after_read",
    )
    .is_some()
    {
        return;
    }
    let root = tempfile::tempdir_in(std::env::var_os("MINICODE_TEST_ROOT").unwrap()).unwrap();
    let path = root.path().join("file");
    fs::write(&path, "old").unwrap();
    let pending = tokio::spawn({
        let files = service(root.path());
        let path = s(&path);
        async move {
            files
                .write_text(&path, "daemon".into(), Some("old".into()))
                .await
        }
    });
    save_reached("files.write.after_read").await;
    fs::write(&path, "external").unwrap();
    save_release("files.write.after_read");
    assert!(matches!(
        pending.await.unwrap(),
        Err(FilesError::FileChanged)
    ));
    assert_eq!(fs::read_to_string(&path).unwrap(), "external");
    assert_eq!(names(root.path()), ["file"]);
}

#[tokio::test]
async fn unguarded_new_file_save_overwrites_a_destination_created_while_staging() {
    if save_probe(
        "unguarded_new_file_save_overwrites_a_destination_created_while_staging",
        "files.write.after_read",
    )
    .is_some()
    {
        return;
    }
    let root = tempfile::tempdir_in(std::env::var_os("MINICODE_TEST_ROOT").unwrap()).unwrap();
    let path = root.path().join("file");
    let pending = tokio::spawn({
        let files = service(root.path());
        let path = s(&path);
        async move { files.write_text(&path, "daemon".into(), None).await }
    });
    save_reached("files.write.after_read").await;
    fs::write(&path, "appeared").unwrap();
    save_release("files.write.after_read");
    pending.await.unwrap().unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "daemon");
    assert_eq!(names(root.path()), ["file"]);
}

#[tokio::test]
async fn saves_to_different_paths_do_not_share_a_lane() {
    let root = tempfile::tempdir().unwrap();
    let first = root.path().join("first");
    let second = root.path().join("second");
    fs::write(&first, "old").unwrap();
    fs::write(&second, "old").unwrap();
    let files = service(root.path());
    let lane = Arc::new(tokio::sync::Mutex::new(()));
    files
        .saves
        .lock()
        .unwrap()
        .insert(first.canonicalize().unwrap(), Arc::downgrade(&lane));
    let held = lane.lock().await;
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        files.write_text(&s(&second), "second".into(), Some("old".into())),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(fs::read_to_string(&first).unwrap(), "old");
    assert_eq!(fs::read_to_string(&second).unwrap(), "second");
    drop(held);
}

#[tokio::test]
async fn stat_files_returns_mtime_for_existing_files_only() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("notes.md");
    fs::write(&path, "hi\n").unwrap();
    let files = service(root.path());
    let missing = root.path().join("gone.md");
    let stats = files
        .stat(vec![s(&path), s(&missing), s(root.path())])
        .await
        .unwrap();
    let modified = fs::metadata(&path)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    assert_eq!(stats[0].path, s(&path));
    assert_eq!(stats[0].mtime_ms, Some(modified));
    assert_eq!(stats[1].mtime_ms, None);
    assert_eq!(stats[2].mtime_ms, None);
    let error = wire(files.stat(vec![s(&path); 65]).await.unwrap_err());
    assert_eq!(error.code, ErrorCode::LimitExceeded);
    assert!(
        error.message.ends_with("max_stat_files=64, asked for 65"),
        "{}",
        error.message
    );
}

#[tokio::test]
async fn editor_text_files_round_trip_without_leaving_a_temporary_file() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("example.rs");
    fs::write(&path, "old\n").unwrap();
    minicode_platform::user_files::set_mode(&path, 0o640).unwrap();
    let files = service(root.path());
    files
        .write_text(&s(&path), "new\n".to_owned(), Some("old\n".to_owned()))
        .await
        .unwrap();
    assert_eq!(files.read_text(&s(&path)).await.unwrap(), "new\n");
    assert_eq!(names(root.path()), ["example.rs"]);
    assert_eq!(mode_of(&path), 0o640);
}

#[tokio::test]
async fn save_with_a_stale_expected_text_is_conflict_and_keeps_the_file() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("example.rs");
    fs::write(&path, "changed on the host\n").unwrap();
    let files = service(root.path());
    let error = files
        .write_text(&s(&path), "lost".to_owned(), Some("old\n".to_owned()))
        .await
        .unwrap_err();
    refused(error, ErrorCode::Conflict, "file_changed");
    assert_eq!(fs::read_to_string(&path).unwrap(), "changed on the host\n");
    assert_eq!(names(root.path()), ["example.rs"]);
}

#[tokio::test]
async fn atomic_save_follows_a_symlink_without_replacing_the_link() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("target");
    let link = root.path().join("alias");
    fs::write(&target, "old").unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    service(root.path())
        .write_text(&s(&link), "new".to_owned(), Some("old".to_owned()))
        .await
        .unwrap();
    assert_eq!(fs::read_to_string(&target).unwrap(), "new");
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(names(root.path()), ["alias", "target"]);
}

#[tokio::test]
async fn new_files_and_folders_get_the_users_mask() {
    let root = tempfile::tempdir().unwrap();
    let files = service_with_mask(root.path(), 0o027);
    let created = files
        .create(&s(root.path()), "a/b/new.txt", false)
        .await
        .unwrap();
    assert_eq!(mode_of(&created), 0o640);
    assert_eq!(mode_of(&root.path().join("a")), 0o750);
    assert_eq!(mode_of(&root.path().join("a/b")), 0o750);
    let folder = files.create(&s(root.path()), "folder", true).await.unwrap();
    assert_eq!(mode_of(&folder), 0o750);
    let saved = root.path().join("saved.txt");
    files
        .write_text(&s(&saved), "x".to_owned(), None)
        .await
        .unwrap();
    assert_eq!(mode_of(&saved), 0o640);
}

#[tokio::test]
async fn binary_reads_return_bytes_and_refuse_directories() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("shot.png");
    let bytes: [u8; 5] = [0x89, 80, 78, 71, 13];
    fs::write(&path, bytes).unwrap();
    let files = service(root.path());
    for purpose in [
        ReadPurpose::Preview,
        ReadPurpose::Attach,
        ReadPurpose::Media,
    ] {
        let chunk = files.read_bytes(&s(&path), purpose, 0, None).await.unwrap();
        assert_eq!(STANDARD.decode(&chunk.data).unwrap(), bytes);
        assert_eq!((chunk.offset, chunk.size, chunk.eof), (5, 5, true));
    }
    let error = files
        .read_bytes(&s(root.path()), ReadPurpose::Preview, 0, None)
        .await
        .unwrap_err();
    refused(error, ErrorCode::BadRequest, "not_a_file");
    let error = files
        .read_bytes(&s(&path), ReadPurpose::Preview, 6, None)
        .await
        .unwrap_err();
    refused(error, ErrorCode::BadRequest, "offset_past_end");
    let error = files
        .read_bytes(&s(&path), ReadPurpose::Unknown, 0, None)
        .await
        .unwrap_err();
    let error = refused(error, ErrorCode::BadRequest, "purpose_unknown");
    assert_eq!(error.message, "purpose must be preview, attach or media");
}

#[tokio::test]
async fn reads_within_a_folder_stay_inside_it() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    fs::create_dir_all(project.join("docs")).unwrap();
    fs::write(project.join("docs/logo.png"), b"png").unwrap();
    fs::write(root.path().join("secret.png"), b"secret").unwrap();
    std::os::unix::fs::symlink(root.path().join("secret.png"), project.join("link.png")).unwrap();
    let files = service(root.path());
    let within = Some(s(&project));
    for purpose in [ReadPurpose::Preview, ReadPurpose::Media] {
        let chunk = files
            .read_bytes(
                &s(&project.join("docs/../docs/logo.png")),
                purpose,
                0,
                within.as_deref(),
            )
            .await
            .unwrap();
        assert_eq!(STANDARD.decode(&chunk.data).unwrap(), b"png");
        for outside in [project.join("../secret.png"), project.join("link.png")] {
            let error = files
                .read_bytes(&s(&outside), purpose, 0, within.as_deref())
                .await
                .unwrap_err();
            refused(error, ErrorCode::BadRequest, "outside_folder");
        }
    }
}

#[tokio::test]
async fn read_bytes_chunks_join_to_the_file() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("image.bin");
    let bytes: Vec<u8> = (0..1_300_001u32).map(|n| (n % 251) as u8).collect();
    fs::write(&path, &bytes).unwrap();
    let files = service(root.path());
    let (mut offset, mut joined, mut chunks) = (0, String::new(), 0);
    loop {
        let chunk = files
            .read_bytes(&s(&path), ReadPurpose::Attach, offset, None)
            .await
            .unwrap();
        let length = chunk.offset - offset;
        assert!(length <= 512 * 1024, "{length}");
        assert_eq!(chunk.size, bytes.len() as u64);
        chunks += 1;
        joined.push_str(&chunk.data);
        offset = chunk.offset;
        if chunk.eof {
            break;
        }
        assert_eq!(length % 3, 0, "chunk {chunks} is {length} bytes");
    }
    assert_eq!(chunks, 3);
    assert_eq!(STANDARD.decode(joined).unwrap(), bytes);
}

#[tokio::test]
async fn inspect_paths_reports_files_and_directories() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("notes.md");
    fs::write(&path, "hello\n").unwrap();
    let infos = service(root.path())
        .inspect(vec![
            s(&path),
            s(root.path()),
            s(&root.path().join("missing")),
        ])
        .await
        .unwrap();
    assert_eq!(infos.len(), 2);
    assert_eq!(
        (infos[0].name.as_str(), infos[0].size, infos[0].is_dir),
        ("notes.md", 6, false)
    );
    assert_eq!(infos[1].path, s(root.path()));
    assert!(infos[1].is_dir);
}

#[tokio::test]
async fn rename_delete_and_copy_round_trip() {
    let root = tempfile::tempdir().unwrap();
    let files = service(root.path());
    let path = files
        .create(&s(root.path()), "notes.md", false)
        .await
        .unwrap();
    files
        .write_text(&s(&path), "hello".to_owned(), None)
        .await
        .unwrap();
    let renamed = files.rename(&s(&path), "nested/renamed.md").await.unwrap();
    assert_eq!(renamed, root.path().join("nested/renamed.md"));
    let copied = files
        .copy(&s(&renamed), &s(&root.path().join("nested")))
        .await
        .unwrap();
    assert_eq!(copied, root.path().join("nested/renamed copy.md"));
    assert_eq!(fs::read_to_string(&copied).unwrap(), "hello");
    let moved = files.move_to(&s(&renamed), &s(root.path())).await.unwrap();
    assert_eq!(moved, root.path().join("renamed.md"));
    files.delete(&s(&root.path().join("nested"))).await.unwrap();
    assert_eq!(names(root.path()), ["renamed.md"]);
}

#[tokio::test]
async fn copy_folder_gets_a_unique_name_and_rejects_paste_into_self() {
    let root = tempfile::tempdir().unwrap();
    let files = service(root.path());
    let dir = files.create(&s(root.path()), "folder", true).await.unwrap();
    fs::write(dir.join("a.txt"), "hi").unwrap();
    for expected in ["folder copy", "folder copy 2"] {
        let copied = files.copy(&s(&dir), &s(root.path())).await.unwrap();
        assert_eq!(copied, root.path().join(expected));
        assert_eq!(fs::read_to_string(copied.join("a.txt")).unwrap(), "hi");
    }
    let error = files.copy(&s(&dir), &s(&dir)).await.unwrap_err();
    let error = refused(error, ErrorCode::BadRequest, "into_itself");
    assert!(error.message.contains("into itself"));
    let alias = root.path().join("alias");
    std::os::unix::fs::symlink(&dir, &alias).unwrap();
    let error = files.copy(&s(&dir), &s(&alias)).await.unwrap_err();
    refused(error, ErrorCode::BadRequest, "into_itself");
}

#[tokio::test]
async fn a_failed_copy_removes_what_it_wrote() {
    let root = tempfile::tempdir().unwrap();
    let files = service(root.path());
    let dir = root.path().join("folder");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("a.txt"), "hi").unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(dir.join("s")).unwrap();
    let error = files.copy(&s(&dir), &s(root.path())).await.unwrap_err();
    refused(error, ErrorCode::BadRequest, "unsupported_file_type");
    assert_eq!(names(root.path()), ["folder"]);

    fs::remove_file(dir.join("s")).unwrap();
    std::os::unix::fs::symlink(&dir, dir.join("loop")).unwrap();
    let error = files.copy(&s(&dir), &s(root.path())).await.unwrap_err();
    refused(error, ErrorCode::BadRequest, "symlink_cycle");
    assert_eq!(names(root.path()), ["folder"]);
}

#[tokio::test]
async fn rename_changes_only_the_case() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("notes.md");
    fs::write(&path, "x").unwrap();
    let renamed = service(root.path())
        .rename(&s(&path), "Notes.md")
        .await
        .unwrap();
    assert_eq!(renamed, root.path().join("Notes.md"));
    assert_eq!(names(root.path()), ["Notes.md"]);
}

#[tokio::test]
async fn rename_and_move_refuse_existing_targets() {
    let root = tempfile::tempdir().unwrap();
    let files = service(root.path());
    for name in ["a.txt", "b.txt"] {
        fs::write(root.path().join(name), name).unwrap();
    }
    let a = root.path().join("a.txt");
    let error = files.rename(&s(&a), "b.txt").await.unwrap_err();
    refused(error, ErrorCode::Conflict, "path_exists");
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&a, &link).unwrap();
    let error = files.rename(&s(&link), "a.txt").await.unwrap_err();
    refused(error, ErrorCode::Conflict, "path_exists");
    assert_eq!(fs::read_to_string(&a).unwrap(), "a.txt");

    let dir = root.path().join("dir");
    fs::create_dir(&dir).unwrap();
    let error = files.rename(&s(&dir), "dir/inner").await.unwrap_err();
    refused(error, ErrorCode::BadRequest, "into_itself");
    fs::write(dir.join("a.txt"), "other").unwrap();
    let error = files.move_to(&s(&a), &s(&dir)).await.unwrap_err();
    refused(error, ErrorCode::Conflict, "path_exists");
    assert_eq!(files.move_to(&s(&a), &s(root.path())).await.unwrap(), a);
    let error = files.move_to(&s(&dir), &s(&dir)).await.unwrap_err();
    refused(error, ErrorCode::BadRequest, "into_itself");
    let error = files.move_to(&s(&a), &s(&a)).await.unwrap_err();
    refused(error, ErrorCode::BadRequest, "not_a_directory");
}

#[tokio::test]
async fn delete_removes_a_link_not_its_target() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("dir");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("kept"), "x").unwrap();
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&dir, &link).unwrap();
    let files = service(root.path());
    files.delete(&s(&link)).await.unwrap();
    assert_eq!(names(root.path()), ["dir"]);
    assert_eq!(names(&dir), ["kept"]);
    let error = files.delete(&s(&link)).await.unwrap_err();
    assert_eq!(wire(error).code, ErrorCode::NotFound);
}

#[tokio::test]
async fn list_dir_sorts_naturally_and_falls_back_to_the_name_parser_outside_git() {
    let root = tempfile::tempdir().unwrap();
    for name in [
        "chapter-100.md",
        "chapter-11.md",
        "chapter-09.md",
        "Chapter-2.md",
        "secret.txt",
        "a.log",
        ".DS_Store",
    ] {
        fs::write(root.path().join(name), "").unwrap();
    }
    fs::write(root.path().join(".gitignore"), "secret.txt\n*.log\n").unwrap();
    for name in ["volume-10", "volume-2"] {
        fs::create_dir(root.path().join(name)).unwrap();
    }
    std::os::unix::fs::symlink(root.path().join("volume-2"), root.path().join("linked")).unwrap();
    let entries = service(root.path())
        .list_dir(&s(root.path()))
        .await
        .unwrap();
    let listed: Vec<(&str, bool, bool)> = entries
        .iter()
        .map(|entry| (entry.name.as_str(), entry.is_dir, entry.ignored))
        .collect();
    assert_eq!(
        listed,
        [
            ("linked", true, false),
            ("volume-2", true, false),
            ("volume-10", true, false),
            (".gitignore", false, false),
            ("a.log", false, true),
            ("Chapter-2.md", false, false),
            ("chapter-09.md", false, false),
            ("chapter-11.md", false, false),
            ("chapter-100.md", false, false),
            ("secret.txt", false, true),
        ]
    );
    assert_eq!(entries[1].path, s(&root.path().join("volume-2")));
}

#[tokio::test]
async fn walk_skips_vendor_dirs_bundles_links_and_gitignore_names() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    for dir in ["src", "node_modules", "Some.app", "elsewhere"] {
        fs::create_dir_all(project.join(dir)).unwrap();
    }
    for file in [
        "app.ts",
        "src/main.ts",
        "node_modules/bad.js",
        "Some.app/Info.plist",
        "secret.txt",
        "elsewhere/x.ts",
    ] {
        fs::write(project.join(file), "x").unwrap();
    }
    fs::write(project.join(".gitignore"), "secret.txt\nelsewhere\n").unwrap();
    std::os::unix::fs::symlink(project.join("src"), project.join("linked")).unwrap();
    let (mut listed, truncated) = service(root.path())
        .list_project_files(&s(&project), &CancellationToken::new(), false)
        .await
        .unwrap();
    listed.sort();
    assert_eq!(listed, [".gitignore", "app.ts", "src/main.ts"]);
    assert!(!truncated);
}

#[tokio::test]
async fn a_cancelled_listing_is_cancelled() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("app.ts"), "x").unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let files = service(root.path());
    let error = files
        .list_project_files(&s(&project), &cancel, false)
        .await
        .unwrap_err();
    assert_eq!(wire(error).code, ErrorCode::Cancelled);
    let error =
        listing::walk(&project, root.path(), minicode_platform::host_os(), &cancel).unwrap_err();
    assert_eq!(wire(error).code, ErrorCode::Cancelled);
}

#[tokio::test]
async fn home_root_is_not_indexed() {
    let home = tempfile::tempdir().unwrap();
    fs::write(home.path().join("private.txt"), "x").unwrap();
    let files = service(home.path());
    let listed = files
        .list_project_files("~", &CancellationToken::new(), false)
        .await
        .unwrap();
    assert_eq!(listed, (Vec::new(), false));
}

#[tokio::test]
async fn project_files_report_truncated_past_20000() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    fs::create_dir(&project).unwrap();
    let files = service(root.path());
    for index in 0..MAX_PROJECT_FILES {
        fs::write(project.join(format!("f{index}")), "").unwrap();
    }
    let (listed, truncated) = files
        .list_project_files(&s(&project), &CancellationToken::new(), false)
        .await
        .unwrap();
    assert_eq!((listed.len(), truncated), (MAX_PROJECT_FILES, false));
    fs::write(project.join("one-more"), "").unwrap();
    let (listed, truncated) = files
        .list_project_files(&s(&project), &CancellationToken::new(), false)
        .await
        .unwrap();
    assert_eq!((listed.len(), truncated), (MAX_PROJECT_FILES, true));
}

#[tokio::test]
async fn local_limits_apply_to_every_file_transport() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("large");
    fs::write(&path, "a".repeat(1024 * 1024 + 1)).unwrap();
    let files = service(root.path());
    assert_eq!(
        files.read_text(&s(&path)).await.unwrap().len(),
        1024 * 1024 + 1
    );
    let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    let text_max = 8 * 1024 * 1024;
    file.set_len(text_max + 1).unwrap();
    let error = wire(files.read_text(&s(&path)).await.unwrap_err());
    assert_eq!(
        error.message,
        format!(
            "File is too large to edit (maximum 8 MB). max_text_file_bytes=8388608, asked for {}",
            text_max + 1
        )
    );
    for (purpose, max, message) in [
        (
            ReadPurpose::Preview,
            25 * 1024 * 1024,
            "File is too large to preview (maximum 25 MB). max_preview_bytes=26214400",
        ),
        (
            ReadPurpose::Attach,
            20 * 1024 * 1024,
            "File is too large to attach inline (maximum 20 MB). max_attachment_embed_bytes=20971520",
        ),
        (
            ReadPurpose::Media,
            256 * 1024 * 1024,
            "File is too large to preview (maximum 256 MB). max_media_bytes=268435456",
        ),
    ] {
        file.set_len(max).unwrap();
        files.read_bytes(&s(&path), purpose, 0, None).await.unwrap();
        file.set_len(max + 1).unwrap();
        let error = wire(
            files
                .read_bytes(&s(&path), purpose, 0, None)
                .await
                .unwrap_err(),
        );
        assert_eq!(error.code, ErrorCode::LimitExceeded);
        assert_eq!(error.message, format!("{message}, asked for {}", max + 1));
        let limit = error.limit.unwrap();
        assert_eq!((limit.max, limit.actual), (max, max + 1));
    }
    let error = wire(
        files
            .write_text(&s(&path), "x".repeat(text_max as usize + 1), None)
            .await
            .unwrap_err(),
    );
    assert_eq!(
        error.message,
        format!(
            "File is too large to save (maximum 8 MB). max_text_file_bytes=8388608, asked for {}",
            text_max + 1
        )
    );
}

#[tokio::test]
async fn read_text_refuses_invalid_utf8_and_nul_and_keeps_a_bom() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("lines.txt");
    let files = service(root.path());
    fs::write(&path, [0xffu8]).unwrap();
    let error = files.read_text(&s(&path)).await.unwrap_err();
    refused(error, ErrorCode::BadRequest, "not_utf8");
    fs::write(&path, "a\0b").unwrap();
    let error = files.read_text(&s(&path)).await.unwrap_err();
    refused(error, ErrorCode::BadRequest, "binary_file");
    fs::write(&path, "\u{feff}text\n").unwrap();
    assert_eq!(files.read_text(&s(&path)).await.unwrap(), "\u{feff}text\n");
}

#[tokio::test]
async fn paths_expand_home_and_must_be_absolute() {
    let home = Path::new("/home/fake");
    assert_eq!(expand_home("~", home), home);
    assert_eq!(expand_home("~/a", home), home.join("a"));
    assert_eq!(expand_home("~\\literal", home), Path::new("~\\literal"));
    assert_eq!(
        expand_home("/tmp/a\\b.txt", home),
        Path::new("/tmp/a\\b.txt")
    );
    let root = tempfile::tempdir().unwrap();
    let files = service(root.path());
    let error = files.read_text("relative.txt").await.unwrap_err();
    refused(error, ErrorCode::BadRequest, "path_not_absolute");
    let error = files.read_text("/a\0b").await.unwrap_err();
    refused(error, ErrorCode::BadRequest, "path_invalid");
    fs::write(root.path().join("notes"), "home").unwrap();
    assert_eq!(files.read_text("~/notes").await.unwrap(), "home");
}

#[tokio::test]
async fn media_reads_sparse_large_files_with_bounds_alignment_offsets_and_within() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    fs::create_dir(&project).unwrap();
    let files = service(root.path());

    let clip = project.join("clip.mp4");
    let over_preview = 25 * 1024 * 1024 + 1;
    let file = fs::File::create(&clip).unwrap();
    file.set_len(over_preview).unwrap();

    let preview_err = wire(
        files
            .read_bytes(&s(&clip), ReadPurpose::Preview, 0, None)
            .await
            .unwrap_err(),
    );
    assert_eq!(preview_err.code, ErrorCode::LimitExceeded);
    assert!(
        preview_err
            .message
            .ends_with("max_preview_bytes=26214400, asked for 26214401"),
        "{}",
        preview_err.message
    );

    let first = files
        .read_bytes(&s(&clip), ReadPurpose::Media, 0, Some(&s(&project)))
        .await
        .unwrap();
    assert_eq!(
        (first.offset, first.size, first.eof),
        (524_286, over_preview, false)
    );
    assert_eq!(first.offset % 3, 0);
    assert_eq!(STANDARD.decode(&first.data).unwrap().len(), 524_286);

    let middle_offset = 25 * 1024 * 1024 - 10;
    let tail = files
        .read_bytes(
            &s(&clip),
            ReadPurpose::Media,
            middle_offset,
            Some(&s(&project)),
        )
        .await
        .unwrap();
    assert_eq!(
        (tail.offset, tail.size, tail.eof),
        (over_preview, over_preview, true)
    );
    assert_eq!(STANDARD.decode(&tail.data).unwrap().len(), 11);

    let at_eof = files
        .read_bytes(&s(&clip), ReadPurpose::Media, over_preview, None)
        .await
        .unwrap();
    assert_eq!(
        (at_eof.offset, at_eof.size, at_eof.eof),
        (over_preview, over_preview, true)
    );
    assert!(at_eof.data.is_empty());

    let past_eof = files
        .read_bytes(&s(&clip), ReadPurpose::Media, over_preview + 1, None)
        .await
        .unwrap_err();
    refused(past_eof, ErrorCode::BadRequest, "offset_past_end");

    let media_max = 256 * 1024 * 1024;
    file.set_len(media_max).unwrap();
    let head = files
        .read_bytes(&s(&clip), ReadPurpose::Media, 0, None)
        .await
        .unwrap();
    assert_eq!(
        (head.offset, head.size, head.eof),
        (524_286, media_max, false)
    );
    let final_full_chunk = files
        .read_bytes(&s(&clip), ReadPurpose::Media, media_max - 524_288, None)
        .await
        .unwrap();
    assert_eq!(
        (
            final_full_chunk.offset,
            final_full_chunk.size,
            final_full_chunk.eof
        ),
        (media_max, media_max, true)
    );
    assert_eq!(
        STANDARD.decode(&final_full_chunk.data).unwrap().len(),
        524_288
    );

    let outside = root.path().join("outside.mp4");
    fs::File::create(&outside)
        .unwrap()
        .set_len(over_preview)
        .unwrap();
    let error = files
        .read_bytes(&s(&outside), ReadPurpose::Media, 0, Some(&s(&project)))
        .await
        .unwrap_err();
    refused(error, ErrorCode::BadRequest, "outside_folder");
}
