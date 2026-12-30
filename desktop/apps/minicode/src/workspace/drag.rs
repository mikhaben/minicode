use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    App, AppContext, Bounds, Context, DispatchPhase, Div, DragMoveEvent, Modifiers, MouseButton,
    MouseUpEvent, Pixels, Point, Stateful, Window, canvas, prelude::*, px,
};
use minicode_app_client::rules::navigator::SessionSort;
use minicode_ui::reorder::Span;
use minicode_ui::reorder::drag::ListDrag;
use minicode_ui::tabs::moved;

use super::Workspace;
use super::folders::{ListDrop, apply_session_list_drop, reorder_session_folders};
use crate::rail::{GhostLook, Item, LIST_PAD_X, RailItem, RailKey, SectionKind};

mod session_order;
pub use session_order::SessionOrder;
use session_order::order_scope;

#[cfg(test)]
mod band_order_tests;
#[cfg(test)]
mod capture_tests;
#[cfg(test)]
mod group_order_tests;
#[cfg(test)]
mod lift_tests;
#[cfg(test)]
mod session_order_tests;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Grab {
    Session(String),
    Section(String),
}

pub struct DraggedRow(pub Grab);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Reorder,
    Folder,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowDrag {
    grab: Option<Grab>,
    pub lifted: bool,
    pub target: bool,
    pub shift: f32,
    pub moving: bool,
    pub whole: bool,
}

struct Unit {
    rows: Vec<RailKey>,
    span: Span,
}

pub struct Lift {
    grab: Grab,
    session_order: Option<(SessionSort, u8)>,
    folder_order: Option<FolderDrag>,
    units: Vec<Unit>,
    lead: Option<RailKey>,
    press: f32,
    clamp: Rc<Cell<f32>>,
    scrolled: f32,
    pointer: Point<Pixels>,
    mode: Mode,
    folders: bool,
    over: Option<(RailKey, ListDrop)>,
    list: Option<Bounds<Pixels>>,
}

#[derive(PartialEq, Eq)]
struct FolderDrag {
    project: String,
    folder: String,
    local_environment: Option<String>,
    revision: u64,
    members: Vec<String>,
}

#[derive(Default)]
pub struct Dragging {
    lift: Option<Lift>,
    list: ListDrag<RailKey>,
    units: HashMap<RailKey, RailKey>,
}

impl Dragging {
    pub fn is_lifting(&self) -> bool {
        self.lift.is_some()
    }

    pub fn is_settling(&self) -> bool {
        self.list.shifted()
    }

    fn unit_of(&self, key: &RailKey) -> Option<&RailKey> {
        self.units.get(key)
    }

    #[cfg(test)]
    pub fn mode(&self) -> Option<Mode> {
        self.lift.as_ref().map(|lift| lift.mode)
    }

    #[cfg(test)]
    pub fn over(&self) -> Option<ListDrop> {
        self.lift
            .as_ref()
            .and_then(|lift| lift.over.as_ref().map(|(_, target)| target.clone()))
    }

    #[cfg(test)]
    pub fn slot(&self) -> Option<(usize, usize)> {
        self.list.slot()
    }

    #[cfg(test)]
    pub fn aim_of(&self, key: &RailKey) -> f32 {
        self.unit_of(key)
            .map_or(0., |unit| f32::from(self.list.target(unit)))
    }
}

fn section_of(key: &RailKey) -> &String {
    match key {
        RailKey::Header(section) | RailKey::NewSession(section) => section,
        RailKey::Session { section, .. } => section,
    }
}

fn folder_mode(modifiers: Modifiers) -> bool {
    modifiers.platform
}

pub fn attach(row: Stateful<Div>, drag: &RowDrag, cx: &mut Context<Workspace>) -> Stateful<Div> {
    let Some(grab) = drag.grab.clone() else {
        return row;
    };
    let workspace = cx.entity().downgrade();
    row.on_drag(DraggedRow(grab), move |dragged, _, window, cx| {
        let grab = dragged.0.clone();
        let pointer = window.mouse_position();
        let ghost = workspace
            .update(cx, |workspace, cx| {
                workspace.start_lift(grab, pointer, cx);
                let clamp = workspace
                    .dragging
                    .lift
                    .as_ref()
                    .map(|lift| lift.clamp.clone())
                    .unwrap_or_default();
                crate::rail::Ghost {
                    look: workspace.ghost(&dragged.0),
                    lift_x: pointer.x,
                    clamp,
                }
            })
            .unwrap_or_else(|_| crate::rail::Ghost::none());
        cx.new(|_| ghost)
    })
}

