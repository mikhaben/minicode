use futures::channel::mpsc::{UnboundedReceiver, unbounded};
use gpui::{
    AppContext, Entity, Modifiers, ParentElement, Styled, TestAppContext, VisualTestContext,
};
use minicode_connection::minicode_protocol::sessions::{Block, TurnState};
use minicode_theme::MiniMode;

use crate::composer::{Composer, DraftStore};
use crate::conversation::Conversation;
use crate::live::tests::flows::{answered, running, send, until, user_texts, waiting_approval};
use crate::live::tests::mock_flow::{connect, serve};
use crate::live::{Command, Live, Sink, Status};

fn mounted<'a>(
    cx: &'a mut TestAppContext,
    live: &Entity<Live>,
) -> (Entity<Composer>, &'a mut VisualTestContext) {
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        crate::app::apply_theme(MiniMode::Night, cx);
    });
    let held = live.clone();
    let (composer, cx) = cx.add_window_view(move |window, cx| {
        let drafts = cx.new(|_| DraftStore::default());
        Composer::new(held, drafts, window, cx)
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (composer, cx)
}

fn drawn(cx: &mut VisualTestContext, selector: &'static str) -> bool {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.debug_bounds(selector).is_some()
}

fn last_turn(live: &Live) -> Option<TurnState> {
    live.home
        .as_ref()?
        .session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match &**block {
            Block::User(user) => user.turn.as_ref().map(|turn| turn.state),
            _ => None,
        })
}

#[gpui::test]
fn j3_2_enter_sends_and_shift_enter_does_not(cx: &mut TestAppContext) {
    let (_server, endpoint) = serve("home");
    let (live, _runtime) = connect(cx, endpoint);
    let (composer, cx) = mounted(cx, &live);
    cx.simulate_input("First");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("Second");
    cx.run_until_parked();
    assert_eq!(
        composer.read_with(cx, |composer, cx| composer.shown_text(cx)),
        "First\nSecond"
    );
    assert_eq!(
        live.read_with(cx, |live, _| user_texts(live, "First\nSecond")),
        0
    );
    cx.simulate_keystrokes("enter");
    until(cx, &live, "Enter sends both lines", |live| {
        (user_texts(live, "First\nSecond") == 1).then_some(())
    });
    assert_eq!(
        composer.read_with(cx, |composer, cx| composer.shown_text(cx)),
        ""
    );
}

#[gpui::test]
fn j2_3_stop_is_exclusive_to_running_and_cannot_later_become_done(cx: &mut TestAppContext) {
    let (_server, endpoint) = serve("approval");
    let (live, _runtime) = connect(cx, endpoint);
    let (_composer, cx) = mounted(cx, &live);
    assert!(!drawn(cx, "stop"), "an idle home offers no Stop");
    send(cx, &live, "Make the focused change");
    let request = until(cx, &live, "a pending approval", waiting_approval);
    live.update(cx, |live, cx| {
        live.approve(
            &request,
            minicode_connection::minicode_protocol::sessions::ApprovalDecision::Allow,
            cx,
        )
    });
    until(cx, &live, "the approved turn runs", |live| {
        running(live).then_some(())
    });
    let stop = {
        assert!(drawn(cx, "stop"), "a running turn offers Stop");
        cx.debug_bounds("stop").expect("the Stop button")
    };
    cx.simulate_click(stop.center(), Modifiers::none());
    until(cx, &live, "the stopped turn", |live| {
        (!running(live) && last_turn(live) == Some(TurnState::Stopped)).then_some(())
    });
    std::thread::sleep(std::time::Duration::from_secs(3));
    cx.run_until_parked();
    live.read_with(cx, |live, _| {
        assert_eq!(last_turn(live), Some(TurnState::Stopped));
        assert!(answered(live, "The focused change is complete.").is_none());
    });
    assert!(!drawn(cx, "stop"), "a stopped turn offers no Stop");
}

struct HomeScreen {
    conversation: Entity<Conversation>,
    composer: Entity<Composer>,
}

impl gpui::Render for HomeScreen {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                gpui::div()
                    .flex_1()
                    .overflow_hidden()
                    .child(self.conversation.clone()),
            )
            .child(self.composer.clone())
    }
}

