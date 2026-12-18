#![cfg(target_os = "macos")]

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AnyWindowHandle, AppContext, Context, HeadlessAppContext, IntoElement,
    ParentElement, PrimitiveBatch, Render, Styled, Window, div, frame_stats, px, size,
};
use gpui_apple::{AppleTextSystem, metal_renderer::MetalHeadlessRenderer};
use minicode_theme::{DEFAULT_APPEARANCE, Theme, derive_theme};
use minicode_ui::icon::IconAssets;
use minicode_ui::orb::{Inks, Orb, OrbFamily, OrbState, OrbTier, Request, Track, prims};
use serde_json::{Value, json};

const CALLS: u32 = 4000;
const FRAMES: usize = 120;
const WARM_FRAMES: usize = 10;
const ORBS: usize = 24;
const SIZES: [f64; 3] = [14., 20., 34.];
const BOARD: (f32, f32) = (360., 600.);
const WIDE_BOARD: (f32, f32) = (1440., 900.);
const RAIL_STATES: [OrbState; 8] = [
    OrbState::Working,
    OrbState::Idle,
    OrbState::Idle,
    OrbState::Sending,
    OrbState::Idle,
    OrbState::Attention,
    OrbState::Done,
    OrbState::Error,
];

fn theme() -> Theme {
    derive_theme(&DEFAULT_APPEARANCE)
}

fn per_call(calls: u32, mut work: impl FnMut(u32)) -> f64 {
    for call in 0..calls / 8 {
        work(call);
    }
    let started = Instant::now();
    for call in 0..calls {
        work(call);
    }
    started.elapsed().as_secs_f64() * 1e6 / f64::from(calls)
}

#[derive(Clone, Copy)]
enum Layout {
    Grid,
    Rail,
}

#[derive(Clone, Copy)]
enum States {
    All(OrbState),
    Rail,
}

impl States {
    fn at(self, index: usize) -> OrbState {
        match self {
            States::All(state) => state,
            States::Rail => RAIL_STATES[index % RAIL_STATES.len()],
        }
    }

    fn name(self) -> String {
        match self {
            States::All(state) => format!("{state:?}"),
            States::Rail => "Mixed".into(),
        }
    }
}

#[derive(Clone, Copy)]
struct Board {
    layout: Layout,
    family: OrbFamily,
    states: States,
    count: usize,
    side: f32,
}

impl Board {
    fn orb(self, index: usize) -> AnyElement {
        Orb::new(("orb", index))
            .family(self.family)
            .state(self.states.at(index))
            .size(px(self.side))
            .into_any_element()
    }
}

impl Render for Board {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let board = *self;
        let root = div().size_full().bg(theme().bg).p(px(6.));
        match board.layout {
            Layout::Grid => root
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .children((0..board.count).map(move |index| board.orb(index))),
            Layout::Rail => root
                .flex()
                .flex_col()
                .children((0..board.count).map(move |index| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(22.))
                        .px(px(8.))
                        .bg(theme().surface_panel)
                        .child(board.orb(index))
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme().text)
                                .child(format!("Session {index} title")),
                        )
                })),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct SceneCount {
    quads: usize,
    paths: usize,
    path_vertices: usize,
    path_batches: usize,
    batches: usize,
}

fn count_scene(scene: &gpui::Scene) -> SceneCount {
    let mut count = SceneCount {
        quads: scene.quads.len(),
        paths: scene.paths.len(),
        path_vertices: scene.paths.iter().map(|path| path.vertices.len()).sum(),
        ..SceneCount::default()
    };
    for batch in scene.batches() {
        count.batches += 1;
        if matches!(batch, PrimitiveBatch::Paths(_)) {
            count.path_batches += 1;
        }
    }
    count
}

fn median(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[samples.len() / 2]
}

struct WindowCost {
    draw_us: f64,
    draw_mean_us: f64,
    render_us: f64,
    scene: SceneCount,
}

fn board_size() -> (f32, f32) {
    if std::env::var_os("ORB_PERF_WIDE").is_some() {
        WIDE_BOARD
    } else {
        BOARD
    }
}

