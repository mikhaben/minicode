use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use futures::FutureExt;
use minicode_client::RawRequest;
use minicode_kernel::CommandId;
use minicode_kernel::error::BackendError;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::Method;
use minicode_protocol::workspace::{
    CreateParams, FileParams, FilePath, FilesCopy, FilesCreate, FilesListDir,
    FilesListProjectFiles, FilesMove, FilesReadBytes, FilesReadText, FilesRename, FilesStat,
    FilesWriteText, ReadBytesParams, ReadPurpose, RenameParams, StatParams, TransferParams,
    WriteTextParams,
};
use minicode_workspace::files::FilesService;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::fixtures::Repository;
use crate::flow::{Flow, create};
use crate::support::daemon::{DAEMON_WAIT, Daemon, DaemonOptions, TestClient, wait_for_file};
use crate::support::server_error;

const COPY_HELD: &str = "files.copy.before_write";

fn s(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn copy(from: &Path, dest_parent: &Path, command_id: &str) -> RawRequest {
    RawRequest {
        method: FilesCopy::NAME.to_owned(),
        params: json!({ "from": s(from), "destParent": s(dest_parent) }),
        command_id: Some(CommandId(command_id.to_owned())),
        env: None,
    }
}

fn copied(value: Value) -> String {
    serde_json::from_value::<FilePath>(value).unwrap().path
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

async fn write(client: &TestClient, path: &Path, content: &str, expected: Option<&str>) {
    client
        .call::<FilesWriteText>(WriteTextParams {
            path: s(path),
            content: content.to_owned(),
            expected: expected.map(str::to_owned),
        })
        .await
        .unwrap();
}

async fn read(client: &TestClient, path: &Path) -> String {
    client
        .call::<FilesReadText>(FileParams { path: s(path) })
        .await
        .unwrap()
        .content
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_file_flow_saves_reads_and_copies_through_the_daemon() {
    let daemon = Daemon::start(DaemonOptions {
        env: vec![("MINICODE_HARNESS_UMASK".to_owned(), "022".to_owned())],
    });
    let project = daemon.sandbox().root().join("project");
    std::fs::create_dir(&project).unwrap();
    let client = daemon.connect().await;

    let notes = project.join("notes.md");
    write(&client, &notes, "hello\n", None).await;
    assert_eq!(read(&client, &notes).await, "hello\n");
    let mode = std::fs::metadata(&notes).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o644, "the user's 022, not the daemon's 077");

    std::fs::write(&notes, "changed on the host\n").unwrap();
    let refused = server_error(
        client
            .call::<FilesWriteText>(WriteTextParams {
                path: s(&notes),
                content: "lost".to_owned(),
                expected: Some("hello\n".to_owned()),
            })
            .await,
    );
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::Conflict, Some("file_changed"))
    );
    assert_eq!(read(&client, &notes).await, "changed on the host\n");

    let alias = project.join("alias.md");
    std::os::unix::fs::symlink(&notes, &alias).unwrap();
    write(
        &client,
        &alias,
        "through the link\n",
        Some("changed on the host\n"),
    )
    .await;
    assert_eq!(
        std::fs::read_to_string(&notes).unwrap(),
        "through the link\n"
    );
    assert!(
        std::fs::symlink_metadata(&alias)
            .unwrap()
            .file_type()
            .is_symlink()
    );

    let first = copied(
        client
            .request(copy(&notes, &project, "copy-1"))
            .await
            .unwrap(),
    );
    assert_eq!(first, s(&project.join("notes copy.md")));
    let again = copied(
        client
            .request(copy(&notes, &project, "copy-1"))
            .await
            .unwrap(),
    );
    assert_eq!(again, first);
    let mismatch = server_error(client.request(copy(&notes, &alias, "copy-1")).await);
    assert_eq!(
        mismatch.reason.as_deref(),
        Some("command_signature_mismatch")
    );
    assert_eq!(names(&project), ["alias.md", "notes copy.md", "notes.md"]);

    let listed = client
        .call::<FilesListDir>(FileParams { path: s(&project) })
        .await
        .unwrap();
    let listed: Vec<&str> = listed
        .entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(listed, ["alias.md", "notes copy.md", "notes.md"]);

    let folder = client
        .call::<FilesCreate>(CreateParams {
            parent: s(&project),
            name: "docs/drafts".to_owned(),
            is_dir: true,
        })
        .await
        .unwrap();
    let mode = std::fs::metadata(&folder.path)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o755);
    let chunk = client
        .call::<FilesReadBytes>(ReadBytesParams {
            path: s(&notes),
            purpose: ReadPurpose::Preview,
            offset: None,
            within: None,
        })
        .await
        .unwrap();
    assert_eq!((chunk.offset, chunk.size, chunk.eof), (17, 17, true));
}

