use super::Workspace;
use crate::{
    machine::Machine,
    notice::cards::{
        actions::{Action, ActionNotice, Actions},
        approvals::{Approvals, AsyncAsk, Target},
        reminders::{ReminderEvent, Reminders},
        updates::Updates,
    },
    scope::unscoped,
    settings::remaining::data::Data,
};
use gpui::{
    AnyElement, AppContext, Context, Entity, IntoElement, ParentElement, Subscription, Window,
};
use minicode_ui::notice::NoticeStack;
use std::{collections::HashMap, rc::Rc};
#[cfg(test)]
#[path = "approval_lineage_tests.rs"]
mod approval_lineage_tests;

#[cfg(test)]
#[path = "reminder_menu_tests.rs"]
mod reminder_menu_tests;

#[cfg(test)]
#[path = "notification_preferences_tests.rs"]
mod notification_preferences_tests;

pub struct Cards {
    actions: Entity<Actions>,
    reminders: Entity<Reminders>,
    approvals: Entity<Approvals>,
    conversation_focus: Option<String>,
    updates: Option<Entity<Updates>>,
    startup_ready: bool,
    _startup_view: Option<(gpui::EntityId, Subscription)>,
    data: HashMap<minicode_connection::machines::MachineId, Entity<Data>>,
    _updated: Option<Subscription>,
    _observers: Vec<Subscription>,
}

impl Cards {
    pub(super) fn show_action(&self, notice: ActionNotice, cx: &mut Context<Workspace>) {
        self.actions
            .update(cx, |actions, cx| actions.show(notice, cx));
    }

    pub(super) fn dismiss_action(&self, key: &str, cx: &mut Context<Workspace>) {
        self.actions
            .update(cx, |actions, cx| actions.dismiss(key, cx));
    }
    #[cfg(test)]
    pub(super) fn action_keys(&self, cx: &gpui::App) -> Vec<String> {
        self.actions.read(cx).keys()
    }
}

