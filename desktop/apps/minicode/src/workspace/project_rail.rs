use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use gpui::{
    App, AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Pixels, Point,
    Subscription, Window, div, px,
};
use minicode_app_client::rules::appearance::{
    HexColor, Mascot, PROJECT_COLOR_COUNT, PROJECT_MASCOTS, Paint, appearance_color,
    project_mascot, resolve_project_appearance,
};
use minicode_app_client::rules::paths::{path_key, trim_slash};
use minicode_app_client::rules::session_filters::ActivityRow;
use minicode_connection::leases::{Lease, Leases};
use minicode_connection::minicode_protocol::agent::{AgentsActive, AgentsActiveParams};
use minicode_connection::minicode_protocol::sessions::{
    HostSessionSummary, ProjectUpdateParams, ProjectsUpdate,
};
use minicode_display::paths::looks_like_project;
use minicode_ui::icon::HugeIcon;
use minicode_ui::menu::{ActionMenu, MenuEntry, MenuItem};
use minicode_ui::popover::{Align, Anchor, Dismiss, Popover, Side};
use minicode_ui::{Field, FieldEvent, FieldKind, theme};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::Workspace;
use crate::device::{DeviceSettings, WriteFailure};
use crate::scope::unscoped;
use crate::sessions::Project;
use crate::swatches;
use minicode_files::project_menu::{ProjectMenu, ProjectPick};

pub mod drag;
mod group_name;
mod navigation;
mod persistence;
mod presentation;
mod section_folds;
mod sticky;
use persistence::{json, normalize_group};

pub const RAIL_ORDER: &str = "monocode.projectRailOrder";
pub const RAIL_PINNED: &str = "monocode.projectRailPinned";
pub const GROUPS: &str = "monocode.projectGroups";
pub const ASSIGNMENTS: &str = "monocode.projectGroupAssignments";
pub const NAVIGATOR_PROJECT: &str = "minicode.navigatorProject";
pub const ALL_PROJECTS: &str = "all";
pub const NEW_GROUP: &str = "New group";
pub const MOVE_TO_GROUP: &str = "Move to group";
pub const NEW_GROUP_ITEM: &str = "New group…";
pub const UNGROUPED: &str = "Ungrouped";
const RAIL_MENU_WIDTH: f32 = 260.;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectGroup {
    pub id: String,
    pub name: String,
    pub collapsed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mascot: Option<String>,
}

impl ProjectGroup {
    pub fn paint(&self) -> Paint {
        appearance_color(
            self.custom_color.as_deref(),
            self.color_index.map(i64::from),
            &self.id,
        )
    }
}

pub fn read_groups(raw: Option<&str>) -> Vec<ProjectGroup> {
    let Some(Value::Array(values)) = raw.and_then(|raw| serde_json::from_str(raw).ok()) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    values
        .iter()
        .filter_map(normalize_group)
        .filter(|group| seen.insert(group.id.clone()))
        .collect()
}

pub fn read_assignments(raw: Option<&str>, groups: &[ProjectGroup]) -> BTreeMap<String, String> {
    let Some(Value::Object(entries)) = raw.and_then(|raw| serde_json::from_str(raw).ok()) else {
        return BTreeMap::new();
    };
    entries
        .into_iter()
        .filter_map(|(path, group)| Some((path, group.as_str()?.to_owned())))
        .filter(|(path, group)| !path.is_empty() && groups.iter().any(|known| known.id == *group))
        .collect()
}

pub fn read_paths(raw: Option<&str>) -> Vec<String> {
    let Some(Value::Array(values)) = raw.and_then(|raw| serde_json::from_str(raw).ok()) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    values
        .iter()
        .filter_map(Value::as_str)
        .filter(|path| !path.is_empty())
        .map(|path| trim_slash(path).to_owned())
        .filter(|path| seen.insert(path_key(path).to_owned()))
        .collect()
}

