use super::*;

type Opened = Rc<RefCell<Vec<String>>>;

fn mount_simple_with<'a>(
    host_session: &HostSession,
    cx: &'a mut TestAppContext,
) -> (Opened, Entity<Host>, &'a mut VisualTestContext) {
    let opened = Opened::default();
    let heard = opened.clone();
    let mut transcript = Transcript::default();
    transcript.set_open_history(Rc::new(move |turn, _, _, _| {
        heard.borrow_mut().push(turn.to_owned())
    }));
    transcript.sync(host_session);
    let (host, cx) = mount_host(transcript, cx);
    host.update(cx, |_, cx| cx.notify());
    cx.run_until_parked();
    (opened, host, cx)
}

fn mount_simple<'a>(
    host_session: &HostSession,
    cx: &'a mut TestAppContext,
) -> &'a mut VisualTestContext {
    mount_simple_with(host_session, cx).2
}

fn row_keys(host: &Entity<Host>, cx: &mut VisualTestContext) -> Vec<String> {
    host.read_with(cx, |host, _| {
        host.transcript
            .feed()
            .rows()
            .iter()
            .map(|row| row.key.clone())
            .collect()
    })
}

fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> gpui::Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"))
}

fn within(inner: gpui::Bounds<Pixels>, outer: gpui::Bounds<Pixels>) -> bool {
    inner.left() >= outer.left()
        && inner.right() <= outer.right()
        && inner.top() >= outer.top()
        && inner.bottom() <= outer.bottom()
}

fn two_settled_turns() -> HostSession {
    session(json!([
        { "role": "user", "id": "u1", "text": "Fix the theme", "durationMs": 9000,
          "startedAt": NINE_AM_UTC, "turn": { "runId": "r1", "state": "settled", "dispatchedAt": 1 } },
        { "role": "reasoning", "id": "r1", "text": "Where is the theme?" },
        { "role": "tool", "id": "t1", "title": "Bash", "kind": "execute", "status": "completed",
          "preview": { "kind": "shell", "command": "pnpm test" } },
        { "role": "assistant", "id": "a1", "text": "Fixed." },
        { "role": "user", "id": "u2", "text": "", "durationMs": 9000, "startedAt": NINE_AM_UTC,
          "wake": { "reason": "background", "summary": "Background command finished" },
          "turn": { "runId": "r2", "state": "settled", "dispatchedAt": 2 } },
        { "role": "tool", "id": "t2", "title": "Read", "kind": "read", "status": "completed",
          "preview": { "kind": "read", "path": "/tmp/p1/src/theme.ts" } },
        { "role": "system", "id": "s1", "text": "Compacting the context" },
        { "role": "system", "id": "e1", "text": "Overloaded, retrying", "notice": "error" },
        { "role": "assistant", "id": "a2", "text": "All green." }
    ]))
}

fn turn_with_report_steers() -> HostSession {
    let report = |id: &str| {
        json!({
            "role": "user", "id": id, "text": "Child session finished",
            "agentMessages": [{ "version": 1, "kind": "outcome", "status": "settled",
                "from": id, "to": "s1", "body": "Child session finished" }]
        })
    };
    session(json!([
        { "role": "user", "id": "u1", "text": "Check the theme",
          "durationMs": 4_136_000, "startedAt": NINE_AM_UTC + 39_844_000,
          "turn": { "runId": "r1", "state": "settled", "dispatchedAt": NINE_AM_UTC } },
        { "role": "assistant", "id": "p1", "text": "I checked the theme." },
        report("r1"),
        { "role": "reasoning", "id": "thinking", "text": "Check the palette tests" },
        { "role": "tool", "id": "t1", "title": "Bash", "kind": "execute", "status": "completed",
          "preview": { "kind": "shell", "command": "pnpm test", "output": "Tests passed" } },
        report("r2"),
        { "role": "tool", "id": "t2", "title": "Read", "kind": "read", "status": "completed",
          "preview": { "kind": "read", "path": "/tmp/p1/src/theme.ts" } },
        report("r3"),
        { "role": "assistant", "id": "p2", "text": "I checked the icons too." },
        report("r4"),
        { "role": "reasoning", "id": "wrap-up", "text": "Summarize the result" },
        { "role": "assistant", "id": "a1", "text": "The theme and icons passed." }
    ]))
}

