use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use gpui::{App, Window};
use minicode_ui::locator::{self, Find, Located, Target};

use crate::parity::Action;

const ACTION_LIMIT: Duration = Duration::from_secs(15);
const ACTION_GAP: Duration = Duration::from_millis(400);
const WATCH_INTERVAL: Duration = Duration::from_millis(100);

type Completion = Box<dyn FnOnce(Result<(), ReplayFailure>, &mut Window, &mut App)>;
type Drawn = Box<dyn FnOnce(Vec<Located>, &mut Window, &mut App)>;
type Found = Box<dyn FnOnce(Located, &mut Window, &mut App)>;

struct Watch {
    state: String,
    step: usize,
    doing: String,
    started: Instant,
    limit: Duration,
    frames: u64,
    drawn: Vec<String>,
    done: bool,
    failure: Option<ReplayFailure>,
}

type Watched = Arc<Mutex<Watch>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayFailure {
    pub state: String,
    pub step: usize,
    pub message: String,
}

#[derive(Clone)]
struct Control {
    watched: Watched,
    then: Rc<RefCell<Option<Completion>>>,
}

impl Control {
    fn finish(&self, result: Result<(), ReplayFailure>, window: &mut Window, cx: &mut App) {
        watch(&self.watched).done = true;
        let then = self.then.borrow_mut().take();
        if let Some(then) = then {
            locator::stop_locating(cx);
            window.refresh();
            then(result, window, cx);
        }
    }

    fn cancelled(&self, window: &mut Window, cx: &mut App) -> bool {
        let failure = watch(&self.watched).failure.clone();
        if let Some(failure) = failure {
            self.finish(Err(failure), window, cx);
        }
        self.then.borrow().is_none()
    }
}

fn watch(watched: &Watched) -> std::sync::MutexGuard<'_, Watch> {
    watched.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Replay {
    state: String,
    actions: VecDeque<Action>,
    step: usize,
    control: Control,
}

fn describe(action: &Action) -> String {
    match action {
        Action::Click(find) => format!("click the element with {find}"),
        Action::Type { text, into } => format!("type {text:?} into the field with {into}"),
        Action::Wait(find) => format!("wait for the element with {find}"),
        Action::Key(keystroke) => format!("press {keystroke}"),
        Action::Pause(pause) => format!("pause {} ms", pause.as_millis()),
    }
}

pub fn replay_then(
    window: &mut Window,
    cx: &mut App,
    state: String,
    actions: Vec<Action>,
    then: impl FnOnce(Result<(), ReplayFailure>, &mut Window, &mut App) + 'static,
) {
    if actions.is_empty() {
        return then(Ok(()), window, cx);
    }
    locator::start_locating(cx);
    let watched = Arc::new(Mutex::new(Watch {
        state: state.clone(),
        step: 0,
        doing: String::new(),
        started: Instant::now(),
        limit: ACTION_LIMIT,
        frames: 0,
        drawn: Vec::new(),
        done: false,
        failure: None,
    }));
    let watchdog = watched.clone();
    let named = state.clone();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(WATCH_INTERVAL);
            let mut watch = watch(&watchdog);
            if watch.done {
                return;
            }
            if watch.started.elapsed() > watch.limit {
                watch.failure = Some(ReplayFailure {
                    state: named,
                    step: watch.step,
                    message: format!(
                        "{} took {:?}, limit {:?}; {} drawn frames; last targets: {}",
                        watch.doing,
                        watch.started.elapsed(),
                        watch.limit,
                        watch.frames,
                        watch.drawn.join(", ")
                    ),
                });
                return;
            }
        }
    });
    next(
        Replay {
            state,
            actions: actions.into(),
            step: 0,
            control: Control {
                watched,
                then: Rc::new(RefCell::new(Some(Box::new(then)))),
            },
        },
        window,
        cx,
    );
}

