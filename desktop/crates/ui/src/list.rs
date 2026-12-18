use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{App, EntityId, FollowMode, IntoElement, ListAlignment, ListState, Pixels, px};

use crate::glide::Glide;
use crate::scrollbar::{Gutter, ScrollbarState, scrollbar, scrollbar_in};

pub const FAR_FROM_END: Pixels = px(120.);

pub fn after_scroll(state: &ListState, handler: impl Fn(&mut App) + 'static) {
    let handler = Rc::new(handler);
    state.set_scroll_handler(move |_, _, cx| {
        let handler = handler.clone();
        cx.defer(move |cx| handler(cx));
    });
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row<K> {
    pub key: K,
    pub signature: u64,
}

pub struct Feed<K> {
    state: ListState,
    rows: Vec<Row<K>>,
    topology_revision: u64,
    scrollbar: ScrollbarState,
    glide: Glide,
}

impl<K: PartialEq> Feed<K> {
    pub fn new(overdraw: Pixels) -> Self {
        let state = ListState::new(0, ListAlignment::Top, overdraw);
        state.set_follow_mode(FollowMode::Tail);
        Self {
            state,
            rows: Vec::new(),
            topology_revision: 0,
            scrollbar: ScrollbarState::default(),
            glide: Glide::default(),
        }
    }

    pub fn state(&self) -> &ListState {
        &self.state
    }

    pub fn rows(&self) -> &[Row<K>] {
        &self.rows
    }

    pub fn glide(&self) -> &Glide {
        &self.glide
    }

    pub fn sync(&mut self, rows: Vec<Row<K>>) {
        if sync_rows(&self.state, &self.rows, &rows, 0) {
            self.topology_revision += 1;
        }
        self.rows = rows;
    }

    pub fn splice(&mut self, range: Range<usize>, rows: Vec<Row<K>>) {
        if sync_rows(&self.state, &self.rows[range.clone()], &rows, range.start) {
            self.topology_revision += 1;
        }
        self.rows.splice(range, rows);
    }

    pub fn topology_revision(&self) -> u64 {
        self.topology_revision
    }

    pub fn is_following(&self) -> bool {
        self.state.is_following_tail()
    }

    pub fn is_away(&self) -> bool {
        if self.state.is_following_tail() {
            return false;
        }
        let Some(last) = self.rows.len().checked_sub(1) else {
            return false;
        };
        if self.state.logical_scroll_top().item_ix > last {
            return false;
        }
        match self.state.bounds_for_item(last) {
            Some(bounds) => bounds.bottom() - self.state.viewport_bounds().bottom() > FAR_FROM_END,
            None => true,
        }
    }

    pub fn jump_to_end(&self) {
        self.glide.stop();
        self.state.set_follow_mode(FollowMode::Tail);
    }

    pub fn resume_at_end(&self) {
        let end = self.state.max_offset_for_scrollbar().y;
        if !self.is_following() && -self.state.scroll_px_offset_for_scrollbar().y >= end {
            self.jump_to_end();
        }
    }

    pub fn after_scroll(&self, handler: impl Fn(&mut App) + 'static) {
        let handler = Rc::new(handler);
        let wheel = handler.clone();
        self.state.set_scroll_handler(move |_, _, cx| {
            let handler = wheel.clone();
            cx.defer(move |cx| handler(cx));
        });
        self.scrollbar.set_on_scroll(handler);
    }

    pub fn scrollbar(&self) -> impl IntoElement + use<K> {
        scrollbar(&self.state, &self.scrollbar)
    }

    pub fn scrollbar_in(&self, gutter: Gutter) -> impl IntoElement + use<K> {
        scrollbar_in(&self.state, &self.scrollbar, gutter)
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn record_tall_rows(&self) -> u32 {
        record_tall_rows(&self.state)
    }
}

const TAB_REACH: usize = 2;

pub struct RowList<K> {
    state: ListState,
    rows: Vec<Row<K>>,
    scrollbar: ScrollbarState,
    focused: Cell<Option<usize>>,
}

impl<K: PartialEq> RowList<K> {
    pub fn with_uniform_item_height(overdraw: Pixels, height: Pixels) -> Self {
        Self {
            state: ListState::new(0, ListAlignment::Top, overdraw).with_uniform_item_height(height),
            rows: Vec::new(),
            scrollbar: ScrollbarState::default(),
            focused: Cell::new(None),
        }
    }

    pub fn new(overdraw: Pixels) -> Self {
        Self {
            state: ListState::new(0, ListAlignment::Top, overdraw).measure_all(),
            rows: Vec::new(),
            scrollbar: ScrollbarState::default(),
            focused: Cell::new(None),
        }
    }

    pub fn state(&self) -> &ListState {
        &self.state
    }

    pub fn rows(&self) -> &[Row<K>] {
        &self.rows
    }

    pub fn sync(&mut self, rows: Vec<Row<K>>) {
        sync_rows(&self.state, &self.rows, &rows, 0);
        self.rows = rows;
    }

    pub fn scrollbar(&self) -> impl IntoElement + use<K> {
        scrollbar(&self.state, &self.scrollbar)
    }

    pub fn reveal(&self, key: &K) {
        if let Some(index) = self.rows.iter().position(|row| row.key == *key) {
            self.state.scroll_to_reveal_item(index);
        }
    }

    pub fn reveal_when_focused(&self, index: usize, focused: bool, owner: EntityId, cx: &mut App) {
        if !focused {
            if self.focused.get() == Some(index) {
                self.focused.set(None);
            }
            return;
        }
        if self.focused.replace(Some(index)) == Some(index) {
            return;
        }
        let state = self.state.clone();
        cx.defer(move |cx| {
            let last = state.item_count().saturating_sub(1);
            state.scroll_to_reveal_item(index.saturating_sub(TAB_REACH));
            state.scroll_to_reveal_item((index + TAB_REACH).min(last));
            state.scroll_to_reveal_item(index);
            cx.notify(owner);
        });
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn record_tall_rows(&self) -> u32 {
        record_tall_rows(&self.state)
    }

    #[cfg(any(test, feature = "testing"))]
    pub fn focused_row(&self) -> Option<usize> {
        self.focused.get()
    }
}

#[cfg(any(test, feature = "testing"))]
pub const TALL_ROWS: &str = "list row taller than viewport";

#[cfg(any(test, feature = "testing"))]
pub fn record_tall_rows(state: &ListState) -> u32 {
    let viewport = state.viewport_bounds().size.height;
    let top = state.logical_scroll_top().item_ix;
    let tall = (top..state.item_count())
        .map_while(|ix| state.bounds_for_item(ix))
        .filter(|bounds| bounds.size.height > viewport)
        .count() as u32;
    gpui::frame_stats::add(TALL_ROWS, tall);
    tall
}

fn sync_rows<K: PartialEq>(
    state: &ListState,
    old: &[Row<K>],
    rows: &[Row<K>],
    start: usize,
) -> bool {
    let prefix = old
        .iter()
        .zip(rows)
        .take_while(|(old, new)| old.key == new.key)
        .count();
    let room = old.len().min(rows.len()) - prefix;
    let suffix = old
        .iter()
        .rev()
        .zip(rows.iter().rev())
        .take(room)
        .take_while(|(old, new)| old.key == new.key)
        .count();
    let changed = changed_signatures(&old[..prefix], &rows[..prefix], start)
        .chain(changed_signatures(
            &old[old.len() - suffix..],
            &rows[rows.len() - suffix..],
            start + rows.len() - suffix,
        ))
        .collect::<Vec<_>>();
    let old_middle = prefix..old.len() - suffix;
    let new_middle = rows.len() - suffix - prefix;
    let topology_changed = !old_middle.is_empty() || new_middle > 0;
    if topology_changed {
        state.splice(start + old_middle.start..start + old_middle.end, new_middle);
    }
    for range in changed {
        #[cfg(any(test, feature = "testing"))]
        gpui::frame_stats::add("list rows remeasured", range.len() as u32);
        state.remeasure_items(range);
    }
    topology_changed
}

fn changed_signatures<'a, K: PartialEq>(
    old: &'a [Row<K>],
    new: &'a [Row<K>],
    start: usize,
) -> impl Iterator<Item = Range<usize>> + 'a {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for (index, (old, new)) in old.iter().zip(new).enumerate() {
        if old.signature == new.signature {
            continue;
        }
        let index = start + index;
        match ranges.last_mut() {
            Some(range) if range.end == index => range.end = index + 1,
            _ => ranges.push(index..index + 1),
        }
    }
    ranges.into_iter()
}