fn home_screen(
    cx: &mut TestAppContext,
    turn: serde_json::Value,
    status: Status,
) -> (
    Entity<Live>,
    Entity<Composer>,
    UnboundedReceiver<Command>,
    &mut VisualTestContext,
) {
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        crate::app::apply_theme(MiniMode::Night, cx);
    });
    let (commands, receiver) = unbounded();
    let live = cx.new(|cx| Live::with_sink(Status::Connecting, Some(Sink::Recorded(commands)), cx));
    live.update(cx, |live, cx| {
        live.open_at("atlas");
        live.profile = Some(
            serde_json::from_value(serde_json::json!({
                "name": "Mini", "shape": "round", "color": "green", "tone": "brief",
                "onboarded": true, "updatedAt": 1,
                "home": { "sessionId": "home-1", "projectId": "home", "cwd": "/tmp/home" }
            }))
            .expect("a profile"),
        );
        live.home = Some(crate::conversation::tests::session(turn, None));
        live.follow_up = crate::live::FollowUp::Known(
            minicode_connection::minicode_protocol::settings::FollowUpBehavior::Queue,
        );
        live.status = status;
        cx.notify();
    });
    let held = live.clone();
    let (screen, cx) = cx.add_window_view(move |window, cx| HomeScreen {
        conversation: cx.new(|cx| Conversation::new(held.clone(), None, cx)),
        composer: cx.new(|cx| {
            let drafts = cx.new(|_| crate::composer::DraftStore::default());
            Composer::new(held, drafts, window, cx)
        }),
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let composer = screen.read_with(cx, |screen, _| screen.composer.clone());
    (live, composer, receiver, cx)
}

fn allow(cx: &mut VisualTestContext) {
    let allow = {
        assert!(
            drawn(cx, "r2-request-allow"),
            "the approval shows its Allow"
        );
        cx.debug_bounds("r2-request-allow")
            .expect("the Allow button")
    };
    cx.simulate_click(allow.center(), Modifiers::none());
    cx.run_until_parked();
}

fn a_dropped_home_answers_and_sends_nothing_but_keeps_typing_until_open(
    cx: &mut TestAppContext,
    dropped: Status,
) {
    let approval = serde_json::json!({"role": "tool", "id": "t1", "title": "Bash", "kind": "execute",
        "detail": "pnpm test", "approval": {"requestId": "r2"}});
    let queues = matches!(dropped, Status::Reconnecting { .. });
    let (live, composer, mut receiver, cx) = home_screen(cx, approval, dropped);
    cx.simulate_input("Keep my draft");
    cx.simulate_keystrokes("enter");
    allow(cx);
    assert!(receiver.try_recv().is_err(), "nothing reaches the machine");
    assert_eq!(
        live.read_with(cx, |live, _| live.requests.get("r2").cloned()),
        None
    );
    assert_eq!(
        composer.read_with(cx, |composer, cx| composer.shown_text(cx)),
        "Keep my draft"
    );
    live.update(cx, |live, cx| {
        live.status = Status::Open {
            generation: 1,
            environment: "atlas".into(),
        };
        cx.notify();
    });
    cx.run_until_parked();
    if queues {
        live.update(cx, |live, cx| {
            assert_eq!(live.waiting_message(), Some("Keep my draft"));
            let snapshot = serde_json::json!({ "kind": "snapshot", "value": live.home });
            live.simulate_session(serde_json::from_value(snapshot).expect("a fresh home"), cx);
        });
    } else {
        let send = cx.debug_bounds("send").expect("the Send button");
        cx.simulate_click(send.center(), Modifiers::none());
    }
    cx.run_until_parked();
    match receiver.try_recv() {
        Ok(Command::Send { text, .. }) => assert_eq!(text, "Keep my draft"),
        other => panic!("the kept draft sends once open, got {other:?}"),
    }
    allow(cx);
    assert!(
        matches!(receiver.try_recv(), Ok(Command::Approve { request_id, .. }) if request_id == "r2")
    );
}

#[gpui::test]
fn j1_2_reconnecting_answers_and_sends_nothing_but_keeps_typing_until_open(
    cx: &mut TestAppContext,
) {
    a_dropped_home_answers_and_sends_nothing_but_keeps_typing_until_open(
        cx,
        Status::Reconnecting {
            attempt: 1,
            message: "lost".into(),
        },
    );
}

#[gpui::test]
fn j1_2_offline_answers_and_sends_nothing_but_keeps_typing_until_open(cx: &mut TestAppContext) {
    a_dropped_home_answers_and_sends_nothing_but_keeps_typing_until_open(
        cx,
        Status::Failed {
            reason: "environment_offline".into(),
            message: "Atlas is offline".into(),
        },
    );
}

fn click_drawn(cx: &mut VisualTestContext, selector: &'static str) {
    assert!(drawn(cx, selector), "{selector} is drawn");
    let bounds = cx.debug_bounds(selector).expect("drawn bounds");
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn j4_2_a_question_is_answered_once_and_its_buttons_leave_when_the_machine_takes_it(
    cx: &mut TestAppContext,
) {
    let reply = serde_json::json!({"role": "assistant", "id": "b1", "text": "Which one?"});
    let open = Status::Open {
        generation: 1,
        environment: "atlas".into(),
    };
    let (live, _composer, mut receiver, cx) = home_screen(cx, reply, open);
    click_drawn(cx, "q-request-option-a");
    click_drawn(cx, "q-request-continue");
    click_drawn(cx, "q-request-continue");
    let mut answers = Vec::new();
    while let Ok(command) = receiver.try_recv() {
        if let Command::Answer { request_id, .. } = command {
            answers.push(request_id);
        }
    }
    assert_eq!(answers, ["q"], "a double press answers once");
    live.update(cx, |live, cx| {
        if let Some(home) = live.home.as_mut() {
            home.session.pending_question = None;
        }
        cx.notify();
    });
    cx.run_until_parked();
    assert!(
        !drawn(cx, "q-request-option-a"),
        "the answered question's buttons leave"
    );
    assert!(!drawn(cx, "q-request-continue"));
}

fn transcript(live: &Live) -> Vec<(char, String)> {
    live.home.as_ref().map_or_else(Vec::new, |home| {
        home.session
            .blocks
            .iter()
            .filter_map(|block| match &**block {
                Block::User(user) => Some(('u', user.text.clone())),
                Block::Assistant(reply) => Some(('a', reply.text.clone())),
                _ => None,
            })
            .collect()
    })
}

#[gpui::test]
fn j3_1_whitespace_cannot_be_sent_by_enter_or_send(cx: &mut TestAppContext) {
    let (_server, endpoint) = serve("home");
    let (live, _runtime) = connect(cx, endpoint);
    let (composer, cx) = mounted(cx, &live);
    let before = live.read_with(cx, |live, _| transcript(live).len());
    cx.simulate_input("   ");
    cx.simulate_keystrokes("enter");
    click_drawn(cx, "send");
    assert_eq!(
        composer.read_with(cx, |composer, cx| composer.shown_text(cx)),
        "   ",
        "nothing was taken from the field"
    );
    cx.simulate_input("after");
    cx.simulate_keystrokes("enter");
    until(cx, &live, "the next real message", |live| {
        (user_texts(live, "after") == 1).then_some(())
    });
    live.read_with(cx, |live, _| {
        let sent: Vec<_> = transcript(live)[before..]
            .iter()
            .filter(|(kind, _)| *kind == 'u')
            .map(|(_, text)| text.clone())
            .collect();
        assert_eq!(sent, ["after"], "only the real message reached the machine");
    });
}

#[gpui::test]
fn j3_4_quick_sends_reach_the_machine_once_each_in_send_order(cx: &mut TestAppContext) {
    let (_server, endpoint) = serve("home");
    let (live, _runtime) = connect(cx, endpoint);
    let (_composer, cx) = mounted(cx, &live);
    let before = live.read_with(cx, |live, _| transcript(live).len());
    for text in ["One", "Two", "Three"] {
        cx.simulate_input(text);
        click_drawn(cx, "send");
        until(cx, &live, "the machine takes the message", |live| {
            (user_texts(live, text) == 1 && live.sending.is_none()).then_some(())
        });
    }
    let settled = |live: &Live| (!running(live)).then(|| transcript(live).split_off(before));
    let turns = loop {
        let next = until(cx, &live, "an approval or the settled turn", |live| {
            waiting_approval(live)
                .map(Err)
                .or_else(|| settled(live).map(Ok))
        });
        match next {
            Ok(turns) => break turns,
            Err(request) => live.update(cx, |live, cx| {
                live.approve(
                    &request,
                    minicode_connection::minicode_protocol::sessions::ApprovalDecision::Allow,
                    cx,
                )
            }),
        }
    };
    let sent: Vec<_> = turns
        .iter()
        .filter(|(kind, _)| *kind == 'u')
        .map(|(_, text)| text.as_str())
        .collect();
    assert_eq!(sent, ["One", "Two", "Three"], "{turns:?}");
    assert!(turns.iter().any(|(kind, _)| *kind == 'a'), "{turns:?}");
}
