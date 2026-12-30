use std::collections::{BTreeMap, HashSet};

use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, Focusable, Modifiers, Pixels, Point,
    PromptLevel, Subscription, Task, Window, px,
};
use minicode_app_client::rules::labels::{session_display_title, session_id_line};
use minicode_app_client::rules::session_list::is_session_busy;
use minicode_app_client::rules::workspace_tabs::{
    WorkspaceTab, files_in_workspace_tabs, is_filesystem_tab,
};
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::organization::{PinsSet, PinsSetParams};
use minicode_connection::minicode_protocol::sessions::{
    HostSessionSummary, SessionDeleteParams, SessionUpdateParams, SessionsDelete, SessionsUpdate,
};
use minicode_display::session_title::format_session_title;
use minicode_ui::HugeIcon;
use minicode_ui::menu::{ActionMenu, MenuEntry, MenuItem};
use minicode_ui::popover::{Align, Anchor};
use minicode_ui::{Field, FieldEvent, FieldKind};

use super::Workspace;
use super::automation_confirm::Delivering;
use crate::machine::Machine;
use crate::rail::Item;
use crate::scope::unscoped;

pub const DISCARD_UNSAVED_ARCHIVE: &str = "Archive this conversation with unsaved files?";
pub const DISCARD_UNSAVED_DELETE: &str = "Delete this conversation with unsaved files?";
pub const DISCARD_YES: &str = "Yes";
pub const DISCARD_NO: &str = "No";
pub const STOP_AND_ARCHIVE_TITLE: &str = "Stop and archive this session?";
pub const STOP_AND_ARCHIVE_YES: &str = "Stop and archive";
pub const STOP_AND_DELETE_TITLE: &str = "Stop and delete this session?";
pub const STOP_AND_DELETE_YES: &str = "Stop and delete";
pub const SESSION_WORKING: &str = "session_working";
pub const MENU_WIDTH: f32 = 228.;
const APP_TITLE: &str = "Minicode";

pub(crate) mod fork;
mod selection;
pub use selection::{
    ARCHIVE_SELECTED, ARCHIVE_YES, Bulk, DELETE_SELECTED, DELETE_YES, KEEP,
    SCHEDULED_ARCHIVE_TITLE, UNARCHIVE_SELECTED, UNDERSTOOD, bulk_question, bulk_refusal,
};

pub struct SessionRename {
    pub session_id: String,
    pub field: Entity<Field>,
    _events: Subscription,
    _blur: Subscription,
}

#[derive(Default)]
pub struct Picks {
    pub selected: HashSet<String>,
    anchor: Option<String>,
    context: bool,
    pub menu: Option<(String, Point<Pixels>)>,
    pub renaming: Option<SessionRename>,
    pub(in crate::workspace) removing: HashSet<String>,
    pub colour: Option<super::folders::FolderColour>,
    pub(in crate::workspace) pressed_card: bool,
}

pub fn action_ids(clicked: &str, selected: &HashSet<String>, ordered: &[String]) -> Vec<String> {
    if !selected.contains(clicked) || selected.len() <= 1 {
        return vec![clicked.to_owned()];
    }
    let ids = ordered
        .iter()
        .filter(|id| selected.contains(*id))
        .cloned()
        .collect::<Vec<_>>();
    if ids.is_empty() {
        vec![clicked.to_owned()]
    } else {
        ids
    }
}

fn delete_confirmation(ids: &[String]) -> Option<String> {
    match ids {
        [one] if crate::scope::unscoped(one).0.is_some() => {
            Some("Delete this conversation? This can\u{2019}t be undone.".to_owned())
        }
        _ => None,
    }
}

fn working(error: &CommandError) -> bool {
    matches!(error, CommandError::Server(wire) if wire.reason.as_deref() == Some(SESSION_WORKING))
}

fn working_question(agents: usize) -> String {
    if agents > 0 {
        format!(
            "It's still working, and {agents} {} running.",
            if agents == 1 {
                "agent is"
            } else {
                "agents are"
            }
        )
    } else {
        "It's still working.".into()
    }
}

