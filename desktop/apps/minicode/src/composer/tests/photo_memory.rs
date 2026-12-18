use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AnyWindowHandle, Entity, px, size};
use minicode_connection::machines::{MachineId, Machines};
use minicode_connection::minicode_protocol::sessions::{
    Attachment, AttachmentKind, HostSession, QueuedMessage,
};
use minicode_launch::headless::Capture;
use minicode_ui::draft_files::{Bytes, DraftFile};
use minicode_ui::photos::{Decoded, ImageLoad};

use super::*;

struct ComposerHost {
    primary: Option<Entity<Composer>>,
    secondary: Option<Entity<Composer>>,
}

impl Render for ComposerHost {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(minicode_ui::theme(cx).bg)
            .flex()
            .flex_col()
            .justify_end()
            .gap(px(12.))
            .p(px(16.))
            .children(self.primary.clone())
            .children(self.secondary.clone())
    }
}

fn synthetic_photo(seed: usize, width: u32, height: u32) -> Decoded {
    let pixels = image::RgbaImage::from_fn(width, height, |x, y| {
        image::Rgba([
            ((x + seed as u32) % 251) as u8,
            ((y + seed as u32 * 3) % 241) as u8,
            ((x ^ y) as usize + seed) as u8,
            255,
        ])
    });
    Decoded::with_thumbnail(
        Arc::new(gpui::RenderImage::new([image::Frame::new(pixels)])),
        width as f32,
        height as f32,
    )
}

fn photo_file(id: &str, path: &str, photo: Decoded) -> DraftFile {
    let mut file = DraftFile::new(
        Bytes::Path(std::path::PathBuf::from(path)),
        &format!("{id}.png"),
        Some("image/png"),
        4096,
    );
    file.id = id.to_owned();
    file.photo = Some(photo);
    file
}

fn attachment_of(id: &str, path: &str) -> Attachment {
    Attachment {
        blob_id: None,
        path: Some(path.to_owned()),
        name: format!("{id}.png"),
        mime_type: "image/png".to_owned(),
        size: 4096,
        kind: AttachmentKind::Image,
        origin: None,
    }
}

struct ComposerWorld {
    capture: Capture,
    window: gpui::WindowHandle<ComposerHost>,
    machine: Machine,
    _runtime: tokio::runtime::Runtime,
    _data: tempfile::TempDir,
}

impl ComposerWorld {
    fn new() -> Self {
        let runtime = minicode_connection::runtime().expect("composer memory test runtime");
        let data = tempfile::tempdir().expect("composer memory test data");
        let mut capture = Capture::new(minicode_ui::IconAssets);
        capture.app().update(|cx| {
            crate::settings::runtime::init(data.path(), cx);
            let theme = derive_theme(&DEFAULT_APPEARANCE);
            cx.set_global(FieldColors::minicode(&theme));
            cx.set_global(theme);
        });
        let machines = capture
            .app()
            .new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        let machine = Machine {
            machines,
            id: MachineId::local(),
        };
        let primary_machine = machine.clone();
        let window = capture
            .app()
            .open_window(size(px(1200.), px(800.)), |_, cx| {
                let primary = cx.new(|cx| Composer::new(None, false, primary_machine, cx));
                cx.new(|_| ComposerHost {
                    primary: Some(primary),
                    secondary: None,
                })
            })
            .expect("composer host window");
        let mut world = Self {
            capture,
            window,
            machine,
            _runtime: runtime,
            _data: data,
        };
        world.settle();
        world
    }

    fn settle(&mut self) {
        let handle: AnyWindowHandle = self.window.into();
        for _ in 0..5 {
            self.capture.app().run_until_parked();
            self.capture
                .app()
                .update_window(handle, |_, window, cx| {
                    window.simulate_next_frame(cx);
                    window.refresh();
                })
                .expect("draw frame");
        }
        self.capture.app().run_until_parked();
    }

    fn primary(&mut self) -> Entity<Composer> {
        self.window
            .update(self.capture.app(), |host, _, _| {
                host.primary.clone().expect("primary composer")
            })
            .expect("read primary")
    }
}