fn next(mut replay: Replay, window: &mut Window, cx: &mut App) {
    if replay.control.cancelled(window, cx) {
        return;
    }
    let Some(action) = replay.actions.pop_front() else {
        eprintln!(
            "screenshot: state {} reached its expect target",
            replay.state
        );
        return replay.control.finish(Ok(()), window, cx);
    };
    replay.step += 1;
    {
        let mut watch = watch(&replay.control.watched);
        watch.step = replay.step;
        watch.doing = describe(&action);
        watch.started = Instant::now();
        watch.frames = 0;
        watch.drawn.clear();
        watch.limit = match action {
            Action::Pause(pause) => ACTION_LIMIT + pause,
            _ => ACTION_LIMIT,
        };
    }
    match action {
        Action::Pause(pause) => after(pause + ACTION_GAP, replay, window, cx),
        Action::Key(keystroke) => {
            window.dispatch_keystroke(keystroke, cx);
            after(ACTION_GAP, replay, window, cx);
        }
        Action::Wait(find) => {
            let control = replay.control.clone();
            when_located(
                find,
                None,
                control,
                Box::new(move |_, window, cx| after(ACTION_GAP, replay, window, cx)),
                window,
            );
        }
        Action::Click(find) => {
            let control = replay.control.clone();
            when_located(
                find,
                Some(Target::Press),
                control,
                Box::new(move |located, window, cx| {
                    eprintln!(
                        "screenshot click: id={:?} bounds={:?}",
                        located.id, located.bounds
                    );
                    locator::press(&located, window, cx);
                    after(ACTION_GAP, replay, window, cx);
                }),
                window,
            );
        }
        Action::Type { text, into } => {
            let control = replay.control.clone();
            when_located(
                into,
                Some(Target::Field),
                control,
                Box::new(move |located, window, cx| {
                    locator::press(&located, window, cx);
                    when_drawn(
                        Box::new(move |_, window, cx| {
                            if replay.control.cancelled(window, cx) {
                                return;
                            }
                            if let Err(error) = locator::type_text(&text, window, cx) {
                                return replay.control.finish(
                                    Err(ReplayFailure {
                                        state: replay.state.clone(),
                                        step: replay.step,
                                        message: error,
                                    }),
                                    window,
                                    cx,
                                );
                            }
                            after(ACTION_GAP, replay, window, cx);
                        }),
                        window,
                    );
                }),
                window,
            );
        }
    }
}

fn after(delay: Duration, replay: Replay, window: &mut Window, cx: &mut App) {
    window
        .spawn(cx, async move |cx| {
            cx.background_executor().timer(delay).await;
            cx.update(move |window, cx| next(replay, window, cx)).ok();
        })
        .detach();
}

fn when_drawn(then: Drawn, window: &Window) {
    window.on_next_frame(move |window, cx| {
        let frame = locator::fresh_frame(window, cx);
        then(frame, window, cx);
    });
}

fn action_target(
    frame: &[Located],
    find: &Find,
    target: Option<Target>,
) -> Result<Option<Located>, String> {
    let matches: Vec<_> = frame
        .iter()
        .filter(|located| {
            let kind = match (target, located.target) {
                (Some(Target::Press), Target::Press | Target::Field) | (None, _) => true,
                (Some(wanted), actual) => wanted == actual,
            };
            kind && match find {
                Find::Id(id) => located.id.as_deref() == Some(id.as_str()),
                Find::Label(label) => located.label.starts_with(label.as_str()),
            }
        })
        .collect();
    if matches.len() > 1 {
        return Err(format!(
            "ambiguous locator {find} matched {} elements: {matches:#?}",
            matches.len()
        ));
    }
    Ok(matches.first().map(|located| (*located).clone()))
}

