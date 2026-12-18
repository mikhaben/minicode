use super::*;
use crate::drafts::Draft;
use crate::transcript::SENDING_LINE;
use crate::transcript::sent::{LEAVE, SETTLE};
use crate::transcript_prefs::{PROMPT_REVEAL, PROMPT_RISE};

impl Journey<'_> {
    fn drawn(&mut self, id: &str) -> Option<gpui::Bounds<gpui::Pixels>> {
        self.flow.cx.update(|window, _| window.refresh());
        self.flow.cx.run_until_parked();
        self.flow.cx.debug_bounds(id.to_owned().leak())
    }

    fn command_of(&self, method: &str, text: &str) -> String {
        self.calls(method)
            .iter()
            .rev()
            .find(|frame| {
                frame["params"]["text"]
                    .as_str()
                    .or_else(|| frame["params"]["initialMessage"]["text"].as_str())
                    .is_some_and(|sent| sent.trim() == text.trim())
            })
            .and_then(|frame| frame["commandId"].as_str())
            .expect("the message's command")
            .to_owned()
    }

    fn pending_bubble(&mut self, command: &str) -> gpui::Bounds<gpui::Pixels> {
        self.flow
            .cx
            .executor()
            .advance_clock(PROMPT_RISE + PROMPT_REVEAL);
        let bubble = self
            .drawn(&format!("bubble-user:{command}"))
            .expect("the sent message is in the feed");
        let outline = self
            .drawn(&format!("bubble-user:{command}-pending"))
            .expect("the held message draws its pending outline");
        assert_eq!(outline, bubble, "the outline is the bubble's own edge");
        assert!(
            self.drawn("empty-session").is_none(),
            "the conversation, not the empty hero"
        );
        let line = self
            .drawn(SENDING_LINE)
            .expect("one Sending line, never two");
        let orb = self
            .drawn("head-orb-sending")
            .expect("one Sending orb, never two");
        assert!(
            line.top() <= orb.top() && orb.bottom() <= line.bottom(),
            "the orb leads the Sending line"
        );
        assert!(
            bubble.bottom() <= line.top(),
            "the line waits below the bubble"
        );
        bubble
    }

    fn settles(&mut self, command: &str, held: gpui::Bounds<gpui::Pixels>) {
        let id = format!("user:{command}");
        self.elapse_undo();
        let wanted = command.to_owned();
        self.flow.until(
            "the machine hands the message to the agent",
            |workspace, cx| {
                let host = live_value(workspace, cx)?;
                (host.session.sending.is_empty()
                    && host.session.blocks.iter().any(|block| block.id() == wanted))
                .then_some(())
            },
        );
        let view = self.flow.view();
        let fading = view.read_with(self.flow.cx, |view, cx| {
            view.transcript()
                .pending_moves(cx.background_executor().now())
        });
        assert!(fading, "the outline cross-fades into the fill");
        assert_eq!(
            self.drawn(&format!("bubble-{id}")),
            Some(held),
            "the bubble settles in place"
        );
        self.flow.cx.executor().advance_clock(SETTLE);
        assert!(
            self.drawn(&format!("bubble-{id}-pending")).is_none(),
            "the settled bubble is filled"
        );
        assert_eq!(self.drawn(&format!("bubble-{id}")), Some(held));
    }

    fn released(&mut self, command: &str) {
        let wanted = command.to_owned();
        self.flow
            .until("the machine lets the held message go", |workspace, cx| {
                (!live_value(workspace, cx)?
                    .session
                    .sending
                    .iter()
                    .any(|held| held.id == wanted))
                .then_some(())
            });
    }

    fn leaves(&mut self, command: &str, text: &str, before: &Draft) {
        let id = format!("user:{command}");
        let input = self.composer();
        let wanted = before.clone();
        self.flow
            .until("Undo puts the draft back exactly", |_, cx| {
                (input.read(cx).draft(cx).as_ref() == Some(&wanted)).then_some(())
            });
        self.released(command);
        assert_eq!(
            self.prompt_ids(text),
            vec![id.clone()],
            "the taken-back bubble leaves with an exit motion"
        );
        assert!(self.drawn(&format!("bubble-{id}")).is_some());
        self.flow.cx.executor().advance_clock(LEAVE);
        self.flow.cx.run_until_parked();
        assert!(self.prompt_ids(text).is_empty(), "the bubble is gone");
        assert!(self.drawn(&format!("bubble-{id}")).is_none());
        assert!(self.drawn(SENDING_LINE).is_none());
        assert_eq!(self.messages(text.trim()), 0);
    }

    fn typed_draft(&mut self, text: &str) -> Draft {
        self.type_text(text);
        self.composer()
            .read_with(self.flow.cx, |input, cx| input.draft(cx))
            .expect("typed draft")
    }

    fn new_chat(&mut self) -> Entity<crate::new_session::NewSession> {
        self.flow
            .workspace
            .update_in(self.flow.cx, |workspace, window, cx| {
                workspace.new_session(None, window, cx)
            });
        let draft = self
            .flow
            .workspace
            .read_with(self.flow.cx, |workspace, _| {
                workspace.new_session_draft().cloned()
            })
            .expect("new chat");
        self.flow.until("the new chat is ready", |_, cx| {
            draft.read(cx).start().map(|_| ())
        });
        draft
    }

    fn send_first(&mut self, text: &str) -> String {
        let draft = self.new_chat();
        let input = draft.read_with(self.flow.cx, |draft, _| draft.composer().clone());
        input.update(self.flow.cx, |input, cx| {
            input.type_and_send(text, false, cx)
        });
        self.flow.until_sent_as("sessions.create", text);
        self.flow
            .until("the created session opens", |workspace, _| {
                (workspace.new_session_draft().is_none() && workspace.open.is_some()).then_some(())
            });
        self.held(text);
        self.command_of("sessions.create", text)
    }
}

