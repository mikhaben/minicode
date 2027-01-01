use minicode_app_client::rules::agent_tree::AgentTreeRow;
use minicode_connection::machines::{Bridge, MachineId};
use minicode_connection::minicode_protocol::agent::WatchedRow;
use minicode_connection::minicode_protocol::jobs::JobsActiveState;
use minicode_ui::settled::bounds;

use super::*;
use crate::jobs::capture_tests::populated_state;
use crate::overview::Section;
use crate::session_view::jobs::ActiveJobs;

fn agent(id: &str, parent: &str, name: &str) -> AgentTreeRow {
    let row: WatchedRow = serde_json::from_value(json!({
        "projectId": "p", "title": name, "status": "idle", "needsInput": false,
        "createdAt": 1, "parentSessionId": parent
    }))
    .expect("an idle agent");
    AgentTreeRow::of_watched(id.into(), &row, "/work/atlas".into())
}

fn selector(machine: &str, prefix: &str, id: &str) -> &'static str {
    let key = crate::scope::Scope {
        env: Some(machine.into()),
    }
    .id(id);
    format!("{prefix}-{key}").leak()
}

fn has_control(cx: &mut gpui::VisualTestContext, text: &str) -> bool {
    cx.simulate_a11y_activation();
    minicode_launch::testing::render_frame(cx);
    cx.update(|window, _| {
        minicode_ui::a11y::Tree::read(window)
            .expect("accessible overview")
            .controls()
            .iter()
            .any(|control| control.name.contains(text))
    })
}

fn apply(opened: &mut Opened, jobs: JobsActiveState, machine: &str) {
    let held = opened
        .view
        .read_with(opened.cx, |view, _| view.jobs().clone());
    held.update(opened.cx, |held, cx| {
        held.apply(jobs, MachineId(machine.into()), cx)
    });
    settle(opened.cx);
}

fn active(opened: &mut Opened) -> ActiveJobs {
    opened
        .view
        .read_with(opened.cx, |view, cx| SessionOverview::active(view, cx).jobs)
}

fn show_jobs(opened: &mut Opened) {
    opened.overview.update(opened.cx, |overview, cx| {
        overview.show_section(Section::Jobs, cx)
    });
    settle(opened.cx);
}

fn has_tab(opened: &mut Opened) -> bool {
    settle(opened.cx);
    opened.cx.debug_bounds("overview-tab-jobs").is_some()
}

#[gpui::test]
fn session_jobs_follow_idle_nested_agents_and_relabel_without_a_jobs_update(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened
        .view
        .update(opened.cx, |view, cx| view.step(snapshot(json!([])), cx));
    let mut jobs = populated_state();
    jobs.running[0].session_id = Some("nested".into());
    jobs.running[1].session_id = Some("sibling".into());
    jobs.queued[0].session_id = Some("direct".into());
    jobs.recent[1].session_id = Some("nested".into());
    for (id, session) in [("ancestor-job", "ancestor"), ("deleted-job", "deleted")] {
        let mut job = jobs.running[1].clone();
        job.id = id.into();
        job.session_id = Some(session.into());
        jobs.running.push(job);
    }
    apply(&mut opened, jobs, "atlas");
    show_jobs(&mut opened);
    assert!(!has_tab(&mut opened));

    let listing = |name| AgentListing {
        lineage: vec![
            agent("s-1", "ancestor", "Parent"),
            agent("ancestor", "older", "Ancestor"),
        ],
        job_descendants: vec![
            agent("direct", "s-1", "Direct builder"),
            agent("nested", "direct", name),
        ],
        ..Default::default()
    };
    opened.view.update(opened.cx, |view, cx| {
        view.set_agent_listing(listing("Nested builder"), cx);
        let watched = serde_json::from_value(json!([{
            "sessionId": "deleted", "relation": "child", "reports": false,
            "tombstone": {"title": "Deleted builder", "createdAt": 1, "deletedAt": 2,
                          "deletedBy": {"kind": "user"}, "affected": 0}
        }]))
        .expect("a deleted child");
        view.take_agent_feeds(Some(watched), None, cx);
    });
    assert!(has_tab(&mut opened));
    assert_eq!(
        active(&mut opened),
        ActiveJobs {
            running: 1,
            waiting: 1
        }
    );
    assert!(has_control(opened.cx, "Nested builder"));
    assert!(has_control(opened.cx, "Direct builder"));
    assert!(
        opened
            .cx
            .debug_bounds(selector("atlas", "jobs-row", "job-fail-remote"))
            .is_some()
    );
    for id in ["job-stop-local", "ancestor-job", "deleted-job"] {
        assert!(
            opened
                .cx
                .debug_bounds(selector("atlas", "jobs-row", id))
                .is_none()
        );
    }
    opened.view.update(opened.cx, |view, cx| {
        view.set_agent_listing(listing("Renamed builder"), cx)
    });
    assert!(has_control(opened.cx, "Renamed builder"));
    assert!(!has_control(opened.cx, "Nested builder"));
    opened.view.update(opened.cx, |view, cx| {
        view.set_agent_listing(AgentListing::default(), cx)
    });
    assert!(!has_tab(&mut opened));
}

