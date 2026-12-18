use super::*;
use crate::session_view::scroll_perf_tests::bench;
use serde_json::json;

#[test]
#[ignore = "optimized off-screen streaming with stationary chrome"]
fn stress_stream_with_stationary_chrome() {
    use crate::session_view::feed_perf_tests::{self, stress};
    for count in bench::counts() {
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
            .expect("off-screen streaming Workspace");
        bench::settle(&mut capture, window.into());
        let fixture = stress::fixture(count, "minicode", stress::Case::Chrome);
        let mut summaries=(0..count).map(|index|json!({"id":format!("s{index}"),"projectId":"p","revision":1,"status":"idle","createdAt":1,"updatedAt":2,
            "title":format!("Session {index}"),"harness":"claude","cwd":"/synthetic/stress","model":"claude:opus","runtimeMode":"supervised"})).collect::<Vec<_>>();
        summaries.push(json!({"id":"stress","projectId":"p","revision":1,"status":"running","createdAt":1,"updatedAt":3,
            "title":"Feed stress","harness":"claude","cwd":"/synthetic/stress","model":"claude:opus","runtimeMode":"supervised"}));
        gpui::frame_stats::enable();
        gpui::frame_stats::take();
        let seed_started = std::time::Instant::now();
        let view = window
            .update(capture.app(), |workspace, window, cx| {
                workspace.machine = Some(machine);
                workspace.environment_id = Some("synthetic".into());
                workspace.shown_connection = ConnectionState::Connected;
                workspace.restore = Restore::Applied;
                workspace.sessions =
                    crate::sessions::SessionList::new(vec![crate::sessions::ProjectRef {
                        id: "p".into(),
                        cwd: "/synthetic/stress".into(),
                        listed: true,
                        look: Default::default(),
                    }]);
                workspace
                    .sessions
                    .apply_snapshot(
                        "p",
                        serde_json::from_value(json!(summaries)).expect("workspace stress rows"),
                    )
                    .expect("stress project");
                workspace.refresh_rail(cx);
                let summary = workspace
                    .sessions
                    .rows()
                    .find(|row| row.id == "stress")
                    .expect("stress session listed")
                    .clone();
                workspace.open(&summary, window, cx);
                let view = workspace.open.clone().expect("stress session mounted");
                cx.notify();
                view
            })
            .expect("mount streaming Workspace");
        bench::settle(&mut capture, window.into());
        let (list, row) = capture.app().update(|cx| {
            view.update(cx, |view, cx| {
                feed_perf_tests::seed(view, fixture.host.clone(), cx);
                let row = view
                    .transcript()
                    .row_of_block(&fixture.focus)
                    .expect("stress reply row");
                cx.notify();
                (view.transcript().feed().state().clone(), row)
            })
        });
        let seed_and_draw_ms = seed_started.elapsed().as_secs_f64() * 1000.;
        let changed = view.clone();
        stress::measure(
            &mut capture,
            window.into(),
            &list,
            stress::Run {
                surface: "minicode-workspace",
                case: stress::Case::Chrome,
                fixture,
                focus_row: row,
                image_rows: Default::default(),
                seed_and_draw_ms,
            },
            |updates, capture| {
                capture.app().update(|cx| {
                    changed.update(cx, |view, cx| feed_perf_tests::apply(view, updates, cx))
                })
            },
            |capture| {
                window
                    .update(capture.app(), |workspace, _, cx| {
                        assert!(
                            workspace.problems.is_empty(),
                            "synthetic workspace problems: {:?}",
                            workspace.problems
                        );
                        view.read_with(cx, |view, _| feed_perf_tests::facts(view))
                    })
                    .expect("error-free streaming workspace")
            },
        );
    }
}

#[test]
#[ignore = "optimized off-screen scroll measurement; run explicitly with --release --ignored --nocapture"]
fn scroll_session_rail() {
    for count in bench::counts() {
        let data = tempfile::tempdir().expect("isolated preferences");
        let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
        capture
            .app()
            .update(|cx| crate::settings::runtime::init(data.path(), cx));
        let settings = DeviceSettings::load(data.path());
        let window = capture
            .app()
            .open_window(bench::VIEWPORT, |_, cx| {
                cx.new(|cx| Workspace::new(None, settings, None, None, false, cx))
            })
            .expect("off-screen Workspace");
        bench::settle(&mut capture, window.into());
        let summaries = (0..count)
            .map(|i| {
                json!({"id":format!("s{i}"), "projectId":"p",
            "revision":1, "status":"idle", "createdAt":1, "updatedAt":2,
            "title":format!("Synthetic session {i}: inspect the module"), "harness":"claude",
            "cwd":"/synthetic/scroll", "model":"claude:opus", "runtimeMode":"supervised"})
            })
            .collect::<Vec<_>>();
        gpui::frame_stats::enable();
        gpui::frame_stats::take();
        let list = window
            .update(capture.app(), |workspace, _, cx| {
                workspace.environment_id = Some("synthetic".into());
                workspace.shown_connection = ConnectionState::Connected;
                workspace.sessions =
                    crate::sessions::SessionList::new(vec![crate::sessions::ProjectRef {
                        id: "p".into(),
                        cwd: "/synthetic/scroll".into(),
                        listed: true,
                        look: Default::default(),
                    }]);
                workspace
                    .sessions
                    .apply_snapshot(
                        "p",
                        serde_json::from_value(json!(summaries)).expect("session summaries"),
                    )
                    .expect("synthetic project exists");
                workspace.refresh_rail(cx);
                assert_eq!(
                    workspace
                        .rail_items
                        .iter()
                        .filter(|row| matches!(row.item, Item::Session(_)))
                        .count(),
                    count
                );
                cx.notify();
                workspace.rail.state().clone()
            })
            .expect("seed actual rail");
        bench::measure(&mut capture, window.into(), &list, "minicode-rail", count);
    }
}
