use super::*;
use minicode_connection::minicode_protocol::sessions::WorkspaceMode;
use minicode_native::quick_composer::workspace::GitKind;

#[gpui::test]
fn a_failed_draft_save_returns_the_created_session_for_retry(cx: &mut TestAppContext) {
    let Some((view, cx, calls, served)) = mount(cx) else {
        return;
    };
    support::mock_fault::FaultControl::open(served.runtime.handle(), &served.server).send(
        serde_json::json!({
            "action": "fail", "method": "sessions.draft", "times": 1,
            "error": support::mock_fault::wire_error("internal", "the disk is full"),
        }),
    );
    cx.simulate_input("/draft Keep this on the created session");
    cx.simulate_keystrokes("enter");
    until(&view, cx, "the failure returns", |view| {
        (!view.is_busy()).then_some(())
    });
    assert_eq!(served.creates().len(), 1);
    assert_eq!(
        calls.borrow().created_drafts.len(),
        1,
        "a post-create refusal must retain the created session instead of offering a new create"
    );
}

#[gpui::test]
fn saving_a_worktree_draft_carries_its_mode_and_base_without_creating_the_worktree(
    cx: &mut TestAppContext,
) {
    let Some((view, cx, calls, served)) = mount(cx) else {
        return;
    };
    until(&view, cx, "the branches load", |view| {
        view.git_enabled().then_some(())
    });
    view.update_in(cx, |view, window, cx| {
        view.toggle_git(GitKind::Workspace, window, cx)
    });
    let popup = view
        .read_with(cx, |view, _| view.git_window())
        .expect("workspace popup");
    let picker = popup
        .update(cx, |popup, _, _| popup.workspace_picker())
        .expect("popup")
        .expect("picker");
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if picker.read_with(cx, |picker, _| picker.branches().is_some()) {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "workspace branches did not load"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    picker.update(cx, |picker, cx| {
        picker.choose_mode(WorkspaceMode::Worktree, cx)
    });
    cx.run_until_parked();
    assert_eq!(
        view.read_with(cx, |view, _| view.workspace().mode),
        WorkspaceMode::Worktree
    );
    view.update(cx, |view, cx| {
        view.prompt().update(cx, |field, cx| {
            field.set_text("/draft Work on this later", cx)
        });
        view.submit(false, cx);
    });
    until(&view, cx, "the Draft is saved", |view| {
        (calls.borrow().dismissed > 0 && !view.is_busy()).then_some(())
    });
    assert_eq!(
        view.read_with(cx, |view, _| view.error().map(str::to_owned)),
        None
    );
    assert!(
        served.frames("worktrees.create").is_empty(),
        "a Quick Composer Draft does not create its worktree"
    );
    let selections = served.frames("sessions.selectWorktree");
    assert!(selections.iter().any(|frame| frame["params"]["mode"] == "worktree" && frame["params"]["base"] == "main"), "the Draft carries its selected mode and base: {selections:?}");
    assert_eq!(served.frames("sessions.draft").len(), 1);
    assert!(
        calls.borrow().held.is_empty(),
        "a saved Draft has no first-send Undo hold"
    );
    assert!(
        served.creates()[0]["params"]
            .get("worktreeCwd")
            .is_none_or(serde_json::Value::is_null)
    );
}

#[gpui::test]
fn quick_composer_video_chip_plays_removes_cleanly_and_bubbles_errors(cx: &mut TestAppContext) {
    let played = Rc::new(RefCell::new(Vec::<(String, &'static str, u64)>::new()));
    let seen = played.clone();
    let Some((view, cx, _calls, _served)) = mount(cx) else {
        return;
    };
    cx.update(|_, cx| {
        cx.set_global(minicode_ui::video_player::VideoPlayerOverride(Rc::new(
            move |_, name, video, _| {
                seen.borrow_mut()
                    .push((name.to_owned(), video.mime, video.len()));
            },
        )));
    });
    let dir = tempfile::tempdir().expect("temp video dir");
    let mov_path = dir.path().join("Quick Recording.mov");
    let size = 37 * 1024 * 1024u64;
    std::fs::File::create(&mov_path)
        .expect("create mov")
        .set_len(size)
        .expect("set 37 MB size");
    {
        use std::io::Write;
        std::fs::OpenOptions::new()
            .write(true)
            .open(&mov_path)
            .expect("open mov")
            .write_all(b"\0\0\0\x14ftypqt  \0\0\x02\0qt  ")
            .expect("qt header");
    }
    let bad_path = dir.path().join("bad.mov");
    std::fs::write(&bad_path, b"not a mov").expect("bad mov");
    let good = DraftFile::from_path(&mov_path).expect("good mov");
    let bad = DraftFile::from_path(&bad_path).expect("bad mov");
    view.update(cx, |view, cx| view.add_files(vec![good, bad], cx));
    cx.run_until_parked();
    minicode_launch::testing::render_frame(cx);

    let good_chip = cx
        .debug_bounds("composer-file-Quick Recording.mov")
        .expect("quick mov chip");
    cx.simulate_click(
        gpui::point(good_chip.left() + gpui::px(24.), good_chip.center().y),
        gpui::Modifiers::none(),
    );
    until(&view, cx, "quick composer mov plays", |_| {
        (played.borrow().len() == 1).then_some(())
    });
    assert_eq!(
        played.borrow().as_slice(),
        [("Quick Recording.mov".to_owned(), "video/quicktime", size)]
    );

    let bad_chip = cx
        .debug_bounds("composer-file-bad.mov")
        .expect("bad mov chip");
    cx.simulate_click(
        gpui::point(bad_chip.left() + gpui::px(24.), bad_chip.center().y),
        gpui::Modifiers::none(),
    );
    until(
        &view,
        cx,
        "bad video error surfaces in quick composer",
        |view| view.error().is_some().then_some(()),
    );
    assert!(
        view.read_with(cx, |view, _| view.error().map(str::to_owned))
            .expect("error")
            .contains("bad.mov")
    );

    let remove = cx
        .debug_bounds("composer-remove-Quick Recording.mov")
        .expect("remove button");
    cx.simulate_click(remove.center(), gpui::Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        played.borrow().len(),
        1,
        "clicking remove must not replay the video"
    );
    assert!(
        cx.debug_bounds("composer-file-Quick Recording.mov")
            .is_none()
    );
}