#[tokio::test(flavor = "multi_thread")]
async fn copy_does_not_hold_the_lane() {
    let flow = Flow::with_env(&[], &[("MINICODE_TEST_PAUSE", COPY_HELD)]);
    let pause = flow.daemon.sandbox().root().join("pause");
    let source = flow.project_dir.join("folder");
    std::fs::create_dir(&source).unwrap();
    std::fs::write(source.join("a.txt"), "a").unwrap();
    let client = flow.daemon.connect().await;

    let mut first = client
        .request(copy(&source, &flow.project_dir, "copy-1"))
        .boxed();
    assert!(futures::poll!(&mut first).is_pending());
    wait_for_file(&pause.join(format!("{COPY_HELD}.reached")));
    let mut again = client
        .request(copy(&source, &flow.project_dir, "copy-1"))
        .boxed();
    assert!(futures::poll!(&mut again).is_pending());

    let project = flow.open_project(&client).await;
    create(&client, "create-1", &project).await;
    assert!(
        futures::poll!(&mut first).is_pending(),
        "the copy ended before its release"
    );
    assert!(
        futures::poll!(&mut again).is_pending(),
        "the repeat ended before the copy's release"
    );

    std::fs::write(pause.join(format!("{COPY_HELD}.release")), b"").unwrap();
    let (first, again) = (copied(first.await.unwrap()), copied(again.await.unwrap()));
    assert_eq!(first, again);
    assert_eq!(first, s(&flow.project_dir.join("folder copy")));
    assert_eq!(names(&flow.project_dir), ["folder", "folder copy"]);
}

fn paused_daemon(points: &str) -> (Daemon, PathBuf, PathBuf) {
    let daemon = Daemon::start(DaemonOptions {
        env: vec![("MINICODE_TEST_PAUSE".to_owned(), points.to_owned())],
    });
    let pause = daemon.sandbox().root().join("pause");
    let project = daemon.sandbox().root().join("project");
    std::fs::create_dir(&project).unwrap();
    (daemon, pause, project)
}

