use super::*;
use std::io::Cursor;

use gpui::ListOffset;
use minicode_app_client::rules::blobs::{Blob, encode_base64};
use minicode_ui::photos::{decoded_image_with_source, embedded_image_bytes};

use crate::session_view::feed_perf_tests::{apply, stress};

const SCREENSHOT: (u32, u32) = (2560, 1600);
const SCREENSHOT_BYTES: usize = 2560 * 1600 * 4;
const SMALL_COPY_BYTES: usize = 307 * 192 * 4;
const PHOTOS: usize = 2;
const TURNS: usize = 120;

fn screenshot_png(seed: u32, (width, height): (u32, u32)) -> Vec<u8> {
    let pixels = image::RgbaImage::from_fn(width, height, |x, y| {
        image::Rgba([(x / 64 + seed) as u8, (y / 64) as u8, 90, 255])
    });
    let mut bytes = Vec::new();
    pixels
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .expect("a png");
    bytes
}

fn screenshot(world: &mut MemoryWorld, seed: u32) -> Decoded {
    let bytes = screenshot_png(seed, SCREENSHOT);
    let source = Arc::new(Blob {
        name: "shot.png".into(),
        mime_type: "image/png".into(),
        size: bytes.len() as u64,
        bytes,
    });
    let svg = world.capture.app().update(|cx| cx.svg_renderer());
    decoded_image_with_source(source, svg).expect("a screenshot")
}

fn session(id: &str, blocks: Vec<serde_json::Value>) -> HostSession {
    serde_json::from_value(json!({
        "projectId": "p", "app": "minicode", "revision": 1, "status": "idle",
        "createdAt": 1, "updatedAt": 2,
        "session": {"id": id, "harness": "claude", "model": "claude:opus", "modelSettings": {},
            "runtimeMode": "supervised", "title": id, "cwd": "/synthetic/memory", "blocks": blocks}
    }))
    .expect("a synthetic session")
}

fn turn(index: usize, reply: String) -> [serde_json::Value; 2] {
    [
        json!({"role": "user", "id": format!("u{index}"), "text": format!("Prompt {index}"),
            "turn": {"runId": format!("r{index}"), "state": "settled"}}),
        json!({"role": "assistant", "id": format!("a{index}"), "text": reply}),
    ]
}

fn replies(id: &str) -> HostSession {
    session(
        id,
        (0..TURNS)
            .flat_map(|index| {
                let rows: String = (0..8)
                    .map(|row| format!("| Case {row} | `value_{row}` | **Passed** |\n"))
                    .collect();
                turn(
                    index,
                    format!(
                        "## Result {index}\n\nThe `module_{index}` change holds, with [a link](https://example.invalid/{index}).\n\n- Check the input\n- Keep the result\n\n| Check | Value | Result |\n|---|---|---|\n{rows}\n```rust\nfn module_{index}() {{}}\n```\n"
                    ),
                )
            })
            .collect(),
    )
}

fn show_tab(world: &mut MemoryWorld, id: &str) {
    world
        .window
        .update(world.capture.app(), |workspace, window, cx| {
            workspace.decks.open_agent(id);
            workspace.show_active(window, cx);
        })
        .expect("show the tab");
}

fn open_with_photos(
    world: &mut MemoryWorld,
    id: &str,
    host: HostSession,
    photos: Vec<(String, Decoded)>,
) -> Entity<SessionView> {
    let view = world.open_tab(id, host, Vec::new());
    world.settle();
    world.capture.app().update(|cx| {
        view.update(cx, |view, cx| {
            for (key, photo) in photos {
                crate::session_view::feed_perf_tests::set_image(view, key, ImageLoad::Ready(photo));
            }
            cx.notify();
        });
    });
    world.settle();
    view
}

fn image_bytes(world: &mut MemoryWorld, view: &Entity<SessionView>) -> usize {
    world
        .capture
        .app()
        .read_entity(view, |view, _| view.transcript().image_bytes())
}

