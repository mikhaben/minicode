use std::io::Cursor;
use std::sync::Arc;

use image::{ImageFormat, Rgba, RgbaImage};
use minicode_app_client::rules::blobs::encode_base64;
use minicode_connection::minicode_protocol::blobs::{BlobUploadParams, BlobsUpload};
use minicode_connection::minicode_protocol::checkpoints::CheckpointFile;
use minicode_connection::minicode_protocol::workspace::{FilesWriteText, WriteTextParams};
use minicode_ui::photos::ImageLoad;
use minicode_ui::viewer::{Gallery, Media, ViewerItem};

use super::*;
use crate::settings::flow_tests::{Fixture, until};

fn encode_png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
    let img = RgbaImage::from_pixel(width, height, Rgba(color));
    let mut bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .expect("encode png");
    bytes
}

fn encode_ascii_ppm(width: u32, height: u32, [r, g, b]: [u8; 3]) -> String {
    let pixel = format!("{r} {g} {b} ");
    let mut out = format!("P3\n{width} {height}\n255\n");
    out.reserve(pixel.len() * (width as usize) * (height as usize));
    for _ in 0..(width as usize * height as usize) {
        out.push_str(&pixel);
    }
    out
}

fn connected_session(
    cx: &mut gpui::TestAppContext,
    fixture: &Fixture,
    session_id: &str,
) -> Entity<SessionView> {
    let view = cx.new(|cx| {
        let composer = cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx));
        SessionView::new(
            DraftKey {
                environment_id: "local".into(),
                session_id: session_id.into(),
            },
            session_id.into(),
            composer,
            fixture.machine.clone(),
            Rc::new(Clock::system()),
            cx,
        )
    });
    until(cx, "session snapshot loads", |cx| {
        view.read(cx).live.value().is_some()
    });
    view
}

#[gpui::test]
fn path_photo_zoom_preserves_original_contents_when_path_changes(cx: &mut gpui::TestAppContext) {
    let fixture = Fixture::with_scenario(cx, "demo");
    let view = connected_session(cx, &fixture, "session-rich");
    let cwd = view.read_with(cx, |view, _| {
        view.live.value().expect("snapshot").session.cwd.clone()
    });
    let path_str = format!("{cwd}/mutable.ppm");
    let red_ppm = encode_ascii_ppm(400, 400, [220, 20, 30]);
    fixture.faults().call::<FilesWriteText>(WriteTextParams {
        path: path_str.clone(),
        content: red_ppm.clone(),
        expected: None,
    });
    let attachment = Attachment {
        blob_id: None,
        path: Some(path_str.clone()),
        name: "mutable.ppm".into(),
        mime_type: "image/x-portable-anymap".into(),
        kind: minicode_connection::minicode_protocol::sessions::AttachmentKind::Image,
        size: red_ppm.len() as u64,
        origin: None,
    };
    view.update(cx, |view, cx| {
        let mut host = view.live.value().expect("snapshot").clone();
        host.session.blocks = serde_json::from_value::<Vec<Block>>(json!([
            {
                "id": "u-path-img",
                "role": "user",
                "text": "check screenshot",
                "attachments": [attachment]
            }
        ]))
        .expect("path photo turn")
        .into_iter()
        .map(Arc::new)
        .collect();
        view.seed(host, cx);
    });
    let key = format!("path:{path_str}");
    until(cx, "path thumbnail loads", |cx| {
        matches!(
            view.read(cx).transcript.image(&key),
            Some(ImageLoad::Ready(_))
        )
    });
    let loaded = view.read_with(cx, |view, _| match view.transcript.image(&key) {
        Some(ImageLoad::Ready(decoded)) => decoded.clone(),
        other => panic!("expected ready decoded image, got {other:?}"),
    });
    assert!(
        loaded.is_thumbnail_only(),
        "large path photo stays thumbnail-only in transcript"
    );
    let initial_reads = fixture.calls("files.readBytes").len();
    assert!(initial_reads >= 1);

    let green_ppm = encode_ascii_ppm(400, 400, [20, 220, 30]);
    fixture.faults().call::<FilesWriteText>(WriteTextParams {
        path: path_str,
        content: green_ppm,
        expected: None,
    });

    let mounted = view.clone();
    let (_, visual) = cx.add_window_view(|_, cx| Pair {
        view: mounted,
        overview: cx.new(SessionOverview::new),
        history: cx.new(TurnHistory::new),
    });
    let gallery = Gallery::new(
        Rc::from([
            ViewerItem::image(loaded, "mutable.ppm".into()).with_attachment(Some(attachment))
        ]),
        0,
    )
    .expect("gallery");
    visual.update(|window, cx| {
        view.update(cx, |view, cx| view.open_viewer(gallery, window, cx));
    });
    until(visual, "viewer hydrates full-resolution image", |cx| {
        view.read(cx).viewer.viewing().is_some_and(|viewing| {
            matches!(
                viewing.gallery().items().first().map(|item| &item.media),
                Some(Media::Image(decoded)) if !decoded.is_thumbnail_only()
            )
        })
    });
    assert_eq!(
        fixture.calls("files.readBytes").len(),
        initial_reads,
        "zooming a path photo must not re-read the mutable path from disk"
    );
    let zoomed = view.read_with(visual, |view, _| {
        let viewing = view.viewer.viewing().expect("open viewer");
        match &viewing.gallery().items()[0].media {
            Media::Image(decoded) => decoded.clone(),
            other => panic!("expected full image, got {other:?}"),
        }
    });
    assert_eq!(zoomed.image.size(0).width.0, 400);
    assert_eq!(zoomed.image.size(0).height.0, 400);
    let first_pixel = &zoomed.image.as_bytes(0).expect("bgra bytes")[..4];
    assert_eq!(
        first_pixel,
        &[30, 20, 220, 255],
        "zoomed image must preserve the original red photo rather than the overwritten green file"
    );
}

