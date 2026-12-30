use super::animation_perf_tests::{
    OpenSession, WORKING_SESSIONS, World, measure_ticks, working_workspace,
};
use super::*;
use gpui::{Bounds, Pixels, Point};
use minicode_inbox::{Inbox, fixtures};
use serde_json::json;
use std::collections::BTreeMap;

const ITEMS: usize = 400;
const SECTIONS: usize = 40;
const COMMENTS: usize = 80;
const RAIL_SESSIONS: usize = 60;
const FRAME: std::time::Duration = std::time::Duration::from_micros(8_333);
const SWIPE_FRAMES: u32 = 180;
const SWIPE_START_PX: f32 = 60.;
const SWIPE_DECAY_S: f32 = 0.35;

struct InboxWorld {
    world: World,
    inbox: Entity<Inbox>,
}

pub(super) fn rail_rows() -> serde_json::Value {
    json!(
        (0..RAIL_SESSIONS)
            .map(|index| {
                let working = index < 6;
                json!({"id": if working { format!("w{index}") } else { format!("idle{index}") },
                "projectId":"p","revision":1,
                "status": if working { "running" } else { "idle" },
                "createdAt":1,"updatedAt":2 + index,
                "title":format!("Rail session {index}"),"harness":"claude","cwd":"/synthetic/working",
                "model":"claude:opus","runtimeMode":"supervised"})
            })
            .chain(std::iter::once(
                json!({"id":"scroll","projectId":"p","revision":1,"status":"running","createdAt":1,
                "updatedAt":3,"title":"Open working session","harness":"claude","cwd":"/synthetic/working",
                "model":"claude:opus","runtimeMode":"supervised"})
            ))
            .collect::<Vec<_>>()
    )
}

fn inbox_world() -> InboxWorld {
    let mut world = working_workspace(40, OpenSession::Idle, WORKING_SESSIONS);
    let workspace = world
        .window
        .downcast::<Workspace>()
        .expect("a Workspace window");
    let inbox = workspace
        .update(world.capture.app(), |workspace, window, cx| {
            workspace
                .sessions
                .apply_snapshot("p", serde_json::from_value(rail_rows()).expect("rail rows"))
                .expect("rail project");
            workspace.refresh_rail(cx);
            workspace.open_inbox(window, cx);
            workspace.inbox().cloned().expect("Inbox open")
        })
        .expect("open the Inbox");
    world.capture.app().run_until_parked();
    world.capture.app().update(|cx| {
        inbox.update(cx, |inbox, cx| {
            let first = fixtures::item(0);
            inbox.seed_reads(
                &first,
                fixtures::details(SECTIONS),
                fixtures::thread(COMMENTS),
                cx,
            );
            inbox.seed(fixtures::items(ITEMS), cx);
            inbox.select(&first, cx);
        })
    });
    crate::session_view::scroll_perf_tests::bench::settle(&mut world.capture, world.window);
    settle_frames(&mut world, 4);
    InboxWorld { world, inbox }
}

fn settle_frames(world: &mut World, frames: u32) {
    for _ in 0..frames {
        world.capture.app().advance_clock(FRAME);
        world.capture.app().run_until_parked();
        world
            .capture
            .app()
            .update_window(world.window, |_, window, cx| window.simulate_next_frame(cx))
            .expect("headless window");
        world.capture.app().run_until_parked();
    }
}

fn list_bounds(world: &mut InboxWorld) -> Bounds<Pixels> {
    let inbox = world.inbox.clone();
    world
        .world
        .capture
        .app()
        .update(|cx| inbox.read(cx).list_state().viewport_bounds())
}

fn detail_point(list: Bounds<Pixels>) -> Point<Pixels> {
    gpui::point(
        list.right()
            + (crate::session_view::scroll_perf_tests::bench::VIEWPORT.width - list.right()) / 2.,
        list.top() + gpui::px(420.),
    )
}

#[derive(Default)]
struct Totals {
    frames: Vec<f64>,
    views_rendered: u32,
    views_reused: u32,
    invalidations: usize,
    rendered: BTreeMap<&'static str, u32>,
    origins: BTreeMap<&'static str, u32>,
    counters: BTreeMap<&'static str, u32>,
    slow: Vec<serde_json::Value>,
}

