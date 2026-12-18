use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AnyWindowHandle, Entity, WeakEntity};
use minicode_connection::minicode_protocol::sessions::HostSession;
use minicode_ui::photos::{Decoded, ImageLoad};
use serde_json::json;

use super::animation_perf_tests::long_turns;
use super::*;
use crate::session_view::scroll_perf_tests::bench;

mod hidden_tabs;
mod soak;

fn vmmap_summary() -> String {
    let pid = std::process::id().to_string();
    let output = std::process::Command::new("vmmap")
        .args(["-summary", &pid])
        .output()
        .expect("vmmap -summary");
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .filter(|line| {
            line.contains("Physical footprint")
                || line.contains("MALLOC_")
                || line.contains("IOAccelerator")
                || line.contains("IOSurface")
                || line.contains("TOTAL")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn rss_mib() -> f64 {
    let pid = std::process::id().to_string();
    let output = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &pid])
        .output()
        .expect("ps rss");
    let kb: f64 = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .unwrap_or(0.);
    (kb / 1024. * 100.).round() / 100.
}

fn mib(bytes: u64) -> f64 {
    (bytes as f64 / (1024. * 1024.) * 100.).round() / 100.
}

fn snapshot_json(label: &str) -> serde_json::Value {
    let gpu = gpui_apple::metal_renderer::gpu_memory();
    json!({
        "label": label,
        "rss_mib": rss_mib(),
        "gpu_alloc_mib": mib(gpu.allocated),
        "atlas_poly_mib": mib(gpu.atlas.polychrome),
        "atlas_mono_mib": mib(gpu.atlas.monochrome),
        "atlas_img_mib": mib(gpu.atlas.image_tiles),
        "atlas_svg_mib": mib(gpu.atlas.svg_tiles),
        "atlas_glyph_mib": mib(gpu.atlas.glyph_tiles),
        "atlas_textures": gpu.atlas.textures,
        "gpu_scratch_mib": mib(gpu.scratch),
    })
}

fn synthetic_session(id: &str, blocks: usize, images: usize) -> HostSession {
    let mut value = long_turns(blocks);
    value["session"]["id"] = json!(id);
    value["session"]["title"] = json!(format!("Session {id}"));
    value["session"]["cwd"] = json!("/synthetic/memory");
    if images > 0 {
        let attachments: Vec<_> = (0..images)
            .map(|index| {
                json!({
                    "blobId": format!("{id}-img-{index}"),
                    "name": format!("shot-{index}.png"),
                    "mimeType": "image/png",
                    "kind": "image",
                    "size": 1_200_000,
                })
            })
            .collect();
        if let Some(first) = value["session"]["blocks"]
            .as_array_mut()
            .and_then(|blocks| blocks.first_mut())
        {
            first["attachments"] = json!(attachments);
        }
    }
    serde_json::from_value(value).expect("synthetic session")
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

struct MemoryWorld {
    capture: minicode_launch::headless::Capture,
    window: gpui::WindowHandle<Workspace>,
    _runtime: tokio::runtime::Runtime,
    data: tempfile::TempDir,
}

impl MemoryWorld {
    fn new(session_ids: &[String]) -> Self {
        let runtime = minicode_connection::runtime().expect("memory test runtime");
        let data = tempfile::tempdir().expect("memory test data");
        let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
        capture
            .app()
            .update(|cx| crate::settings::runtime::init(data.path(), cx));
        let machines = capture.app().new(|_| {
            minicode_connection::machines::Machines::new(
                runtime.handle().clone(),
                crate::app::client_options(),
            )
        });
        let machine = crate::machine::Machine {
            machines,
            id: minicode_connection::machines::MachineId("synthetic".into()),
        };
        let settings = DeviceSettings::load(data.path());
        let window = capture
            .app()
            .open_window(bench::VIEWPORT, |_, cx| {
                cx.new(|cx| Workspace::new(None, settings, None, None, false, cx))
            })
            .expect("off-screen memory Workspace");
        bench::settle(&mut capture, window.into());
        let summaries: Vec<_> = session_ids
            .iter()
            .enumerate()
            .map(|(index, id)| {
                json!({
                    "id": id,
                    "projectId": "p",
                    "revision": 1,
                    "status": "idle",
                    "createdAt": 1 + index,
                    "updatedAt": 2 + index,
                    "title": format!("Session {id}"),
                    "harness": "claude",
                    "cwd": "/synthetic/memory",
                    "model": "claude:opus",
                    "runtimeMode": "supervised",
                })
            })
            .collect();
        window
            .update(capture.app(), |workspace, _, cx| {
                workspace.machine = Some(machine);
                workspace.environment_id = Some("synthetic".into());
                workspace.shown_connection = ConnectionState::Connected;
                workspace.restore = Restore::Applied;
                workspace.sessions =
                    crate::sessions::SessionList::new(vec![crate::sessions::ProjectRef {
                        id: "p".into(),
                        cwd: "/synthetic/memory".into(),
                        listed: true,
                        look: Default::default(),
                    }]);
                workspace
                    .sessions
                    .apply_snapshot(
                        "p",
                        serde_json::from_value(json!(summaries)).expect("summaries"),
                    )
                    .expect("project snapshot");
                workspace.refresh_rail(cx);
                cx.notify();
            })
            .expect("seed workspace");
        bench::settle(&mut capture, window.into());
        Self {
            capture,
            window,
            _runtime: runtime,
            data,
        }
    }

    fn settle(&mut self) {
        let handle: AnyWindowHandle = self.window.into();
        for _ in 0..4 {
            self.capture.app().run_until_parked();
            self.capture
                .app()
                .update_window(handle, |_, window, cx| window.simulate_next_frame(cx))
                .expect("draw frame");
        }
        self.capture.app().run_until_parked();
    }

    fn open_tab(
        &mut self,
        id: &str,
        host: HostSession,
        photos: Vec<(String, Decoded)>,
    ) -> Entity<SessionView> {
        let view = self
            .window
            .update(self.capture.app(), |workspace, window, cx| {
                workspace.decks.open_agent(id);
                workspace.show_active(window, cx);
                workspace.open.clone().expect("open session view")
            })
            .expect("open tab");
        self.capture.app().update(|cx| {
            view.update(cx, |view, cx| {
                crate::session_view::feed_perf_tests::seed(view, host, cx);
                for (key, photo) in photos {
                    crate::session_view::feed_perf_tests::set_image(
                        view,
                        key,
                        ImageLoad::Ready(photo),
                    );
                }
                cx.notify();
            });
        });
        self.settle();
        view
    }

    fn close_all_tabs(&mut self) {
        self.window
            .update(self.capture.app(), |workspace, window, cx| {
                let ids: Vec<String> = workspace
                    .decks
                    .tabs()
                    .iter()
                    .map(|tab| tab.id.clone())
                    .collect();
                workspace.close_tabs_now(ids, window, cx);
                workspace.close_session(cx);
                workspace.sync_overview(cx);
                workspace.sync_preview(window, cx);
            })
            .expect("close all tabs");
        self.settle();
    }
}

#[test]
#[ignore = "memory profiling probe; run explicitly with --ignored --nocapture --test-threads=1"]
fn memory_probe_session_switch_and_close() {
    let ids: Vec<String> = (0..12).map(|index| format!("s{index}")).collect();
    let mut world = MemoryWorld::new(&ids);
    eprintln!("PROBE text_cycle {}", snapshot_json("baseline"));
    let mut weak_views: Vec<WeakEntity<SessionView>> = Vec::new();
    let mut weak_composers: Vec<WeakEntity<Composer>> = Vec::new();
    for cycle in 0..2 {
        for id in &ids {
            let host = synthetic_session(id, 600, 0);
            let view = world.open_tab(id, host, Vec::new());
            let composer = world
                .capture
                .app()
                .read_entity(&view, |view, _| view.composer().clone());
            weak_views.push(view.downgrade());
            weak_composers.push(composer.downgrade());
            drop(view);
            drop(composer);
        }
        let open_stats = world
            .window
            .update(world.capture.app(), |workspace, _, cx| {
                let views = workspace.views.len();
                let turns: usize = workspace
                    .views
                    .values()
                    .map(|(view, _)| view.read(cx).transcript().turns().len())
                    .sum();
                (views, turns)
            })
            .expect("open stats");
        eprintln!(
            "PROBE text_cycle cycle={cycle} open_views={} turns={} {}",
            open_stats.0,
            open_stats.1,
            snapshot_json("peak_open")
        );
        world.close_all_tabs();
        let alive_views = weak_views
            .iter()
            .filter(|weak| weak.is_upgradable())
            .count();
        let alive_composers = weak_composers
            .iter()
            .filter(|weak| weak.is_upgradable())
            .count();
        let remaining_map = world
            .window
            .update(world.capture.app(), |workspace, _, _| workspace.views.len())
            .expect("remaining map");
        eprintln!(
            "PROBE text_cycle cycle={cycle} after_close alive_views={alive_views} alive_composers={alive_composers} map_len={remaining_map} {}",
            snapshot_json("after_close")
        );
    }
    eprintln!("VMMAP text_cycle:\n{}", vmmap_summary());
}

#[test]
#[ignore = "memory profiling probe; run explicitly with --ignored --nocapture --test-threads=1"]
fn memory_probe_session_images_and_viewer() {
    let ids: Vec<String> = (0..5).map(|index| format!("img{index}")).collect();
    let mut world = MemoryWorld::new(&ids);
    eprintln!("PROBE images {}", snapshot_json("baseline"));
    let mut weak_views = Vec::new();
    for (session_idx, id) in ids.iter().enumerate() {
        let host = synthetic_session(id, 60, 4);
        let photos: Vec<_> = (0..4)
            .map(|shot| {
                (
                    format!("{id}-img-{shot}"),
                    synthetic_photo(session_idx * 10 + shot, 2560, 1600),
                )
            })
            .collect();
        let first_photo = photos[0].1.clone();
        let second_photo = photos[1].1.clone();
        let view = world.open_tab(id, host, photos);
        weak_views.push(view.downgrade());
        let handle: AnyWindowHandle = world.window.into();
        for photo in [first_photo, second_photo] {
            let gallery = minicode_ui::viewer::Gallery::new(
                Rc::from([minicode_ui::viewer::ViewerItem::image(
                    photo,
                    "shot.png".into(),
                )]),
                0,
            )
            .expect("gallery");
            world
                .capture
                .app()
                .update_window(handle, |_, window, cx| {
                    view.update(cx, |view, cx| view.open_viewer(gallery, window, cx));
                })
                .expect("open viewer");
            world.settle();
            world
                .capture
                .app()
                .update_window(handle, |_, window, cx| {
                    view.update(cx, |view, cx| view.close_viewer(window, cx));
                })
                .expect("close viewer");
            world.capture.app().advance_clock(Duration::from_secs(1));
            world.settle();
        }
        drop(view);
        eprintln!(
            "PROBE images session={session_idx} open {}",
            snapshot_json("session_open")
        );
        world.close_all_tabs();
        let alive = weak_views
            .iter()
            .filter(|weak| weak.is_upgradable())
            .count();
        eprintln!(
            "PROBE images session={session_idx} closed alive_views={alive} {}",
            snapshot_json("session_closed")
        );
    }
    eprintln!("VMMAP images:\n{}", vmmap_summary());
}

#[test]
#[ignore = "memory profiling probe; run explicitly with --ignored --nocapture --test-threads=1"]
fn memory_probe_background_resize_and_switch() {
    let ids = vec!["bg0".to_owned(), "bg1".to_owned()];
    let mut world = MemoryWorld::new(&ids);
    let bg_path = world.data.path().join("bg.png");
    let bg_img = image::RgbaImage::from_fn(2400, 1600, |x, y| {
        image::Rgba([(x % 255) as u8, (y % 255) as u8, ((x + y) % 255) as u8, 255])
    });
    bg_img.save(&bg_path).expect("save synthetic bg");
    world.capture.app().update(|cx| {
        let mut prefs = cx.global::<Preferences>().clone();
        prefs.background_path = bg_path.to_string_lossy().into_owned();
        prefs.session_opacity = 0.25;
        prefs.empty_opacity = 0.5;
        prefs.apply(cx);
    });
    let host = synthetic_session("bg0", 40, 0);
    let _view = world.open_tab("bg0", host, Vec::new());
    world.settle();
    eprintln!("PROBE background {}", snapshot_json("initial_bg"));
    let handle: AnyWindowHandle = world.window.into();
    for step in 0..12 {
        let width = gpui::px(1100. + (step as f32) * 32.);
        let height = gpui::px(760. + (step as f32) * 18.);
        world
            .capture
            .app()
            .update_window(handle, |_, window, cx| {
                window.resize(gpui::size(width, height));
                window.bounds_changed(cx);
            })
            .expect("resize window");
        world.settle();
    }
    eprintln!("PROBE background {}", snapshot_json("after_12_resizes"));
    eprintln!("VMMAP background:\n{}", vmmap_summary());
}

#[test]
#[ignore = "memory profiling probe; run explicitly with --ignored --nocapture --test-threads=1"]
fn memory_probe_new_session_and_settings() {
    let ids = vec!["ns0".to_owned()];
    let mut world = MemoryWorld::new(&ids);
    eprintln!("PROBE drafts_settings {}", snapshot_json("baseline"));
    let mut weak_drafts: Vec<WeakEntity<NewSession>> = Vec::new();
    let mut weak_settings: Vec<WeakEntity<crate::settings::view::SettingsView>> = Vec::new();
    for _ in 0..10 {
        let draft = world
            .window
            .update(world.capture.app(), |workspace, window, cx| {
                workspace.fresh_session(Some("/synthetic/memory".into()), window, cx)
            })
            .expect("open draft")
            .expect("created draft");
        weak_drafts.push(draft.downgrade());
        drop(draft);
        world.settle();
        world.close_all_tabs();
    }
    for _ in 0..5 {
        let settings = world
            .window
            .update(world.capture.app(), |workspace, window, cx| {
                workspace.open_settings(window, cx);
                workspace.settings_view.clone().expect("settings view")
            })
            .expect("open settings");
        weak_settings.push(settings.downgrade());
        drop(settings);
        world.settle();
        world
            .window
            .update(world.capture.app(), |workspace, _, cx| {
                workspace.settings_view = None;
                cx.notify();
            })
            .expect("close settings");
        world.settle();
    }
    let alive_drafts = weak_drafts
        .iter()
        .filter(|weak| weak.is_upgradable())
        .count();
    let alive_settings = weak_settings
        .iter()
        .filter(|weak| weak.is_upgradable())
        .count();
    eprintln!(
        "PROBE drafts_settings alive_drafts={alive_drafts} alive_settings={alive_settings} {}",
        snapshot_json("after_drafts_settings")
    );
}

#[test]
#[ignore = "memory profiling probe; run explicitly with --release --ignored --nocapture --test-threads=1"]
fn memory_probe_mermaid_and_visual_eviction() {
    let ids = vec!["mv0".to_owned()];
    let mut world = MemoryWorld::new(&ids);
    eprintln!("PROBE visuals {}", snapshot_json("baseline"));
    let host = |index: usize| -> HostSession {
        let svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"640\" height=\"360\" viewBox=\"0 0 640 360\"><rect width=\"640\" height=\"360\" fill=\"#223344\"/><circle cx=\"{}\" cy=\"180\" r=\"80\" fill=\"#ff8844\"/></svg>",
            100 + (index * 15) % 400
        );
        let mermaid = format!(
            "```mermaid\ngraph LR\n  A{index}[Start {index}] --> B{index}[End {index}]\n```"
        );
        serde_json::from_value(json!({
            "projectId": "p",
            "app": "minicode",
            "revision": index + 1,
            "status": "idle",
            "createdAt": 1,
            "updatedAt": 2 + index,
            "session": {
                "id": "mv0",
                "harness": "claude",
                "model": "claude:opus",
                "modelSettings": {},
                "runtimeMode": "supervised",
                "title": "Visuals",
                "cwd": "/synthetic/memory",
                "blocks": [
                    { "role": "user", "id": format!("u{index}"), "text": "Draw", "turn": { "runId": format!("r{index}"), "state": "settled" } },
                    { "role": "assistant", "id": format!("a{index}"), "text": mermaid },
                    { "role": "visual", "id": format!("v{index}"), "title": format!("Chart {index}"), "revision": 1, "blocks": [{ "kind": "svg", "svg": svg }] }
                ]
            }
        }))
        .expect("visual session")
    };
    let view = world.open_tab("mv0", host(0), Vec::new());
    for index in 1..28 {
        world.capture.app().update(|cx| {
            view.update(cx, |view, cx| {
                crate::session_view::feed_perf_tests::seed(view, host(index), cx);
                cx.notify();
            });
        });
        world.settle();
    }
    drop(view);
    eprintln!(
        "PROBE visuals {}",
        snapshot_json("after_28_visuals_and_mermaids")
    );
    world.close_all_tabs();
    eprintln!("PROBE visuals {}", snapshot_json("after_close_visuals"));
}

#[test]
#[ignore = "memory profiling probe; run explicitly with --release --ignored --nocapture --test-threads=1"]
fn perf_probe_refresh_rail_1000_sessions() {
    let ids: Vec<String> = (0..1000).map(|index| format!("r{index}")).collect();
    let mut world = MemoryWorld::new(&ids);
    world
        .window
        .update(world.capture.app(), |workspace, _, _| {
            let rows: Vec<_> = (0..1000)
                .map(|index| {
                    let mut row = json!({
                        "id": format!("r{index}"),
                        "projectId": "p",
                        "revision": 1,
                        "status": if index < 12 { "running" } else { "idle" },
                        "createdAt": 1000 + index,
                        "updatedAt": 2000 + index,
                        "title": format!("Session {index}"),
                        "harness": "claude",
                        "cwd": "/synthetic/memory",
                        "model": "claude:opus",
                        "runtimeMode": "supervised",
                    });
                    if index % 4 != 0 && index >= 4 {
                        row["parentSessionId"] = json!(format!("r{}", index - (index % 4)));
                    }
                    row
                })
                .collect();
            workspace
                .sessions
                .apply_snapshot("p", serde_json::from_value(json!(rows)).expect("1000 rows"))
                .expect("apply 1000 rows");
            let extras = (0..20)
                .map(|op| {
                    let rows = workspace.sessions.rows().skip(op * 4).take(4);
                    let extra = rows.map(|row| {
                        minicode_app_client::rules::agent_tree::AgentTreeRow::of_summary(
                            row.id.clone(),
                            row,
                        )
                    });
                    (format!("r{}", op * 4), extra.collect())
                })
                .collect();
            workspace.sessions.set_operator_extras(extras);
        })
        .expect("seed 1000 sessions");
    let started = std::time::Instant::now();
    let mut samples = Vec::with_capacity(40);
    for _ in 0..40 {
        let tick = std::time::Instant::now();
        world
            .window
            .update(world.capture.app(), |workspace, _, cx| {
                workspace.refresh_rail(cx);
            })
            .expect("refresh rail");
        samples.push(tick.elapsed().as_secs_f64() * 1000.);
    }
    samples.sort_by(f64::total_cmp);
    let median = samples[samples.len() / 2];
    let p95 = samples[(samples.len() * 95) / 100];
    let total = started.elapsed().as_secs_f64() * 1000.;
    eprintln!(
        "PROBE refresh_rail_1000 {}",
        json!({
            "runs": samples.len(),
            "median_ms": (median * 100.).round() / 100.,
            "p95_ms": (p95 * 100.).round() / 100.,
            "total_ms": (total * 100.).round() / 100.,
            "rss_mib": rss_mib(),
        })
    );
}

#[test]
fn memory_regression_background_resize_clear_and_reopen_reclaims_atlas() {
    let ids = vec!["bg-reg".to_owned()];
    let mut world = MemoryWorld::new(&ids);
    let bg_path = world.data.path().join("bg-reg.png");
    image::RgbaImage::from_fn(800, 600, |x, y| {
        image::Rgba([(x % 251) as u8, (y % 241) as u8, 128, 255])
    })
    .save(&bg_path)
    .expect("save bg");
    let bg_str = bg_path.to_string_lossy().into_owned();
    world.capture.app().update(|cx| {
        let mut prefs = cx.global::<Preferences>().clone();
        prefs.background_path = bg_str.clone();
        prefs.session_opacity = 0.25;
        prefs.empty_opacity = 0.5;
        prefs.apply(cx);
    });
    let _view = world.open_tab("bg-reg", synthetic_session("bg-reg", 8, 0), Vec::new());
    world.settle();
    let initial = gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles;
    assert!(initial > 0, "background image uploads to atlas");
    let handle: AnyWindowHandle = world.window.into();
    for step in 0..6 {
        let width = gpui::px(900. + (step as f32) * 32.);
        let height = gpui::px(640. + (step as f32) * 20.);
        world
            .capture
            .app()
            .update_window(handle, |_, window, cx| {
                window.resize(gpui::size(width, height));
                window.bounds_changed(cx);
            })
            .expect("resize");
        world.settle();
    }
    let after_resizes = gpui_apple::metal_renderer::gpu_memory().atlas;
    assert!(
        after_resizes.image_tiles < initial * 2,
        "resizing background must release replaced viewport textures: initial={initial}, after={}",
        after_resizes.image_tiles
    );
    assert!(
        after_resizes.textures <= 3,
        "atlas textures must stay bounded across resizes: {}",
        after_resizes.textures
    );

    world.capture.app().update(|cx| {
        let mut prefs = cx.global::<Preferences>().clone();
        prefs.background_path.clear();
        prefs.apply(cx);
    });
    world.settle();
    assert_eq!(
        gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles,
        0,
        "clearing background must release its atlas entry"
    );

    world.capture.app().update(|cx| {
        let mut prefs = cx.global::<Preferences>().clone();
        prefs.background_path = bg_str;
        prefs.apply(cx);
    });
    world.settle();
    assert!(
        gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles > 0,
        "re-enabling background must render cleanly"
    );
}

#[test]
fn memory_regression_session_images_viewer_close_and_reopen_reclaim_atlas() {
    let ids = vec!["img-reg-0".to_owned(), "img-reg-1".to_owned()];
    let mut world = MemoryWorld::new(&ids);
    let mut weak_views = Vec::new();
    let handle: AnyWindowHandle = world.window.into();
    let mut settled_after_first: Option<u64> = None;
    for (index, id) in ids.iter().enumerate() {
        let host = synthetic_session(id, 6, 2);
        let photos = vec![
            (format!("{id}-img-0"), synthetic_photo(index * 4, 1024, 768)),
            (
                format!("{id}-img-1"),
                synthetic_photo(index * 4 + 1, 1024, 768),
            ),
        ];
        let view = world.open_tab(id, host, photos);
        weak_views.push(view.downgrade());
        for open_ix in 0..2 {
            let full = synthetic_photo(index * 10 + open_ix + 50, 1024, 768);
            let gallery = minicode_ui::viewer::Gallery::new(
                Rc::from([minicode_ui::viewer::ViewerItem::image(
                    full,
                    "shot.png".into(),
                )]),
                0,
            )
            .expect("gallery");
            world
                .capture
                .app()
                .update_window(handle, |_, window, cx| {
                    view.update(cx, |view, cx| view.open_viewer(gallery, window, cx));
                })
                .expect("open viewer");
            world.settle();
            assert!(
                gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles >= 3 * 1024 * 1024,
                "viewer renders full 1024x768 photo into atlas"
            );
            world
                .capture
                .app()
                .update_window(handle, |_, window, cx| {
                    view.update(cx, |view, cx| view.close_viewer(window, cx));
                })
                .expect("close viewer");
            world.capture.app().advance_clock(Duration::from_secs(1));
            world.settle();
        }
        drop(view);
        world.close_all_tabs();
        assert_eq!(
            weak_views
                .iter()
                .filter(|weak| weak.is_upgradable())
                .count(),
            0,
            "closed session views must be released"
        );
        let remaining = gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles;
        assert!(
            remaining < 16 * 1024,
            "closing session must release all photo and viewer atlas textures: remaining={remaining}"
        );
        match settled_after_first {
            None => settled_after_first = Some(remaining),
            Some(expected) => assert_eq!(
                remaining, expected,
                "atlas image bytes must stay flat across repeated sessions"
            ),
        }
    }

    let reopened = world.open_tab(
        "img-reg-0",
        synthetic_session("img-reg-0", 6, 1),
        vec![("img-reg-0-img-0".into(), synthetic_photo(99, 640, 480))],
    );
    let gallery = minicode_ui::viewer::Gallery::new(
        Rc::from([minicode_ui::viewer::ViewerItem::image(
            synthetic_photo(100, 640, 480),
            "reopened.png".into(),
        )]),
        0,
    )
    .expect("reopen gallery");
    world
        .capture
        .app()
        .update_window(handle, |_, window, cx| {
            reopened.update(cx, |view, cx| view.open_viewer(gallery, window, cx));
        })
        .expect("reopen viewer");
    world.settle();
    assert!(gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles >= 1024 * 1024);
    drop(reopened);
    world.close_all_tabs();
    assert_eq!(
        gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles,
        settled_after_first.expect("baseline after first close")
    );
}

#[test]
fn memory_regression_visuals_and_mermaid_close_and_reopen_reclaims_atlas() {
    let ids = vec!["mv-reg".to_owned()];
    let mut world = MemoryWorld::new(&ids);
    let make_host = |index: usize| -> HostSession {
        let svg = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"320\" height=\"180\" viewBox=\"0 0 320 180\"><rect width=\"320\" height=\"180\" fill=\"#223344\"/><circle cx=\"{}\" cy=\"90\" r=\"40\" fill=\"#ff8844\"/></svg>",
            60 + (index * 11) % 200
        );
        let mermaid =
            format!("```mermaid\ngraph LR\n  A{index}[S{index}] --> B{index}[E{index}]\n```");
        serde_json::from_value(json!({
            "projectId": "p",
            "app": "minicode",
            "revision": index + 1,
            "status": "idle",
            "createdAt": 1,
            "updatedAt": 2 + index,
            "session": {
                "id": "mv-reg",
                "harness": "claude",
                "model": "claude:opus",
                "modelSettings": {},
                "runtimeMode": "supervised",
                "title": "Visuals",
                "cwd": "/synthetic/memory",
                "blocks": [
                    { "role": "user", "id": format!("u{index}"), "text": "Draw", "turn": { "runId": format!("r{index}"), "state": "settled" } },
                    { "role": "assistant", "id": format!("a{index}"), "text": mermaid },
                    { "role": "visual", "id": format!("v{index}"), "title": format!("Chart {index}"), "revision": 1, "blocks": [{ "kind": "svg", "svg": svg }] }
                ]
            }
        }))
        .expect("visual session")
    };
    let view = world.open_tab("mv-reg", make_host(0), Vec::new());
    for index in 1..20 {
        world.capture.app().update(|cx| {
            view.update(cx, |view, cx| {
                crate::session_view::feed_perf_tests::seed(view, make_host(index), cx);
                cx.notify();
            });
        });
        world.settle();
    }
    assert!(gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles > 0);
    drop(view);
    world.close_all_tabs();
    assert_eq!(
        gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles,
        0,
        "closing a visual/mermaid session must release cached SVG and diagram textures"
    );

    let reopened = world.open_tab("mv-reg", make_host(21), Vec::new());
    assert!(
        gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles > 0,
        "reopening a visual/mermaid session re-rasterizes cleanly"
    );
    drop(reopened);
    world.close_all_tabs();
    assert_eq!(
        gpui_apple::metal_renderer::gpu_memory().atlas.image_tiles,
        0
    );
}

