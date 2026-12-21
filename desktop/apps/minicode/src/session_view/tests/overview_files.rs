use std::sync::Arc;

use super::*;
use crate::overview::Section;
use minicode_connection::minicode_protocol::files::SessionFile;
use minicode_ui::photos::Decoded;
use minicode_ui::viewer::Media;

const MB: u64 = 1024 * 1024;

fn generated(session: &str, block: &str, size: u64) -> serde_json::Value {
    json!({
        "sessionId": session, "blockId": block, "index": 0, "at": 0,
        "image": { "blobId": format!("blob-{block}"), "name": "generated-image",
                   "mimeType": "image/png", "size": size, "alt": format!("art {block}") }
    })
}

fn sent(
    block: &str,
    name: &str,
    mime: &str,
    kind: &str,
    origin: Option<&str>,
) -> serde_json::Value {
    let mut attachment = json!({
        "blobId": format!("blob-{block}"), "name": name, "mimeType": mime, "kind": kind, "size": 840 * 1024
    });
    if let Some(origin) = origin {
        attachment["origin"] = json!({ "kind": origin });
    }
    json!({ "sessionId": "s-1", "blockId": block, "index": 0, "at": 0, "attachment": attachment })
}

fn files(values: Vec<serde_json::Value>) -> Vec<SessionFile> {
    serde_json::from_value(json!(values)).expect("synthetic session files")
}

fn pixels() -> Decoded {
    let frame = image::Frame::new(image::RgbaImage::new(8, 8));
    Decoded::new(Arc::new(gpui::RenderImage::new([frame])), 8., 8.)
}

fn ready(opened: &mut Opened, blobs: &[&str]) {
    opened.view.update(opened.cx, |view, _| {
        for blob in blobs {
            view.transcript
                .set_image((*blob).to_owned(), ImageLoad::Ready(pixels()));
        }
    });
}

fn list(opened: &mut Opened, listed: Vec<SessionFile>) {
    opened
        .view
        .update(opened.cx, |view, cx| view.set_files(listed, cx));
    settle(opened.cx);
}

fn with_icon_worker(opened: &mut Opened) {
    opened.view.update(opened.cx, |view, cx| {
        view.set_agent_listing(
            AgentListing {
                paths: HashMap::from([("p".to_owned(), "/work/atlas".to_owned())]),
                ..AgentListing::default()
            },
            cx,
        );
        let watched = serde_json::from_value(json!([{
            "sessionId": "icon", "relation": "child", "reports": true,
            "row": { "projectId": "p", "title": "Icon worker", "status": "idle",
                     "needsInput": false, "createdAt": 1, "parentSessionId": "s-1" }
        }]))
        .expect("watched agents");
        view.take_agent_feeds(Some(watched), None, cx);
    });
}

fn bounds(cx: &mut gpui::VisualTestContext, selector: &str) -> gpui::Bounds<gpui::Pixels> {
    cx.debug_bounds(selector.to_owned().leak())
        .unwrap_or_else(|| panic!("{selector} is drawn"))
}

#[gpui::test]
fn the_artifacts_tab_shows_once_artifacts_or_files_exist_and_lists_images_artifacts_then_files(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    open_overview(&mut opened);
    assert!(opened.cx.debug_bounds("overview-tab-artifacts").is_none());
    let counts = |opened: &mut Opened| opened.view.read_with(opened.cx, SessionOverview::counts);
    assert!(!counts(&mut opened).tabs().contains(&Section::Artifacts));
    ready(&mut opened, &["blob-a"]);
    list(
        &mut opened,
        files(vec![
            generated("s-1", "a", 1024),
            sent(
                "pdf",
                "Diet Log spec v3.pdf",
                "application/pdf",
                "file",
                None,
            ),
            sent("mov", "logging-flow.mov", "video/quicktime", "file", None),
        ]),
    );
    let only_files = counts(&mut opened);
    assert_eq!(only_files.artifacts, 3);
    assert!(only_files.tabs().contains(&Section::Artifacts));
    opened.view.update(opened.cx, |view, cx| {
        view.artifacts = serde_json::from_value(json!([{
            "id": "plan", "kind": "document", "title": "Plan", "sessionId": "s-1",
            "createdAt": 0, "updatedAt": 0
        }]))
        .expect("artifact summaries");
        cx.notify();
    });
    settle(opened.cx);
    assert_eq!(counts(&mut opened).artifacts, 4);
    assert!(opened.cx.debug_bounds("overview-count-artifacts").is_some());
    click(opened.cx, "overview-tab-artifacts");
    assert_eq!(
        opened
            .overview
            .read_with(opened.cx, |overview, _| overview.selected()),
        Section::Artifacts
    );
    let image = bounds(opened.cx, "overview-file-s-1-a-0");
    let artifact = bounds(opened.cx, "overview-artifact-plan");
    let pdf = bounds(opened.cx, "overview-file-s-1-pdf-0");
    let mov = bounds(opened.cx, "overview-file-s-1-mov-0");
    assert!(
        image.bottom() <= artifact.top()
            && artifact.bottom() <= pdf.top()
            && pdf.bottom() <= mov.top(),
        "images, then artifacts, then files: {image:?} {artifact:?} {pdf:?} {mov:?}"
    );
}

