use std::rc::Rc;
use std::time::Duration;

use gpui::{App, AppContext, Context, Entity, Global, SharedString, Task};

pub const FINISHED_FOR: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WorkId(u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    Unmeasured,
    Counted {
        done: usize,
        total: usize,
    },
    Step {
        label: SharedString,
        index: usize,
        total: usize,
    },
    Bytes {
        done: u64,
        total: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    Done,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub at: usize,
    pub name: SharedString,
    pub reason: SharedString,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Dialog,
    Notice,
    Hidden,
}

type Act = Rc<dyn Fn(&mut App)>;

pub struct Stop {
    pub asked: bool,
    run: Act,
}

pub struct Work {
    pub title: SharedString,
    pub state: State,
    pub progress: Progress,
    pub refusals: Vec<Refusal>,
    pub problem: Option<SharedString>,
    pub stop: Option<Stop>,
    retry: Option<Act>,
    place: Place,
    targets: Vec<String>,
    tasks: Vec<Task<()>>,
    closing: Option<Task<()>>,
}

impl Work {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            state: State::Running,
            progress: Progress::Unmeasured,
            refusals: Vec::new(),
            problem: None,
            stop: None,
            retry: None,
            place: Place::Notice,
            targets: Vec::new(),
            tasks: Vec::new(),
            closing: None,
        }
    }

    pub fn in_dialog(mut self) -> Self {
        self.place = Place::Dialog;
        self
    }

    pub fn progress(mut self, progress: Progress) -> Self {
        self.progress = progress;
        self
    }

    pub fn targets(mut self, targets: impl IntoIterator<Item = String>) -> Self {
        self.targets = targets.into_iter().collect();
        self
    }

    pub fn stop(mut self, run: impl Fn(&mut App) + 'static) -> Self {
        self.stop = Some(Stop {
            asked: false,
            run: Rc::new(run),
        });
        self
    }

    pub fn retry(mut self, run: impl Fn(&mut App) + 'static) -> Self {
        self.retry = Some(Rc::new(run));
        self
    }

    pub fn retries(&self) -> bool {
        self.state == State::Failed && self.retry.is_some()
    }

    pub fn running(&self) -> bool {
        self.state == State::Running
    }
}

#[derive(Default)]
pub struct Background {
    works: Vec<(WorkId, Work)>,
    last: u64,
}

struct Shared(Entity<Background>);
impl Global for Shared {}

impl Background {
    pub fn shared(cx: &mut App) -> Entity<Self> {
        if let Some(shared) = cx.try_global::<Shared>() {
            return shared.0.clone();
        }
        let background = cx.new(|_| Self::default());
        cx.set_global(Shared(background.clone()));
        background
    }

    pub fn shown(&self) -> impl Iterator<Item = (WorkId, &Work)> {
        self.placed(Place::Notice)
    }

    pub fn hidden(&self) -> impl Iterator<Item = (WorkId, &Work)> {
        self.placed(Place::Hidden)
    }

    fn placed(&self, place: Place) -> impl Iterator<Item = (WorkId, &Work)> {
        self.works
            .iter()
            .filter(move |(_, work)| work.place == place)
            .map(|(id, work)| (*id, work))
    }

    fn change(&mut self, id: WorkId, change: impl FnOnce(&mut Work), cx: &mut Context<Self>) {
        if let Some((_, work)) = self.works.iter_mut().find(|(known, _)| *known == id) {
            change(work);
            cx.notify();
        }
    }

    fn remove(&mut self, id: WorkId, cx: &mut Context<Self>) {
        self.works.retain(|(known, _)| *known != id);
        cx.notify();
    }

    fn settle(
        &mut self,
        id: WorkId,
        state: State,
        title: SharedString,
        problem: Option<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let Some((_, work)) = self.works.iter_mut().find(|(known, _)| *known == id) else {
            return;
        };
        if work.place == Place::Dialog {
            self.remove(id, cx);
            return;
        }
        if state == State::Done && work.refusals.is_empty() {
            work.closing = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FINISHED_FOR).await;
                let _ = this.update(cx, |this, cx| this.remove(id, cx));
            }));
        }
        work.place = Place::Notice;
        work.state = state;
        work.title = title;
        work.problem = problem;
        work.stop = None;
        work.targets.clear();
        work.tasks.clear();
        cx.notify();
    }
}

