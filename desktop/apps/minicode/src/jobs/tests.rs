use gpui::VisualContext;
use minicode_connection::minicode_protocol::AppId;
use minicode_connection::minicode_protocol::common::HarnessId;
use minicode_connection::minicode_protocol::jobs::{
    Job, JobBatteryState, JobOutcome, JobRole, JobStatus, JobStopBy, JobStopResult,
    JobsActiveState, RemoteMachineJobsStatus,
};
use minicode_connection::minicode_protocol::remote_agents::{RemoteAgentLink, RemoteChildState};

use super::state::{
    JobDisplayState, LOG_LINE_MAX_BYTES, LOG_VIEW_MAX_BYTES, LogBuffer, StopRequests,
    can_discard_checkout, can_stop, classify_job, is_discarding_checkout, is_job_machine_offline,
    local_output_notice, queue_removed, remote_child_state_label,
};

fn sample_job(id: &str, status: JobStatus, role: JobRole) -> Job {
    Job {
        id: id.to_owned(),
        seq: 1,
        role,
        app: AppId::MINICODE,
        machine_id: (role == JobRole::Origin).then(|| "env-remote".to_owned()),
        machine_name: (role == JobRole::Origin).then(|| "Other Mac".to_owned()),
        origin_env: None,
        session_id: Some("sess-1".to_owned()),
        project_id: Some("proj-1".to_owned()),
        cwd: "/tmp/repo".to_owned(),
        rel_dir: None,
        title: format!("job {id}"),
        locks: vec![],
        timeout_ms: None,
        max_wait_ms: None,
        commit_sha: Some("abcdef123456".to_owned()),
        status,
        queue_position: (status == JobStatus::Queued).then_some(2),
        outcome: None,
        owner: None,
        process: None,
        detached: false,
        stop_requested: None,
        log_bytes: 0,
        files_count: 0,
        files: vec![],
        created_at: 1,
        queued_at: Some(1),
        started_at: Some(2),
        ended_at: None,
        updated_at: 2,
    }
}

fn sample_remote_agent(id: &str, state: RemoteChildState, kept: bool) -> RemoteAgentLink {
    RemoteAgentLink {
        child_id: id.to_owned(),
        app: AppId::MINICODE,
        parent_session_id: "sess-1".to_owned(),
        origin_env: "env-local".to_owned(),
        remote_env: "env-remote".to_owned(),
        machine_name: "Other Mac".to_owned(),
        remote_session_id: Some("rs-1".to_owned()),
        title: format!("child {id}"),
        harness: HarnessId::new("claude"),
        model: "claude-sonnet".to_owned(),
        start_commit: "1111111".to_owned(),
        dirty_start: false,
        last_observed_turn: None,
        last_returned_commit: None,
        return_branch: None,
        state,
        offline: false,
        kept_on_remote: kept,
        last_error: None,
        last_seen_at: None,
        created_at: 1,
        updated_at: 2,
    }
}

