use std::cell::RefCell;
use std::rc::Rc;

use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext};
use minibot_native::onboarding::{
    Answer, CONFIGURE_PENDING, CONFIGURE_UNCERTAIN, ENSURE_UNCERTAIN, Ensure, HomeCall, HomeOpen,
    HomeRow, Onboarding, OnboardingCall,
};
use minicode_connection::minicode_protocol::minibot::{MinibotHome, MinibotProfile};
use minicode_connection::minicode_protocol::sessions::HostModelCatalog;
use minicode_connection::minicode_protocol::settings::Settings;
use minicode_theme::MiniMode;
use serde_json::json;

const MACHINE: &str = "Studio";

fn first_run() -> MinibotProfile {
    let mint = format!("#{:06X}", minicode_theme::FACE_COLORS[0]);
    serde_json::from_value(json!({
        "name": "Mini", "shape": "squircle", "color": mint, "tone": "warm", "keepInMind": "",
        "onboarded": false, "updatedAt": 1
    }))
    .expect("a synthetic first-run profile")
}

#[gpui::test]
fn a_long_agent_catalog_keeps_next_stuck_to_the_scroll_viewport(cx: &mut TestAppContext) {
    let mut screen = screen(cx, true);
    screen
        .cx
        .simulate_resize(gpui::size(gpui::px(960.), gpui::px(420.)));
    let mut catalog = catalog();
    let harness = "claude".parse().expect("harness");
    let model = catalog.models[&harness][0].clone();
    catalog.models.insert(
        harness,
        (0..40)
            .map(|index| {
                let mut model = model.clone();
                model.id = format!("model-{index}");
                model.name = format!("Model {index}");
                model
            })
            .collect(),
    );
    screen.cx.update(|_, cx| {
        screen.open.update(cx, |open, cx| {
            open.settings(Settings::default(), cx);
            open.catalog(Ok(catalog), cx);
        })
    });
    screen.cx.run_until_parked();
    let before = screen
        .cx
        .debug_bounds("onboarding-next")
        .expect("Next stays visible with a long catalog");
    assert!(
        before.bottom() <= gpui::px(420.) && before.top() >= gpui::px(0.),
        "Next must stick to the viewport: {before:?}"
    );
    screen.cx.simulate_mouse_move(
        gpui::point(gpui::px(480.), gpui::px(250.)),
        None,
        Modifiers::none(),
    );
    screen.cx.simulate_event(gpui::ScrollWheelEvent {
        position: gpui::point(gpui::px(480.), gpui::px(250.)),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-900.))),
        modifiers: Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
    });
    screen.cx.run_until_parked();
    let after = screen
        .cx
        .debug_bounds("onboarding-next")
        .expect("Next remains visible after scroll");
    assert_eq!(before, after);
    screen.click("onboarding-next");
    assert_eq!(screen.step(), 1);
}

fn catalog() -> HostModelCatalog {
    serde_json::from_value(json!({
        "models": {
            "claude": [{ "id": "claude:opus", "harness": "claude", "name": "Opus" }],
            "codex": [{ "id": "codex:gpt", "harness": "codex", "name": "GPT" }]
        },
        "errors": {}
    }))
    .expect("a synthetic model catalog")
}

fn home() -> MinibotHome {
    MinibotHome {
        session_id: "home-1".into(),
        project_id: "p".into(),
        cwd: "/synthetic/minibot".into(),
    }
}

struct Screen<'a> {
    view: Entity<Onboarding>,
    open: Entity<HomeOpen>,
    homes: Rc<RefCell<Vec<HomeCall>>>,
    finishes: Rc<RefCell<Vec<OnboardingCall>>>,
    cx: &'a mut VisualTestContext,
}

fn screen(cx: &mut TestAppContext, machine_open: bool) -> Screen<'_> {
    let tokens = minicode_theme::minibot_tokens(MiniMode::Night);
    cx.update(|cx| {
        minicode_ui::field::bind_keys(cx);
        cx.set_global(minicode_ui::FieldColors {
            placeholder: tokens.ink3,
            selection: tokens.accent,
            caret: tokens.ink,
        });
        cx.set_global(tokens);
    });
    let open = cx.new(|_| HomeOpen::new(MACHINE, machine_open));
    let homes = Rc::new(RefCell::new(Vec::new()));
    let finishes = Rc::new(RefCell::new(Vec::new()));
    let (seen_homes, seen_finishes, opened) = (homes.clone(), finishes.clone(), open.clone());
    let (view, cx) = cx.add_window_view(move |_, cx| {
        cx.subscribe(&opened, move |_, _, call: &HomeCall, _| {
            seen_homes.borrow_mut().push(call.clone())
        })
        .detach();
        let view = Onboarding::new(opened, first_run(), cx);
        cx.subscribe_self(move |_, call: &OnboardingCall, _| {
            seen_finishes.borrow_mut().push(call.clone())
        })
        .detach();
        view
    });
    cx.run_until_parked();
    Screen {
        view,
        open,
        homes,
        finishes,
        cx,
    }
}