fn photo(world: &mut MemoryWorld, view: &Entity<SessionView>, key: &str) -> Decoded {
    world.capture.app().read_entity(view, |view, _| {
        match view.transcript().image(key).expect("a photo") {
            ImageLoad::Ready(decoded) => decoded.clone(),
            other => panic!("{key} is {other:?}"),
        }
    })
}

#[test]
fn memory_regression_hidden_tab_holds_small_copies_of_its_large_images() {
    let ids = ["images".to_owned(), "other".to_owned()];
    let mut world = MemoryWorld::new(&ids);
    let photos: Vec<_> = (0..PHOTOS)
        .map(|index| {
            (
                format!("shot-{index}"),
                screenshot(&mut world, index as u32),
            )
        })
        .collect();
    let originals: Vec<Vec<u8>> = photos
        .iter()
        .map(|(_, photo)| photo.image.as_bytes(0).expect("pixels").to_vec())
        .collect();
    let mut blocks = turn(0, "Two screenshots.".into()).to_vec();
    blocks.extend(photos.iter().map(|(key, _)| {
        json!({"role": "image", "id": format!("i-{key}"),
            "image": {"blobId": key, "name": "shot.png", "mimeType": "image/png", "size": 1000}})
    }));
    let view = open_with_photos(&mut world, "images", session("images", blocks), photos);
    let shown = image_bytes(&mut world, &view);
    assert_eq!(shown, PHOTOS * (SCREENSHOT_BYTES + SMALL_COPY_BYTES));

    world.open_tab("other", session("other", Vec::new()), Vec::new());
    let hidden = image_bytes(&mut world, &view);
    eprintln!("PROBE hidden_images shown_bytes={shown} hidden_bytes={hidden} images={PHOTOS}");
    assert_eq!(hidden, PHOTOS * SMALL_COPY_BYTES);
    for index in 0..PHOTOS {
        let photo = photo(&mut world, &view, &format!("shot-{index}"));
        assert!(
            photo.is_thumbnail_only() && photo.encoded_source().is_some(),
            "the hidden tab can still zoom without the daemon"
        );
        assert_eq!((photo.width, photo.height), (2560., 1600.));
    }

    show_tab(&mut world, "images");
    assert_eq!(
        image_bytes(&mut world, &view),
        PHOTOS * SMALL_COPY_BYTES,
        "the small copy stays on screen while the image decodes"
    );
    world.settle();
    assert_eq!(image_bytes(&mut world, &view), shown);
    for (index, original) in originals.iter().enumerate() {
        let photo = photo(&mut world, &view, &format!("shot-{index}"));
        assert!(!photo.is_thumbnail_only());
        assert_eq!(photo.image.as_bytes(0), Some(original.as_slice()));
    }
}

#[test]
fn memory_regression_an_image_that_arrives_or_decodes_while_hidden_stays_small() {
    let ids = ["images".to_owned(), "other".to_owned()];
    let mut world = MemoryWorld::new(&ids);
    let first = screenshot(&mut world, 1);
    let late = screenshot(&mut world, 2);
    let view = open_with_photos(
        &mut world,
        "images",
        session("images", Vec::new()),
        vec![("first".into(), first)],
    );
    for _ in 0..3 {
        show_tab(&mut world, "other");
        show_tab(&mut world, "images");
    }
    show_tab(&mut world, "other");
    world.capture.app().update(|cx| {
        view.update(cx, |view, _| {
            crate::session_view::feed_perf_tests::set_image(
                view,
                "late".into(),
                ImageLoad::Ready(late),
            );
        });
    });
    world.settle();
    assert_eq!(image_bytes(&mut world, &view), 2 * SMALL_COPY_BYTES);
    show_tab(&mut world, "images");
    world.settle();
    assert_eq!(
        image_bytes(&mut world, &view),
        2 * (SCREENSHOT_BYTES + SMALL_COPY_BYTES)
    );
}