#[test]
fn every_job_display_state_classifies_accurately_and_offline_never_reads_finished() {
    let waiting = sample_job("w", JobStatus::Queued, JobRole::Local);
    assert_eq!(
        classify_job(&waiting, false),
        JobDisplayState::Waiting { position: Some(2) }
    );
    assert_eq!(classify_job(&waiting, false).label(), "Waiting #2");
    assert!(can_stop(&waiting));

    let sending = sample_job("s", JobStatus::Preparing, JobRole::Origin);
    assert_eq!(
        classify_job(&sending, false),
        JobDisplayState::SendingSource
    );

    let running = sample_job("r", JobStatus::Running, JobRole::Origin);
    assert_eq!(classify_job(&running, false), JobDisplayState::Running);

    let offline_machines = vec![RemoteMachineJobsStatus {
        environment_id: "env-remote".to_owned(),
        name: "Other Mac".to_owned(),
        online: false,
        slots: None,
        running: 0,
        queued: 0,
        paused: false,
        accept_remote: true,
        battery: JobBatteryState::Unknown,
        last_contact_at: Some(1_000),
    }];
    assert!(is_job_machine_offline(&running, &offline_machines, &[]));
    let offline_running = classify_job(&running, true);
    assert_eq!(
        offline_running,
        JobDisplayState::MachineOffline {
            last_state: "running".to_owned()
        }
    );
    assert!(
        !offline_running.is_finished(),
        "an offline machine's running job must never read as finished"
    );

    let mut stop_pending = sample_job("sp", JobStatus::Running, JobRole::Local);
    stop_pending.stop_requested = Some(JobStopBy::User);
    assert_eq!(
        classify_job(&stop_pending, false),
        JobDisplayState::StopPending
    );

    let mut passed = sample_job("p", JobStatus::Ended, JobRole::Local);
    passed.outcome = Some(JobOutcome::Exited { code: 0 });
    assert_eq!(classify_job(&passed, false), JobDisplayState::Passed);
    assert!(!can_stop(&passed));
    assert!(local_output_notice(&passed).is_some());

    let mut failed = sample_job("f", JobStatus::Ended, JobRole::Origin);
    failed.outcome = Some(JobOutcome::Exited { code: 101 });
    assert_eq!(
        classify_job(&failed, false),
        JobDisplayState::Failed { code: 101 }
    );
    assert!(local_output_notice(&failed).is_none());

    let mut stopped = sample_job("st", JobStatus::Ended, JobRole::Origin);
    stopped.outcome = Some(JobOutcome::Stopped {
        by: JobStopBy::Battery,
    });
    assert_eq!(
        classify_job(&stopped, false),
        JobDisplayState::Stopped {
            by: "battery".to_owned()
        }
    );

    let mut lost = sample_job("l", JobStatus::Ended, JobRole::Origin);
    lost.outcome = Some(JobOutcome::Lost {
        message: "runner vanished".to_owned(),
    });
    assert_eq!(
        classify_job(&lost, false),
        JobDisplayState::Lost {
            message: "runner vanished".to_owned()
        }
    );
    assert_eq!(
        remote_child_state_label(RemoteChildState::WaitingForUser),
        "Waiting for you"
    );
}

#[test]
fn unqueue_reports_the_observed_outcome_if_the_job_starts_during_the_request() {
    let mut waiting = sample_job("queue", JobStatus::Queued, JobRole::Local);
    waiting.started_at = None;
    let other = sample_job("other", JobStatus::Running, JobRole::Local);
    let mut requests = StopRequests::default();
    assert!(requests.start(&waiting));
    assert!(!requests.start(&waiting));
    assert!(requests.start(&other));

    let mut starting = waiting.clone();
    starting.status = JobStatus::Running;
    starting.started_at = Some(3);
    starting.stop_requested = Some(JobStopBy::User);
    requests.finish(
        waiting.id.clone(),
        "Unqueue",
        Ok(JobStopResult { job: starting }),
    );
    assert_eq!(
        classify_job(requests.job(&waiting), false),
        JobDisplayState::StopPending
    );
    assert!(!queue_removed(requests.job(&waiting)));
    assert!(requests.pending(&other));

    let mut ended = waiting.clone();
    ended.status = JobStatus::Ended;
    ended.started_at = Some(3);
    ended.outcome = Some(JobOutcome::Stopped {
        by: JobStopBy::User,
    });
    requests.reconcile([&ended, &other]);
    assert!(!queue_removed(requests.job(&ended)));
    assert!(classify_job(requests.job(&ended), false).is_finished());

    ended.started_at = None;
    assert!(queue_removed(&ended));
    requests.finish(
        other.id.clone(),
        "Stop",
        Err(minicode_connection::link::CommandError::Protocol(
            "synthetic refusal".into(),
        )),
    );
    assert_eq!(
        requests.error(&other),
        Some("Stop failed. synthetic refusal")
    );
    assert!(requests.start(&other), "a refused stop can be retried");
}

