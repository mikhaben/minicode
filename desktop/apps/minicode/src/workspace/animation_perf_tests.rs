use super::*;
use crate::session_view::scroll_perf_tests::bench;
use gpui::AnyWindowHandle;
use serde_json::json;

mod rail_parts;

const TICKS: u32 = 30;
pub(super) const WORKING_SESSIONS: usize = 6;
const VIVID_WORKING_ROWS: usize = 20;

pub(super) struct TickCost {
    pub(super) frames: u32,
    pub(super) views_rendered: u32,
    pub(super) views_reused: u32,
    pub(super) draw: std::time::Duration,
    pub(super) max_draw: std::time::Duration,
    pub(super) origins: Vec<(&'static str, u32)>,
    pub(super) rendered: Vec<(&'static str, u32)>,
    pub(super) counters: Vec<(&'static str, u32)>,
}

pub(super) struct World {
    pub(super) capture: minicode_launch::headless::Capture,
    pub(super) window: AnyWindowHandle,
    _runtime: tokio::runtime::Runtime,
    _data: tempfile::TempDir,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum OpenSession {
    Idle,
    Working,
    LongTurns,
}

const LONG_TURN_REPLIES: usize = 60;

pub(super) fn long_turns(blocks: usize) -> serde_json::Value {
    let mut session = Vec::new();
    for turn in 0..blocks.div_ceil(LONG_TURN_REPLIES) {
        session.push(json!({"role":"user", "id":format!("u{turn}"),
            "text":format!("Work through synthetic area {turn}."),
            "turn":{"runId":format!("r{turn}"),"state":"settled"}}));
        for reply in 0..LONG_TURN_REPLIES {
            session.push(json!({"role":"tool", "id":format!("t{turn}-{reply}"), "title":"Read",
                "kind":"read", "detail":format!("src/area_{turn}/part_{reply}.rs"), "status":"completed"}));
            let table = if reply % 6 == 0 {
                "\n\n| Case | Before | After |\n|---|---|---|\n| One awake hour | $2.268 | $1.134 |\n| Idle window | $0.378 | $0.189 |"
            } else {
                ""
            };
            session.push(json!({"role":"assistant", "id":format!("a{turn}-{reply}"),
                "text":format!("**Step {reply}.** A synthetic paragraph with `inline code`, enough wrapped prose to take several lines at the feed's width, and a second sentence that keeps it honest about text shaping.\n\n- Check the input\n- Preserve the result{table}")}));
        }
    }
    json!({"projectId":"p", "app":"minicode", "revision":1, "status":"idle", "createdAt":1, "updatedAt":2,
        "session":{"id":"scroll", "harness":"claude", "model":"claude:opus", "modelSettings":{},
            "runtimeMode":"supervised", "title":"Long turns", "cwd":"/synthetic/scroll", "blocks":session}})
}

fn open_session(
    blocks: usize,
    open: OpenSession,
) -> minicode_connection::minicode_protocol::sessions::HostSession {
    let mut host = match open {
        OpenSession::LongTurns => long_turns(blocks),
        OpenSession::Idle | OpenSession::Working => {
            serde_json::to_value(bench::session(blocks, "minicode"))
                .expect("synthetic session json")
        }
    };
    if let OpenSession::Working | OpenSession::LongTurns = open {
        host["status"] = json!("running");
        host["session"]["busy"] = json!(true);
        let blocks = host["session"]["blocks"]
            .as_array_mut()
            .expect("synthetic blocks");
        let last_user = blocks
            .iter_mut()
            .rev()
            .find(|block| block["role"] == "user")
            .expect("a synthetic prompt");
        last_user["turn"]["state"] = json!("running");
        blocks.truncate(blocks.len() - 1);
    }
    serde_json::from_value(host).expect("synthetic open session")
}

pub(super) fn working_workspace(blocks: usize, open: OpenSession, working: usize) -> World {
    workspace_with(open_session(blocks, open), working, |_, _| {})
}

pub(super) fn workspace_with(
    host: minicode_connection::minicode_protocol::sessions::HostSession,
    working: usize,
    prepare: impl FnOnce(
        &mut crate::session_view::SessionView,
        &mut gpui::Context<crate::session_view::SessionView>,
    ),
) -> World {
    let runtime = minicode_connection::runtime().expect("synthetic workspace runtime");
    let data = tempfile::tempdir().expect("synthetic workspace preferences");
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
        .expect("off-screen working Workspace");
    bench::settle(&mut capture, window.into());
    let mut summaries = (0..working)
        .map(|index| {
            json!({"id":format!("w{index}"),"projectId":"p","revision":1,"status":"running","createdAt":1,"updatedAt":2,
            "title":format!("Working {index}"),"harness":"claude","cwd":"/synthetic/working","model":"claude:opus","runtimeMode":"supervised"})
        })
        .collect::<Vec<_>>();
    summaries.push(json!({"id":"scroll","projectId":"p","revision":1,"status":"running","createdAt":1,"updatedAt":3,
        "title":"Open working session","harness":"claude","cwd":"/synthetic/working","model":"claude:opus","runtimeMode":"supervised"}));
    let view = window
        .update(capture.app(), |workspace, window, cx| {
            workspace.machine = Some(machine);
            workspace.environment_id = Some("synthetic".into());
            workspace.shown_connection = ConnectionState::Connected;
            workspace.restore = Restore::Applied;
            workspace.sessions =
                crate::sessions::SessionList::new(vec![crate::sessions::ProjectRef {
                    id: "p".into(),
                    cwd: "/synthetic/working".into(),
                    listed: true,
                    look: Default::default(),
                }]);
            workspace
                .sessions
                .apply_snapshot(
                    "p",
                    serde_json::from_value(json!(summaries)).expect("working rows"),
                )
                .expect("working project");
            workspace.refresh_rail(cx);
            let summary = workspace
                .sessions
                .rows()
                .find(|row| row.id == "scroll")
                .expect("open session listed")
                .clone();
            workspace.open(&summary, window, cx);
            let view = workspace.open.clone().expect("open session mounted");
            cx.notify();
            view
        })
        .expect("mount working Workspace");
    capture.app().update(|cx| {
        view.update(cx, |view, cx| {
            crate::session_view::feed_perf_tests::seed(view, host, cx);
            prepare(view, cx);
            cx.notify();
        })
    });
    bench::settle(&mut capture, window.into());
    World {
        capture,
        window: window.into(),
        _runtime: runtime,
        _data: data,
    }
}

pub(super) fn measure_ticks(
    capture: &mut minicode_launch::headless::Capture,
    window: AnyWindowHandle,
) -> TickCost {
    assert!(
        capture.app().update(|cx| minicode_ui::motion::running(cx)),
        "a working session keeps the animation clock running"
    );
    elapse_ticks(capture, window)
}

fn elapse_ticks(
    capture: &mut minicode_launch::headless::Capture,
    window: AnyWindowHandle,
) -> TickCost {
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    for _ in 0..TICKS {
        capture.app().advance_clock(minicode_ui::motion::TICK);
        capture.app().run_until_parked();
        capture
            .app()
            .update_window(window, |_, window, cx| window.simulate_next_frame(cx))
            .expect("headless window");
    }
    let stats = gpui::frame_stats::take();
    let mut origins = stats.origins;
    origins.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    TickCost {
        frames: stats.frames,
        views_rendered: stats.views_rendered,
        views_reused: stats.views_reused,
        draw: stats.draw_time,
        max_draw: stats.max_draw,
        origins,
        rendered: stats.rendered,
        counters: stats.counters,
    }
}

#[test]
#[ignore = "optimized off-screen animation tick measurement; run explicitly with --release --ignored --nocapture"]
fn animation_ticks_of_a_working_workspace() {
    for (blocks, open) in [
        (40, OpenSession::Idle),
        (400, OpenSession::Idle),
        (400, OpenSession::Working),
    ] {
        let mut world = working_workspace(blocks, open, WORKING_SESSIONS);
        let cost = measure_ticks(&mut world.capture, world.window);
        let per_frame = cost.draw.as_secs_f64() * 1000. / cost.frames.max(1) as f64;
        eprintln!(
            "{}",
            json!({
                "surface": "minicode-workspace-animation",
                "blocks": blocks,
                "open_session": format!("{open:?}"),
                "ticks": TICKS,
                "frames": cost.frames,
                "views_rendered_per_frame": cost.views_rendered as f64 / cost.frames.max(1) as f64,
                "views_reused_per_frame": cost.views_reused as f64 / cost.frames.max(1) as f64,
                "draw_ms_per_frame": per_frame,
                "max_draw_ms": cost.max_draw.as_secs_f64() * 1000.,
                "origins": cost.origins.iter().map(|(name, count)| json!([name, count])).collect::<Vec<_>>(),
                "rendered": cost.rendered.iter().map(|(name, count)| json!([name, count])).collect::<Vec<_>>(),
            })
        );
    }
}

#[test]
fn a_rail_spinner_tick_reuses_the_open_session_pane() {
    let mut world = working_workspace(40, OpenSession::Idle, WORKING_SESSIONS);
    let cost = measure_ticks(&mut world.capture, world.window);
    let rendered = |name: &str| {
        cost.rendered
            .iter()
            .find(|(view, _)| *view == name)
            .map_or(0, |(_, count)| *count)
    };
    assert_eq!(
        rendered("session_view::SessionView"),
        0,
        "a tick from the rail's working spinners redrew the open session: {:?}",
        cost.rendered
    );
    assert!(
        cost.views_rendered <= 5 * cost.frames,
        "{} views rendered over {} ticks, more than the 5 per tick measured when the pane was cached: {:?}",
        cost.views_rendered,
        cost.frames,
        cost.rendered
    );
}

#[test]
fn a_feed_shimmer_tick_reuses_the_session_pane_and_composer() {
    let mut world = working_workspace(400, OpenSession::Working, WORKING_SESSIONS);
    let cost = measure_ticks(&mut world.capture, world.window);
    for name in [
        "session_view::SessionView",
        "composer::Composer",
        "field::Field",
        "queued::Queue",
    ] {
        assert!(
            !cost
                .rendered
                .iter()
                .any(|(view, count)| *view == name && *count > 0),
            "a text-highlight tick rendered {name}: {:?}",
            cost.rendered
        );
    }
    assert_eq!(
        cost.frames, TICKS,
        "the shared animation layer still draws every smooth tick"
    );
}

fn ticks_with_vivid_status(vivid: bool) -> TickCost {
    let mut world = working_workspace(40, OpenSession::Idle, VIVID_WORKING_ROWS);
    world.capture.app().update(|cx| {
        let mut prefs = cx
            .try_global::<crate::settings::appearance::Preferences>()
            .cloned()
            .unwrap_or_default();
        prefs.vivid_status = vivid;
        prefs.apply(cx);
    });
    bench::settle(&mut world.capture, world.window);
    if let Ok(out) = std::env::var("RAIL_VIVID_OUT") {
        std::fs::create_dir_all(&out).expect("capture directory");
        world
            .capture
            .app()
            .capture_screenshot(world.window)
            .expect("the Metal headless renderer draws the rail")
            .save_with_format(
                std::path::Path::new(&out).join(format!("vivid-{vivid}.png")),
                image::ImageFormat::Png,
            )
            .expect("write the rail capture");
    }
    measure_ticks(&mut world.capture, world.window)
}

#[test]
fn vivid_status_words_redraw_on_the_orbs_ticks() {
    let plain = ticks_with_vivid_status(false);
    let vivid = ticks_with_vivid_status(true);
    assert_eq!(
        vivid.frames, plain.frames,
        "Vivid status drew frames of its own over {TICKS} ticks"
    );
    assert_eq!(
        vivid.views_rendered, plain.views_rendered,
        "Vivid status rendered other views per tick: {:?} against {:?}",
        vivid.rendered, plain.rendered
    );
}

#[test]
#[ignore = "optimized off-screen rail ticks with 20 working rows; run explicitly with --release --ignored --nocapture"]
fn rail_ticks_with_vivid_status() {
    for vivid in [false, true] {
        let cost = ticks_with_vivid_status(vivid);
        eprintln!(
            "{}",
            json!({
                "surface": "minicode-rail-vivid-status",
                "working_rows": VIVID_WORKING_ROWS,
                "vivid_status": vivid,
                "frames": cost.frames,
                "views_rendered_per_frame": cost.views_rendered as f64 / cost.frames.max(1) as f64,
                "draw_ms_per_frame": cost.draw.as_secs_f64() * 1000. / cost.frames.max(1) as f64,
                "max_draw_ms": cost.max_draw.as_secs_f64() * 1000.,
            })
        );
    }
}

const SWIPE_FRAME: std::time::Duration = std::time::Duration::from_micros(8_333);
const SWIPE_FRAMES: u32 = 180;
const SWIPE_START_PX: f32 = 60.;
const SWIPE_DECAY_S: f32 = 0.35;

#[test]
#[ignore = "optimized off-screen trackpad swipe over a working session; run explicitly with --release --ignored --nocapture"]
fn swipe_over_a_working_session() {
    for (blocks, open) in [
        (40, OpenSession::Working),
        (400, OpenSession::Working),
        (400, OpenSession::Idle),
        (600, OpenSession::LongTurns),
    ] {
        let mut world = working_workspace(blocks, open, WORKING_SESSIONS);
        let pointer = gpui::point(gpui::px(800.), gpui::px(360.));
        let mut line = json!({
            "surface": "minicode-workspace-swipe",
            "blocks": blocks,
            "open_session": format!("{open:?}"),
        });
        line.as_object_mut().expect("a report object").extend(swipe(
            world.capture.app(),
            world.window,
            pointer,
        ));
        eprintln!("{line}");
    }
}

pub(super) fn swipe(
    app: &mut gpui::HeadlessAppContext,
    window: AnyWindowHandle,
    pointer: gpui::Point<gpui::Pixels>,
) -> serde_json::Map<String, serde_json::Value> {
    swipe_toward(app, window, pointer, 1.)
}

pub(super) fn swipe_toward(
    app: &mut gpui::HeadlessAppContext,
    window: AnyWindowHandle,
    pointer: gpui::Point<gpui::Pixels>,
    direction: f32,
) -> serde_json::Map<String, serde_json::Value> {
    app.update_window(window, |_, window, cx| {
        window.simulate_mouse_move(pointer, cx)
    })
    .expect("headless window");
    app.run_until_parked();
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    let mut frames = Vec::new();
    let mut slow = Vec::new();
    let mut views_rendered = 0;
    let mut rendered = std::collections::BTreeMap::<&'static str, u32>::new();
    for step in 0..SWIPE_FRAMES {
        let elapsed = step as f32 * SWIPE_FRAME.as_secs_f32();
        let dy = direction * SWIPE_START_PX * (-elapsed / SWIPE_DECAY_S).exp();
        let started = std::time::Instant::now();
        app.advance_clock(SWIPE_FRAME);
        app.update_window(window, |_, window, cx| {
            window.dispatch_event(
                gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
                    position: pointer,
                    delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(dy))),
                    touch_phase: gpui::TouchPhase::Moved,
                    ..Default::default()
                }),
                cx,
            );
            window.simulate_next_frame(cx);
        })
        .expect("headless window");
        app.run_until_parked();
        let ms = started.elapsed().as_secs_f64() * 1000.;
        let stats = gpui::frame_stats::take();
        views_rendered += stats.views_rendered;
        for (name, count) in &stats.rendered {
            *rendered.entry(name).or_default() += count;
        }
        if ms > SWIPE_FRAME.as_secs_f64() * 1000. {
            slow.push(json!({"step": step, "dy": dy, "ms": ms,
                "rendered": stats.rendered.iter().map(|(name, count)| json!([name, count])).collect::<Vec<_>>(),
                "origins": stats.origins.iter().map(|(name, count)| json!([name, count])).collect::<Vec<_>>()}));
        }
        frames.push(ms);
    }
    let mut sorted = frames.clone();
    sorted.sort_by(f64::total_cmp);
    let at = |q: f64| sorted[((sorted.len() - 1) as f64 * q) as usize];
    let late = |range: std::ops::Range<usize>| {
        frames[range]
            .iter()
            .filter(|ms| **ms > SWIPE_FRAME.as_secs_f64() * 1000.)
            .count()
    };
    [
        ("frames", json!(frames.len())),
        ("p50_ms", json!(at(0.5))),
        ("p95_ms", json!(at(0.95))),
        ("p99_ms", json!(at(0.99))),
        ("max_ms", json!(sorted[sorted.len() - 1])),
        ("over_120hz", json!(slow.len())),
        ("over_120hz_first_half", json!(late(0..frames.len() / 2))),
        (
            "over_120hz_second_half",
            json!(late(frames.len() / 2..frames.len())),
        ),
        (
            "views_rendered_per_frame",
            json!(views_rendered as f64 / frames.len().max(1) as f64),
        ),
        ("rendered", json!(rendered)),
        ("slow", json!(slow.into_iter().take(8).collect::<Vec<_>>())),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value))
    .collect()
}

