use super::*;
use crate::jobs::capture_tests::populated_state;

#[gpui::test]
fn session_jobs_pill_only_shows_own_work_and_opens_the_selected_job(cx: &mut TestAppContext) {
    let (host, cx) = open(None, cx);
    let input = host.read_with(cx, |host, _| host.composer.clone());
    let mut snapshot = populated_state();
    snapshot.running[0].session_id = Some("unrelated-session".into());
    let matching = "sess-demo-1";
    input.update(cx, |input, cx| {
        let machine = input.machine.clone();
        input.follow_session_jobs(&machine, matching, cx);
        for job in &mut snapshot.recent {
            job.ended_at = Some(input.session_jobs_now(cx));
        }
        input.apply_session_jobs(snapshot.clone(), machine.id, cx);
    });

    minicode_ui::settled::click(cx, "composer-jobs");
    minicode_ui::settled::bounds(cx, "composer-jobs-menu");
    assert!(cx.debug_bounds("chat-job-job-run-remote").is_none());
    assert!(cx.debug_bounds("chat-job-job-fail-remote").is_some());
    minicode_ui::settled::click(cx, "chat-job-job-wait-local");
    assert!(events(&host, cx).contains(&ComposerEvent::SelectJob(
        matching.into(),
        "job-wait-local".into(),
    )));

    snapshot
        .running
        .retain(|job| job.session_id.as_deref() != Some(matching));
    snapshot.queued.clear();
    input.update(cx, |input, cx| {
        input.apply_session_jobs(snapshot, MachineId::local(), cx)
    });
    cx.update(|window, cx| {
        window.simulate_next_frame(cx);
        minicode_ui::locator::fresh_frame(window, cx);
    });
    assert!(
        cx.debug_bounds("composer-jobs").is_none(),
        "finished jobs do not keep the pill visible"
    );
}