#[test]
fn memory_regression_hidden_tab_keeps_reply_text_without_parsed_replies() {
    let ids = ["replies".to_owned(), "other".to_owned()];
    let mut world = MemoryWorld::new(&ids);
    let host = replies("replies");
    let texts = stress::model_texts(&host);
    let view = world.open_tab("replies", host, Vec::new());
    world.settle();
    let place = ListOffset {
        item_ix: 31,
        offset_in_item: gpui::px(7.),
    };
    world.capture.app().update(|cx| {
        view.update(cx, |view, cx| {
            let state = view.transcript().feed().state();
            state.pause_following_tail();
            state.scroll_to(place);
            cx.notify();
        })
    });
    world.settle();
    let facts = |world: &mut MemoryWorld| {
        world.capture.app().read_entity(&view, |view, _| {
            let transcript = view.transcript();
            for (id, text) in &texts {
                assert_eq!(transcript.prepared_text(id), Some(text.as_str()), "{id}");
            }
            let top = transcript.feed().state().logical_scroll_top();
            let blocks = &view.live().value().expect("a session").session.blocks;
            (
                (top.item_ix, top.offset_in_item),
                crate::transcript_find::find_blocks(blocks, "module_7 "),
                transcript.feed().state().max_offset_for_scrollbar(),
            )
        })
    };
    let parsed = |world: &mut MemoryWorld| {
        world
            .capture
            .app()
            .read_entity(&view, |view, _| view.transcript().parsed_replies())
    };
    let before = facts(&mut world);
    assert_eq!(parsed(&mut world), TURNS);

    world.open_tab("other", session("other", Vec::new()), Vec::new());
    assert_eq!(parsed(&mut world), 0, "a hidden tab parses nothing ahead");
    assert_eq!(facts(&mut world), before);

    show_tab(&mut world, "replies");
    world.settle();
    assert_eq!(parsed(&mut world), TURNS);
    assert_eq!(facts(&mut world), before);
}

#[test]
fn a_reply_that_streams_in_a_hidden_tab_is_whole_when_the_tab_returns() {
    let ids = ["live".to_owned(), "other".to_owned()];
    let mut world = MemoryWorld::new(&ids);
    let mut host = serde_json::to_value(replies("live")).expect("json");
    host["status"] = json!("running");
    host["session"]["busy"] = json!(true);
    let last = host["session"]["blocks"].as_array().expect("blocks").len() - 2;
    host["session"]["blocks"][last]["turn"]["state"] = json!("running");
    let host: HostSession = serde_json::from_value(host).expect("a running session");
    let mut texts = stress::model_texts(&host);
    let mut header = host.clone();
    header.session.blocks.clear();
    let view = world.open_tab("live", host, Vec::new());
    world.open_tab("other", session("other", Vec::new()), Vec::new());
    let tail = format!("a{}", TURNS - 1);
    for index in 0..5 {
        let sync = stress::delta(&mut header, &mut texts, &tail, &format!(" Clause {index}."));
        world.capture.app().update(|cx| {
            view.update(cx, |view, cx| {
                apply(view, vec![stress::Mutation::Sync(Box::new(sync))], cx)
            })
        });
        world.settle();
    }
    let parsed = world
        .capture
        .app()
        .read_entity(&view, |view, _| view.transcript().parsed_replies());
    assert_eq!(parsed, 1, "only the growing reply stays parsed");
    show_tab(&mut world, "live");
    world.settle();
    world.capture.app().read_entity(&view, |view, _| {
        for (id, text) in &texts {
            assert_eq!(
                view.transcript().prepared_text(id),
                Some(text.as_str()),
                "{id}"
            );
        }
    });
}

fn embedded(id: &str, seed: u32) -> HostSession {
    let source = encode_base64(&screenshot_png(seed, SCREENSHOT));
    session(
        id,
        turn(0, format!("![shot](data:image/png;base64,{source})")).to_vec(),
    )
}

fn embedded_bytes(world: &mut MemoryWorld) -> usize {
    world.capture.app().update(embedded_image_bytes)
}