#[gpui::test]
fn a_turn_with_report_steers_draws_only_one_footer(app: &mut TestAppContext) {
    let (opened, host, cx) = mount_simple_with(&turn_with_report_steers(), app);
    for (before, after) in [("reply-p1", "reply-p2"), ("reply-p2", "reply-a1")] {
        assert!(drawn(cx, before).bottom() <= drawn(cx, after).top());
    }
    let tails = [
        "turn-foot-agent:u1",
        "turn-foot-agent:r1",
        "turn-foot-agent:r2",
        "turn-foot-agent:r3",
        "turn-foot-agent:r4",
    ];
    let visible = tails
        .into_iter()
        .filter(|selector| cx.debug_bounds(selector).is_some())
        .collect::<Vec<_>>();
    assert_eq!(visible, ["turn-foot-agent:r4"]);
    assert!(drawn(cx, "reply-a1").bottom() <= drawn(cx, tails[4]).top());
    let stride = drawn(cx, "bubble-user:r2").top() - drawn(cx, "bubble-user:r1").top();
    assert_eq!(
        drawn(cx, "bubble-user:r3").top() - drawn(cx, "bubble-user:r2").top(),
        stride
    );
    assert_eq!(
        drawn(cx, "reply-p2").top() - drawn(cx, "reply-p1").bottom(),
        drawn(cx, "reply-a1").top() - drawn(cx, "reply-p2").bottom() + stride * 2.,
        "the two tool-only segments take no vertical space in the feed"
    );
    assert!(cx.debug_bounds("turn-time-agent:r4").is_some());
    drawn(cx, "turn-note-agent:r4");
    let copy = drawn(cx, "turn-copy-agent:r4");
    cx.simulate_click(copy.center(), Modifiers::none());
    host.read_with(cx, |host, _| {
        assert_eq!(
            &*host.seen.turn_copies.borrow(),
            &[(
                "agent:r4".into(),
                "I checked the theme.\n\nI checked the icons too.\n\nThe theme and icons passed."
                    .into()
            )]
        );
    });

    let worked = drawn(cx, "worked-for-agent:r4");
    cx.simulate_click(worked.center(), Modifiers::none());
    assert_eq!(&*opened.borrow(), &["agent:r4"]);
    host.update(cx, |host, cx| {
        let focus = minicode_ui::focus::ButtonFocus::new(cx);
        host.transcript.toggle_history("agent:r4", focus);
        host.history = true;
        cx.notify();
    });
    cx.run_until_parked();
    drawn(cx, "tool-t2");
    drawn(cx, "reply-p1");
    drawn(cx, "reply-p2");
    drawn(cx, "reply-a1");
    host.update(cx, |host, cx| {
        assert!(host.transcript.find_in_history("t1").is_some());
        assert_eq!(host.transcript.history_turn(), Some("agent:r4"));
        cx.notify();
    });
    cx.run_until_parked();
    drawn(cx, "tool-t1");
    drawn(cx, "tool-t1-output");
}

#[gpui::test]
fn a_visible_steer_after_the_last_prose_keeps_the_turns_worked_for_control(
    app: &mut TestAppContext,
) {
    let steered = session(json!([
        { "role": "user", "id": "u1", "text": "Check the theme",
          "durationMs": 6000, "startedAt": NINE_AM_UTC,
          "turn": { "runId": "r1", "state": "settled", "dispatchedAt": NINE_AM_UTC } },
        { "role": "assistant", "id": "p1", "text": "The theme passed." },
        { "role": "user", "id": "u2", "text": "Keep the palette." }
    ]));
    let (opened, _, cx) = mount_simple_with(&steered, app);
    let steer = drawn(cx, "bubble-user:u2");
    assert!(drawn(cx, "reply-p1").bottom() <= steer.top());
    assert!(steer.bottom() <= drawn(cx, "turn-foot-agent:u2").top());
    assert!(cx.debug_bounds("no-reply-agent:u2").is_none());
    let worked = drawn(cx, "worked-for-agent:u2");
    cx.simulate_click(worked.center(), Modifiers::none());
    assert_eq!(&*opened.borrow(), &["agent:u2"]);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "off-screen steered transcript and Work log; set TURN_FOOT_CAPTURE_OUT"]
fn capture_steered_turn_footer() {
    struct Pane {
        chat: Entity<Host>,
        theme: Theme,
    }

    impl Render for Pane {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().bg(self.theme.bg).child(self.chat.clone())
        }
    }

    let out = std::path::PathBuf::from(
        std::env::var_os("TURN_FOOT_CAPTURE_OUT").expect("capture output"),
    );
    std::fs::create_dir_all(&out).expect("capture directory");
    for (name, history) in [("feed", false), ("work-log", true)] {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
        capture.app().update(|cx| {
            cx.set_global(theme);
            cx.set_reduce_motion(true);
            minicode_ui::screenshot::enter_capture_mode(cx);
        });
        capture.open(gpui::WindowAppearance::Dark, move |_, cx| {
            let mut transcript = Transcript::default();
            transcript.sync(&turn_with_report_steers());
            transcript.set_open_history(Rc::new(|_, _, _, _| {}));
            if history {
                assert!(transcript.find_in_history("t1").is_some());
            }
            let chat = cx.new(|_| Host {
                history,
                ..Host::new(transcript)
            });
            Pane { chat, theme }
        });
        capture.settle(name);
        capture.save_png(&out.join(format!("steered-turn-{name}.png")));
    }
}

