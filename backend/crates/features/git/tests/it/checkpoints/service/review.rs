use super::*;

#[tokio::test]
async fn claude_patch_with_terminating_newline_offers_undo() {
    use minicode_harness::api::{EditReceipt, GateCall, PatchRule, Written};
    let place = Place::new().await;
    place.commit(&[("a", "a\nb\nc\nd\n")]).await;
    place.service.ensure("s", place.root()).await.unwrap();
    place
        .service
        .gate_before(
            "s",
            place.root(),
            GateCall {
                call_id: "claude-edit".into(),
                paths: vec!["a".into()],
            },
        )
        .await
        .unwrap();
    place.write("a", "a\nB\nc\nd\n");
    place
        .service
        .gate_after(
            "s",
            place.root(),
            "claude-edit",
            vec![EditReceipt {
                path: "a".into(),
                original: Some("a\nb\nc\nd\n".into()),
                written: Written::Patch {
                    patch: "@@ -2,1 +2,1 @@\n-b\n+B\n".into(),
                    rule: PatchRule::ClaudeNormalized,
                },
            }],
        )
        .await
        .unwrap();
    let files = place.files("s").await;
    assert_eq!(files.len(), 1);
    assert!(files[0].undoable, "{:?}", files[0]);
    place
        .service
        .undo("s", &place.cwd(), None, None)
        .await
        .unwrap();
    assert_eq!(place.read("a").as_deref(), Some("a\nb\nc\nd\n"));
}

#[tokio::test]
async fn undo_reverts_only_session_files_and_keeps_user_dirty() {
    let place = Place::new().await;
    place
        .commit(&[("user.txt", "mine\n"), ("clean.txt", "head\n")])
        .await;
    place.write("user.txt", "mine-dirty\n");
    place.service.ensure("s1", place.root()).await.unwrap();
    place
        .edit(
            "s1",
            &[
                ("user.txt", Some("agent-on-user\n")),
                ("clean.txt", Some("agent-on-clean\n")),
                ("new.txt", Some("created\n")),
            ],
        )
        .await;
    assert_eq!(
        place.relatives("s1").await,
        ["clean.txt", "new.txt", "user.txt"]
    );
    place
        .service
        .undo("s1", &place.cwd(), None, None)
        .await
        .unwrap();
    assert_eq!(place.read("user.txt").as_deref(), Some("mine-dirty\n"));
    assert_eq!(place.read("clean.txt").as_deref(), Some("head\n"));
    assert_eq!(place.read("new.txt"), None);
    assert!(place.relatives("s1").await.is_empty());
}

#[tokio::test]
async fn undo_does_not_touch_untouched_user_files() {
    let place = Place::new().await;
    place
        .commit(&[("keep.txt", "head\n"), ("edit.txt", "head\n")])
        .await;
    place.write("keep.txt", "user\n");
    place.service.ensure("s1", place.root()).await.unwrap();
    place
        .edit(
            "s1",
            &[
                ("edit.txt", Some("agent\n")),
                ("created.txt", Some("new\n")),
            ],
        )
        .await;
    assert_eq!(place.relatives("s1").await, ["created.txt", "edit.txt"]);
    place
        .service
        .undo("s1", &place.cwd(), None, None)
        .await
        .unwrap();
    assert_eq!(place.read("keep.txt").as_deref(), Some("user\n"));
    assert_eq!(place.read("edit.txt").as_deref(), Some("head\n"));
    assert_eq!(place.read("created.txt"), None);
}