fn window_cost<V: Render + 'static>(board: V) -> WindowCost {
    let side = board_size();
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(AppleTextSystem::new()),
        Arc::new(IconAssets),
        || Ok(Some(Box::new(MetalHeadlessRenderer::new()))),
    );
    cx.allow_parking();
    cx.update(|cx| cx.set_global(theme()));
    let window: AnyWindowHandle = cx
        .open_window(size(px(side.0), px(side.1)), |_, cx| cx.new(|_| board))
        .expect("headless orb board")
        .into();
    let scene = Rc::new(Cell::new(SceneCount::default()));
    frame_stats::observe_draws({
        let scene = scene.clone();
        move |drawn, _, _, _, _| scene.set(count_scene(drawn))
    });
    let mut draws = Vec::with_capacity(FRAMES);
    let mut renders = Vec::with_capacity(FRAMES);
    for frame in 0..FRAMES + WARM_FRAMES {
        cx.advance_clock(Duration::from_millis(33));
        let drawn = cx
            .update_window(window, |_, window, cx| {
                window.refresh();
                let started = Instant::now();
                window.draw(cx).clear(cx);
                started.elapsed()
            })
            .expect("the orb board is open");
        let started = Instant::now();
        cx.capture_screenshot(window).expect("orb board image");
        let rendered = started.elapsed();
        if frame >= WARM_FRAMES {
            draws.push(drawn.as_secs_f64() * 1e6);
            renders.push(rendered.as_secs_f64() * 1e6);
        }
    }
    frame_stats::stop_observing_draws();
    WindowCost {
        draw_mean_us: draws.iter().sum::<f64>() / draws.len() as f64,
        draw_us: median(draws),
        render_us: median(renders),
        scene: scene.get(),
    }
}

fn board_row(board: Board, empty: &WindowCost) -> Value {
    let cost = window_cost(board);
    let per = |total: f64, base: f64| (total - base) / board.count.max(1) as f64;
    json!({
        "layout": match board.layout { Layout::Grid => "grid", Layout::Rail => "rail" },
        "family": format!("{:?}", board.family), "state": board.states.name(),
        "orbs": board.count, "side": board.side,
        "draw_us": cost.draw_us, "draw_mean_us": cost.draw_mean_us, "render_us": cost.render_us,
        "draw_us_per_orb": per(cost.draw_us, empty.draw_us),
        "render_us_per_orb": per(cost.render_us, empty.render_us),
        "quads": cost.scene.quads, "paths": cost.scene.paths,
        "path_vertices": cost.scene.path_vertices,
        "path_batches": cost.scene.path_batches, "batches": cost.scene.batches,
    })
}

fn prims_rows(inks: &Inks) -> Vec<Value> {
    let mut rows = Vec::new();
    for family in OrbFamily::ALL {
        for state in OrbState::ALL {
            for slot in SIZES {
                let drawn = prims(family, state, slot, 1.3, 1.3, inks);
                let us = per_call(CALLS, |call| {
                    std::hint::black_box(prims(
                        family,
                        state,
                        slot,
                        f64::from(call) / 60.,
                        f64::from(call) / 60.,
                        inks,
                    ));
                });
                rows.push(json!({"family": format!("{family:?}"), "state": format!("{state:?}"),
                    "slot": slot, "dots": drawn.dots.len(), "strokes": drawn.strokes.len(), "prims_us": us}));
            }
        }
    }
    rows
}

fn track_rows(inks: &Inks) -> Vec<Value> {
    let mut tracks = Vec::new();
    for family in OrbFamily::ALL {
        let working = Request {
            state: OrbState::Working,
            task: None,
            family,
            tier: OrbTier::Auto,
            slot: 20.,
            rest: None,
            then_idle: false,
            looping_done: false,
            vanish: false,
            still: false,
        };
        let idle = Request {
            state: OrbState::Idle,
            ..working
        };
        let mut track = Track::new(&working, 0.);
        let steady = per_call(CALLS, |call| {
            std::hint::black_box(track.frame(&working, f64::from(call) / 60., inks));
        });
        let mut track = Track::new(&working, 0.);
        let turning = per_call(CALLS, |call| {
            let now = 100. + f64::from(call) / 60.;
            let asked = if (call / 45) % 2 == 0 {
                &working
            } else {
                &idle
            };
            std::hint::black_box(track.frame(asked, now, inks));
        });
        tracks.push(
            json!({"family": format!("{family:?}"), "steady_us": steady, "turning_us": turning}),
        );
    }
    tracks
}

