use super::*;
use crate::workspace::Workspace;
use gpui::{
    DispatchPhase, Div, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollHandle, Stateful, Task, anchored, canvas, deferred, point,
};
use minicode_theme::SHADOW_FLOAT;
use minicode_ui::menu::picker::{
    PICKER_ROW_GAP, PickerRowState, picker_check, picker_label, picker_line_row, picker_mark,
};
use minicode_ui::reorder::Span;
use minicode_ui::reorder::drag::ListDrag;
use minicode_ui::text_selection::{AUTOSCROLL_TICK, autoscroll_by};

const ROW_STEP: f32 = ROW_HEIGHT + PICKER_ROW_GAP;
const LIFTED_LAYER: usize = minicode_ui::menu::LAYER_PRIORITY + 1;

struct DraggedProject;

struct Held {
    path: String,
    grab: Pixels,
    pointer: Point<Pixels>,
}

#[derive(Default)]
pub(super) struct ProjectDrag {
    pub(super) scroll: ScrollHandle,
    list: ListDrag<String>,
    rows: Vec<(String, Span)>,
    pressed: Pixels,
    held: Option<Held>,
    autoscroll: Option<Task<()>>,
}

struct Reordered {
    workspace: Entity<Workspace>,
    order: Vec<String>,
}

impl ProjectPicker {
    pub(super) fn workspace(&self) -> Option<Entity<Workspace>> {
        self.workspace.as_ref()?.upgrade()
    }

    pub(super) fn listed(&self, cx: &App) -> Vec<PickerProject> {
        let mut listed: Vec<_> = self
            .projects(cx)
            .iter()
            .filter(|project| project.listed)
            .cloned()
            .collect();
        if let Some(workspace) = self.workspace() {
            workspace
                .read(cx)
                .project_rail()
                .arrange(&mut listed, |project| &project.path);
        }
        listed
    }

    pub(super) fn choices(&self, cx: &App) -> Vec<PickerProject> {
        if self.workspace().is_none() {
            return ordered_projects(&self.cwd, &self.projects(cx), || self.current());
        }
        let mut choices = self.listed(cx);
        if unregistered(&self.cwd, &self.projects(cx)) {
            choices.insert(0, self.current());
        }
        choices
    }

    pub(super) fn movable(&self, rows: &[PickerProject], cx: &App) -> Vec<bool> {
        let Some(workspace) = self.workspace() else {
            return vec![false; rows.len()];
        };
        let rail = workspace.read(cx).project_rail();
        let listed = |pinned: bool| {
            rows.iter()
                .filter(|project| project.listed && rail.is_pinned(&project.path) == pinned)
                .count()
        };
        let (pinned, rest) = (listed(true), listed(false));
        rows.iter()
            .map(|project| {
                let peers = if rail.is_pinned(&project.path) {
                    pinned
                } else {
                    rest
                };
                project.listed && peers > 1
            })
            .collect()
    }

    fn drag_rows(&self, path: &str, cx: &App) -> Vec<(String, Span)> {
        let Some(workspace) = self.workspace() else {
            return Vec::new();
        };
        let rail = workspace.read(cx).project_rail();
        let pinned = rail.is_pinned(path);
        let (rows, first) = if self.names_any_folder {
            (self.listed(cx), 0)
        } else {
            (self.shown(cx), usize::from(self.all_shown(cx)))
        };
        let scroll = &self.drag.scroll;
        let list_top = f32::from(scroll.bounds().top() + scroll.offset().y);
        rows.into_iter()
            .enumerate()
            .filter(|(_, project)| project.listed && rail.is_pinned(&project.path) == pinned)
            .map(|(index, project)| {
                let top = list_top + (first + index) as f32 * ROW_STEP;
                let bottom = top + ROW_STEP;
                (project.path, Span { top, bottom })
            })
            .collect()
    }