#[tokio::test]
async fn ensure_is_idempotent_across_turns() {
    let place = Place::new().await;
    place.commit(&[("a.txt", "head\n")]).await;
    place.write("a.txt", "user\n");
    place.service.ensure("s1", place.root()).await.unwrap();
    place.edit("s1", &[("a.txt", Some("agent-1\n"))]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place.edit("s1", &[("b.txt", Some("agent-2\n"))]).await;
    place
        .service
        .undo("s1", &place.cwd(), None, None)
        .await
        .unwrap();
    assert_eq!(place.read("a.txt").as_deref(), Some("user\n"));
    assert_eq!(place.read("b.txt"), None);
}

#[tokio::test]
async fn keep_clears_review_and_leaves_files() {
    let place = Place::new().await;
    place.commit(&[("a.txt", "head\n")]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place
        .edit(
            "s1",
            &[("a.txt", Some("agent\n")), ("b.txt", Some("new\n"))],
        )
        .await;
    assert_eq!(place.relatives("s1").await, ["a.txt", "b.txt"]);
    let kept = place
        .service
        .keep("s1", &place.cwd(), None, None)
        .await
        .unwrap();
    assert!(kept.files.is_empty());
    assert!(place.relatives("s1").await.is_empty());
    assert_eq!(place.read("a.txt").as_deref(), Some("agent\n"));
    assert_eq!(place.read("b.txt").as_deref(), Some("new\n"));
}

#[tokio::test]
async fn keep_one_file_then_undo_the_rest() {
    let place = Place::new().await;
    place
        .commit(&[("a.txt", "head-a\n"), ("b.txt", "head-b\n")])
        .await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place
        .edit(
            "s1",
            &[("a.txt", Some("agent-a\n")), ("b.txt", Some("agent-b\n"))],
        )
        .await;
    let kept = place
        .service
        .keep("s1", &place.cwd(), Some("a.txt"), None)
        .await
        .unwrap();
    assert_eq!(kept.files.len(), 1);
    assert_eq!(place.relatives("s1").await, ["b.txt"]);
    place
        .service
        .undo("s1", &place.cwd(), None, None)
        .await
        .unwrap();
    assert_eq!(place.read("a.txt").as_deref(), Some("agent-a\n"));
    assert_eq!(place.read("b.txt").as_deref(), Some("head-b\n"));
}

#[tokio::test]
async fn ensure_baselines_other_session_dirty_files() {
    let place = Place::new().await;
    place.commit(&[("plan.md", "old\n")]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place
        .edit("s1", &[("plan.md", Some("session-one\n"))])
        .await;
    place.service.ensure("s2", place.root()).await.unwrap();
    assert!(place.relatives("s2").await.is_empty());
    place
        .edit("s2", &[("plan.md", Some("session-two\n"))])
        .await;
    let diff = place
        .service
        .file_diff("s2", &place.cwd(), "plan.md")
        .await
        .unwrap();
    assert_eq!(
        (diff.original.as_str(), diff.current.as_str()),
        ("session-one\n", "session-two\n")
    );
}

#[tokio::test]
async fn other_session_edits_do_not_appear_in_review() {
    let place = Place::new().await;
    place
        .commit(&[("plan.md", "old\n"), ("readme.md", "old\n")])
        .await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place
        .edit("s1", &[("plan.md", Some("session-one\n"))])
        .await;
    place.service.ensure("s2", place.root()).await.unwrap();
    place
        .edit("s2", &[("readme.md", Some("session-two\n"))])
        .await;
    assert_eq!(place.relatives("s1").await, ["plan.md"]);
    assert_eq!(place.relatives("s2").await, ["readme.md"]);
    place
        .service
        .undo("s1", &place.cwd(), None, None)
        .await
        .unwrap();
    assert_eq!(place.read("plan.md").as_deref(), Some("old\n"));
    assert_eq!(place.read("readme.md").as_deref(), Some("session-two\n"));
}

#[tokio::test]
async fn read_only_session_has_no_changes_when_another_session_edits() {
    let place = Place::new().await;
    place.commit(&[("app.ts", "head\n")]).await;
    place.service.ensure("writer", place.root()).await.unwrap();
    place.service.ensure("reader", place.root()).await.unwrap();
    place.edit("writer", &[("app.ts", Some("writer\n"))]).await;
    assert_eq!(place.relatives("writer").await, ["app.ts"]);
    assert!(place.relatives("reader").await.is_empty());
}

#[tokio::test]
async fn status_counts_only_the_session_delta_from_its_pre_edit_snapshot() {
    let place = Place::new().await;
    place.commit(&[("app.ts", "head\n")]).await;
    place.write("app.ts", "user-one\nuser-two\n");
    place.service.ensure("s1", place.root()).await.unwrap();
    place
        .edit("s1", &[("app.ts", Some("user-one\nuser-two\nagent\n"))])
        .await;
    let files = place.files("s1").await;
    assert_eq!(files.len(), 1);
    let file = &files[0];
    assert_eq!(
        (file.additions, file.deletions, file.exact, file.undoable),
        (1, 0, true, true)
    );
    assert_eq!(file.path, place.root().join("app.ts").display().to_string());
    assert_eq!(file.status, GitFileStatus::Modified);
    let diff = place
        .service
        .file_diff("s1", &place.cwd(), "app.ts")
        .await
        .unwrap();
    assert_eq!(diff.original, "user-one\nuser-two\n");
    assert_eq!(diff.current, "user-one\nuser-two\nagent\n");
    assert_eq!(diff.path, file.path);
    place.write("app.ts", "user-one\nuser-two\nagent\nother\n");
    let diff = place
        .service
        .file_diff("s1", &place.cwd(), "app.ts")
        .await
        .unwrap();
    assert_eq!(diff.current, "user-one\nuser-two\nagent\n");
}

#[tokio::test]
async fn shared_file_keeps_session_scoped_review_but_disables_unsafe_undo() {
    let place = Place::new().await;
    place.commit(&[("app.ts", "head\n")]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place.service.ensure("s2", place.root()).await.unwrap();
    place.edit("s1", &[("app.ts", Some("session-one\n"))]).await;
    place
        .edit("s2", &[("app.ts", Some("session-one\nsession-two\n"))])
        .await;
    let one = place.files("s1").await.remove(0);
    assert_eq!(
        (one.additions, one.deletions, one.exact, one.undoable),
        (1, 1, true, false)
    );
    let two = place.files("s2").await.remove(0);
    assert_eq!(
        (two.additions, two.deletions, two.exact, two.undoable),
        (1, 0, true, false)
    );
    let diff = place.service.file_diff("s1", &place.cwd(), "app.ts").await;
    let diff = diff.unwrap();
    assert_eq!(
        (diff.original.as_str(), diff.current.as_str()),
        ("head\n", "session-one\n")
    );
    let diff = place.service.file_diff("s2", &place.cwd(), "app.ts").await;
    let diff = diff.unwrap();
    assert_eq!(
        (diff.original.as_str(), diff.current.as_str()),
        ("session-one\n", "session-one\nsession-two\n")
    );
    let refused = place
        .service
        .undo("s1", &place.cwd(), None, None)
        .await
        .unwrap_err();
    let (code, reason, message) = refusal(refused);
    assert_eq!(
        (code.as_str(), reason.as_deref()),
        ("conflict", Some("not_undoable"))
    );
    assert!(message.contains("Cannot safely undo"), "{message}");
    assert_eq!(
        place.read("app.ts").as_deref(),
        Some("session-one\nsession-two\n")
    );
    place
        .service
        .keep("s1", &place.cwd(), None, None)
        .await
        .unwrap();
    assert!(place.files("s2").await[0].undoable);
    place
        .service
        .undo("s2", &place.cwd(), None, None)
        .await
        .unwrap();
    assert_eq!(place.read("app.ts").as_deref(), Some("session-one\n"));
}

#[tokio::test]
async fn undo_refuses_a_file_changed_after_the_session_edit() {
    let place = Place::new().await;
    place.commit(&[("app.ts", "head\n")]).await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place.edit("s1", &[("app.ts", Some("agent\n"))]).await;
    place.write("app.ts", "agent\nother\n");
    assert!(!place.files("s1").await[0].undoable);
    let refused = place
        .service
        .undo("s1", &place.cwd(), None, None)
        .await
        .unwrap_err();
    let (code, reason, message) = refusal(refused);
    assert_eq!(
        (code.as_str(), reason.as_deref()),
        ("conflict", Some("not_undoable"))
    );
    assert!(message.contains("Cannot safely undo"), "{message}");
    assert_eq!(place.read("app.ts").as_deref(), Some("agent\nother\n"));
}

#[tokio::test]
async fn capture_missing_path_lets_non_git_undo_delete() {
    let place = Place::new().await;
    let plain = place.repo.sandbox.root().join("plain");
    std::fs::create_dir(&plain).unwrap();
    let cwd = plain.display().to_string();
    let made = [plain.join("made.txt").display().to_string()];
    place.service.ensure("s1", &plain).await.unwrap();
    place.service.prepare("s1", &plain, &made).await.unwrap();
    write_in(&plain, "made.txt", b"hello\n");
    place.service.capture("s1", &plain, &made).await.unwrap();
    let status = place.service.status("s1", &cwd).await.unwrap();
    let relatives: Vec<&str> = status
        .files
        .iter()
        .map(|file| file.relative.as_str())
        .collect();
    assert_eq!(relatives, ["made.txt"]);
    place.service.undo("s1", &cwd, None, None).await.unwrap();
    assert_eq!(read_in(&plain, "made.txt"), None);
}

#[tokio::test]
async fn late_capture_is_not_attributed_to_the_session() {
    let place = Place::new().await;
    place.commit(&[("a.txt", "head\n")]).await;
    let a = ["a.txt".to_owned()];
    place.service.ensure("s1", place.root()).await.unwrap();
    place.write("a.txt", "agent\n");
    place.service.capture("s1", place.root(), &a).await.unwrap();
    let file = place.files("s1").await.remove(0);
    assert_eq!(
        (file.relative.as_str(), file.source, file.undo_block),
        ("a.txt", FileSource::Unwatched, Some(UndoBlock::Unwatched))
    );
    let refused = place.service.undo("s1", &place.cwd(), None, None).await;
    let (_, reason, _) = refusal(refused.unwrap_err());
    assert_eq!(reason.as_deref(), Some("not_undoable"));
    assert_eq!(place.read("a.txt").as_deref(), Some("agent\n"));
    place.service.ensure("s1", place.root()).await.unwrap();
    place
        .edit("s1", &[("a.txt", Some("same-session-valid\n"))])
        .await;
    let file = place.files("s1").await.remove(0);
    assert_eq!((file.undoable, file.undo_block), (true, None));
    place
        .service
        .undo("s1", &place.cwd(), None, None)
        .await
        .unwrap();
    assert_eq!(place.read("a.txt").as_deref(), Some("agent\n"));
    place.service.ensure("legacy", place.root()).await.unwrap();
    place
        .service
        .capture("legacy", place.root(), &a)
        .await
        .unwrap();
    place.service.ensure("s2", place.root()).await.unwrap();
    place
        .edit("s2", &[("a.txt", Some("second-session\n"))])
        .await;
    let file = place.files("s2").await.remove(0);
    assert_eq!(
        (file.undoable, file.undo_block),
        (false, Some(UndoBlock::OtherSession))
    );
    let refused = place.service.undo("s2", &place.cwd(), None, None).await;
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(place.read("a.txt").as_deref(), Some("second-session\n"));
}

#[tokio::test]
async fn committed_session_changes_leave_review() {
    let place = Place::new().await;
    place
        .commit(&[("edit.txt", "head\n"), ("delete.txt", "head\n")])
        .await;
    place.service.ensure("s1", place.root()).await.unwrap();
    place
        .edit(
            "s1",
            &[
                ("edit.txt", Some("agent\n")),
                ("created.txt", Some("new\n")),
                ("delete.txt", None),
            ],
        )
        .await;
    assert_eq!(
        place.relatives("s1").await,
        ["created.txt", "delete.txt", "edit.txt"]
    );
    place
        .service
        .settle("s1", place.root(), Vec::new())
        .await
        .unwrap();
    place.repo.commit_all("agent changes").await;
    assert!(place.relatives("s1").await.is_empty());
}