#[gpui::test]
fn opening_a_job_during_loading_reveals_its_machine_and_local_jobs_request_captured_output(
    cx: &mut gpui::TestAppContext,
) {
    use super::output::LogStatus;
    use crate::scope::MachineScope;

    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let (view, cx) = cx.add_window_view(|_, cx| super::JobsView::new(fixture.machine.clone(), cx));
    crate::settings::flow_tests::until(cx, "initial jobs feed settles", |cx| {
        view.read(cx).active.is_some()
    });
    let jobs = super::capture_tests::populated_state();
    view.update(cx, |view, cx| {
        view.select_scope(MachineScope::One(None), cx);
        view.select_job("job-run-remote".into(), cx);
        view.apply_active_state(jobs, cx);
        cx.notify();
    });
    view.read_with(cx, |view, _| {
        assert_eq!(view.scope, MachineScope::One(Some("env-build".into())));
        assert_eq!(
            view.selected_job().map(|job| job.id.as_str()),
            Some("job-run-remote")
        );
    });
    minicode_ui::settled::bounds(cx, "jobs-row-job-run-remote");
    assert!(cx.debug_bounds("jobs-row-job-wait-local").is_none());

    view.update(cx, |view, cx| view.select_job("job-wait-local".into(), cx));
    crate::settings::flow_tests::until(cx, "local output stream reaches EOF", |cx| {
        view.read(cx).log_status == LogStatus::Complete
    });
    assert!(
        fixture
            .calls("jobs.log.read")
            .iter()
            .any(|frame| { frame["params"]["jobId"] == "job-wait-local" })
    );
}

#[test]
fn log_buffer_matches_exact_tail_past_200_lines_and_4_mib_without_double_counting_gaps() {
    let mut full_small = String::new();
    for i in 0..350 {
        full_small.push_str(&format!("line-{i:04}: build output step\n"));
    }
    let bytes = full_small.as_bytes();
    let mut buf = LogBuffer::default();
    let mut offset = 0_u64;
    for chunk in bytes.chunks(1024) {
        buf.append_chunk(offset, 0, chunk);
        offset += chunk.len() as u64;
    }
    assert_eq!(buf.text(), full_small);
    assert_eq!(buf.len(), 350);
    assert_eq!(buf.dropped_bytes(), 0);

    let mut large = LogBuffer::default();
    let line = format!("{}\n", "x".repeat(1023));
    let total_lines = 5 * 1024;
    let mut expected_all = Vec::with_capacity(total_lines * line.len());
    let mut off = 0_u64;
    for _ in 0..total_lines {
        expected_all.extend_from_slice(line.as_bytes());
        large.append_chunk(off, 0, line.as_bytes());
        off += line.len() as u64;
    }
    let expected_tail = &expected_all[expected_all.len() - LOG_VIEW_MAX_BYTES..];
    assert_eq!(large.bytes_len(), LOG_VIEW_MAX_BYTES);
    assert_eq!(large.dropped_bytes(), (1024 * 1024) as u64);
    assert_eq!(large.text().as_bytes(), expected_tail);

    let mut rotated = LogBuffer::default();
    rotated.append_chunk(1_048_576, 1_048_576, b"after rotation\n");
    assert_eq!(
        rotated.dropped_bytes(),
        1_048_576,
        "dropped_before already covers the skipped prefix and must not be counted twice"
    );
    assert_eq!(rotated.text(), "after rotation\n");

    let mut long_utf8 = String::new();
    while long_utf8.len() < LOG_LINE_MAX_BYTES * 3 + 500 {
        long_utf8.push_str("héllo🚀");
    }
    let mut split_buf = LogBuffer::default();
    let mut off_u = 0_u64;
    for chunk in long_utf8.as_bytes().chunks(512) {
        split_buf.append_chunk(off_u, 0, chunk);
        off_u += chunk.len() as u64;
    }
    assert!(
        split_buf.len() >= 4,
        "newline-less line must split into bounded display rows"
    );
    for ix in 0..split_buf.len() {
        let row = split_buf.line(ix).expect("split line exists");
        assert!(row.text.len() <= LOG_LINE_MAX_BYTES);
        assert!(
            !row.text.contains('\u{FFFD}'),
            "split must never cut inside a multi-byte UTF-8 character"
        );
    }
    assert_eq!(split_buf.text(), long_utf8);
}