pub fn sync_order(order: &[String], projects: &[String]) -> Vec<String> {
    let by_key: HashMap<&str, &String> =
        projects.iter().map(|path| (path_key(path), path)).collect();
    let mut seen = HashSet::new();
    let mut next = Vec::new();
    for path in order {
        let key = path_key(path);
        if !seen.insert(key.to_owned()) {
            continue;
        }
        next.push(
            by_key
                .get(key)
                .map_or_else(|| trim_slash(path).to_owned(), |path| (*path).clone()),
        );
    }
    next.extend(
        projects
            .iter()
            .filter(|path| !seen.contains(path_key(path)))
            .cloned(),
    );
    next
}

pub struct Sections {
    pub pinned: Vec<String>,
    pub projects: Vec<String>,
}

pub fn rail_projects(paths: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    paths
        .iter()
        .filter(|path| looks_like_project(path))
        .map(|path| trim_slash(path).to_owned())
        .filter(|path| seen.insert(path_key(path).to_owned()))
        .collect()
}

pub fn rail_sections(projects: &[String], order: &[String], pinned: &[String]) -> Sections {
    let projects = rail_projects(projects);
    let listed: HashSet<&str> = projects.iter().map(|path| path_key(path)).collect();
    let pinned_keys: HashSet<&str> = pinned.iter().map(|path| path_key(path)).collect();
    let (pinned, rest) = sync_order(order, &projects)
        .into_iter()
        .filter(|path| listed.contains(path_key(path)))
        .partition(|path| pinned_keys.contains(path_key(path)));
    Sections {
        pinned,
        projects: rest,
    }
}

pub fn grouped<'p>(
    projects: &'p [String],
    groups: &[ProjectGroup],
    assignments: &BTreeMap<String, String>,
) -> (Vec<&'p String>, Vec<Vec<&'p String>>) {
    let mut by_group = vec![Vec::new(); groups.len()];
    let mut ungrouped = Vec::new();
    for path in projects {
        let slot = assignments
            .get(path_key(path))
            .and_then(|id| groups.iter().position(|group| group.id == *id));
        match slot {
            Some(index) => by_group[index].push(path),
            None => ungrouped.push(path),
        }
    }
    (ungrouped, by_group)
}

pub fn next_group_name(groups: &[ProjectGroup]) -> String {
    let names: HashSet<String> = groups
        .iter()
        .map(|group| group.name.to_lowercase())
        .collect();
    if !names.contains(&NEW_GROUP.to_lowercase()) {
        return NEW_GROUP.to_owned();
    }
    (2..)
        .map(|suffix| format!("{NEW_GROUP} {suffix}"))
        .find(|name| !names.contains(&name.to_lowercase()))
        .unwrap_or_default()
}

pub fn toggled_pin(pinned: &[String], path: &str) -> Vec<String> {
    let key = path_key(path);
    if pinned.iter().any(|item| path_key(item) == key) {
        pinned
            .iter()
            .filter(|item| path_key(item) != key)
            .cloned()
            .collect()
    } else {
        pinned
            .iter()
            .cloned()
            .chain([trim_slash(path).to_owned()])
            .collect()
    }
}

pub fn reorder_subset(order: &[String], subset: &[String]) -> Vec<String> {
    let moving: HashSet<&str> = subset.iter().map(|path| path_key(path)).collect();
    let mut next = subset.iter();
    order
        .iter()
        .filter_map(|path| match moving.contains(path_key(path)) {
            true => next.next().cloned(),
            false => Some(path.clone()),
        })
        .collect()
}

pub struct ProjectRail {
    pub order: Vec<String>,
    pub session_order: super::drag::SessionOrder,
    pub session_bands: crate::listing::Priorities,
    pub pinned: Vec<String>,
    pub groups: Vec<ProjectGroup>,
    pub assignments: BTreeMap<String, String>,
    pub selected: String,
}

impl ProjectRail {
    pub fn load(settings: &DeviceSettings) -> ProjectRail {
        let groups = read_groups(settings.get(GROUPS));
        ProjectRail {
            order: read_paths(settings.get(RAIL_ORDER)),
            session_order: super::drag::SessionOrder::load(settings),
            session_bands: Default::default(),
            pinned: read_paths(settings.get(RAIL_PINNED)),
            assignments: read_assignments(settings.get(ASSIGNMENTS), &groups),
            groups,
            selected: settings
                .get(NAVIGATOR_PROJECT)
                .filter(|raw| !raw.is_empty())
                .unwrap_or(ALL_PROJECTS)
                .to_owned(),
        }
    }