#[gpui::test]
fn the_feed_draws_no_head_work_wake_or_status_line_and_keeps_errors(cx: &mut TestAppContext) {
    let cx = mount_simple(&two_settled_turns(), cx);
    for gone in [
        "work-line-agent:u1",
        "work-line-agent:u2",
        "head-pill",
        "row-r1",
        "tool-t1",
        "tool-t2",
        "wake-agent:u2",
        "notice-agent:u2-1",
    ] {
        assert!(cx.debug_bounds(gone).is_none(), "{gone} is not drawn");
    }
    assert!(cx.debug_bounds("reply-a1").is_some());
    assert!(cx.debug_bounds("reply-a2").is_some());
    let error = drawn(cx, "notice-agent:u2-0");
    assert!(error.bottom() <= drawn(cx, "reply-a2").top());
}

#[gpui::test]
fn the_last_footer_leads_with_the_orb_and_opens_the_turns_history_instead_of_naming_the_model(
    cx: &mut TestAppContext,
) {
    let (opened, _, cx) = mount_simple_with(&two_settled_turns(), cx);
    let (orb, last, earlier) = (
        drawn(cx, "head-orb"),
        drawn(cx, "turn-foot-agent:u2"),
        drawn(cx, "turn-foot-agent:u1"),
    );
    assert!(within(orb, last), "{orb:?} in the last footer {last:?}");
    assert_eq!(orb.size.width, px(FEED_ORB));
    let reply = drawn(cx, "reply-a2");
    assert_eq!(
        orb.left(),
        reply.left() + px(REPLY_PAD_X),
        "the orb starts at the reply text's left edge, with no gutter"
    );
    assert_eq!(
        reply.left(),
        drawn(cx, "reply-a1").left(),
        "no reply is indented for the orb"
    );
    let (copy, worked) = (
        drawn(cx, "turn-copy-agent:u2"),
        drawn(cx, "worked-for-agent:u2"),
    );
    assert!(orb.right() < copy.left() && copy.right() < worked.left());
    assert!(within(worked, last));
    assert!(
        within(drawn(cx, "worked-for-agent:u1"), earlier),
        "every turn's footer opens its history"
    );
    assert_eq!(
        earlier.size.height, last.size.height,
        "every footer keeps the orb's height"
    );
    cx.simulate_click(worked.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(*opened.borrow(), ["agent:u2"]);
}

#[gpui::test]
fn a_running_turns_live_line_opens_its_history_and_leaves_the_work_out_of_the_feed(
    cx: &mut TestAppContext,
) {
    let (opened, _, cx) = mount_simple_with(&worked("running", json!([])), cx);
    let (line, reply) = (drawn(cx, LIVE_LINE), drawn(cx, "reply-a1"));
    assert!(
        reply.bottom() <= line.top(),
        "the line follows the newest reply"
    );
    let orb = drawn(cx, "head-orb");
    assert!(within(orb, line));
    assert_eq!(orb.left(), reply.left() + px(REPLY_PAD_X));
    for gone in ["work-line-agent:u1", "tool-t1", "tool-t3"] {
        assert!(cx.debug_bounds(gone).is_none(), "{gone} is not in the feed");
    }
    let opener = drawn(cx, "feed-live-open-agent:u1");
    assert!(
        within(orb, opener),
        "the orb and its word open the history together"
    );
    cx.simulate_click(opener.center(), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(*opened.borrow(), ["agent:u1"]);
    assert!(
        cx.debug_bounds("work-details-agent:u1").is_none(),
        "the work opens beside the feed, not under the line"
    );
}

#[gpui::test]
fn the_live_line_and_the_footer_that_replaces_it_take_the_same_height(cx: &mut TestAppContext) {
    let running = {
        let cx = mount_simple(&worked("running", json!([])), cx);
        drawn(cx, LIVE_LINE).size.height
    };
    let settled = {
        let cx = mount_simple(&worked("settled", json!([])), cx);
        drawn(cx, "turn-foot-agent:u1").size.height
    };
    assert_eq!(running, settled);
}

fn head_orb_paint(cx: &mut VisualTestContext) -> (gpui::Bounds<Pixels>, gpui::Bounds<Pixels>) {
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(3));
    cx.run_until_parked();
    let held = drawn(cx, "head-orb");
    let painted = cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_quads()
            .iter()
            .map(|quad| {
                gpui::Bounds::new(
                    gpui::point(
                        px(quad.bounds.origin.x.0 / scale),
                        px(quad.bounds.origin.y.0 / scale),
                    ),
                    gpui::size(
                        px(quad.bounds.size.width.0 / scale),
                        px(quad.bounds.size.height.0 / scale),
                    ),
                )
            })
            .filter(|quad| within(*quad, held))
            .reduce(|a, b| a.union(&b))
            .expect("the head orb paints its dots")
    });
    (held, painted)
}

