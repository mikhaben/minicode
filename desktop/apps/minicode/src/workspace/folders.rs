use std::collections::HashSet;

use gpui::{AppContext, Context, Entity, Hsla, Subscription};
use minicode_app_client::rules::appearance::HexColor;
use minicode_app_client::rules::paths::path_key;
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::history::{
    FoldersAssign, FoldersAssignParams, FoldersDelete, FoldersDeleteParams, FoldersUpsert,
    FoldersUpsertParams, SessionFolder,
};
use minicode_display::paths::looks_like_project;
use minicode_theme::PROJECT_COLORS;
use minicode_ui::menu::{MenuEntry, MenuItem};

use super::Workspace;
use crate::scope::{raw_folder, unscoped};
use crate::settings::color_picker::{ColorPicker, Picked};

pub const NEW_FOLDER: &str = "New folder";

mod reorder;

pub struct MenuProject {
    pub id: String,
    pub place: String,
    pub folders: Vec<SessionFolder>,
}

pub fn folder_containing<'f>(
    folders: &'f [SessionFolder],
    session_id: &str,
) -> Option<&'f SessionFolder> {
    folders
        .iter()
        .find(|folder| folder.session_ids.iter().any(|id| id == session_id))
}

pub fn unique_folder_name(folders: &[SessionFolder], base: &str) -> String {
    let names = folders
        .iter()
        .map(|folder| folder.name.as_str())
        .collect::<HashSet<_>>();
    if !names.contains(base) {
        return base.to_owned();
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|candidate| !names.contains(candidate.as_str()))
        .unwrap_or_else(|| base.to_owned())
}

fn remove_empty(folders: Vec<SessionFolder>) -> Vec<SessionFolder> {
    folders
        .into_iter()
        .filter(|folder| !folder.session_ids.is_empty())
        .collect()
}

fn without(folders: &[SessionFolder], drop: &HashSet<&str>) -> Vec<SessionFolder> {
    remove_empty(
        folders
            .iter()
            .map(|folder| SessionFolder {
                session_ids: folder
                    .session_ids
                    .iter()
                    .filter(|id| !drop.contains(id.as_str()))
                    .cloned()
                    .collect(),
                ..folder.clone()
            })
            .collect(),
    )
}

pub fn create_folder_with_sessions(
    folders: &[SessionFolder],
    project_id: &str,
    session_ids: &[String],
    id: String,
) -> Option<Vec<SessionFolder>> {
    let mut ids: Vec<String> = Vec::new();
    for session_id in session_ids {
        if !session_id.is_empty() && !ids.contains(session_id) {
            ids.push(session_id.clone());
        }
    }
    if ids.is_empty() {
        return None;
    }
    let rest = without(folders, &ids.iter().map(String::as_str).collect());
    let folder = SessionFolder {
        id,
        project_id: project_id.to_owned(),
        name: unique_folder_name(&rest, NEW_FOLDER),
        collapsed: false,
        sort: 0,
        color_index: None,
        custom_color: None,
        session_ids: ids,
    };
    Some(std::iter::once(folder).chain(rest).collect())
}

