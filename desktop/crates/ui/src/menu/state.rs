use gpui::{Context, FocusHandle, Task, Window};
use std::time::Duration;

use super::{MenuAction, MenuEntry, MenuItem, SelectHandler, enabled, step};
use crate::popover::AnchorSlot;

const CLOSE_GRACE: Duration = Duration::from_millis(100);

#[derive(Clone)]
pub(super) struct Level {
    pub active: Option<usize>,
    pub highlighted: bool,
    pub open: Option<usize>,
    pub rows: Vec<AnchorSlot>,
    pub surface: AnchorSlot,
    pub scroll: gpui::ScrollHandle,
    pub scrollbar: crate::scrollbar::ScrollbarState,
    pub scrollable_len: usize,
}

impl Level {
    fn new(entries: &[MenuEntry], keyboard: bool, scrollable_len: usize) -> Self {
        Self {
            active: keyboard
                .then(|| enabled(entries).first().copied())
                .flatten(),
            highlighted: keyboard,
            open: None,
            rows: entries.iter().map(|_| AnchorSlot::default()).collect(),
            surface: AnchorSlot::default(),
            scroll: gpui::ScrollHandle::new(),
            scrollbar: crate::scrollbar::ScrollbarState::default(),
            scrollable_len,
        }
    }
}

impl Level {
    fn reveal_active(&self) {
        let Some(index) = self.active else {
            return;
        };
        if index >= self.scrollable_len {
            return;
        }
        let Some(row) = self.rows.get(index).and_then(|slot| slot.bounds()) else {
            return;
        };
        let view = self.scroll.bounds();
        let shift = if row.top() < view.top() {
            view.top() - row.top()
        } else if row.bottom() > view.bottom() {
            view.bottom() - row.bottom()
        } else {
            return;
        };
        let offset = self.scroll.offset();
        let lowest = -self.scroll.max_offset().y;
        self.scroll.set_offset(gpui::point(
            offset.x,
            (offset.y + shift).clamp(lowest, gpui::px(0.)),
        ));
    }
}

pub(super) struct MenuState {
    pub focus: FocusHandle,
    pub focused: bool,
    pub levels: Vec<Level>,
    closing: Option<Task<()>>,
    initial: Option<usize>,
}

impl MenuState {
    pub fn new(
        entries: &[MenuEntry],
        keyboard: bool,
        initial: Option<usize>,
        scrollable_len: usize,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut root = Level::new(entries, keyboard, scrollable_len);
        root.active = initial
            .filter(|index| enabled(entries).contains(index))
            .or(root.active);
        root.highlighted = keyboard;
        Self {
            focus: cx.focus_handle(),
            focused: false,
            levels: vec![root],
            closing: None,
            initial,
        }
    }