    pub(super) fn face(
        &self,
        row: Stateful<Div>,
        project: &PickerProject,
        theme: &Theme,
        cx: &App,
    ) -> Stateful<Div> {
        let label = picker_label(project.label.clone());
        row.child(picker_mark(
            project_mark(&project.mark, px(16.), MarkPlace::Leading, cx)
                .unwrap_or_else(|| div().into_any_element()),
        ))
        .child(if self.names_any_folder {
            label
        } else {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(label)
                .child(
                    div()
                        .min_w_0()
                        .max_w(px(PARENT_MAX))
                        .truncate()
                        .font_family(mono_family(cx))
                        .text_step(PARENT_TEXT)
                        .text_color(theme.text_faint)
                        .child(pretty_parent(&project.path)),
                )
        })
        .child(picker_check(
            same_project_path(&project.path, &self.cwd),
            theme,
        ))
    }

    pub(super) fn draggable(
        &self,
        row: Stateful<Div>,
        path: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = path.to_owned();
        let lifted = self.drag.list.lifted() == Some(&key);
        let shift = if lifted {
            px(0.)
        } else {
            let now = cx.background_executor().now();
            self.drag.list.offset(&key, now)
        };
        let picker = cx.weak_entity();
        let row = row
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|picker, event: &MouseDownEvent, _, _| {
                    picker.drag.pressed = event.position.y;
                }),
            )
            .on_drag(DraggedProject, move |_, _, window, cx| {
                let pointer = window.mouse_position();
                let _ = picker.update(cx, |picker, cx| picker.lift(&key, pointer, cx));
                cx.new(|_| crate::rail::Ghost::none())
            });
        div()
            .relative()
            .top(shift)
            .when(lifted, |slot| slot.opacity(0.))
            .child(row)
            .into_any_element()
    }

    fn lift(&mut self, path: &str, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let rows = self.drag_rows(path, cx);
        let Some((_, own)) = rows.iter().find(|(own, _)| own == path) else {
            return;
        };
        let pressed = self.drag.pressed;
        self.drag.held = Some(Held {
            path: path.to_owned(),
            grab: pressed - px(own.top),
            pointer,
        });
        self.drag.list.press(path.to_owned(), pressed, &rows);
        self.drag.rows = rows;
        self.follow_drag(cx);
        cx.notify();
    }

    pub(super) fn follow_drag(&mut self, cx: &App) {
        let Some(held) = self.drag.held.as_ref() else {
            return;
        };
        let rows = self.drag_rows(&held.path, cx);
        let view = self.drag.scroll.bounds();
        let highest = view.top() + held.grab;
        let lowest = (view.bottom() - px(ROW_STEP) + held.grab).max(highest);
        let y = held.pointer.y.clamp(highest, lowest);
        let kept = rows.iter().any(|(own, _)| *own == held.path);
        if rows != self.drag.rows {
            self.drag.list.retarget(&rows);
            self.drag.rows = rows;
        }
        if kept {
            self.drag.list.moved(y, cx.background_executor().now());
        } else {
            self.drag.held = None;
        }
    }

    pub(super) fn settle_drag(&mut self, window: &Window, cx: &App) {
        let now = cx.background_executor().now();
        if minicode_ui::motion::still(cx).is_some() {
            self.drag.list.land();
        }
        self.drag.list.settle(now);
        if self
            .drag
            .rows
            .iter()
            .any(|(path, _)| self.drag.list.moving(path, now))
        {
            window.request_animation_frame();
        }
    }

    fn drag_moved(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(held) = self.drag.held.as_mut() else {
            return;
        };
        held.pointer = pointer;
        self.scroll_past_edge(cx);
        cx.notify();
    }

    fn past_edge(&self) -> Option<Pixels> {
        let held = self.drag.held.as_ref()?;
        let view = self.drag.scroll.bounds();
        let above = px(self.drag.rows.first()?.1.top) - view.top();
        let below = px(self.drag.rows.last()?.1.bottom) - view.bottom();
        let by = autoscroll_by(view, held.pointer)?
            .clamp(px(-ROW_STEP), px(ROW_STEP))
            .clamp(above.min(px(0.)), below.max(px(0.)));
        (by.abs() >= px(0.5)).then_some(by)
    }

    fn scroll_past_edge(&mut self, cx: &mut Context<Self>) {
        if self.drag.autoscroll.is_some() || self.past_edge().is_none() {
            return;
        }
        self.drag.autoscroll = Some(cx.spawn(async move |picker, cx| {
            while picker
                .update(cx, |picker, cx| picker.scroll_once(cx))
                .unwrap_or(false)
            {
                cx.background_executor().timer(AUTOSCROLL_TICK).await;
            }
            let _ = picker.update(cx, |picker, _| picker.drag.autoscroll = None);
        }));
    }

    fn scroll_once(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(by) = self.past_edge() else {
            return false;
        };
        self.scroll_rows(by);
        self.follow_drag(cx);
        cx.notify();
        true
    }

    fn scroll_rows(&self, by: Pixels) {
        let offset = self.drag.scroll.offset();
        self.drag.scroll.set_offset(point(offset.x, offset.y - by));
    }

    fn drag_released(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Reordered> {
        self.follow_drag(cx);
        self.drag.held.take()?;
        cx.notify();
        if !self.names_any_folder {
            window.focus(&self.query.focus_handle(cx), cx);
        }
        let drop = self.drag.list.release(cx.background_executor().now())?;
        let mut order: Vec<String> = self
            .drag
            .rows
            .iter()
            .map(|(path, _)| path.clone())
            .filter(|path| *path != drop.key)
            .collect();
        let slot = drop
            .before
            .and_then(|before| order.iter().position(|path| *path == before))
            .unwrap_or(order.len());
        order.insert(slot, drop.key);
        if !self.names_any_folder {
            self.activate_slot(slot, cx);
        }
        Some(Reordered {
            workspace: self.workspace()?,
            order,
        })
    }

    fn activate_slot(&mut self, slot: usize, cx: &App) {
        let (replaced, span) = &self.drag.rows[slot];
        let view = self.drag.scroll.bounds();
        let above = (px(span.top) - view.top()).min(px(0.));
        let below = (px(span.bottom) - view.bottom()).max(px(0.));
        if let Some(index) = self
            .shown(cx)
            .iter()
            .position(|project| project.path == *replaced)
        {
            self.active = index + usize::from(self.all_shown(cx));
        }
        self.scroll_rows(above + below);
    }

    pub(super) fn drag_listeners(&self, cx: &Context<Self>) -> Option<AnyElement> {
        self.drag.held.as_ref()?;
        let picker = cx.weak_entity();
        Some(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let moved = picker.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            let _ = moved
                                .update(cx, |picker, cx| picker.drag_moved(event.position, cx));
                        }
                    });
                    let released = picker.clone();
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                            return;
                        }
                        let reordered = released
                            .update(cx, |picker, cx| picker.drag_released(window, cx))
                            .ok()
                            .flatten();
                        if let Some(Reordered { workspace, order }) = reordered {
                            workspace.update(cx, |workspace, cx| {
                                workspace.reorder_picked_projects(&order, cx)
                            });
                        }
                    });
                },
            )
            .absolute()
            .size_0()
            .into_any_element(),
        )
    }

    pub(super) fn lifted_row(&self, theme: &Theme, cx: &App) -> Option<AnyElement> {
        let path = self.drag.list.lifted()?;
        let (_, own) = self.drag.rows.iter().find(|(own, _)| own == path)?;
        let project = self
            .projects(cx)
            .iter()
            .find(|project| project.path == *path)
            .cloned()?;
        let view = self.drag.scroll.bounds();
        let lowest = (view.bottom() - px(ROW_STEP)).max(view.top());
        let top = (px(own.top) + self.drag.list.held()?).clamp(view.top(), lowest);
        let row = picker_line_row(
            "project-picker-lifted",
            gpui::Role::ListItem,
            project.label.clone(),
            PickerRowState::Idle,
            theme,
        );
        let row = self
            .face(row, &project, theme, cx)
            .debug_selector(|| "project-picker-lifted".to_owned())
            .relative()
            .w(view.size.width)
            .bg(theme.bg.blend(theme.fill_selected))
            .shadow(vec![SHADOW_FLOAT])
            .child(minicode_ui::reorder::grabbing_cursor());
        Some(
            deferred(
                anchored()
                    .position(point(view.left(), top))
                    .snap_to_window()
                    .child(row),
            )
            .with_priority(LIFTED_LAYER)
            .into_any_element(),
        )
    }
}
