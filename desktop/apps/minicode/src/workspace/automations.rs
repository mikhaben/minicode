use std::rc::Rc;

use gpui::{AppContext, Context, Entity, Subscription, Window};

use super::Workspace;
use crate::automations::{AutomationAction, AutomationsEvent, AutomationsView, DraftSources};
use crate::machine::Machine;
use crate::scope::{host_path, unscoped};
use crate::source_control::problem;
use minicode_app_client::rules::automation_status::{
    automations_dot, fix_request, new_automation_request,
};
use minicode_app_client::rules::time::{clock_times_in, format_day_time};
use minicode_app_client::rules::workspace_tabs::same_project_path;
use minicode_connection::leases::{Lease, Leases};
use minicode_connection::minicode_protocol::automations::{
    Automation, AutomationIssueKind, AutomationPauseCause, AutomationUpsert,
    AutomationsDismissFailure, AutomationsDismissFailureParams, AutomationsTopic,
    AutomationsUpsert, AutomationsUpsertParams,
};
use minicode_connection::minicode_protocol::sessions::{SessionUpdateParams, SessionsUpdate};

pub struct AutomationsSurface {
    view: Entity<AutomationsView>,
    _events: Subscription,
}

impl Workspace {
    pub fn open_automations(
        &mut self,
        automation_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_view = None;
        self.notes.open = false;
        self.close_inbox(cx);
        self.close_jobs();
        if let Some(surface) = &self.automations {
            if let Some(id) = automation_id {
                let view = surface.view.downgrade();
                cx.defer(move |cx| {
                    let _gone = view.update(cx, |view, cx| view.select(&id, cx));
                });
            }
            return;
        }
        let Some(machine) = self.machine.clone() else {
            self.problems
                .push("Automations need this Mac's Minicode service".into());
            cx.notify();
            return;
        };
        let workspace = cx.weak_entity();
        let machine_for = Rc::new(move |cwd: &str, cx: &gpui::App| {
            let env = host_path(cwd).0;
            workspace.upgrade()?.read(cx).machine_of(env.as_deref())
        });
        let workspace = cx.weak_entity();
        let project_for = Rc::new(move |cwd: &str, cx: &gpui::App| {
            let workspace = workspace.upgrade()?;
            let env = host_path(cwd).0;
            workspace
                .read(cx)
                .picker_projects(env.as_deref())
                .into_iter()
                .find(|project| same_project_path(&project.path, cwd))
        });
        let sources = self.draft_sources(cx);
        let view = cx.new(|cx| {
            let mut view =
                AutomationsView::new(machine, machine_for, project_for, automation_id, cx);
            view.set_draft_sources(sources);
            view
        });
        let events = cx.subscribe_in(&view, window, |workspace, _, event, window, cx| {
            let AutomationsEvent::Action(action) = event;
            workspace.automation_action(action, window, cx);
        });
        self.automations = Some(AutomationsSurface {
            view,
            _events: events,
        });
        cx.notify();
    }

    fn draft_sources(&self, cx: &mut Context<Self>) -> DraftSources {
        let workspace = cx.weak_entity();
        let projects = Rc::new(move |cx: &gpui::App| {
            workspace
                .upgrade()
                .map(|workspace| workspace.read(cx).all_picker_projects())
                .unwrap_or_default()
        });
        let workspace = cx.weak_entity();
        let current = Rc::new(move |cx: &gpui::App| {
            workspace
                .upgrade()
                .and_then(|workspace| workspace.read(cx).new_session_project(cx))
        });
        let workspace = cx.weak_entity();
        let folders = Rc::new(move |cwd: &str, cx: &gpui::App| {
            let Some(workspace) = workspace.upgrade() else {
                return Vec::new();
            };
            workspace
                .read(cx)
                .sessions
                .projects()
                .iter()
                .filter(|project| same_project_path(&project.cwd, cwd))
                .flat_map(|project| &project.folders)
                .map(|folder| (folder.id.clone(), folder.name.clone()))
                .collect()
        });
        let workspace = cx.weak_entity();
        let chats = Rc::new(move |cwd: &str, cx: &gpui::App| {
            let Some(workspace) = workspace.upgrade() else {
                return Vec::new();
            };
            workspace
                .read(cx)
                .sessions
                .rows()
                .filter(|row| {
                    row.parent_session_id.is_none()
                        && unscoped(&row.id).0.is_none()
                        && same_project_path(&row.cwd, cwd)
                })
                .map(|row| (unscoped(&row.id).1, row.title.clone()))
                .collect()
        });
        DraftSources {
            projects,
            current,
            folders,
            chats,
        }
    }

    pub fn automations_view(&self) -> Option<Entity<AutomationsView>> {
        self.automations
            .as_ref()
            .map(|surface| surface.view.clone())
    }

    pub(super) fn leave_automations(&mut self) {
        self.automations = None;
    }

    pub(super) fn deck_shown(&self) -> bool {
        !self.notes.open
            && self.automations.is_none()
            && self.inbox.is_none()
            && self.jobs.is_none()
    }
}

pub struct AutomationFeed {
    leases: Entity<Leases<AutomationsTopic>>,
    _lease: Lease,
    _changed: Subscription,
}

pub(super) struct AutomationState {
    feed: Option<AutomationFeed>,
    pub(super) confirm: Option<super::automation_confirm::AutomationConfirm>,
}

impl AutomationState {
    pub(super) fn follow(machine: Option<&Machine>, cx: &mut Context<Workspace>) -> Self {
        let feed = machine.map(|machine| {
            let leases = Leases::<AutomationsTopic>::shared(cx);
            let lease = leases.update(cx, |leases, cx| {
                leases.acquire(
                    &machine.machines,
                    &machine.id,
                    String::new(),
                    Default::default(),
                    cx,
                )
            });
            let changed = cx.observe(&leases, |_, _, cx| cx.notify());
            AutomationFeed {
                leases,
                _lease: lease,
                _changed: changed,
            }
        });
        AutomationState {
            feed,
            confirm: None,
        }
    }
}