fn update<R>(
    cx: &mut App,
    change: impl FnOnce(&mut Background, &mut Context<Background>) -> R,
) -> R {
    Background::shared(cx).update(cx, change)
}

pub fn start(work: Work, cx: &mut App) -> WorkId {
    update(cx, |background, cx| {
        background.last += 1;
        let id = WorkId(background.last);
        background.works.push((id, work));
        cx.notify();
        id
    })
}

pub fn hold(id: WorkId, tasks: Vec<Task<()>>, cx: &mut App) {
    update(cx, |background, cx| {
        background.change(id, |work| work.tasks = tasks, cx);
    });
}

pub fn reveal(id: WorkId, cx: &mut App) {
    update(cx, |background, cx| {
        background.change(id, |work| work.place = Place::Notice, cx);
    });
}

pub fn progress(id: WorkId, progress: Progress, cx: &mut App) {
    update(cx, |background, cx| {
        background.change(id, |work| work.progress = progress, cx);
    });
}

pub fn dismiss(id: WorkId, cx: &mut App) {
    update(cx, |background, cx| {
        let running = background
            .works
            .iter()
            .any(|(known, work)| *known == id && work.running());
        match running {
            true => background.change(id, |work| work.place = Place::Hidden, cx),
            false => background.remove(id, cx),
        }
    });
}

pub fn advance(id: WorkId, target: &str, refused: Option<(String, String)>, cx: &mut App) {
    update(cx, |background, cx| {
        background.change(
            id,
            |work| {
                work.targets.retain(|known| known != target);
                if let Progress::Counted { done, .. } = &mut work.progress {
                    if let Some((name, reason)) = refused {
                        work.refusals.push(Refusal {
                            at: *done,
                            name: name.into(),
                            reason: reason.into(),
                        });
                    }
                    *done += 1;
                }
            },
            cx,
        );
    });
}

pub fn finish(id: WorkId, title: impl Into<SharedString>, cx: &mut App) {
    let title = title.into();
    update(cx, |background, cx| {
        background.settle(id, State::Done, title, None, cx)
    });
}

pub fn fail(
    id: WorkId,
    title: impl Into<SharedString>,
    problem: impl Into<SharedString>,
    cx: &mut App,
) {
    let (title, problem) = (title.into(), problem.into());
    update(cx, |background, cx| {
        background.settle(id, State::Failed, title, Some(problem), cx)
    });
}

pub fn forget(id: WorkId, cx: &mut App) {
    update(cx, |background, cx| background.remove(id, cx));
}

pub fn stop(id: WorkId, cx: &mut App) {
    let run = update(cx, |background, cx| {
        let mut run = None;
        background.change(
            id,
            |work| {
                if let Some(stop) = work.stop.as_mut().filter(|stop| !stop.asked) {
                    stop.asked = true;
                    run = Some(stop.run.clone());
                }
            },
            cx,
        );
        run
    });
    if let Some(run) = run {
        run(cx);
    }
}

pub fn retry(id: WorkId, cx: &mut App) {
    let run = update(cx, |background, cx| {
        let run = background
            .works
            .iter()
            .find(|(known, work)| *known == id && work.retries())
            .and_then(|(_, work)| work.retry.clone());
        if run.is_some() {
            background.remove(id, cx);
        }
        run
    });
    if let Some(run) = run {
        run(cx);
    }
}

