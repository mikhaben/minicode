use super::{CHILD, Gated, Place, child_service, refusal, write_in};
use crate::support::logs::Captured;
use minicode_git::checkpoints::CheckpointError;
use minicode_protocol::checkpoints::UndoBlock;
use serde_json::Value;
use std::os::unix::fs::symlink;
use std::path::Path;

#[tokio::test]
async fn keep_all_checks_revision_after_waiting_for_an_edit() {
    keep_after_edit(None, "keep_all_checks_revision_after_waiting_for_an_edit").await;
}

#[tokio::test]
async fn keep_one_checks_revision_after_waiting_for_an_edit() {
    keep_after_edit(
        Some("a"),
        "keep_one_checks_revision_after_waiting_for_an_edit",
    )
    .await;
}

async fn keep_after_edit(relative: Option<&'static str>, test: &str) {
    use crate::support::pause;
    if std::env::var_os("MINICODE_KEEP_RACE").is_none() {
        pause::run_alone(
            module_path!(),
            "MINICODE_KEEP_RACE",
            test,
            "checkpoints.gate_after.before_manifest,checkpoints.keep.before_lane",
        );
        return;
    }
    let place = Place::new().await;
    place.commit(&[("a", "before\n")]).await;
    place.service.ensure("s", place.root()).await.unwrap();
    std::fs::create_dir_all(
        pause::pause_file("checkpoints.gate_after.before_manifest", "release")
            .parent()
            .unwrap(),
    )
    .unwrap();
    pause::release("checkpoints.gate_after.before_manifest");
    place.edit("s", &[("a", Some("first\n"))]).await;
    std::fs::remove_file(pause::pause_file(
        "checkpoints.gate_after.before_manifest",
        "release",
    ))
    .unwrap();
    std::fs::remove_file(pause::pause_file(
        "checkpoints.gate_after.before_manifest",
        "reached",
    ))
    .unwrap();
    let reviewed = place
        .service
        .status("s", &place.cwd())
        .await
        .unwrap()
        .revision;
    let paths = vec!["b".to_owned()];
    place
        .service
        .prepare("s", place.root(), &paths)
        .await
        .unwrap();
    place.write("b", "second\n");
    let capture = tokio::spawn({
        let service = place.service.clone();
        let root = place.root().to_owned();
        async move { service.capture("s", &root, &paths).await }
    });
    pause::reached("checkpoints.gate_after.before_manifest").await;
    let keep = tokio::spawn({
        let service = place.service.clone();
        let cwd = place.cwd();
        async move { service.keep("s", &cwd, relative, Some(&reviewed)).await }
    });
    pause::reached("checkpoints.keep.before_lane").await;
    pause::release("checkpoints.gate_after.before_manifest");
    capture.await.unwrap().unwrap();
    pause::release("checkpoints.keep.before_lane");
    let error = keep.await.unwrap().unwrap_err();
    assert_eq!(super::refusal(error).1.as_deref(), Some("review_changed"));
    let newer = place.service.status("s", &place.cwd()).await.unwrap();
    assert_eq!(newer.files.len(), 2);
    assert_eq!(place.read("a").as_deref(), Some("first\n"));
    assert_eq!(place.read("b").as_deref(), Some("second\n"));
    place
        .service
        .keep("s", &place.cwd(), None, Some(&newer.revision))
        .await
        .unwrap();
    assert!(place.files("s").await.is_empty());
    assert_eq!(place.read("a").as_deref(), Some("first\n"));
    assert_eq!(place.read("b").as_deref(), Some("second\n"));
}

