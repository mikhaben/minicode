use super::*;
use crate::session_view::feed_perf_tests::stress;
use crate::session_view::scroll_perf_tests::bench;
use crate::sessions::Feed;
use gpui::AnyWindowHandle;
use minicode_app_client::rules::models::ModelCatalogState;
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::sessions::{
    HostModelCatalog, HostSession, SessionsListEvent,
};
use minicode_connection::model_catalogs::ModelCatalogs;
use serde_json::json;
use std::time::{Duration, Instant};

const PROJECTS: usize = 54;
const LIVE_SUMMARIES: usize = 676;
const CATALOG: [(&str, usize); 5] = [
    ("claude", 13),
    ("codex", 9),
    ("opencode", 747),
    ("pi", 46),
    ("antigravity", 8),
];
const OPEN_TURNS: usize = 40;
const OPEN_ID: &str = "scroll";
const DISPLAY_FRAME: Duration = Duration::from_micros(8_333);
const DISPLAY_FRAMES_PER_SECOND: u32 = 120;
const WARM_UP_FRAMES: u32 = (minicode_ui::scrollbar::GONE_AFTER.as_millis() as u32 + 1000)
    * DISPLAY_FRAMES_PER_SECOND
    / 1000;
const LIST_EVENT_EVERY: u32 = DISPLAY_FRAMES_PER_SECOND / 2;
const OPEN_DELTA_EVERY: u32 = DISPLAY_FRAMES_PER_SECOND / 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Case {
    AllIdle,
    AllIdleWithoutHiddenTabOrb,
    Working1,
    Working6,
    Working6ListEvents,
    Working6OpenStreaming,
}

impl Case {
    pub(super) const ALL: [Case; 6] = [
        Case::AllIdle,
        Case::AllIdleWithoutHiddenTabOrb,
        Case::Working1,
        Case::Working6,
        Case::Working6ListEvents,
        Case::Working6OpenStreaming,
    ];

    fn name(self) -> &'static str {
        match self {
            Case::AllIdle => "all-idle",
            Case::AllIdleWithoutHiddenTabOrb => "all-idle-without-hidden-tab-orb",
            Case::Working1 => "1-working",
            Case::Working6 => "6-working",
            Case::Working6ListEvents => "6-working-list-events-2-per-s",
            Case::Working6OpenStreaming => "6-working-open-streaming-10-per-s",
        }
    }

    fn working(self) -> usize {
        match self {
            Case::AllIdle | Case::AllIdleWithoutHiddenTabOrb => 0,
            Case::Working1 => 1,
            Case::Working6 | Case::Working6ListEvents | Case::Working6OpenStreaming => 6,
        }
    }

    fn open_working(self) -> bool {
        self == Case::Working6OpenStreaming
    }

    fn selected() -> Vec<Case> {
        match std::env::var("OWNER_SCALE_CASE") {
            Ok(name) => vec![
                *Case::ALL
                    .iter()
                    .find(|case| case.name() == name)
                    .unwrap_or_else(|| panic!("OWNER_SCALE_CASE {name} names no case")),
            ],
            Err(_) => Case::ALL.to_vec(),
        }
    }
}

pub(super) struct World {
    pub(super) capture: minicode_launch::headless::Capture,
    pub(super) window: AnyWindowHandle,
    workspace: gpui::WindowHandle<Workspace>,
    open: gpui::Entity<crate::session_view::SessionView>,
    host: HostSession,
    working: usize,
    _runtime: tokio::runtime::Runtime,
    _data: tempfile::TempDir,
}

impl Drop for World {
    fn drop(&mut self) {
        title_tabs::probe::HIDDEN_IDLE_ORB_LEFT_OUT.set(false);
    }
}

fn project_id(project: usize) -> String {
    format!("p{project}")
}

fn project_cwd(project: usize) -> String {
    format!("/synthetic/owner/project-{project}")
}