#[gpui::test]
fn jobs_output_next_and_previous_reveal_distant_matches(cx: &mut gpui::TestAppContext) {
    use std::fmt::Write as _;

    use gpui::{Modifiers, px, size};
    use minicode_ui::locator;

    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let (view, cx) = cx.add_window_view(|_, cx| super::JobsView::new(fixture.machine.clone(), cx));
    cx.simulate_window_resize(cx.window_handle(), size(px(1000.), px(480.)));
    crate::settings::flow_tests::until(cx, "initial jobs feed settles", |cx| {
        view.read(cx).active.is_some()
    });

    let mut active = super::capture_tests::populated_state();
    active.running.clear();
    active.queued.clear();
    let mut job = sample_job("find-in-long-output", JobStatus::Ended, JobRole::Local);
    job.outcome = Some(JobOutcome::Exited { code: 0 });
    active.recent = vec![job];
    view.update(cx, |view, cx| {
        view.apply_active_state(active, cx);
        view.select_job("find-in-long-output".into(), cx);
    });
    crate::settings::flow_tests::until(cx, "fixture output stream reaches EOF", |cx| {
        view.read(cx).log_status == super::output::LogStatus::Complete
    });

    const MIDDLE: usize = 240;
    const TAIL: usize = 479;
    let mut log = String::new();
    for index in 0..=TAIL {
        let word = if matches!(index, 0 | 1 | MIDDLE | TAIL) {
            "needle"
        } else {
            "output"
        };
        writeln!(log, "{word} {index}").expect("write fixture line");
    }
    view.update(cx, |view, cx| {
        view.log_buffer.append_chunk(0, 0, log.as_bytes());
        view.log_feed.sync(view.log_buffer.rows());
        view.log_search
            .update(cx, |field, cx| field.insert_text("needle", cx));
        cx.notify();
    });
    cx.update(|_, cx| locator::start_locating(cx));

    let assert_visible = |cx: &mut gpui::VisualTestContext, expected| {
        cx.update(locator::fresh_frame);
        let line = cx.debug_bounds("jobs-selected-output-match");
        view.read_with(cx, |view, _| {
            assert_eq!(view.log_matches[view.log_match].0, expected);
            let list = view.log_feed.state();
            let viewport = list.viewport_bounds();
            assert!(
                line.is_some_and(
                    |line| line.top() >= viewport.top() && line.bottom() <= viewport.bottom()
                ),
                "match {expected} should be visible in {viewport:?}, got {line:?}",
            );
            let top = list.logical_scroll_top();
            (top.item_ix, top.offset_in_item)
        })
    };
    let click = |cx: &mut gpui::VisualTestContext, id: &str| {
        let at = cx.update(|window, cx| {
            locator::fresh_frame(window, cx)
                .into_iter()
                .find(|item| item.id.as_deref() == Some(id))
                .expect("search action in the Jobs view")
                .bounds
                .center()
        });
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
    };
    let start = assert_visible(cx, 0);
    click(cx, "jobs-output-search-next");
    assert_eq!(
        assert_visible(cx, 1),
        start,
        "a visible match should not move the list"
    );
    click(cx, "jobs-output-search-next");
    assert_visible(cx, MIDDLE);
    click(cx, "jobs-output-search-next");
    assert_visible(cx, TAIL);
    click(cx, "jobs-output-search-previous");
    assert_visible(cx, MIDDLE);
}