impl Screen<'_> {
    fn read_agents(&mut self) {
        self.cx.update(|_, cx| {
            self.open.update(cx, |open, cx| {
                open.settings(Settings::default(), cx);
                open.catalog(Ok(catalog()), cx);
            })
        });
        self.cx.run_until_parked();
    }

    fn drawn(&mut self, id: &'static str) -> bool {
        self.cx.run_until_parked();
        self.cx.debug_bounds(id).is_some()
    }

    fn click(&mut self, id: &'static str) {
        self.cx.run_until_parked();
        let bounds = self
            .cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} is drawn"));
        self.cx.simulate_click(bounds.center(), Modifiers::none());
        self.cx.run_until_parked();
    }

    fn ensure_answer(&mut self, answer: Answer<MinibotHome>) {
        self.cx
            .update(|_, cx| self.open.update(cx, |open, cx| open.answer(answer, cx)));
        self.cx.run_until_parked();
    }

    fn ensure(&mut self) -> Ensure {
        self.cx.update(|_, cx| self.open.read(cx).ensure())
    }

    fn step(&mut self) -> usize {
        self.cx.update(|_, cx| self.view.read(cx).step())
    }
}

#[gpui::test]
fn a_first_run_with_no_home_shows_the_agent_step_and_ensures_the_home_once(
    cx: &mut TestAppContext,
) {
    let mut screen = screen(cx, true);
    assert!(screen.drawn("onboarding-reading"));
    screen.read_agents();
    assert_eq!(screen.step(), 0);
    assert!(screen.drawn("agent-claude"));
    assert!(screen.drawn("agent-codex"));
    assert!(!screen.drawn("onboarding-reading"));
    assert!(!screen.drawn("onboarding-back"));
    let homes = screen.homes.borrow().clone();
    assert!(
        matches!(homes.as_slice(), [HomeCall::Ensure(params)] if params.model == "claude:opus"),
        "one ensure with the default agent, got {homes:?}"
    );
    screen.click("onboarding-next");
    assert_eq!(screen.step(), 1);
    assert!(screen.drawn("onboarding-back"));
}

#[gpui::test]
fn a_finish_retried_after_dropped_answers_creates_exactly_one_home(cx: &mut TestAppContext) {
    let mut screen = screen(cx, true);
    screen.read_agents();
    screen.ensure_answer(Answer::Uncertain {
        command_id: "ensure-1".into(),
    });
    assert_eq!(screen.ensure(), Ensure::Error(ENSURE_UNCERTAIN.into()));
    screen.click("onboarding-ensure-retry");
    screen.ensure_answer(Answer::Done(home()));
    let homes = screen.homes.borrow().clone();
    assert_eq!(
        homes
            .iter()
            .filter(|call| matches!(call, HomeCall::Ensure(_)))
            .count(),
        1,
        "the retry replays the dropped ensure instead of sending a new one: {homes:?}"
    );
    assert_eq!(
        homes.last(),
        Some(&HomeCall::RetryEnsure {
            command_id: "ensure-1".into()
        })
    );
    assert_eq!(screen.ensure(), Ensure::Done(home()));

    screen.click("agent-codex");
    let view = screen.view.clone();
    screen.cx.update(|_, cx| {
        view.update(cx, |view, _| {
            view.set_row(Some(HomeRow {
                session_id: "home-1".into(),
                harness: "claude".parse().expect("a harness"),
                model: "claude:opus".into(),
                runtime_mode: serde_json::from_value(json!("supervised")).expect("a runtime mode"),
            }))
        })
    });
    screen.click("onboarding-next");
    screen.click("onboarding-next");
    assert_eq!(screen.step(), 2);
    screen.click("onboarding-done");
    let configure = |calls: &[OnboardingCall]| {
        calls
            .iter()
            .filter(|call| matches!(call, OnboardingCall::Configure(_)))
            .count()
    };
    assert_eq!(configure(&screen.finishes.borrow()), 1);
    screen.cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.configured(
                Answer::Uncertain {
                    command_id: "configure-1".into(),
                },
                cx,
            )
        })
    });
    assert_eq!(
        screen
            .cx
            .update(|_, cx| view.read(cx).error().map(str::to_owned)),
        Some(CONFIGURE_UNCERTAIN.to_owned())
    );
    screen.click("onboarding-done");
    let finishes = screen.finishes.borrow().clone();
    assert_eq!(
        configure(&finishes),
        1,
        "Done again replays the configure: {finishes:?}"
    );
    assert_eq!(
        finishes.last(),
        Some(&OnboardingCall::RetryConfigure {
            command_id: "configure-1".into()
        })
    );
    screen
        .cx
        .update(|_, cx| view.update(cx, |view, cx| view.configured(Answer::Done(()), cx)));
    let finishes = screen.finishes.borrow().clone();
    assert!(
        matches!(finishes.last(), Some(OnboardingCall::Profile(params))
            if params.onboarded == Some(true) && params.name.as_deref() == Some("Mini")),
        "the profile is saved after the agent change lands: {finishes:?}"
    );
}