#[test]
fn composer_draft_photo_remove_replace_send_and_close_reclaim_atlas() {
    let mut world = ComposerWorld::new();
    let baseline = gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles;
    let composer = world.primary();
    let handle: AnyWindowHandle = world.window.into();

    let first = photo_file(
        "shot-1",
        "/synthetic/shot-1.png",
        synthetic_photo(1, 1024, 768),
    );
    let first_open = first.clone();
    world.capture.app().update(|cx| {
        composer.update(cx, |composer, cx| {
            composer.files = vec![first];
            cx.notify();
        });
    });
    world.settle();
    let thumb_bytes = gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles;
    assert!(
        thumb_bytes > baseline,
        "attached draft thumbnail uploads to MetalAtlas"
    );

    world
        .capture
        .app()
        .update_window(handle, |_, window, cx| {
            composer.update(cx, |composer, cx| {
                composer.open_file(&first_open, window, cx);
            });
        })
        .expect("open draft photo viewer");
    drop(first_open);
    world.settle();
    assert!(
        gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles >= baseline + 3 * 1024 * 1024,
        "full-screen viewer preserves full 1024x768 resolution"
    );

    world
        .capture
        .app()
        .update_window(handle, |_, window, cx| {
            composer.update(cx, |composer, cx| composer.close_photo(window, cx));
        })
        .expect("close draft photo viewer");
    world.capture.app().advance_clock(Duration::from_secs(1));
    world.settle();

    world.capture.app().update(|cx| {
        composer.update(cx, |composer, cx| composer.remove_file("shot-1", cx));
    });
    world.settle();
    assert_eq!(
        gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles,
        baseline,
        "removing a draft photo and closing its viewer must reclaim both thumbnail and full-res atlas textures"
    );

    let replace_a = photo_file(
        "shot-a",
        "/synthetic/shot-a.png",
        synthetic_photo(2, 800, 600),
    );
    let replace_b = photo_file(
        "shot-b",
        "/synthetic/shot-b.png",
        synthetic_photo(3, 800, 600),
    );
    world.capture.app().update(|cx| {
        composer.update(cx, |composer, cx| {
            composer.files = vec![replace_a];
            cx.notify();
        });
    });
    world.settle();
    let one_thumb = gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles;
    world.capture.app().update(|cx| {
        composer.update(cx, |composer, cx| {
            composer.restore_draft(
                Draft {
                    text: String::new(),
                    selection: Selection::caret(0),
                    files: vec![replace_b],
                    mcp_tags: Vec::new(),
                    automations: Vec::new(),
                    editing: false,
                    folder_placed: false,
                    workspace_preparation: Default::default(),
                },
                cx,
            );
        });
    });
    world.settle();
    assert_eq!(
        gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles,
        one_thumb,
        "replacing draft files must release the replaced photo thumbnail"
    );

    world.capture.app().update(|cx| {
        composer.update(cx, |composer, cx| {
            let attachment = attachment_of("shot-b", "/synthetic/shot-b.png");
            let id = composer.files[0].id.clone();
            composer.emit_with_files("hello".into(), false, vec![(id, attachment)], cx);
            composer.clear(cx);
        });
    });
    world.settle();
    world.capture.app().update(|cx| {
        composer.update(cx, |composer, cx| {
            assert!(
                !composer.sent_photos.is_empty(),
                "sent photo stays available while delivery is pending"
            );
            composer.prune_delivery(&HashSet::new(), cx);
            cx.notify();
        });
    });
    world.settle();
    assert_eq!(
        gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles,
        baseline,
        "settled sent draft photo must release its atlas entry"
    );

    let shared = synthetic_photo(4, 900, 600);
    let file_one = photo_file("shared-1", "/synthetic/shared.png", shared.clone());
    let file_two = photo_file("shared-2", "/synthetic/shared.png", shared);
    let second_machine = world.machine.clone();
    world
        .window
        .update(world.capture.app(), |host, _, cx| {
            composer.update(cx, |composer, cx| {
                composer.files = vec![file_one];
                cx.notify();
            });
            let secondary = cx.new(|cx| {
                let mut other = Composer::new(None, false, second_machine, cx);
                other.files = vec![file_two];
                other
            });
            host.secondary = Some(secondary);
            cx.notify();
        })
        .expect("mount two composers sharing one photo");
    world.settle();
    let shared_bytes = gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles;
    assert!(shared_bytes > baseline);

    drop(composer);
    world
        .window
        .update(world.capture.app(), |host, _, cx| {
            host.primary = None;
            cx.notify();
        })
        .expect("close primary composer");
    world.settle();
    assert_eq!(
        gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles,
        shared_bytes,
        "closing one composer must preserve an active shared photo owner"
    );

    world
        .window
        .update(world.capture.app(), |host, _, cx| {
            host.secondary = None;
            cx.notify();
        })
        .expect("close secondary composer");
    world.settle();
    assert_eq!(
        gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles,
        baseline,
        "closing the final composer owner must release its atlas textures"
    );
}