fn summary(index: usize, working: bool, revision: u64) -> serde_json::Value {
    let project = index % PROJECTS;
    let id = if index == 0 {
        OPEN_ID.to_owned()
    } else {
        format!("s{index}")
    };
    let mut row = json!({
        "id": id,
        "projectId": project_id(project),
        "revision": revision,
        "status": if working { "running" } else { "idle" },
        "createdAt": 1_700_000_000_000_i64 + index as i64 * 1000,
        "updatedAt": 1_700_000_500_000_i64 + index as i64 * 1000 + revision as i64,
        "title": format!("Synthetic owner-scale session {index} about a realistic task title"),
        "harness": CATALOG[index % CATALOG.len()].0,
        "cwd": project_cwd(project),
        "model": "claude:opus",
        "modelSettings": {"effort": "high", "fast": "false"},
        "runtimeMode": "supervised",
        "providerSessionId": format!("provider-{index:08}-synthetic"),
        "context": {"used": 48_000 + index as u64, "window": 200_000},
        "latestTurn": {"runId": format!("r{index}-{revision}"), "state": if working { "running" } else { "settled" },
            "dispatchedAt": 1_700_000_400_000_i64, "acceptedAt": 1_700_000_400_100_i64},
        "seenAt": 1_800_000_000_000_i64,
        "branch": format!("feature/synthetic-{index}"),
        "attributes": {"minicode": {"origin": "desktop", "pinnedOrder": index as i64, "reviewed": index.is_multiple_of(2)}},
    });
    if index > PROJECTS && index.is_multiple_of(4) {
        row["parentSessionId"] = json!(format!("s{}", index - PROJECTS));
    }
    row
}

fn working_index(index: usize, working: usize) -> bool {
    (1..=working).contains(&index)
}

fn catalog() -> HostModelCatalog {
    let models: serde_json::Map<String, serde_json::Value> = CATALOG
        .iter()
        .map(|(harness, count)| {
            let models = (0..*count)
                .map(|index| {
                    json!({"id": format!("{harness}:model-{index}"), "harness": harness,
                        "name": format!("Synthetic {harness} model {index}"),
                        "provider": {"id": format!("provider-{}", index % 30), "name": format!("Provider {}", index % 30)},
                        "contextWindow": 200_000,
                        "settings": [
                            {"id": "effort", "label": "Effort", "kind": "select", "value": "high", "options": [
                                {"value": "low", "label": "Low"}, {"value": "medium", "label": "Medium"},
                                {"value": "high", "label": "High"}]},
                            {"id": "fast", "label": "Fast mode", "kind": "select", "value": "false", "options": [
                                {"value": "false", "label": "Off"}, {"value": "true", "label": "On"}]}
                        ]})
                })
                .collect::<Vec<_>>();
            ((*harness).to_owned(), json!(models))
        })
        .collect();
    serde_json::from_value(json!({"models": models, "errors": {}})).expect("a synthetic catalog")
}

fn open_host(working: bool) -> HostSession {
    let mut host =
        serde_json::to_value(bench::session(open_turns(), "minicode")).expect("open session json");
    host["projectId"] = json!(project_id(0));
    host["session"]["cwd"] = json!(project_cwd(0));
    if working {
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
    }
    serde_json::from_value(host).expect("synthetic open session")
}