pub fn works_on(target: &str, cx: &App) -> bool {
    cx.try_global::<Shared>().is_some_and(|shared| {
        shared
            .0
            .read(cx)
            .works
            .iter()
            .any(|(_, work)| work.targets.iter().any(|known| known == target))
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use gpui::TestAppContext;

    use super::*;

    fn titles(cx: &mut TestAppContext) -> Vec<String> {
        cx.update(|cx| {
            Background::shared(cx)
                .read(cx)
                .shown()
                .map(|(_, work)| work.title.to_string())
                .collect()
        })
    }

    #[gpui::test]
    fn work_its_open_dialog_reports_never_adds_a_notice(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let id = start(Work::new("Creating").in_dialog(), cx);
            fail(id, "Couldn’t create", "taken", cx);
            reveal(id, cx);
        });
        assert!(titles(cx).is_empty());
    }

    #[gpui::test]
    fn closing_the_dialog_shows_the_work_and_its_end_then_leaves(cx: &mut TestAppContext) {
        let id = cx.update(|cx| start(Work::new("Creating").in_dialog(), cx));
        assert!(titles(cx).is_empty());
        cx.update(|cx| reveal(id, cx));
        assert_eq!(titles(cx), ["Creating"]);
        cx.update(|cx| finish(id, "Created", cx));
        assert_eq!(titles(cx), ["Created"]);
        cx.executor().advance_clock(FINISHED_FOR);
        cx.run_until_parked();
        assert!(titles(cx).is_empty());
    }

    #[gpui::test]
    fn a_dismissed_notice_keeps_the_work_and_returns_with_its_failure(cx: &mut TestAppContext) {
        let id = cx.update(|cx| start(Work::new("Removing").targets(["a".into()]), cx));
        cx.update(|cx| dismiss(id, cx));
        assert!(titles(cx).is_empty());
        cx.update(|cx| {
            let background = Background::shared(cx);
            assert_eq!(background.read(cx).hidden().count(), 1);
            reveal(id, cx);
            assert_eq!(background.read(cx).shown().count(), 1);
            dismiss(id, cx);
        });
        assert!(cx.update(|cx| works_on("a", cx)));
        cx.update(|cx| fail(id, "Couldn’t remove", "busy", cx));
        assert_eq!(titles(cx), ["Couldn’t remove"]);
        assert!(!cx.update(|cx| works_on("a", cx)));
        cx.executor().advance_clock(FINISHED_FOR * 2);
        cx.run_until_parked();
        assert_eq!(
            titles(cx),
            ["Couldn’t remove"],
            "a failure waits to be read"
        );
        cx.update(|cx| {
            dismiss(id, cx);
            assert_eq!(Background::shared(cx).read(cx).hidden().count(), 0);
        });
        assert!(titles(cx).is_empty());
    }

    #[gpui::test]
    fn stop_runs_once_and_counting_releases_each_target(cx: &mut TestAppContext) {
        let asked = Rc::new(Cell::new(0));
        let seen = asked.clone();
        let id = cx.update(|cx| {
            start(
                Work::new("Removing")
                    .progress(Progress::Counted { done: 0, total: 2 })
                    .targets(["a".into(), "b".into()])
                    .stop(move |_| seen.set(seen.get() + 1)),
                cx,
            )
        });
        cx.update(|cx| {
            advance(id, "a", None, cx);
            stop(id, cx);
            stop(id, cx);
        });
        assert_eq!(asked.get(), 1);
        cx.update(|cx| {
            assert!(!works_on("a", cx) && works_on("b", cx));
            let background = Background::shared(cx);
            let (_, work) = background.read(cx).shown().next().expect("running work");
            assert_eq!(work.progress, Progress::Counted { done: 1, total: 2 });
        });
    }

    #[gpui::test]
    fn a_refusal_keeps_its_place_in_the_count_and_waits_to_be_read(cx: &mut TestAppContext) {
        let id = cx.update(|cx| {
            let id = start(
                Work::new("Removing").progress(Progress::Counted { done: 0, total: 2 }),
                cx,
            );
            advance(id, "a", None, cx);
            advance(id, "b", Some(("b".into(), "busy".into())), cx);
            finish(id, "Removed 1 of 2", cx);
            id
        });
        cx.executor().advance_clock(FINISHED_FOR * 2);
        cx.run_until_parked();
        assert_eq!(titles(cx), ["Removed 1 of 2"]);
        cx.update(|cx| {
            let background = Background::shared(cx);
            let background = background.read(cx);
            let (shown, work) = background.shown().next().expect("the result");
            assert_eq!((shown, work.refusals[0].at), (id, 1));
        });
    }

    #[gpui::test]
    fn retry_replaces_a_failure_and_never_repeats_running_work(cx: &mut TestAppContext) {
        let asked = Rc::new(Cell::new(0));
        let seen = asked.clone();
        cx.update(|cx| {
            let id = start(
                Work::new("Deleting").retry(move |_| seen.set(seen.get() + 1)),
                cx,
            );
            retry(id, cx);
            fail(id, "Couldn’t delete", "offline", cx);
            retry(id, cx);
            retry(id, cx);
        });
        assert_eq!(asked.get(), 1);
        assert!(titles(cx).is_empty());
    }
}