#[gpui::test]
fn the_head_orb_rests_at_18_pt_when_idle_and_works_at_25_5_in_the_same_box(
    cx: &mut TestAppContext,
) {
    assert_eq!(FEED_ORB, 25.5);
    assert_eq!(crate::transcript::simple::FEED_ORB_AT_REST, 18.);
    let (idle_box, idle) = {
        let cx = mount_simple(&worked("settled", json!([])), cx);
        head_orb_paint(cx)
    };
    let (working_box, working) = {
        let cx = mount_simple(&worked("running", json!([])), cx);
        head_orb_paint(cx)
    };
    let full = gpui::size(px(FEED_ORB), px(FEED_ORB));
    let at_rest = px(crate::transcript::simple::FEED_ORB_AT_REST);
    assert_eq!((idle_box.size, working_box.size), (full, full));
    let rest = gpui::Bounds::centered_at(idle_box.center(), gpui::size(at_rest, at_rest));
    assert!(
        within(idle, rest),
        "an idle head paints {idle:?} inside its 18 pt square {rest:?}"
    );
    assert!(
        working.size.height > at_rest,
        "a working head paints at its full 25.5 pt: {working:?}"
    );
    let theme = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    let inks = minicode_ui::orb::Inks::from_theme(&theme);
    let matrix_large = minicode_ui::orb::prims_for(
        minicode_ui::OrbFamily::Matrix,
        minicode_ui::orb::OrbMotion::State(minicode_ui::OrbState::Working),
        minicode_ui::orb::OrbTier::Large,
        f64::from(FEED_ORB),
        1.1,
        5.,
        &inks,
    );
    assert!(
        matrix_large.dots.len() >= 49,
        "25.5 px Large feed orb keeps 7x7 Matrix grid, got {} dots",
        matrix_large.dots.len()
    );
}

#[gpui::test]
fn a_sent_prompt_waits_on_a_sending_line_below_it(cx: &mut TestAppContext) {
    let sending = session(json!([
        { "role": "user", "id": "u1", "text": "First", "durationMs": 900,
          "turn": { "runId": "r1", "state": "settled", "dispatchedAt": 1 } },
        { "role": "assistant", "id": "a1", "text": "Done." },
        { "role": "user", "id": "u2", "text": "Second",
          "turn": { "runId": "r2", "state": "submitted", "dispatchedAt": 2 } }
    ]));
    let cx = mount_simple(&sending, cx);
    let line = drawn(cx, SENDING_LINE);
    assert!(drawn(cx, "bubble-user:u2").bottom() <= line.top());
    assert!(within(drawn(cx, "head-orb-sending"), line));
    assert!(
        !within(drawn(cx, "head-orb"), drawn(cx, "turn-foot-agent:u1")),
        "the previous reply gave the orb away"
    );
}

#[test]
fn a_background_word_drops_the_command_titles_and_its_orb_says_background() {
    let status = WorkStatus {
        key: "background".to_owned(),
        label: "Background command \u{b7} Run the C-ALL gate\u{2026}".to_owned(),
        live: true,
        wave: true,
    };
    assert_eq!(
        crate::transcript::simple::simple_ticked(&Ticked::still(&status))
            .current
            .label,
        "Background command\u{2026}"
    );
}

fn live_on(key: &str) -> WorkStatus {
    WorkStatus {
        key: key.to_owned(),
        label: String::new(),
        live: true,
        wave: true,
    }
}