#[gpui::test]
fn a_held_send_shows_a_pending_bubble_that_settles_into_the_fill(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    let text = "Pending, then sent";
    journey.type_text(text);
    journey.flow.cx.simulate_keystrokes("enter");
    journey.held(text);
    let command = journey.command_of("sessions.send", text);
    let held = journey.pending_bubble(&command);
    let handoff = journey
        .drawn(&format!("handoff-user:{command}"))
        .expect("the first send after the journey's harness switch says it continues");
    journey.settles(&command, held);
    let settled = journey
        .drawn(&format!("handoff-user:{command}"))
        .expect("the machine's copy keeps the handoff line");
    assert_eq!(
        (settled.top(), settled.size.height),
        (handoff.top(), handoff.size.height),
        "the handoff line keeps its place when its counts arrive"
    );
    assert_eq!(journey.calls("sessions.send").len(), 1);
}

#[gpui::test]
fn escape_during_the_window_lets_the_bubble_leave_and_restores_the_draft(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    let text = "Take this back with Esc";
    let before = journey.typed_draft(text);
    journey.flow.cx.simulate_keystrokes("enter");
    journey.held(text);
    let command = journey.command_of("sessions.send", text);
    journey.pending_bubble(&command);
    journey.flow.cx.simulate_keystrokes("escape");
    journey.leaves(&command, text, &before);
    let input = journey.composer();
    journey.flow.cx.update(|window, cx| {
        assert!(
            input.focus_handle(cx).is_focused(window),
            "the caret is back in the composer"
        );
    });
}

#[gpui::test]
fn the_undo_ring_lets_the_bubble_leave_and_restores_the_draft(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    let text = "Take this back with the ring";
    let before = journey.typed_draft(text);
    journey.flow.cx.simulate_keystrokes("enter");
    journey.held(text);
    let command = journey.command_of("sessions.send", text);
    journey.pending_bubble(&command);
    journey.click("composer-undo");
    journey.leaves(&command, text, &before);
}

#[gpui::test]
fn a_new_chats_held_first_message_turns_the_page_into_its_conversation(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    let text = "Start a chat with this";
    let command = journey.send_first(text);
    let entering = journey
        .drawn(&format!("bubble-user:{command}"))
        .expect("the first message is in the feed at once");
    let held = journey.pending_bubble(&command);
    assert!(
        held.top() < entering.top(),
        "the first message enters with the prompt rise"
    );
    assert_eq!(
        journey.text(),
        "",
        "the composer is empty during the window"
    );
    journey.settles(&command, held);
    assert_eq!(journey.calls("sessions.send").len(), 0);
}

