use std::time::Duration;

use minicode_app_client::rules::agent_tree::AgentTreeRow;
use minicode_connection::machines::{Bridge, MachineId};
use minicode_connection::minicode_protocol::agent::WatchedRow;

use super::*;
use crate::jobs::capture_tests::populated_state;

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
            .expect("accessible composer")
            .controls()
            .iter()
            .any(|control| control.name.contains(text))
    })
}

#[gpui::test]
fn session_jobs_follow_idle_nested_agents_and_relabel_without_a_jobs_update(
    cx: &mut gpui::TestAppContext,
) {
    let opened = opened(cx);
    let input = opened
        .view
        .read_with(opened.cx, |view, _| view.composer().clone());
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
    input.update(opened.cx, |input, cx| {
        jobs.recent[1].ended_at = Some(input.session_jobs_now(cx));
        input.apply_session_jobs(jobs, MachineId("atlas".into()), cx)
    });
    assert!(!has_control(opened.cx, "Session jobs"));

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
    assert!(has_control(opened.cx, "Session jobs, 2 active"));
    minicode_ui::settled::click(opened.cx, "composer-jobs");
    assert!(has_control(opened.cx, "Nested builder"));
    assert!(has_control(opened.cx, "Direct builder"));
    assert!(
        opened
            .cx
            .debug_bounds(selector("atlas", "chat-job", "job-fail-remote"))
            .is_some()
    );
    for id in ["job-stop-local", "ancestor-job", "deleted-job"] {
        assert!(
            opened
                .cx
                .debug_bounds(selector("atlas", "chat-job", id))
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
    assert!(!has_control(opened.cx, "Session jobs"));
}

#[gpui::test]
fn session_jobs_select_the_remote_child_daemon_with_colliding_ids(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    let input = opened
        .view
        .read_with(opened.cx, |view, _| view.composer().clone());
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
    input.update(opened.cx, |input, cx| {
        input.apply_session_jobs(state("shared-id"), owner.clone(), cx);
        input.apply_session_jobs(state("shared-id"), remote.clone(), cx);
    });
    assert!(!has_control(opened.cx, "Session jobs"));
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
    assert!(has_control(opened.cx, "Session jobs, 1 active"));
    input.update(opened.cx, |input, cx| {
        input.apply_session_jobs(state("s-1"), owner, cx);
    });
    assert!(has_control(opened.cx, "Session jobs, 2 active"));
    minicode_ui::settled::click(opened.cx, "composer-jobs");
    assert!(has_control(opened.cx, "Remote builder"));
    minicode_ui::settled::click(opened.cx, selector("builder", "chat-job", "job-run-remote"));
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
fn docked_job_outcomes_expire_one_minute_after_each_end(cx: &mut gpui::TestAppContext) {
    let opened = opened(cx);
    opened.view.update(opened.cx, |view, cx| {
        view.step(
            snapshot(json!([{ "id": "u0", "role": "user", "text": "Hi" }])),
            cx,
        );
    });
    let input = opened
        .view
        .read_with(opened.cx, |view, _| view.composer().clone());
    let mut jobs = populated_state();
    jobs.running.truncate(1);
    for job in jobs
        .running
        .iter_mut()
        .chain(&mut jobs.queued)
        .chain(&mut jobs.recent)
    {
        job.session_id = Some("s-1".into());
    }
    input.update(opened.cx, |input, cx| {
        let now = input.session_jobs_now(cx);
        jobs.recent[0].ended_at = Some(now);
        jobs.recent[1].ended_at = Some(now - 1);
        input.apply_session_jobs(jobs, MachineId("atlas".into()), cx);
    });

    assert!(has_control(opened.cx, "Session jobs, 2 active"));
    let pill = minicode_ui::settled::bounds(opened.cx, "composer-jobs");
    let row = minicode_ui::settled::bounds(opened.cx, FLOATING_ROW);
    let composer = minicode_ui::settled::bounds(opened.cx, "composer");
    assert_eq!(row.right() - pill.right(), px(2.), "jobs end the row");
    assert!(row.contains(&pill.center()) && pill.bottom() <= composer.top());
    let present = |cx: &mut gpui::VisualTestContext, id| {
        minicode_launch::testing::render_frame(cx);
        cx.debug_bounds(selector("atlas", "chat-job", id)).is_some()
    };

    minicode_ui::settled::click(opened.cx, "composer-jobs");
    let menu = minicode_ui::settled::bounds(opened.cx, "composer-jobs-menu");
    assert!(menu.left() >= row.left() && menu.right() <= row.right() + px(1.));
    assert!(present(opened.cx, "job-fail-remote"));
    assert!(present(opened.cx, "job-pass-remote"));
    opened
        .cx
        .executor()
        .advance_clock(Duration::from_millis(59_998));
    assert!(present(opened.cx, "job-fail-remote"));
    opened.cx.executor().advance_clock(Duration::from_millis(1));
    assert!(!present(opened.cx, "job-fail-remote"));
    assert!(present(opened.cx, "job-pass-remote"));
    opened.cx.executor().advance_clock(Duration::from_millis(1));
    assert!(!present(opened.cx, "job-pass-remote"));
    assert!(present(opened.cx, "job-wait-local"));
    assert!(has_control(opened.cx, "Session jobs, 2 active"));
    opened.cx.simulate_keystrokes("escape");
    minicode_launch::testing::render_frame(opened.cx);
    assert!(opened.cx.debug_bounds("composer-jobs-menu").is_none());
}