fn wait_for_first(paths: &[PathBuf]) -> PathBuf {
    let deadline = Instant::now() + DAEMON_WAIT;
    loop {
        if let Some(found) = paths.iter().find(|path| path.exists()) {
            return found.clone();
        }
        assert!(
            Instant::now() < deadline,
            "none of {paths:?} appeared within {} s",
            DAEMON_WAIT.as_secs()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_for_removal(path: &Path) {
    let deadline = Instant::now() + DAEMON_WAIT;
    while path.exists() {
        assert!(
            Instant::now() < deadline,
            "{} was not removed within {} s",
            path.display(),
            DAEMON_WAIT.as_secs()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rename_and_move_refuse_a_target_created_after_the_check() {
    let (daemon, pause, project) =
        paused_daemon("files.rename.before_rename,files.move.before_rename");
    let client = daemon.connect().await;
    let mine = project.join("a.txt");
    std::fs::write(&mine, "mine").unwrap();
    let theirs = project.join("b.txt");
    let mut renaming = client
        .call::<FilesRename>(RenameParams {
            path: s(&mine),
            name: "b.txt".to_owned(),
        })
        .boxed();
    assert!(futures::poll!(&mut renaming).is_pending());
    wait_for_file(&pause.join("files.rename.before_rename.reached"));
    std::fs::write(&theirs, "theirs").unwrap();
    std::fs::write(pause.join("files.rename.before_rename.release"), b"").unwrap();
    let refused = server_error(renaming.await);
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::Conflict, Some("path_exists"))
    );
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "mine");
    assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "theirs");

    let dest = project.join("dest");
    std::fs::create_dir(&dest).unwrap();
    let mut moving = client
        .call::<FilesMove>(TransferParams {
            from: s(&mine),
            dest_parent: s(&dest),
        })
        .boxed();
    assert!(futures::poll!(&mut moving).is_pending());
    wait_for_file(&pause.join("files.move.before_rename.reached"));
    std::fs::write(dest.join("a.txt"), "theirs").unwrap();
    std::fs::write(pause.join("files.move.before_rename.release"), b"").unwrap();
    let refused = server_error(moving.await);
    assert_eq!(
        (refused.code, refused.reason.as_deref()),
        (ErrorCode::Conflict, Some("path_exists"))
    );
    assert_eq!(std::fs::read_to_string(&mine).unwrap(), "mine");
    assert_eq!(
        std::fs::read_to_string(dest.join("a.txt")).unwrap(),
        "theirs"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_fallback_walk_stops_it_between_entries() {
    let (daemon, pause, project) = paused_daemon("files.walk.entry,files.walk.done");
    for name in ["a.ts", "b.ts", "c.ts"] {
        std::fs::write(project.join(name), "x").unwrap();
    }
    let client = daemon.connect().await;
    let entry = pause.join("files.walk.entry.reached");
    let done = pause.join("files.walk.done.reached");
    let mut listing = client
        .request(RawRequest {
            method: FilesListProjectFiles::NAME.to_owned(),
            params: json!({ "cwd": s(&project) }),
            command_id: None,
            env: None,
        })
        .boxed();
    assert!(futures::poll!(&mut listing).is_pending());
    wait_for_file(&entry);
    drop(listing);
    client
        .call::<FilesStat>(StatParams { paths: Vec::new() })
        .await
        .unwrap();
    let release = pause.join("files.walk.entry.release");
    std::fs::write(&release, b"").unwrap();
    wait_for_removal(&release);
    assert_eq!(wait_for_first(&[done.clone(), entry.clone()]), done);
    assert!(!entry.exists(), "the cancelled walk reached another entry");
    std::fs::write(pause.join("files.walk.done.release"), b"").unwrap();
}

fn service(repository: &Repository) -> FilesService {
    FilesService::new(
        repository.runner.clone(),
        repository.sandbox.home().to_owned(),
    )
}

async fn ignored(files: &FilesService, dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = files
        .list_dir(&s(dir))
        .await
        .unwrap()
        .into_iter()
        .filter(|entry| entry.ignored)
        .map(|entry| entry.name)
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn list_dir_marks_ignored_with_git_semantics() {
    let repository = Repository::new().await;
    let root = &repository.root;
    std::fs::write(
        root.join(".gitignore"),
        "*.zzlog\n!keep.zzlog\n/zz-dist\nzz-build/\nnested/*.zztmp\n",
    )
    .unwrap();
    for name in ["a.zzlog", "keep.zzlog", "zz-build"] {
        std::fs::write(root.join(name), "x").unwrap();
    }
    for dir in ["zz-dist", "src/zz-dist", "nested"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    std::fs::write(root.join("nested/x.zztmp"), "x").unwrap();
    std::fs::write(root.join("nested/x.txt"), "x").unwrap();
    let files = service(&repository);
    assert_eq!(ignored(&files, root).await, [".git", "a.zzlog", "zz-dist"]);
    assert!(ignored(&files, &root.join("src")).await.is_empty());
    assert_eq!(ignored(&files, &root.join("nested")).await, ["x.zztmp"]);
}

async fn strictly_listed(files: &FilesService, root: &Path) -> Vec<String> {
    let (mut listed, truncated) = files
        .list_project_files(&s(root), &CancellationToken::new(), true)
        .await
        .unwrap();
    assert!(!truncated);
    listed.sort();
    listed
}

#[tokio::test]
async fn git_ls_files_includes_untracked_and_drops_ignored() {
    let repository = Repository::new().await;
    repository.commit_file(b"x").await;
    let root = &repository.root;
    std::fs::write(root.join(".gitignore"), "secret.txt\n").unwrap();
    std::fs::write(root.join("new.ts"), "x").unwrap();
    std::fs::write(root.join("secret.txt"), "no").unwrap();
    let files = service(&repository);
    assert_eq!(
        strictly_listed(&files, root).await,
        [".gitignore", "file.txt", "new.ts"]
    );
    repository.git(&["add", "new.ts"]).await;
    assert_eq!(
        strictly_listed(&files, root).await,
        [".gitignore", "file.txt", "new.ts"]
    );

    let cancel = CancellationToken::new();
    cancel.cancel();
    let error = files
        .list_project_files(&s(root), &cancel, false)
        .await
        .unwrap_err();
    assert_eq!(BackendError::from(error).code, ErrorCode::Cancelled);
}

#[tokio::test]
async fn a_strict_listing_outside_git_walks() {
    let repository = Repository::new().await;
    let plain = repository.sandbox.root().join("plain");
    std::fs::create_dir(&plain).unwrap();
    std::fs::write(plain.join("app.ts"), "x").unwrap();
    let (listed, truncated) = service(&repository)
        .list_project_files(&s(&plain), &CancellationToken::new(), true)
        .await
        .unwrap();
    assert_eq!((listed, truncated), (vec!["app.ts".to_owned()], false));
}

#[tokio::test(flavor = "multi_thread")]
async fn read_bytes_media_purpose_enforces_256_mib_ceiling_and_wire_compatibility() {
    let daemon = Daemon::start(DaemonOptions::default());
    let project = daemon.sandbox().root().join("project");
    std::fs::create_dir(&project).unwrap();
    let clip = project.join("recording.mp4");
    let over_preview = 25 * 1024 * 1024 + 1;
    let media_max = 256 * 1024 * 1024;
    let file = std::fs::File::create(&clip).unwrap();
    file.set_len(over_preview).unwrap();
    let outside = daemon.sandbox().root().join("outside.mp4");
    std::fs::File::create(&outside)
        .unwrap()
        .set_len(over_preview)
        .unwrap();

    let client = daemon.connect().await;

    let preview_err = server_error(
        client
            .call::<FilesReadBytes>(ReadBytesParams {
                path: s(&clip),
                purpose: ReadPurpose::Preview,
                offset: None,
                within: None,
            })
            .await,
    );
    assert_eq!(preview_err.code, ErrorCode::LimitExceeded);
    assert_eq!(
        preview_err
            .limit
            .as_ref()
            .map(|limit| (limit.name.as_str(), limit.max, limit.actual)),
        Some(("max_preview_bytes", 25 * 1024 * 1024, over_preview))
    );

    let first = client
        .call::<FilesReadBytes>(ReadBytesParams {
            path: s(&clip),
            purpose: ReadPurpose::Media,
            offset: None,
            within: Some(s(&project)),
        })
        .await
        .unwrap();
    assert_eq!(
        (first.offset, first.size, first.eof),
        (524_286, over_preview, false)
    );

    let eof = client
        .call::<FilesReadBytes>(ReadBytesParams {
            path: s(&clip),
            purpose: ReadPurpose::Media,
            offset: Some(over_preview),
            within: Some(s(&project)),
        })
        .await
        .unwrap();
    assert_eq!(
        (eof.offset, eof.size, eof.eof),
        (over_preview, over_preview, true)
    );
    assert!(eof.data.is_empty());

    let outside_err = server_error(
        client
            .call::<FilesReadBytes>(ReadBytesParams {
                path: s(&outside),
                purpose: ReadPurpose::Media,
                offset: None,
                within: Some(s(&project)),
            })
            .await,
    );
    assert_eq!(
        (outside_err.code, outside_err.reason.as_deref()),
        (ErrorCode::BadRequest, Some("outside_folder"))
    );

    file.set_len(media_max).unwrap();
    let max_chunk = client
        .call::<FilesReadBytes>(ReadBytesParams {
            path: s(&clip),
            purpose: ReadPurpose::Media,
            offset: Some(media_max - 524_288),
            within: None,
        })
        .await
        .unwrap();
    assert_eq!(
        (max_chunk.offset, max_chunk.size, max_chunk.eof),
        (media_max, media_max, true)
    );

    file.set_len(media_max + 1).unwrap();
    let over_media = server_error(
        client
            .call::<FilesReadBytes>(ReadBytesParams {
                path: s(&clip),
                purpose: ReadPurpose::Media,
                offset: None,
                within: None,
            })
            .await,
    );
    assert_eq!(over_media.code, ErrorCode::LimitExceeded);
    assert_eq!(
        over_media
            .limit
            .as_ref()
            .map(|limit| (limit.name.as_str(), limit.max, limit.actual)),
        Some(("max_media_bytes", media_max, media_max + 1))
    );

    let unknown = server_error(
        client
            .request(RawRequest {
                method: FilesReadBytes::NAME.to_owned(),
                params: json!({ "path": s(&clip), "purpose": "future" }),
                command_id: None,
                env: None,
            })
            .await,
    );
    assert_eq!(
        (unknown.code, unknown.reason.as_deref()),
        (ErrorCode::BadRequest, Some("purpose_unknown"))
    );
}