#[test]
fn queued_editor_and_queue_images_reclaim_atlas_on_prune_and_close() {
    let mut world = ComposerWorld::new();
    let baseline = gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles;
    let composer = world.primary();
    let attachment = attachment_of("queued-shot", "/synthetic/queued-shot.png");
    let key = minicode_ui::draft_files::attachment_key(&attachment).expect("attachment key");
    let make_host = |queued: Vec<QueuedMessage>| -> HostSession {
        serde_json::from_value(serde_json::json!({
            "projectId": "p",
            "app": "minicode",
            "revision": 1,
            "status": "running",
            "createdAt": 1,
            "updatedAt": 2,
            "session": {
                "id": "queued-mem",
                "harness": "claude",
                "model": "claude:opus",
                "modelSettings": {},
                "runtimeMode": "supervised",
                "title": "Queued Memory",
                "cwd": "/synthetic",
                "busy": true,
                "queuedMessages": queued,
                "blocks": []
            }
        }))
        .expect("host session")
    };
    let queued_row: QueuedMessage = serde_json::from_value(serde_json::json!({
        "id": "q1",
        "text": "follow up",
        "attachments": [attachment.clone()],
    }))
    .expect("queued message");
    world.capture.app().update(|cx| {
        composer.update(cx, |composer, cx| {
            composer.follow_backend_queue(&make_host(Vec::new()), cx);
            let queue = composer.backend_queue.queue.clone().expect("mounted queue");
            queue.update(cx, |queue, _| {
                queue
                    .images
                    .insert(key.clone(), ImageLoad::Ready(synthetic_photo(7, 800, 600)));
            });
            composer.follow_backend_queue(&make_host(vec![queued_row]), cx);
            cx.notify();
        });
    });
    world.settle();
    assert!(
        gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles >= baseline + 190 * 1024,
        "queued chip thumbnail uploads to MetalAtlas"
    );

    world.capture.app().update(|cx| {
        composer.update(cx, |composer, cx| {
            composer.follow_backend_queue(&make_host(Vec::new()), cx);
            cx.notify();
        });
    });
    world.settle();
    let settled = gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles;
    assert!(
        settled < baseline + 16 * 1024,
        "pruning a removed queued message must release its cached atlas thumbnail: settled={settled}"
    );

    let queued_row_2: QueuedMessage = serde_json::from_value(serde_json::json!({
        "id": "q2",
        "text": "second",
        "attachments": [attachment],
    }))
    .expect("queued message 2");
    world.capture.app().update(|cx| {
        composer.update(cx, |composer, cx| {
            let queue = composer.backend_queue.queue.clone().expect("mounted queue");
            queue.update(cx, |queue, _| {
                queue
                    .images
                    .insert(key.clone(), ImageLoad::Ready(synthetic_photo(8, 800, 600)));
            });
            composer.follow_backend_queue(&make_host(vec![queued_row_2]), cx);
            cx.notify();
        });
    });
    world.settle();
    assert!(gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles >= settled + 190 * 1024);

    drop(composer);
    world
        .window
        .update(world.capture.app(), |host, _, cx| {
            host.primary = None;
            cx.notify();
        })
        .expect("close composer with queue");
    world.settle();
    assert_eq!(
        gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles,
        settled,
        "closing a composer with a mounted queue must release queue image atlas entries"
    );
}