#[test]
fn memory_regression_closed_session_clears_read_changes_and_prepared_listing_matches() {
    let ids = vec!["rc0".to_owned(), "rc1".to_owned(), "rc2".to_owned()];
    let mut world = MemoryWorld::new(&ids);
    let view = world.open_tab("rc0", synthetic_session("rc0", 4, 0), Vec::new());
    let machine = world
        .window
        .update(world.capture.app(), |workspace, _, _| {
            workspace.machine.clone().expect("workspace machine")
        })
        .expect("workspace window");
    let second_view = world.capture.app().new(|cx| {
        let composer =
            cx.new(|cx| crate::composer::Composer::new(None, false, machine.clone(), cx));
        let mut second = SessionView::new(
            crate::drafts::DraftKey {
                environment_id: "local".into(),
                session_id: "rc0".into(),
            },
            "rc0".into(),
            composer,
            machine,
            Rc::new(crate::listing::Clock::system()),
            cx,
        );
        crate::session_view::feed_perf_tests::seed(&mut second, synthetic_session("rc0", 4, 0), cx);
        second
    });
    let file: minicode_connection::minicode_protocol::checkpoints::CheckpointFile =
        serde_json::from_value(json!({
            "path": "/synthetic/memory/src/main.rs",
            "relative": "src/main.rs",
            "status": "modified",
            "additions": 3,
            "deletions": 1,
            "exact": true,
            "undoable": true,
        }))
        .expect("checkpoint file");
    world.capture.app().update(|cx| {
        crate::overview::changes::store_changes("rc0".into(), vec![file], cx);
        assert_eq!(
            crate::overview::changes::changed_files(view.read(cx), cx)
                .1
                .len(),
            1
        );
        assert_eq!(
            crate::overview::changes::changed_files(second_view.read(cx), cx)
                .1
                .len(),
            1
        );
    });
    drop(view);
    world.close_all_tabs();
    world.capture.app().update(|cx| {
        assert_eq!(
            crate::overview::changes::changed_files(second_view.read(cx), cx)
                .1
                .len(),
            1,
            "closing one workspace tab must preserve another live view's ReadChanges"
        );
    });
    drop(second_view);
    world.settle();
    let reopened = world.open_tab("rc0", synthetic_session("rc0", 4, 0), Vec::new());
    world.capture.app().update(|cx| {
        assert!(
            crate::overview::changes::changed_files(reopened.read(cx), cx)
                .1
                .is_empty(),
            "closing the last live owner removes its cached ReadChanges entry"
        );
    });
    drop(reopened);

    world
        .window
        .update(world.capture.app(), |workspace, _, _| {
            let clock = crate::listing::Clock::system();
            let filters =
                minicode_app_client::rules::session_filters::SessionSidebarFilters::default();
            let narrow = crate::listing::Narrowing {
                filters: &filters,
                sort: minicode_app_client::rules::navigator::SessionSort::Priority,
            };
            let live = live_priorities(&workspace.sessions, Some("rc0"));
            let mut prepared = crate::listing::prepare_live(&workspace.sessions, Some("rc0"));
            assert_eq!(prepared.take_live(), live);
            let live_limits = std::collections::HashMap::new();
            let working = minicode_app_client::rules::session_list::WorkingKeys::default();
            let make_view = || View {
                bucket: minicode_app_client::rules::navigator::NavigatorBucket::All,
                narrow,
                project: None,
                project_order: &[],
                loading: &[],
                machine: &crate::scope::MachineScope::All,
                active: Some("rc0"),
                held: &live,
                working: &working,
                live_limits: &live_limits,
                now: 5000,
                clock: &clock,
            };
            let plain = crate::listing::listing(&workspace.sessions, make_view());
            let fast =
                crate::listing::listing_prepared(&workspace.sessions, make_view(), prepared, None);
            assert_eq!(fast.counts, plain.counts);
            assert_eq!(fast.order, plain.order);
            assert_eq!(fast.priorities, plain.priorities);
            assert_eq!(fast.sections.len(), plain.sections.len());
        })
        .expect("listing equivalence");
}