impl Workspace {
    pub fn automation_rows(&self, cx: &gpui::App) -> Vec<Automation> {
        let (Some(feed), Some(machine)) = (&self.automations_state.feed, &self.machine) else {
            return Vec::new();
        };
        feed.leases
            .read(cx)
            .state(&machine.id, "")
            .value()
            .cloned()
            .unwrap_or_default()
    }

    pub fn automations_dot(&self, cx: &gpui::App) -> Option<AutomationIssueKind> {
        automations_dot(&self.automation_rows(cx))
    }

    pub fn automation_action(
        &mut self,
        action: &AutomationAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            AutomationAction::Open(id) => self.open_automations(Some(id.clone()), window, cx),
            AutomationAction::OpenRun {
                session_id,
                message_id,
            } => self.open_agent_at(session_id, message_id.clone(), window, cx),
            AutomationAction::SetEnabled { id, enabled } => {
                let enabled = *enabled;
                self.save_automations(
                    std::slice::from_ref(id),
                    move |row| row.enabled = enabled,
                    cx,
                )
            }
            AutomationAction::Fix(ids) => self.fix_automations(ids, window, cx),
            AutomationAction::AskNew => {
                let project = self.new_session_project(cx);
                let name = project.as_deref().map(crate::automations::project_label);
                let text = new_automation_request(name.as_deref());
                self.new_session(project, window, cx);
                self.seed_draft(&text, window, cx);
            }
            AutomationAction::Dismiss { id, run_id } => self.dismiss_failure(id, run_id, cx),
            AutomationAction::UnarchiveAndResume { session_id } => {
                self.unarchive_and_resume(session_id, cx)
            }
        }
    }

    fn fix_automations(&mut self, ids: &[String], window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.automation_rows(cx);
        let chosen: Vec<&Automation> = ids
            .iter()
            .filter_map(|id| rows.iter().find(|row| row.definition.id == *id))
            .collect();
        let Some(first) = chosen.first() else {
            return;
        };
        let now = crate::automations::now_ms();
        let clock = self.clock.clone();
        let text = fix_request(
            &chosen,
            |at| {
                crate::automations::spoken_time(
                    &format_day_time(at, now, clock.format, &clock.tz, clock.text.as_ref()),
                    true,
                )
            },
            |reason| clock_times_in(reason, clock.format, clock.text.as_ref()),
        );
        let project = Some(first.definition.cwd.clone());
        self.new_session(project, window, cx);
        self.seed_draft(&text, window, cx);
    }

    fn save_automations(
        &mut self,
        ids: &[String],
        change: impl Fn(&mut AutomationUpsert),
        cx: &mut Context<Self>,
    ) {
        let Some(machine) = self.machine.clone() else {
            return;
        };
        for row in self.automation_rows(cx) {
            if !ids.contains(&row.definition.id) {
                continue;
            }
            let mut definition = row.definition;
            change(&mut definition);
            let request = machine.request::<AutomationsUpsert>(
                AutomationsUpsertParams {
                    automation: definition,
                    must_exist: true,
                    app: None,
                },
                cx,
            );
            self.report_failure(request, cx);
        }
    }

    fn dismiss_failure(&mut self, id: &str, run_id: &str, cx: &mut Context<Self>) {
        let Some(machine) = self.machine.clone() else {
            return;
        };
        let request = machine.request::<AutomationsDismissFailure>(
            AutomationsDismissFailureParams {
                id: id.to_owned(),
                run_id: run_id.to_owned(),
                app: None,
            },
            cx,
        );
        self.report_failure(request, cx);
    }

    fn unarchive_and_resume(&mut self, session_id: &str, cx: &mut Context<Self>) {
        let Some(machine) = self.machine.clone() else {
            return;
        };
        let rows = self.automation_rows(cx);
        let paused: Vec<String> = rows
            .iter()
            .filter(|row| {
                row.definition.target_session_id.as_deref() == Some(session_id)
                    && row.pause_cause == Some(AutomationPauseCause::TargetLost)
            })
            .map(|row| row.definition.id.clone())
            .collect();
        let Some(project_id) = rows
            .iter()
            .find(|row| row.definition.target_session_id.as_deref() == Some(session_id))
            .and_then(|row| {
                self.sessions
                    .projects()
                    .iter()
                    .find(|project| same_project_path(&project.cwd, &row.definition.cwd))
                    .map(|project| unscoped(&project.id).1)
            })
        else {
            self.report(format!("The project of session {session_id} is not listed"));
            cx.notify();
            return;
        };
        let request = machine.request::<SessionsUpdate>(
            SessionUpdateParams {
                archived: Some(false),
                ..super::session_menu::update(project_id, session_id.to_owned())
            },
            cx,
        );
        cx.spawn(async move |workspace, cx| {
            let restored = request.await;
            let _gone = workspace.update(cx, |workspace, cx| match restored {
                Ok(_) => workspace.save_automations(&paused, |row| row.enabled = true, cx),
                Err(error) => {
                    workspace.report(problem(error));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn report_failure<T: 'static>(
        &mut self,
        request: gpui::Task<Result<T, minicode_connection::link::CommandError>>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |workspace, cx| {
            if let Err(error) = request.await {
                let _gone = workspace.update(cx, |workspace, cx| {
                    workspace.report(problem(error));
                    cx.notify();
                });
            }
        })
        .detach();
    }
}
