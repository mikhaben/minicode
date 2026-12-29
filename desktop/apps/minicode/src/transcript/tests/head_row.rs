use super::*;
use crate::transcript::hand_off::HAND_OFF;
use minicode_ui::OrbState;
use minicode_ui::sweep::shimmer_center;

const ROW_GAP: f32 = 12.;
const WORD_PAD_RIGHT: f32 = 8.;
const LINE_PAD_X: f32 = 16.;

fn agent(name: &str, state: OrbState) -> HeadAgent {
    HeadAgent {
        target: Some(AgentTarget::Session(name.to_owned())),
        name: name.to_owned(),
        state,
        question: false,
        reason: None,
        failed_at: None,
        failed_by: None,
    }
}

fn twenty_in_three_groups() -> Vec<HeadAgent> {
    let working = (1..=16).map(|at| agent(&format!("worker-{at:02}"), OrbState::Working));
    let needs = (1..=2).map(|at| agent(&format!("review-{at}"), OrbState::Attention));
    let failed = (1..=2).map(|at| agent(&format!("lint-{at}"), OrbState::Error));
    needs.chain(failed).chain(working).collect()
}

fn mount_live_head(
    agents: Vec<HeadAgent>,
    width: f32,
    cx: &mut TestAppContext,
) -> &mut VisualTestContext {
    let mut transcript = Transcript::default();
    transcript.set_head_agents(agents);
    transcript.sync(&worked("running", json!([])));
    let (host, cx) = mount_host(transcript, cx);
    host.update(cx, |_, cx| cx.notify());
    cx.simulate_resize(size(px(width), px(640.)));
    cx.run_until_parked();
    cx
}

fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> gpui::Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
}

fn near(a: Pixels, b: Pixels) -> bool {
    (a - b).abs() < px(0.5)
}

#[gpui::test]
fn the_first_agent_sits_one_row_gap_after_the_live_word_with_no_dot_between(
    cx: &mut TestAppContext,
) {
    let agents = vec![
        agent("review", OrbState::Attention),
        agent("lint", OrbState::Error),
        agent("parity", OrbState::Working),
    ];
    let cx = mount_live_head(agents, 1000., cx);
    let (word, first) = (
        drawn(cx, "feed-word-agent:u1"),
        drawn(cx, "agents-head-agent-review"),
    );
    let text_end = word.right() - px(WORD_PAD_RIGHT);
    assert!(
        near(first.left() - text_end, px(ROW_GAP)),
        "word to the first agent is {:?}",
        first.left() - text_end
    );
    assert!(
        cx.debug_bounds("agents-head-dot").is_none(),
        "nothing separates the word from its agents"
    );
    let (orb, agents) = (drawn(cx, "head-orb"), drawn(cx, AGENTS_HEAD));
    assert!(
        agents.top() >= orb.top() && agents.bottom() <= orb.bottom(),
        "the agents that fit stay on the orb's line: {agents:?} beside {orb:?}"
    );
}

#[gpui::test]
fn twenty_agents_that_do_not_fit_wrap_under_the_main_orb_at_a_wide_and_a_narrow_feed(
    cx: &mut TestAppContext,
) {
    for width in [1000., 420.] {
        let cx = mount_live_head(twenty_in_three_groups(), width, cx);
        let (line, orb, agents) = (
            drawn(cx, LIVE_LINE),
            drawn(cx, "head-orb"),
            drawn(cx, AGENTS_HEAD),
        );
        assert!(
            agents.top() >= orb.bottom(),
            "at {width} px the agents take a second line: {agents:?} under {orb:?}"
        );
        assert!(
            near(agents.left(), orb.left()),
            "at {width} px the second line starts under the orb: {agents:?} {orb:?}"
        );
        assert!(
            agents.right() <= line.right() - px(LINE_PAD_X) + px(0.5),
            "at {width} px the agents stay inside the row: {agents:?} {line:?}"
        );
        assert!(cx.debug_bounds("agents-head-agent-review-1").is_some());
        assert!(
            cx.debug_bounds(MORE_WORKING).is_some(),
            "names past the width fold into a count rather than clip"
        );
    }
}

#[gpui::test]
fn failures_past_the_width_fold_into_a_failed_count_of_their_own(cx: &mut TestAppContext) {
    let failed = (1..=4).map(|at| agent(&format!("lint-sweep-{at}"), OrbState::Error));
    let working = (1..=8).map(|at| agent(&format!("worker-{at:02}"), OrbState::Working));
    let cx = mount_live_head(failed.chain(working).collect(), 420., cx);
    assert!(cx.debug_bounds("agents-head-agent-lint-sweep-1").is_some());
    assert!(
        cx.debug_bounds(crate::transcript::MORE_FAILED).is_some(),
        "the failures that do not fit show as a failed count"
    );
    assert!(
        cx.debug_bounds(crate::transcript::MORE_PROBLEMS).is_none(),
        "failures are not counted among the agents that need the user"
    );
}

fn word(label: &str) -> WorkStatus {
    WorkStatus {
        key: label.to_owned(),
        label: label.to_owned(),
        live: true,
        wave: false,
    }
}

const LIVE_WORD: &str = "ticker-current-feed-word-agent:u1";