    pub fn group_of(&self, path: &str) -> Option<&str> {
        self.assignments.get(path_key(path)).map(String::as_str)
    }

    pub fn is_pinned(&self, path: &str) -> bool {
        self.pinned
            .iter()
            .any(|item| path_key(item) == path_key(path))
    }

    pub(crate) fn arrange<T>(&self, projects: &mut [T], path: impl Fn(&T) -> &str) {
        projects.sort_by_cached_key(|project| {
            let key = path_key(path(project));
            let rank = self.order.iter().position(|own| path_key(own) == key);
            (!self.is_pinned(key), rank.unwrap_or(usize::MAX))
        });
    }

    pub fn save(&self, settings: &mut DeviceSettings) -> Result<(), WriteFailure> {
        settings.set(RAIL_ORDER, &json(&self.order)?)?;
        settings.set(RAIL_PINNED, &json(&self.pinned)?)?;
        settings.set(GROUPS, &json(&self.groups)?)?;
        settings.set(ASSIGNMENTS, &json(&self.assignments)?)?;
        settings.set(NAVIGATOR_PROJECT, &self.selected)?;
        self.session_order.save(settings)
    }
}

type RailAction = Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>;
type Pick = Rc<dyn Fn(ProjectPick, &mut Window, &mut App)>;

pub enum RailMenu {
    Project { path: String, at: Point<Pixels> },
    Group { id: String, at: Point<Pixels> },
}

pub struct GroupRename {
    pub id: String,
    pub field: Entity<Field>,
    _events: Subscription,
    _blur: Subscription,
}

#[derive(Default)]
pub struct RailState {
    pub group_name: Option<Entity<group_name::GroupName>>,
    pub notifications: Option<Subscription>,
    pub menu: Option<RailMenu>,
    pub renaming: Option<GroupRename>,
    pub actions: Option<Entity<ProjectMenu>>,
    pub group_colour: Option<appearance::GroupColour>,
    pub appearance: Option<appearance::ProjectAppearance>,
}

#[derive(Default)]
pub struct ProjectActivity {
    leases: Option<Entity<Leases<AgentsActive>>>,
    held: HashMap<Option<String>, Lease>,
    _observer: Option<Subscription>,
}

pub struct RailProject {
    pub path: String,
    pub label: String,
    pub mark: crate::rail::ProjectMark,
    pub selected: bool,
    pub busy: bool,
    pub pinned: bool,
    pub counts: Option<(u64, u64)>,
    pub drag: drag::DragLook,
    pub mute_status: Option<String>,
    pub remote: Option<presentation::Remote>,
    pub(crate) machine_badges: Vec<super::machine_badge::MachineBadge>,
}

pub struct RailGroup {
    pub id: String,
    pub name: String,
    pub collapsed: bool,
    pub mascot: &'static Mascot,
    pub color: Paint,
    pub projects: Vec<RailProject>,
}

pub struct RailModel {
    pub all_selected: bool,
    pub pinned: Vec<RailProject>,
    pub groups: Vec<RailGroup>,
    pub projects: Vec<RailProject>,
    pub empty: bool,
}

impl Workspace {
    fn listed_projects(&self) -> Vec<&Project> {
        let scope = self.shown_scope();
        self.sessions
            .projects()
            .iter()
            .filter(|project| project.listed && scope.shows(project.env.as_deref()))
            .collect()
    }

    pub(super) fn new_session_project(&self, cx: &gpui::App) -> Option<String> {
        if self.narrow.sort == minicode_app_client::rules::navigator::SessionSort::Project
            && let Some(picked) = self.selected_project(cx)
        {
            return Some(picked);
        }
        if self.decks.active_file().is_none()
            && let Some(row_id) = self.decks.active_session()
            && let Some(project) = self
                .sessions
                .projects()
                .iter()
                .find(|project| project.rows.iter().any(|row| row.id == row_id))
        {
            return Some(project.cwd.clone());
        }
        self.tree_root(cx)
    }