#[gpui::test]
fn jobs_sidebar_materializes_visible_rows_and_reaches_old_filtered_history(
    cx: &mut gpui::TestAppContext,
) {
    use std::{cell::Cell, rc::Rc};

    use crate::scope::MachineScope;
    use gpui::{ScrollDelta, ScrollWheelEvent, point, px, size};

    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let (view, cx) = cx.add_window_view(|_, cx| super::JobsView::new(fixture.machine.clone(), cx));
    cx.simulate_window_resize(cx.window_handle(), size(px(1000.), px(360.)));
    crate::settings::flow_tests::until(cx, "initial jobs feed settles", |cx| {
        view.read(cx).active.is_some() && view.read(cx).remote_agents_snapshot_seen()
    });

    let mut active = super::capture_tests::populated_state();
    active.recent.clear();
    active.queued = (1..=72)
        .map(|pos| {
            let mut job = sample_job(&format!("busy-{pos}"), JobStatus::Queued, JobRole::Local);
            job.queue_position = Some(pos);
            job
        })
        .collect();
    let make_history = |prefix: &'static str, role: JobRole, count| {
        (0..count).map(move |index| {
            let mut job = sample_job(&format!("{prefix}-{index:03}"), JobStatus::Ended, role);
            job.ended_at = Some(10_000 - index);
            job.outcome = Some(JobOutcome::Exited { code: 0 });
            job
        })
    };
    let history = make_history("local-history", JobRole::Local, 200)
        .chain(make_history("remote-history", JobRole::Origin, 80))
        .collect();

    let peak = Rc::new(Cell::new(0));
    let observed = peak.clone();
    gpui::frame_stats::enable();
    gpui::frame_stats::observe_draws(move |_, _, _, counts, _| {
        if let Some((_, count)) = counts
            .iter()
            .find(|(name, _)| *name == "Jobs sidebar job rows built")
        {
            observed.set(observed.get().max(*count));
        }
    });
    view.update(cx, |view, cx| {
        view.apply_active_state(active, cx);
        view.set_test_history(history, cx);
    });
    minicode_ui::settled::bounds(cx, "job-sidebar");
    gpui::frame_stats::stop_observing_draws();
    let built = peak.get();
    eprintln!("Jobs sidebar peak job rows built per frame: {built}");
    assert!(
        (1..=72).contains(&built),
        "built {built} job rows in one 360 px window draw with 354 records"
    );

    view.update(cx, |view, cx| {
        view.select_scope(MachineScope::One(Some("env-remote".into())), cx);
    });
    let sidebar = minicode_ui::settled::bounds(cx, "job-sidebar");
    minicode_ui::settled::bounds(cx, "jobs-row-remote-history-000");
    cx.simulate_event(ScrollWheelEvent {
        position: sidebar.center(),
        delta: ScrollDelta::Pixels(point(px(0.), px(-10_000.))),
        ..Default::default()
    });
    minicode_ui::settled::click(cx, "jobs-row-remote-history-079");
    assert_eq!(
        view.read_with(cx, |view, _| view.selected_job().map(|job| job.id.clone()))
            .as_deref(),
        Some("remote-history-079"),
    );
    assert!(cx.debug_bounds("jobs-row-busy-1").is_none());
}

#[gpui::test]
fn jobs_sidebar_requests_all_retained_summaries(cx: &mut gpui::TestAppContext) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let (_view, cx) = cx.add_window_view(|_, cx| super::JobsView::new(fixture.machine.clone(), cx));
    crate::settings::flow_tests::until(cx, "Jobs requests retained history", |_| {
        !fixture.calls("jobs.list").is_empty()
    });
    let calls = fixture.calls("jobs.list");
    assert!(
        calls[0]["params"]["limit"].is_null(),
        "history must leave room for every retained job even with a busy queue: {calls:?}"
    );
}

