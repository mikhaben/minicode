use super::*;
use minicode_connection::minicode_protocol::blobs::{BlobUploadParams, BlobsUpload};

fn capture_sounds(
    fixture: &Fixture,
    cx: &mut VisualTestContext,
) -> std::rc::Rc<std::cell::RefCell<Vec<String>>> {
    use crate::notifications::host::{self, Effects};
    let played = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let heard = played.clone();
    cx.update(|window, cx| {
        host::install(
            fixture.machine.clone(),
            Effects {
                player: Some(std::rc::Rc::new(move |cue| {
                    heard.borrow_mut().push(format!("{cue:?}"));
                    true
                })),
                ..Effects::silent()
            },
            cx,
        );
        host::attach(fixture.workspace(), window, cx);
    });
    cx.run_until_parked();
    played.borrow_mut().clear();
    played
}

const MESSAGE: &str = "Keep this file";
const REPLY_NOTE: &str = "turn-note-agent:w9-copy";

fn save_reply(cx: &mut VisualTestContext) {
    minicode_launch::testing::render_frame(cx);
    let button = cx
        .debug_bounds(REPLY_NOTE)
        .expect("the reply's Save as note");
    cx.simulate_click(button.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

fn with_file_message(
    cx: &mut TestAppContext,
) -> (Fixture, Entity<SessionView>, &mut VisualTestContext) {
    with_attachment_message(cx, MESSAGE, "kept.txt", "text/plain", "aGVsbG8=", 5)
}

fn with_attachment_message<'a>(
    cx: &'a mut TestAppContext,
    text: &str,
    name: &str,
    mime: &str,
    data: &str,
    size: u64,
) -> (Fixture, Entity<SessionView>, &'a mut VisualTestContext) {
    let (fixture, view, cx) = mounted(cx);
    fixture.faults().call::<BlobsUpload>(BlobUploadParams {
        id: "00000000-0000-4000-8000-000000000009".into(),
        offset: 0,
        size,
        name: name.into(),
        mime_type: mime.into(),
        data: data.into(),
        app: None,
    });
    view.update(cx, |view, cx| {
        let mut host = view.live().value().expect("loaded session").clone();
        host.session.cwd = "/synthetic/w9-message-copy".into();
        host.session.worktree_cwd = None;
        host.session.pending_question = None;
        host.session.busy = false;
        host.session.blocks = serde_json::from_value(serde_json::json!([
            {"id":"w9-copy", "role":"user", "text":text, "durationMs":10, "turn":{"runId":"w9-copy-run", "state":"settled", "dispatchedAt":1}, "attachments":[
                {"blobId":"00000000-0000-4000-8000-000000000009", "name":name, "mimeType":mime, "kind":if mime.starts_with("image/") { "image" } else { "file" }, "size":size}
            ]},
            {"id":"w9-reply", "role":"assistant", "text":"Received the file."}
        ])).expect("message with a file");
        view.seed(host, cx);
    });
    cx.executor().advance_clock(
        crate::transcript_prefs::PROMPT_RISE + crate::transcript_prefs::PROMPT_REVEAL,
    );
    minicode_launch::testing::render_frame(cx);
    (fixture, view, cx)
}

#[gpui::test]
fn attachment_only_copy_reaches_the_platform_and_pastes_into_the_composer(
    app: &mut TestAppContext,
) {
    for (name, mime, data, bytes) in [
        ("kept.txt", "text/plain", "aGVsbG8=", b"hello".as_slice()),
        (
            "photo.svg",
            "image/svg+xml",
            "PHN2Zy8+",
            b"<svg/>".as_slice(),
        ),
    ] {
        let (_fixture, view, cx) =
            with_attachment_message(app, "", name, mime, data, bytes.len() as u64);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("prior".into()));
        click(cx, "Copy message");
        until(cx, "attachment copy reaches the platform", |cx| {
            cx.read_from_clipboard()
                .and_then(|item| item.text())
                .as_deref()
                != Some("prior")
        });
        let item = cx.read(|cx| cx.read_from_clipboard().expect("platform clipboard item"));
        if cfg!(target_os = "macos") && mime.starts_with("image/") {
            let [gpui::ClipboardEntry::Image(image)] = item.entries() else {
                panic!("the macOS writer must receive a single image");
            };
            assert_eq!(image.bytes, bytes);
            assert_eq!(image.format, gpui::ImageFormat::Svg);
            assert!(item.metadata().is_none());
        } else {
            assert_eq!(item.text().as_deref(), Some(name));
            assert!(item.metadata().is_some());
        }
        let composer = view.read_with(cx, |view, _| view.composer().clone());
        composer.update_in(cx, |composer, window, cx| {
            composer.set_text("", cx);
            window.focus(&composer.focus_handle(cx), cx);
        });
        minicode_launch::testing::render_frame(cx);
        cx.simulate_keystrokes("cmd-v");
        composer.read_with(cx, |composer, cx| {
            assert_eq!(composer.files().len(), 1);
            assert_eq!(&**composer.files()[0].read().expect("pasted bytes"), bytes);
            assert!(composer.files()[0].local_path().is_none());
            assert_eq!(composer.field().read(cx).text(), "");
            if !cfg!(target_os = "macos") || !mime.starts_with("image/") {
                assert_eq!(composer.files()[0].name, name);
            }
        });
    }
}