const CACHED_PANES: [&str; 4] = [
    "EditorPane",
    "DocumentPreview",
    "SessionOverview",
    "SessionView",
];

pub(super) fn long_document(sections: usize) -> String {
    (0..sections)
        .map(|section| {
            format!(
                "## Part {section}\n\nA paragraph with `code` and **emphasis** that wraps across the preview's width.\n\n- one\n- two\n\n```rust\nfn part_{section}() -> usize {{\n    {section}\n}}\n```\n\n| Case | Value |\n|---|---|\n| a | {section} |\n\n"
            )
        })
        .collect()
}

pub(super) fn open_document(
    world: &mut World,
    text: &str,
) -> Entity<minicode_files::editor_pane::EditorPane> {
    let workspace = world
        .window
        .downcast::<Workspace>()
        .expect("a Workspace window");
    let pane = workspace
        .update(world.capture.app(), |workspace, window, cx| {
            let file = minicode_app_client::rules::workspace_tabs::new_file_tab(
                decks::new_id(),
                "/synthetic/working/docs/plan.md",
                "/synthetic/working",
                false,
                None,
                None,
            );
            let id = file.id.clone();
            workspace.decks.open_file(file, true);
            workspace.sync_preview(window, cx);
            let pane = workspace
                .editors
                .get(&id)
                .expect("an editor pane")
                .0
                .clone();
            pane.update(cx, |pane, cx| {
                pane.show_text(text, window, cx);
                pane.set_mode(minicode_files::document_preview::ViewMode::Preview, cx);
            });
            cx.notify();
            pane
        })
        .expect("open a document");
    bench::settle(&mut world.capture, world.window);
    pane
}