struct EmptyWindow;

impl Render for EmptyWindow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

#[test]
fn queued_photo_pruned_while_owner_covered_reclaims_atlas_after_other_window_frames() {
    let mut world = ComposerWorld::new();
    let other: AnyWindowHandle = world
        .capture
        .app()
        .open_window(size(px(400.), px(300.)), |_, cx| cx.new(|_| EmptyWindow))
        .expect("other active window")
        .into();
    world.settle();
    let baseline = gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles;
    let composer = world.primary();
    let attachment = attachment_of("covered-queued-shot", "/synthetic/covered-queued-shot.png");
    let key = minicode_ui::draft_files::attachment_key(&attachment).expect("attachment key");
    let make_host = |queued: Vec<QueuedMessage>| -> HostSession {
        serde_json::from_value(serde_json::json!({
            "projectId": "p",
            "app": "minicode",
            "revision": 1,
            "status": "running",
            "createdAt": 1,
            "updatedAt": 2,
            "session": {
                "id": "covered-queued-mem",
                "harness": "claude",
                "model": "claude:opus",
                "modelSettings": {},
                "runtimeMode": "supervised",
                "title": "Covered Queued Memory",
                "cwd": "/synthetic",
                "busy": true,
                "queuedMessages": queued,
                "blocks": []
            }
        }))
        .expect("host session")
    };
    let queued_row: QueuedMessage = serde_json::from_value(serde_json::json!({
        "id": "q-covered",
        "text": "follow up while covered",
        "attachments": [attachment],
    }))
    .expect("queued message");
    let photo = synthetic_photo(19, 800, 600);
    let weak_full = Arc::downgrade(&photo.image);
    let weak_thumb = Arc::downgrade(&photo.thumbnail());
    let mut chip_file = DraftFile::from_attachment(attachment.clone());
    chip_file.photo = Some(photo.clone());
    let stale_gallery =
        minicode_ui::draft_files::gallery(std::slice::from_ref(&chip_file), &chip_file.id, None);
    drop(chip_file);
    world.capture.app().update(|cx| {
        composer.update(cx, |composer, cx| {
            composer.follow_backend_queue(&make_host(Vec::new()), cx);
            let queue = composer.backend_queue.queue.clone().expect("mounted queue");
            queue.update(cx, |queue, _| {
                queue.images.insert(key.clone(), ImageLoad::Ready(photo));
            });
            composer.follow_backend_queue(&make_host(vec![queued_row]), cx);
            cx.notify();
        });
    });
    world.settle();
    assert!(
        gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles >= baseline + 190 * 1024,
        "queued chip thumbnail uploads to MetalAtlas"
    );

    world.capture.app().update(|cx| {
        composer.update(cx, |composer, cx| {
            composer.follow_backend_queue(&make_host(Vec::new()), cx);
        });
    });
    world.capture.app().run_until_parked();

    for frame in 0..6 {
        let ran = world
            .capture
            .app()
            .update_window(other, |_, window, cx| {
                let ran = window.simulate_next_frame(cx);
                window.refresh();
                ran
            })
            .expect("other window frame");
        world.capture.app().run_until_parked();
        if frame >= 4 {
            assert_eq!(
                ran, 0,
                "unrelated active window must not keep rescheduling frame callbacks"
            );
        }
    }

    drop(stale_gallery);
    world.settle();
    assert!(
        weak_full.upgrade().is_none(),
        "full image must expire after covered owner redraws"
    );
    assert!(
        weak_thumb.upgrade().is_none(),
        "thumbnail image must expire after covered owner redraws"
    );
    let after = gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles;
    assert!(
        after < baseline + 16 * 1024,
        "pruned queued photo must reclaim MetalAtlas tile even after another window exhausted retries: after={after}, baseline={baseline}"
    );
}
