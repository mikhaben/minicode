use super::*;
use crate::session_view::scroll_perf_tests::bench;
use crate::settings::appearance::{AppearancePage, Preferences};
use crate::settings::remaining::local::{self, Local};
use gpui::{AnyWindowHandle, App, WindowHandle};
use serde_json::json;
use std::time::{Duration, Instant};

const PROJECTS: usize = 6;
const SESSIONS_PER_PROJECT: usize = 50;
const RUNNING_EVERY: usize = 7;
const LONG_USED_TABS: &[(usize, bool)] = &[(600, true), (600, true), (400, false), (400, false)];
const GUARD_TABS: &[(usize, bool)] = &[(40, false), (40, true)];
const REPEATS: usize = 3;
const RELAYS_OUT_EVERY_WINDOW: &[&str] = &["layout/interface-scale", "layout/sessions-in"];

pub(super) struct World {
    pub capture: minicode_launch::headless::Capture,
    pub settings_window: WindowHandle<Workspace>,
    pub work_window: WindowHandle<Workspace>,
    pub page: Entity<AppearancePage>,
    _runtime: tokio::runtime::Runtime,
    _data: tempfile::TempDir,
}

impl World {
    fn windows(&self) -> [AnyWindowHandle; 2] {
        [self.settings_window.into(), self.work_window.into()]
    }
}

fn rows(project: usize) -> serde_json::Value {
    json!(
        (0..SESSIONS_PER_PROJECT)
            .map(|index| {
                let running = (project * SESSIONS_PER_PROJECT + index).is_multiple_of(RUNNING_EVERY);
                json!({"id":format!("s{project}-{index}"),"projectId":format!("p{project}"),"revision":1,
                    "status":if running {"running"} else {"idle"},"createdAt":1,"updatedAt":2 + index,
                    "title":format!("Synthetic session {index} of project {project}"),"harness":"claude",
                    "cwd":format!("/synthetic/project-{project}"),"model":"claude:opus","runtimeMode":"supervised"})
            })
            .collect::<Vec<_>>()
    )
}

fn transcript(
    id: &str,
    blocks: usize,
    long: bool,
) -> minicode_connection::minicode_protocol::sessions::HostSession {
    let mut host = if long {
        super::animation_perf_tests::long_turns(blocks)
    } else {
        serde_json::to_value(bench::session(blocks, "minicode")).expect("synthetic session json")
    };
    host["projectId"] = json!("p0");
    host["session"]["id"] = json!(id);
    serde_json::from_value(host).expect("synthetic transcript")
}

fn long_used_workspace(
    tabs: &[(usize, bool)],
    capture: &mut minicode_launch::headless::Capture,
    runtime: &tokio::runtime::Runtime,
    data: &std::path::Path,
) -> WindowHandle<Workspace> {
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
    let settings = DeviceSettings::load(data);
    let window = capture
        .app()
        .open_window(bench::VIEWPORT, |_, cx| {
            cx.new(|cx| Workspace::new(None, settings, None, None, false, cx))
        })
        .expect("off-screen Workspace");
    bench::settle(capture, window.into());
    let opened = window
        .update(capture.app(), |workspace, window, cx| {
            workspace.machine = Some(machine);
            workspace.environment_id = Some("synthetic".into());
            workspace.shown_connection = ConnectionState::Connected;
            workspace.restore = Restore::Applied;
            workspace.sessions = crate::sessions::SessionList::new(
                (0..PROJECTS)
                    .map(|project| crate::sessions::ProjectRef {
                        id: format!("p{project}"),
                        cwd: format!("/synthetic/project-{project}"),
                        listed: true,
                        look: Default::default(),
                    })
                    .collect(),
            );
            for project in 0..PROJECTS {
                workspace
                    .sessions
                    .apply_snapshot(
                        &format!("p{project}"),
                        serde_json::from_value(rows(project)).expect("synthetic rows"),
                    )
                    .expect("synthetic project");
            }
            workspace.refresh_rail(cx);
            let mut opened = Vec::new();
            for (index, _) in tabs.iter().enumerate() {
                let id = format!("s0-{}", index + 1);
                workspace.decks.open_agent(&id);
                workspace.show_active(window, cx);
                opened.push((
                    id.clone(),
                    workspace.views.get(&id).expect("tab mounted").0.clone(),
                ));
            }
            cx.notify();
            opened
        })
        .expect("mount long-used Workspace");
    for ((id, view), &(blocks, long)) in opened.into_iter().zip(tabs) {
        capture.app().update(|cx| {
            view.update(cx, |view, cx| {
                crate::session_view::feed_perf_tests::seed(view, transcript(&id, blocks, long), cx);
                cx.notify();
            })
        });
        bench::settle(capture, window.into());
    }
    window
}

