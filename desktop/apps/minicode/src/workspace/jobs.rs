use gpui::{App, AppContext, Context, Entity, Window};
use minicode_app_client::rules::labels::session_display_title;
use minicode_ui::icon::HugeIcon;

use super::Workspace;
use crate::jobs::JobsView;
use crate::machine::Machine;
use crate::machine_services::MachineServices;
use crate::scope::unscoped;

pub struct JobsSurface {
    view: Entity<JobsView>,
}

impl Workspace {
    pub fn open_jobs(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(machine) = self.machine.clone() else {
            self.problems
                .push("Jobs need this Mac's Minicode service".into());
            cx.notify();
            return;
        };
        self.show_jobs(machine, cx);
    }

    pub(super) fn open_session_job(&mut self, session: &str, job: &str, cx: &mut Context<Self>) {
        let (env, _) = unscoped(session);
        let Some(machine) = self.machine_of(env.as_deref()) else {
            self.problems
                .push("The session's machine is unavailable.".into());
            cx.notify();
            return;
        };
        self.show_jobs(machine, cx).update(cx, |view, cx| {
            view.select_job(job.to_owned(), cx);
        });
    }

    fn show_jobs(&mut self, machine: Machine, cx: &mut Context<Self>) -> Entity<JobsView> {
        self.settings_view = None;
        self.notes.open = false;
        self.automations = None;
        self.close_inbox(cx);
        if let Some(surface) = &self.jobs
            && surface.view.read(cx).machine_id() == &machine.id
        {
            surface
                .view
                .update(cx, |jobs, cx| jobs.set_device_preview_visible(true, cx));
            cx.notify();
            return surface.view.clone();
        }
        let inset = self.page_title_inset();
        let workspace = cx.weak_entity();
        let view = cx.new(|cx| {
            let mut view = JobsView::new(machine, cx);
            view.title_inset = inset;
            view.workspace = Some(workspace);
            view
        });
        self.jobs = Some(JobsSurface { view: view.clone() });
        cx.notify();
        view
    }

    #[cfg(test)]
    pub(super) fn selected_job(&self, cx: &App) -> Option<String> {
        self.jobs.as_ref()?.view.read(cx).selected_id.clone()
    }

    pub(crate) fn jobs_machine_identity(
        &self,
        env: Option<&str>,
        cx: &App,
    ) -> (Option<String>, HugeIcon) {
        let name = match env {
            None => Some(self.local_name()),
            Some(env) => {
                let peer = cx.try_global::<MachineServices>().and_then(|services| {
                    services
                        .peers
                        .read(cx)
                        .rows
                        .iter()
                        .find(|peer| peer.environment_id == env)
                });
                let name = if let Some(peer) = peer {
                    self.identity_name(Some(env), &peer.name, true)
                } else if let Some(row) = self
                    .machine_rows
                    .iter()
                    .find(|machine| machine.environment_id == env)
                {
                    self.identity_name(Some(env), &row.name, false)
                } else {
                    self.identity_name(Some(env), "", true)
                };
                (!name.is_empty()).then_some(name)
            }
        };
        let icon = self
            .identity_icon(env)
            .as_deref()
            .map(crate::settings::machines::icons::glyph)
            .unwrap_or(if env.is_none() {
                HugeIcon::Laptop
            } else {
                HugeIcon::Server
            });
        (name, icon)
    }

    pub(crate) fn jobs_session_title(&self, id: &str) -> Option<String> {
        self.sessions
            .rows()
            .find(|row| row.id == id)
            .map(|row| session_display_title(&row.title, &row.harness).to_owned())
    }

    pub fn jobs_view(&self) -> Option<Entity<JobsView>> {
        self.jobs.as_ref().map(|surface| surface.view.clone())
    }

    pub(super) fn sync_jobs_preview_visibility(&self, cx: &mut Context<Self>) {
        if let Some(jobs) = self.jobs_view() {
            let visible = self.settings_view.is_none();
            if jobs.read(cx).device_preview_visible() != visible {
                jobs.update(cx, |jobs, cx| jobs.set_device_preview_visible(visible, cx));
            }
        }
    }

    pub fn close_jobs(&mut self) {
        self.jobs = None;
    }
}
