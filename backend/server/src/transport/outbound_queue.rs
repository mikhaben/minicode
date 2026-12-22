use std::collections::{HashMap, VecDeque};

use axum::extract::ws::{CloseFrame, Message};

use super::{CONTROL_BYTES, Completion, FrameLane, Out, Priority, Queued, SubFrame, text_messages};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Group {
    Request(u64),
    Subscription(usize),
}

pub(super) struct Item {
    pub(super) messages: VecDeque<Message>,
    pub(super) end: Option<SubFrame>,
    pub(super) completion: Completion,
    pub(super) started: bool,
    pub(super) close: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Tier {
    Control,
    Priority(Priority),
}

struct GroupEntry {
    priority: Priority,
    items: VecDeque<Item>,
}

#[derive(Default)]
pub(super) struct Queue {
    control: VecDeque<Item>,
    groups: HashMap<Group, GroupEntry>,
    turns: [VecDeque<Group>; Priority::COUNT],
}

impl Queue {
    pub(super) fn add(&mut self, queued: Queued, multiplexed: bool, part_bytes: usize) {
        let Queued {
            out,
            mut completion,
        } = queued;
        let mut end = None;
        let mut close = false;
        let (slot, messages) = match out {
            Out::Text {
                text,
                request,
                lane,
            } => {
                let raw_bytes = text.len();
                let messages = text_messages(text, multiplexed, part_bytes);
                let slot = self.request_slot(request, lane, raw_bytes, messages.len());
                (slot, messages)
            }
            Out::Prepared {
                messages,
                raw_bytes,
                request,
                lane,
            } => {
                let slot = self.request_slot(request, lane, raw_bytes, messages.len());
                (slot, messages)
            }
            Out::Piece {
                text,
                request,
                priority,
            } => (
                Some((Group::Request(request), priority)),
                [Message::Text(text.into())].into(),
            ),
            Out::Sub { sub, frame } => {
                let slot = Some((
                    Group::Subscription(std::sync::Arc::as_ptr(&sub) as usize),
                    sub.priority(),
                ));
                let messages = match frame {
                    SubFrame::Text { text, cursor } => {
                        completion.cursor = Some(cursor);
                        text_messages(text, multiplexed, part_bytes)
                    }
                    SubFrame::Prepared {
                        messages,
                        cursor,
                        credit,
                        ..
                    } => {
                        completion.cursor = cursor;
                        completion.credit = credit;
                        messages
                    }
                    SubFrame::Piece {
                        text,
                        cursor,
                        credit,
                    } => {
                        completion.cursor = cursor;
                        completion.credit = Some(credit);
                        [Message::Text(text.into())].into()
                    }
                    SubFrame::Binary {
                        frame,
                        cursor,
                        credit,
                    } => {
                        completion.cursor = cursor;
                        completion.credit = credit;
                        [Message::Binary(frame.into())].into()
                    }
                    frame @ SubFrame::End { .. } => {
                        end = Some(frame);
                        VecDeque::new()
                    }
                };
                (slot, messages)
            }
            Out::Close { bye, code } => {
                close = true;
                (
                    None,
                    [
                        Message::Text(bye.into()),
                        Message::Close(Some(CloseFrame {
                            code,
                            reason: "".into(),
                        })),
                    ]
                    .into(),
                )
            }
        };
        let item = Item {
            messages,
            end,
            completion,
            started: false,
            close,
        };
        match slot {
            None => self.control.push_back(item),
            Some((group, priority)) => {
                if let Some(entry) = self.groups.get_mut(&group) {
                    entry.items.push_back(item);
                } else {
                    self.turns[priority.index()].push_back(group);
                    self.groups.insert(
                        group,
                        GroupEntry {
                            priority,
                            items: [item].into(),
                        },
                    );
                }
            }
        }
    }

    fn request_slot(
        &self,
        request: Option<u64>,
        lane: FrameLane,
        raw_bytes: usize,
        parts_count: usize,
    ) -> Option<(Group, Priority)> {
        let request = request?;
        let group = Group::Request(request);
        if self.groups.contains_key(&group) {
            return Some((group, lane.priority()));
        }
        match lane {
            FrameLane::ControlOrP0 if raw_bytes <= CONTROL_BYTES && parts_count <= 1 => None,
            FrameLane::ControlOrP0 => Some((group, Priority::P0)),
            FrameLane::Priority(priority) => Some((group, priority)),
        }
    }

    pub(super) fn next(&mut self) -> Option<(Option<(Group, Priority)>, Item)> {
        if let Some(item) = self.control.pop_front() {
            return Some((None, item));
        }
        for ring in &mut self.turns {
            while let Some(group) = ring.pop_front() {
                let Some(entry) = self.groups.get_mut(&group) else {
                    continue;
                };
                if let Some(item) = entry.items.pop_front() {
                    return Some((Some((group, entry.priority)), item));
                }
            }
        }
        None
    }

    pub(super) fn after(&mut self, slot: Option<(Group, Priority)>, unfinished: Option<Item>) {
        if let Some((group, priority)) = slot {
            if let Some(entry) = self.groups.get_mut(&group) {
                if let Some(item) = unfinished {
                    entry.items.push_front(item);
                }
                if entry.items.is_empty() {
                    self.groups.remove(&group);
                } else {
                    self.turns[priority.index()].push_back(group);
                }
            }
        } else if let Some(item) = unfinished {
            self.control.push_front(item);
        }
    }

    pub(super) fn peek_tier(&self) -> Option<Tier> {
        if !self.control.is_empty() {
            return Some(Tier::Control);
        }
        for (index, ring) in self.turns.iter().enumerate() {
            if !ring.is_empty() {
                return Some(Tier::Priority(Priority::from_index(index)));
            }
        }
        None
    }
}
