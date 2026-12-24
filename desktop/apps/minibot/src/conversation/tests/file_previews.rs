use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use gpui::{Modifiers, TestAppContext};
use minicode_app_client::rules::file_preview::{DocumentPreviewKind, DocumentViewMode};
use minicode_ui::code_block::CodePath;
use minicode_ui::file_reveal::FileRevealOverride;
use minicode_ui::video_player::{VideoPlayerOverride, VideoSource};

use super::*;

fn wait_for(
    cx: &mut gpui::VisualTestContext,
    what: &str,
    mut ready: impl FnMut(&mut gpui::VisualTestContext) -> bool,
) {
    let started = std::time::Instant::now();
    while !ready(cx) {
        assert!(started.elapsed() < Duration::from_secs(10), "{what}");
        cx.run_until_parked();
        std::thread::yield_now();
    }
}

#[gpui::test]
fn minibot_reply_video_and_document_links_and_auto_reveal_work(cx: &mut TestAppContext) {
    let played = Rc::new(RefCell::new(Vec::<(String, &'static str, bool)>::new()));
    let played_sink = played.clone();
    let revealed = Arc::new(Mutex::new(Vec::<std::path::PathBuf>::new()));
    let revealed_sink = revealed.clone();
    cx.update(|cx| {
        cx.set_global(VideoPlayerOverride(Rc::new(move |_, name, video, _| {
            played_sink.borrow_mut().push((
                name.to_owned(),
                video.mime,
                matches!(video.source, VideoSource::LocalFile { .. }),
            ));
        })));
        cx.set_global(FileRevealOverride(Arc::new(move |path| {
            revealed_sink
                .lock()
                .expect("revealed")
                .push(path.to_path_buf());
            Ok(())
        })));
        cx.set_global(minibot_native::settings::RevealUnsupportedFiles(false));
    });

    let dir = tempfile::tempdir().expect("temp dir");
    let mp4 = dir.path().join("clip space.mp4");
    std::fs::write(&mp4, b"\0\0\0\x18ftypisom\0\0\x02\0isomiso2").expect("mp4");
    let dmg = dir.path().join("archive.dmg");
    std::fs::File::create(&dmg)
        .expect("dmg")
        .set_len(9 * 1024 * 1024)
        .expect("9 MiB dmg");

    let mut session = quiet_session(false);
    session.session.cwd = dir.path().to_string_lossy().into_owned();
    session.session.blocks = serde_json::from_value(serde_json::json!([
        {"role":"user","id":"u1","text":"show files","turn":{"runId":"r1","state":"settled"}},
        {"role":"assistant","id":"a1","text":format!("Watch [demo](<{}>).", mp4.display())}
    ]))
    .expect("blocks");

    let (_server, endpoint) = crate::live::tests::mock_flow::serve("home");
    let (live, _runtime) = crate::live::tests::mock_flow::connect(cx, endpoint);
    let (machines, _) = live
        .read_with(cx, |live, _| live.machine())
        .expect("live machine");
    live.update(cx, |live, cx| {
        live.home = Some(session);
        cx.notify();
    });
    cx.update(|cx| crate::app::apply_theme(minicode_theme::MiniMode::Night, cx));
    let (conversation, cx) = cx.add_window_view(|_, cx| Conversation::new(live.clone(), None, cx));
    cx.simulate_a11y_activation();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();

    let demo = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("a11y")
        .measurements()
        .into_iter()
        .find(|node| node.control.role == "Link" && node.control.name == "demo")
        .expect("video link");
    let [x, y, width, height] = demo.bounds;
    cx.simulate_click(
        gpui::point(px((x + width / 2.) as f32), px((y + height / 2.) as f32)),
        Modifiers::none(),
    );
    wait_for(cx, "video plays", |_| !played.borrow().is_empty());
    assert_eq!(
        played.borrow().as_slice(),
        [("clip space.mp4".to_owned(), "video/mp4", true)]
    );
    assert!(conversation.read_with(cx, |c, _| c.file_preview().is_none()));
    assert!(conversation.read_with(cx, |c, _| c.preview_notice().is_none()));

    conversation.update_in(cx, |c, window, cx| {
        c.open_file_path(
            &CodePath {
                path: dmg.to_string_lossy().into_owned(),
                line: None,
            },
            window,
            cx,
        );
    });
    wait_for(cx, "dmg modal", |cx| {
        conversation.read_with(cx, |c, cx| {
            c.file_preview()
                .is_some_and(|modal| modal.read(cx).is_unsupported_binary())
        })
    });
    assert!(revealed.lock().expect("revealed").is_empty());
    let reveal_btn = cx
        .debug_bounds("minibot-file-reveal")
        .expect("Reveal button in MiniBot preview modal");
    cx.simulate_click(reveal_btn.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        revealed.lock().expect("revealed").as_slice(),
        std::slice::from_ref(&dmg)
    );

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(conversation.read_with(cx, |c, _| c.file_preview().is_none()));

    cx.update(|_, cx| cx.set_global(minibot_native::settings::RevealUnsupportedFiles(true)));
    conversation.update_in(cx, |c, window, cx| {
        c.open_file_path(
            &CodePath {
                path: dmg.to_string_lossy().into_owned(),
                line: None,
            },
            window,
            cx,
        );
    });
    wait_for(cx, "auto-reveal", |_| {
        revealed.lock().expect("revealed").len() >= 2
    });
    assert!(conversation.read_with(cx, |c, _| c.file_preview().is_none()));

    let html_path = "/Users/demo/code/minicode/report.html".to_owned();
    let write = cx.update(|_, cx| {
        machines
            .read(cx)
            .request::<minicode_connection::minicode_protocol::workspace::FilesWriteText>(
                &MachineId::local(),
                minicode_connection::minicode_protocol::workspace::WriteTextParams {
                    path: html_path.clone(),
                    content: "<h1>MiniBot HTML</h1><script>alert(1)</script>".into(),
                    expected: None,
                },
                cx,
            )
    });
    let done = Rc::new(RefCell::new(false));
    let mark = done.clone();
    cx.foreground_executor()
        .spawn(async move {
            let _ = write.await;
            *mark.borrow_mut() = true;
        })
        .detach();
    wait_for(cx, "html write", |_| *done.borrow());

    conversation.update_in(cx, |c, window, cx| {
        c.open_file_path(
            &CodePath {
                path: html_path.clone(),
                line: None,
            },
            window,
            cx,
        );
    });
    wait_for(cx, "html modal", |cx| {
        conversation.read_with(cx, |c, cx| {
            c.file_preview()
                .is_some_and(|modal| modal.read(cx).is_ready())
        })
    });
    let modal = conversation
        .read_with(cx, |c, _| c.file_preview().cloned())
        .expect("html modal");
    assert_eq!(
        modal.read_with(cx, |m, _| (m.kind(), m.mode())),
        (Some(DocumentPreviewKind::Html), DocumentViewMode::Preview)
    );
    assert_eq!(modal.read_with(cx, |m, cx| m.html_visible(cx)), Some(true));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("minibot-file-preview-dialog").is_some(),
        "preview modal renders inside the window-level modal layer"
    );
    conversation.update(cx, |c, cx| c.set_preview_obstructed(true, cx));
    assert_eq!(modal.read_with(cx, |m, cx| m.html_visible(cx)), Some(false));
    conversation.update(cx, |c, cx| c.set_preview_obstructed(false, cx));
    assert_eq!(modal.read_with(cx, |m, cx| m.html_visible(cx)), Some(true));
    modal.update(cx, |m, cx| m.set_mode(DocumentViewMode::Source, cx));
    assert_eq!(
        modal.read_with(cx, |m, _| m.mode()),
        DocumentViewMode::Source
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(conversation.read_with(cx, |c, _| c.file_preview().is_none()));

    conversation.update_in(cx, |c, window, cx| {
        c.open_file_path(
            &CodePath {
                path: html_path,
                line: Some(1),
            },
            window,
            cx,
        );
    });
    cx.run_until_parked();
    let modal = conversation
        .read_with(cx, |c, _| c.file_preview().cloned())
        .expect("line modal");
    assert_eq!(
        modal.read_with(cx, |m, _| m.mode()),
        DocumentViewMode::Source
    );
}
