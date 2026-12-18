use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use gpui::{
    Div, ElementId, InteractiveElement, OngoingScroll, ParentElement, Pixels, ScrollHandle,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};

use super::{Block, Context, Markdown};
use crate::scrollbar::{ScrollbarState, horizontal_scroll_handle_bar};

#[derive(Clone, Default)]
pub(super) struct CodeScroll {
    handle: ScrollHandle,
    bar: ScrollbarState,
    gesture: Rc<RefCell<OngoingScroll>>,
}

#[derive(Default)]
struct ScrollStore {
    fences: HashMap<(ElementId, usize), CodeScroll>,
    tables: Vec<(Weak<Block>, CodeScroll)>,
}

#[derive(Clone, Default)]
pub struct CodeScrolls(Rc<RefCell<ScrollStore>>);

impl CodeScrolls {
    fn fence(&self, markdown: &ElementId, ordinal: usize) -> CodeScroll {
        self.0
            .borrow_mut()
            .fences
            .entry((markdown.clone(), ordinal))
            .or_default()
            .clone()
    }

    fn table(
        &self,
        whole: Option<&Arc<Block>>,
        markdown: &ElementId,
        ordinal: usize,
    ) -> CodeScroll {
        let Some(whole) = whole else {
            return self.fence(markdown, ordinal);
        };
        let target = Arc::downgrade(whole);
        let mut store = self.0.borrow_mut();
        store.tables.retain(|(weak, _)| weak.strong_count() > 0);
        if let Some((_, scroll)) = store
            .tables
            .iter()
            .find(|(weak, _)| Weak::ptr_eq(weak, &target))
        {
            return scroll.clone();
        }
        let scroll = CodeScroll::default();
        store.tables.push((target, scroll.clone()));
        scroll
    }
}

impl Markdown {
    pub fn code_scrolls(mut self, scrolls: CodeScrolls) -> Self {
        self.code_scrolls = Some(scrolls);
        self
    }
}

impl Context<'_> {
    pub(super) fn next_code_scroll(&self) -> CodeScroll {
        let ordinal = self.fences.get();
        self.fences.set(ordinal + 1);
        self.scrolls.fence(&self.markdown_id, ordinal)
    }

    pub(super) fn next_table_scroll(&self, whole: Option<&Arc<Block>>) -> CodeScroll {
        let ordinal = self.fences.get();
        self.fences.set(ordinal + 1);
        self.scrolls.table(whole, &self.markdown_id, ordinal)
    }

    pub(super) fn code_scroller(&self, id: ElementId, scroll: CodeScroll, code: Div) -> Div {
        let colors = self.look.code.bar;
        let handle = scroll.handle.clone();
        let gesture = scroll.gesture.clone();
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .id(id)
                    .debug_selector(|| "markdown-code-scroll".into())
                    .flex()
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&scroll.handle)
                    .on_scroll_wheel(move |event, window, cx| {
                        let mut delta = event.delta.pixel_delta(window.line_height());
                        if event.delta.precise() {
                            gesture.borrow_mut().filter(&mut delta, event.touch_phase);
                        }
                        if delta.x.abs() > delta.y.abs() && handle.max_offset().x > Pixels::ZERO {
                            cx.stop_propagation();
                        }
                    })
                    .child(
                        code.flex_none()
                            .debug_selector(|| "markdown-code-lines".into()),
                    ),
            )
            .child(horizontal_scroll_handle_bar(
                &scroll.handle,
                &scroll.bar,
                colors,
            ))
    }

    pub(super) fn table_scroller(
        &self,
        id: ElementId,
        scroll: CodeScroll,
        min_width: f32,
        show_bar: bool,
        rows: Div,
    ) -> Div {
        let colors = self.look.code.bar;
        let handle = scroll.handle.clone();
        let gesture = scroll.gesture.clone();
        div()
            .relative()
            .w_full()
            .min_w_0()
            .child(
                div()
                    .id(id)
                    .debug_selector(|| "markdown-table-scroll".into())
                    .w_full()
                    .flex()
                    .overflow_x_scroll()
                    .restrict_scroll_to_axis()
                    .track_scroll(&scroll.handle)
                    .on_scroll_wheel(move |event, window, cx| {
                        let mut delta = event.delta.pixel_delta(window.line_height());
                        if event.delta.precise() {
                            gesture.borrow_mut().filter(&mut delta, event.touch_phase);
                        }
                        if delta.x.abs() > delta.y.abs() && handle.max_offset().x > Pixels::ZERO {
                            cx.stop_propagation();
                        }
                    })
                    .child(
                        rows.flex_1()
                            .flex_shrink_0()
                            .min_w(px(min_width))
                            .debug_selector(|| "markdown-table-rows".into()),
                    ),
            )
            .when(show_bar, |frame| {
                frame.child(horizontal_scroll_handle_bar(
                    &scroll.handle,
                    &scroll.bar,
                    colors,
                ))
            })
    }
}
