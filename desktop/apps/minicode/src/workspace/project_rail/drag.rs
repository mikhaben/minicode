use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Context, DispatchPhase, Div, MouseButton, MouseUpEvent, Pixels,
    Stateful, canvas, prelude::*, px,
};
use minicode_ui::reorder::{Shifts, Span, room, slot_at};
use minicode_ui::tabs::moved;

use super::*;

struct DraggedProject(String);

#[derive(Clone, Default)]
pub struct DragLook {
    pub shift: f32,
    pub moving: bool,
    pub dragging: bool,
    pub reordering: bool,
    rows: Rows,
    pressed: Rc<Cell<Pixels>>,
}

type Rows = Rc<RefCell<HashMap<String, Bounds<Pixels>>>>;

struct Moving {
    path: String,
    subset: Vec<String>,
    spans: Vec<Span>,
    from: usize,
    to: usize,
    press: Pixels,
    offset: Pixels,
}

#[derive(Default)]
pub(crate) struct RailDrag {
    rows: Rows,
    pressed: Rc<Cell<Pixels>>,
    moving: Option<Moving>,
    shifts: Shifts,
}

impl RailDrag {
    pub(crate) fn cancel(&mut self, cx: &App) {
        let now = cx.background_executor().now();
        let Some(moving) = self.moving.take() else {
            return;
        };
        for (index, path) in moving.subset.iter().enumerate() {
            if index == moving.from {
                self.shifts.seed(path, f32::from(moving.offset), 0., now);
            } else {
                self.shifts.aim(path, 0., now);
            }
        }
    }

    pub(crate) fn settle(&mut self, cx: &App) {
        if minicode_ui::motion::still(cx).is_some() {
            self.shifts.jump();
        }
        self.shifts.settle(cx.background_executor().now());
    }

    pub(crate) fn look(&self, path: &str, cx: &App) -> DragLook {
        let now = cx.background_executor().now();
        let resting = DragLook {
            shift: self.shifts.at(path, now),
            moving: self.shifts.moving(path, now),
            rows: self.rows.clone(),
            pressed: self.pressed.clone(),
            ..DragLook::default()
        };
        let Some(moving) = &self.moving else {
            return resting;
        };
        if !moving.subset.iter().any(|row| row == path) {
            return resting;
        }
        let dragging = moving.path == path;
        DragLook {
            shift: if dragging {
                f32::from(moving.offset)
            } else {
                resting.shift
            },
            dragging,
            reordering: true,
            ..resting
        }
    }
}

pub(crate) fn attach(
    row: Stateful<Div>,
    path: &str,
    look: &DragLook,
    cx: &mut Context<Workspace>,
) -> Stateful<Div> {
    let workspace = cx.entity().downgrade();
    let rows = look.rows.clone();
    let pressed = look.pressed.clone();
    let measured = path.to_owned();
    let row = row
        .on_mouse_down(MouseButton::Left, move |event, _, _| {
            pressed.set(event.position.y)
        })
        .when(!look.reordering, |row| {
            row.child(
                canvas(
                    move |bounds, _, _| {
                        rows.borrow_mut().insert(measured, bounds);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
        })
        .when(look.dragging, |row| {
            row.child(release(cx))
                .child(minicode_ui::reorder::grabbing_cursor())
        });
    row.on_drag(DraggedProject(path.to_owned()), move |dragged, _, _, cx| {
        let path = dragged.0.clone();
        let _ = workspace.update(cx, |workspace, cx| workspace.start_project_drag(&path, cx));
        cx.new(|_| crate::rail::Ghost::none())
    })
    .on_drag_move(cx.listener(
        |workspace, event: &gpui::DragMoveEvent<DraggedProject>, _, cx| {
            workspace.move_project_drag(event.event.position.y, cx);
        },
    ))
}

fn release(cx: &mut Context<Workspace>) -> AnyElement {
    let workspace = cx.entity().downgrade();
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let workspace = workspace.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                    return;
                }
                let _ = workspace.update(cx, |workspace, cx| workspace.finish_project_drag(cx));
            });
        },
    )
    .absolute()
    .inset_0()
    .into_any_element()
}