impl Workspace {
    pub(super) fn show_send_notice(
        &mut self,
        notice: &crate::composer_files::SendNotice,
        cx: &mut Context<Self>,
    ) {
        let details = notice.details.clone();
        self.cards.show_action(
            ActionNotice {
                key: notice.key.clone(),
                title: notice.title.into(),
                name: notice.name.clone(),
                reason: notice.reason.clone(),
                path: None,
                action: Some(Action {
                    label: "Copy details".into(),
                    run: Rc::new(move |_, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(details.clone()));
                    }),
                }),
            },
            cx,
        );
    }

    pub(super) fn focus_notice_conversation(
        &mut self,
        session: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if self.cards.conversation_focus != session {
            self.cards.conversation_focus = session;
            cx.notify();
        }
    }

    pub(super) fn render_notice_stack(&mut self, cx: &mut Context<Self>) -> NoticeStack {
        let connection = self.render_notice(cx);
        let storage = self.render_storage_notices(cx);
        NoticeStack::new()
            .children(self.notices_before_connection(cx))
            .children(connection)
            .children(storage)
            .children(self.notices_after_connection(cx))
    }

    pub(super) fn new_notice_cards(machine: Option<Machine>, cx: &mut Context<Self>) -> Cards {
        let data = machine
            .as_ref()
            .map(|machine| Data::shared(machine.clone(), cx));
        let actions = cx.new(|_| Actions::default());
        let workspace = cx.weak_entity();
        let open_reminder = Rc::new(move |reminder, window: &mut Window, cx: &mut gpui::App| {
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.open_notice_reminder(reminder, window, cx)
            });
        });
        let workspace = cx.weak_entity();
        let settings = Rc::new(move |window: &mut Window, cx: &mut gpui::App| {
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.open_settings(window, cx);
                if let Some(view) = &workspace.settings_view {
                    view.update(cx, |view, cx| view.select("general".into(), cx));
                }
            });
        });
        let reminders =
            cx.new(|cx| Reminders::new(machine.clone(), data.clone(), open_reminder, settings, cx));
        let workspace = cx.weak_entity();
        let focused = Rc::new(move |id: &str, _: &Window, cx: &gpui::App| {
            workspace.upgrade().is_some_and(|workspace| {
                let workspace = workspace.read(cx);
                workspace.decks.active_session() == Some(id)
                    && workspace.cards.conversation_focus.as_deref() == Some(id)
            })
        });
        let workspace = cx.weak_entity();
        let open = Rc::new(
            move |id: &str, cwd: &str, window: &mut Window, cx: &mut gpui::App| {
                let _=workspace.update(cx,|workspace,cx|{
            if workspace.sessions.rows().any(|row|row.id==id){workspace.open_id(id,window,cx);}
            else {workspace.cards.actions.update(cx,|actions,cx|actions.show(ActionNotice{key:format!("open-session-{id}"),title:"Couldn’t open session".into(),name:id.into(),reason:"The conversation is not in the machine’s current session list.".into(),path:Some(cwd.into()),action:None},cx));}
        });
            },
        );
        let approvals = cx.new(|cx| Approvals::new(data.clone(), focused, open, cx));
        let updates = machine
            .as_ref()
            .zip(data.as_ref())
            .map(|(machine, data)| Updates::shared(machine.clone(), data.clone(), cx));
        let mut observers = vec![
            cx.observe(&actions, |_, _, cx| cx.notify()),
            cx.observe(&reminders, |_, _, cx| cx.notify()),
            cx.observe(&approvals, |_, _, cx| cx.notify()),
        ];
        observers.push(cx.subscribe(&reminders, |workspace, _, event, cx| {
            let ReminderEvent::Changed(rows) = event;
            if workspace.sessions.apply_reminders(rows.clone()) {
                workspace.refresh_rail(cx);
                cx.notify();
            }
        }));
        let updated = updates
            .as_ref()
            .map(|updates| cx.observe(updates, |_, _, cx| cx.notify()));
        if let Some(data) = &data {
            let mut shown = None;
            observers.push(cx.observe(data, move |workspace, data, cx| {
                let data = data.read(cx);
                let error = match data.error_key {
                    Some(key @ ("notifications.projects" | "notifications.catalog")) => {
                        data.error.as_ref().map(|error| (key, error.clone()))
                    }
                    _ => None,
                };
                if shown == error {
                    return;
                }
                shown = error.clone();
                if let Some((key, reason)) = error {
                    workspace.cards.actions.update(cx, |actions, cx| {
                        actions.show(
                            ActionNotice {
                                key: format!("save-{key}"),
                                title: "Couldn’t save notifications".into(),
                                name: "Project notifications".into(),
                                reason,
                                path: None,
                                action: None,
                            },
                            cx,
                        )
                    });
                }
            }));
        }
        let data = machine
            .as_ref()
            .zip(data)
            .map(|(machine, data)| (machine.id.clone(), data))
            .into_iter()
            .collect();
        Cards {
            actions,
            reminders,
            approvals,
            conversation_focus: None,
            updates,
            startup_ready: false,
            _startup_view: None,
            data,
            _updated: updated,
            _observers: observers,
        }
    }
    pub(super) fn take_reminder_notices(
        &mut self,
        rows: Result<
            Vec<minicode_connection::minicode_protocol::automations::SessionReminder>,
            String,
        >,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if let Ok(rows) = &rows {
            self.sessions.apply_reminders(rows.clone());
        }
        self.cards
            .reminders
            .update(cx, |reminders, cx| reminders.take(rows, cx));
        Ok(())
    }
    pub(super) fn dismiss_continued_reminder(
        &mut self,
        row_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let session_id = crate::scope::unscoped(row_id).1;
        self.cards.reminders.update(cx, |reminders, cx| {
            reminders.dismiss_due(&session_id, window.window_handle(), cx)
        });
    }
    fn open_notice_reminder(
        &mut self,
        reminder: minicode_connection::minicode_protocol::automations::SessionReminder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let row = self
            .sessions
            .rows()
            .find(|row| row.id == reminder.session_id)
            .cloned();
        if let Some(row) = row {
            self.open(&row, window, cx);
            self.cards.reminders.update(cx, |reminders, cx| {
                reminders.clear(reminder, window.window_handle(), cx)
            });
        } else {
            let target = reminder.clone();
            let workspace = cx.weak_entity();
            self.cards.actions.update(cx, |actions, cx| {
                actions.show(
                    ActionNotice {
                        key: format!("open-reminder-{}", reminder.session_id),
                        title: "Couldn’t open reminder".into(),
                        name: reminder.title,
                        reason: "The conversation is not in the machine’s current session list."
                            .into(),
                        path: Some(reminder.cwd),
                        action: Some(Action {
                            label: "Retry".into(),
                            run: Rc::new(move |window, cx| {
                                let _ = workspace.update(cx, |workspace, cx| {
                                    workspace.open_notice_reminder(target.clone(), window, cx)
                                });
                            }),
                        }),
                    },
                    cx,
                )
            });
        }
    }
    pub(super) fn show_file_action_failure(
        &mut self,
        failure: crate::files::file_actions::FileActionFailure,
        cx: &mut Context<Self>,
    ) {
        let action = failure.offers_copy_path.then(|| {
            let path = failure.path.clone();
            let key = failure.key.clone();
            let actions = self.cards.actions.downgrade();
            Action {
                label: "Copy path".into(),
                run: Rc::new(move |_, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(path.clone()));
                    let _ = actions.update(cx, |actions, cx| actions.dismiss(&key, cx));
                }),
            }
        });
        self.cards.actions.update(cx, |actions, cx| {
            actions.show(
                ActionNotice {
                    key: failure.key,
                    title: failure.title,
                    name: failure.name,
                    reason: failure.reason,
                    path: Some(failure.path),
                    action,
                },
                cx,
            )
        });
    }
    fn notice_lineage(
        &self,
        row: &minicode_connection::minicode_protocol::sessions::HostSessionSummary,
    ) -> (String, String) {
        let mut chain = vec![row];
        let mut root = row.id.clone();
        for _ in 0..3 {
            let Some(parent) = chain
                .last()
                .and_then(|row| row.parent_session_id.as_deref())
            else {
                break;
            };
            if chain.iter().any(|row| row.id == parent) {
                break;
            }
            root = parent.to_owned();
            let Some(parent) = self.sessions.rows().find(|row| row.id == parent) else {
                break;
            };
            chain.push(parent);
        }
        let title = chain
            .iter()
            .rev()
            .map(|row| {
                minicode_app_client::rules::labels::session_display_title(&row.title, &row.harness)
            })
            .collect::<Vec<_>>()
            .join(" › ");
        (title, root)
    }
    pub(super) fn sync_notice_cards(&mut self, cx: &mut Context<Self>) {
        let mut targets = Vec::new();
        let mut async_asks = Vec::new();
        for row in self.sessions.rows().filter(|row| !row.archived) {
            if !row.needs_input && row.open_ask.is_none() {
                continue;
            }
            let (env, raw) = unscoped(&row.id);
            let Some(machine) = self.machine_of(env.as_deref()) else {
                continue;
            };
            let (title, root) = self.notice_lineage(row);
            if row.needs_input {
                targets.push(Target {
                    id: row.id.clone(),
                    raw,
                    machine,
                    cwd: row.cwd.clone(),
                    title: title.clone(),
                    open_id: root,
                    harness: row.harness,
                });
            }
            if let Some(ask) = &row.open_ask {
                async_asks.push(AsyncAsk {
                    id: row.id.clone(),
                    cwd: row.cwd.clone(),
                    title,
                    open_id: row.id.clone(),
                    harness: row.harness,
                    kind: ask.kind,
                    ask_title: ask.title.clone(),
                });
            }
        }
        self.cards.approvals.update(cx, |approvals, cx| {
            approvals.sync(targets, cx);
            approvals.sync_async_asks(async_asks, cx);
        });
        let machine = self
            .tree_root(cx)
            .and_then(|cwd| crate::scope::host_path(&cwd).0)
            .and_then(|env| self.machine_of(Some(&env)))
            .or_else(|| self.machine.clone());
        if let Some(machine) = machine {
            let current = self
                .cards
                .updates
                .as_ref()
                .map(|updates| updates.entity_id());
            let data = if let Some(data) = self.cards.data.get(&machine.id) {
                data.clone()
            } else {
                let data = Data::shared(machine.clone(), cx);
                self.cards.data.insert(machine.id.clone(), data.clone());
                data
            };
            let updates = Updates::shared(machine, data, cx);
            if self.cards.startup_ready {
                updates.update(cx, |updates, cx| updates.mark_startup_ready(cx));
            }
            if current != Some(updates.entity_id()) {
                self.cards._updated = Some(cx.observe(&updates, |_, _, cx| cx.notify()));
                self.cards.updates = Some(updates);
            }
        }
    }
    pub(super) fn sync_startup_updates(&mut self, cx: &mut Context<Self>) {
        if self.cards.startup_ready {
            return;
        }
        if let Some(view) = self.open.clone() {
            if !view.read(cx).is_loading() {
                self.release_startup_updates(cx);
                return;
            }
            let id = view.entity_id();
            if self
                .cards
                ._startup_view
                .as_ref()
                .is_none_or(|(seen, _)| *seen != id)
            {
                let sub = cx.observe(&view, |workspace, view, cx| {
                    if !view.read(cx).is_loading() {
                        workspace.release_startup_updates(cx);
                    }
                });
                self.cards._startup_view = Some((id, sub));
            }
            return;
        }
        self.cards._startup_view = None;
        if self.restore == super::Restore::Applied {
            self.release_startup_updates(cx);
        }
    }
    fn release_startup_updates(&mut self, cx: &mut Context<Self>) {
        if self.cards.startup_ready {
            return;
        }
        self.cards.startup_ready = true;
        self.cards._startup_view = None;
        let updates = self.cards.updates.clone();
        cx.defer(move |cx| {
            if let Some(updates) = updates {
                updates.update(cx, |updates, cx| updates.mark_startup_ready(cx));
            }
        });
    }
    pub(super) fn any_notice_card_visible(&self, cx: &gpui::App) -> bool {
        self.cards.actions.read(cx).visible()
            || self.cards.reminders.read(cx).visible(cx)
            || self
                .cards
                .updates
                .as_ref()
                .is_some_and(|updates| updates.read(cx).visible())
            || self.cards.approvals.read(cx).visible(cx)
            || !self.storage_notices(cx).is_empty()
    }

    pub(super) fn notices_before_connection(&self, cx: &gpui::App) -> Vec<AnyElement> {
        let mut elements = Vec::new();
        if self.cards.actions.read(cx).visible() {
            elements.push(self.cards.actions.clone().into_any_element());
        }
        if self.cards.reminders.read(cx).visible(cx) {
            elements.push(self.cards.reminders.clone().into_any_element());
        }
        elements
    }
    pub(super) fn notices_after_connection(&self, cx: &gpui::App) -> Vec<AnyElement> {
        let mut elements = Vec::new();
        if let Some(updates) = &self.cards.updates
            && updates.read(cx).visible()
        {
            elements.push(updates.clone().into_any_element());
        }
        if self.cards.approvals.read(cx).visible(cx) {
            elements.push(self.cards.approvals.clone().into_any_element());
        }
        elements
    }
    pub(crate) fn remind_sessions(
        &mut self,
        ids: &[String],
        due_at: i64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut by_machine: Vec<(Option<String>, Vec<String>)> = Vec::new();
        for (env, raw) in ids.iter().map(String::as_str).map(unscoped) {
            match by_machine.iter_mut().find(|(seen, _)| *seen == env) {
                Some((_, raws)) => raws.push(raw),
                None => by_machine.push((env, vec![raw])),
            }
        }
        for (env, raws) in by_machine {
            let Some(machine) = self.machine_of(env.as_deref()) else {
                continue;
            };
            self.cards.reminders.update(cx, |reminders, cx| {
                reminders.schedule_on(machine, raws, due_at, window.window_handle(), cx)
            });
        }
    }
    pub(super) fn reminder_session_entries(
        &self,
        ids: &[String],
        cx: &Context<Self>,
    ) -> Vec<minicode_ui::menu::MenuEntry> {
        use minicode_ui::menu::MenuItem;
        let ids = ids.to_vec();
        let mut entries = Vec::new();
        let reminders = self.cards.reminders.read(cx);
        let current: Vec<_> = reminders
            .listed()
            .iter()
            .filter(|reminder| local_ids(&ids).any(|id| id == reminder.session_id))
            .cloned()
            .collect();
        if !current.is_empty() {
            let times: std::collections::BTreeSet<_> =
                current.iter().map(|reminder| reminder.due_at).collect();
            let clock = crate::listing::Clock::system();
            let description = if times.len() == 1 {
                minicode_app_client::rules::time::format_day_time(
                    *times.first().expect("a selected reminder"),
                    crate::notice::cards::now(),
                    crate::settings::accounts::usage_clock(cx),
                    &clock.tz,
                    clock.text.as_ref(),
                )
            } else {
                "Multiple reminder times".into()
            };
            let targets = ids.clone();
            let workspace = cx.weak_entity();
            entries.push(
                MenuItem::new("Cancel reminder", move |window, cx| {
                    let _ = workspace.update(cx, |workspace, cx| {
                        workspace.close_session_menu(cx);
                        workspace.cards.reminders.update(cx, |reminders, cx| {
                            reminders.cancel(
                                local_ids(&targets).collect(),
                                window.window_handle(),
                                cx,
                            )
                        });
                    });
                })
                .icon(minicode_ui::HugeIcon::BellOff)
                .hint(description)
                .into(),
            );
        }
        let mut presets = Vec::new();
        let clock = crate::listing::Clock::system();
        for preset in minicode_app_client::rules::reminders::reminder_presets(
            crate::notice::cards::now(),
            crate::settings::accounts::usage_clock(cx),
            &clock.tz,
            clock.text.as_ref(),
        ) {
            let targets = ids.clone();
            let id = preset.id;
            let workspace = cx.weak_entity();
            presets.push(
                MenuItem::new(preset.label, move |window, cx| {
                    let _ = workspace.update(cx, |workspace, cx| {
                        if let Some(due) = minicode_app_client::rules::reminders::reminder_time(
                            id,
                            crate::notice::cards::now(),
                            &jiff::tz::TimeZone::system(),
                        ) {
                            workspace.remind_sessions(&targets, due, window, cx);
                        }
                        workspace.close_session_menu(cx);
                    });
                })
                .disabled(preset.due_at.is_none()),
            );
        }
        entries.push(
            MenuItem::submenu("Remind me", presets)
                .icon(minicode_ui::HugeIcon::Clock)
                .into(),
        );
        entries
    }
}

fn local_ids(ids: &[String]) -> impl Iterator<Item = String> + '_ {
    ids.iter().filter_map(|id| match unscoped(id) {
        (None, raw) => Some(raw),
        (Some(_), _) => None,
    })
}