#[gpui::test]
fn session_jobs_select_the_remote_child_daemon_with_colliding_ids(cx: &mut gpui::TestAppContext) {
    let mut opened = opened(cx);
    let owner = MachineId("atlas".into());
    let remote = MachineId("builder".into());
    opened.machines.update(opened.cx, |machines, cx| {
        machines.inject_bridge(
            owner.clone(),
            Bridge {
                via: MachineId::local(),
                env: owner.0.clone(),
            },
            cx,
        );
    });
    opened.view.update(opened.cx, |view, cx| {
        view.step(snapshot(json!([])), cx);
        let watched = serde_json::from_value(json!([{
            "sessionId": "remote-link", "relation": "child", "reports": true,
            "remote": {"environmentId": "builder", "machineName": "Builder",
                       "remoteSessionId": "shared-id", "title": "Remote builder", "state": "running"}
        }])).expect("a remote child");
        view.take_agent_feeds(Some(watched), None, cx);
    });
    let state = |id: &str| {
        let mut jobs = populated_state();
        jobs.running.truncate(1);
        jobs.running[0].session_id = Some(id.into());
        jobs.queued.clear();
        jobs.recent.clear();
        jobs
    };
    apply(&mut opened, state("shared-id"), "atlas");
    apply(&mut opened, state("shared-id"), "builder");
    assert_eq!(active(&mut opened).total(), 0);
    opened.machines.update(opened.cx, |machines, cx| {
        machines.inject_bridge(
            remote.clone(),
            Bridge {
                via: MachineId::local(),
                env: remote.0.clone(),
            },
            cx,
        );
    });
    assert_eq!(active(&mut opened).total(), 1);
    apply(&mut opened, state("s-1"), "atlas");
    assert_eq!(active(&mut opened).total(), 2);
    show_jobs(&mut opened);
    assert!(has_control(opened.cx, "Remote builder"));
    minicode_ui::settled::click(opened.cx, selector("builder", "jobs-row", "job-run-remote"));
    let selected = crate::scope::Scope {
        env: Some("builder".into()),
    }
    .id("shared-id");
    assert!(
        opened
            .events
            .borrow()
            .contains(&SessionEvent::SelectJob(selected, "job-run-remote".into()))
    );
}

#[gpui::test]
fn working_jobs_light_the_overview_pill_and_finished_ones_stay_in_the_tab(
    cx: &mut gpui::TestAppContext,
) {
    let mut opened = opened(cx);
    opened.cx.update(|_, cx| cx.set_reduce_motion(true));
    opened
        .view
        .update(opened.cx, |view, cx| view.step(snapshot(json!([])), cx));
    let mut jobs = populated_state();
    for job in jobs
        .running
        .iter_mut()
        .chain(&mut jobs.queued)
        .chain(&mut jobs.recent)
    {
        job.session_id = Some("s-1".into());
    }
    jobs.recent[1].ended_at = jobs.recent[0].ended_at.map(|ended| ended + 1);
    let mut finished = jobs.clone();
    finished.running.clear();
    finished.queued.clear();
    apply(&mut opened, jobs, "atlas");

    let hover_shows = |cx: &mut gpui::VisualTestContext, tooltip: &'static str| {
        cx.simulate_mouse_move(gpui::point(px(1.), px(1.)), None, gpui::Modifiers::none());
        settle(cx);
        let pill = bounds(cx, "overview-toggle");
        cx.simulate_mouse_move(pill.center(), None, gpui::Modifiers::none());
        settle(cx);
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(600));
        settle(cx);
        cx.debug_bounds(tooltip).is_some()
    };
    assert!(hover_shows(
        opened.cx,
        "tooltip Show overview \u{b7} 2 jobs running \u{b7} 1 job waiting"
    ));
    assert!(opened.cx.debug_bounds("overview-count-jobs").is_some());

    opened.overview.update(opened.cx, |overview, cx| {
        overview.show_section(Section::Objectives, cx)
    });
    settle(opened.cx);
    assert!(
        opened
            .cx
            .debug_bounds("overview-tab-running-jobs")
            .is_some(),
        "the folded Jobs tab leads with how many run"
    );
    show_jobs(&mut opened);
    let tops: Vec<_> = [
        "job-run-remote",
        "job-stop-local",
        "job-wait-local",
        "job-fail-remote",
        "job-pass-remote",
    ]
    .into_iter()
    .map(|id| bounds(opened.cx, selector("atlas", "jobs-row", id)).top())
    .collect();
    assert!(
        tops.is_sorted_by(|above, below| above < below),
        "running, waiting, then finished newest first: {tops:?}"
    );
    click(opened.cx, selector("atlas", "jobs-stop", "job-wait-local"));
    let error = opened.view.read_with(opened.cx, |view, cx| {
        let held = view.jobs().read(cx);
        let row = held
            .rows()
            .iter()
            .find(|row| row.job.id == "job-wait-local")
            .expect("the waiting job");
        held.actions(&row.machine)
            .error(&row.job)
            .map(str::to_owned)
    });
    assert!(
        error.is_some_and(|error| error.starts_with("Unqueue failed")),
        "an unreachable machine says so on the job"
    );

    apply(&mut opened, finished, "atlas");
    assert_eq!(active(&mut opened).total(), 0);
    bounds(opened.cx, selector("atlas", "jobs-row", "job-pass-remote"));
    opened
        .overview
        .update(opened.cx, |overview, cx| overview.close(cx));
    settle(opened.cx);
    assert!(
        hover_shows(opened.cx, "tooltip Show overview"),
        "finished jobs light nothing"
    );
    assert!(opened.cx.debug_bounds("overview-count-jobs").is_some());
}