    pub(super) fn selected_project(&self, cx: &App) -> Option<String> {
        if self.sessions_in_rail(cx) || !self.layout.rail_open {
            return None;
        }
        let picked = &self.projects.selected;
        (picked != ALL_PROJECTS)
            .then(|| {
                self.listed_projects()
                    .into_iter()
                    .find(|project| path_key(&project.cwd) == path_key(picked))
                    .map(|project| project.cwd.clone())
            })
            .flatten()
    }

    pub(super) fn follow_project_activity(&mut self, cx: &mut Context<Self>) {
        if self.projects_ui.notifications.is_none()
            && let Some(store) = crate::notifications::prefs::of(cx)
        {
            self.projects_ui.notifications = Some(cx.observe(&store, |_, _, cx| cx.notify()));
        }
        let leases = match &self.project_activity.leases {
            Some(leases) => leases.clone(),
            None => {
                let leases = Leases::<AgentsActive>::shared(cx);
                self.project_activity._observer = Some(cx.observe(&leases, |workspace, _, cx| {
                    workspace.sync_session_activity(cx);
                    workspace.refresh_rail(cx);
                    cx.notify();
                }));
                self.project_activity.leases = Some(leases.clone());
                leases
            }
        };
        let envs: HashSet<Option<String>> = self
            .sessions
            .projects()
            .iter()
            .map(|project| project.env.clone())
            .collect();
        self.project_activity
            .held
            .retain(|env, _| envs.contains(env));
        self.sessions.retain_activity(|env| envs.contains(env));
        let mut acquired = false;
        for env in envs {
            if self.project_activity.held.contains_key(&env) {
                continue;
            }
            let Some(machine) = self.machine_of(env.as_deref()) else {
                continue;
            };
            let lease = leases.update(cx, |leases, cx| {
                leases.acquire(
                    &machine.machines,
                    &machine.id,
                    String::new(),
                    AgentsActiveParams::default(),
                    cx,
                )
            });
            self.project_activity.held.insert(env, lease);
            acquired = true;
        }
        if acquired {
            self.sync_session_activity(cx);
        }
    }

    fn sync_session_activity(&mut self, cx: &App) {
        let Some(leases) = &self.project_activity.leases else {
            return;
        };
        let activity = self
            .project_activity
            .held
            .keys()
            .filter_map(|env| {
                let machine = self.machine_of(env.as_deref())?;
                let state = leases.read(cx).state(&machine.id, "");
                Some((
                    env.clone(),
                    state
                        .value()
                        .map(|active| active.sessions.clone())
                        .unwrap_or_default(),
                ))
            })
            .collect();
        self.sessions.set_activity(activity);
    }

