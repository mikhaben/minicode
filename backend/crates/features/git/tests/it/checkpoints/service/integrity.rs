use super::*;

#[tokio::test]
async fn deleting_untracked_baseline_still_needs_review() {
    let place = Place::new().await;
    place.commit(&[("tracked.txt", "head\n")]).await;
    place.write("loose.txt", "user\n");
    place.service.ensure("s1", place.root()).await.unwrap();
    place.edit("s1", &[("loose.txt", None)]).await;
    assert_eq!(place.relatives("s1").await, ["loose.txt"]);
    place
        .service
        .undo("s1", &place.cwd(), None, None)
        .await
        .unwrap();
    assert_eq!(place.read("loose.txt").as_deref(), Some("user\n"));
}

#[tokio::test]
async fn session_stats_match_git_not_edit_churn() {
    let place = Place::new().await;
    place.commit(&[("a.txt", "head\n")]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place
        .edit("s1", &[("a.txt", Some("one\ntwo\nthree\nfour\n"))])
        .await;
    place.edit("s1", &[("a.txt", Some("head\nworld\n"))]).await;
    let file = place.files("s1").await.remove(0);
    assert_eq!((file.additions, file.deletions), (1, 0));
}

#[tokio::test]
async fn session_stats_are_scoped_to_touched_files() {
    let place = Place::new().await;
    place.commit(&[("a.txt", "a\n"), ("b.txt", "b\n")]).await;
    place.write("b.txt", "user\n");
    place.service.ensure("s1", place.root()).await.unwrap();
    place.edit("s1", &[("a.txt", Some("a\nA\n"))]).await;
    let files = place.files("s1").await;
    assert_eq!(files.len(), 1);
    assert_eq!(
        (
            files[0].relative.as_str(),
            files[0].additions,
            files[0].deletions
        ),
        ("a.txt", 1, 0)
    );
}

#[tokio::test]
async fn rejects_invalid_session_id() {
    let place = Place::new().await;
    for id in ["../x", "", "a/b", "a\\b", "a.b"] {
        let error = place.service.ensure(id, place.root()).await.unwrap_err();
        assert!(
            matches!(error, CheckpointError::InvalidSession),
            "{id}: {error:?}"
        );
    }
    let error = place.service.forget("../x").await.unwrap_err();
    let (code, reason, message) = refusal(error);
    assert_eq!(
        (code.as_str(), reason.as_deref(), message.as_str()),
        (
            "bad_request",
            Some("invalid_session_id"),
            "Invalid session id"
        )
    );
}

#[tokio::test]
async fn divergence_between_edits_keeps_session_segments_and_blocks_undo() {
    let place = Place::new().await;
    place.commit(&[("a.txt", "head\n")]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place.edit("s1", &[("a.txt", Some("agent\n"))]).await;
    place.write("a.txt", "other\n");
    place.edit("s1", &[("a.txt", Some("agent again\n"))]).await;
    let file = place.files("s1").await.remove(0);
    assert_eq!(
        (
            file.additions,
            file.deletions,
            file.exact,
            file.undoable,
            file.edited_outside,
            file.undo_block
        ),
        (2, 2, true, false, true, Some(UndoBlock::EditedOutside))
    );
    let diff = place
        .service
        .file_diff("s1", &place.cwd(), "a.txt")
        .await
        .unwrap();
    let segments: Vec<(String, String)> = diff
        .segments
        .unwrap()
        .into_iter()
        .map(|segment| (segment.original, segment.current))
        .collect();
    assert_eq!(
        segments,
        [
            ("head\n".to_owned(), "agent\n".to_owned()),
            ("other\n".to_owned(), "agent again\n".to_owned())
        ]
    );
    let refused = place.service.undo("s1", &place.cwd(), None, None).await;
    let (_, reason, _) = refusal(refused.unwrap_err());
    assert_eq!(reason.as_deref(), Some("not_undoable"));
    assert_eq!(place.read("a.txt").as_deref(), Some("agent again\n"));
}

#[tokio::test]
async fn corrupt_or_escaping_storage_fails_without_discarding_edits() {
    let place = Place::new().await;
    place
        .commit(&[("a.txt", "head\n"), ("b.txt", "head-b\n")])
        .await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place
        .edit(
            "s1",
            &[("a.txt", Some("agent\n")), ("b.txt", Some("agent-b\n"))],
        )
        .await;
    let path = place.data.join("checkpoints/s1/manifest.json");
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let digest = manifest["before"]["b.txt"]["sha256"].as_str().unwrap();
    std::fs::remove_file(place.data.join("checkpoints/s1/blobs").join(digest)).unwrap();
    let refused = place.service.undo("s1", &place.cwd(), None, None).await;
    let (code, reason, message) = refusal(refused.unwrap_err());
    assert_eq!(
        (code.as_str(), reason.as_deref()),
        ("internal", Some("checkpoint_corrupt"))
    );
    assert!(message.contains("Missing checkpoint snapshot"), "{message}");
    assert_eq!(place.read("a.txt").as_deref(), Some("agent\n"));
    assert_eq!(place.read("b.txt").as_deref(), Some("agent-b\n"));
    let mut manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    manifest["before"]["../outside"] = serde_json::json!({ "kind": "missing" });
    std::fs::write(&path, manifest.to_string()).unwrap();
    let refused = place.service.status("s1", &place.cwd()).await;
    assert!(
        matches!(refused, Err(CheckpointError::InvalidPath)),
        "{refused:?}"
    );
    assert_eq!(place.read("a.txt").as_deref(), Some("agent\n"));
}

#[tokio::test]
async fn binary_and_oversized_snapshots_are_not_misrepresented_as_text() {
    let place = Place::new().await;
    place
        .commit(&[("binary", "before\n"), ("large", "before\n")])
        .await;
    let paths = ["binary".to_owned(), "large".to_owned()];
    place.service.ensure("s1", place.root()).await.unwrap();
    place
        .service
        .prepare("s1", place.root(), &paths)
        .await
        .unwrap();
    write_in(place.root(), "binary", &[1, 0, 2]);
    write_in(place.root(), "large", &vec![b'x'; 8 * 1024 * 1024 + 1]);
    place
        .service
        .capture("s1", place.root(), &paths)
        .await
        .unwrap();
    let binary = place.service.file_diff("s1", &place.cwd(), "binary").await;
    let binary = binary.unwrap();
    assert!(binary.binary && binary.original.is_empty() && binary.current.is_empty());
    let large = place.service.file_diff("s1", &place.cwd(), "large").await;
    let large = large.unwrap();
    assert!(large.too_large && large.original.is_empty() && large.current.is_empty());
}

#[tokio::test]
async fn limits_degrade_like_the_original_and_say_so() {
    let place = Place::new().await;
    place.commit(&[("base", "base\n")]).await;
    let dirty: Vec<String> = (0..502).map(|n| format!("dirty-{n}")).collect();
    for path in &dirty {
        place.write(path, "dirty\n");
    }
    let notice = place.service.ensure("s1", place.root()).await.unwrap();
    assert_eq!(
        notice.as_deref(),
        Some(
            "Checkpoint: files this turn changes without an edit tool aren't listed past \
             max_snapshot_files=500, asked for 502"
        )
    );
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(place.data.join("checkpoints/s1/manifest.json")).unwrap(),
    )
    .unwrap();
    let snapshotted = manifest["turn"]["start"].as_object().unwrap();
    assert_eq!(snapshotted.len(), 500);
    let late = dirty
        .iter()
        .find(|path| !snapshotted.contains_key(*path))
        .unwrap();
    place.edit("s1", &[(late.as_str(), Some("agent\n"))]).await;
    let files = place.files("s1").await;
    let file = files.iter().find(|file| file.relative == *late).unwrap();
    assert!(file.undoable);
    place
        .service
        .capture("s1", place.root(), &dirty)
        .await
        .unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(place.data.join("checkpoints/s1/manifest.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["touched"].as_array().unwrap().len(), 500);
    let notice = place.service.ensure("s1", place.root()).await.unwrap();
    assert_eq!(
        notice.as_deref(),
        Some(
            "Checkpoint max_snapshot_files=500 reached; later edits are not tracked for review \
             or undo\nCheckpoint: files this turn changes without an edit tool aren't listed \
             past max_snapshot_files=500, asked for 502"
        )
    );
}

#[tokio::test]
async fn all_instances_share_the_root_gate_and_a_failed_operation_releases_it() {
    let place = Place::new().await;
    let other = Place::service_over(&place.repo, &place.data);
    let failed = place.service.file_diff("s1", &place.cwd(), "a.txt").await;
    assert_eq!(
        refusal(failed.unwrap_err()).1.as_deref(),
        Some("no_checkpoint")
    );
    let (first, second) = tokio::join!(
        place.service.ensure("s1", place.root()),
        other.ensure("s2", place.root())
    );
    first.unwrap();
    second.unwrap();
    assert!(place.data.join("checkpoints/s2/manifest.json").exists());
}

#[tokio::test]
async fn single_undo_restores_only_its_file() {
    let place = Place::new().await;
    place
        .commit(&[("a.txt", "head\n"), ("b.txt", "head-b\n")])
        .await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place
        .edit(
            "s1",
            &[
                ("a.txt", None),
                ("nested/new.txt", Some("created\n")),
                ("b.txt", Some("changed\n")),
            ],
        )
        .await;
    place
        .service
        .undo("s1", &place.cwd(), Some("b.txt"), None)
        .await
        .unwrap();
    assert_eq!(place.read("b.txt").as_deref(), Some("head-b\n"));
    assert_eq!(place.read("a.txt"), None);
    assert_eq!(place.read("nested/new.txt").as_deref(), Some("created\n"));
}

#[tokio::test]
async fn changes_follow_successful_writes_only() {
    let place = Place::new().await;
    place.commit(&[("a.txt", "head\n")]).await;
    let mut changes = place.service.changes();
    place.service.ensure("s1", place.root()).await.unwrap();
    place.edit("s1", &[("a.txt", Some("agent\n"))]).await;
    let captured = changes.recv().await.unwrap();
    assert_eq!(
        captured,
        CheckpointChanged {
            session_id: "s1".to_owned(),
            cwd: Some(place.root().to_owned()),
        }
    );
    let manifest = std::fs::read_to_string(place.data.join("checkpoints/s1/manifest.json"));
    assert!(manifest.unwrap().contains("\"a.txt\""));
    place.write("a.txt", "user\n");
    assert!(
        place
            .service
            .undo("s1", &place.cwd(), None, None)
            .await
            .is_err()
    );
    place.service.status("s1", &place.cwd()).await.unwrap();
    place.service.forget("s1").await.unwrap();
    let forgotten = changes.recv().await.unwrap();
    assert_eq!(
        forgotten,
        CheckpointChanged {
            session_id: "s1".to_owned(),
            cwd: None,
        }
    );
    assert!(!place.data.join("checkpoints/s1").exists());
    assert_eq!(place.read("a.txt").as_deref(), Some("user\n"));
}

#[tokio::test]
async fn committed_edits_in_a_subfolder_project_leave_review() {
    let place = Place::new().await;
    place.commit(&[("sub/app.ts", "head\n")]).await;
    let sub = place.root().join("sub");
    let cwd = sub.display().to_string();
    place.service.ensure("s1", &sub).await.unwrap();
    place
        .edit_in("s1", &sub, &[("app.ts", Some("agent\n"))])
        .await;
    let relatives = |status: minicode_protocol::checkpoints::CheckpointStatus| {
        status
            .files
            .into_iter()
            .map(|file| file.relative)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        relatives(place.service.status("s1", &cwd).await.unwrap()),
        ["app.ts"]
    );
    place.repo.commit_all("agent change").await;
    assert!(relatives(place.service.status("s1", &cwd).await.unwrap()).is_empty());
}

#[tokio::test]
async fn a_failed_undo_leaves_the_file_as_the_session_left_it() {
    if std::env::var_os(PROBE).is_none() {
        pause::run_alone_with(
            module_path!(),
            PROBE,
            "a_failed_undo_leaves_the_file_as_the_session_left_it",
            &[("MINICODE_TEST_FAULT", "checkpoints.write.short")],
        );
        return;
    }
    let place = Place::new().await;
    place.commit(&[("dir/app.ts", "head\n")]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place
        .edit("s1", &[("dir/app.ts", Some("agent result\n"))])
        .await;
    let undone = place.service.undo("s1", &place.cwd(), None, None).await;
    assert!(undone.is_err(), "{undone:?}");
    assert_eq!(place.read("dir/app.ts").as_deref(), Some("agent result\n"));
    let names: Vec<String> = std::fs::read_dir(place.root().join("dir"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["app.ts"]);
}

const PROBE: &str = "MINICODE_CHECKPOINTS_PROBE";