#[tokio::test]
async fn recovery_expiry_preserves_unrecorded_files_and_removes_exact_inventory() {
    let place = Place::new().await;
    place.commit(&[("a", "before\n")]).await;
    place.service.ensure("s", place.root()).await.unwrap();
    place.edit("s", &[("a", Some("after\n"))]).await;
    place
        .service
        .undo("s", &place.cwd(), None, None)
        .await
        .unwrap();
    let recovery = place.data.join("undo-recovery");
    let folder = std::fs::read_dir(&recovery)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let record = folder.join("recovered.json");
    let mut inventory: Value = serde_json::from_slice(&std::fs::read(&record).unwrap()).unwrap();
    inventory["createdMs"] = 0.into();
    std::fs::write(&record, serde_json::to_vec(&inventory).unwrap()).unwrap();
    std::fs::write(folder.join("extra"), "user content").unwrap();
    minicode_git::checkpoints::service::expire_recovery(&place.data);
    assert_eq!(
        std::fs::read_to_string(folder.join("extra")).unwrap(),
        "user content"
    );
    let logged = std::fs::read(&record).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&logged).unwrap()["changedLogged"],
        true
    );
    minicode_git::checkpoints::service::expire_recovery(&place.data);
    assert_eq!(std::fs::read(&record).unwrap(), logged);
    std::fs::remove_file(folder.join("extra")).unwrap();
    minicode_git::checkpoints::service::expire_recovery(&place.data);
    assert!(!folder.exists());
}