pub(super) fn update(project_id: String, session_id: String) -> SessionUpdateParams {
    SessionUpdateParams {
        project_id,
        session_id,
        title: None,
        archived: None,
        stop_working: None,
        linked_work_item: None,
        fallback_models: None,
        attributes: BTreeMap::new(),
        expected_revision: None,
        app: None,
    }
}

pub(super) fn tell(text: String, window: &mut Window, cx: &mut gpui::App) {
    let answer = window.prompt(PromptLevel::Critical, APP_TITLE, Some(&text), &["OK"], cx);
    cx.background_executor()
        .spawn(async move {
            let _ = answer.await;
        })
        .detach();
}

impl Workspace {
    fn working_selection(&self, ids: &[String]) -> (usize, usize) {
        let mut working = 0;
        let mut agents = 0;
        let tree = self.sessions.agent_tree();
        for id in ids {
            let row = self.summary_of(id);
            let count = tree.working_agents(id)
                + row
                    .as_ref()
                    .and_then(|row| row.running_subagents)
                    .unwrap_or(0) as usize;
            let busy = count > 0 || row.as_ref().is_some_and(|row| is_session_busy(row, false));
            if busy {
                working += 1;
                agents += count;
            }
        }
        (working, agents)
    }

    fn shown_session_ids(&self) -> Vec<String> {
        self.rail_items
            .iter()
            .filter_map(|item| match &item.item {
                Item::Session(card) => Some(card.id.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn press_card(&mut self) {
        self.picks.pressed_card = true;
    }

    pub(super) fn close_list_menus(&mut self) -> bool {
        let folder = matches!(self.menu, Some(super::Menu::Folder { .. }));
        let open = self.picks.menu.is_some() || self.narrow.menu.is_some() || folder;
        if self.picks.menu.is_some() && self.picks.context {
            self.clear_picks();
        }
        self.picks.menu = None;
        self.narrow.menu = None;
        if folder {
            self.menu = None;
        }
        open
    }

    pub(super) fn clear_picks(&mut self) {
        self.picks.anchor = None;
        self.picks.context = false;
        self.picks.selected.clear();
        self.picks.menu = None;
    }

    pub(super) fn clear_picks_on_escape(
        &mut self,
        event: &gpui::KeyDownEvent,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "escape"
            && self.picks.menu.is_none()
            && !self.picks.selected.is_empty()
        {
            self.clear_picks();
            cx.notify();
        }
    }

    pub(super) fn clear_picks_off_the_cards(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.picks.pressed_card) || self.picks.selected.is_empty() {
            return;
        }
        self.clear_picks();
        cx.notify();
    }

    pub(super) fn prune_picks(&mut self) {
        if self.picks.selected.is_empty() && self.picks.anchor.is_none() {
            return;
        }
        let shown = self.shown_session_ids().into_iter().collect::<HashSet<_>>();
        self.picks.selected.retain(|id| shown.contains(id));
        if self
            .picks
            .anchor
            .as_ref()
            .is_some_and(|anchor| !shown.contains(anchor))
        {
            self.picks.anchor = None;
        }
    }

    pub(super) fn summary_of(&self, id: &str) -> Option<HostSessionSummary> {
        self.sessions.rows().find(|row| row.id == id).cloned()
    }

    pub(super) fn target_of(&self, id: &str) -> Option<(Machine, String, String)> {
        let summary = self.summary_of(id)?;
        let (env, raw) = unscoped(id);
        let machine = self.machine_of(env.as_deref())?;
        Some((machine, unscoped(&summary.project_id).1, raw))
    }

    fn claim(&mut self, id: &str) -> Option<(Machine, String, String)> {
        if self.picks.removing.contains(id) {
            return None;
        }
        let target = self.target_of(id)?;
        self.picks.removing.insert(id.to_owned());
        Some(target)
    }

    pub fn select_card(
        &mut self,
        id: &str,
        modifiers: Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.picks.context = false;
        self.picks.menu = None;
        if crate::settings::keybindings::session_click::modifier_held(modifiers, cx) {
            self.picks.selected.clear();
            if let Some(row) = self.summary_of(id) {
                self.open_clicked(&row, modifiers, window, cx);
            }
            return;
        }
        let adding = modifiers.platform || modifiers.control;
        if modifiers.shift {
            let shown = self.shown_session_ids();
            if self
                .picks
                .anchor
                .as_ref()
                .is_some_and(|anchor| !shown.contains(anchor))
            {
                self.picks.anchor = None;
            }
            let active = self
                .open
                .as_ref()
                .map(|view| view.read(cx).row_id().to_owned());
            let anchor = self
                .picks
                .anchor
                .clone()
                .or(active)
                .unwrap_or_else(|| id.to_owned());
            let start = shown.iter().position(|shown| *shown == anchor);
            let end = shown.iter().position(|shown| shown == id);
            let range = match (start, end) {
                (Some(start), Some(end)) => shown[start.min(end)..=start.max(end)].to_vec(),
                _ => vec![id.to_owned()],
            };
            self.picks.anchor = Some(if start.is_none() {
                id.to_owned()
            } else {
                anchor
            });
            if !adding {
                self.picks.selected.clear();
            }
            self.picks.selected.extend(range);
            cx.notify();
            return;
        }
        self.picks.anchor = Some(id.to_owned());
        if adding {
            if !self.picks.selected.remove(id) {
                self.picks.selected.insert(id.to_owned());
            }
            if self.picks.selected.is_empty() {
                self.picks.anchor = None;
            }
            cx.notify();
            return;
        }
        self.picks.selected.clear();
        if let Some(row) = self.summary_of(id) {
            self.open_clicked(&row, modifiers, window, cx);
        }
    }

    pub fn open_session_menu(&mut self, id: &str, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.picks.context = self.picks.context || !self.picks.selected.contains(id);
        if self.picks.context {
            self.picks.selected = HashSet::from([id.to_owned()]);
        }
        self.narrow.menu = None;
        self.menu = None;
        self.picks.menu = Some((id.to_owned(), at));
        cx.notify();
    }

    pub(super) fn close_session_menu(&mut self, cx: &mut Context<Self>) {
        self.picks.menu = None;
        if self.picks.context {
            self.picks.context = false;
            self.picks.anchor = None;
            self.picks.selected.clear();
        }
        cx.notify();
    }

    fn menu_ids(&self) -> Vec<String> {
        let Some((clicked, _)) = &self.picks.menu else {
            return Vec::new();
        };
        action_ids(clicked, &self.picks.selected, &self.shown_session_ids())
    }

    fn session_item(
        &self,
        label: &'static str,
        act: impl Fn(&mut Workspace, Vec<String>, &mut Window, &mut Context<Workspace>) + 'static,
        cx: &mut Context<Self>,
    ) -> MenuItem {
        let workspace = cx.entity().downgrade();
        MenuItem::new(label, move |window, cx| {
            let _ = workspace.update(cx, |workspace, cx| {
                let ids = workspace.menu_ids();
                workspace.close_session_menu(cx);
                act(workspace, ids, window, cx);
            });
        })
    }

    pub(super) fn session_menu(&self, cx: &mut Context<Self>) -> Option<ActionMenu> {
        let (clicked, at) = self.picks.menu.clone()?;
        let ids = self.menu_ids();
        let many = ids.len() > 1;
        let pinned = ids.iter().all(|id| self.sessions.is_pinned(id));
        let archived = ids
            .iter()
            .all(|id| self.summary_of(id).is_some_and(|row| row.archived));
        let workspace = cx.entity().downgrade();
        let close = move |_, _: &mut Window, cx: &mut gpui::App| {
            let _ = workspace.update(cx, |workspace, cx| workspace.close_session_menu(cx));
        };
        let mut entries = vec![MenuEntry::Item(
            self.session_item(
                if pinned { "Unpin" } else { "Pin" },
                move |workspace, ids, _, cx| workspace.pin_sessions(ids, !pinned, cx),
                cx,
            )
            .icon(if pinned {
                HugeIcon::PinOff
            } else {
                HugeIcon::Pin
            }),
        )];
        if !many {
            if let Some(fork) = self.fork_menu_item(&clicked, cx) {
                entries.push(fork.into());
            }
            entries.push(
                self.session_item(
                    "Rename",
                    |workspace, ids, window, cx| {
                        if let Some(id) = ids.first() {
                            workspace.start_session_rename(id, window, cx);
                        }
                    },
                    cx,
                )
                .icon(HugeIcon::Pencil)
                .shortcut("F2")
                .into(),
            );
            entries.push(
                self.session_item(
                    "Copy session ID",
                    |workspace, ids, _, cx| {
                        if let Some(id) = ids.first() {
                            workspace.copy_session_id(id, cx);
                        }
                    },
                    cx,
                )
                .icon(HugeIcon::Copy)
                .into(),
            );
        }
        if !many {
            entries.push(self.link_menu_item(&clicked, cx).into());
        }
        entries.extend(self.folder_entries(&ids, cx));
        entries.extend(self.reminder_session_entries(&ids, cx));
        entries.push(MenuEntry::Separator);
        entries.push(
            self.session_item(
                if archived { "Unarchive" } else { "Archive" },
                move |workspace, ids, window, cx| {
                    workspace.archive_sessions(ids, !archived, window, cx)
                },
                cx,
            )
            .icon(HugeIcon::Archive)
            .into(),
        );
        entries.push(
            self.session_item(
                "Delete",
                |workspace, ids, window, cx| workspace.delete_sessions(ids, window, cx),
                cx,
            )
            .icon(HugeIcon::Trash2)
            .shortcut("\u{232b}")
            .danger(true)
            .into(),
        );
        Some(
            ActionMenu::new(
                gpui::ElementId::Name(format!("session-menu-{clicked}").into()),
                Anchor::Point(at),
                "Session actions",
                close,
            )
            .explorer()
            .width(px(MENU_WIDTH))
            .align(Align::Start)
            .entries(entries),
        )
    }

    pub fn pin_sessions(&mut self, ids: Vec<String>, pinned: bool, cx: &mut Context<Self>) {
        for id in ids {
            let Some((machine, _, raw)) = self.target_of(&id) else {
                continue;
            };
            let request = machine.request::<PinsSet>(
                PinsSetParams {
                    session_id: raw,
                    pinned,
                    app: None,
                },
                cx,
            );
            cx.spawn(async move |workspace, cx| {
                let Err(error) = request.await else {
                    return;
                };
                let verb = if pinned { "pin" } else { "unpin" };
                let _ = workspace.update(cx, |workspace, cx| {
                    workspace.report(format!("Could not {verb} this conversation. {error}"));
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub fn copy_session_id(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(row) = self.summary_of(id) else {
            return;
        };
        let raw = unscoped(id).1;
        cx.write_to_clipboard(ClipboardItem::new_string(session_id_line(
            &raw,
            row.harness.as_str(),
            row.provider_session_id.as_deref(),
        )));
    }

    pub fn start_session_rename(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.summary_of(id) else {
            return;
        };
        let title = session_display_title(&row.title, &row.harness).to_owned();
        let field = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label("Conversation name");
            let end = title.len();
            field.set_text(title, cx);
            field.select_range(0..end, cx);
            field
        });
        let events = cx.subscribe(&field, |workspace, _, event, cx| {
            if *event == FieldEvent::Submit {
                workspace.finish_session_rename(true, cx);
            }
        });
        let handle = field.focus_handle(cx);
        let blur = cx.on_blur(&handle, window, |workspace, _, cx| {
            workspace.finish_session_rename(true, cx)
        });
        window.focus(&handle, cx);
        self.picks.renaming = Some(SessionRename {
            session_id: id.to_owned(),
            field,
            _events: events,
            _blur: blur,
        });
        cx.notify();
    }

    pub fn finish_session_rename(&mut self, commit: bool, cx: &mut Context<Self>) {
        let Some(renaming) = self.picks.renaming.take() else {
            return;
        };
        cx.notify();
        let text = renaming.field.read(cx).text().to_owned();
        if !commit || text.trim().is_empty() {
            return;
        }
        let Some(row) = self.summary_of(&renaming.session_id) else {
            return;
        };
        let Some((machine, project_id, raw)) = self.target_of(&renaming.session_id) else {
            return;
        };
        let title = format_session_title(row.harness, &text);
        if title == row.title {
            return;
        }
        let request = machine.request::<SessionsUpdate>(
            SessionUpdateParams {
                title: Some(title),
                ..update(project_id, raw)
            },
            cx,
        );
        cx.spawn(async move |workspace, cx| {
            let Err(error) = request.await else {
                return;
            };
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.report(format!("Could not rename this conversation. {error}"));
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn session_rename_field(&self, item: &Item) -> Option<Entity<Field>> {
        let renaming = self.picks.renaming.as_ref()?;
        match item {
            Item::Session(card) if card.id == renaming.session_id => Some(renaming.field.clone()),
            _ => None,
        }
    }

    fn closes_unsaved(&self, row_id: &str, cx: &App) -> bool {
        let tabs: Vec<WorkspaceTab> = self
            .decks
            .tabs()
            .iter()
            .filter(|tab| tab.content_id == row_id)
            .cloned()
            .collect();
        files_in_workspace_tabs(&tabs).into_iter().any(|file| {
            is_filesystem_tab(file)
                && self
                    .editors
                    .get(&file.id)
                    .is_some_and(|(pane, _)| pane.read(cx).is_dirty(cx))
        })
    }

    pub(super) fn archive_focused_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self
            .decks
            .active()
            .filter(|tab| tab.diff_focused != Some(true))
            .map(|tab| tab.focused_id.clone())
            .filter(|id| self.views.contains_key(id))
        else {
            return;
        };
        self.archive_sessions(vec![id], true, window, cx);
    }

    pub fn archive_sessions(
        &mut self,
        ids: Vec<String>,
        archived: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.archive_sessions_finished(ids, archived, window, cx)
            .detach();
    }

    pub(super) fn archive_sessions_finished(
        &mut self,
        ids: Vec<String>,
        archived: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        self.archive_sessions_confirmed(ids, archived, false, window, cx)
    }

    fn archive_sessions_confirmed(
        &mut self,
        ids: Vec<String>,
        archived: bool,
        selection: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        if !archived {
            return self.archive_sessions_with(ids, false, selection, Vec::new(), window, cx);
        }
        self.after_delivering(
            ids,
            window,
            cx,
            move |workspace, ids, delivering, window, cx| {
                workspace.archive_sessions_with(ids, true, selection, delivering, window, cx)
            },
        )
    }

    fn archive_sessions_with(
        &mut self,
        ids: Vec<String>,
        archived: bool,
        selection: bool,
        delivering: Vec<Delivering>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let (working_count, agents) = if archived && ids.len() == 1 && !selection {
            self.working_selection(&ids)
        } else {
            (0, 0)
        };
        let multi = selection || ids.len() > 1;
        let automations = !delivering.is_empty();
        let bulk = (archived && multi && (!automations || self.busy_in(&ids) > 0))
            .then(|| self.bulk_prompt(&ids, Bulk::Archive, window, cx));
        if matches!(bulk, Some(None)) {
            return Task::ready(false);
        }
        let bulk = bulk.filter(|_| !automations);
        let confirmation = bulk.flatten().or_else(|| {
            archived
                .then(|| self.single_archive_prompt(&ids, working_count, agents, window, cx))
                .flatten()
        });
        let affected = ids.clone();
        cx.spawn_in(window, async move |workspace, cx| {
            if let Some(confirmation) = confirmation
                && confirmation.await != Ok(0)
            {
                return false;
            }
            if automations {
                let Ok(answer) = workspace.update_in(cx, |workspace, window, cx| {
                    workspace.automation_confirm(
                        &affected,
                        delivering,
                        Bulk::Archive,
                        multi,
                        window,
                        cx,
                    )
                }) else {
                    return false;
                };
                if answer.await != Ok(0) {
                    return false;
                }
            }
            let mut finished = true;
            for id in ids {
                let selected_working = workspace
                    .read_with(cx, |workspace, _| {
                        workspace.working_selection(std::slice::from_ref(&id)).0 > 0
                    })
                    .unwrap_or(false);
                if archived && keeps_unsaved(&workspace, &id, DISCARD_UNSAVED_ARCHIVE, cx).await {
                    finished = false;
                    continue;
                }
                let Ok(Some((machine, project_id, raw))) =
                    workspace.update(cx, |workspace, _| workspace.claim(&id))
                else {
                    return false;
                };
                let params = SessionUpdateParams {
                    archived: Some(archived),
                    ..update(project_id, raw)
                };
                let ask = |stop: bool, cx: &mut gpui::AsyncWindowContext| {
                    let params = SessionUpdateParams {
                        stop_working: stop.then_some(true),
                        ..params.clone()
                    };
                    cx.update(|_, cx| machine.request::<SessionsUpdate>(params, cx))
                };
                let confirmed = archived && working_count > 0;
                let mut still_working = archived && selected_working && !confirmed;
                let mut result = Ok(false);
                if !still_working {
                    let Ok(first) = ask(confirmed && selected_working, cx) else {
                        return false;
                    };
                    result = first.await.map(|_| true);
                    still_working =
                        archived && !selected_working && result.as_ref().is_err_and(working);
                }
                if still_working {
                    let Ok(confirm) = cx.update(|window, cx| {
                        window.prompt(
                            PromptLevel::Warning,
                            STOP_AND_ARCHIVE_TITLE,
                            Some("It's still working."),
                            &[STOP_AND_ARCHIVE_YES, "Cancel"],
                            cx,
                        )
                    }) else {
                        return false;
                    };
                    result = if matches!(confirm.await, Ok(0)) {
                        let Ok(again) = ask(true, cx) else {
                            return false;
                        };
                        again.await.map(|_| true)
                    } else {
                        Ok(false)
                    };
                }
                let done = workspace.update_in(cx, |workspace, window, cx| {
                    workspace.picks.removing.remove(&id);
                    match result {
                        Ok(true) => {
                            if archived {
                                workspace.close_session_tabs(&id, window, cx);
                            }
                            true
                        }
                        Ok(false) => false,
                        Err(error) => {
                            let verb = if archived { "archive" } else { "unarchive" };
                            tell(
                                format!("Could not {verb} this conversation.\n\n{error}"),
                                window,
                                cx,
                            );
                            false
                        }
                    }
                });
                if !matches!(done, Ok(true)) {
                    return false;
                }
            }
            finished
        })
    }

    pub fn delete_sessions(
        &mut self,
        ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_sessions_finished(ids, window, cx).detach();
    }

    pub(super) fn delete_sessions_finished(
        &mut self,
        ids: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        self.delete_sessions_confirmed(ids, false, window, cx)
    }

    fn delete_sessions_confirmed(
        &mut self,
        ids: Vec<String>,
        selection: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        self.after_delivering(
            ids,
            window,
            cx,
            move |workspace, ids, delivering, window, cx| {
                workspace.delete_sessions_with(ids, selection, delivering, window, cx)
            },
        )
    }

    fn delete_sessions_with(
        &mut self,
        ids: Vec<String>,
        selection: bool,
        delivering: Vec<Delivering>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        let (working_count, agents) = if ids.len() == 1 && !selection {
            self.working_selection(&ids)
        } else {
            (0, 0)
        };
        let multi = selection || ids.len() > 1;
        let automations = !delivering.is_empty();
        let bulk = (multi && (!automations || self.busy_in(&ids) > 0))
            .then(|| self.bulk_prompt(&ids, Bulk::Delete, window, cx));
        if matches!(bulk, Some(None)) {
            return Task::ready(false);
        }
        let bulk = bulk.filter(|_| !automations);
        let confirm = bulk.flatten().or_else(|| {
            (working_count > 0)
                .then(|| {
                    window.prompt(
                        PromptLevel::Warning,
                        STOP_AND_DELETE_TITLE,
                        Some(&working_question(agents)),
                        &[STOP_AND_DELETE_YES, "Cancel"],
                        cx,
                    )
                })
                .or_else(|| {
                    (!automations).then_some(())?;
                    delete_confirmation(&ids).map(|question| {
                        window.prompt(
                            PromptLevel::Warning,
                            APP_TITLE,
                            Some(&question),
                            &["Yes", "No"],
                            cx,
                        )
                    })
                })
        });
        let affected = ids.clone();
        cx.spawn_in(window, async move |workspace, cx| {
            if let Some(confirm) = confirm
                && !matches!(confirm.await, Ok(0))
            {
                return false;
            }
            if automations {
                let Ok(answer) = workspace.update_in(cx, |workspace, window, cx| {
                    workspace.automation_confirm(
                        &affected,
                        delivering,
                        Bulk::Delete,
                        multi,
                        window,
                        cx,
                    )
                }) else {
                    return false;
                };
                if answer.await != Ok(0) {
                    return false;
                }
            }
            let mut finished = true;
            for id in ids {
                if keeps_unsaved(&workspace, &id, DISCARD_UNSAVED_DELETE, cx).await {
                    finished = false;
                    continue;
                }
                let started_working = working_count == 0
                    && workspace
                        .read_with(cx, |workspace, _| {
                            workspace.working_selection(std::slice::from_ref(&id)).0 > 0
                        })
                        .unwrap_or(false);
                if started_working {
                    let Ok(answer) = cx.update(|window, cx| {
                        window.prompt(
                            PromptLevel::Warning,
                            STOP_AND_DELETE_TITLE,
                            Some("It's still working."),
                            &[STOP_AND_DELETE_YES, "Cancel"],
                            cx,
                        )
                    }) else {
                        return false;
                    };
                    if !matches!(answer.await, Ok(0)) {
                        return false;
                    }
                }
                let Ok(Some((machine, project_id, raw))) =
                    workspace.update(cx, |workspace, _| workspace.claim(&id))
                else {
                    return false;
                };
                let Ok(request) = cx.update(|_, cx| {
                    machine.request::<SessionsDelete>(
                        SessionDeleteParams {
                            project_id,
                            session_id: raw,
                            app: None,
                        },
                        cx,
                    )
                }) else {
                    return false;
                };
                let result = request.await;
                let done = workspace.update_in(cx, |workspace, window, cx| {
                    workspace.picks.removing.remove(&id);
                    workspace.picks.selected.remove(&id);
                    match result {
                        Ok(_) => {
                            workspace.close_session_tabs(&id, window, cx);
                            true
                        }
                        Err(error) => {
                            tell(
                                format!("Could not delete this conversation.\n\n{error}"),
                                window,
                                cx,
                            );
                            false
                        }
                    }
                });
                if !matches!(done, Ok(true)) {
                    return false;
                }
            }
            finished
        })
    }
}

async fn keeps_unsaved(
    workspace: &gpui::WeakEntity<Workspace>,
    id: &str,
    question: &'static str,
    cx: &mut gpui::AsyncWindowContext,
) -> bool {
    let unsaved = workspace
        .read_with(cx, |workspace, cx| workspace.closes_unsaved(id, cx))
        .unwrap_or(false);
    if !unsaved {
        return false;
    }
    let Ok(answer) = cx.update(|window, cx| {
        window.prompt(
            PromptLevel::Warning,
            APP_TITLE,
            Some(question),
            &[DISCARD_YES, DISCARD_NO],
            cx,
        )
    }) else {
        return true;
    };
    answer.await != Ok(0)
}

#[cfg(test)]
mod tests;