fn with_long_rail(world: &mut World) {
    let workspace = world
        .window
        .downcast::<Workspace>()
        .expect("a Workspace window");
    workspace
        .update(world.capture.app(), |workspace, _, cx| {
            workspace
                .sessions
                .apply_snapshot(
                    "p",
                    serde_json::from_value(super::inbox_perf_tests::rail_rows())
                        .expect("rail rows"),
                )
                .expect("rail project");
            workspace.refresh_rail(cx);
            cx.notify();
        })
        .expect("long rail");
    bench::settle(&mut world.capture, world.window);
}

fn rail_wheel(world: &mut World) -> gpui::frame_stats::FrameStats {
    let pointer = gpui::point(gpui::px(120.), gpui::px(420.));
    world
        .capture
        .app()
        .update_window(world.window, |_, window, cx| {
            window.simulate_mouse_move(pointer, cx)
        })
        .expect("headless window");
    world.capture.app().run_until_parked();
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    for _ in 0..12 {
        world.capture.app().advance_clock(SWIPE_FRAME);
        world
            .capture
            .app()
            .update_window(world.window, |_, window, cx| {
                window.dispatch_event(
                    gpui::PlatformInput::ScrollWheel(gpui::ScrollWheelEvent {
                        position: pointer,
                        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-24.))),
                        touch_phase: gpui::TouchPhase::Moved,
                        ..Default::default()
                    }),
                    cx,
                );
                window.simulate_next_frame(cx);
            })
            .expect("headless window");
        world.capture.app().run_until_parked();
    }
    gpui::frame_stats::take()
}

