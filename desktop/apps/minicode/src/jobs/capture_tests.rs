use std::cell::RefCell;
use std::io::Cursor;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AppContext, Context, Entity, IntoElement, Render, Window, div, prelude::*, px};
use image::{ImageFormat, Rgba, RgbaImage};
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::AppId;
use minicode_connection::minicode_protocol::common::HarnessId;
use minicode_connection::minicode_protocol::jobs::{
    DeviceLeaseInfo, Job, JobBatteryState, JobFileEntry, JobOutcome, JobRole, JobStatus, JobStopBy,
    JobsActiveState, RemoteMachineJobsStatus,
};
use minicode_connection::minicode_protocol::remote::{
    Machine as RemoteMachine, MachineConnection, SshTarget,
};
use minicode_connection::minicode_protocol::remote_agents::{
    RemoteAgentLink, RemoteAgentStatusResult, RemoteChildState,
};
use minicode_launch::{Action, headless::Capture};
use minicode_ui::locator::Find;

use super::JobsView;
use crate::machine::Machine;
use crate::settings::machines::MachinesPage;

struct CaptureFrame<V> {
    page: Entity<V>,
    scrolled: Option<f32>,
}

impl<V: Render> Render for CaptureFrame<V> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = minicode_ui::theme(cx);
        let Some(scrolled) = self.scrolled else {
            return div()
                .size_full()
                .bg(theme.bg)
                .text_color(theme.text)
                .child(self.page.clone())
                .into_any_element();
        };
        div()
            .size_full()
            .bg(theme.bg)
            .text_color(theme.text)
            .px(px(48.))
            .py(px(32.))
            .child(
                div()
                    .mt(px(-scrolled))
                    .max_w(px(860.))
                    .child(self.page.clone()),
            )
            .into_any_element()
    }
}

type Opened<V> = (
    Capture,
    Entity<V>,
    tempfile::TempDir,
    crate::support::MockServer,
    tokio::runtime::Runtime,
);

fn open_capture<V: Render + 'static>(
    scrolled: Option<f32>,
    build: impl FnOnce(Machine, &mut Context<V>) -> V + 'static,
) -> Opened<V> {
    let server = crate::support::serve("demo");
    let root = tempfile::tempdir().expect("synthetic capture settings");
    let runtime = minicode_connection::runtime().expect("capture mock runtime");
    let mut capture = Capture::new(minicode_ui::IconAssets);
    capture.app().update(|cx| {
        minicode_ui::screenshot::enter_capture_mode(cx);
        crate::settings::runtime::init(root.path(), cx);
    });
    let staged = Rc::new(RefCell::new(None));
    let slot = staged.clone();
    let handle = runtime.handle().clone();
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
        let machines = cx.new(|_| Machines::new(handle, crate::app::client_options()));
        let machine = Machine::local(machines, source, cx);
        let page = cx.new(|cx| build(machine, cx));
        *slot.borrow_mut() = Some(page.clone());
        CaptureFrame { page, scrolled }
    });
    let page = staged.borrow().clone().expect("capture page entity");
    (capture, page, root, server, runtime)
}

fn out_dir() -> PathBuf {
    let dir = PathBuf::from(
        std::env::var("JOBS_CAPTURE_OUT").expect("JOBS_CAPTURE_OUT output directory"),
    );
    std::fs::create_dir_all(&dir).expect("create jobs capture output directory");
    dir
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn synthetic_simulator_png_base64() -> String {
    let (w, h) = (180_u32, 360_u32);
    let mut img = RgbaImage::new(w, h);
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        let bg = if y < 34 {
            Rgba([28, 32, 44, 255])
        } else if (50..136).contains(&y) && (14..(w - 14)).contains(&x) {
            Rgba([48, 126, 232, 255])
        } else if ((152..214).contains(&y) || (230..292).contains(&y))
            && (14..(w - 14)).contains(&x)
        {
            Rgba([42, 48, 64, 255])
        } else {
            Rgba([20, 23, 31, 255])
        };
        *pixel = bg;
    }
    let mut bytes = Vec::new();
    img.write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
        .expect("encode synthetic simulator png");
    encode_base64(&bytes)
}