#[gpui::test]
fn a_message_copy_plays_its_cue_before_reading_files_and_not_again_after_settlement(
    cx: &mut TestAppContext,
) {
    let (fixture, _view, cx) = with_file_message(cx);
    let played = capture_sounds(&fixture, cx);
    let faults = fixture.faults();
    faults.send(serde_json::json!({"action":"hold", "method":"blobs.read"}));
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("prior".into()));
    click(cx, "Copy message");
    assert_eq!(
        &*played.borrow(),
        &["Scan"],
        "Copy response plays at activation, even while file bytes are pending"
    );
    assert_eq!(
        cx.read(|cx| cx.read_from_clipboard().expect("clipboard").text()),
        Some("prior".into())
    );
    faults.send(serde_json::json!({"action":"release", "method":"blobs.read"}));
    until(cx, "copy finished", |cx| {
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref()
            == Some(MESSAGE)
    });
    assert_eq!(&*played.borrow(), &["Scan"]);
}

#[gpui::test]
fn saving_a_reply_plays_its_cue_only_after_success_not_on_removal_or_refusal(
    cx: &mut TestAppContext,
) {
    let (fixture, view, cx) = with_file_message(cx);
    let played = capture_sounds(&fixture, cx);
    save_reply(cx);
    until(cx, "reply note saved", |cx| {
        view.read(cx).transcript().note_of("w9-reply").is_some()
    });
    assert_eq!(
        &*played.borrow(),
        &["Scan"],
        "a saved reply uses the copy cue"
    );
    click(cx, "Remove from notes");
    until(cx, "reply note removed", |cx| {
        view.read(cx).transcript().note_of("w9-reply").is_none()
    });
    assert_eq!(&*played.borrow(), &["Scan"]);
    fixture.faults().send(
        serde_json::json!({"action":"fail", "method":"notes.upsert", "times":1,
        "error":crate::support::mock_fault::wire_error("blocked", "Synthetic note refusal")}),
    );
    save_reply(cx);
    until(cx, "note refusal", |cx| {
        view.read(cx)
            .error()
            .is_some_and(|error| error.contains("Synthetic note refusal"))
    });
    assert_eq!(
        &*played.borrow(),
        &["Scan"],
        "refused notes never play success feedback"
    );
}

#[gpui::test]
fn copying_a_message_with_a_file_then_pasting_keeps_its_bytes_not_a_machine_path(
    cx: &mut TestAppContext,
) {
    let (_fixture, view, cx) = with_file_message(cx);
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("previous clipboard".into()));
    minicode_launch::testing::render_frame(cx);
    click(cx, "Copy message");
    until(cx, "copy settles", |cx| {
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref()
            != Some("previous clipboard")
    });
    let copied = cx.update(|_, cx| cx.read_from_clipboard().expect("copied message"));
    assert_eq!(
        copied.text().as_deref(),
        Some(MESSAGE),
        "other apps receive the message text"
    );
    let metadata: serde_json::Value =
        serde_json::from_str(copied.metadata().expect("embedded file metadata"))
            .expect("metadata JSON");
    assert_eq!(
        metadata["minicodeFiles"][0]["bytes"],
        serde_json::json!([104, 101, 108, 108, 111])
    );
    let composer = view.read_with(cx, |view, _| view.composer().clone());
    composer.update_in(cx, |composer, window, cx| {
        composer.set_text("", cx);
        window.focus(&composer.focus_handle(cx), cx);
    });
    minicode_launch::testing::render_frame(cx);
    composer.read_with(cx, |composer, cx| {
        assert!(
            !composer.field().read(cx).is_disabled(),
            "paste field is editable"
        )
    });
    assert!(
        cx.update(|window, cx| composer.focus_handle(cx).contains_focused(window, cx)),
        "paste reaches the mounted composer"
    );
    cx.simulate_keystrokes("cmd-v");
    composer.read_with(cx, |composer, cx| {
        assert_eq!(composer.files().len(), 1);
        assert_eq!(composer.files()[0].name, "kept.txt");
        assert_eq!(&**composer.files()[0].read().expect("held bytes"), b"hello");
        assert!(composer.files()[0].backend_attachment().is_none());
        assert_eq!(composer.draft(cx).expect("pasted draft").text, MESSAGE);
    });
}

#[gpui::test]
fn a_refused_message_file_read_keeps_the_existing_clipboard_and_never_says_copied(
    cx: &mut TestAppContext,
) {
    let (fixture, view, cx) = with_file_message(cx);
    fixture.faults().send(serde_json::json!({
        "action":"fail", "method":"blobs.read", "times":1,
        "error":crate::support::mock_fault::wire_error("not_found", "The copied file is unavailable")
    }));
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
        "keep this clipboard".into(),
    ));
    click(cx, "Copy message");
    until(cx, "copy failure is shown", |cx| {
        view.read(cx)
            .error()
            .is_some_and(|error| error.contains("Could not copy kept.txt"))
    });
    assert_eq!(
        cx.update(|_, cx| cx.read_from_clipboard().and_then(|item| item.text()))
            .as_deref(),
        Some("keep this clipboard")
    );
    minicode_launch::testing::render_frame(cx);
    assert!(
        !cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
            .expect("frame")
            .controls()
            .iter()
            .any(|control| control.role == "Button" && control.name == "Copied")
    );
}