    pub fn entries_at<'a>(&self, root: &'a [MenuEntry], depth: usize) -> Option<&'a [MenuEntry]> {
        let mut entries = root;
        for level in self.levels.iter().take(depth) {
            let MenuEntry::Item(MenuItem {
                action: MenuAction::Submenu(children),
                ..
            }) = entries.get(level.open?)?
            else {
                return None;
            };
            entries = children;
        }
        Some(entries)
    }

    pub fn sync(&mut self, root: &[MenuEntry], initial: Option<usize>, scrollable_len: usize) {
        if self.initial != initial {
            self.initial = initial;
            self.levels.truncate(1);
            self.levels[0].open = None;
            self.levels[0].active = initial.filter(|index| enabled(root).contains(index));
            self.levels[0].highlighted = false;
        }
        for depth in 0..self.levels.len() {
            let Some(entries) = self.entries_at(root, depth) else {
                self.levels.truncate(depth);
                break;
            };
            let level = &mut self.levels[depth];
            level.scrollable_len = if depth == 0 {
                scrollable_len.min(entries.len())
            } else {
                entries.len()
            };
            level.rows.resize_with(entries.len(), AnchorSlot::default);
            let enabled = enabled(entries);
            if level.active.is_some_and(|index| !enabled.contains(&index)) {
                level.active = enabled.first().copied();
            }
            if level.open.is_some_and(|index| {
                !matches!(entries.get(index), Some(MenuEntry::Item(MenuItem {
                    action: MenuAction::Submenu(children), disabled: false, ..
                })) if !children.is_empty())
            }) {
                level.open = None;
                self.levels.truncate(depth + 1);
                break;
            }
        }
    }

    pub fn move_selection(&mut self, root: &[MenuEntry], forward: bool, to_edge: bool) {
        self.closing = None;
        let depth = self.levels.len() - 1;
        let Some(entries) = self.entries_at(root, depth) else {
            return;
        };
        let enabled = enabled(entries);
        let level = &mut self.levels[depth];
        level.active = if to_edge {
            if forward {
                enabled.first().copied()
            } else {
                enabled.last().copied()
            }
        } else {
            step(&enabled, level.active, forward)
        };
        level.highlighted = true;
        level.reveal_active();
    }

    fn open(&mut self, depth: usize, index: usize, children: &[MenuEntry], keyboard: bool) {
        self.closing = None;
        self.levels[depth].active = Some(index);
        self.levels[depth].highlighted = keyboard;
        if self.levels[depth].open == Some(index) && self.levels.len() > depth + 1 && !keyboard {
            return;
        }
        self.levels[depth].open = Some(index);
        self.levels.truncate(depth + 1);
        self.levels
            .push(Level::new(children, keyboard, children.len()));
    }

    pub fn activate(&mut self, root: &[MenuEntry], only_submenu: bool) -> Option<SelectHandler> {
        self.closing = None;
        let depth = self.levels.len() - 1;
        let index = self.levels[depth].active.or_else(|| {
            self.entries_at(root, depth)
                .and_then(|entries| enabled(entries).first().copied())
        })?;
        self.pick(root, depth, index, only_submenu, true)
    }

    pub fn pick(
        &mut self,
        root: &[MenuEntry],
        depth: usize,
        index: usize,
        only_submenu: bool,
        keyboard: bool,
    ) -> Option<SelectHandler> {
        let MenuEntry::Item(item) = self.entries_at(root, depth)?.get(index)? else {
            return None;
        };
        if item.disabled {
            return None;
        }
        match &item.action {
            MenuAction::Select(handler) => (!only_submenu).then(|| handler.clone()),
            MenuAction::Submenu(children) => {
                if !children.is_empty() {
                    self.open(depth, index, children, keyboard);
                }
                None
            }
        }
    }

    pub fn hover(&mut self, root: &[MenuEntry], depth: usize, index: usize) {
        self.closing = None;
        let Some(MenuEntry::Item(item)) = self
            .entries_at(root, depth)
            .and_then(|items| items.get(index))
        else {
            return;
        };
        let Some(level) = self.levels.get_mut(depth) else {
            return;
        };
        level.active = Some(index);
        level.highlighted = false;
        match &item.action {
            MenuAction::Submenu(children) if !item.disabled && !children.is_empty() => {
                self.open(depth, index, children, false);
            }
            _ => {
                level.open = None;
                self.levels.truncate(depth + 1);
            }
        }
    }

    pub fn close_submenu(&mut self) -> bool {
        self.closing = None;
        if self.levels.len() == 1 {
            return false;
        }
        self.levels.pop();
        self.levels.last_mut().expect("the root remains open").open = None;
        true
    }

    pub fn surface_hover(&mut self, hovered: bool, window: &Window, cx: &mut Context<Self>) {
        self.closing = None;
        if hovered || self.levels.len() == 1 {
            return;
        }
        self.closing = Some(cx.spawn_in(window, async move |state, cx| {
            cx.background_executor().timer(CLOSE_GRACE).await;
            let _ = state.update_in(cx, |state, window, _| {
                if let Some(task) = state.closing.take() {
                    task.detach();
                }
                if state.levels.iter().any(|level| {
                    level
                        .surface
                        .bounds()
                        .is_some_and(|bounds| bounds.contains(&window.mouse_position()))
                }) {
                    return;
                }
                state.levels.truncate(1);
                state.levels[0].open = None;
                window.refresh();
            });
        }));
    }
}