#[gpui::test]
fn image_tiles_are_three_square_columns_inside_the_panel_and_shrink_with_it(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened.cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    open_overview(&mut opened);
    let blocks = ["a", "b", "c", "d"];
    ready(&mut opened, &["blob-a", "blob-b", "blob-c", "blob-d"]);
    list(
        &mut opened,
        files(
            blocks
                .iter()
                .map(|block| generated("s-1", block, 1024))
                .collect(),
        ),
    );
    click(opened.cx, "overview-tab-artifacts");
    let mut widths = Vec::new();
    for window in [px(1440.), px(320.)] {
        opened.cx.simulate_resize(gpui::size(window, px(900.)));
        settle(opened.cx);
        let panel = bounds(opened.cx, "session-overview");
        let tiles: Vec<_> = blocks
            .iter()
            .map(|block| bounds(opened.cx, &format!("overview-file-s-1-{block}-0")))
            .collect();
        for tile in &tiles {
            assert!(
                tile.left() >= panel.left() && tile.right() <= panel.right(),
                "{tile:?} inside {panel:?} at {window:?}"
            );
            assert!(
                (tile.size.width - tile.size.height).abs() < px(1.),
                "square {tile:?}"
            );
        }
        assert_eq!(tiles[0].top(), tiles[2].top());
        assert!(tiles[3].top() >= tiles[0].bottom());
        widths.push(tiles[0].size.width);
    }
    assert!(widths[1] < widths[0], "{widths:?}");
}

#[gpui::test]
fn the_second_tile_opens_the_viewer_on_every_ready_panel_image_starting_at_it(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    open_overview(&mut opened);
    ready(&mut opened, &["blob-a", "blob-b", "blob-c"]);
    list(
        &mut opened,
        files(vec![
            generated("s-1", "a", 1024),
            sent("pdf", "spec.pdf", "application/pdf", "file", None),
            generated("s-1", "b", 1024),
            generated("s-1", "c", 1024),
        ]),
    );
    click(opened.cx, "overview-tab-artifacts");
    click(opened.cx, "overview-file-s-1-b-0");
    opened.view.read_with(opened.cx, |view, _| {
        let viewing = view.viewer.viewing().expect("the viewer opens");
        let gallery = viewing.gallery();
        let names: Vec<_> = gallery
            .items()
            .iter()
            .map(|item| item.name.as_str())
            .collect();
        assert_eq!(names, ["art a", "art b", "art c"]);
        assert_eq!(gallery.start(), 1);
        assert!(
            gallery
                .items()
                .iter()
                .all(|item| matches!(item.media, Media::Image(_)))
        );
    });
}

#[gpui::test]
fn oversized_loading_and_unavailable_images_draw_their_state_tiles(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    opened.cx.simulate_a11y_activation();
    open_overview(&mut opened);
    opened.view.update(opened.cx, |view, _| {
        view.transcript
            .set_image("blob-loading".into(), ImageLoad::Loading);
        view.transcript
            .set_image("blob-gone".into(), ImageLoad::Failed("blob gone".into()));
    });
    ready(&mut opened, &["blob-phone"]);
    list(
        &mut opened,
        files(vec![
            generated("s-1", "over", 25 * MB),
            generated("s-1", "loading", 1024),
            generated("s-1", "gone", 1024),
            sent(
                "phone",
                "IMG_2041.PNG",
                "image/png",
                "image",
                Some("mobile"),
            ),
        ]),
    );
    click(opened.cx, "overview-tab-artifacts");
    for block in ["over", "loading", "gone", "phone"] {
        bounds(opened.cx, &format!("overview-file-s-1-{block}-0"));
    }
    bounds(opened.cx, "overview-phone-s-1-phone-0");
    let names: Vec<String> = opened.cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("accessibility tree")
            .controls()
            .into_iter()
            .map(|control| control.name)
            .collect()
    });
    for expected in [
        "art over, Over 20 MB",
        "Loading art loading",
        "art gone, unavailable",
        "Open IMG_2041.PNG full screen",
    ] {
        assert!(
            names.iter().any(|name| name == expected),
            "{expected} in {names:?}"
        );
    }
    click(opened.cx, "overview-file-s-1-over-0");
    assert!(
        opened
            .view
            .read_with(opened.cx, |view, _| view.viewer.viewing().is_none()),
        "an oversized tile opens nothing"
    );
}

