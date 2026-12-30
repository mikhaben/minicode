use super::picker_panel;
use crate::a11y::Named;
use crate::scrollbar::{ScrollbarColors, ScrollbarState, scroll_handle_bar};
use crate::theme::theme;
use gpui::{
    AnyElement, App, ElementId, InteractiveElement, IntoElement, ParentElement, Pixels, RenderOnce,
    Role, ScrollHandle, ScrollStrategy, SharedString, Styled, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder, px, uniform_list,
};
use std::rc::Rc;

pub const PICKER_ROW_GAP: f32 = 2.;

type RenderRow = Rc<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;

#[derive(IntoElement)]
pub struct PickerList {
    id: ElementId,
    keys: Vec<SharedString>,
    active: Option<usize>,
    height: Pixels,
    render: RenderRow,
    name: Option<(Role, SharedString)>,
    scroll: Option<ScrollHandle>,
    inside_panel: bool,
    colors: Option<ScrollbarColors>,
}

impl PickerList {
    pub fn new(
        id: impl Into<ElementId>,
        keys: Vec<SharedString>,
        active: Option<usize>,
        height: Pixels,
        render: impl Fn(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            keys,
            active,
            height,
            render: Rc::new(render),
            name: None,
            scroll: None,
            inside_panel: false,
            colors: None,
        }
    }

    pub fn named(mut self, role: Role, label: impl Into<SharedString>) -> Self {
        self.name = Some((role, label.into()));
        self
    }

    pub fn track_scroll(mut self, scroll: &ScrollHandle) -> Self {
        self.scroll = Some(scroll.clone());
        self
    }

    pub fn scrollbar_colors(mut self, colors: ScrollbarColors) -> Self {
        self.colors = Some(colors);
        self
    }

    pub fn inside_panel(mut self) -> Self {
        self.inside_panel = true;
        self
    }
}

struct ListMemo {
    scroll: UniformListScrollHandle,
    scrollbar: ScrollbarState,
    active: Option<usize>,
    keys: Vec<SharedString>,
}

impl RenderOnce for PickerList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let memo = window.use_keyed_state(self.id.clone(), cx, |_, _| ListMemo {
            scroll: UniformListScrollHandle::new(),
            scrollbar: ScrollbarState::default(),
            active: None,
            keys: Vec::new(),
        });
        let count = self.keys.len();
        let (scroll, scrollbar) = memo.update(cx, |memo, _| {
            if let Some(scroll) = self.scroll {
                memo.scroll.0.borrow_mut().base_handle = scroll;
            }
            if memo.active != self.active || memo.keys != self.keys {
                if let Some(active) = self.active.filter(|active| *active < count) {
                    memo.scroll.scroll_to_item(active, ScrollStrategy::Top);
                }
                memo.active = self.active;
                memo.keys = self.keys;
            }
            (memo.scroll.clone(), memo.scrollbar.clone())
        });
        let handle = scroll.0.borrow().base_handle.clone();
        let height = self.height;
        let render = self.render;
        let selector = self.id.to_string();
        picker_panel()
            .id(self.id.clone())
            .when_some(self.name, |body, (role, label)| body.named(role, label))
            .debug_selector(move || selector.clone())
            .gap_0()
            .h((height + px(PICKER_ROW_GAP)) * count as f32
                + if self.inside_panel { px(0.) } else { px(6.) })
            .flex_shrink_1()
            .min_h_0()
            .pb(px(2.))
            .when(self.inside_panel, |body| {
                body.p_0().when(count > 0, |body| body.mb(px(-2.)))
            })
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        uniform_list(self.id, count, move |range, window, cx| {
                            range
                                .map(|index| {
                                    div()
                                        .h(height + px(PICKER_ROW_GAP))
                                        .pb(px(PICKER_ROW_GAP))
                                        .child(render(index, window, cx))
                                        .into_any_element()
                                })
                                .collect::<Vec<_>>()
                        })
                        .track_scroll(&scroll)
                        .flex_1()
                        .min_w_0()
                        .min_h_0(),
                    )
                    .child(scroll_handle_bar(
                        &handle,
                        &scrollbar,
                        self.colors
                            .unwrap_or_else(|| ScrollbarColors::minicode(theme(cx))),
                    )),
            )
    }
}