#[test]
fn every_harness_live_signal_keeps_the_orb_and_both_feed_words_together() {
    use crate::transcript::simple::{Signals, feed_orb, simple_ticked};
    use minicode_ui::OrbState;

    let cases = [
        (
            json!({"role":"reasoning","id":"signal","text":"Thinking","streaming":true}),
            OrbState::Thinking,
            "Thinking…",
        ),
        (
            json!({"role":"assistant","id":"signal","text":"Writing","streaming":true}),
            OrbState::Writing,
            "Writing…",
        ),
        (
            json!({"role":"tool","id":"signal","title":"Read","kind":"read","status":"in_progress"}),
            OrbState::Reading,
            "Reading file…",
        ),
        (
            json!({"role":"tool","id":"signal","title":"Grep","kind":"search","status":"in_progress"}),
            OrbState::Exploring,
            "Exploring project…",
        ),
        (
            json!({"role":"tool","id":"signal","title":"Edit","kind":"edit","status":"in_progress"}),
            OrbState::Editing,
            "Editing file…",
        ),
        (
            json!({"role":"tool","id":"signal","title":"Bash","kind":"execute","status":"in_progress"}),
            OrbState::Running,
            "Running command…",
        ),
        (
            json!({"role":"tool","id":"signal","title":"WebSearch","kind":"web_search","status":"in_progress"}),
            OrbState::Web,
            "Searching the web…",
        ),
        (
            json!({"role":"tool","id":"signal","title":"Task","kind":"agent","status":"in_progress"}),
            OrbState::Agents,
            "Running agent…",
        ),
        (
            json!({"role":"tool","id":"signal","title":"mcp__linear__list","kind":"other","status":"in_progress"}),
            OrbState::Tool,
            "Using mcp__linear__list…",
        ),
        (
            json!({"role":"tool","id":"signal","title":"Skill","kind":"skill","status":"in_progress"}),
            OrbState::Tool,
            "Using Skill…",
        ),
        (
            json!({"role":"tool","id":"signal","title":"TodoWrite","kind":"tasks","status":"in_progress"}),
            OrbState::Tool,
            "Updating tasks…",
        ),
        (
            json!({"role":"tool","id":"signal","title":"view_image","kind":"view_image","status":"in_progress"}),
            OrbState::Reading,
            "Viewing image…",
        ),
        (
            json!({"role":"tool","id":"signal","title":"WebSearch","kind":"search","status":"in_progress"}),
            OrbState::Web,
            "Searching the web…",
        ),
        (
            json!({"role":"tool","id":"signal","title":"Search the web for Rust","kind":"search","status":"in_progress"}),
            OrbState::Web,
            "Searching the web…",
        ),
        (
            json!({"role":"tool","id":"signal","title":"Bash","kind":"execute","status":"running","background":true}),
            OrbState::BackgroundCommand,
            "Running in background…",
        ),
        (
            json!({"role":"system","id":"signal","text":"Compacting context…"}),
            OrbState::Compacting,
            "Compacting context…",
        ),
        (
            json!({"role":"system","id":"signal","text":"Retrying in 5s (attempt 2)"}),
            OrbState::Retry,
            "Retrying…",
        ),
        (
            json!({"role":"system","id":"signal","text":"Rate limit reached"}),
            OrbState::Limit,
            "Rate limited…",
        ),
        (
            json!({"role":"system","id":"signal","text":"Authentication required","authRequired":true,"notice":"error"}),
            OrbState::Error,
            "Error…",
        ),
    ];
    for harness in ["claude", "codex", "pi", "opencode"] {
        for (block, state, word) in &cases {
            let mut host = worked("running", json!([block]));
            host.session.harness =
                serde_json::from_value(json!(harness)).expect("a known harness id");
            let turn = agent_turns(&host).remove(0);
            let drawn = Drawn::of(&turn, 0);
            let detailed = work_status_of(&turn, None, &drawn);
            let simple = simple_ticked(&Ticked::still(&detailed));
            assert_eq!(&detailed.label, word, "{harness} {block}");
            assert_eq!(&simple.current.label, word, "{harness} {block}");
            assert_eq!(
                feed_orb(OrbState::Working, &detailed, &turn, Signals::default()),
                *state,
                "{harness} {block}"
            );
        }
        let mut host = worked(
            "running",
            json!([
                {"role":"system","id":"compact","text":"Compacting context…"},
                {"role":"tool","id":"newer","title":"WebSearch","kind":"web_search","status":"in_progress"}
            ]),
        );
        host.session.harness = serde_json::from_value(json!(harness)).expect("a known harness id");
        let turn = agent_turns(&host).remove(0);
        let status = work_status_of(&turn, None, &Drawn::of(&turn, 0));
        assert_eq!(
            status.label, "Searching the web…",
            "{harness}: newer signal wins"
        );
        assert_eq!(
            feed_orb(OrbState::Working, &status, &turn, Signals::default()),
            OrbState::Web
        );
    }
}