fn when_located(
    find: Find,
    target: Option<Target>,
    control: Control,
    found: Found,
    window: &mut Window,
) {
    when_drawn(
        Box::new(move |frame, window, cx| {
            if control.cancelled(window, cx) {
                return;
            }
            {
                let mut watch = watch(&control.watched);
                watch.frames += 1;
                watch.drawn = frame
                    .iter()
                    .map(|located| {
                        format!(
                            "{:?} id={:?} label={:?}",
                            located.target, located.id, located.label
                        )
                    })
                    .collect();
            }
            match action_target(&frame, &find, target) {
                Ok(Some(located)) => found(located, window, cx),
                Ok(None) => when_located(find, target, control, found, window),
                Err(message) => {
                    let failure = {
                        let watch = watch(&control.watched);
                        ReplayFailure {
                            state: watch.state.clone(),
                            step: watch.step,
                            message,
                        }
                    };
                    control.finish(Err(failure), window, cx);
                }
            }
        }),
        window,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Context, IntoElement, ParentElement, Render, Styled, TestAppContext, div, px};
    use std::cell::Cell;
    use std::rc::Rc;

    struct RepaintedTargets(usize);

    impl Render for RepaintedTargets {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().flex().children((0..self.0).map(|_| {
                div()
                    .relative()
                    .w(px(100.))
                    .h(px(40.))
                    .child(locator::probe(
                        Target::Surface,
                        Some("dialog".into()),
                        "search".into(),
                    ))
            }))
        }
    }

    fn replay_after_extra_repaints(cx: &mut TestAppContext, targets: usize) -> bool {
        let (_, cx) = cx.add_window_view(|_, _| RepaintedTargets(targets));
        let found = Rc::new(Cell::new(false));
        let done = found.clone();
        let failure = Rc::new(RefCell::new(None));
        let failed = failure.clone();
        cx.update(|window, cx| {
            locator::start_locating(cx);
            when_located(
                Find::Id("dialog".into()),
                Some(Target::Surface),
                Control {
                    watched: Arc::new(Mutex::new(Watch {
                        state: "search".into(),
                        step: 1,
                        doing: "wait for search".into(),
                        started: Instant::now(),
                        limit: ACTION_LIMIT,
                        frames: 0,
                        drawn: Vec::new(),
                        done: false,
                        failure: None,
                    })),
                    then: Rc::new(RefCell::new(Some(Box::new(move |result, _, _| {
                        *failed.borrow_mut() = result.err();
                    })))),
                },
                Box::new(move |located, _, _| {
                    assert_eq!(located.label.as_ref(), "search");
                    done.set(true);
                }),
                window,
            );
            locator::begin_frame(cx);
            for _ in 0..2 {
                window.refresh();
                window.draw(cx).clear(cx);
            }
            window.simulate_next_frame(cx);
        });
        if targets > 1 {
            assert!(failure.borrow().as_ref().is_some_and(|error| {
                error
                    .message
                    .contains("ambiguous locator id \"dialog\" matched 2 elements")
            }));
        }
        found.get()
    }

    #[gpui::test]
    fn replay_searches_one_fresh_frame_after_extra_repaints(cx: &mut TestAppContext) {
        assert!(replay_after_extra_repaints(cx, 1));
    }

    #[gpui::test]
    fn an_error_completes_once_and_cancels_following_actions(cx: &mut TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| RepaintedTargets(1));
        let completed = Rc::new(Cell::new(0));
        let found = Rc::new(Cell::new(false));
        let calls = completed.clone();
        let failure = ReplayFailure {
            state: "cancelled".into(),
            step: 2,
            message: "typing reached no input".into(),
        };
        let expected = failure.clone();
        let control = Control {
            watched: Arc::new(Mutex::new(Watch {
                state: "cancelled".into(),
                step: 2,
                doing: "type".into(),
                started: Instant::now(),
                limit: ACTION_LIMIT,
                frames: 0,
                drawn: vec![],
                done: false,
                failure: Some(failure),
            })),
            then: Rc::new(RefCell::new(Some(Box::new(move |result, _, _| {
                assert_eq!(result, Err(expected));
                calls.set(calls.get() + 1);
            })))),
        };
        cx.update(|window, cx| {
            let found = found.clone();
            when_located(
                Find::Id("dialog".into()),
                None,
                control.clone(),
                Box::new(move |_, _, _| found.set(true)),
                window,
            );
            window.simulate_next_frame(cx);
            next(
                Replay {
                    state: "cancelled".into(),
                    actions: vec![Action::Key(gpui::Keystroke::parse("x").expect("key"))].into(),
                    step: 2,
                    control: control.clone(),
                },
                window,
                cx,
            );
            control.finish(Ok(()), window, cx);
        });
        assert_eq!(completed.get(), 1);
        assert!(
            !found.get(),
            "a queued target callback must not run after failure"
        );
        assert_eq!(
            watch(&control.watched).step,
            2,
            "the next action must not start"
        );
    }

    #[gpui::test]
    fn replay_still_rejects_two_live_dialogs_after_extra_repaints(cx: &mut TestAppContext) {
        assert!(!replay_after_extra_repaints(cx, 2));
    }

    #[test]
    fn clicks_accept_fields_but_never_read_only_surfaces() {
        let located: Vec<_> = [Target::Surface, Target::Field, Target::Press]
            .into_iter()
            .map(|target| Located {
                target,
                id: None,
                label: if target == Target::Press {
                    "Send"
                } else {
                    "Prompt"
                }
                .into(),
                bounds: Default::default(),
            })
            .collect();
        let find = Find::Label("Prompt".into());
        assert_eq!(
            action_target(&located, &find, Some(Target::Press))
                .expect("unique target")
                .map(|target| target.target),
            Some(Target::Field)
        );
        assert_eq!(
            action_target(&located, &find, Some(Target::Field))
                .expect("unique target")
                .map(|target| target.target),
            Some(Target::Field)
        );
        assert_eq!(
            action_target(&located[..1], &find, None)
                .expect("unique target")
                .map(|target| target.target),
            Some(Target::Surface)
        );
        assert!(
            action_target(&located[..1], &find, Some(Target::Press))
                .expect("no matching target")
                .is_none()
        );
    }

    #[test]
    fn replay_clicks_refuse_a_field_and_button_with_the_same_label_prefix() {
        let rows: Vec<_> = [Target::Field, Target::Press]
            .into_iter()
            .map(|target| Located {
                target,
                id: None,
                label: "Archive".into(),
                bounds: Default::default(),
            })
            .collect();
        assert!(
            action_target(&rows, &Find::Label("Archive".into()), Some(Target::Press))
                .expect_err("ambiguous targets")
                .contains("ambiguous locator label starting \"Archive\"")
        );
    }
}