#[gpui::test]
fn escape_on_a_new_chats_held_first_message_returns_to_the_hero_with_the_draft(
    cx: &mut TestAppContext,
) {
    let mut journey = Journey::new(cx);
    let text = "Never mind this chat";
    let command = journey.send_first(text);
    journey.pending_bubble(&command);
    let created = journey
        .flow
        .workspace
        .read_with(journey.flow.cx, |workspace, cx| {
            open_view(workspace).read(cx).row_id().to_owned()
        });
    journey.flow.cx.simulate_keystrokes("escape");
    let draft = journey
        .flow
        .until("Undo returns to the new chat", |workspace, cx| {
            let draft = workspace.new_session_draft()?;
            let text = draft.read(cx).composer().read(cx).draft(cx)?.text;
            (text == "Never mind this chat").then(|| draft.clone())
        });
    assert!(journey.drawn("new-session").is_some(), "the hero is back");
    assert!(journey.drawn(&format!("bubble-user:{command}")).is_none());
    journey
        .flow
        .until("the taken-back chat leaves the rail", |workspace, _| {
            (!workspace.sessions.rows().any(|row| row.id == created)).then_some(())
        });
    let input = draft.read_with(journey.flow.cx, |draft, _| draft.composer().clone());
    journey.flow.cx.update(|window, cx| {
        assert!(input.focus_handle(cx).is_focused(window));
    });
}

#[gpui::test]
fn a_send_taken_back_and_sent_again_shows_one_pending_bubble(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    let text = "Again, and this time for real";
    let before = journey.typed_draft(text);
    journey.flow.cx.simulate_keystrokes("enter");
    journey.held(text);
    let first = journey.command_of("sessions.send", text);
    journey.flow.cx.simulate_keystrokes("escape");
    let input = journey.composer();
    journey
        .flow
        .until("Undo puts the draft back exactly", |_, cx| {
            (input.read(cx).draft(cx).as_ref() == Some(&before)).then_some(())
        });
    journey.released(&first);
    journey.flow.cx.simulate_keystrokes("enter");
    journey.flow.until_sent("\"method\":\"sessions.send\"", 2);
    journey.held(text);
    let second = journey.command_of("sessions.send", text);
    assert_ne!(first, second, "the second send is a new command");
    assert_eq!(
        journey.prompt_ids(text),
        vec![format!("user:{first}"), format!("user:{second}")],
        "the taken-back bubble leaves above the new one"
    );
    let held = journey.pending_bubble(&second);
    journey.flow.cx.executor().advance_clock(LEAVE);
    journey.flow.cx.run_until_parked();
    assert_eq!(journey.prompt_ids(text), vec![format!("user:{second}")]);
    let held_after = journey.pending_bubble(&second);
    assert!(
        held_after.top() <= held.top(),
        "the new bubble only moves up"
    );
    journey.settles(&second, held_after);
    assert_eq!(journey.calls("sessions.send").len(), 2);
    assert_eq!(journey.messages(text), 1);
}

#[gpui::test]
fn reduced_motion_keeps_the_pending_states_without_their_motion(cx: &mut TestAppContext) {
    let mut journey = Journey::new(cx);
    journey.flow.cx.update(|_, cx| cx.set_reduce_motion(true));
    let text = "Still, without motion";
    let before = journey.typed_draft(text);
    journey.flow.cx.simulate_keystrokes("enter");
    journey.held(text);
    let first = journey.command_of("sessions.send", text);
    journey.pending_bubble(&first);
    journey.flow.cx.simulate_keystrokes("escape");
    let input = journey.composer();
    journey
        .flow
        .until("Undo puts the draft back exactly", |_, cx| {
            (input.read(cx).draft(cx).as_ref() == Some(&before)).then_some(())
        });
    journey.released(&first);
    assert!(
        journey.prompt_ids(text).is_empty(),
        "the bubble leaves without an exit motion"
    );
    journey.flow.cx.simulate_keystrokes("enter");
    journey.flow.until_sent("\"method\":\"sessions.send\"", 2);
    journey.held(text);
    let second = journey.command_of("sessions.send", text);
    journey.pending_bubble(&second);
    journey.elapse_undo();
    let wanted = second.clone();
    journey.flow.until(
        "the machine hands the message to the agent",
        |workspace, cx| {
            live_value(workspace, cx)?
                .session
                .blocks
                .iter()
                .any(|block| block.id() == wanted)
                .then_some(())
        },
    );
    assert!(
        journey
            .drawn(&format!("bubble-user:{second}-pending"))
            .is_none(),
        "the bubble fills without a cross-fade"
    );
}