#[tokio::test]
async fn rh_v2_undo_keeps_whitespace_and_backslash_paths_exact() {
    let place = Place::new().await;
    place
        .commit(&[
            ("report", "sibling\n"),
            (" report ", "before\n"),
            ("a/b", "nested\n"),
            ("a\\b", "before\n"),
        ])
        .await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place
        .edit(
            "s1",
            &[(" report ", Some("after\n")), ("a\\b", Some("after\n"))],
        )
        .await;
    let files = place.files("s1").await;
    assert_eq!(
        files
            .iter()
            .map(|file| file.relative.as_str())
            .collect::<Vec<_>>(),
        [" report ", "a\\b"]
    );
    assert!(files.iter().all(|file| file.exact && file.undoable));
    let manifest: Value = serde_json::from_slice(
        &std::fs::read(place.data.join("checkpoints/s1/manifest.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["version"], 3);
    place
        .service
        .undo("s1", &place.cwd(), None, None)
        .await
        .unwrap();
    assert_eq!(place.read(" report ").as_deref(), Some("before\n"));
    assert_eq!(place.read("a\\b").as_deref(), Some("before\n"));
    assert_eq!(place.read("report").as_deref(), Some("sibling\n"));
    assert_eq!(place.read("a/b").as_deref(), Some("nested\n"));
}

#[tokio::test]
async fn rh_checkpoint_undo_supports_long_basenames() {
    let place = Place::new().await;
    let name = "x".repeat(240);
    place.commit(&[(&name, "before\n")]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place.edit("s1", &[(&name, Some("after\n"))]).await;
    place
        .service
        .undo("s1", &place.cwd(), None, None)
        .await
        .unwrap();
    assert_eq!(place.read(&name).as_deref(), Some("before\n"));
    assert!(!std::fs::read_dir(place.root()).unwrap().any(|entry| {
        entry
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".tmp")
    }));
}

#[tokio::test]
async fn rh_overlapping_project_roots_keep_foreign_edits_fenced() {
    let place = Place::new().await;
    place.commit(&[("sub/file", "before\n")]).await;
    let sub = place.root().join("sub");
    place.service.ensure("parent", place.root()).await.unwrap();
    place.service.ensure("child", &sub).await.unwrap();
    let parent_path = ["sub/file".to_owned()];
    let child_path = ["file".to_owned()];
    place
        .service
        .prepare("parent", place.root(), &parent_path)
        .await
        .unwrap();
    place
        .service
        .prepare("child", &sub, &child_path)
        .await
        .unwrap();
    place.write("sub/file", "child\n");
    place
        .service
        .capture("parent", place.root(), &parent_path)
        .await
        .unwrap();
    place
        .service
        .capture("child", &sub, &child_path)
        .await
        .unwrap();
    let parent = place.files("parent").await;
    assert_eq!(parent.len(), 1);
    assert!(parent[0].exact);
    assert!(!parent[0].undoable);
    let child = place
        .service
        .status("child", sub.to_str().unwrap())
        .await
        .unwrap();
    assert_eq!(child.files.len(), 1);
    assert!(child.files[0].exact);
    assert!(!child.files[0].undoable);
    assert!(
        place
            .service
            .undo("parent", &place.cwd(), None, None)
            .await
            .is_err()
    );
    assert!(
        place
            .service
            .undo("child", sub.to_str().unwrap(), None, None)
            .await
            .is_err()
    );
    assert_eq!(place.read("sub/file").as_deref(), Some("child\n"));
}

#[tokio::test]
async fn rh_absolute_tool_edits_through_project_aliases_are_captured() {
    let place = Place::new().await;
    place.commit(&[(" report\\ ", "before\n")]).await;
    let alias = place.repo.sandbox.root().join("alias");
    symlink(place.root(), &alias).unwrap();
    let paths = [alias.join(" report\\ ").display().to_string()];
    place.service.ensure("s1", &alias).await.unwrap();
    place.service.prepare("s1", &alias, &paths).await.unwrap();
    std::fs::write(&paths[0], b"after\n").unwrap();
    place.service.capture("s1", &alias, &paths).await.unwrap();
    let status = place
        .service
        .status("s1", alias.to_str().unwrap())
        .await
        .unwrap();
    assert_eq!(status.files.len(), 1);
    assert_eq!(status.files[0].relative, " report\\ ");
    assert!(status.files[0].undoable);
    place
        .service
        .undo("s1", alias.to_str().unwrap(), None, None)
        .await
        .unwrap();
    assert_eq!(place.read(" report\\ ").as_deref(), Some("before\n"));
}

const BEFORE_MANIFEST: &str = "checkpoints.gate_after.before_manifest";

fn assert_refused(error: CheckpointError, relative: &str) {
    let (code, reason, message) = refusal(error);
    assert_eq!(
        (code.as_str(), reason.as_deref()),
        ("conflict", Some("not_undoable")),
        "{message}"
    );
    assert!(message.contains(relative), "{message}");
}

#[tokio::test]
async fn a_crash_before_the_manifest_commit_keeps_the_committed_checkpoint() {
    if std::env::var_os(CHILD).is_some() {
        let (service, repository) = child_service();
        let paths = ["a.txt".to_owned()];
        service.prepare("s1", &repository, &paths).await.unwrap();
        write_in(&repository, "a.txt", b"edit-b\n");
        service.capture("s1", &repository, &paths).await.unwrap();
        return;
    }
    let place = Place::new().await;
    place.commit(&[("a.txt", "head\n")]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place.edit("s1", &[("a.txt", Some("edit-a\n"))]).await;
    place
        .kill_child_at(
            module_path!(),
            "a_crash_before_the_manifest_commit_keeps_the_committed_checkpoint",
            BEFORE_MANIFEST,
            &[],
        )
        .await;
    assert_eq!(place.read("a.txt").as_deref(), Some("edit-b\n"));

    let service = Place::service_over(&place.repo, &place.data);
    let status = service.status("s1", &place.cwd()).await.unwrap();
    assert_eq!(status.files.len(), 1, "{status:?}");
    assert!(!status.files[0].undoable);
    let diff = service.file_diff("s1", &place.cwd(), "a.txt").await;
    let diff = diff.unwrap();
    assert_eq!(
        (diff.original.as_str(), diff.current.as_str()),
        ("head\n", "edit-a\n")
    );
    let refused = service.undo("s1", &place.cwd(), None, None).await;
    assert_eq!(
        refusal(refused.unwrap_err()).1.as_deref(),
        Some("not_undoable")
    );
    assert_eq!(place.read("a.txt").as_deref(), Some("edit-b\n"));

    place.write("a.txt", "edit-a\n");
    service.ensure("s1", place.root()).await.unwrap();
    service.undo("s1", &place.cwd(), None, None).await.unwrap();
    assert_eq!(place.read("a.txt").as_deref(), Some("head\n"));
}

#[tokio::test]
async fn a_file_that_becomes_a_folder_commits_and_undo_refuses() {
    let place = Place::new().await;
    place.commit(&[("a", "head\n"), ("other", "other\n")]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place.edit("s1", &[("a", Some("edit\n"))]).await;
    place.edit("s1", &[("a", None)]).await;
    place.edit("s1", &[("a/b", Some("nested\n"))]).await;

    let before = place.service.status("s1", &place.cwd()).await.unwrap();
    let files: Vec<&str> = before.files.iter().map(|f| f.relative.as_str()).collect();
    assert_eq!(files, ["a", "a/b"]);
    let diff = place.service.file_diff("s1", &place.cwd(), "a").await;
    assert_eq!(diff.unwrap().original, "head\n");
    let diff = place.service.file_diff("s1", &place.cwd(), "a/b").await;
    assert_eq!(diff.unwrap().current, "nested\n");

    for selection in [None, Some("a")] {
        let refused = place
            .service
            .undo("s1", &place.cwd(), selection, None)
            .await;
        assert_refused(refused.unwrap_err(), "a");
        assert_eq!(place.read("a/b").as_deref(), Some("nested\n"));
        let after = place.service.status("s1", &place.cwd()).await.unwrap();
        assert_eq!(after, before);
    }
}

#[tokio::test]
async fn a_folder_that_becomes_a_file_commits_and_undo_refuses() {
    let place = Place::new().await;
    place
        .commit(&[("a/b", "head\n"), ("other", "other\n")])
        .await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place.edit("s1", &[("a/b", Some("edit\n"))]).await;
    place.edit("s1", &[("a/b", None)]).await;
    std::fs::remove_dir(place.root().join("a")).unwrap();
    place.edit("s1", &[("a", Some("file\n"))]).await;

    let before = place.service.status("s1", &place.cwd()).await.unwrap();
    let files: Vec<&str> = before.files.iter().map(|f| f.relative.as_str()).collect();
    assert_eq!(files, ["a", "a/b"]);

    for selection in [None, Some("a/b")] {
        let refused = place
            .service
            .undo("s1", &place.cwd(), selection, None)
            .await;
        assert_refused(refused.unwrap_err(), "a");
        assert_eq!(place.read("a").as_deref(), Some("file\n"));
        let after = place.service.status("s1", &place.cwd()).await.unwrap();
        assert_eq!(after, before);
    }
}

#[tokio::test]
async fn a_corrupted_blob_fails_corrupt_naming_the_file() {
    let place = Place::new().await;
    place.commit(&[("a.txt", "head\n")]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place.edit("s1", &[("a.txt", Some("edit\n"))]).await;
    let manifest: Value = serde_json::from_slice(
        &std::fs::read(place.data.join("checkpoints/s1/manifest.json")).unwrap(),
    )
    .unwrap();
    let digest = manifest["before"]["a.txt"]["sha256"].as_str().unwrap();
    let blob = place.data.join("checkpoints/s1/blobs").join(digest);
    std::fs::write(blob, "HEAD\n").unwrap();
    let refused = place.service.status("s1", &place.cwd()).await;
    let (code, reason, message) = refusal(refused.unwrap_err());
    assert_eq!(
        (code.as_str(), reason.as_deref()),
        ("internal", Some("checkpoint_corrupt"))
    );
    assert!(message.contains("a.txt"), "{message}");
    assert_eq!(place.read("a.txt").as_deref(), Some("edit\n"));
}

#[tokio::test]
async fn a_folder_in_the_old_layout_is_refused_and_stays() {
    let place = Place::new().await;
    place.commit(&[("a.txt", "head\n")]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place.edit("s1", &[("a.txt", Some("edit\n"))]).await;
    let folder = place.data.join("checkpoints/s1");
    let path = folder.join("manifest.json");
    let mut manifest: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    manifest["version"] = 2.into();
    let old = manifest.to_string();
    std::fs::write(&path, &old).unwrap();
    write_in(&folder, "before/a.txt", b"head\n");

    let service = Place::service_over(&place.repo, &place.data);
    let refused = service.status("s1", &place.cwd()).await;
    assert_eq!(
        refusal(refused.unwrap_err()).1.as_deref(),
        Some("checkpoint_corrupt")
    );
    let paths = ["a.txt".to_owned()];
    assert!(service.prepare("s1", place.root(), &paths).await.is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
    assert!(folder.join("before/a.txt").exists());
}

async fn undo_place() -> Place {
    let place = Place::new().await;
    place
        .commit(&[
            ("a-swap", "head-a\n"),
            ("c-create", "head-c\n"),
            ("z-other", "head-z\n"),
        ])
        .await;
    place.write("z-other", "user\n");
    place.service.ensure("s1", place.root()).await.unwrap();
    place
        .edit(
            "s1",
            &[
                ("a-swap", Some("agent-a\n")),
                ("b-move", Some("agent-b\n")),
                ("c-create", None),
            ],
        )
        .await;
    place
}

const OPERATION_POINTS: [&str; 6] = [
    "checkpoints.undo.before_swap",
    "checkpoints.undo.after_swap",
    "checkpoints.undo.before_move",
    "checkpoints.undo.after_move",
    "checkpoints.undo.before_create",
    "checkpoints.undo.after_create",
];

const MARK_FAILS: &str = "checkpoints.undo.mark_fails";
const INTENT_FAILS: &str = "checkpoints.undo.intent_fails";
const REVERSE_SWAP_FAILS: &str = "checkpoints.undo.reverse_swap_fails";

const ROLLBACK: &str = "checkpoints.undo_rollback";

fn assert_as_the_session_left_it(place: &Place, context: &str) {
    assert_eq!(
        place.read("a-swap").as_deref(),
        Some("agent-a\n"),
        "{context}"
    );
    assert_eq!(
        place.read("b-move").as_deref(),
        Some("agent-b\n"),
        "{context}"
    );
    assert_eq!(place.read("c-create"), None, "{context}");
    assert_eq!(
        place.read("z-other").as_deref(),
        Some("user\n"),
        "{context}"
    );
}

fn assert_no_stray_sibling(root: &Path, context: &str) {
    let strays: Vec<String> = std::fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".minicode-undo") || name.starts_with("minicode-undo"))
        .collect();
    assert_eq!(strays, Vec::<String>::new(), "{context}");
}

fn journals(place: &Place) -> Vec<Value> {
    let Ok(entries) = std::fs::read_dir(place.data.join("undo-journal")) else {
        return Vec::new();
    };
    entries
        .map(|entry| {
            serde_json::from_slice(&std::fs::read(entry.unwrap().path()).unwrap()).unwrap()
        })
        .collect()
}

#[tokio::test]
async fn a_crash_around_any_undo_step_restores_the_whole_selection() {
    if std::env::var_os(CHILD).is_some() {
        let (service, repository) = child_service();
        let cwd = repository.display().to_string();
        let answered = service.undo("s1", &cwd, None, None).await;
        panic!("the undo ran past its pause point: {answered:?}");
    }
    for point in OPERATION_POINTS {
        let place = undo_place().await;
        let test = "a_crash_around_any_undo_step_restores_the_whole_selection";
        place.kill_child_at(module_path!(), test, point, &[]).await;

        let service = Place::service_over(&place.repo, &place.data);
        assert_as_the_session_left_it(&place, point);
        assert_no_stray_sibling(place.root(), point);
        assert_eq!(journals(&place), Vec::<Value>::new(), "{point}");
        service.undo("s1", &place.cwd(), None, None).await.unwrap();
        assert_eq!(place.read("a-swap").as_deref(), Some("head-a\n"), "{point}");
        assert_eq!(place.read("b-move"), None, "{point}");
        assert_eq!(
            place.read("c-create").as_deref(),
            Some("head-c\n"),
            "{point}"
        );
    }
}

#[tokio::test]
async fn a_failed_mark_save_rolls_the_step_back() {
    if std::env::var_os(CHILD).is_some() {
        let (service, repository) = child_service();
        let cwd = repository.display().to_string();
        for relative in ["a-swap", "b-move", "c-create"] {
            let undone = service.undo("s1", &cwd, Some(relative), None).await;
            assert!(undone.is_err(), "{relative}: {undone:?}");
        }
        return;
    }
    let place = undo_place().await;
    place.run_child(
        module_path!(),
        "a_failed_mark_save_rolls_the_step_back",
        &[("MINICODE_TEST_FAULT", MARK_FAILS)],
    );
    assert_as_the_session_left_it(&place, MARK_FAILS);
    assert_no_stray_sibling(place.root(), MARK_FAILS);
    assert_eq!(journals(&place), Vec::<Value>::new());
}

#[tokio::test]
async fn a_failed_intent_save_restores_every_earlier_path() {
    if std::env::var_os(CHILD).is_some() {
        let (service, repository) = child_service();
        let cwd = repository.display().to_string();
        let undone = service.undo("s1", &cwd, None, None).await;
        assert!(undone.is_err(), "{undone:?}");
        return;
    }
    let place = undo_place().await;
    place.run_child(
        module_path!(),
        "a_failed_intent_save_restores_every_earlier_path",
        &[("MINICODE_TEST_FAULT", INTENT_FAILS)],
    );
    assert_as_the_session_left_it(&place, INTENT_FAILS);
    assert_no_stray_sibling(place.root(), INTENT_FAILS);
    assert_eq!(journals(&place), Vec::<Value>::new());
}

#[tokio::test]
async fn a_reversal_that_fails_at_boot_stays_journaled_and_is_retried() {
    if std::env::var_os(CHILD).is_some() {
        let captured = Captured::install();
        let _ = child_service();
        let records = captured.of(ROLLBACK);
        assert_eq!(records.len(), 1, "{records:?}");
        assert_eq!(records[0]["files"], 2, "{records:?}");
        assert_eq!(records[0]["left"], 1, "{records:?}");
        return;
    }
    let place = undo_place().await;
    place
        .kill_child_at(
            module_path!(),
            "a_crash_around_any_undo_step_restores_the_whole_selection",
            "checkpoints.undo.after_move",
            &[],
        )
        .await;
    place.run_child(
        module_path!(),
        "a_reversal_that_fails_at_boot_stays_journaled_and_is_retried",
        &[("MINICODE_TEST_FAULT", REVERSE_SWAP_FAILS)],
    );
    assert_eq!(place.read("a-swap").as_deref(), Some("head-a\n"));
    assert_eq!(place.read("b-move").as_deref(), Some("agent-b\n"));
    let kept = journals(&place);
    assert_eq!(kept.len(), 1, "{kept:?}");
    let steps = kept[0]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 1, "{kept:?}");
    assert_eq!(steps[0]["relative"], "a-swap", "{kept:?}");

    let _service = Place::service_over(&place.repo, &place.data);
    assert_as_the_session_left_it(&place, "the retry");
    assert_no_stray_sibling(place.root(), "the retry");
    assert_eq!(journals(&place), Vec::<Value>::new());
}

#[tokio::test]
async fn another_writers_change_is_kept_and_its_step_can_not_act_later() {
    let cases = [
        (
            "checkpoints.undo.after_swap",
            "a-swap",
            Some("agent-a\n"),
            "head-a\n",
        ),
        (
            "checkpoints.undo.after_move",
            "b-move",
            Some("agent-b\n"),
            "",
        ),
        (
            "checkpoints.undo.after_create",
            "c-create",
            None,
            "head-c\n",
        ),
    ];
    let captured = Captured::install();
    let mut seen = 0;
    for (point, relative, kept, installed) in cases {
        let place = undo_place().await;
        place
            .kill_child_at(
                module_path!(),
                "a_crash_around_any_undo_step_restores_the_whole_selection",
                point,
                &[],
            )
            .await;
        place.write(relative, "editor\n");

        let _service = Place::service_over(&place.repo, &place.data);
        seen += 1;
        let records = captured.of(ROLLBACK);
        assert_eq!(records.len(), seen, "{point}: {records:?}");
        assert_eq!(records[seen - 1]["left"], 1, "{point}: {records:?}");
        assert_eq!(place.read(relative).as_deref(), Some("editor\n"), "{point}");
        assert_no_stray_sibling(place.root(), point);
        assert_eq!(journals(&place), Vec::<Value>::new(), "{point}");
        let recovery = place.data.join("undo-recovery");
        let folders: Vec<_> = std::fs::read_dir(&recovery)
            .map(|entries| entries.map(|entry| entry.unwrap().path()).collect())
            .unwrap_or_default();
        match kept {
            Some(content) => {
                assert_eq!(folders.len(), 1, "{point}");
                let copy = std::fs::read_to_string(folders[0].join(relative));
                assert_eq!(copy.unwrap(), content, "{point}");
            }
            None => assert_eq!(folders.len(), 0, "{point}"),
        }

        if installed.is_empty() {
            std::fs::remove_file(place.root().join(relative)).unwrap();
        } else {
            place.write(relative, installed);
        }
        let _service = Place::service_over(&place.repo, &place.data);
        let expected = (!installed.is_empty()).then_some(installed);
        assert_eq!(place.read(relative).as_deref(), expected, "{point}");
        std::fs::remove_file(place.root().join(relative)).ok();
        let _service = Place::service_over(&place.repo, &place.data);
        assert_eq!(place.read(relative), None, "{point}");
        assert_eq!(captured.of(ROLLBACK).len(), seen, "{point}");
    }
}

#[tokio::test]
async fn a_rollback_that_leaves_a_path_keeps_its_journal() {
    if std::env::var_os(CHILD).is_some() {
        let (service, repository) = child_service();
        let cwd = repository.display().to_string();
        let refused = service.undo("s1", &cwd, None, None).await;
        let (_, _, message) = refusal(refused.unwrap_err());
        assert!(message.contains("a-swap"), "{message}");
        return;
    }
    let place = undo_place().await;
    place.run_child(
        module_path!(),
        "a_rollback_that_leaves_a_path_keeps_its_journal",
        &[(
            "MINICODE_TEST_FAULT",
            &format!("{INTENT_FAILS},{REVERSE_SWAP_FAILS}"),
        )],
    );
    assert_eq!(place.read("a-swap").as_deref(), Some("head-a\n"));
    let kept = journals(&place);
    assert_eq!(kept.len(), 1, "{kept:?}");

    let _service = Place::service_over(&place.repo, &place.data);
    assert_as_the_session_left_it(&place, "the next boot");
    assert_no_stray_sibling(place.root(), "the next boot");
    assert_eq!(journals(&place), Vec::<Value>::new());
}

#[tokio::test]
async fn an_unreadable_checkpoint_fails_only_its_own_session_and_stays() {
    let place = Place::new().await;
    place.commit(&[("a.txt", "head\n")]).await;
    place.service.ensure("broken", place.root()).await.unwrap();
    let manifest = place.data.join("checkpoints/broken/manifest.json");
    std::fs::write(&manifest, "not json").unwrap();

    place.service.ensure("s1", place.root()).await.unwrap();
    place.edit("s1", &[("a.txt", Some("agent\n"))]).await;
    let files = place.files("s1").await;
    assert_eq!(
        (files.len(), files[0].undo_block),
        (1, Some(UndoBlock::OtherSession)),
        "{files:?}"
    );
    let error = place
        .service
        .status("broken", &place.cwd())
        .await
        .unwrap_err();
    assert!(matches!(error, CheckpointError::Corrupt(_)), "{error:?}");
    assert_eq!(std::fs::read_to_string(&manifest).unwrap(), "not json");
}

async fn claude_edit(place: &Place, call: &str, original: &str, patch: &str, written: &str) {
    use minicode_harness::api::{EditReceipt, GateCall, PatchRule, Written};
    let gate = GateCall {
        call_id: call.into(),
        paths: vec!["a".into()],
    };
    place
        .service
        .gate_before("s", place.root(), gate)
        .await
        .unwrap();
    place.write("a", written);
    let receipt = EditReceipt {
        path: "a".into(),
        original: Some(original.into()),
        written: Written::Patch {
            patch: patch.into(),
            rule: PatchRule::ClaudeNormalized,
        },
    };
    place
        .service
        .gate_after("s", place.root(), call, vec![receipt])
        .await
        .unwrap();
}

#[tokio::test]
async fn undo_of_a_claude_edit_restores_mixed_line_endings_byte_for_byte() {
    let place = Place::new().await;
    place.commit(&[("a", "one\r\ntwo\nthree\r\n")]).await;
    place.service.ensure("s", place.root()).await.unwrap();
    claude_edit(
        &place,
        "mixed",
        "one\ntwo\nthree\n",
        "@@ -2,1 +2,1 @@\n-two\n+TWO\n",
        "one\r\nTWO\r\nthree\r\n",
    )
    .await;
    assert!(place.files("s").await[0].undoable);
    place
        .service
        .undo("s", &place.cwd(), None, None)
        .await
        .unwrap();
    assert_eq!(place.read("a").as_deref(), Some("one\r\ntwo\nthree\r\n"));
}

#[tokio::test]
async fn undo_of_a_claude_edit_restores_what_the_tool_read_after_another_writer_saved() {
    let place = Place::new().await;
    place.commit(&[("a", "x\r\n")]).await;
    place.service.ensure("s", place.root()).await.unwrap();
    claude_edit(&place, "saved", "y\n", "@@ -1,1 +1,1 @@\n-y\n+Y\n", "Y\r\n").await;
    place
        .service
        .undo("s", &place.cwd(), None, None)
        .await
        .unwrap();
    assert_eq!(place.read("a").as_deref(), Some("y\r\n"));
}