#[gpui::test]
fn an_offline_machine_with_no_cache_keeps_reading_its_agents(cx: &mut TestAppContext) {
    let mut screen = screen(cx, false);
    assert_eq!(screen.step(), 0);
    assert!(screen.drawn("onboarding"));
    assert!(screen.drawn("onboarding-reading"));
    assert!(!screen.drawn("agent-claude"));
    assert!(!screen.drawn("onboarding-ensure-error"));
    screen.click("onboarding-next");
    assert_eq!(screen.step(), 0, "Next waits for an agent");
    assert!(screen.homes.borrow().is_empty());
}

fn home_row(harness: &str, model: &str) -> HomeRow {
    HomeRow {
        session_id: "home-1".into(),
        harness: harness.parse().expect("a harness"),
        model: model.into(),
        runtime_mode: serde_json::from_value(json!("supervised")).expect("a runtime mode"),
    }
}

#[gpui::test]
fn onboarding_shows_the_existing_home_and_does_not_configure_without_a_pick(
    cx: &mut TestAppContext,
) {
    let mut screen = screen(cx, true);
    screen.read_agents();
    screen.ensure_answer(Answer::Done(home()));
    let view = screen.view.clone();
    screen.cx.update(|_, cx| {
        view.update(cx, |view, cx| {
            view.set_row(Some(home_row("codex", "codex:gpt")));
            cx.notify();
        })
    });
    assert!(screen.drawn("model-codex:gpt"));
    assert!(!screen.drawn("model-claude:opus"));
    screen.click("onboarding-next");
    screen.click("onboarding-next");
    screen.click("onboarding-done");
    assert!(matches!(
        screen.finishes.borrow().as_slice(),
        [OnboardingCall::Profile(_)]
    ));
}

#[gpui::test]
fn an_agent_change_still_being_sent_from_an_earlier_screen_is_not_sent_again(
    cx: &mut TestAppContext,
) {
    let mut screen = screen(cx, true);
    screen.read_agents();
    screen.ensure_answer(Answer::Done(home()));
    screen.click("agent-codex");
    let first = screen.view.clone();
    screen.cx.update(|_, cx| {
        first.update(cx, |view, _| {
            view.set_row(Some(home_row("claude", "claude:opus")))
        })
    });
    screen.click("onboarding-next");
    screen.click("onboarding-next");
    screen.click("onboarding-done");
    let open = screen.open.clone();
    let calls = Rc::new(RefCell::new(Vec::<OnboardingCall>::new()));
    let seen = calls.clone();
    let second = screen.cx.update(|_, cx| {
        let view = cx.new(|cx| Onboarding::new(open, first_run(), cx));
        cx.subscribe(&view, move |_, call: &OnboardingCall, _| {
            seen.borrow_mut().push(call.clone())
        })
        .detach();
        view.update(cx, |view, _| {
            view.set_row(Some(home_row("codex", "codex:gpt")))
        });
        view
    });
    let done = |screen: &mut Screen<'_>| {
        screen
            .cx
            .update(|_, cx| second.update(cx, |view, cx| view.done(cx)));
        screen.cx.run_until_parked();
    };
    done(&mut screen);
    assert_eq!(
        screen
            .cx
            .update(|_, cx| second.read(cx).error().map(str::to_owned)),
        Some(CONFIGURE_PENDING.to_owned())
    );
    assert!(calls.borrow().is_empty(), "{:?}", calls.borrow());
    screen
        .cx
        .update(|_, cx| first.update(cx, |view, cx| view.configured(Answer::Done(()), cx)));
    done(&mut screen);
    assert!(
        matches!(calls.borrow().as_slice(), [OnboardingCall::Profile(params)] if params.onboarded == Some(true)),
        "{:?}",
        calls.borrow()
    );
}