fn make_job(
    id: &str,
    title: &str,
    status: JobStatus,
    role: JobRole,
    machine_id: Option<&str>,
    machine_name: Option<&str>,
) -> Job {
    Job {
        id: id.to_owned(),
        seq: 1,
        role,
        app: AppId::MINICODE,
        machine_id: machine_id.map(str::to_owned),
        machine_name: machine_name.map(str::to_owned),
        origin_env: None,
        session_id: Some("sess-demo-1".to_owned()),
        project_id: Some("proj-demo".to_owned()),
        cwd: "/tmp/demo-repo".to_owned(),
        rel_dir: None,
        title: title.to_owned(),
        locks: vec![],
        timeout_ms: Some(900_000),
        max_wait_ms: None,
        commit_sha: Some("abcdef1234567890".to_owned()),
        status,
        queue_position: None,
        outcome: None,
        owner: None,
        process: None,
        detached: false,
        stop_requested: None,
        log_bytes: 0,
        files_count: 0,
        files: vec![],
        created_at: 1_760_000_000_000,
        queued_at: Some(1_760_000_000_000),
        started_at: Some(1_760_000_001_000),
        ended_at: None,
        updated_at: 1_760_000_002_000,
    }
}

fn make_remote_machine(
    id: &str,
    env_id: &str,
    name: &str,
    connection: MachineConnection,
) -> RemoteMachine {
    RemoteMachine {
        id: id.to_owned(),
        name: name.to_owned(),
        ssh: SshTarget {
            target: format!("demo@{id}.example.test"),
            port: None,
        },
        environment_id: env_id.to_owned(),
        target: "darwin-arm64".to_owned(),
        created_at: 1_750_000_000_000,
        connection,
        build: Some("0.2.0-dev".to_owned()),
        protocol: Some(1),
        version: Some("0.2.0-dev".to_owned()),
        stamp: None,
        problem: None,
        history: vec![],
    }
}

fn make_remote_agent(
    id: &str,
    title: &str,
    machine_name: &str,
    state: RemoteChildState,
    kept: bool,
    offline: bool,
) -> RemoteAgentLink {
    RemoteAgentLink {
        child_id: id.to_owned(),
        app: AppId::MINICODE,
        parent_session_id: "sess-demo-1".to_owned(),
        origin_env: "env-local".to_owned(),
        remote_env: "env-build".to_owned(),
        machine_name: machine_name.to_owned(),
        remote_session_id: Some(format!("remote-{id}")),
        title: title.to_owned(),
        harness: HarnessId::new("claude"),
        model: "claude-sonnet".to_owned(),
        start_commit: "abcdef123456".to_owned(),
        dirty_start: false,
        last_observed_turn: Some("turn-2".to_owned()),
        last_returned_commit: None,
        return_branch: None,
        state,
        offline,
        kept_on_remote: kept,
        last_error: None,
        last_seen_at: Some(1_760_000_000_000),
        created_at: 1_760_000_000_000,
        updated_at: 1_760_000_002_000,
    }
}

pub(crate) fn populated_state() -> JobsActiveState {
    let mut running_remote = make_job(
        "job-run-remote",
        "cargo nextest run -p minicode-host",
        JobStatus::Running,
        JobRole::Origin,
        Some("env-build"),
        Some("Build Mac"),
    );
    running_remote.locks = vec!["cargo-host".to_owned()];

    let mut stopping_local = make_job(
        "job-stop-local",
        "pnpm check",
        JobStatus::Running,
        JobRole::Local,
        None,
        None,
    );
    stopping_local.stop_requested = Some(JobStopBy::User);

    let mut waiting_local = make_job(
        "job-wait-local",
        "xcodebuild test -scheme App",
        JobStatus::Queued,
        JobRole::Local,
        None,
        None,
    );
    waiting_local.queue_position = Some(1);
    waiting_local.started_at = None;

    let mut passed_remote = make_job(
        "job-pass-remote",
        "ios simulator smoke check",
        JobStatus::Ended,
        JobRole::Origin,
        Some("env-build"),
        Some("Build Mac"),
    );
    passed_remote.outcome = Some(JobOutcome::Exited { code: 0 });
    passed_remote.ended_at = Some(passed_remote.updated_at);
    passed_remote.files_count = 2;

    let mut failed_remote = make_job(
        "job-fail-remote",
        "eslint and typecheck",
        JobStatus::Ended,
        JobRole::Origin,
        Some("env-build"),
        Some("Build Mac"),
    );
    failed_remote.outcome = Some(JobOutcome::Exited { code: 2 });
    failed_remote.ended_at = Some(failed_remote.updated_at);

    JobsActiveState {
        slots: 2,
        slots_configured: Some(2),
        paused: false,
        running: vec![running_remote, stopping_local],
        queued: vec![waiting_local],
        recent: vec![passed_remote, failed_remote],
        other_apps_running: 0,
        other_apps_queued: 0,
        battery_blocked: None,
        battery_start_floor: Some(30),
        battery_stop_floor: Some(15),
        battery: JobBatteryState::None,
        slot_blocked_reason: None,
        update_reserved: false,
        accept_remote: false,
        accept_simulators: false,
        remote_machines: vec![
            RemoteMachineJobsStatus {
                environment_id: "env-build".to_owned(),
                name: "Build Mac".to_owned(),
                online: true,
                slots: Some(4),
                running: 1,
                queued: 1,
                paused: false,
                accept_remote: true,
                battery: JobBatteryState::None,
                last_contact_at: Some(1_760_000_002_000),
            },
            RemoteMachineJobsStatus {
                environment_id: "env-studio".to_owned(),
                name: "Studio Mac".to_owned(),
                online: false,
                slots: None,
                running: 0,
                queued: 0,
                paused: false,
                accept_remote: true,
                battery: JobBatteryState::Unknown,
                last_contact_at: Some(1_759_996_400_000),
            },
        ],
    }
}

