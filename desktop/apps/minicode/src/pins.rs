use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{App, AppContext, Context, Entity, FocusHandle, ScrollHandle, Subscription, Task};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::sessions::TasksBlock;
use minicode_ui::draft_files::DraftFile;
use minicode_ui::popover::AnchorSlot;

use crate::machine::Machine;
use crate::settings::appearance::{TasksPlacement, tasks_placement};

mod dock;
mod pill;
mod rows;
mod wire;

pub use pill::pins_pill;
pub use rows::{kind_name, outcome};
pub use wire::{NoteKind, NoteState, SessionNote, choices};

pub const STICKY_NOTES: &str = "Sticky notes";

pub fn is_feed_note(kind: NoteKind) -> bool {
    matches!(kind, NoteKind::Question | NoteKind::Decision)
}

pub fn is_dock_note(kind: NoteKind) -> bool {
    !is_feed_note(kind)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopoverTab {
    Tasks,
    Notes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinAction {
    Answer,
    Approve,
    Change,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinCall {
    Respond {
        note_id: String,
        action: PinAction,
        text: Option<String>,
        choices: Vec<String>,
    },
    Dismiss {
        note_id: String,
    },
}

impl PinCall {
    fn note_id(&self) -> &str {
        match self {
            PinCall::Respond { note_id, .. } | PinCall::Dismiss { note_id } => note_id,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallError {
    Resolved,
    Failed(String),
}

pub trait PinsLink {
    fn call(&self, call: PinCall, files: Vec<DraftFile>, cx: &App) -> Task<Result<(), CallError>>;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PinCounts {
    pub open: usize,
    pub resolved: usize,
}

pub fn pin_counts(notes: &[SessionNote]) -> PinCounts {
    notes.iter().filter(|note| is_dock_note(note.kind)).fold(
        PinCounts::default(),
        |counts, note| {
            if note.state == NoteState::Open {
                PinCounts {
                    open: counts.open + 1,
                    ..counts
                }
            } else {
                PinCounts {
                    resolved: counts.resolved + 1,
                    ..counts
                }
            }
        },
    )
}

pub fn resolved_label(count: usize) -> String {
    format!("{count} resolved")
}

pub struct SessionPins {
    link: Rc<dyn PinsLink>,
    notes: Vec<SessionNote>,
    notes_generation: u64,
    tasks: Option<TasksBlock>,
    tasks_open: Option<bool>,
    tasks_scroll: ScrollHandle,
    resolved_open: bool,
    pending: HashSet<String>,
    note_errors: HashMap<String, String>,
    feed_error: Option<String>,
    source: Option<(Machine, String)>,
    pill_open: bool,
    popover_tab: Option<PopoverTab>,
    fold_done: Option<bool>,
    pill_anchor: AnchorSlot,
    popover_focus: Option<FocusHandle>,
    _follow: Option<Task<()>>,
}

impl SessionPins {
    pub fn new(link: Rc<dyn PinsLink>) -> Self {
        Self {
            link,
            notes: Vec::new(),
            notes_generation: 0,
            tasks: None,
            tasks_open: None,
            tasks_scroll: ScrollHandle::new(),
            resolved_open: false,
            pending: HashSet::new(),
            note_errors: HashMap::new(),
            feed_error: None,
            source: None,
            pill_open: false,
            popover_tab: None,
            fold_done: None,
            pill_anchor: AnchorSlot::default(),
            popover_focus: None,
            _follow: None,
        }
    }

    pub fn for_machine(machine: Machine, session_id: String, cx: &mut Context<Self>) -> Self {
        let mut pins = Self::new(Rc::new(wire::MachineLink(machine.clone())));
        pins.source = Some((machine, session_id));
        pins.retry(cx);
        pins
    }

    #[cfg(test)]
    pub(crate) fn replace_link(&mut self, link: Rc<dyn PinsLink>) {
        self.link = link;
        self._follow = None;
    }

    fn follow(machine: &Machine, session_id: String, cx: &mut Context<Self>) -> Task<()> {
        let subscribed = wire::subscribe(machine, session_id, cx);
        cx.spawn(async move |pins, cx| {
            let mut feed = match subscribed {
                Ok(feed) => feed,
                Err(error) => {
                    let _ = pins.update(cx, |pins, cx| pins.fail(error, cx));
                    return;
                }
            };
            while let Some(step) = feed.next().await {
                let kept = pins.update(cx, |pins, cx| match step {
                    Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                        pins.apply(data.notes, cx);
                        true
                    }
                    Ok(Step::End { reason, .. }) => {
                        pins.fail(reason.as_str().to_owned(), cx);
                        false
                    }
                    Ok(_) => true,
                    Err(error) => {
                        pins.fail(error.to_string(), cx);
                        false
                    }
                });
                if !matches!(kept, Ok(true)) {
                    return;
                }
            }
            let _ = pins.update(cx, |pins, cx| pins.fail("Connection closed".into(), cx));
        })
    }

    pub(crate) fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        self.feed_error = Some(error);
        cx.notify();
    }

    pub(crate) fn retry(&mut self, cx: &mut Context<Self>) {
        if (self._follow.is_none() || self.feed_error.is_some())
            && let Some((machine, id)) = &self.source
            && machine.status(cx).is_some()
        {
            self._follow = Some(Self::follow(machine, id.clone(), cx));
        }
    }

    pub fn apply(&mut self, notes: Vec<SessionNote>, cx: &mut Context<Self>) {
        self.feed_error = None;
        self.note_errors.retain(|id, _| {
            notes
                .iter()
                .any(|note| note.id == *id && note.state == NoteState::Open)
        });
        self.notes = notes;
        self.notes_generation = self.notes_generation.wrapping_add(1);
        self.close_pill_when_empty();
        cx.notify();
    }

    pub fn set_tasks(&mut self, tasks: Option<&TasksBlock>, cx: &mut Context<Self>) {
        if self.tasks.as_ref() == tasks {
            return;
        }
        let was_unfinished = tasks_unfinished(self.tasks.as_ref());
        let now_unfinished = tasks_unfinished(tasks);
        let restarted = match (self.tasks.as_ref(), tasks) {
            (Some(previous), Some(next)) => {
                minicode_app_client::rules::task_list::task_counts(&next.items).done
                    < minicode_app_client::rules::task_list::task_counts(&previous.items).done
            }
            _ => false,
        };
        if tasks.is_none() || was_unfinished != now_unfinished || restarted {
            self.tasks_open = None;
            self.fold_done = None;
        }
        if was_unfinished && !now_unfinished && self.counts().open == 0 && self.feed_error.is_none()
        {
            self.pill_open = false;
        }
        self.tasks = tasks.cloned();
        if self.is_tasks_open() || (self.pill_open && self.active_tab() == PopoverTab::Tasks) {
            self.reveal_active_task(cx);
        }
        self.close_pill_when_empty();
        cx.notify();
    }

    pub(super) fn is_tasks_open(&self) -> bool {
        self.tasks_open
            .unwrap_or_else(|| tasks_unfinished(self.tasks.as_ref()))
    }

    pub(super) fn has_tasks(&self) -> bool {
        self.tasks.as_ref().is_some_and(|tasks| {
            !minicode_app_client::rules::task_list::shown_task_items(&tasks.items).is_empty()
        })
    }

    pub(super) fn has_notes(&self) -> bool {
        self.feed_error.is_some() || self.notes.iter().any(|note| is_dock_note(note.kind))
    }

    pub(super) fn active_tab(&self) -> PopoverTab {
        let has_tasks = self.has_tasks();
        let has_notes = self.has_notes();
        if has_tasks && has_notes {
            self.popover_tab.unwrap_or_else(|| {
                if self.feed_error.is_some() {
                    PopoverTab::Notes
                } else {
                    PopoverTab::Tasks
                }
            })
        } else if has_tasks {
            PopoverTab::Tasks
        } else {
            PopoverTab::Notes
        }
    }

    pub(super) fn is_fold_done(&self, tasks: &TasksBlock) -> bool {
        self.fold_done
            .unwrap_or_else(|| crate::task_card::default_fold_done(tasks))
    }

    pub(crate) fn set_popover_tab(&mut self, tab: PopoverTab, cx: &mut Context<Self>) {
        if self.active_tab() == tab && self.popover_tab == Some(tab) {
            return;
        }
        self.popover_tab = Some(tab);
        if tab == PopoverTab::Tasks {
            self.reveal_active_task(cx);
        }
        cx.notify();
    }

    pub(super) fn toggle_fold_done(&mut self, cx: &mut Context<Self>) {
        let Some(tasks) = &self.tasks else {
            return;
        };
        let next = !self.is_fold_done(tasks);
        self.fold_done = Some(next);
        cx.notify();
    }

    fn reveal_active_task(&self, cx: &App) {
        let Some(tasks) = &self.tasks else {
            return;
        };
        if tasks_placement(cx) == TasksPlacement::Floating {
            crate::task_card::reveal_floating_task(
                tasks,
                self.is_fold_done(tasks),
                &self.tasks_scroll,
            );
        } else {
            crate::task_card::reveal_current_task(tasks, &self.tasks_scroll);
        }
    }

    fn close_pill_when_empty(&mut self) {
        if !self.has_content() {
            self.pill_open = false;
            self.popover_tab = None;
        }
    }

    pub fn shown_tasks(&self) -> Option<&str> {
        self.tasks.as_ref().map(|tasks| tasks.id.as_str())
    }

    pub fn notes(&self) -> &[SessionNote] {
        &self.notes
    }

    pub fn notes_generation(&self) -> u64 {
        self.notes_generation
    }

    pub fn open_feed_notes(&self) -> Vec<SessionNote> {
        self.notes
            .iter()
            .filter(|note| is_feed_note(note.kind) && note.state == NoteState::Open)
            .cloned()
            .collect()
    }

    pub fn is_pending(&self, note_id: &str) -> bool {
        self.pending.contains(note_id)
    }

    pub fn feed_error(&self) -> Option<&str> {
        self.feed_error.as_deref()
    }

    pub fn note_error(&self, note_id: &str) -> Option<&str> {
        self.note_errors.get(note_id).map(String::as_str)
    }

    pub(super) fn dock_error(&self) -> Option<&str> {
        self.notes
            .iter()
            .filter(|note| is_dock_note(note.kind))
            .find_map(|note| self.note_errors.get(&note.id).map(String::as_str))
    }

    pub fn counts(&self) -> PinCounts {
        pin_counts(&self.notes)
    }

    pub fn has_content(&self) -> bool {
        self.feed_error.is_some() || self.has_tasks() || self.counts().open > 0
    }

    pub fn send(&mut self, call: PinCall, files: Vec<DraftFile>, cx: &mut Context<Self>) {
        let note_id = call.note_id().to_owned();
        if self.feed_error.is_some() || !self.pending.insert(note_id.clone()) {
            return;
        }
        self.note_errors.remove(&note_id);
        let sent = self.link.call(call, files, cx);
        cx.notify();
        cx.spawn(async move |pins, cx| {
            let answer = sent.await;
            let _ = pins.update(cx, |pins, cx| {
                pins.pending.remove(&note_id);
                match answer {
                    Ok(()) | Err(CallError::Resolved) => {
                        pins.note_errors.remove(&note_id);
                    }
                    Err(CallError::Failed(error)) => {
                        pins.note_errors.insert(note_id, error);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_tasks(&mut self, cx: &mut Context<Self>) {
        let open = !self.is_tasks_open();
        self.tasks_open = Some(open);
        if open && let Some(tasks) = &self.tasks {
            crate::task_card::reveal_current_task(tasks, &self.tasks_scroll);
        }
        cx.notify();
    }

    pub(crate) fn set_pill_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.pill_open == open {
            return;
        }
        self.pill_open = open;
        if open && self.active_tab() == PopoverTab::Tasks {
            self.reveal_active_task(cx);
        }
        cx.notify();
    }
}

fn tasks_unfinished(tasks: Option<&TasksBlock>) -> bool {
    tasks.is_some_and(|tasks| {
        minicode_app_client::rules::task_list::current_task_index(&tasks.items).is_some()
    })
}

pub fn follow_session<V: 'static>(
    machine: &Machine,
    session_id: &str,
    cx: &mut Context<V>,
) -> (Entity<SessionPins>, Subscription) {
    let pins = cx.new(|cx| SessionPins::for_machine(machine.clone(), session_id.to_owned(), cx));
    let changed = cx.observe(&pins, |_, _, cx| cx.notify());
    (pins, changed)
}

#[cfg(test)]
mod tests;