pub(super) fn owner_scale_workspace(case: Case) -> World {
    let working = case.working();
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
            cx.new(|cx| {
                let workspace = Workspace::new(None, settings, None, None, false, cx);
                workspace.time_cached_parts_unchecked();
                workspace
            })
        })
        .expect("off-screen owner-scale Workspace");
    bench::settle(&mut capture, window.into());
    let mut rows: Vec<Vec<serde_json::Value>> = vec![Vec::new(); PROJECTS];
    for index in 0..LIVE_SUMMARIES {
        let working = working_index(index, working) || (index == 0 && case.open_working());
        rows[index % PROJECTS].push(summary(index, working, 1));
    }
    let catalog_machine = machine.clone();
    let view = window
        .update(capture.app(), |workspace, window, cx| {
            workspace.machine = Some(machine);
            workspace.environment_id = Some("synthetic".into());
            workspace.shown_connection = ConnectionState::Connected;
            workspace.restore = Restore::Applied;
            workspace.sessions = crate::sessions::SessionList::new(
                (0..PROJECTS)
                    .map(|project| crate::sessions::ProjectRef {
                        id: project_id(project),
                        cwd: project_cwd(project),
                        listed: true,
                        look: Default::default(),
                    })
                    .collect(),
            );
            for (project, rows) in rows.into_iter().enumerate() {
                workspace
                    .sessions
                    .apply_snapshot(
                        &project_id(project),
                        serde_json::from_value(json!(rows)).expect("owner-scale rows"),
                    )
                    .expect("owner-scale project");
            }
            workspace.refresh_rail(cx);
            let summary = workspace
                .sessions
                .rows()
                .find(|row| row.id == OPEN_ID)
                .expect("open session listed")
                .clone();
            workspace.open(&summary, window, cx);
            let view = workspace.open.clone().expect("open session mounted");
            cx.notify();
            view
        })
        .expect("mount owner-scale Workspace");
    let host = open_host(case.open_working());
    let seeded = host.clone();
    capture.app().update(|cx| {
        let state = CATALOG
            .iter()
            .fold(ModelCatalogState::default(), |state, (harness, _)| {
                state
                    .read(HarnessId::new(harness), &catalog())
                    .expect("a read catalog")
            });
        ModelCatalogs::shared(cx).update(cx, |catalogs, cx| {
            catalogs.set_state(
                &catalog_machine.machines,
                &catalog_machine.id,
                Some(&project_id(0)),
                state,
                cx,
            )
        });
        view.update(cx, |view, cx| {
            crate::session_view::feed_perf_tests::seed(view, seeded, cx);
            cx.notify();
        })
    });
    title_tabs::probe::HIDDEN_IDLE_ORB_LEFT_OUT.set(case == Case::AllIdleWithoutHiddenTabOrb);
    bench::settle(&mut capture, window.into());
    for _ in 0..WARM_UP_FRAMES {
        capture.app().advance_clock(DISPLAY_FRAME);
        capture.app().run_until_parked();
        capture
            .app()
            .update_window(window.into(), |_, window, cx| {
                window.simulate_next_frame(cx)
            })
            .expect("headless window");
    }
    World {
        capture,
        window: window.into(),
        workspace: window,
        open: view,
        host,
        working,
        _runtime: runtime,
        _data: data,
    }
}

pub(super) struct Interval {
    pub(super) clock: Duration,
    pub(super) wall: Duration,
    pub(super) stats: gpui::frame_stats::FrameStats,
    pub(super) clock_running: bool,
}

impl Interval {
    pub(super) fn counter(&self, name: &str) -> u32 {
        self.stats
            .counters
            .iter()
            .find(|(counter, _)| *counter == name)
            .map_or(0, |(_, count)| *count)
    }

    pub(super) fn rendered(&self, name: &str) -> u32 {
        self.stats
            .rendered
            .iter()
            .find(|(view, _)| *view == name)
            .map_or(0, |(_, count)| *count)
    }
}

pub(super) fn measure(world: &mut World, case: Case, seconds: u32) -> Interval {
    let mut header = world.host.clone();
    header.session.blocks.clear();
    let mut expected = stress::model_texts(&world.host);
    let tail = format!("a{}", open_turns() - 1);
    let mut list_revision = 1;
    let clock_running = world
        .capture
        .app()
        .update(|cx| minicode_ui::motion::running(cx));
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    let started = Instant::now();
    let steps = seconds * DISPLAY_FRAMES_PER_SECOND;
    for step in 1..=steps {
        if case == Case::Working6ListEvents && step % LIST_EVENT_EVERY == 0 {
            list_revision += 1;
            let index = 1 + (step / LIST_EVENT_EVERY) as usize % world.working;
            let row = serde_json::from_value(summary(index, true, list_revision))
                .expect("an upserted row");
            world
                .workspace
                .update(world.capture.app(), |workspace, _, cx| {
                    workspace.apply(
                        Feed::Sessions {
                            project_id: project_id(index % PROJECTS),
                            step: Ok(Step::Event {
                                data: SessionsListEvent::Upsert {
                                    session: Box::new(row),
                                },
                                cursor: format!("owner-scale-{list_revision}"),
                            }),
                        },
                        cx,
                    )
                })
                .expect("apply a session-list event");
        }
        if case == Case::Working6OpenStreaming && step % OPEN_DELTA_EVERY == 0 {
            let sync = stress::delta(
                &mut header,
                &mut expected,
                &tail,
                " The agent keeps writing.",
            );
            let open = world.open.clone();
            world.capture.app().update(|cx| {
                open.update(cx, |view, cx| {
                    crate::session_view::feed_perf_tests::apply(
                        view,
                        vec![stress::Mutation::Sync(Box::new(sync))],
                        cx,
                    )
                })
            });
        }
        world.capture.app().advance_clock(DISPLAY_FRAME);
        world.capture.app().run_until_parked();
        world
            .capture
            .app()
            .update_window(world.window, |_, window, cx| window.simulate_next_frame(cx))
            .expect("headless window");
    }
    let wall = started.elapsed();
    Interval {
        clock: DISPLAY_FRAME * steps,
        wall,
        stats: gpui::frame_stats::take(),
        clock_running,
    }
}