#[test]
#[ignore = "off-screen Metal captures with a synthetic mock host; JOBS_CAPTURE_OUT names the output directory"]
fn capture_jobs_active_and_finished() {
    let out = out_dir();
    let (mut capture, view, _root, _server, _runtime) = open_capture(None, JobsView::new);
    capture
        .until("jobs feeds settle", |app| {
            app.update(|cx| {
                let v = view.read(cx);
                v.active.is_some()
                    && v.remote_agents_snapshot_seen()
                    && v.device_preview.initial_poll_done()
            })
        })
        .expect("jobs feeds settle");

    let shot_b64 = synthetic_simulator_png_base64();
    let lease = DeviceLeaseInfo {
        handle: "dev-sim-1".to_owned(),
        udid: "SIM-UDID-16PRO".to_owned(),
        name: "iPhone 16 Pro".to_owned(),
        runtime: "com.apple.CoreSimulator.SimRuntime.iOS-18-2".to_owned(),
        machine_id: Some("env-build".to_owned()),
        machine_name: Some("Build Mac".to_owned()),
        session_id: "sess-demo-1".to_owned(),
        booted_by_us: true,
        opened_at: 1_760_000_000_000,
        last_activity_at: 1_760_000_002_000,
    };
    let remote_machines = vec![
        make_remote_machine(
            "build-mac",
            "env-build",
            "Build Mac",
            MachineConnection::Connected,
        ),
        make_remote_machine(
            "studio-mac",
            "env-studio",
            "Studio Mac",
            MachineConnection::Offline,
        ),
    ];
    let children = vec![
        make_remote_agent(
            "child-kept",
            "Refactor scheduler",
            "Build Mac",
            RemoteChildState::Archived,
            true,
            false,
        ),
        make_remote_agent(
            "child-working",
            "Verify device lifecycle",
            "Build Mac",
            RemoteChildState::Running,
            false,
            false,
        ),
        make_remote_agent(
            "child-discard",
            "Clean stale checkout",
            "Studio Mac",
            RemoteChildState::Archiving,
            true,
            true,
        ),
    ];
    let sample_log = concat!(
        "   Compiling minicode-jobs v0.2.0 (/tmp/demo-repo/backend/crates/features/jobs)\n",
        "   Compiling minicode-host v0.2.0 (/tmp/demo-repo/backend/server)\n",
        "    Finished `test` profile [unoptimized + debuginfo] target(s) in 14.22s\n",
        "────────────\n",
        " Nextest run ID 8b7c42d1-09fe-43d0-a7d3-1029384756ab with nextest profile: default\n",
        "    Starting 24 tests across 2 binaries\n",
        "        PASS [   0.412s] minicode-jobs::scheduler queue_respects_slot_limit\n",
        "        PASS [   0.684s] minicode-jobs::devices vanished_simulator_drops_record\n",
        "        PASS [   1.103s] minicode-host::it two_daemon::remote_job_streams_logs\n",
    );

    capture.app().update(|cx| {
        view.update(cx, |view, cx| {
            view.machines = remote_machines;
            view.apply_active_state(populated_state(), cx);
            view.set_test_remote_agents(children);
            view.device_preview
                .set_test_device(lease, Some(&shot_b64), cx);
            view.select_job("job-run-remote".to_owned(), cx);
            view.log_buffer.append_chunk(0, 0, sample_log.as_bytes());
            let rows = view.log_buffer.rows();
            view.log_feed.sync(rows);
            cx.notify();
        });
    });
    capture.settle("jobs-active-device");
    capture.save_png(&out.join("jobs-active-device.png"));

    let finished_log = concat!(
        "Booting iPhone 16 Pro (iOS 18.2)...\n",
        "Installing build/Debug-iphonesimulator/App.app\n",
        "Running 12 UI smoke checks...\n",
        "All 12 checks passed in 9.4s\n",
        "Collected 2 artifacts to local job files directory.\n",
    );
    capture.app().update(|cx| {
        view.update(cx, |view, cx| {
            let mut state = populated_state();
            let mut stopped = make_job(
                "job-stopped",
                "old painter and engine checks",
                JobStatus::Ended,
                JobRole::Local,
                None,
                None,
            );
            stopped.outcome = Some(JobOutcome::Stopped {
                by: JobStopBy::User,
            });
            stopped.ended_at = Some(stopped.updated_at);
            state.recent.push(stopped);
            view.apply_active_state(state, cx);
            view.select_job("job-pass-remote".to_owned(), cx);
            view.log_buffer.append_chunk(0, 0, finished_log.as_bytes());
            let rows = view.log_buffer.rows();
            view.log_feed.sync(rows);
            view.selected_files_dir = Some("/tmp/demo-files/job-pass-remote".to_owned());
            view.selected_files = vec![
                JobFileEntry {
                    path: "reports/junit.xml".to_owned(),
                    size: 14_280,
                    sha256: "0000000000000000000000000000000000000000000000000000000000000001"
                        .to_owned(),
                },
                JobFileEntry {
                    path: "screenshots/home.png".to_owned(),
                    size: 84_210,
                    sha256: "0000000000000000000000000000000000000000000000000000000000000002"
                        .to_owned(),
                },
            ];
            view.selected_warnings =
                vec!["Skipped 1 oversized video file (> 50 MiB limit).".to_owned()];
            cx.notify();
        });
    });
    capture.settle("jobs-finished-files");
    capture.save_png(&out.join("jobs-finished-files.png"));

    capture.app().update(|cx| {
        view.update(cx, |view, cx| {
            let now = jiff::Timestamp::now().as_millisecond();
            let mut state = populated_state();
            let mut working = make_job(
                "job-build",
                "Build Playground parts",
                JobStatus::Running,
                JobRole::Local,
                None,
                None,
            );
            working.queued_at = Some(now - 156_000);
            working.started_at = Some(now - 138_000);
            working.updated_at = now;
            working.locks = vec!["playground-gate".into()];
            state.running.push(working);
            for position in 2..=14 {
                let mut job = make_job(
                    &format!("job-wait-{position}"),
                    &format!("Run component checks for package {position}"),
                    JobStatus::Queued,
                    JobRole::Local,
                    None,
                    None,
                );
                job.queue_position = Some(position);
                job.queued_at = Some(now - 60_000);
                job.started_at = None;
                state.queued.push(job);
            }
            view.apply_active_state(state, cx);
            view.select_scope(crate::scope::MachineScope::One(None), cx);
            view.select_job("job-build".to_owned(), cx);
            view.log_buffer.append_chunk(0, 0, sample_log.as_bytes());
            view.log_feed.sync(view.log_buffer.rows());
            cx.notify();
        });
    });
    capture
        .replay(
            "find in local output",
            vec![Action::Type {
                text: "PASS".into(),
                into: Find::Id("jobs-output-search".into()),
            }],
        )
        .expect("type in the output search field");
    capture.app().update(|cx| {
        assert_eq!(view.read(cx).log_matches.len(), 3, "one hit per PASS line");
    });
    capture.settle("jobs-full-queue-local-output");
    capture.save_png(&out.join("jobs-full-queue-local-output.png"));
}