#[test]
#[ignore = "release microbenchmark of the orb engine; ORB_PERF_OUT saves the JSON"]
fn orb_costs() {
    frame_stats::enable();
    let inks = Inks::from_theme(&theme());
    let only_windows = std::env::var_os("ORB_PERF_WINDOWS_ONLY").is_some();
    let (rows, tracks) = if only_windows {
        (Vec::new(), Vec::new())
    } else {
        (prims_rows(&inks), track_rows(&inks))
    };
    let board = |layout, family, states, count, side| Board {
        layout,
        family,
        states,
        count,
        side,
    };
    let empty = window_cost(board(
        Layout::Grid,
        OrbFamily::Dots,
        States::All(OrbState::Working),
        0,
        14.,
    ));
    let empty_rail = window_cost(board(
        Layout::Rail,
        OrbFamily::Dots,
        States::All(OrbState::Working),
        0,
        14.,
    ));
    let mut windows = vec![
        json!({"layout": "grid", "orbs": 0, "draw_us": empty.draw_us, "render_us": empty.render_us}),
        json!({"layout": "rail", "orbs": 0, "draw_us": empty_rail.draw_us, "render_us": empty_rail.render_us}),
    ];
    for family in OrbFamily::ALL {
        for (layout, states, count, side) in [
            (Layout::Grid, States::All(OrbState::Working), ORBS, 14.),
            (Layout::Grid, States::All(OrbState::Idle), ORBS, 14.),
            (Layout::Grid, States::All(OrbState::Working), 1, 34.),
            (Layout::Rail, States::Rail, ORBS, 14.),
            (Layout::Rail, States::All(OrbState::Idle), ORBS, 14.),
        ] {
            let base = match layout {
                Layout::Grid => &empty,
                Layout::Rail => &empty_rail,
            };
            windows.push(board_row(board(layout, family, states, count, side), base));
        }
    }
    let report = json!({
        "build": if cfg!(debug_assertions) { "debug" } else { "release" }, "board": board_size(),
        "prims": rows, "tracks": tracks, "windows": windows,
    });
    eprintln!("{report}");
    if let Some(out) = std::env::var_os("ORB_PERF_OUT") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).expect("the orb perf directory");
        std::fs::write(out.join("orb-perf.json"), report.to_string()).expect("the report saves");
    }
}

const FOCUS: [(&str, f32, OrbState); 6] = [
    ("feed head", 34., OrbState::Idle),
    ("feed head", 34., OrbState::Working),
    ("rail row", 14., OrbState::Idle),
    ("rail row", 14., OrbState::Working),
    ("work log title", 18., OrbState::Idle),
    ("work log title", 18., OrbState::Working),
];
const FOCUS_FRAMES: u32 = 300;

fn save_focus(name: &str, report: &Value) {
    eprintln!("{report}");
    if let Some(out) = std::env::var_os("ORB_PERF_OUT") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).expect("the orb perf directory");
        std::fs::write(out.join(name), report.to_string()).expect("the report saves");
    }
}

#[test]
#[ignore = "release microbenchmark of the feed head, rail row and work log title orbs; ORB_PERF_OUT saves focus.json"]
fn focus_orb_costs() {
    frame_stats::enable();
    let inks = Inks::from_theme(&theme());
    let board = |count, state, side| Board {
        layout: Layout::Grid,
        family: OrbFamily::Dots,
        states: States::All(state),
        count,
        side,
    };
    let empty = window_cost(board(0, OrbState::Working, 14.));
    let rows: Vec<Value> = FOCUS
        .into_iter()
        .map(|(orb, side, state)| {
            let slot = f64::from(side);
            let at = |frame: u32| {
                prims(
                    OrbFamily::Dots,
                    state,
                    slot,
                    f64::from(frame) / 60.,
                    5.,
                    &inks,
                )
            };
            let most = (0..FOCUS_FRAMES).map(at).fold((0, 0), |most, drawn| {
                if drawn.dots.len() + drawn.strokes.len() > most.0 + most.1 {
                    (drawn.dots.len(), drawn.strokes.len())
                } else {
                    most
                }
            });
            let prims_us = per_call(CALLS, |call| {
                std::hint::black_box(at(call));
            });
            let request = Request {
                state,
                task: None,
                family: OrbFamily::Dots,
                tier: OrbTier::Auto,
                slot,
                rest: None,
                then_idle: false,
                looping_done: false,
                vanish: false,
                still: false,
            };
            let mut track = Track::new(&request, 0.);
            let track_us = per_call(CALLS, |call| {
                std::hint::black_box(track.frame(&request, f64::from(call) / 60., &inks));
            });
            let window = window_cost(board(1, state, side));
            json!({"orb": orb, "side": side, "state": format!("{state:?}"),
                "dots": most.0, "strokes": most.1, "prims_us": prims_us, "track_us": track_us,
                "draw_us": window.draw_us - empty.draw_us, "quads": window.scene.quads,
                "paths": window.scene.paths})
        })
        .collect();
    save_focus(
        "focus.json",
        &json!({"build": if cfg!(debug_assertions) { "debug" } else { "release" }, "rows": rows}),
    );
}

struct Ticking {
    side: f32,
    state: OrbState,
    renders: Rc<Cell<usize>>,
}

impl Render for Ticking {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.renders.set(self.renders.get() + 1);
        div().child(Orb::new("focus").state(self.state).size(px(self.side)))
    }
}