#[gpui::test]
fn blob_photo_zoom_failure_shows_explicit_error_instead_of_stretched_thumbnail(
    cx: &mut gpui::TestAppContext,
) {
    let fixture = Fixture::with_scenario(cx, "demo");
    let view = connected_session(cx, &fixture, "session-rich");
    let blob_id = "00000000-0000-4000-8000-000000000077";
    let png = encode_png(600, 400, [40, 80, 200, 255]);
    fixture.faults().call::<BlobsUpload>(BlobUploadParams {
        id: blob_id.into(),
        offset: 0,
        size: png.len() as u64,
        name: "unreadable.png".into(),
        mime_type: "image/png".into(),
        data: encode_base64(&png),
        app: None,
    });
    let attachment = Attachment {
        blob_id: Some(blob_id.into()),
        path: None,
        name: "unreadable.png".into(),
        mime_type: "image/png".into(),
        kind: minicode_connection::minicode_protocol::sessions::AttachmentKind::Image,
        size: png.len() as u64,
        origin: None,
    };
    view.update(cx, |view, cx| {
        let mut host = view.live.value().expect("snapshot").clone();
        host.session.blocks = serde_json::from_value::<Vec<Block>>(json!([
            {
                "id": "u-blob-img",
                "role": "user",
                "text": "blob photo",
                "attachments": [attachment]
            }
        ]))
        .expect("blob photo turn")
        .into_iter()
        .map(Arc::new)
        .collect();
        view.seed(host, cx);
    });
    until(cx, "blob thumbnail loads", |cx| {
        matches!(
            view.read(cx).transcript.image(blob_id),
            Some(ImageLoad::Ready(_))
        )
    });
    let loaded = view.read_with(cx, |view, _| match view.transcript.image(blob_id) {
        Some(ImageLoad::Ready(decoded)) => decoded.clone(),
        other => panic!("expected ready decoded image, got {other:?}"),
    });
    assert!(loaded.is_thumbnail_only());

    fixture.faults().send(json!({
        "action": "fail",
        "method": "blobs.read",
        "times": 1,
        "error": {"code": "not_found", "message": "blob deleted on host"}
    }));
    let mounted = view.clone();
    let (_, visual) = cx.add_window_view(|_, cx| Pair {
        view: mounted,
        overview: cx.new(SessionOverview::new),
        history: cx.new(TurnHistory::new),
    });
    let gallery = Gallery::new(
        Rc::from([
            ViewerItem::image(loaded, "unreadable.png".into()).with_attachment(Some(attachment))
        ]),
        0,
    )
    .expect("gallery");
    let before_reads = fixture.calls("blobs.read").len();
    visual.update(|window, cx| {
        view.update(cx, |view, cx| view.open_viewer(gallery, window, cx));
    });
    until(
        visual,
        "failed blob zoom transitions viewer to error",
        |cx| {
            fixture.calls("blobs.read").len() > before_reads
                && view.read(cx).viewer.viewing().is_some_and(|viewing| {
                    matches!(
                        viewing.gallery().items().first().map(|item| &item.media),
                        Some(Media::Failed(_))
                    )
                })
        },
    );
    settle(visual);
    assert!(
        visual.debug_bounds("viewer-error").is_some(),
        "viewer must render an explicit failure state when full zoom fails"
    );
    assert!(
        visual.debug_bounds("viewer-image").is_none(),
        "viewer must not leave a stretched thumbnail rendered on zoom failure"
    );

    let unavailable = Gallery::new(
        Rc::from([ViewerItem::image(
            view.read_with(visual, |view, _| match view.transcript.image(blob_id) {
                Some(ImageLoad::Ready(decoded)) => decoded.clone(),
                other => panic!("expected transcript thumbnail to remain intact, got {other:?}"),
            }),
            "missing.png".into(),
        )]),
        0,
    )
    .expect("unavailable gallery");
    visual.update(|window, cx| {
        view.update(cx, |view, cx| view.open_viewer(unavailable, window, cx));
    });
    settle(visual);
    assert!(
        visual.debug_bounds("viewer-error").is_some(),
        "thumbnail-only item without source or blob must show explicit error"
    );
    assert!(
        visual.debug_bounds("viewer-image").is_none(),
        "thumbnail-only item without source or blob must not stretch thumbnail"
    );
}