#[gpui::test]
fn a_child_agent_file_and_artifact_carry_its_chip_which_opens_its_tab_and_own_items_carry_none(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened.cx.simulate_a11y_activation();
    with_icon_worker(&mut opened);
    opened.view.update(opened.cx, |view, cx| {
        view.artifacts = serde_json::from_value(json!([
            { "id": "child-art", "kind": "html", "title": "App icon preview", "sessionId": "icon",
              "createdAt": 0, "updatedAt": 0 },
            { "id": "own-art", "kind": "document", "title": "Plan", "sessionId": "s-1",
              "createdAt": 0, "updatedAt": 0 }
        ]))
        .expect("artifact summaries");
        cx.notify();
    });
    open_overview(&mut opened);
    ready(&mut opened, &["blob-icon", "blob-own"]);
    list(
        &mut opened,
        files(vec![
            generated("icon", "icon", 1024),
            generated("s-1", "own", 1024),
        ]),
    );
    click(opened.cx, "overview-tab-artifacts");
    assert!(
        opened
            .cx
            .debug_bounds("overview-producer-s-1-own-0")
            .is_none()
    );
    let chip = bounds(opened.cx, "overview-producer-icon-icon-0");
    let tile = bounds(opened.cx, "overview-file-icon-icon-0");
    assert!(tile.contains(&chip.origin) && chip.bottom() <= tile.bottom());
    let names: Vec<String> = opened.cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("accessibility tree")
            .controls()
            .into_iter()
            .map(|control| control.name)
            .collect()
    });
    assert!(
        names.iter().any(|name| name == "Open Icon worker"),
        "{names:?}"
    );
    let before = opened.events.borrow().len();
    click(opened.cx, "overview-producer-icon-icon-0");
    assert!(
        opened.events.borrow()[before..].contains(&SessionEvent::OpenSession("icon".into())),
        "{:?}",
        opened.events.borrow()
    );
    assert!(
        opened
            .view
            .read_with(opened.cx, |view, _| view.viewer.viewing().is_none()),
        "the chip opens the agent, not the image"
    );
    click(opened.cx, "overview-tab-artifacts");
    assert!(
        opened
            .cx
            .debug_bounds("overview-producer-own-art")
            .is_none()
    );
    let before = opened.events.borrow().len();
    click(opened.cx, "overview-producer-child-art");
    let events = opened.events.borrow();
    assert!(
        events[before..].contains(&SessionEvent::OpenSession("icon".into())),
        "{events:?}"
    );
    assert!(
        !events[before..]
            .iter()
            .any(|event| matches!(event, SessionEvent::OpenArtifact(_))),
        "the chip opens the agent, not the artifact: {events:?}"
    );
}

#[gpui::test]
fn a_files_listing_loads_under_its_own_key_and_leaves_the_feed_its_full_resolution_read(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    list(&mut opened, files(vec![generated("s-1", "x", 1024)]));
    opened.view.read_with(opened.cx, |view, _| {
        assert!(view.transcript.image("blob-x").is_none());
        assert!(view.transcript.image("files:blob-x").is_some());
    });
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            snapshot(json!([
                { "role": "user", "id": "u1", "text": "Draw it",
                  "turn": { "runId": "r1", "state": "settled" } },
                { "role": "image", "id": "x",
                  "image": { "blobId": "blob-x", "name": "generated-image",
                             "mimeType": "image/png", "size": 1024 } },
                { "role": "assistant", "id": "a1", "text": "Here it is." }
            ])),
            cx,
        )
    });
    settle(opened.cx);
    assert!(
        opened.view.read_with(opened.cx, |view, _| view
            .transcript
            .image("blob-x")
            .is_some()),
        "the feed reads the image itself instead of reusing the Files thumbnail"
    );
}
