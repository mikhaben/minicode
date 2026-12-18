use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use gpui::{
    AppContext, Context, Entity, IntoElement, Modifiers, ParentElement, Render, Styled,
    TestAppContext, VisualTestContext, Window, div, px,
};
use minicode_app_client::rules::requests::{ApprovalRequest, TurnRequest};
use minicode_protocol::sessions::{
    ApprovalDecision, PendingQuestion, QuestionReply, RequestId, UserQuestion, UserQuestionOption,
};
use minicode_theme::{DEFAULT_APPEARANCE, MiniMode, derive_theme, minibot_tokens};
use minicode_ui::field::{self, FieldColors};
use minicode_ui::request_actions::{
    RequestActions, RequestActionsEvent, RequestLook, RequestVariant,
};

const WIDTH: f32 = 320.;

struct Host {
    actions: Entity<RequestActions>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .w(px(WIDTH))
            .text_size(px(13.))
            .line_height(px(18.))
            .child(self.actions.clone())
    }
}

type Events = Rc<RefCell<Vec<RequestActionsEvent>>>;

fn approval(decided: Option<ApprovalDecision>) -> TurnRequest {
    TurnRequest::Approval(ApprovalRequest {
        request_id: RequestId("r1".into()),
        run_id: Some("run-1".into()),
        title: "Run pnpm test".into(),
        command: Some("pnpm test".into()),
        decided,
    })
}

fn option(id: &str, label: &str) -> UserQuestionOption {
    UserQuestionOption {
        id: id.into(),
        label: label.into(),
        description: None,
    }
}

fn question(request_id: &str) -> TurnRequest {
    let ask = |id: &str, allow_custom: bool| UserQuestion {
        id: id.into(),
        header: None,
        prompt: format!("Pick {id}"),
        multi_select: false,
        allow_custom,
        options: vec![option("a", "Yes"), option("b", "No")],
    };
    TurnRequest::Question {
        run_id: Some("run-1".into()),
        question: PendingQuestion {
            request_id: RequestId(request_id.into()),
            title: None,
            questions: vec![ask("q1", false), ask("q2", true)],
            auto_resolve_at: None,
        },
    }
}

fn minicode(variant: RequestVariant) -> RequestLook {
    RequestLook::minicode(&derive_theme(&DEFAULT_APPEARANCE), variant)
}

fn open(
    request: TurnRequest,
    cx: &mut TestAppContext,
) -> (Entity<RequestActions>, Events, &mut VisualTestContext) {
    open_with(request, minicode(RequestVariant::Compact), cx)
}

fn open_with(
    request: TurnRequest,
    look: RequestLook,
    cx: &mut TestAppContext,
) -> (Entity<RequestActions>, Events, &mut VisualTestContext) {
    cx.update(|cx| {
        field::bind_keys(cx);
        cx.set_global(FieldColors {
            placeholder: gpui::black(),
            selection: gpui::black(),
            caret: gpui::black(),
        });
    });
    let events: Events = Rc::default();
    let seen = events.clone();
    let (host, cx) = cx.add_window_view(move |window, cx| {
        let actions = cx.new(|cx| RequestActions::new(request, look, window, cx));
        cx.subscribe(&actions, move |_, _, event: &RequestActionsEvent, _| {
            seen.borrow_mut().push(event.clone())
        })
        .detach();
        Host { actions }
    });
    let actions = host.read_with(cx, |host, _| host.actions.clone());
    cx.run_until_parked();
    (actions, events, cx)
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is drawn"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    cx.run_until_parked();
}

fn step(actions: &Entity<RequestActions>, cx: &mut VisualTestContext) -> usize {
    actions.read_with(cx, |actions, _| actions.pages().step)
}

mod ui {
    mod request_actions {
        use super::super::*;

        #[gpui::test]
        fn allow_and_deny_are_reachable_and_activate_by_keyboard(cx: &mut TestAppContext) {
            let (_, events, cx) = open(approval(None), cx);
            cx.update(|window, _| window.activate_window());
            cx.simulate_a11y_activation();
            for label in ["Allow", "Deny"] {
                let mut reached = false;
                for _ in 0..8 {
                    cx.update(|window, cx| {
                        window.focus_next(cx);
                        window.refresh();
                    });
                    cx.run_until_parked();
                    let focused = cx
                        .update(|window, _| minicode_ui::a11y::Tree::read(window))
                        .and_then(|tree| tree.focused());
                    if focused.is_some_and(|control| control.name == label) {
                        reached = true;
                        break;
                    }
                }
                assert!(reached, "Tab reaches {label}");
                cx.simulate_keystrokes("enter");
                cx.simulate_event(gpui::KeyUpEvent {
                    keystroke: gpui::Keystroke::parse("enter").expect("key"),
                });
                cx.run_until_parked();
            }
            assert_eq!(
                *events.borrow(),
                [
                    RequestActionsEvent::Approve(ApprovalDecision::Allow),
                    RequestActionsEvent::Approve(ApprovalDecision::Deny)
                ]
            );
        }

