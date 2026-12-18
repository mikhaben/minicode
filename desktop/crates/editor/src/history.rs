use crate::selection::Selection;
use std::time::{Duration, Instant};

pub const NEW_GROUP_DELAY: Duration = Duration::from_millis(500);
const MAX_GROUPS: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditKind {
    Input,
    Delete,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub at: usize,
    pub removed: String,
    pub inserted: String,
}

impl Change {
    pub fn inverse(&self) -> Change {
        Change {
            at: self.at,
            removed: self.inserted.clone(),
            inserted: self.removed.clone(),
        }
    }

    fn touches(&self, next: &Change) -> bool {
        let end = self.at + self.inserted.len();
        let next_end = next.at + next.removed.len();
        next.at <= end && next_end >= self.at
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Group {
    pub changes: Vec<Change>,
    pub before: Selection,
    pub after: Selection,
    kind: EditKind,
    last: Instant,
}

#[derive(Debug, Default)]
pub(crate) struct History {
    undo: Vec<Group>,
    redo: Vec<Group>,
    boundary: bool,
}

impl History {
    pub fn record(
        &mut self,
        changes: Vec<Change>,
        kind: EditKind,
        before: Selection,
        after: Selection,
        now: Instant,
    ) {
        if changes.is_empty() {
            return;
        }
        self.redo.clear();
        let joins = !self.boundary
            && kind != EditKind::Other
            && changes.len() == 1
            && self.undo.last().is_some_and(|group| {
                group.kind == kind
                    && now.saturating_duration_since(group.last) < NEW_GROUP_DELAY
                    && group
                        .changes
                        .last()
                        .is_some_and(|last| last.touches(&changes[0]))
            });
        self.boundary = false;
        if joins && let Some(group) = self.undo.last_mut() {
            group.changes.extend(changes);
            group.after = after;
            group.last = now;
            return;
        }
        if self.undo.len() >= MAX_GROUPS {
            self.undo.remove(0);
        }
        self.undo.push(Group {
            changes,
            before,
            after,
            kind,
            last: now,
        });
    }

    pub fn break_group(&mut self) {
        self.boundary = true;
    }

    pub fn pop_undo(&mut self) -> Option<Group> {
        let group = self.undo.pop()?;
        self.redo.push(group.clone());
        self.boundary = true;
        Some(group)
    }

    pub fn pop_redo(&mut self) -> Option<Group> {
        let group = self.redo.pop()?;
        self.undo.push(group.clone());
        self.boundary = true;
        Some(group)
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}