impl Totals {
    fn add(&mut self, step: u32, ms: f64, stats: gpui::frame_stats::FrameStats) {
        self.views_rendered += stats.views_rendered;
        self.views_reused += stats.views_reused;
        self.invalidations += stats.list_invalidations.len();
        for (name, count) in &stats.rendered {
            *self.rendered.entry(name).or_default() += count;
        }
        for (name, count) in &stats.origins {
            *self.origins.entry(name).or_default() += count;
        }
        for (name, count) in &stats.counters {
            *self.counters.entry(name).or_default() += count;
        }
        if ms > FRAME.as_secs_f64() * 1000. && self.slow.len() < 6 {
            self.slow.push(json!({"step": step, "ms": ms,
                "rendered": stats.rendered.iter().map(|(name, count)| json!([name, count])).collect::<Vec<_>>(),
                "counters": stats.counters.iter().map(|(name, count)| json!([name, count])).collect::<Vec<_>>()}));
        }
        self.frames.push(ms);
    }

    fn summary(self, workload: &str) -> serde_json::Value {
        let count = self.frames.len().max(1) as f64;
        let mut sorted = self.frames.clone();
        sorted.sort_by(f64::total_cmp);
        let at = |q: f64| sorted[((sorted.len() - 1) as f64 * q) as usize];
        let over = self
            .frames
            .iter()
            .filter(|ms| **ms > FRAME.as_secs_f64() * 1000.)
            .count();
        json!({
            "surface": "minicode-inbox",
            "workload": workload,
            "frames": self.frames.len(),
            "p50_ms": at(0.5), "p95_ms": at(0.95), "p99_ms": at(0.99), "max_ms": sorted[sorted.len() - 1],
            "over_8_333ms": over,
            "views_rendered_per_frame": self.views_rendered as f64 / count,
            "views_reused_per_frame": self.views_reused as f64 / count,
            "list_invalidations": self.invalidations,
            "rendered": self.rendered,
            "origins": self.origins,
            "counters_per_frame": self.counters.iter().map(|(name, total)| (name.to_string(), *total as f64 / count)).collect::<BTreeMap<_, _>>(),
            "slow": self.slow,
        })
    }
}

