use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    App, Bounds, Context, DispatchPhase, Div, DragMoveEvent, IntoElement, MouseButton,
    MouseDownEvent, MouseUpEvent, Pixels, Stateful, Window, canvas, div, prelude::*, px,
};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::reorder::Span;
use minicode_ui::reorder::drag::ListDrag;
use minicode_ui::row_fill::row_fill;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::device::{DeviceSettings, WriteFailure};
use crate::rail::Ghost;
use crate::settings::remaining::local::Local;
use crate::workspace::Workspace;

const NAV_ORDER: &str = "minicode.navOrder";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NavAction {
    New,
    Search,
    Jobs,
    Inbox,
    Notes,
    Automations,
    Sessions,
}

const DEFAULT_ORDER: [NavAction; 7] = [
    NavAction::New,
    NavAction::Search,
    NavAction::Jobs,
    NavAction::Inbox,
    NavAction::Notes,
    NavAction::Automations,
    NavAction::Sessions,
];

struct DraggedAction;

pub struct NavOrder {
    order: Vec<NavAction>,
    list: ListDrag<NavAction>,
    pressed: Vec<NavAction>,
    measured: Rc<RefCell<HashMap<NavAction, Bounds<Pixels>>>>,
}

impl NavOrder {
    pub fn load(settings: &DeviceSettings) -> Self {
        let saved = settings
            .get(NAV_ORDER)
            .and_then(|raw| serde_json::from_str::<Vec<Value>>(raw).ok())
            .unwrap_or_default();
        let mut order = Vec::with_capacity(DEFAULT_ORDER.len());
        for action in saved
            .into_iter()
            .filter_map(|action| serde_json::from_value(action).ok())
            .chain(DEFAULT_ORDER)
        {
            if !order.contains(&action) {
                order.push(action);
            }
        }
        Self {
            order,
            list: ListDrag::new(),
            pressed: Vec::new(),
            measured: Rc::default(),
        }
    }

    pub fn save(&self, settings: &mut DeviceSettings) -> Result<(), WriteFailure> {
        let raw = serde_json::to_string(&self.order).map_err(|error| {
            WriteFailure::other(format!("Saving the sidebar order failed: {error}"))
        })?;
        settings.set(NAV_ORDER, &raw)
    }

    pub(super) fn shown(&self, compact: bool, cx: &App) -> Vec<NavAction> {
        let notes = cx.try_global::<Local>().is_none_or(|local| local.notes);
        self.order
            .iter()
            .copied()
            .filter(|action| match action {
                NavAction::Notes => notes,
                NavAction::Sessions => compact,
                NavAction::New
                | NavAction::Search
                | NavAction::Jobs
                | NavAction::Inbox
                | NavAction::Automations => true,
            })
            .collect()
    }

    pub fn press(&mut self, action: NavAction, shown: &[NavAction], gap: f32, y: Pixels) {
        let rows = {
            let measured = self.measured.borrow();
            shown
                .iter()
                .filter_map(|own| {
                    let bounds = measured.get(own)?;
                    Some((
                        *own,
                        Span {
                            top: f32::from(bounds.top()),
                            bottom: f32::from(bounds.bottom()) + gap,
                        },
                    ))
                })
                .collect::<Vec<_>>()
        };
        self.list.press(action, y, &rows);
        self.pressed = shown.to_vec();
    }

    pub fn moved(&mut self, y: Pixels, now: Instant) -> bool {
        self.list.moved(y, now)
    }

    pub fn release(&mut self, now: Instant) -> bool {
        let Some(drop) = self.list.release(now) else {
            return false;
        };
        self.order.retain(|action| *action != drop.key);
        let place = |wanted: NavAction| self.order.iter().position(|action| *action == wanted);
        let at = match drop.before {
            Some(before) => place(before),
            None => self
                .pressed
                .last()
                .and_then(|last| place(*last))
                .map(|last| last + 1),
        };
        self.order.insert(at.unwrap_or(self.order.len()), drop.key);
        true
    }

    pub fn settle(&mut self, cx: &App) {
        let now = cx.background_executor().now();
        if self.list.lifted().is_some() && !cx.has_active_drag() {
            self.list.cancel(now);
        }
        if minicode_ui::motion::still(cx).is_some() {
            self.list.land();
        }
        self.list.settle(now);
    }

    pub(super) fn row(
        &self,
        action: NavAction,
        shown: &[NavAction],
        gap: f32,
        row: Stateful<Div>,
        window: &mut Window,
        cx: &Context<Workspace>,
    ) -> impl IntoElement + use<> {
        let now = cx.background_executor().now();
        let lifted = self.list.lifted() == Some(&action);
        let shift = if lifted {
            self.list.held().unwrap_or(px(0.))
        } else {
            self.list.offset(&action, now)
        };
        if self.list.moving(&action, now) {
            window.request_animation_frame();
        }
        let shown = shown.to_vec();
        let row = row
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |workspace, event: &MouseDownEvent, _, _| {
                    workspace.press_nav(action, &shown, gap, event.position.y)
                }),
            )
            .on_drag(DraggedAction, |_, _, _, cx| cx.new(|_| Ghost::none()));
        let fill = minicode_ui::theme(cx).fill_subtle;
        let measured = self.measured.clone();
        div()
            .relative()
            .flex_none()
            .child(
                div()
                    .relative()
                    .top(shift)
                    .when(lifted, |unit| {
                        unit.child(row_fill().rounded(RADIUS_DESKTOP.sm).bg(fill))
                    })
                    .child(row)
                    .when(lifted, |unit| {
                        unit.child(minicode_ui::reorder::grabbing_cursor())
                    }),
            )
            .child(
                canvas(
                    move |bounds, _, _| {
                        measured.borrow_mut().insert(action, bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
    }

    pub(super) fn track(&self, actions: Div, cx: &Context<Workspace>) -> Div {
        let workspace = cx.weak_entity();
        actions
            .on_drag_move(
                cx.listener(|workspace, event: &DragMoveEvent<DraggedAction>, _, cx| {
                    workspace.move_nav(event.event.position.y, cx);
                }),
            )
            .child(
                canvas(
                    |_, _, _| {},
                    move |_, _, window, _| {
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture && event.button == MouseButton::Left
                            {
                                let _ =
                                    workspace.update(cx, |workspace, cx| workspace.drop_nav(cx));
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            )
    }
}