pub(super) fn world(tabs: &[(usize, bool)]) -> World {
    let runtime = minicode_connection::runtime().expect("synthetic workspace runtime");
    let data = tempfile::tempdir().expect("synthetic preferences");
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    capture
        .app()
        .update(|cx| crate::settings::runtime::init(data.path(), cx));
    let work_window = long_used_workspace(tabs, &mut capture, &runtime, data.path());
    let settings_window = long_used_workspace(tabs, &mut capture, &runtime, data.path());
    settings_window
        .update(capture.app(), |workspace, window, cx| {
            workspace.open_settings_page("appearance", window, cx)
        })
        .expect("open Settings");
    bench::settle(&mut capture, settings_window.into());
    let page = settings_window
        .update(capture.app(), |workspace, _, cx| {
            workspace
                .settings_view
                .as_ref()
                .and_then(|view| view.read(cx).appearance_page())
                .expect("Appearance page open")
        })
        .expect("Settings window");
    let mut world = World {
        capture,
        settings_window,
        work_window,
        page,
        _runtime: runtime,
        _data: data,
    };
    for window in world.windows() {
        bench::settle(&mut world.capture, window);
    }
    world
}

#[derive(Debug, Default)]
pub(super) struct ChangeCost {
    pub change: Duration,
    pub parked: Duration,
    pub draw: Duration,
    pub draw_time: Duration,
    pub frames: u32,
    pub views_rendered: u32,
    pub views_reused: u32,
    pub refresh_frames: u32,
    pub rendered: Vec<(&'static str, u32)>,
    pub counters: Vec<(&'static str, u32)>,
}

impl ChangeCost {
    pub fn total(&self) -> Duration {
        self.change + self.parked + self.draw
    }

    pub fn counter(&self, name: &str) -> u32 {
        self.counters
            .iter()
            .find(|(counter, _)| *counter == name)
            .map_or(0, |(_, count)| *count)
    }
}

pub(super) fn measure(world: &mut World, change: impl FnOnce(&mut World)) -> ChangeCost {
    gpui::frame_stats::enable();
    world.capture.app().run_until_parked();
    gpui::frame_stats::take();
    let started = Instant::now();
    change(world);
    let changed = Instant::now();
    world.capture.app().run_until_parked();
    let parked = Instant::now();
    for window in world.windows() {
        world
            .capture
            .app()
            .update_window(window, |_, window, cx| window.simulate_next_frame(cx))
            .expect("headless window");
    }
    world.capture.app().run_until_parked();
    let drawn = Instant::now();
    let stats = gpui::frame_stats::take();
    let mut rendered = stats.rendered;
    rendered.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    ChangeCost {
        change: changed - started,
        parked: parked - changed,
        draw: drawn - parked,
        draw_time: stats.draw_time,
        frames: stats.frames,
        views_rendered: stats.views_rendered,
        views_reused: stats.views_reused,
        refresh_frames: stats.refresh_frames,
        rendered,
        counters: stats.counters,
    }
}

pub(super) fn set(world: &mut World, edit: impl FnOnce(&mut Preferences)) {
    let page = world.page.clone();
    world.capture.app().update(|cx| {
        page.update(cx, |page, cx| {
            edit(&mut page.prefs);
            page.commit(cx);
        })
    });
}

fn write_local(world: &mut World, key: &'static str, value: &'static str) {
    world.capture.app().update(|cx: &mut App| {
        let store = cx
            .global::<crate::settings::runtime::SettingsRuntime>()
            .store
            .clone();
        Local::write(&store, key, value, cx).expect("synthetic local preference saved");
    });
}

type Control = (&'static str, Box<dyn Fn(&mut World, usize)>);

fn redraw(label: &'static str, settings: bool) -> Control {
    (
        label,
        Box::new(move |world, _| {
            let window: AnyWindowHandle = if settings {
                world.settings_window.into()
            } else {
                world.work_window.into()
            };
            world
                .capture
                .app()
                .update_window(window, |root, _, cx| cx.notify(root.entity_id()))
                .expect("headless window");
        }),
    )
}

fn appearance(label: &'static str, edit: fn(&mut Preferences, usize)) -> Control {
    (
        label,
        Box::new(move |world, step| set(world, |prefs| edit(prefs, step))),
    )
}

fn local_flag(label: &'static str, key: &'static str, values: [&'static str; 2]) -> Control {
    (
        label,
        Box::new(move |world, step| write_local(world, key, values[step % 2])),
    )
}

fn controls() -> Vec<Control> {
    vec![
        appearance("display/clock", |p, step| {
            p.clock = ["12h", "24h", "system"][step % 3].into()
        }),
        appearance("display/orb-style", |p, step| {
            p.orb_style = ["rings", "lattice", "dots"][step % 3].into()
        }),
        appearance("display/orb-palette", |p, step| {
            p.orb_palette = ["full", "tinted", "mono"][step % 3].into()
        }),
        appearance("display/orb-status-colors", |p, step| {
            p.orb_status_colors = ["palette", "special"][step % 2].into()
        }),
        appearance("display/vivid-status", |p, _| {
            p.vivid_status = !p.vivid_status
        }),
        appearance("color/hue-step", |p, step| p.hue = 200 + step as u16),
        appearance("color/saturation-step", |p, step| {
            p.saturation = 20 + step as u8
        }),
        appearance("color/lightness-step", |p, step| {
            p.lightness = 8 + step as u8
        }),
        appearance("color/accent", |p, step| {
            p.accent = minicode_theme::ACCENT_PRESETS[2 + step % 3]
                .color
                .map(|color| format!("#{:02x}{:02x}{:02x}", color.r, color.g, color.b))
        }),
        appearance("translucency/sidebar-opacity-step", |p, step| {
            p.sidebar_opacity = 0.6 + step as f32 / 100.
        }),
        appearance("translucency/blur-step", |p, step| p.blur = 20 + step as u8),
        appearance("translucency/main-pane-glass", |p, _| {
            p.body_glass = !p.body_glass
        }),
        appearance("layout/sessions-in", |p, step| {
            p.sessions_in = ["explorer", "rail"][step % 2].into()
        }),
        appearance("layout/interface-scale", |p, step| {
            p.ui_scale = [1.1, 1.0][step % 2]
        }),
        appearance("layout/show-excluded-files", |p, _| {
            p.show_excluded_files = !p.show_excluded_files
        }),
        local_flag(
            "layout/diff-view",
            local::DIFF_VIEWER,
            ["unified", "editor"],
        ),
        appearance("chat-background/effect", |p, step| {
            p.background_effect = ["dither", "none"][step % 2].into()
        }),
        appearance("chat-background/scope", |p, step| {
            p.background_scope = ["empty", "all"][step % 2].into()
        }),
        appearance("chat-background/strength-step", |p, step| {
            p.session_opacity = 0.3 + step as f32 / 100.
        }),
        appearance("chat/transcript-layout", |p, step| {
            p.transcript_layout = ["full", "chat"][step % 2].into()
        }),
        appearance("chat/anchor-prompts", |p, _| {
            p.transcript_anchor = !p.transcript_anchor
        }),
        appearance("chat/changes-card", |p, _| {
            p.show_changes_card = !p.show_changes_card
        }),
        local_flag(
            "chat/follow-up",
            crate::device::FOLLOW_UP,
            ["queue", "steer"],
        ),
        local_flag(
            "chat/undo-send",
            crate::device::UNDO_SEND,
            ["false", "true"],
        ),
        local_flag("general/notes", local::NOTES, ["0", "1"]),
        local_flag("general/sounds", local::SOUNDS, ["0", "1"]),
        local_flag("general/quick-composer", local::QUICK_COMPOSER, ["0", "1"]),
    ]
}

#[test]
#[ignore = "optimized off-screen settings-change measurement; run explicitly with --release --ignored --nocapture"]
fn settings_changes_in_a_long_used_app() {
    let mut world = world(LONG_USED_TABS);
    let ms = |duration: Duration| duration.as_secs_f64() * 1000.;
    let mut all = controls();
    all.push(redraw("redraw/settings-window", true));
    all.push(redraw("redraw/work-window", false));
    let only = std::env::var("SETTINGS_PERF_CONTROL").ok();
    let repeats = std::env::var("SETTINGS_PERF_REPEATS")
        .map(|value| value.parse().expect("SETTINGS_PERF_REPEATS is a count"))
        .unwrap_or(REPEATS);
    for (label, control) in all
        .into_iter()
        .filter(|(label, _)| only.as_deref().is_none_or(|only| *label == only))
    {
        let mut costs = Vec::new();
        for step in 0..repeats {
            costs.push(measure(&mut world, |world| control(world, step)));
        }
        let worst = costs
            .iter()
            .max_by_key(|cost| cost.total())
            .expect("measured repeats");
        let mut totals = costs
            .iter()
            .map(|cost| ms(cost.total()))
            .collect::<Vec<_>>();
        totals.sort_by(f64::total_cmp);
        eprintln!(
            "{}",
            json!({
                "surface": "minicode-settings-change",
                "control": label,
                "repeats": repeats,
                "median_ms": totals[totals.len() / 2],
                "max_ms": totals[totals.len() - 1],
                "worst": {
                    "change_ms": ms(worst.change),
                    "parked_ms": ms(worst.parked),
                    "draw_ms": ms(worst.draw),
                    "window_draw_ms": ms(worst.draw_time),
                    "frames": worst.frames,
                    "refresh_frames": worst.refresh_frames,
                    "views_rendered": worst.views_rendered,
                    "views_reused": worst.views_reused,
                    "rendered": worst.rendered.iter().take(12).map(|(name, count)| json!([name, count])).collect::<Vec<_>>(),
                    "counters": worst.counters.iter().take(12).map(|(name, count)| json!([name, count])).collect::<Vec<_>>(),
                },
            })
        );
    }
}

#[test]
fn a_settings_change_does_not_refresh_every_window_or_reapply_the_glass() {
    let mut world = world(GUARD_TABS);
    let glass = |world: &mut World| {
        world
            .capture
            .app()
            .update(|cx| crate::glass::window_glass(cx))
    };
    for (label, control) in controls() {
        let before = glass(&mut world);
        let cost = measure(&mut world, |world| control(world, 0));
        let changed = glass(&mut world) != before;
        if label.starts_with("translucency/") && label.ends_with("-step") {
            assert!(changed, "{label} left the window glass as it was");
        }
        if !RELAYS_OUT_EVERY_WINDOW.contains(&label) {
            assert_eq!(
                cost.refresh_frames, 0,
                "{label} refreshed whole windows, dropping every cached view: {:?}",
                cost.rendered
            );
        }
        assert_eq!(
            cost.counter("window glass applied"),
            if changed { 2 } else { 0 },
            "{label} re-applied the window glass {} times; the glass changed: {changed}",
            cost.counter("window glass applied")
        );
    }
}