fn wheel(world: &mut World, pointer: Point<Pixels>, dy: f32) {
    world
        .capture
        .app()
        .update_window(world.window, |_, window, cx| {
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
}

fn swipe(
    world: &mut InboxWorld,
    pointer: Point<Pixels>,
    direction: f32,
    between: impl FnMut(u32, &mut InboxWorld),
) -> Totals {
    swipe_frames(world, pointer, direction, SWIPE_FRAMES, between)
}

fn swipe_frames(
    world: &mut InboxWorld,
    pointer: Point<Pixels>,
    direction: f32,
    frames: u32,
    mut between: impl FnMut(u32, &mut InboxWorld),
) -> Totals {
    let window = world.world.window;
    world
        .world
        .capture
        .app()
        .update_window(window, |_, window, cx| {
            window.simulate_mouse_move(pointer, cx)
        })
        .expect("headless window");
    settle_frames(&mut world.world, 2);
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    let mut totals = Totals::default();
    for step in 0..frames {
        let elapsed = step as f32 * FRAME.as_secs_f32();
        let dy = direction * SWIPE_START_PX * (-elapsed / SWIPE_DECAY_S).exp();
        let started = std::time::Instant::now();
        world.world.capture.app().advance_clock(FRAME);
        between(step, world);
        wheel(&mut world.world, pointer, dy);
        world.world.capture.app().run_until_parked();
        let ms = started.elapsed().as_secs_f64() * 1000.;
        totals.add(step, ms, gpui::frame_stats::take());
    }
    totals
}

fn changed(step: u32, world: &mut InboxWorld) {
    let inbox = world.inbox.clone();
    world.world.capture.app().update(|cx| {
        inbox.update(cx, |inbox, cx| {
            if step % 12 == 6 {
                inbox.add_item(fixtures::item(10_000 + step as usize), cx);
            } else if step.is_multiple_of(12) {
                let mut next = inbox.visible(cx)[8].clone();
                next.title = format!("{} (updated {step})", next.title);
                inbox.replace_item(&next, cx);
            }
        })
    });
}

fn check_tick(step: u32, world: &mut InboxWorld) {
    if !step.is_multiple_of(12) {
        return;
    }
    let inbox = world.inbox.clone();
    world.world.capture.app().update(|cx| {
        let checks = inbox
            .read(cx)
            .detail()
            .and_then(|detail| detail.read(cx).pr()?.checks.clone())
            .expect("the open PR has checks");
        checks.update(cx, |_, cx| cx.notify());
    });
}

fn open_items(world: &mut InboxWorld) -> serde_json::Value {
    let inbox = world.inbox.clone();
    let mut first = Vec::new();
    let mut settled = Vec::new();
    let mut totals = Totals::default();
    for pick in 1..9 {
        let item = world.world.capture.app().update(|cx| {
            inbox.update(cx, |inbox, cx| {
                let item = inbox.visible(cx)[pick].clone();
                inbox.seed_reads(
                    &item,
                    fixtures::details(SECTIONS),
                    fixtures::thread(COMMENTS),
                    cx,
                );
                item
            })
        });
        gpui::frame_stats::enable();
        gpui::frame_stats::take();
        let started = std::time::Instant::now();
        world
            .world
            .capture
            .app()
            .update(|cx| inbox.update(cx, |inbox, cx| inbox.select(&item, cx)));
        world.world.capture.app().run_until_parked();
        world
            .world
            .capture
            .app()
            .update_window(world.world.window, |_, window, cx| {
                window.simulate_next_frame(cx)
            })
            .expect("headless window");
        world.world.capture.app().run_until_parked();
        let one = started.elapsed().as_secs_f64() * 1000.;
        settle_frames(&mut world.world, 2);
        let all = started.elapsed().as_secs_f64() * 1000.;
        totals.add(pick as u32, one, gpui::frame_stats::take());
        first.push(one);
        settled.push(all);
    }
    let mut summary = totals.summary("open-item");
    summary["first_frame_ms"] = json!(first);
    summary["three_frames_ms"] = json!(settled);
    summary
}

fn rail_scroll(world: &mut InboxWorld) -> serde_json::Value {
    let pointer = gpui::point(gpui::px(120.), gpui::px(400.));
    let totals = swipe(world, pointer, -1., |_, _| {});
    totals.summary("rail-swipe")
}

fn rail_ticks(world: &mut InboxWorld) -> serde_json::Value {
    let cost = measure_ticks(&mut world.world.capture, world.world.window);
    json!({
        "surface": "minicode-inbox",
        "workload": "rail-spinner-ticks",
        "frames": cost.frames,
        "views_rendered_per_frame": cost.views_rendered as f64 / cost.frames.max(1) as f64,
        "views_reused_per_frame": cost.views_reused as f64 / cost.frames.max(1) as f64,
        "draw_ms_per_frame": cost.draw.as_secs_f64() * 1000. / cost.frames.max(1) as f64,
        "max_draw_ms": cost.max_draw.as_secs_f64() * 1000.,
        "rendered": cost.rendered.iter().map(|(name, count)| json!([name, count])).collect::<Vec<_>>(),
        "origins": cost.origins.iter().map(|(name, count)| json!([name, count])).collect::<Vec<_>>(),
    })
}

#[test]
#[ignore = "optimized off-screen Inbox measurement; run explicitly with --release --ignored --nocapture"]
fn inbox_scrolling_opening_and_updates() {
    let mut world = inbox_world();
    let list = list_bounds(&mut world);
    let list_point = list.center();
    let detail = detail_point(list);
    let report = |value: serde_json::Value| eprintln!("{value}");
    let inbox = world.inbox.clone();
    let cards = world.world.capture.app().update(|cx| {
        let state = inbox.read(cx).list_state().clone();
        (0..state.item_count())
            .filter_map(|index| state.bounds_for_item(index))
            .map(|bounds| f32::from(bounds.size.height))
            .collect::<Vec<_>>()
    });
    report(json!({"surface": "minicode-inbox", "workload": "card-heights", "heights": cards}));
    report(rail_ticks(&mut world));
    report(swipe(&mut world, list_point, -1., |_, _| {}).summary("list-swipe"));
    report(swipe(&mut world, detail, -1., |_, _| {}).summary("detail-swipe"));
    report(swipe(&mut world, detail, 1., |_, _| {}).summary("detail-swipe-back"));
    report(swipe(&mut world, list_point, -1., changed).summary("list-swipe-with-updates"));
    report(swipe(&mut world, detail, -1., check_tick).summary("detail-swipe-with-check-updates"));
    report(open_items(&mut world));
    report(rail_scroll(&mut world));
}

const GUARD_FRAMES: u32 = 24;

fn rendered(totals: &Totals, view: &str) -> u32 {
    totals.rendered.get(view).copied().unwrap_or(0)
}

#[test]
fn a_rail_spinner_tick_with_the_inbox_open_reuses_the_open_item() {
    let mut world = inbox_world();
    let cost = measure_ticks(&mut world.world.capture, world.world.window);
    let item_views = cost
        .rendered
        .iter()
        .filter(|(view, _)| view.starts_with("detail::") || view.starts_with("actions::"))
        .collect::<Vec<_>>();
    assert!(
        item_views.is_empty(),
        "a rail spinner tick redrew the open Inbox item: {item_views:?} over {} ticks",
        cost.frames
    );
}

#[test]
fn scrolling_the_inbox_list_reuses_the_open_detail() {
    let mut world = inbox_world();
    let list = list_bounds(&mut world);
    let totals = swipe_frames(&mut world, list.center(), -1., GUARD_FRAMES, |_, _| {});
    assert!(
        rendered(&totals, "minicode_inbox::Inbox") > 0,
        "the swipe reached the Inbox list: {:?}",
        totals.origins
    );
    assert_eq!(
        rendered(&totals, "detail::InboxDetail"),
        0,
        "scrolling the list redrew the open item: {:?}, caused by {:?}",
        totals.rendered,
        totals.origins
    );
}

const DETAIL_BLOCKS_PER_FRAME: f64 = 120.;

#[test]
fn a_detail_scroll_frame_lays_out_only_rows_near_its_viewport() {
    let mut world = inbox_world();
    let detail = detail_point(list_bounds(&mut world));
    let totals = swipe_frames(&mut world, detail, -1., GUARD_FRAMES, |_, _| {});
    let frames = totals.frames.len() as f64;
    let blocks = totals
        .counters
        .get("markdown blocks built")
        .copied()
        .unwrap_or(0) as f64
        / frames;
    assert!(
        totals.origins.contains_key("detail::InboxDetail"),
        "the swipe scrolled the detail: {:?}",
        totals.origins
    );
    assert!(
        blocks <= DETAIL_BLOCKS_PER_FRAME,
        "a detail scroll frame built {blocks} markdown blocks, more than the {DETAIL_BLOCKS_PER_FRAME} near one viewport"
    );
    let inbox = world.inbox.clone();
    let (viewport, tallest) = world.world.capture.app().update(|cx| {
        let detail = inbox.read(cx).detail().expect("an open item").clone();
        let state = detail.read(cx).summary_state().clone();
        let tallest = (0..state.item_count())
            .filter_map(|index| {
                state
                    .bounds_for_item(index)
                    .map(|bounds| (index, bounds.size.height))
            })
            .max_by(|a, b| f32::from(a.1).total_cmp(&f32::from(b.1)));
        (state.viewport_bounds().size.height, tallest)
    });
    let (row, height) = tallest.expect("rows drawn in the detail");
    assert!(
        height <= viewport,
        "detail row {row} is {height:?} tall, taller than its {viewport:?} viewport"
    );
}

#[test]
fn arriving_and_changed_items_keep_the_list_in_place() {
    let mut world = inbox_world();
    let inbox = world.inbox.clone();
    let top = |world: &mut InboxWorld| {
        world.world.capture.app().update(|cx| {
            let inbox = inbox.read(cx);
            let offset = inbox.list_state().logical_scroll_top();
            let key =
                minicode_app_client::rules::inbox::item_key(&inbox.visible(cx)[offset.item_ix]);
            (key, offset.offset_in_item)
        })
    };
    world.world.capture.app().update(|cx| {
        inbox.read(cx).list_state().scroll_to(gpui::ListOffset {
            item_ix: 40,
            offset_in_item: gpui::px(10.),
        })
    });
    settle_frames(&mut world.world, 2);
    let before = top(&mut world);
    world
        .world
        .capture
        .app()
        .update(|cx| inbox.update(cx, |inbox, cx| inbox.add_item(fixtures::item(20_000), cx)));
    settle_frames(&mut world.world, 2);
    assert_eq!(
        top(&mut world),
        before,
        "an arriving item moved the scrolled list"
    );
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    world.world.capture.app().update(|cx| {
        inbox.update(cx, |inbox, cx| {
            let mut next = inbox.visible(cx)[45].clone();
            next.title = format!("{} (edited)", next.title);
            inbox.replace_item(&next, cx);
        })
    });
    settle_frames(&mut world.world, 2);
    let invalidated = gpui::frame_stats::take()
        .list_invalidations
        .into_iter()
        .map(|(_, rows)| rows.len())
        .sum::<usize>();
    assert_eq!(
        top(&mut world),
        before,
        "a changed item moved the scrolled list"
    );
    assert_eq!(
        invalidated, 1,
        "a changed item remeasured {invalidated} rows"
    );
}