#[gpui::test]
fn the_detailed_reply_head_holds_compaction_before_showing_newer_web_work(cx: &mut TestAppContext) {
    let compact = json!({"role":"system","id":"compact","text":"Compacting context…"});
    let mut transcript = Transcript::default();
    transcript.sync(&worked("running", json!([compact])));
    let (host, cx) = mount_host(transcript, cx);
    assert!(cx.debug_bounds("head-orb-compacting").is_some());
    host.update(cx, |host, cx| {
        host.transcript.sync(&worked(
            "running",
            json!([
                {"role":"system","id":"compact","text":"Compacting context…"},
                {"role":"tool","id":"web","title":"WebSearch","kind":"web","status":"in_progress"}
            ]),
        ));
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("head-orb-compacting").is_some());
    assert!(cx.debug_bounds("head-orb-web").is_none());
    cx.executor()
        .advance_clock(minicode_ui::orb::hold::STATUS_HOLD);
    cx.run_until_parked();
    assert!(cx.debug_bounds("head-orb-web").is_some());
}

#[test]
fn the_feed_orb_follows_what_the_live_turn_is_doing() {
    use crate::transcript::simple::{Signals, feed_orb};
    use minicode_ui::OrbState;
    let turn = agent_turns(&worked(
        "running",
        json!([
            { "role": "tool", "id": "t4", "title": "Bash", "kind": "execute", "status": "in_progress",
              "preview": { "kind": "shell", "command": "pnpm check" } },
            { "role": "tool", "id": "t5", "title": "WebSearch", "kind": "fetch", "status": "in_progress" },
            { "role": "tool", "id": "t6", "title": "Task", "kind": "task", "status": "in_progress" },
            { "role": "tool", "id": "t7", "title": "mcp__linear__list", "kind": "other", "status": "in_progress" }
        ]),
    ))
    .remove(0);
    let working = |key: &str| feed_orb(OrbState::Working, &live_on(key), &turn, Signals::default());
    assert_eq!(working("r1"), OrbState::Thinking);
    for completed in ["a1", "t1", "t2", "t3"] {
        assert_eq!(working(completed), OrbState::Working);
    }
    assert_eq!(working("t4"), OrbState::Running);
    assert_eq!(working("t5"), OrbState::Web);
    assert_eq!(working("t6"), OrbState::Agents);
    assert_eq!(working("t7"), OrbState::Tool);
    assert_eq!(working("background"), OrbState::BackgroundCommand);
    assert_eq!(working("background-agents"), OrbState::Agents);
    let settled = |key: &str| {
        feed_orb(
            OrbState::Background,
            &live_on(key),
            &turn,
            Signals::default(),
        )
    };
    assert_eq!(settled("background"), OrbState::BackgroundCommand);
    assert_eq!(settled("background-agents"), OrbState::Agents);
    assert_eq!(
        feed_orb(
            OrbState::Attention,
            &live_on("question"),
            &turn,
            Signals::default()
        ),
        OrbState::Question
    );
    assert_eq!(
        feed_orb(
            OrbState::Attention,
            &live_on("approval:t4"),
            &turn,
            Signals::default()
        ),
        OrbState::Attention
    );
    let reconnecting = Signals {
        reconnecting: true,
        limited: false,
    };
    assert_eq!(
        feed_orb(OrbState::Working, &live_on("t4"), &turn, reconnecting),
        OrbState::Reconnect
    );
}

#[test]
fn the_feed_orb_tells_a_stop_an_interrupt_a_limit_and_a_failure_apart() {
    use crate::transcript::simple::{Signals, feed_orb};
    use minicode_ui::OrbState;
    let idle = live_on("summary");
    let ended = |state: &str, tail: Value| agent_turns(&worked(state, tail)).remove(0);
    let stopped = ended("stopped", json!([]));
    let interrupted = ended(
        "stopped",
        json!([{ "role": "system", "id": "i1", "text": "Stopped by you.", "notice": "interrupt" }]),
    );
    let quiet = Signals::default();
    assert_eq!(
        feed_orb(OrbState::Idle, &idle, &stopped, quiet),
        OrbState::Stopped
    );
    assert_eq!(
        feed_orb(OrbState::Idle, &idle, &interrupted, quiet),
        OrbState::Interrupted
    );
    let failed = ended("failed", json!([]));
    assert_eq!(
        feed_orb(OrbState::Error, &idle, &failed, quiet),
        OrbState::Error
    );
    let limited = Signals {
        reconnecting: false,
        limited: true,
    };
    assert_eq!(
        feed_orb(OrbState::Error, &idle, &failed, limited),
        OrbState::Limit
    );
    let settled = ended("settled", json!([]));
    assert_eq!(
        feed_orb(OrbState::Done, &idle, &settled, quiet),
        OrbState::Done
    );
}

#[gpui::test]
fn each_turn_keeps_only_its_newest_message_and_takes_no_rows_for_the_rest(cx: &mut TestAppContext) {
    let (_, host, cx) = mount_simple_with(
        &worked(
            "settled",
            json!([
                { "role": "tasks", "id": "k1", "text": "Plan",
                  "items": [{ "id": "i1", "text": "Fix the theme", "status": "completed" }] },
                { "role": "assistant", "id": "a2", "text": "Fixed and tested." }
            ]),
        ),
        cx,
    );
    assert_eq!(
        row_keys(&host, cx),
        ["user:u1", "agent:u1#4", "agent:u1#tail"],
        "only the final reply and the turn's tail take rows"
    );
    assert!(cx.debug_bounds("reply-a2").is_some());
    assert!(
        cx.debug_bounds("reply-a1").is_none(),
        "earlier commentary moves to the history"
    );
}

#[gpui::test]
fn a_turn_that_only_used_tools_offers_no_copy_or_note_but_opens_its_history(
    cx: &mut TestAppContext,
) {
    let tools_only = session(json!([
        { "role": "user", "id": "u1", "text": "Run the gate", "durationMs": 4000,
          "startedAt": NINE_AM_UTC, "turn": { "runId": "r1", "state": "settled", "dispatchedAt": 1 } },
        { "role": "reasoning", "id": "r1", "text": "Run it." },
        { "role": "tool", "id": "t1", "title": "Bash", "kind": "execute", "status": "completed",
          "preview": { "kind": "shell", "command": "scripts/gate.sh" } }
    ]));
    let cx = mount_simple(&tools_only, cx);
    let foot = drawn(cx, "turn-foot-agent:u1");
    assert!(cx.debug_bounds("turn-copy-agent:u1").is_none());
    assert!(cx.debug_bounds("turn-note-agent:u1").is_none());
    assert!(within(drawn(cx, "worked-for-agent:u1"), foot));
    assert!(within(drawn(cx, "head-orb"), foot));
}

#[gpui::test]
fn a_turn_that_only_replied_still_opens_its_history(cx: &mut TestAppContext) {
    let replied = session(json!([
        { "role": "user", "id": "u1", "text": "Say hello", "durationMs": 2000,
          "startedAt": NINE_AM_UTC, "turn": { "runId": "r1", "state": "settled", "dispatchedAt": 1 } },
        { "role": "assistant", "id": "a1", "text": "Hello." }
    ]));
    let (opened, _, cx) = mount_simple_with(&replied, cx);
    let worked_for = drawn(cx, "worked-for-agent:u1").center();
    cx.simulate_click(worked_for, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(*opened.borrow(), ["agent:u1"]);
}

#[gpui::test]
fn a_stopped_turn_ends_on_a_stopped_line_that_holds_the_orb_and_continue(cx: &mut TestAppContext) {
    let cx = mount_simple(&worked("stopped", json!([])), cx);
    let (foot, end) = (drawn(cx, "turn-foot-agent:u1"), drawn(cx, END_LINE));
    assert!(
        foot.bottom() <= end.top(),
        "the stopped line closes the turn"
    );
    assert!(within(drawn(cx, "head-orb-stopped"), end));
    assert!(within(drawn(cx, "continue-agent:u1"), end));
}

#[gpui::test]
fn a_failed_turn_ends_on_its_failure_card_instead_of_an_error_row(cx: &mut TestAppContext) {
    let failed = session(json!([
        { "role": "user", "id": "u1", "text": "Build it", "durationMs": 5000,
          "startedAt": NINE_AM_UTC,
          "turn": { "runId": "r1", "state": "failed", "dispatchedAt": 1, "error": "The turn failed" } },
        { "role": "assistant", "id": "a1", "text": "Starting the build." },
        { "role": "tool", "id": "t1", "title": "Bash", "kind": "execute", "status": "completed",
          "preview": { "kind": "shell", "command": "cargo build" } },
        { "role": "system", "id": "e1", "text": "API Error: 529 Overloaded.", "notice": "error" }
    ]));
    let cx = mount_simple(&failed, cx);
    let card = drawn(cx, "feed-failure-card-agent:u1");
    assert!(drawn(cx, "turn-foot-agent:u1").bottom() <= card.top());
    assert!(
        cx.debug_bounds("notice-agent:u1-0").is_none(),
        "the error is told once, on the card"
    );
    assert!(within(drawn(cx, "continue-agent:u1"), card));
    assert!(cx.debug_bounds("reply-a1").is_some());
}

#[gpui::test]
fn the_history_lists_every_item_of_the_turn_including_its_reply(cx: &mut TestAppContext) {
    let focus = cx.update(minicode_ui::focus::ButtonFocus::new);
    let mut transcript = Transcript::default();
    transcript.sync(&worked(
        "settled",
        json!([{ "role": "assistant", "id": "a2", "text": "All fixed." }]),
    ));
    let keys = |transcript: &Transcript| {
        transcript
            .history_feed()
            .rows()
            .iter()
            .map(|row| row.key.clone())
            .collect::<Vec<_>>()
    };
    assert!(transcript.toggle_history("agent:u1", focus.clone()));
    assert_eq!(
        keys(&transcript),
        ["agent:u1#0", "agent:u1#1", "agent:u1#2", "agent:u1#3"],
        "the thought, the commentary, the edit and the final reply"
    );
    assert!(
        !transcript.toggle_history("agent:u1", focus.clone()),
        "the open turn's Worked for closes it"
    );
    assert_eq!(transcript.history_turn(), None);
    transcript.sync(&two_settled_turns());
    assert!(transcript.toggle_history("agent:u1", focus.clone()));
    assert!(transcript.toggle_history("agent:u2", focus.clone()));
    assert_eq!(
        transcript.history_turn(),
        Some("agent:u2"),
        "another turn's history replaces the open one"
    );
    assert_eq!(
        keys(&transcript),
        ["agent:u2#0", "agent:u2#1", "agent:u2#2"]
    );
    transcript.sync(&asked_and_answered("Hello"));
    assert!(
        !transcript.sync_history(),
        "a history whose turn is gone asks to close"
    );
    transcript.sync(&worked(
        "running",
        json!([{ "role": "assistant", "id": "a2", "text": "Fixing the" }]),
    ));
    assert!(transcript.toggle_history("agent:u1", focus));
    assert_eq!(
        keys(&transcript).last().map(String::as_str),
        Some("agent:u1#3"),
        "a streaming reply is in the history while it is written"
    );
}

fn long_measured_turns() -> HostSession {
    session(json!([
        { "role": "user", "id": "u1", "text": "Fix the theme", "durationMs": 9000,
          "startedAt": NINE_AM_UTC, "turn": { "runId": "r1", "state": "settled", "dispatchedAt": 1 } },
        { "role": "tool", "id": "t1", "title": "Bash", "kind": "execute", "status": "completed",
          "preview": { "kind": "shell", "command": "pnpm test" } },
        { "role": "assistant", "id": "a1", "text": "Fixed." },
        { "role": "user", "id": "u2", "text": "Run the gate", "durationMs": 13_425_000,
          "startedAt": NINE_AM_UTC + 3_600_000,
          "turnMetrics": { "outputTokens": 6500, "cacheHitPercent": 82.4 },
          "turn": { "runId": "r2", "state": "settled", "dispatchedAt": 2 } },
        { "role": "tool", "id": "t2", "title": "Bash", "kind": "execute", "status": "completed",
          "preview": { "kind": "shell", "command": "pnpm check" } },
        { "role": "assistant", "id": "a2", "text": "All green." }
    ]))
}

fn footer_order(cx: &mut VisualTestContext, ids: Vec<String>) {
    let drawn: Vec<_> = ids
        .into_iter()
        .map(|id| {
            let id: &'static str = id.leak();
            let bounds = cx
                .debug_bounds(id)
                .unwrap_or_else(|| panic!("{id} is drawn"));
            assert!(bounds.size.width > px(0.), "{id} has a width: {bounds:?}");
            (id, bounds)
        })
        .collect();
    for pair in drawn.windows(2) {
        let ((before, left), (after, right)) = (pair[0], pair[1]);
        assert!(
            left.right() <= right.left(),
            "{before} {left:?} ends before {after} {right:?} starts"
        );
    }
}

#[gpui::test]
fn each_footer_lays_its_items_out_left_to_right_with_one_dot_between_groups(
    cx: &mut TestAppContext,
) {
    let cx = mount_simple(&long_measured_turns(), cx);
    let ids = |turn: &str, lead: &[&str]| -> Vec<String> {
        lead.iter()
            .map(|id| (*id).to_owned())
            .chain(
                [
                    "turn-copy",
                    "turn-note",
                    "turn-metrics",
                    "turn-dot-worked",
                    "worked-for",
                    "turn-dot-time",
                    "turn-time",
                ]
                .into_iter()
                .filter(|id| turn == "agent:u2" || *id != "turn-metrics")
                .map(|id| format!("{id}-{turn}")),
            )
            .collect()
    };
    footer_order(cx, ids("agent:u2", &["head-orb"]));
    footer_order(cx, ids("agent:u1", &[]));
    let roomy = drawn(cx, "worked-for-agent:u2");
    cx.simulate_resize(gpui::size(px(360.), px(640.)));
    cx.run_until_parked();
    footer_order(cx, ids("agent:u2", &["head-orb"]));
    let (last, time) = (
        drawn(cx, "turn-foot-agent:u2"),
        drawn(cx, "turn-time-agent:u2"),
    );
    assert!(
        within(time, last),
        "a narrow feed keeps the whole time inside the footer: {time:?} {last:?}"
    );
    assert!(
        drawn(cx, "worked-for-agent:u2").size.width < roomy.size.width,
        "Worked for gives up its room by truncating"
    );
}

#[gpui::test]
fn a_prompt_sent_after_an_idle_reply_animates_one_sending_line_under_the_prompt(
    cx: &mut TestAppContext,
) {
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
    assert!(drawn(cx, "bubble-user:c2").bottom() <= line.top());
    assert!(
        within(drawn(cx, "head-orb"), line),
        "the idle reply hands its orb to the sent prompt's line"
    );
}