#[gpui::test]
fn a_new_live_word_rolls_up_into_place_and_fades_in_without_the_old_word(cx: &mut TestAppContext) {
    let mut transcript = Transcript::default();
    transcript.sync(&worked("running", json!([])));
    let (host, cx) = mount_host(transcript, cx);
    let show = |ticked: Ticked<WorkStatus>, cx: &mut VisualTestContext| {
        host.update(cx, |host, cx| {
            host.ticked = Some(ticked);
            cx.notify();
        });
        cx.run_until_parked();
    };
    show(Ticked::still(&word("Reading file…")), cx);
    cx.executor()
        .advance_clock(Duration::from_secs_f64(minicode_ui::orb::HOLD) + Duration::from_millis(1));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let rest = drawn(cx, LIVE_WORD);
    show(
        Ticked {
            current: word("Reading file…"),
            previous: Some(word("Thinking…")),
            slide: 0.25,
        },
        cx,
    );
    let rolling = drawn(cx, LIVE_WORD);
    assert!(
        near(rolling.top() - rest.top(), px(5. * 0.75)),
        "a quarter into its roll the word sits {:?} below its place",
        rolling.top() - rest.top()
    );
    assert!(
        cx.debug_bounds("ticker-previous-feed-word-agent:u1")
            .is_none(),
        "the old word is gone, not sliding away"
    );
}

const SETTLED_THEN_SENT: &str = "head-orb-sending";

#[gpui::test]
fn the_idle_reply_orb_flies_to_the_sent_prompts_line_and_lands_there(cx: &mut TestAppContext) {
    let idle = session(json!([
        { "role": "user", "id": "u1", "text": "First", "durationMs": 900,
          "turn": { "runId": "r1", "state": "settled", "dispatchedAt": 1 } },
        { "role": "assistant", "id": "a1", "text": "Done." }
    ]));
    let mut transcript = Transcript::default();
    transcript.sync_sent(&idle, crate::transcript::Sent::default());
    let (host, cx) = mount_host(transcript, cx);
    cx.update(|_, cx| cx.set_reduce_motion(false));
    host.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let footer = drawn(cx, "head-orb-idle");
    let sent = Arc::new(minicode_app_client::rules::session_turns::sent_turn(
        "c2",
        "Second",
        Vec::new(),
        None,
    ));
    host.update(cx, |host, cx| {
        host.transcript.sync_sent(
            &idle,
            crate::transcript::Sent {
                prompts: vec![sent],
                ..Default::default()
            },
        );
        cx.notify();
    });
    cx.run_until_parked();
    let leaving = drawn(cx, SETTLED_THEN_SENT);
    assert!(
        near(leaving.left(), footer.left()) && near(leaving.top(), footer.top()),
        "the orb leaves from the reply footer at {footer:?}, drawn at {leaving:?}"
    );
    cx.executor().advance_clock(HAND_OFF);
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let landed = drawn(cx, SETTLED_THEN_SENT);
    let line = drawn(cx, SENDING_LINE);
    assert!(
        landed.top() > footer.top() + px(10.) && landed.top() >= line.top(),
        "the orb lands on the sent prompt's line {line:?}, drawn at {landed:?}"
    );
}

#[test]
fn the_live_word_sweep_crosses_once_then_rests_out_of_sight_for_the_rest_of_its_loop() {
    assert!(
        shimmer_center(0.) < -0.2,
        "the band starts left of the word"
    );
    let pass: Vec<f32> = (0..=52)
        .map(|at| shimmer_center(at as f32 / 100.))
        .collect();
    assert!(
        pass.windows(2).all(|pair| pair[0] <= pair[1]),
        "one pass, left to right"
    );
    for at in 52..100 {
        assert!(
            shimmer_center(at as f32 / 100.) > 1.2,
            "at {at}% of the loop the band rests right of the word"
        );
    }
}

#[gpui::test]
fn a_sent_prompts_sending_line_keeps_the_working_subagents_beside_it(cx: &mut TestAppContext) {
    let idle = session(json!([
        { "role": "user", "id": "u1", "text": "First", "durationMs": 900,
          "turn": { "runId": "r1", "state": "settled", "dispatchedAt": 1 } },
        { "role": "assistant", "id": "a1", "text": "Done." }
    ]));
    let sent = Arc::new(minicode_app_client::rules::session_turns::sent_turn(
        "c2",
        "Second",
        Vec::new(),
        None,
    ));
    let mut transcript = Transcript::default();
    transcript.set_head_agents(vec![agent("worker", OrbState::Working)]);
    transcript.sync_sent(
        &idle,
        crate::transcript::Sent {
            prompts: vec![sent],
            ..Default::default()
        },
    );
    let (host, cx) = mount_host(transcript, cx);
    host.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    let line = drawn(cx, SENDING_LINE);
    let agents = drawn(cx, AGENTS_HEAD);
    assert!(
        agents.top() >= line.top() && agents.bottom() <= line.bottom(),
        "the subagents row {agents:?} stays on the Sending line {line:?}"
    );
}

#[test]
fn an_agent_on_the_line_waiting_on_a_question_draws_question_and_an_approval_attention() {
    let asking = HeadAgent {
        question: true,
        ..agent("asks", OrbState::Attention)
    };
    assert_eq!(asking.orb(), OrbState::Question);
    assert_eq!(
        agent("approves", OrbState::Attention).orb(),
        OrbState::Attention
    );
    assert_eq!(agent("fails", OrbState::Error).orb(), OrbState::Error);
}

#[test]
fn a_remote_sessions_rail_row_tab_and_feed_key_their_loop_by_one_id() {
    let scoped = crate::scope::Scope {
        env: Some("m2".into()),
    }
    .id("s1");
    assert_ne!(scoped, "s1", "a remote row id is scoped by its machine");
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([
        { "role": "user", "id": "u1", "text": "Go" }
    ])));
    assert_eq!(phase_key(&scoped), transcript.session_id);
    assert_eq!(phase_key("s1"), transcript.session_id);
}