#[test]
#[ignore = "off-screen Metal captures with a synthetic mock host; JOBS_CAPTURE_OUT names the output directory"]
fn capture_jobs_empty() {
    let out = out_dir();
    let (mut capture, view, _root, _server, _runtime) = open_capture(None, JobsView::new);
    capture
        .until("empty jobs feeds settle", |app| {
            app.update(|cx| {
                let v = view.read(cx);
                v.active.is_some()
                    && v.remote_agents_snapshot_seen()
                    && v.device_preview.initial_poll_done()
            })
        })
        .expect("empty jobs feeds settle");
    capture.settle("jobs-empty");
    capture.save_png(&out.join("jobs-empty.png"));
}

#[test]
#[ignore = "off-screen Metal captures with a synthetic mock host; JOBS_CAPTURE_OUT names the output directory"]
fn capture_machines_jobs_settings() {
    let out = out_dir();
    let (mut capture, page, _root, _server, _runtime) = open_capture(Some(640.), MachinesPage::new);
    capture.app().update(|cx| {
        page.update(cx, |page, cx| {
            page.set_capture_jobs_state(
                populated_state(),
                RemoteAgentStatusResult {
                    accept_remote: true,
                    limit: 3,
                    active_count: 1,
                    active_children: vec![],
                    ready_harnesses: vec![HarnessId::new("claude"), HarnessId::new("codex")],
                },
                cx,
            );
        });
    });
    capture.settle("jobs-machines-settings");
    capture.save_png(&out.join("jobs-machines-settings.png"));
}