#[test]
fn memory_regression_embedded_images_leave_with_their_tab() {
    let ids = ["embedded".to_owned(), "other".to_owned()];
    let mut world = MemoryWorld::new(&ids);
    let view = world.open_tab("embedded", embedded("embedded", 5), Vec::new());
    world.settle();
    let shown = embedded_bytes(&mut world);
    assert_eq!(shown, SCREENSHOT_BYTES);
    world.open_tab("other", session("other", Vec::new()), Vec::new());
    let hidden = embedded_bytes(&mut world);
    assert_eq!(hidden, SMALL_COPY_BYTES);
    show_tab(&mut world, "embedded");
    world.settle();
    assert_eq!(
        embedded_bytes(&mut world),
        SCREENSHOT_BYTES + SMALL_COPY_BYTES
    );
    drop(view);
    world.close_all_tabs();
    let closed = embedded_bytes(&mut world);
    eprintln!(
        "PROBE embedded_images shown_bytes={shown} hidden_bytes={hidden} closed_bytes={closed}"
    );
    assert_eq!(closed, SMALL_COPY_BYTES);
}

const FRAMED_IMAGE: &[u8] = b"<svg xmlns='http://www.w3.org/2000/svg' width='120' height='20'><rect x='4' y='4' width='112' height='12' fill='#5a0004'/></svg>";
const DRAWING: &str = "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 640 40'><rect width='640' height='40' fill='#223344'/><circle cx='320' cy='20' r='16' fill='#ff8844'/></svg>";

fn limited_after_drawings(limit: serde_json::Value) -> HostSession {
    let source = encode_base64(FRAMED_IMAGE);
    let mut blocks = turn(
        0,
        format!(
            "```mermaid\ngraph LR\n  A --> B\n```\n\n![shot](data:image/svg+xml;base64,{source})"
        ),
    )
    .to_vec();
    blocks.push(
        json!({"role": "visual", "id": "v0", "title": "Chart", "revision": 1,
        "blocks": [{"kind": "svg", "svg": DRAWING}]}),
    );
    let mut limited = turn(1, "You've hit your 5-hour limit · resets 3am".into());
    limited[0]["turn"]["quota"] =
        json!({"reason": "usageLimit", "accountId": "a-1", "window": "session"});
    blocks.extend(limited);
    let mut host = session("drawings", blocks);
    host.session.usage_limit = serde_json::from_value(limit).expect("a usage limit");
    host
}

fn name_the_account(world: &mut MemoryWorld, view: &Entity<SessionView>) {
    world.capture.app().update(|cx| {
        view.update(cx, |view, cx| {
            crate::session_view::feed_perf_tests::name_limit_account(view, "a-1", "Work login");
            cx.notify();
        })
    });
}

fn drawn_feed(world: &mut MemoryWorld, view: &Entity<SessionView>) -> [image::RgbaImage; 2] {
    let end = world
        .capture
        .app()
        .read_entity(view, |view, _| view.transcript().feed().rows().len());
    [0, end].map(|item_ix| {
        world.capture.app().update(|cx| {
            view.update(cx, |view, cx| {
                let state = view.transcript().feed().state();
                state.pause_following_tail();
                state.scroll_to(ListOffset {
                    item_ix,
                    offset_in_item: gpui::px(0.),
                });
                cx.notify();
            })
        });
        world.settle();
        world
            .capture
            .app()
            .update(|cx| view.update(cx, |_, cx| cx.notify()));
        world.settle();
        feed_pixels(world, view)
    })
}

fn feed_pixels(world: &mut MemoryWorld, view: &Entity<SessionView>) -> image::RgbaImage {
    let bounds = world.capture.app().read_entity(view, |view, _| {
        view.transcript().feed().state().viewport_bounds()
    });
    let window: AnyWindowHandle = world.window.into();
    let shot = world
        .capture
        .app()
        .capture_screenshot(window)
        .expect("the Metal headless renderer draws the feed");
    let scale = world
        .capture
        .app()
        .update_window(window, |_, window, _| window.scale_factor())
        .expect("the window's scale");
    let device = |value: gpui::Pixels| (f32::from(value) * scale) as u32;
    image::imageops::crop_imm(
        &shot,
        device(bounds.left()),
        device(bounds.top()),
        device(bounds.size.width),
        device(bounds.size.height),
    )
    .to_image()
}