fn report(case: Case, interval: &Interval) -> serde_json::Value {
    let seconds = interval.clock.as_secs_f64();
    let stats = &interval.stats;
    let frames = stats.frames.max(1) as f64;
    let per_second = |count: u32| count as f64 / seconds;
    json!({
        "surface": "minicode-owner-scale",
        "case": case.name(),
        "summaries": LIVE_SUMMARIES,
        "projects": PROJECTS,
        "open_turns": open_turns(),
        "catalog_models": CATALOG.iter().map(|(_, count)| count).sum::<usize>(),
        "clock_s": seconds,
        "clock_running_at_start": interval.clock_running,
        "frames": stats.frames,
        "frames_per_s": per_second(stats.frames),
        "layout_frames": stats.layout_frames,
        "paint_frames": stats.paint_frames,
        "refresh_frames": stats.refresh_frames,
        "views_rendered_per_frame": stats.views_rendered as f64 / frames,
        "views_reused_per_frame": stats.views_reused as f64 / frames,
        "workspace_renders_per_s": per_second(interval.rendered("workspace::Workspace")),
        "summaries_compared_per_workspace_render": interval.counter("agent memo summaries compared") as f64
            / interval.rendered("workspace::Workspace").max(1) as f64,
        "catalog_models_copied_per_session_view_render": interval.counter("catalog models copied") as f64
            / interval.rendered("session_view::SessionView").max(1) as f64,
        "draw_ms_per_frame": stats.draw_time.as_secs_f64() * 1000. / frames,
        "draw_ms_per_s": stats.draw_time.as_secs_f64() * 1000. / seconds,
        "max_draw_ms": stats.max_draw.as_secs_f64() * 1000.,
        "main_thread_wall_ms_per_s": interval.wall.as_secs_f64() * 1000. / seconds,
        "origins": stats.origins.iter().map(|(name, count)| json!([name, count])).collect::<Vec<_>>(),
        "rendered": stats.rendered.iter().map(|(name, count)| json!([name, count])).collect::<Vec<_>>(),
        "counters": stats.counters.iter().map(|(name, count)| json!([name, count])).collect::<Vec<_>>(),
        "counters_per_s": stats.counters.iter().map(|(name, count)| json!([name, per_second(*count)])).collect::<Vec<_>>(),
    })
}

fn open_turns() -> usize {
    std::env::var("OWNER_SCALE_OPEN_TURNS")
        .map(|value| value.parse().expect("OWNER_SCALE_OPEN_TURNS is a count"))
        .unwrap_or(OPEN_TURNS)
}

fn seconds() -> u32 {
    std::env::var("OWNER_SCALE_SECONDS")
        .map(|value| value.parse().expect("OWNER_SCALE_SECONDS is whole seconds"))
        .unwrap_or(3)
}

#[test]
#[ignore = "optimized off-screen owner-scale frame measurement; run explicitly with --release --ignored --nocapture --test-threads=1"]
fn owner_scale_frames() {
    for case in Case::selected() {
        let mut world = owner_scale_workspace(case);
        let interval = measure(&mut world, case, seconds());
        eprintln!("{}", report(case, &interval));
    }
}