fn cached_panes_rendered(rendered: &[(&'static str, u32)]) -> Vec<(&'static str, u32)> {
    rendered
        .iter()
        .filter(|(name, _)| CACHED_PANES.iter().any(|pane| name.ends_with(pane)))
        .copied()
        .collect()
}

#[test]
fn a_rail_wheel_and_a_rail_spinner_tick_render_no_open_pane() {
    let mut world = working_workspace(40, OpenSession::Idle, WORKING_SESSIONS);
    with_long_rail(&mut world);
    open_document(&mut world, &long_document(60));
    let ticks = measure_ticks(&mut world.capture, world.window);
    assert_eq!(
        cached_panes_rendered(&ticks.rendered),
        [],
        "a rail spinner tick redrew the open document: {:?}",
        ticks.rendered
    );
    let wheel = rail_wheel(&mut world);
    assert!(
        wheel
            .rendered
            .iter()
            .any(|(name, _)| name.ends_with("Workspace")),
        "the rail wheel moved the rail: {:?}",
        wheel.rendered
    );
    assert_eq!(
        cached_panes_rendered(&wheel.rendered),
        [],
        "a rail wheel redrew the open document"
    );
    let workspace = world
        .window
        .downcast::<Workspace>()
        .expect("a Workspace window");
    workspace
        .update(world.capture.app(), |workspace, window, cx| {
            let tab = workspace
                .decks
                .session_tab("scroll")
                .expect("the session tab")
                .id
                .clone();
            workspace.select_tab(&tab, window, cx);
            workspace.overview.update(cx, |overview, cx| {
                overview.show_section(crate::overview::Section::Agents, cx)
            });
        })
        .expect("open the Overview");
    bench::settle(&mut world.capture, world.window);
    world
        .capture
        .app()
        .advance_clock(minicode_ui::scrollbar::GONE_AFTER);
    bench::settle(&mut world.capture, world.window);
    let ticks = measure_ticks(&mut world.capture, world.window);
    assert_eq!(
        cached_panes_rendered(&ticks.rendered),
        [],
        "a rail spinner tick redrew the session or its Overview: {:?} origins {:?}",
        ticks.rendered,
        ticks.origins
    );
    let wheel = rail_wheel(&mut world);
    assert_eq!(
        cached_panes_rendered(&wheel.rendered),
        [],
        "a rail wheel redrew the session or its Overview"
    );
    world
        .capture
        .app()
        .advance_clock(minicode_ui::scrollbar::SHOWN_FOR);
    let fading = measure_ticks(&mut world.capture, world.window);
    assert_eq!(
        cached_panes_rendered(&fading.rendered),
        [],
        "the rail scrollbar fading redrew the session or its Overview: {:?} origins {:?}",
        fading.rendered,
        fading.origins
    );
}

#[test]
#[ignore = "optimized off-screen trackpad swipe over the rail beside an open document; run explicitly with --release --ignored --nocapture"]
fn rail_swipe_beside_an_open_document() {
    let mut world = working_workspace(40, OpenSession::Idle, WORKING_SESSIONS);
    with_long_rail(&mut world);
    open_document(&mut world, &long_document(120));
    let mut line = json!({
        "surface": "minicode-rail-swipe-beside-document",
        "document_sections": 120,
    });
    line.as_object_mut()
        .expect("a report object")
        .extend(swipe_toward(
            world.capture.app(),
            world.window,
            gpui::point(gpui::px(120.), gpui::px(420.)),
            -1.,
        ));
    eprintln!("{line}");
}

fn long_block_plan(sections: usize) -> String {
    let fence = (0..120)
        .map(|line| format!("    let line_{line} = compute({line});"))
        .collect::<Vec<_>>()
        .join("\n");
    let rows = (0..40)
        .map(|row| format!("| step {row} | owner {row} | done |"))
        .collect::<Vec<_>>()
        .join("\n");
    let items = (0..40)
        .map(|item| format!("{}. item {item} with a short note", item + 1))
        .collect::<Vec<_>>()
        .join("\n");
    (0..sections)
        .map(|section| {
            format!(
                "## Part {section}\n\nA paragraph that wraps across the preview's width with `code` and **emphasis**.\n\n```rust\nfn part_{section}() {{\n{fence}\n}}\n```\n\n| Step | Owner | State |\n|---|---|---|\n{rows}\n\n{items}\n\n"
            )
        })
        .collect()
}

#[test]
#[ignore = "optimized off-screen trackpad swipe through an open document preview; run explicitly with --release --ignored --nocapture"]
fn swipe_through_an_open_document() {
    for (fixture, text) in [
        ("sections-120", long_document(120)),
        ("long-blocks-12", long_block_plan(12)),
    ] {
        let mut world = working_workspace(40, OpenSession::Idle, WORKING_SESSIONS);
        open_document(&mut world, &text);
        let mut line = json!({
            "surface": "minicode-document-preview-swipe",
            "fixture": fixture,
            "bytes": text.len(),
        });
        line.as_object_mut()
            .expect("a report object")
            .extend(swipe_toward(
                world.capture.app(),
                world.window,
                gpui::point(gpui::px(800.), gpui::px(360.)),
                -1.,
            ));
        eprintln!("{line}");
    }
}

struct Solo<V> {
    capture: minicode_launch::headless::Capture,
    window: gpui::WindowHandle<V>,
    view: Entity<V>,
    _runtime: tokio::runtime::Runtime,
    _data: tempfile::TempDir,
}

fn solo<V: gpui::Render + 'static>(
    build: impl FnOnce(crate::machine::Machine, &mut gpui::Window, &mut gpui::Context<V>) -> V + 'static,
) -> Solo<V> {
    let runtime = minicode_connection::runtime().expect("synthetic runtime");
    let data = tempfile::tempdir().expect("synthetic preferences");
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
    let window = capture
        .app()
        .open_window(bench::VIEWPORT, |window, cx| {
            cx.new(|cx| build(machine, window, cx))
        })
        .expect("an off-screen window");
    let view = window
        .update(capture.app(), |_, _, cx| cx.entity())
        .expect("the window's view");
    Solo {
        capture,
        window,
        view,
        _runtime: runtime,
        _data: data,
    }
}

fn solo_swipe<V: 'static>(
    mut solo: Solo<V>,
    pointer: gpui::Point<gpui::Pixels>,
    mut line: serde_json::Value,
) {
    bench::settle(&mut solo.capture, solo.window.into());
    line.as_object_mut()
        .expect("a report object")
        .extend(swipe_toward(
            solo.capture.app(),
            solo.window.into(),
            pointer,
            -1.,
        ));
    eprintln!("{line}");
}