pub fn release(cx: &mut Context<Workspace>) -> impl IntoElement {
    let workspace = cx.entity().downgrade();
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let workspace = workspace.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                    return;
                }
                let _ = workspace.update(cx, |workspace, cx| workspace.finish_lift(window, cx));
            });
        },
    )
    .absolute()
    .inset_0()
}

impl Workspace {
    pub(super) fn section_folder(&self, section: &str) -> Option<(String, String)> {
        match self.rail_sections.get(section) {
            Some(SectionKind::Folder {
                project, folder_id, ..
            }) => Some((project.clone(), folder_id.clone())),
            _ => None,
        }
    }

    pub(super) fn is_reminders(&self, section: &str) -> bool {
        matches!(
            self.rail_sections.get(section),
            Some(SectionKind::Reminders)
        )
    }

    fn is_project_section(&self, section: &str) -> bool {
        matches!(
            self.rail_sections.get(section),
            Some(SectionKind::Project { .. })
        )
    }

    fn visible_sections(&self, same_kind_as: &str) -> Vec<String> {
        let project = self.is_project_section(same_kind_as);
        let place = self.section_folder(same_kind_as).map(|(place, _)| place);
        self.rail_items
            .iter()
            .filter_map(|item| match (&item.key, &item.item) {
                (RailKey::Header(section), Item::Header { kind, .. }) => match kind {
                    SectionKind::Project { .. } if project => Some(section.clone()),
                    SectionKind::Folder { project: owner, .. }
                        if !project && place.as_deref() == Some(owner.as_str()) =>
                    {
                        Some(section.clone())
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    fn folder_project(&self, section: &str) -> Option<(String, String)> {
        let (place, folder_id) = self.section_folder(section)?;
        let folder = self.sessions.folder(&place, &folder_id)?;
        Some((folder.project_id.clone(), folder_id))
    }

    fn drop_allowed(&self, dragged: &str, target: &ListDrop) -> bool {
        if self.narrow.sort != SessionSort::Project {
            return false;
        }
        match target {
            ListDrop::Folder(folder_id) => {
                self.menu_project(&[dragged.to_owned()])
                    .is_some_and(|project| {
                        project.folders.iter().any(|folder| &folder.id == folder_id)
                    })
            }
            ListDrop::Session(id) => self
                .menu_project(&[dragged.to_owned(), id.clone()])
                .is_some(),
        }
    }

    fn grab_of(&self, item: &RailItem) -> Option<Grab> {
        let section = section_of(&item.key);
        match &item.item {
            Item::Session(card) if !self.is_reminders(section) => (self.narrow.sort
                == SessionSort::Project
                || order_scope(self.narrow.sort, section, card).is_some())
            .then(|| Grab::Session(card.id.clone())),
            Item::Header { kind, .. } => {
                let orderable = match kind {
                    SectionKind::Folder { .. } => true,
                    SectionKind::Project { .. } => self.narrow.sort == SessionSort::Project,
                    _ => false,
                };
                (orderable && self.visible_sections(section).len() > 1)
                    .then(|| Grab::Section(section.clone()))
            }
            _ => None,
        }
    }

    pub(super) fn row_drag(&self, item: &RailItem, cx: &App) -> RowDrag {
        let now = cx.background_executor().now();
        let unit = self.dragging.unit_of(&item.key);
        let list = &self.dragging.list;
        let mut look = RowDrag {
            grab: self.grab_of(item),
            shift: unit.map_or(0., |unit| f32::from(list.offset(unit, now))),
            moving: unit.is_some_and(|unit| list.moving(unit, now)),
            ..RowDrag::default()
        };
        let Some(lift) = &self.dragging.lift else {
            return look;
        };
        look.lifted = lift.lead.is_some() && unit == lift.lead.as_ref();
        look.whole = matches!(lift.grab, Grab::Section(_));
        look.target = lift.mode == Mode::Folder
            && match (&item.item, lift.over.as_ref().map(|(_, target)| target)) {
                (Item::Header { .. }, Some(ListDrop::Folder(folder_id))) => self
                    .section_folder(section_of(&item.key))
                    .is_some_and(|(_, own)| own == *folder_id),
                (Item::Session(card), Some(ListDrop::Session(id))) => &card.id == id,
                _ => false,
            };
        look
    }

    fn band_units(&self, grab: &Grab, cx: &App) -> (Vec<Unit>, Option<RailKey>) {
        let state = self.rail.state();
        let chrome = if self.chrome_in_rail_list(cx) {
            f32::from(self.rail_chrome_height.get())
        } else {
            0.
        };
        let rows: Vec<Vec<usize>> = match grab {
            Grab::Session(id) => self.band_rows(id),
            Grab::Section(section) => self.section_rows(section),
        };
        let mut units = Vec::new();
        let mut lead = None;
        for indices in rows {
            let (Some(first), Some(last)) = (indices.first(), indices.last()) else {
                continue;
            };
            let (Some(head), Some(tail)) =
                (state.bounds_for_item(*first), state.bounds_for_item(*last))
            else {
                continue;
            };
            let (opening, trail) = (
                &self.rail_items[*first].piece,
                &self.rail_items[*last].piece,
            );
            let trailing = f32::from(trail.pad_bottom + trail.margin_bottom);
            let gap = match grab {
                Grab::Session(_) => f32::from(crate::rail::ROW_GAP),
                Grab::Section(_) => trailing,
            };
            let above = if *first == 0 { chrome } else { 0. };
            let top = f32::from(head.top()) + f32::from(opening.pad_top) + above;
            let bottom = f32::from(tail.bottom()) - trailing + gap;
            let keys = indices
                .iter()
                .map(|index| self.rail_items[*index].key.clone())
                .collect::<Vec<_>>();
            if keys.iter().any(|key| match (grab, key) {
                (Grab::Session(id), RailKey::Session { id: own, .. }) => own == id,
                (Grab::Section(section), RailKey::Header(own)) => own == section,
                _ => false,
            }) {
                lead = Some(keys[0].clone());
            }
            units.push(Unit {
                rows: keys,
                span: Span { top, bottom },
            });
        }
        (units, lead)
    }

    fn band_rows(&self, id: &str) -> Vec<Vec<usize>> {
        let Some((section, source)) =
            self.rail_items
                .iter()
                .find_map(|item| match (&item.key, &item.item) {
                    (RailKey::Session { id: own, section }, Item::Session(card)) if own == id => {
                        Some((section, card))
                    }
                    _ => None,
                })
        else {
            return Vec::new();
        };
        let Some(band) = self.projects.session_bands.get(id) else {
            return Vec::new();
        };
        let sort = self.narrow.sort;
        let scope = order_scope(sort, section, source);
        if scope.is_none() && self.section_folder(section).is_none() {
            return Vec::new();
        }
        self.rail_items
            .iter()
            .enumerate()
            .filter(|(_, item)| match (&item.key, &item.item) {
                (RailKey::Session { section: own, .. }, Item::Session(card)) => {
                    own == section
                        && self.projects.session_bands.get(&card.id) == Some(band)
                        && order_scope(sort, own, card) == scope
                }
                _ => false,
            })
            .map(|(index, _)| vec![index])
            .collect()
    }

    fn section_rows(&self, section: &str) -> Vec<Vec<usize>> {
        let siblings = self.visible_sections(section);
        let project = self.is_project_section(section);
        let mut units: Vec<Vec<usize>> = Vec::new();
        for (index, item) in self.rail_items.iter().enumerate() {
            let own = section_of(&item.key);
            let starts = matches!(&item.key, RailKey::Header(_)) && siblings.contains(own);
            if starts {
                units.push(vec![index]);
            } else if let Some(unit) = units.last_mut() {
                let belongs = if project {
                    !matches!(
                        &item.item,
                        Item::Header {
                            kind: SectionKind::Project { .. },
                            ..
                        }
                    )
                } else {
                    siblings.contains(own) && own == section_of(&self.rail_items[unit[0]].key)
                };
                if belongs {
                    unit.push(index);
                }
            }
        }
        units
    }

    fn scrolled(&self) -> f32 {
        f32::from(self.rail.state().scroll_px_offset_for_scrollbar().y)
    }

    fn start_lift(&mut self, grab: Grab, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let (units, lead) = self.band_units(&grab, cx);
        let session_order = match &grab {
            Grab::Session(id) => self
                .projects
                .session_bands
                .get(id)
                .map(|&band| (self.narrow.sort, band)),
            _ => None,
        };
        let folder_order = match &grab {
            Grab::Session(id) if self.narrow.sort == SessionSort::Project => self
                .session_section(id)
                .and_then(|section| self.folder_drag(&section)),
            _ => None,
        };
        let folders = matches!(&grab, Grab::Session(id)
            if self.narrow.sort == SessionSort::Project && self.session_section(id).is_some_and(|section| !self.is_reminders(&section)));
        let rows = units
            .iter()
            .map(|unit| (unit.rows[0].clone(), unit.span))
            .collect::<Vec<_>>();
        self.dragging.units = units
            .iter()
            .flat_map(|unit| {
                unit.rows
                    .iter()
                    .map(|row| (row.clone(), unit.rows[0].clone()))
            })
            .collect();
        self.dragging.list = ListDrag::new();
        if let Some(lead) = &lead {
            self.dragging.list.press(lead.clone(), pointer.y, &rows);
        }
        self.dragging.lift = Some(Lift {
            grab,
            session_order,
            folder_order,
            units,
            lead,
            press: f32::from(pointer.y),
            clamp: Rc::default(),
            scrolled: self.scrolled(),
            pointer,
            mode: Mode::Reorder,
            folders,
            over: None,
            list: None,
        });
        cx.notify();
    }

    fn session_section(&self, id: &str) -> Option<String> {
        self.rail_items.iter().find_map(|item| match &item.key {
            RailKey::Session { id: own, section } if own == id => Some(section.clone()),
            _ => None,
        })
    }

    pub(super) fn lift_moved(&mut self, event: &DragMoveEvent<DraggedRow>, cx: &mut Context<Self>) {
        let Some(lift) = self.dragging.lift.as_mut() else {
            return;
        };
        lift.list = Some(event.bounds);
        lift.pointer = event.event.position;
        self.aim_lift(folder_mode(event.event.modifiers), cx);
    }

    pub(super) fn lift_modifiers(&mut self, modifiers: Modifiers, cx: &mut Context<Self>) {
        if self.dragging.lift.is_some() {
            self.aim_lift(folder_mode(modifiers), cx);
        }
    }

    fn aim_lift(&mut self, folder_mode: bool, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let scrolled = self.scrolled();
        let Some(lift) = self.dragging.lift.as_mut() else {
            return;
        };
        let mode = if folder_mode && lift.folders {
            Mode::Folder
        } else {
            Mode::Reorder
        };
        let mut changed = mode != lift.mode;
        lift.mode = mode;
        let y = f32::from(lift.pointer.y) + (scrolled - lift.scrolled);
        let list = &mut self.dragging.list;
        let slot = list.slot();
        list.pause(mode == Mode::Folder);
        list.moved(px(y), now);
        changed |= list.slot() != slot;
        let clamp = list
            .held()
            .map_or(0., |held| f32::from(held) - (y - lift.press));
        if clamp != lift.clamp.get() {
            lift.clamp.set(clamp);
            changed = true;
        }
        let over = match (mode, &lift.grab) {
            (Mode::Folder, Grab::Session(id)) => {
                let id = id.clone();
                let pointer = lift.pointer;
                self.folder_target(&id, pointer)
            }
            _ => None,
        };
        let lift = self
            .dragging
            .lift
            .as_mut()
            .expect("the lift that was aimed");
        if lift.over != over {
            lift.over = over;
            changed = true;
        }
        if changed {
            cx.notify();
        }
    }

    fn folder_target(&self, dragged: &str, pointer: Point<Pixels>) -> Option<(RailKey, ListDrop)> {
        let state = self.rail.state();
        let (index, item) = self.rail_items.iter().enumerate().find(|(index, _)| {
            state
                .bounds_for_item(*index)
                .is_some_and(|bounds| bounds.contains(&pointer))
        })?;
        let section = section_of(&item.key);
        let target = match (&item.item, self.section_folder(section)) {
            (_, Some((_, folder_id))) => ListDrop::Folder(folder_id),
            (Item::Session(card), None) if card.id != dragged && !self.is_reminders(section) => {
                ListDrop::Session(card.id.clone())
            }
            _ => return None,
        };
        self.drop_allowed(dragged, &target)
            .then(|| (self.rail_items[index].key.clone(), target))
    }

    pub(super) fn finish_lift(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lift) = self.dragging.lift.as_ref() else {
            return;
        };
        let inside = lift
            .list
            .is_some_and(|bounds| bounds.contains(&lift.pointer));
        if !inside {
            self.cancel_lift(cx);
            return;
        }
        match lift.mode {
            Mode::Folder => self.drop_into_folder(window, cx),
            Mode::Reorder => self.drop_in_order(cx),
        }
    }

    fn drop_in_order(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let Some(lift) = self.dragging.lift.take() else {
            return;
        };
        let applied = match self.dragging.list.slot() {
            Some((from, to)) if from != to => self.apply_order(&lift, from, to, cx),
            _ => false,
        };
        if applied {
            self.rail_motion.forget();
            self.dragging.list.release(now);
        } else {
            self.dragging.list.cancel(now);
        }
        cx.notify();
    }

    fn apply_order(&mut self, lift: &Lift, from: usize, to: usize, cx: &mut Context<Self>) -> bool {
        match &lift.grab {
            Grab::Session(id) => {
                let Some((sort, band)) = lift.session_order else {
                    return false;
                };
                if self.narrow.sort != sort {
                    return false;
                }
                if let Some(baseline) = &lift.folder_order
                    && self
                        .session_section(id)
                        .and_then(|section| self.folder_drag(&section))
                        .as_ref()
                        != Some(baseline)
                {
                    self.folder_order_changed(&baseline.project, cx);
                    return false;
                }
                if self.projects.session_bands.get(id) != Some(&band) {
                    return false;
                }
                let current = self
                    .band_rows(id)
                    .into_iter()
                    .flatten()
                    .map(|index| &self.rail_items[index].key)
                    .collect::<HashSet<_>>();
                if lift
                    .units
                    .iter()
                    .flat_map(|unit| &unit.rows)
                    .any(|key| !current.contains(key))
                {
                    return false;
                }
                let ids = lift
                    .units
                    .iter()
                    .filter_map(|unit| match unit.rows.first() {
                        Some(RailKey::Session { id, .. }) => Some(id.clone()),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                let order = moved(&ids, from, to);
                let Some(section) = self.session_section(id) else {
                    return false;
                };
                if sort == SessionSort::Project && self.section_folder(&section).is_some() {
                    self.reorder_folder_rows(&section, lift.folder_order.as_ref(), &order, cx);
                    false
                } else {
                    self.reorder_band(id, &ids, &order, cx)
                }
            }
            Grab::Section(section) => {
                let sections = lift
                    .units
                    .iter()
                    .filter_map(|unit| match unit.rows.first() {
                        Some(RailKey::Header(section)) => Some(section.clone()),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
                let order = moved(&sections, from, to);
                if self.is_project_section(section) {
                    self.reorder_project_sections(&order, cx)
                } else {
                    self.reorder_folders(section, &order, cx)
                }
            }
        }
    }

    fn folder_drag(&self, section: &str) -> Option<FolderDrag> {
        let (project, folder) = self.folder_project(section)?;
        let owner = self
            .sessions
            .projects()
            .iter()
            .find(|owner| owner.id == project)?;
        Some(FolderDrag {
            local_environment: owner
                .env
                .is_none()
                .then(|| self.environment_id.clone())
                .flatten(),
            revision: owner.confirmed_folder_revision()?,
            members: owner
                .folders
                .iter()
                .find(|entry| entry.id == folder)?
                .session_ids
                .clone(),
            project,
            folder,
        })
    }

    fn reorder_folder_rows(
        &mut self,
        section: &str,
        baseline: Option<&FolderDrag>,
        order: &[String],
        cx: &mut Context<Self>,
    ) {
        let Some(baseline) = baseline else {
            if let Some((project, _)) = self.folder_project(section) {
                self.folder_order_changed(&project, cx);
            }
            return;
        };
        let mut members = baseline.members.clone();
        if reorder_folder_members(&mut members, order) {
            self.save_folder_order(
                &baseline.project,
                &baseline.folder,
                members,
                baseline.revision,
                cx,
            );
        }
    }

    fn reorder_project_sections(&mut self, order: &[String], cx: &mut Context<Self>) -> bool {
        let projects: Vec<String> = order
            .iter()
            .filter_map(|section| match self.rail_sections.get(section) {
                Some(SectionKind::Project { .. }) => {
                    section.strip_prefix("project:").map(str::to_owned)
                }
                _ => None,
            })
            .collect();
        self.reorder_listed_projects(&projects, cx)
    }

    fn reorder_folders(&mut self, section: &str, order: &[String], cx: &mut Context<Self>) -> bool {
        let Some((project, _)) = self.folder_project(section) else {
            return false;
        };
        let ids: Vec<String> = order
            .iter()
            .filter_map(|section| self.folder_project(section))
            .filter(|(owner, _)| *owner == project)
            .map(|(_, folder_id)| folder_id)
            .collect();
        let Some(folders) = self
            .sessions
            .projects()
            .iter()
            .find(|owner| owner.id == project)
            .map(|owner| owner.folders.clone())
        else {
            return false;
        };
        let next = reorder_session_folders(&folders, &ids);
        if next == folders {
            return false;
        }
        self.commit_folders(&project, next, cx);
        true
    }

    fn drop_into_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lift) = self.dragging.lift.take() else {
            return;
        };
        let now = cx.background_executor().now();
        self.dragging.list.cancel(now);
        cx.notify();
        let (Grab::Session(dragged), Some((_, target))) = (&lift.grab, &lift.over) else {
            return;
        };
        if !self.drop_allowed(dragged, target) {
            return;
        }
        let Some(project) = self.menu_project(std::slice::from_ref(dragged)) else {
            return;
        };
        let (next, created) = apply_session_list_drop(
            &project.folders,
            &project.id,
            dragged,
            target,
            uuid::Uuid::new_v4().to_string(),
        );
        if next == project.folders {
            return;
        }
        self.dragging.list.land();
        self.commit_folders(&project.id, next, cx);
        if let Some(created) = created {
            self.start_rename(&project.place, &created, window, cx);
        }
    }

    pub(super) fn cancel_lift(&mut self, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        if self.dragging.lift.take().is_none() {
            return;
        }
        self.dragging.list.cancel(now);
        cx.notify();
    }

    pub(super) fn settle_shifts(&mut self, cx: &App) {
        let now = cx.background_executor().now();
        if minicode_ui::motion::still(cx).is_some() {
            self.dragging.list.land();
        }
        self.dragging.list.settle(now);
    }

    pub fn cancel_drag(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "escape" && cx.stop_active_drag(window) {
            self.cancel_lift(cx);
            self.project_drag.cancel(cx);
            cx.stop_propagation();
            cx.notify();
        }
    }
}

fn reorder_folder_members(members: &mut [String], order: &[String]) -> bool {
    let ordered = order.iter().collect::<HashSet<_>>();
    if !ordered.iter().all(|id| members.contains(id)) {
        return false;
    }
    let mut reordered = order.iter();
    let mut changed = false;
    for member in members {
        if ordered.contains(&*member)
            && let Some(next) = reordered.next()
        {
            changed |= member != next;
            member.clone_from(next);
        }
    }
    changed
}

impl Workspace {
    fn ghost(&self, grab: &Grab) -> Option<GhostLook> {
        let (index, item) =
            self.rail_items
                .iter()
                .enumerate()
                .find(|(_, item)| match (grab, &item.key) {
                    (Grab::Session(id), RailKey::Session { id: own, .. }) => *own == *id,
                    (Grab::Section(section), RailKey::Header(own)) => *own == *section,
                    _ => false,
                })?;
        let bounds = self.rail.state().bounds_for_item(index)?;
        let width = bounds.size.width - px(2. * (LIST_PAD_X + f32::from(item.piece.inset_x)));
        Some(match &item.item {
            Item::Session(card) => GhostLook::Session {
                card: card.clone(),
                width,
            },
            Item::Header {
                kind,
                title,
                expanded,
                ..
            } => GhostLook::Header {
                kind: kind.clone(),
                title: title.clone(),
                expanded: *expanded,
                width,
            },
            Item::NewSession { .. } => return None,
        })
    }
}