#[gpui::test]
fn the_sidebar_is_one_list_of_running_then_waiting_then_newest_finished_jobs(
    cx: &mut gpui::TestAppContext,
) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let (view, cx) = cx.add_window_view(|_, cx| super::JobsView::new(fixture.machine.clone(), cx));
    cx.simulate_window_resize(
        cx.window_handle(),
        gpui::size(gpui::px(1200.), gpui::px(900.)),
    );
    crate::settings::flow_tests::until(cx, "initial jobs feeds settle", |cx| {
        let state = view.read(cx);
        state.active.is_some() && state.remote_agents_snapshot_seen()
    });
    let waiting = |id: &str, position| {
        let mut job = sample_job(id, JobStatus::Queued, JobRole::Local);
        job.queue_position = Some(position);
        job
    };
    let finished = |id: &str, ended_at, outcome| {
        let mut job = sample_job(id, JobStatus::Ended, JobRole::Local);
        job.ended_at = Some(ended_at);
        job.outcome = Some(outcome);
        job
    };
    view.update(cx, |view, cx| {
        let mut state = view.active.clone().expect("settled jobs feed");
        state.running = vec![sample_job("run", JobStatus::Running, JobRole::Local)];
        state.queued = vec![waiting("second", 2), waiting("first", 1)];
        state.recent = vec![
            finished("failed-old", 10, JobOutcome::Exited { code: 2 }),
            finished(
                "stopped-new",
                30,
                JobOutcome::Stopped {
                    by: JobStopBy::User,
                },
            ),
            finished("passed-mid", 20, JobOutcome::Exited { code: 0 }),
        ];
        view.history_jobs.clear();
        view.apply_active_state(state, cx);
        cx.notify();
    });
    cx.run_until_parked();

    let sidebar = cx.debug_bounds("job-sidebar").expect("the jobs list");
    let mut bottom = sidebar.top() + gpui::px(8.);
    for id in [
        "jobs-row-run",
        "jobs-row-first",
        "jobs-row-second",
        "jobs-row-stopped-new",
        "jobs-row-passed-mid",
        "jobs-row-failed-old",
    ] {
        let row = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} is listed"));
        assert!(
            (row.top() - bottom).abs() < gpui::px(4.),
            "{id} starts at {:?}, right below the row before it at {bottom:?}",
            row.top()
        );
        bottom = row.bottom();
    }
}

#[gpui::test]
fn jobs_view_clicks_real_stop_and_discard_buttons_and_hides_stop_on_ended(
    cx: &mut gpui::TestAppContext,
) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let (view, cx) = cx.add_window_view(|_, cx| super::JobsView::new(fixture.machine.clone(), cx));
    cx.simulate_window_resize(
        cx.window_handle(),
        gpui::size(gpui::px(1200.), gpui::px(1400.)),
    );
    crate::settings::flow_tests::until(cx, "initial jobs feeds settle", |cx| {
        let state = view.read(cx);
        state.active.is_some() && state.remote_agents_snapshot_seen()
    });
    cx.run_until_parked();
    let mut waiting = sample_job("job-wait", JobStatus::Queued, JobRole::Local);
    waiting.queue_position = Some(1);
    let sending = sample_job("job-send", JobStatus::Preparing, JobRole::Origin);
    let running = sample_job("job-run", JobStatus::Running, JobRole::Origin);
    let mut stop_pending = sample_job("job-stopping", JobStatus::Running, JobRole::Local);
    stop_pending.stop_requested = Some(JobStopBy::User);
    let mut passed = sample_job("job-pass", JobStatus::Ended, JobRole::Local);
    passed.outcome = Some(JobOutcome::Exited { code: 0 });
    let mut failed = sample_job("job-fail", JobStatus::Ended, JobRole::Origin);
    failed.outcome = Some(JobOutcome::Exited { code: 2 });
    let mut stopped = sample_job("job-stopped", JobStatus::Ended, JobRole::Origin);
    stopped.outcome = Some(JobOutcome::Stopped {
        by: JobStopBy::User,
    });
    let mut lost = sample_job("job-lost", JobStatus::Ended, JobRole::Origin);
    lost.outcome = Some(JobOutcome::Lost {
        message: "lost".to_owned(),
    });

    let kept_child = sample_remote_agent("child-kept", RemoteChildState::Archived, true);
    let discarding_child = sample_remote_agent("child-disc", RemoteChildState::Archiving, true);
    assert!(can_discard_checkout(&kept_child));
    assert!(is_discarding_checkout(&discarding_child));
    assert!(!can_discard_checkout(&discarding_child));

    let state = JobsActiveState {
        slots: 2,
        slots_configured: Some(2),
        paused: false,
        running: vec![running.clone(), stop_pending.clone()],
        queued: vec![waiting, sending],
        recent: vec![passed.clone(), failed, stopped, lost],
        other_apps_running: 0,
        other_apps_queued: 0,
        battery_blocked: None,
        battery_start_floor: None,
        battery_stop_floor: None,
        battery: JobBatteryState::None,
        slot_blocked_reason: None,
        update_reserved: false,
        accept_remote: false,
        accept_simulators: false,
        remote_machines: vec![RemoteMachineJobsStatus {
            environment_id: "env-remote".to_owned(),
            name: "Other Mac".to_owned(),
            online: false,
            slots: None,
            running: 0,
            queued: 0,
            paused: false,
            accept_remote: true,
            battery: JobBatteryState::Unknown,
            last_contact_at: Some(1_000),
        }],
    };
    view.update(cx, |view, cx| {
        view.apply_active_state(state, cx);
        view.set_test_remote_agents(vec![kept_child, discarding_child]);
        view.select_job("job-run".to_owned(), cx);
        cx.notify();
    });
    cx.run_until_parked();

    minicode_ui::settled::click(cx, "jobs-detail-stop");
    crate::settings::flow_tests::until(cx, "jobs.stop reaches wire", |_| {
        !fixture.calls("jobs.stop").is_empty()
    });
    assert_eq!(fixture.calls("jobs.stop")[0]["params"]["jobId"], "job-run");

    view.update(cx, |view, cx| {
        view.select_job("job-pass".to_owned(), cx);
        cx.notify();
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        minicode_ui::locator::fresh_frame(window, cx);
    });
    assert!(
        cx.debug_bounds("jobs-detail-stop").is_none(),
        "ended job must not render a Stop button"
    );
    assert!(
        cx.debug_bounds("ra-discard-child-disc").is_none(),
        "discarding remote checkout must not render a Discard button"
    );

    minicode_ui::settled::click(cx, "ra-discard-child-kept");
    minicode_ui::settled::click(cx, "ra-discard-ok-child-kept");
    crate::settings::flow_tests::until(cx, "remoteAgents.discardCheckout reaches wire", |_| {
        !fixture.calls("remoteAgents.discardCheckout").is_empty()
    });
    assert_eq!(
        fixture.calls("remoteAgents.discardCheckout")[0]["params"]["childId"],
        "child-kept"
    );
}