    fn active_rows(&self, env: Option<&str>, cx: &App) -> Vec<ActivityRow> {
        let (Some(leases), Some(machine)) = (&self.project_activity.leases, self.machine_of(env))
        else {
            return Vec::new();
        };
        let scope = crate::scope::Scope {
            env: env.map(str::to_owned),
        };
        leases
            .read(cx)
            .state(&machine.id, "")
            .value()
            .map(|active| {
                active
                    .sessions
                    .iter()
                    .map(|session| {
                        ActivityRow::of_watched(
                            scope.id(&session.id),
                            session
                                .row
                                .parent_session_id
                                .as_deref()
                                .map(|id| scope.id(id)),
                            session.revision,
                            &session.row,
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn rail_model(&self, cx: &App) -> RailModel {
        let listed = self.listed_projects();
        let sessions: Vec<&HostSessionSummary> = self
            .sessions
            .projects()
            .iter()
            .flat_map(|project| &project.rows)
            .collect();
        let mut active: HashMap<Option<String>, Vec<ActivityRow>> = HashMap::new();
        for project in &listed {
            if !active.contains_key(&project.env) {
                let rows = self.active_rows(project.env.as_deref(), cx);
                active.insert(project.env.clone(), rows);
            }
        }
        let paths: Vec<String> = listed.iter().map(|project| project.cwd.clone()).collect();
        let sections = rail_sections(&paths, &self.projects.order, &self.projects.pinned);
        let selected = self.selected_project(cx);
        let choices = self.machine_choices_with_states(cx);
        let project = |path: &String, pinned: bool| {
            let owner = listed
                .iter()
                .find(|project| path_key(&project.cwd) == path_key(path));
            let appearance = resolve_project_appearance(
                path,
                owner
                    .map(|project| project.look.fields())
                    .unwrap_or_default(),
            );
            RailProject {
                path: path.clone(),
                label: appearance.label,
                mark: appearance.mark,
                selected: selected
                    .as_deref()
                    .is_some_and(|picked| path_key(picked) == path_key(path)),
                busy: owner.is_some_and(|project| {
                    self.project_delivery_working(
                        &project.rows,
                        active.get(&project.env).map_or(&[][..], Vec::as_slice),
                        &sessions,
                    )
                }),
                pinned,
                counts: self.project_diff_counts(path, cx),
                drag: self.project_drag.look(path, cx),
                mute_status: presentation::mute_status(path, cx),
                machine_badges: self.project_machine_badges(path, &format!("project-{path}"), cx),
                remote: presentation::remote(
                    path,
                    pinned || self.projects.group_of(path).is_some(),
                    &choices,
                ),
            }
        };
        let (ungrouped, by_group) = grouped(
            &sections.projects,
            &self.projects.groups,
            &self.projects.assignments,
        );
        RailModel {
            all_selected: selected.is_none(),
            pinned: sections
                .pinned
                .iter()
                .map(|path| project(path, true))
                .collect(),
            groups: self
                .projects
                .groups
                .iter()
                .zip(by_group)
                .map(|(group, members)| RailGroup {
                    id: group.id.clone(),
                    name: group.name.clone(),
                    collapsed: group.collapsed,
                    mascot: project_mascot(&group.id, group.mascot.as_deref()),
                    color: group.paint(),
                    projects: members
                        .into_iter()
                        .map(|path| project(path, false))
                        .collect(),
                })
                .collect(),
            projects: ungrouped
                .into_iter()
                .map(|path| project(path, false))
                .collect(),
            empty: self.sessions.projects_listed()
                && sections.projects.is_empty()
                && self.projects.groups.is_empty(),
        }
    }

    fn save_projects(&mut self, cx: &mut Context<Self>) {
        let saved = self.projects.save(&mut self.settings);
        self.device_saved(saved, cx);
        self.refresh_rail(cx);
        cx.notify();
    }

    pub fn toggle_project_pin(&mut self, path: &str, cx: &mut Context<Self>) {
        self.projects.pinned = toggled_pin(&self.projects.pinned, path);
        self.save_projects(cx);
    }

    pub fn toggle_group_collapsed(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(group) = self.projects.groups.iter_mut().find(|group| group.id == id) {
            group.collapsed = !group.collapsed;
            self.save_projects(cx);
        }
    }

    pub fn create_project_group(
        &mut self,
        path: Option<&str>,
        at: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let id = uuid::Uuid::new_v4().to_string();
        self.projects.groups.push(ProjectGroup {
            id: id.clone(),
            name: next_group_name(&self.projects.groups),
            collapsed: false,
            color_index: None,
            custom_color: None,
            mascot: None,
        });
        if let Some(path) = path {
            self.projects
                .assignments
                .insert(path_key(path).to_owned(), id.clone());
        }
        self.projects_ui.menu = Some(RailMenu::Group { id, at });
        self.prepare_group_name(cx);
        self.save_projects(cx);
    }

    pub fn assign_project_group(&mut self, path: &str, id: Option<&str>, cx: &mut Context<Self>) {
        let key = path_key(path).to_owned();
        match id {
            Some(id) if self.projects.groups.iter().any(|group| group.id == id) => {
                self.projects.assignments.insert(key, id.to_owned());
            }
            Some(_) => return,
            None => {
                self.projects.assignments.remove(&key);
            }
        }
        self.save_projects(cx);
    }

    pub fn delete_project_group(&mut self, id: &str, cx: &mut Context<Self>) {
        self.projects.groups.retain(|group| group.id != id);
        self.projects.assignments.retain(|_, group| group != id);
        self.projects_ui.menu = None;
        self.save_projects(cx);
    }

    pub fn set_project_group_color(&mut self, id: &str, index: usize, cx: &mut Context<Self>) {
        if let Some(group) = self.projects.groups.iter_mut().find(|group| group.id == id) {
            group.color_index = (index != 0).then_some(index as u32);
            group.custom_color = None;
            self.save_projects(cx);
        }
    }

    pub fn archive_project(&mut self, path: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.projects_ui.menu = None;
        let Some(project) = self
            .listed_projects()
            .into_iter()
            .find(|project| path_key(&project.cwd) == path_key(path))
        else {
            return;
        };
        let (env, project_id) = unscoped(&project.id);
        let Some(machine) = self.machine_of(env.as_deref()) else {
            return;
        };
        let request = machine.request::<ProjectsUpdate>(
            ProjectUpdateParams {
                project_id,
                archived: Some(true),
                ..ProjectUpdateParams::default()
            },
            cx,
        );
        let attached = window.window_handle();
        let archived_cwd = project.cwd.clone();
        cx.spawn(async move |workspace, cx| {
            let result = request.await;
            let _ = attached.update(cx, |_, window, cx| {
                let _ = workspace.update(cx, |workspace, cx| {
                    match result {
                        Ok(_) => {
                            let sessions = workspace.project_tab_sessions(cx);
                            let loaded = workspace.loaded_sessions(cx);
                            let held = workspace.held(cx);
                            let released = workspace.decks.archive_project(
                                &archived_cwd,
                                &sessions,
                                &loaded,
                                |id| held.contains(id),
                            );
                            workspace.drop_views(released, cx);
                            workspace.show_active(window, cx);
                        }
                        Err(error) => {
                            workspace.report(format!("Archiving the project failed: {error}"))
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }

    pub fn open_project_menu(
        &mut self,
        path: &str,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prepare_project_appearance(path, window, cx);
        let actions = self
            .projects_ui
            .actions
            .get_or_insert_with(|| {
                let actions = cx.new(|_| {
                    ProjectMenu::with_mute(crate::notifications::mute::project_mute_menu())
                });
                cx.observe(&actions, |workspace, actions, cx| {
                    if !actions.read(cx).is_open()
                        && matches!(workspace.projects_ui.menu, Some(RailMenu::Project { .. }))
                    {
                        workspace.projects_ui.menu = None;
                    }
                    cx.notify();
                })
                .detach();
                actions
            })
            .clone();
        actions.update(cx, |actions, cx| actions.open(path, at, cx));
        self.projects_ui.menu = Some(RailMenu::Project {
            path: path.to_owned(),
            at,
        });
        cx.notify();
    }

    pub fn open_group_menu(&mut self, id: &str, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.prepare_group_colour(id, cx);
        self.projects_ui.menu = Some(RailMenu::Group {
            id: id.to_owned(),
            at,
        });
        self.prepare_group_name(cx);
        cx.notify();
    }

    pub fn close_rail_menu_on_scroll(&mut self, cx: &mut Context<Self>) {
        if self.projects_ui.menu.is_some() {
            self.close_rail_menu(cx);
        }
    }

    fn close_rail_menu(&mut self, cx: &mut Context<Self>) {
        self.projects_ui.menu = None;
        if let Some(actions) = self.projects_ui.actions.clone() {
            actions.update(cx, |actions, cx| actions.close(cx));
        }
        cx.notify();
    }

    pub(super) fn project_mute_popover(&self, cx: &mut Context<Self>) -> Option<Popover> {
        let actions = self.projects_ui.actions.clone()?;
        actions.update(cx, |actions, cx| actions.custom_popover(cx))
    }
}

mod appearance;
mod menus;

#[cfg(test)]
mod folded_counts_tests;
#[cfg(test)]
mod keyboard_tests;
#[cfg(test)]
mod picker_tests;
#[cfg(test)]
mod round2_tests;
#[cfg(test)]
pub(in crate::workspace) mod round5_tests;
#[cfg(test)]
mod tests;