impl Workspace {
    fn start_project_drag(&mut self, path: &str, cx: &mut Context<Self>) {
        let subset = self.reorder_subset(path);
        let rows = self.project_drag.rows.borrow();
        let spans: Option<Vec<Span>> = subset
            .iter()
            .map(|row| {
                rows.get(row).map(|bounds| Span {
                    top: f32::from(bounds.top()),
                    bottom: f32::from(bounds.bottom()) + crate::nav::projects::PROJECT_ROW_GAP,
                })
            })
            .collect();
        drop(rows);
        let (Some(spans), Some(from)) = (spans, subset.iter().position(|row| row == path)) else {
            return;
        };
        if subset.len() < 2 {
            return;
        }
        self.project_drag.shifts.clear();
        self.project_drag.moving = Some(Moving {
            path: path.to_owned(),
            spans,
            press: self.project_drag.pressed.get(),
            from,
            to: from,
            offset: px(0.),
            subset,
        });
        cx.notify();
    }

    fn move_project_drag(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let Some(moving) = self.project_drag.moving.as_mut() else {
            return;
        };
        let (first, last) = (moving.spans[0], moving.spans[moving.spans.len() - 1]);
        let own = moving.spans[moving.from];
        let offset =
            (y - moving.press).clamp(px(first.top - own.top), px(last.bottom - own.bottom));
        if offset == moving.offset {
            return;
        }
        moving.offset = offset;
        let to = slot_at(&moving.spans, f32::from(y));
        if to != moving.to {
            moving.to = to;
            let shifts = room(&moving.spans, moving.from, moving.to);
            for (path, shift) in moving.subset.iter().zip(shifts) {
                if path != &moving.path {
                    self.project_drag.shifts.aim(path, shift, now);
                }
            }
        }
        cx.notify();
    }

    fn finish_project_drag(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let Some(moving) = self.project_drag.moving.take() else {
            return;
        };
        cx.notify();
        let applied = moving.to != moving.from && {
            let order = moved(&moving.subset, moving.from, moving.to);
            self.reorder_listed_projects(&order, cx)
        };
        let placeholder = room(&moving.spans, moving.from, moving.to);
        for (index, path) in moving.subset.iter().enumerate() {
            if index == moving.from {
                let landed = if applied { placeholder[index] } else { 0. };
                self.project_drag
                    .shifts
                    .seed(path, f32::from(moving.offset) - landed, 0., now);
            } else if applied {
                self.project_drag.shifts.rebase(path, placeholder[index]);
            } else {
                self.project_drag.shifts.aim(path, 0., now);
            }
        }
    }

    fn reorder_subset(&self, source: &str) -> Vec<String> {
        let pinned = self.projects.is_pinned(source);
        let group = self.projects.group_of(source);
        let env = crate::scope::host_path(source).0;
        let paths = self
            .listed_projects()
            .iter()
            .map(|project| project.cwd.clone())
            .collect::<Vec<_>>();
        sync_order(&self.projects.order, &paths)
            .into_iter()
            .filter(|path| {
                self.projects.is_pinned(path) == pinned
                    && (pinned
                        || self.projects.group_of(path) == group
                            && (group.is_some() || crate::scope::host_path(path).0 == env))
                    && paths
                        .iter()
                        .any(|listed| path_key(listed) == path_key(path))
            })
            .collect()
    }

    pub(crate) fn project_rail(&self) -> &ProjectRail {
        &self.projects
    }

    pub(crate) fn reorder_picked_projects(&mut self, order: &[String], cx: &mut Context<Self>) {
        let paths = self
            .sessions
            .projects()
            .iter()
            .map(|project| project.cwd.clone())
            .chain(order.iter().cloned())
            .collect::<Vec<_>>();
        self.projects.order = sync_order(&self.projects.order, &paths);
        self.reorder_listed_projects(order, cx);
    }

    pub(in crate::workspace) fn reorder_listed_projects(
        &mut self,
        order: &[String],
        cx: &mut Context<Self>,
    ) -> bool {
        let paths = self
            .sessions
            .projects()
            .iter()
            .map(|project| project.cwd.clone())
            .collect::<Vec<_>>();
        let mut current = sync_order(&self.projects.order, &paths);
        for key in order
            .iter()
            .filter(|key| !self.projects.order.contains(key))
        {
            let Some(repository) = serde_json::from_str::<Vec<String>>(key)
                .ok()
                .filter(|parts| parts.len() == 2 && parts[0] == "repository")
                .map(|parts| parts[1].clone())
            else {
                continue;
            };
            let slot = current
                .iter()
                .position(|path| self.sessions.repository_keys.get(path) == Some(&repository))
                .unwrap_or(current.len());
            current.insert(slot, key.clone());
        }
        let next = reorder_subset(&current, order);
        if next == self.projects.order {
            return false;
        }
        self.projects.order = next;
        self.save_projects(cx);
        true
    }
}