#[gpui::test]
fn read_changes_survives_second_view_and_rejects_late_completion_after_last_close(
    cx: &mut gpui::TestAppContext,
) {
    let fixture = Fixture::with_scenario(cx, "agents");
    let view_a = connected_session(cx, &fixture, "agent-parent");
    let view_b = connected_session(cx, &fixture, "agent-parent");
    let file: CheckpointFile = serde_json::from_value(json!({
        "path": "/synthetic/repo/src/lib.rs",
        "relative": "src/lib.rs",
        "status": "modified",
        "additions": 5,
        "deletions": 2,
        "exact": true,
        "undoable": true,
    }))
    .expect("checkpoint file");
    cx.update(|cx| {
        crate::overview::changes::store_changes("agent-parent".into(), vec![file], cx);
        assert_eq!(
            crate::overview::changed_files(view_a.read(cx), cx).1.len(),
            1
        );
        assert_eq!(
            crate::overview::changed_files(view_b.read(cx), cx).1.len(),
            1
        );
    });

    drop(view_a);
    cx.run_until_parked();
    cx.update(|cx| {
        assert_eq!(
            crate::overview::changed_files(view_b.read(cx), cx).1.len(),
            1,
            "closing one view must not clear another live view's ReadChanges"
        );
    });

    fixture
        .faults()
        .send(json!({"action": "hold", "method": "checkpoints.status"}));
    let overview = cx.new(SessionOverview::new);
    let before = fixture.calls("checkpoints.status").len();
    overview.update(cx, |overview, cx| {
        overview.show(Some(view_b.clone()), None, Some(("tab", true)), cx);
    });
    until(cx, "overview checkpoints.status request in flight", |_| {
        fixture.calls("checkpoints.status").len() > before
    });

    overview.update(cx, |overview, cx| {
        overview.show(None, None, None, cx);
    });
    drop(view_b);
    cx.run_until_parked();

    fixture
        .faults()
        .send(json!({"action": "release", "method": "checkpoints.status"}));
    cx.run_until_parked();
    let late_file: CheckpointFile = serde_json::from_value(json!({
        "path": "/synthetic/repo/src/late.rs",
        "relative": "src/late.rs",
        "status": "modified",
        "additions": 1,
        "deletions": 0,
        "exact": true,
        "undoable": true,
    }))
    .expect("late checkpoint file");
    cx.update(|cx| {
        crate::overview::changes::store_changes("agent-parent".into(), vec![late_file], cx);
    });

    let reopened = connected_session(cx, &fixture, "agent-parent");
    reopened.update(cx, |view, cx| {
        let mut host = view.live.value().expect("snapshot").clone();
        host.checkpoint = None;
        view.seed(host, cx);
    });
    cx.update(|cx| {
        assert!(
            crate::overview::changed_files(reopened.read(cx), cx)
                .1
                .is_empty(),
            "late checkpoint completion after final owner close must not strand global ReadChanges"
        );
    });
}