fn changed_pixels(a: &[image::RgbaImage; 2], b: &[image::RgbaImage; 2]) -> [usize; 2] {
    [0, 1].map(|end| {
        assert_eq!(a[end].dimensions(), b[end].dimensions());
        let pixels = a[end].pixels().zip(b[end].pixels());
        pixels.filter(|(a, b)| a != b).count()
    })
}

#[test]
fn a_returning_tab_draws_its_diagram_drawing_image_and_limit_card_as_before() {
    let ids = ["drawings".to_owned(), "other".to_owned()];
    let mut world = MemoryWorld::new(&ids);
    let holds = limited_after_drawings(json!({}));
    let view = world.open_tab("drawings", holds.clone(), Vec::new());
    name_the_account(&mut world, &view);
    let before = drawn_feed(&mut world, &view);

    world.open_tab("other", session("other", Vec::new()), Vec::new());
    world.capture.app().update(|cx| {
        minicode_ui::visuals::release_cached_drawings(cx);
        minicode_ui::markdown::release_cached_diagrams(cx);
    });
    show_tab(&mut world, "drawings");
    let returned = drawn_feed(&mut world, &view);
    assert_eq!(
        changed_pixels(&before, &returned),
        [0, 0],
        "after a hidden spell"
    );

    show_tab(&mut world, "other");
    let mut cleared = holds;
    cleared.session.blocks.clear();
    cleared.session.usage_limit = None;
    let base = cleared.revision;
    cleared.revision += 1;
    let sync = minicode_connection::minicode_protocol::sessions::SessionSync::Delta {
        base,
        value: cleared,
        block_ids: None,
        blocks: Vec::new(),
        appends: Vec::new(),
    };
    world.capture.app().update(|cx| {
        view.update(cx, |view, cx| {
            apply(view, vec![stress::Mutation::Sync(Box::new(sync))], cx)
        })
    });
    show_tab(&mut world, "drawings");
    let over = drawn_feed(&mut world, &view);

    let mut fresh = MemoryWorld::new(&ids);
    let view = fresh.open_tab("drawings", limited_after_drawings(json!(null)), Vec::new());
    name_the_account(&mut fresh, &view);
    let opened = drawn_feed(&mut fresh, &view);
    assert_eq!(
        changed_pixels(&opened, &over),
        [0, 0],
        "a tab whose limit ended while hidden differs from a newly opened one"
    );
}

fn heap_over_tabs(kind: &str, mut open: impl FnMut(&mut MemoryWorld, usize, &str)) {
    const TABS: usize = 8;
    let ids: Vec<String> = (0..TABS).map(|index| format!("{kind}-{index}")).collect();
    let mut world = MemoryWorld::new(&ids);
    let empty = soak::live_heap_mib();
    for (index, id) in ids.iter().enumerate() {
        open(&mut world, index, id);
        world.settle();
    }
    let opened = soak::live_heap_mib();
    world.close_all_tabs();
    eprintln!(
        "PROBE hidden_tabs kind={kind} tabs={TABS} empty_mib={empty:.1} opened_mib={opened:.1} added_mib={:.1} after_close_mib={:.1}",
        opened - empty,
        soak::live_heap_mib() - empty,
    );
}

#[test]
#[ignore = "memory profiling probe; run explicitly with --ignored --nocapture --test-threads=1"]
fn memory_probe_hidden_tabs() {
    heap_over_tabs("replies", |world, _, id| {
        world.open_tab(id, synthetic_session(id, 600, 0), Vec::new());
    });
    heap_over_tabs("images", |world, index, id| {
        let photo = screenshot(world, index as u32);
        let host = synthetic_session(id, 60, 1);
        let key = format!("{id}-img-0");
        open_with_photos(world, id, host, vec![(key, photo)]);
    });
    heap_over_tabs("embedded", |world, index, id| {
        world.open_tab(id, embedded(id, index as u32), Vec::new());
    });
}