        #[gpui::test]
        fn allow_and_deny_send_their_decision(cx: &mut TestAppContext) {
            let (_, events, cx) = open(approval(None), cx);
            click(cx, "r1-request-allow");
            click(cx, "r1-request-deny");
            assert_eq!(
                *events.borrow(),
                [
                    RequestActionsEvent::Approve(ApprovalDecision::Allow),
                    RequestActionsEvent::Approve(ApprovalDecision::Deny)
                ]
            );
        }

        #[gpui::test]
        fn a_pending_request_takes_no_decision(cx: &mut TestAppContext) {
            let (actions, events, cx) = open(approval(None), cx);
            actions.update(cx, |actions, cx| actions.set_pending(true, cx));
            cx.run_until_parked();
            click(cx, "r1-request-allow");
            assert!(events.borrow().is_empty());
        }

        #[gpui::test]
        fn a_decided_approval_shows_its_word_instead_of_buttons(cx: &mut TestAppContext) {
            let (_, _, cx) = open(approval(Some(ApprovalDecision::Deny)), cx);
            assert!(cx.debug_bounds("r1-request-allow").is_none());
            assert!(cx.debug_bounds("r1-request-deny").is_none());
        }

        #[gpui::test]
        fn toast_buttons_share_the_row(cx: &mut TestAppContext) {
            let (actions, _, cx) = open(approval(None), cx);
            actions.update(cx, |actions, cx| {
                actions.set_look(minicode(RequestVariant::Toast), cx)
            });
            cx.run_until_parked();
            let allow = cx.debug_bounds("r1-request-allow").expect("allow");
            let deny = cx.debug_bounds("r1-request-deny").expect("deny");
            assert_eq!(allow.size.width, deny.size.width);
            assert_eq!(f32::from(deny.right() - allow.left()), WIDTH);
        }

        #[gpui::test]
        fn questions_page_through_and_answer_with_the_written_text(cx: &mut TestAppContext) {
            let (actions, events, cx) = open(question("q"), cx);
            assert!(cx.debug_bounds("q-request-other").is_none());
            click(cx, "q-request-continue");
            assert_eq!(step(&actions, cx), 0);
            click(cx, "q-request-option-b");
            click(cx, "q-request-continue");
            assert_eq!(step(&actions, cx), 1);

            click(cx, "q-request-other");
            cx.simulate_input("  mine ");
            cx.simulate_keystrokes("enter");
            cx.run_until_parked();
            assert_eq!(
                *events.borrow(),
                [RequestActionsEvent::Answer(QuestionReply::Answered {
                    answers: BTreeMap::from([
                        ("q1".into(), vec!["b".into()]),
                        ("q2".into(), vec!["__custom__".into()]),
                    ]),
                    custom: BTreeMap::from([("q2".into(), "mine".into())]),
                    files: BTreeMap::new(),
                })]
            );
        }

        #[gpui::test]
        fn skipping_every_question_answers_skipped(cx: &mut TestAppContext) {
            let (_, events, cx) = open(question("q"), cx);
            click(cx, "q-request-skip");
            click(cx, "q-request-skip");
            assert_eq!(
                *events.borrow(),
                [RequestActionsEvent::Answer(QuestionReply::Skipped)]
            );
        }

        #[gpui::test]
        fn another_request_starts_its_own_pages(cx: &mut TestAppContext) {
            let (actions, _, cx) = open(question("q"), cx);
            click(cx, "q-request-option-a");
            click(cx, "q-request-continue");
            actions.update(cx, |actions, cx| actions.set_request(question("q"), cx));
            assert_eq!(step(&actions, cx), 1);
            actions.update(cx, |actions, cx| actions.set_request(question("other"), cx));
            cx.run_until_parked();
            assert_eq!(step(&actions, cx), 0);
            assert!(
                actions.read_with(cx, |actions, _| actions.pages().answers.is_empty()),
                "a new request forgets the old answers"
            );
            assert!(cx.debug_bounds("q-request-option-a").is_none());
            assert!(cx.debug_bounds("other-request-option-a").is_some());
        }

        #[gpui::test]
        fn minibot_draws_its_pills_with_no_minicode_theme(cx: &mut TestAppContext) {
            let tokens = minibot_tokens(MiniMode::Night);
            let (_, events, cx) = open_with(approval(None), RequestLook::minibot(&tokens), cx);
            assert!(!cx.update(|_, cx| cx.has_global::<minicode_theme::Theme>()));
            let allow = cx.debug_bounds("r1-request-allow").expect("allow");
            assert!(allow.size.height >= px(36.), "{:?}", allow.size);
            click(cx, "r1-request-allow");
            assert_eq!(
                *events.borrow(),
                [RequestActionsEvent::Approve(ApprovalDecision::Allow)]
            );
        }

        #[gpui::test]
        fn minibot_stacks_its_question_form(cx: &mut TestAppContext) {
            let tokens = minibot_tokens(MiniMode::Night);
            let (_, _, cx) = open_with(question("q"), RequestLook::minibot(&tokens), cx);
            let yes = cx.debug_bounds("q-request-option-a").expect("yes");
            let no = cx.debug_bounds("q-request-option-b").expect("no");
            assert!(no.top() >= yes.bottom(), "{yes:?} {no:?}");
            assert_eq!(yes.size.width, no.size.width);
        }
    }
}