#[gpui::test]
#[ignore = "ticks per second of the feed head, rail row and work log title orbs; ORB_PERF_OUT saves focus-ticks.json"]
fn focus_orb_ticks(cx: &mut gpui::TestAppContext) {
    cx.update(|cx| cx.set_global(theme()));
    let mut rows = Vec::new();
    for (orb, side, state) in FOCUS {
        let renders = Rc::new(Cell::new(0));
        let counted = renders.clone();
        let (_, window) = cx.add_window_view(move |_, _| Ticking {
            side,
            state,
            renders: counted,
        });
        window.run_until_parked();
        window.executor().advance_clock(Duration::from_secs(1));
        window.run_until_parked();
        let before = renders.get();
        window.executor().advance_clock(Duration::from_secs(2));
        window.run_until_parked();
        let per_second = (renders.get() - before) as f64 / 2.;
        rows.push(json!({"orb": orb, "side": side, "state": format!("{state:?}"), "ticks_per_second": per_second}));
        window.update(|window, _| window.remove_window());
        window.run_until_parked();
    }
    save_focus("focus-ticks.json", &json!({"rows": rows}));
}

struct TierBoard {
    family: OrbFamily,
    state: OrbState,
    tier: OrbTier,
    side: f32,
    count: usize,
}

impl Render for TierBoard {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let mut row = div().size_full().flex().flex_wrap().gap(px(4.));
        for i in 0..self.count {
            row = row.child(
                Orb::new(("tier-orb", i))
                    .family(self.family)
                    .state(self.state)
                    .tier(self.tier)
                    .size(px(self.side)),
            );
        }
        minicode_ui::orb::layer("tier-perf-layer", minicode_ui::orb::layer_root(row))
    }
}

fn scene_cost<V: Render + 'static>(board: V) -> (SceneCount, f64) {
    frame_stats::enable();
    let side = board_size();
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(AppleTextSystem::new()),
        Arc::new(IconAssets),
        || Ok(Some(Box::new(MetalHeadlessRenderer::new()))),
    );
    cx.allow_parking();
    cx.update(|cx| cx.set_global(theme()));
    let window: AnyWindowHandle = cx
        .open_window(size(px(side.0), px(side.1)), |_, cx| cx.new(|_| board))
        .expect("headless orb board")
        .into();
    let scene = Rc::new(Cell::new(SceneCount::default()));
    frame_stats::observe_draws({
        let scene = scene.clone();
        move |drawn, _, _, _, _| scene.set(count_scene(drawn))
    });
    let mut draws = Vec::with_capacity(8);
    for frame in 0..10 {
        cx.advance_clock(Duration::from_millis(33));
        let drawn = cx
            .update_window(window, |_, window, cx| {
                window.refresh();
                let started = Instant::now();
                window.draw(cx).clear(cx);
                started.elapsed()
            })
            .expect("the orb board is open");
        if frame >= 2 {
            draws.push(drawn.as_secs_f64() * 1e6);
        }
    }
    frame_stats::stop_observing_draws();
    (scene.get(), median(draws))
}

#[test]
#[ignore = "scoped Flat vs Auto work-count comparison at 14 and 18 px; ORB_PERF_OUT saves flat-vs-auto.json"]
fn flat_vs_auto_work_counts_at_row_sizes() {
    let inks = Inks::from_theme(&theme());
    let mut rows = Vec::new();
    for family in OrbFamily::ALL {
        for side in [14.0_f32, 18.0_f32] {
            for state in [
                OrbState::Working,
                OrbState::Thinking,
                OrbState::Background,
                OrbState::Attention,
                OrbState::Done,
            ] {
                for tier in [OrbTier::Auto, OrbTier::Flat] {
                    let request = Request {
                        state,
                        task: None,
                        family,
                        tier,
                        slot: f64::from(side),
                        rest: None,
                        then_idle: false,
                        looping_done: false,
                        vanish: false,
                        still: false,
                    };
                    let mut track = Track::new(&request, 0.);
                    let drawn = track.frame(&request, 1.1, &inks);
                    let (dots, strokes, tris) =
                        (drawn.dots.len(), drawn.strokes.len(), drawn.tris.len());
                    let (scene, draw_us) = scene_cost(TierBoard {
                        family,
                        state,
                        tier,
                        side,
                        count: 16,
                    });
                    rows.push(json!({
                        "family": format!("{family:?}"),
                        "side": side,
                        "state": format!("{state:?}"),
                        "tier": format!("{tier:?}"),
                        "dots": dots,
                        "strokes": strokes,
                        "tris": tris,
                        "quads_16": scene.quads,
                        "paths_16": scene.paths,
                        "draw_us_16": draw_us,
                    }));
                }
            }
        }
    }
    save_focus("flat-vs-auto.json", &json!({"rows": rows}));
}
