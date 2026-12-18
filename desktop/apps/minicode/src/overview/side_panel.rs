use gpui::{
    AnyElement, ClickEvent, Context, Div, DragMoveEvent, FontWeight, IntoElement, MouseUpEvent,
    ParentElement, Pixels, Role, Styled, Window, canvas, div, prelude::*, px,
};
use minicode_theme::{SHADOW_PANEL, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_13, TypeScaled};
use std::cell::Cell;
use std::rc::Rc;

use super::{DEFAULT_WIDTH, MAX_SHARE, MAX_WIDTH, MIN_WIDTH, NARROW};
use crate::composer::footer::NARROWEST_CONVERSATION;

const HEADER: f32 = 40.;
const TITLE_PAD_LEFT: f32 = 16.;
const ACTIONS_GAP: f32 = 4.;
const ACTIONS_PAD_X: f32 = 12.;
const SASH_REACH: f32 = 4.;

pub struct OverviewSash;

impl gpui::Render for OverviewSash {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

pub struct Sash {
    pub id: &'static str,
    pub label: &'static str,
}

#[derive(Clone, Default)]
pub struct PaneRoom(Rc<Cell<Option<Pixels>>>);

impl PaneRoom {
    pub fn probe(&self) -> impl IntoElement + use<> {
        let room = self.0.clone();
        canvas(
            move |bounds, window, _| {
                if room.replace(Some(bounds.size.width)) != Some(bounds.size.width) {
                    minicode_ui::redraw::redraw_next_frame(window);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    fn beside_limit(&self) -> Option<Pixels> {
        self.0.get().map(|room| room - px(NARROWEST_CONVERSATION))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub overlay: bool,
    pub width: Pixels,
}

pub struct SidePanel {
    width: Pixels,
    resizing: bool,
    room: PaneRoom,
}

impl Default for SidePanel {
    fn default() -> Self {
        Self {
            width: px(DEFAULT_WIDTH),
            resizing: false,
            room: PaneRoom::default(),
        }
    }
}

pub fn is_narrow(window: &Window) -> bool {
    window.viewport_size().width <= px(NARROW)
}

impl SidePanel {
    pub fn width(&self) -> Pixels {
        self.width
    }

    pub fn share_room(&mut self, room: PaneRoom) {
        self.room = room;
    }

    pub fn placement(&self, window: &Window) -> Placement {
        let limit = self.room.beside_limit();
        let overlay = is_narrow(window) || limit.is_some_and(|limit| limit < px(MIN_WIDTH));
        let width = match limit {
            Some(limit) if !overlay => self.width.min(limit),
            _ => self.width,
        };
        Placement { overlay, width }
    }

    fn drag_to(&mut self, right: Pixels, x: Pixels, window: &Window) {
        let share = px(MAX_WIDTH).min(window.viewport_size().width * MAX_SHARE);
        let max = match self.room.beside_limit() {
            Some(limit) if !self.placement(window).overlay => share.min(limit),
            _ => share,
        };
        self.width = (right - x).clamp(px(MIN_WIDTH), max.max(px(MIN_WIDTH)));
    }

    pub fn frame<V: 'static>(
        &self,
        named: Sash,
        theme: &Theme,
        window: &Window,
        cx: &mut Context<V>,
        panel: fn(&mut V) -> &mut SidePanel,
    ) -> Div {
        let Placement {
            overlay: narrow,
            width,
        } = self.placement(window);
        let resizing = self.resizing;
        let (drag_fill, hover_fill) = (theme.fill_strong, theme.fill_control);
        let sash = div()
            .id(named.id)
            .debug_selector(move || named.id.to_owned())
            .named(Role::Splitter, named.label)
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(-SASH_REACH))
            .w(px(SASH_REACH * 2.))
            .cursor_col_resize()
            .when(resizing, |sash| sash.bg(drag_fill))
            .when(!resizing, |sash| {
                sash.hover(move |style| style.bg(hover_fill))
            })
            .on_drag(OverviewSash, |_, _, _, cx| cx.new(|_| OverviewSash))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |owner, _, _, cx| {
                    panel(owner).resizing = true;
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |owner, event: &ClickEvent, _, cx| {
                if event.click_count() == 2 {
                    panel(owner).width = px(DEFAULT_WIDTH);
                    cx.notify();
                }
            }));
        div()
            .relative()
            .flex()
            .flex_col()
            .h_full()
            .min_h_0()
            .w(width)
            .max_w_full()
            .flex_none()
            .border_l_1()
            .border_color(theme.stroke_separator)
            .text_color(theme.text)
            .when(narrow, |frame| {
                frame
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .bg(theme.bg)
                    .shadow(vec![SHADOW_PANEL])
            })
            .on_drag_move::<OverviewSash>(cx.listener(
                move |owner, event: &DragMoveEvent<OverviewSash>, window, cx| {
                    let right = event.bounds.right();
                    panel(owner).drag_to(right, event.event.position.x, window);
                    cx.notify();
                },
            ))
            .when(resizing, |frame| {
                frame.child(
                    canvas(|_, _, _| {}, {
                        let entity = cx.entity().downgrade();
                        move |_, _, window, _| {
                            window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                                let _ = entity.update(cx, |owner, cx| {
                                    panel(owner).resizing = false;
                                    cx.notify();
                                });
                            });
                        }
                    })
                    .absolute()
                    .size_0(),
                )
            })
            .child(sash)
    }
}

pub fn header(title: AnyElement, actions: Div, theme: &Theme) -> Div {
    div()
        .flex()
        .h(px(HEADER))
        .flex_none()
        .items_stretch()
        .border_b_1()
        .border_color(theme.stroke_separator)
        .child(
            div()
                .flex()
                .min_w_0()
                .flex_1()
                .items_center()
                .pl(px(TITLE_PAD_LEFT))
                .text_step(PX_13)
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text)
                .child(title),
        )
        .child(actions)
}

pub fn actions() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(ACTIONS_GAP))
        .px(px(ACTIONS_PAD_X))
}