#[test]
#[ignore = "optimized off-screen trackpad swipe through a subagent tab's long trail and report; run explicitly with --release --ignored --nocapture"]
fn swipe_through_a_subagent_tab() {
    let mut solo = solo(|machine, window, cx| {
        crate::subagent_tab::SubagentTab::new(
            crate::subagent_tab::tests::trail_source(),
            machine,
            window,
            cx,
        )
    });
    let value = crate::subagent_tab::tests::long_trail_session(240, 400);
    let tab = solo.view.clone();
    solo.capture
        .app()
        .update(|cx| crate::subagent_tab::tests::seed(&tab, value, cx));
    solo_swipe(
        solo,
        gpui::point(gpui::px(400.), gpui::px(300.)),
        json!({
            "surface": "minicode-subagent-tab-swipe",
            "steps": 240,
            "report_fence_lines": 400,
        }),
    );
}

#[test]
#[ignore = "optimized off-screen trackpad swipe through 500 project search results; run explicitly with --release --ignored --nocapture"]
fn swipe_through_project_search_results() {
    let mut solo = solo(|machine, _, cx| {
        minicode_files::project_search::ProjectSearch::new(machine, "/synthetic/project".into(), cx)
    });
    let matches: Vec<minicode_connection::minicode_protocol::search::SearchMatch> = (0..20usize)
        .flat_map(|file| {
            let relative = format!("src/part_{file}.rs");
            (1..=25u64).map(move |line| {
                minicode_connection::minicode_protocol::search::SearchMatch {
                    path: format!("/synthetic/project/{relative}"),
                    relative: relative.clone(),
                    line,
                    column: 5,
                    preview: format!("    let greet_{line} = greet(&people[{line}]);"),
                }
            })
        })
        .collect();
    let search = solo.view.clone();
    solo.capture
        .app()
        .update(|cx| search.update(cx, |search, cx| search.show_matches("greet", matches, cx)));
    solo_swipe(
        solo,
        gpui::point(gpui::px(300.), gpui::px(600.)),
        json!({
            "surface": "minicode-project-search-swipe",
            "files": 20,
            "matches": 500,
        }),
    );
}

#[test]
#[ignore = "optimized off-screen trackpad swipe down Settings › Skills with 300 skills; run explicitly with --release --ignored --nocapture"]
fn swipe_through_three_hundred_skills() {
    let mut solo = solo(|machine, _, cx| {
        let runtime = cx
            .global::<crate::settings::runtime::SettingsRuntime>()
            .clone();
        let mut view = crate::settings::view::SettingsView::new(
            vec![crate::settings::view::SettingsTarget {
                name: "Synthetic".into(),
                machine,
            }],
            runtime.store,
            runtime.shortcuts,
            cx,
        );
        view.select("skills".into(), cx);
        view
    });
    let view = solo.view.clone();
    solo.capture.app().update(|cx| {
        let tools = view.read(cx).tools().expect("the Skills page");
        tools.update(cx, |tools, cx| {
            tools.show_skills(
                crate::settings::remaining::tools::tests::many_skills(300),
                cx,
            )
        });
    });
    solo_swipe(
        solo,
        gpui::point(gpui::px(800.), gpui::px(450.)),
        json!({
            "surface": "minicode-settings-skills-swipe",
            "skills": 300,
        }),
    );
}