pub fn add_session_to_folder(
    folders: &[SessionFolder],
    folder_id: &str,
    session_id: &str,
) -> Vec<SessionFolder> {
    if session_id.is_empty() || !folders.iter().any(|folder| folder.id == folder_id) {
        return folders.to_vec();
    }
    if folder_containing(folders, session_id).is_some_and(|folder| folder.id == folder_id) {
        return folders.to_vec();
    }
    remove_empty(
        folders
            .iter()
            .map(|folder| {
                let mut folder = folder.clone();
                if folder.id == folder_id {
                    folder.session_ids.push(session_id.to_owned());
                } else {
                    folder.session_ids.retain(|id| id != session_id);
                }
                folder
            })
            .collect(),
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FolderTarget {
    Existing(String),
    New(String),
}

pub fn folder_targets(folders: &[SessionFolder], query: &str) -> Vec<FolderTarget> {
    let name = query.trim();
    let needle = name.to_lowercase();
    let exact = folders
        .iter()
        .any(|folder| folder.name.to_lowercase() == needle);
    folders
        .iter()
        .filter(|folder| needle.is_empty() || folder.name.to_lowercase().contains(&needle))
        .map(|folder| FolderTarget::Existing(folder.id.clone()))
        .chain((!name.is_empty() && !exact).then(|| FolderTarget::New(name.to_owned())))
        .collect()
}

pub fn place_session_in_folder(
    folders: &[SessionFolder],
    project_id: &str,
    session_id: &str,
    target: &FolderTarget,
    id: String,
) -> Vec<SessionFolder> {
    match target {
        FolderTarget::Existing(folder_id) => set_folder_collapsed(
            add_session_to_folder(folders, folder_id, session_id),
            folder_id,
            false,
        ),
        FolderTarget::New(name) => {
            let name = name.trim();
            if name.is_empty() {
                return folders.to_vec();
            }
            let Some(mut next) =
                create_folder_with_sessions(folders, project_id, &[session_id.to_owned()], id)
            else {
                return folders.to_vec();
            };
            next[0].name = name.to_owned();
            next
        }
    }
}

pub fn remove_session_from_folder(
    folders: &[SessionFolder],
    session_id: &str,
) -> Vec<SessionFolder> {
    if folder_containing(folders, session_id).is_none() {
        return folders.to_vec();
    }
    without(folders, &HashSet::from([session_id]))
}

pub struct FolderColour {
    pub picker: Entity<ColorPicker>,
    _picked: Subscription,
}

pub fn packed(color: Hsla) -> u32 {
    let rgb = color.to_rgb();
    let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u32;
    channel(rgb.r) << 16 | channel(rgb.g) << 8 | channel(rgb.b)
}

pub fn set_folder_custom_color(
    folders: &[SessionFolder],
    folder_id: &str,
    hex: &str,
) -> Vec<SessionFolder> {
    let Some(hex) = HexColor::parse(hex) else {
        return folders.to_vec();
    };
    let hex = hex.as_str().to_ascii_lowercase();
    folders
        .iter()
        .map(|folder| {
            if folder.id == folder_id {
                SessionFolder {
                    color_index: None,
                    custom_color: Some(hex.clone()),
                    ..folder.clone()
                }
            } else {
                folder.clone()
            }
        })
        .collect()
}

pub fn set_folder_collapsed(
    folders: Vec<SessionFolder>,
    folder_id: &str,
    collapsed: bool,
) -> Vec<SessionFolder> {
    folders
        .into_iter()
        .map(|folder| {
            if folder.id == folder_id {
                SessionFolder {
                    collapsed,
                    ..folder
                }
            } else {
                folder
            }
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListDrop {
    Folder(String),
    Session(String),
}

fn joined(folders: &[SessionFolder], folder_id: &str, session_id: &str) -> Vec<SessionFolder> {
    set_folder_collapsed(
        add_session_to_folder(folders, folder_id, session_id),
        folder_id,
        false,
    )
}

pub fn apply_session_list_drop(
    folders: &[SessionFolder],
    project_id: &str,
    dragged: &str,
    target: &ListDrop,
    new_id: String,
) -> (Vec<SessionFolder>, Option<String>) {
    let unchanged = || (folders.to_vec(), None);
    match target {
        _ if dragged.is_empty() => unchanged(),
        ListDrop::Session(id) if id == dragged => unchanged(),
        ListDrop::Folder(folder_id) => (joined(folders, folder_id, dragged), None),
        ListDrop::Session(id) => match folder_containing(folders, id) {
            Some(dest)
                if folder_containing(folders, dragged).is_some_and(|own| own.id == dest.id) =>
            {
                unchanged()
            }
            Some(dest) => (joined(folders, &dest.id, dragged), None),
            None => match create_folder_with_sessions(
                folders,
                project_id,
                &[dragged.to_owned(), id.clone()],
                new_id.clone(),
            ) {
                Some(next) => (next, Some(new_id)),
                None => unchanged(),
            },
        },
    }
}

pub fn reorder_session_folders(folders: &[SessionFolder], ids: &[String]) -> Vec<SessionFolder> {
    let moving: Vec<&SessionFolder> = folders
        .iter()
        .filter(|folder| ids.contains(&folder.id))
        .collect();
    let mut ordered: Vec<&SessionFolder> = Vec::new();
    for id in ids {
        if let Some(folder) = moving.iter().find(|folder| &folder.id == id)
            && !ordered.iter().any(|seen| &seen.id == id)
        {
            ordered.push(folder);
        }
    }
    if ordered.len() != moving.len() {
        return folders.to_vec();
    }
    let mut next = ordered.into_iter();
    folders
        .iter()
        .map(|folder| match ids.contains(&folder.id) {
            true => next.next().unwrap_or(folder).clone(),
            false => folder.clone(),
        })
        .collect()
}

fn same_but_members(left: &SessionFolder, right: &SessionFolder) -> bool {
    SessionFolder {
        session_ids: Vec::new(),
        sort: 0,
        ..left.clone()
    } == SessionFolder {
        session_ids: Vec::new(),
        sort: 0,
        ..right.clone()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FolderCall {
    Delete(String),
    Upsert(SessionFolder),
    Assign {
        session_id: String,
        folder_id: Option<String>,
        sort: Option<i64>,
    },
}

pub fn folder_calls(previous: &[SessionFolder], next: &[SessionFolder]) -> Vec<FolderCall> {
    let mut calls = previous
        .iter()
        .filter(|folder| !next.iter().any(|kept| kept.id == folder.id))
        .map(|folder| FolderCall::Delete(folder.id.clone()))
        .collect::<Vec<_>>();
    for (sort, folder) in next.iter().enumerate() {
        let before = previous.iter().position(|entry| entry.id == folder.id);
        if before == Some(sort) && same_but_members(&previous[sort], folder) {
            continue;
        }
        calls.push(FolderCall::Upsert(SessionFolder {
            sort: sort as i64,
            ..folder.clone()
        }));
    }
    for folder in next {
        let Some(before) = previous.iter().find(|entry| entry.id == folder.id) else {
            continue;
        };
        for (sort, session_id) in folder.session_ids.iter().enumerate() {
            if before.session_ids.get(sort) != Some(session_id) {
                calls.push(FolderCall::Assign {
                    session_id: session_id.clone(),
                    folder_id: Some(folder.id.clone()),
                    sort: Some(sort as i64),
                });
            }
        }
    }
    let members = next
        .iter()
        .flat_map(|folder| &folder.session_ids)
        .collect::<HashSet<_>>();
    for session_id in previous.iter().flat_map(|folder| &folder.session_ids) {
        if !members.contains(session_id) {
            calls.push(FolderCall::Assign {
                session_id: session_id.clone(),
                folder_id: None,
                sort: None,
            });
        }
    }
    calls
}

impl Workspace {
    pub(super) fn prepare_folder_colour(
        &mut self,
        place: &str,
        folder_id: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(folder) = self.sessions.folder(place, folder_id) else {
            self.picks.colour = None;
            return;
        };
        let start = folder
            .custom_color
            .as_deref()
            .and_then(HexColor::parse)
            .map(|hex| hex.packed())
            .unwrap_or_else(|| {
                let index = folder.color_index.unwrap_or(0) as usize;
                packed(
                    PROJECT_COLORS
                        .get(index)
                        .copied()
                        .unwrap_or(PROJECT_COLORS[0]),
                )
            });
        let picker = cx.new(|cx| ColorPicker::new(start, cx));
        let (place, folder_id) = (place.to_owned(), folder_id.to_owned());
        let picked = cx.subscribe(&picker, move |workspace, _, Picked(color), cx| {
            workspace.set_folder_custom_colour(&place, &folder_id, *color, cx)
        });
        self.picks.colour = Some(FolderColour {
            picker,
            _picked: picked,
        });
    }

    pub(super) fn folder_colour_picker(&self) -> Option<Entity<ColorPicker>> {
        self.picks
            .colour
            .as_ref()
            .map(|colour| colour.picker.clone())
    }

    fn set_folder_custom_colour(
        &mut self,
        place: &str,
        folder_id: &str,
        color: u32,
        cx: &mut Context<Self>,
    ) {
        let Some(project_id) = self
            .sessions
            .folder(place, folder_id)
            .map(|folder| folder.project_id.clone())
        else {
            return;
        };
        let Some(folders) = self
            .sessions
            .projects()
            .iter()
            .find(|project| project.id == project_id)
            .map(|project| project.folders.clone())
        else {
            return;
        };
        let next = set_folder_custom_color(&folders, folder_id, &format!("#{color:06x}"));
        if next != folders {
            self.commit_folders(&project_id, next, cx);
        }
    }

    pub(super) fn place_in_folder(
        &mut self,
        row_id: &str,
        target: &FolderTarget,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.menu_project(&[row_id.to_owned()]) else {
            return;
        };
        let next = place_session_in_folder(
            &project.folders,
            &project.id,
            row_id,
            target,
            uuid::Uuid::new_v4().to_string(),
        );
        if next != project.folders {
            self.commit_folders(&project.id, next, cx);
        }
    }

    pub(super) fn sync_composer_folders(&self, cx: &mut Context<Self>) {
        for (row_id, (view, _)) in &self.views {
            let folders = self
                .menu_project(std::slice::from_ref(row_id))
                .filter(|project| looks_like_project(&project.place))
                .map(|project| project.folders);
            let composer = view.read(cx).composer().clone();
            composer.update(cx, |composer, cx| composer.set_session_folders(folders, cx));
        }
    }

    pub(super) fn menu_project(&self, ids: &[String]) -> Option<MenuProject> {
        let mut owners = ids.iter().map(|id| {
            self.sessions
                .projects()
                .iter()
                .find(|project| project.rows.iter().any(|row| &row.id == id))
        });
        let first = owners.next()??;
        if !owners.all(|owner| owner.is_some_and(|owner| owner.id == first.id)) {
            return None;
        }
        Some(MenuProject {
            id: first.id.clone(),
            place: path_key(&first.cwd).to_owned(),
            folders: first.folders.clone(),
        })
    }

    pub(super) fn commit_folders(
        &mut self,
        project_id: &str,
        next: Vec<SessionFolder>,
        cx: &mut Context<Self>,
    ) {
        let Some(previous) = self
            .sessions
            .projects()
            .iter()
            .find(|project| project.id == project_id)
            .map(|project| project.folders.clone())
        else {
            return;
        };
        let (env, raw_project) = unscoped(project_id);
        let Some(machine) = self.machine_of(env.as_deref()) else {
            return;
        };
        let calls = folder_calls(&previous, &next);
        self.sessions
            .edit_folders(project_id, |folders| *folders = next);
        self.refresh_rail(cx);
        cx.notify();
        let project_id = project_id.to_owned();
        cx.spawn(async move |workspace, cx| {
            for call in calls {
                let result = match call {
                    FolderCall::Delete(folder_id) => {
                        let Ok(request) = workspace.update(cx, |_, cx| {
                            machine.request::<FoldersDelete>(
                                FoldersDeleteParams {
                                    project_id: raw_project.clone(),
                                    folder_id,
                                    app: None,
                                },
                                cx,
                            )
                        }) else {
                            return;
                        };
                        request.await.map(|_| ())
                    }
                    FolderCall::Upsert(folder) => {
                        let Ok(request) = workspace.update(cx, |_, cx| {
                            machine.request::<FoldersUpsert>(
                                FoldersUpsertParams {
                                    folder: raw_folder(folder),
                                    app: None,
                                },
                                cx,
                            )
                        }) else {
                            return;
                        };
                        request.await.map(|_| ())
                    }
                    FolderCall::Assign {
                        session_id,
                        folder_id,
                        sort,
                    } => {
                        let Ok(request) = workspace.update(cx, |_, cx| {
                            machine.request::<FoldersAssign>(
                                FoldersAssignParams {
                                    project_id: raw_project.clone(),
                                    session_id: unscoped(&session_id).1,
                                    folder_id,
                                    sort,
                                    app: None,
                                },
                                cx,
                            )
                        }) else {
                            return;
                        };
                        request.await.map(|_| ())
                    }
                };
                if let Err(error) = result {
                    let _ = workspace.update(cx, |workspace, cx| {
                        workspace.folders_saved(&project_id, Err(error), cx)
                    });
                    return;
                }
            }
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.folders_saved(&project_id, Ok(()), cx)
            });
        })
        .detach();
    }

    pub(super) fn folders_saved(
        &mut self,
        project_id: &str,
        result: Result<(), CommandError>,
        cx: &mut Context<Self>,
    ) {
        let key = format!("save-folders-{project_id}");
        let Err(error) = result else {
            return self.saved(&key, cx);
        };
        self.sessions.restore_folders(project_id);
        self.save_failed(
            super::machine_states::storage::SaveFailure {
                key,
                title: "Couldn’t save folders".into(),
                name: "Session folders".into(),
                reason: error.to_string(),
                path: None,
                storage_full: false,
            },
            cx,
        );
        self.refresh_rail(cx);
        cx.notify();
    }

    pub(super) fn folder_entries(&self, ids: &[String], cx: &mut Context<Self>) -> Vec<MenuEntry> {
        let Some(project) = self.menu_project(ids) else {
            return Vec::new();
        };
        let mut entries = vec![MenuEntry::Separator];
        let workspace = cx.entity().downgrade();
        let (made, place, owner) = (ids.to_vec(), project.place.clone(), project.id.clone());
        entries.push(
            MenuItem::new(NEW_FOLDER, move |window, cx| {
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.close_session_menu(cx);
                    let Some(project) = workspace.menu_project(&made) else {
                        return;
                    };
                    let id = uuid::Uuid::new_v4().to_string();
                    let Some(next) =
                        create_folder_with_sessions(&project.folders, &owner, &made, id.clone())
                    else {
                        return;
                    };
                    workspace.commit_folders(&owner, next, cx);
                    workspace.start_rename(&place, &id, window, cx);
                });
            })
            .icon(minicode_ui::HugeIcon::FolderPlus)
            .into(),
        );
        if !project.folders.is_empty() {
            entries.push(MenuEntry::Separator);
        }
        for folder in &project.folders {
            let checked = ids
                .iter()
                .all(|id| folder.session_ids.iter().any(|member| member == id));
            let workspace = cx.entity().downgrade();
            let (adding, folder_id, owner) = (ids.to_vec(), folder.id.clone(), project.id.clone());
            entries.push(
                MenuItem::new(format!("Add to {}", folder.name), move |_, cx| {
                    let _ = workspace.update(cx, |workspace, cx| {
                        workspace.close_session_menu(cx);
                        let Some(project) = workspace.menu_project(&adding) else {
                            return;
                        };
                        let next = adding.iter().fold(project.folders, |folders, id| {
                            add_session_to_folder(&folders, &folder_id, id)
                        });
                        workspace.commit_folders(
                            &owner,
                            set_folder_collapsed(next, &folder_id, false),
                            cx,
                        );
                    });
                })
                .icon(minicode_ui::HugeIcon::Folder)
                .selected(checked)
                .into(),
            );
        }
        let foldered = ids
            .iter()
            .filter(|id| folder_containing(&project.folders, id).is_some())
            .count();
        if foldered > 0 {
            let workspace = cx.entity().downgrade();
            let (removing, owner) = (ids.to_vec(), project.id.clone());
            entries.push(
                MenuItem::new(
                    if ids.len() > 1 {
                        "Remove from folders"
                    } else {
                        "Remove from folder"
                    },
                    move |_, cx| {
                        let _ = workspace.update(cx, |workspace, cx| {
                            workspace.close_session_menu(cx);
                            let Some(project) = workspace.menu_project(&removing) else {
                                return;
                            };
                            let next = removing.iter().fold(project.folders, |folders, id| {
                                remove_session_from_folder(&folders, id)
                            });
                            workspace.commit_folders(&owner, next, cx);
                        });
                    },
                )
                .icon(minicode_ui::HugeIcon::Ungroup)
                .into(),
            );
        }
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_picker_filters_by_name_and_offers_a_new_folder_unless_one_matches_exactly() {
        let folders = vec![
            folder("f1", "Design", &[]),
            folder("f2", "Backend", &["s9"]),
        ];
        assert_eq!(
            folder_targets(&folders, ""),
            [
                FolderTarget::Existing("f1".into()),
                FolderTarget::Existing("f2".into())
            ]
        );
        assert_eq!(
            folder_targets(&folders, " des "),
            [
                FolderTarget::Existing("f1".into()),
                FolderTarget::New("des".into())
            ]
        );
        assert_eq!(
            folder_targets(&folders, "DESIGN"),
            [FolderTarget::Existing("f1".into())]
        );
        assert!(folder_targets(&[], "  ").is_empty());
    }

    #[test]
    fn placing_a_session_opens_its_folder_or_creates_one_with_the_typed_name() {
        let folders = vec![
            folder("f1", "Design", &["s1"]),
            folder("f2", "Backend", &[]),
        ];
        let placed = place_session_in_folder(
            &folders,
            "p",
            "s1",
            &FolderTarget::Existing("f2".into()),
            "x".into(),
        );
        let f2 = placed
            .iter()
            .find(|folder| folder.id == "f2")
            .expect("f2 kept");
        assert_eq!(f2.session_ids, ["s1"]);
        assert!(!f2.collapsed, "the folder it went into opens");
        assert!(
            placed.iter().all(|folder| folder.id != "f1"),
            "the emptied folder goes"
        );
        let created = place_session_in_folder(
            &folders,
            "p",
            "s2",
            &FolderTarget::New(" Ops ".into()),
            "n1".into(),
        );
        assert_eq!(created[0].id, "n1");
        assert_eq!(created[0].name, "Ops");
        assert_eq!(created[0].session_ids, ["s2"]);
        assert_eq!(
            place_session_in_folder(
                &folders,
                "p",
                "s2",
                &FolderTarget::New("  ".into()),
                "n2".into()
            ),
            folders
        );
    }

    fn folder(id: &str, name: &str, members: &[&str]) -> SessionFolder {
        SessionFolder {
            id: id.into(),
            project_id: "p".into(),
            name: name.into(),
            collapsed: true,
            sort: 0,
            color_index: None,
            custom_color: None,
            session_ids: members.iter().map(|id| id.to_string()).collect(),
        }
    }

    fn members(folders: &[SessionFolder]) -> Vec<(String, Vec<String>)> {
        folders
            .iter()
            .map(|folder| (folder.id.clone(), folder.session_ids.clone()))
            .collect()
    }

    #[test]
    fn a_new_folder_leads_takes_its_sessions_from_others_and_gets_a_free_name() {
        let folders = vec![
            folder("f", NEW_FOLDER, &["a"]),
            folder("g", "Review", &["b", "c"]),
        ];
        let next = create_folder_with_sessions(
            &folders,
            "p",
            &["a".into(), "b".into(), "a".into()],
            "n".into(),
        )
        .expect("a folder");
        assert_eq!(
            members(&next),
            [
                ("n".into(), vec!["a".into(), "b".into()]),
                ("g".into(), vec!["c".to_string()])
            ]
        );
        assert_eq!(next[0].name, NEW_FOLDER);
        assert!(!next[0].collapsed);
        assert_eq!(unique_folder_name(&folders, NEW_FOLDER), "New folder 2");
        assert!(create_folder_with_sessions(&folders, "p", &[], "n".into()).is_none());
    }

    #[test]
    fn a_session_moves_between_folders_and_an_emptied_folder_goes() {
        let folders = vec![folder("f", "One", &["a"]), folder("g", "Two", &["b"])];
        let moved = add_session_to_folder(&folders, "g", "a");
        assert_eq!(
            members(&moved),
            [("g".into(), vec!["b".to_string(), "a".into()])]
        );
        assert_eq!(add_session_to_folder(&folders, "missing", "a"), folders);
        let removed = remove_session_from_folder(&folders, "b");
        assert_eq!(members(&removed), [("f".into(), vec!["a".to_string()])]);
        let opened = set_folder_collapsed(folders, "g", false);
        assert!(opened[0].collapsed && !opened[1].collapsed);
    }

    #[test]
    fn a_custom_colour_replaces_the_palette_pick_in_lower_case_and_a_bad_hex_changes_nothing() {
        let mut painted = folder("f", "One", &["a"]);
        painted.color_index = Some(3);
        let folders = vec![painted, folder("g", "Two", &["b"])];
        let next = set_folder_custom_color(&folders, "f", "#A1B2C3");
        assert_eq!(next[0].custom_color.as_deref(), Some("#a1b2c3"));
        assert_eq!(next[0].color_index, None);
        assert_eq!(next[1], folders[1]);
        assert_eq!(set_folder_custom_color(&folders, "f", "red"), folders);
        assert_eq!(packed(gpui::rgb(0xa1b2c3).into()), 0xa1b2c3);
    }

    #[test]
    fn a_drop_joins_the_folder_under_it_or_wraps_two_loose_sessions_in_a_new_one() {
        let folders = vec![folder("f", "One", &["a"]), folder("g", "Two", &["b"])];
        let drop = |dragged: &str, target: ListDrop| {
            apply_session_list_drop(&folders, "p", dragged, &target, "n".into())
        };
        let (joined, made) = drop("x", ListDrop::Folder("g".into()));
        assert_eq!(made, None);
        assert_eq!(
            members(&joined)[1],
            ("g".into(), vec!["b".into(), "x".into()])
        );
        assert!(!joined[1].collapsed);
        let (beside, _) = drop("a", ListDrop::Session("b".into()));
        assert_eq!(
            members(&beside),
            [("g".into(), vec!["b".into(), "a".into()])]
        );
        let (wrapped, made) = drop("x", ListDrop::Session("y".into()));
        assert_eq!(made.as_deref(), Some("n"));
        assert_eq!(
            members(&wrapped)[0],
            ("n".into(), vec!["x".into(), "y".into()])
        );
        assert_eq!(
            drop("x", ListDrop::Session("x".into())),
            (folders.clone(), None)
        );
        assert_eq!(drop("a", ListDrop::Session("a".into())).0, folders);
        let sibling = vec![folder("f", "One", &["a", "c"])];
        let (same, _) = apply_session_list_drop(
            &sibling,
            "p",
            "a",
            &ListDrop::Session("c".into()),
            "n".into(),
        );
        assert_eq!(same, sibling);
    }

    #[test]
    fn reordering_moves_only_the_named_folders_and_keeps_the_rest_in_their_slots() {
        let folders = vec![
            folder("f", "One", &["a"]),
            folder("o", "Other project", &["z"]),
            folder("g", "Two", &["b"]),
        ];
        let order = |ids: &[&str]| {
            let ids: Vec<String> = ids.iter().map(|id| id.to_string()).collect();
            reorder_session_folders(&folders, &ids)
                .into_iter()
                .map(|folder| folder.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(order(&["g", "f"]), ["g", "o", "f"]);
        assert_eq!(order(&["f", "g"]), ["f", "o", "g"]);
        assert_eq!(order(&["g", "missing", "f"]), ["g", "o", "f"]);
        assert_eq!(order(&["g"]), ["f", "o", "g"]);
    }

    #[test]
    fn saving_writes_only_the_folders_and_memberships_the_edit_changed() {
        let previous = vec![folder("f", "One", &["a", "b"]), folder("g", "Two", &["c"])];
        let mut renamed = previous[0].clone();
        renamed.name = "Uno".into();
        renamed.session_ids = vec!["b".into(), "a".into()];
        let next = vec![renamed.clone()];
        assert_eq!(
            folder_calls(&previous, &next),
            [
                FolderCall::Delete("g".into()),
                FolderCall::Upsert(renamed),
                FolderCall::Assign {
                    session_id: "b".into(),
                    folder_id: Some("f".into()),
                    sort: Some(0)
                },
                FolderCall::Assign {
                    session_id: "a".into(),
                    folder_id: Some("f".into()),
                    sort: Some(1)
                },
                FolderCall::Assign {
                    session_id: "c".into(),
                    folder_id: None,
                    sort: None
                },
            ]
        );
        assert!(folder_calls(&previous, &previous).is_empty());
        let mut moved = previous.clone();
        moved.swap(0, 1);
        let sorted = folder_calls(&previous, &moved)
            .into_iter()
            .map(|call| match call {
                FolderCall::Upsert(folder) => (folder.id, folder.sort),
                other => panic!("only upserts reorder: {other:?}"),
            })
            .collect::<Vec<_>>();
        assert_eq!(sorted, [("g".to_string(), 0), ("f".to_string(), 1)]);
    }
}