#[gpui::test]
fn finished_job_dropped_from_active_reloads_history_and_never_reappears_as_running(
    cx: &mut gpui::TestAppContext,
) {
    let fixture = crate::settings::flow_tests::Fixture::new(cx);
    let (view, cx) = cx.add_window_view(|_, cx| super::JobsView::new(fixture.machine.clone(), cx));
    crate::settings::flow_tests::until(cx, "initial jobs feed settles", |cx| {
        view.read(cx).active.is_some()
    });
    cx.run_until_parked();
    let running = sample_job("job-drop-1", JobStatus::Running, JobRole::Local);
    let active_before = JobsActiveState {
        slots: 2,
        slots_configured: Some(2),
        paused: false,
        running: vec![running],
        queued: vec![],
        recent: vec![],
        other_apps_running: 0,
        other_apps_queued: 0,
        battery_blocked: None,
        battery_start_floor: None,
        battery_stop_floor: None,
        battery: JobBatteryState::None,
        slot_blocked_reason: None,
        update_reserved: false,
        accept_remote: false,
        accept_simulators: false,
        remote_machines: vec![],
    };
    view.update(cx, |view, cx| {
        view.apply_active_state(active_before, cx);
        cx.notify();
    });
    cx.run_until_parked();
    let list_calls_before = fixture.calls("jobs.list").len();

    let active_after = JobsActiveState {
        slots: 2,
        slots_configured: Some(2),
        paused: false,
        running: vec![],
        queued: vec![],
        recent: vec![],
        other_apps_running: 0,
        other_apps_queued: 0,
        battery_blocked: None,
        battery_start_floor: None,
        battery_stop_floor: None,
        battery: JobBatteryState::None,
        slot_blocked_reason: None,
        update_reserved: false,
        accept_remote: false,
        accept_simulators: false,
        remote_machines: vec![],
    };
    view.update(cx, |view, cx| {
        view.apply_active_state(active_after, cx);
        cx.notify();
    });
    crate::settings::flow_tests::until(
        cx,
        "jobs.list reloads after active job leaves feed",
        |_| fixture.calls("jobs.list").len() > list_calls_before,
    );
    assert!(
        cx.debug_bounds("jobs-stop-job-drop-1").is_none(),
        "a job that left active must never stay rendered with a Stop button"
    );
}
