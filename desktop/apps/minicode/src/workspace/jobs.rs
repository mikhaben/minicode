use gpui::{AppContext, Context, Entity, Window};

use super::Workspace;
use crate::jobs::JobsView;

pub struct JobsSurface {
    view: Entity<JobsView>,
}

impl Workspace {
    pub fn open_jobs(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.settings_view = None;
        self.notes.open = false;
        self.automations = None;
        self.close_inbox(cx);
        if let Some(surface) = &self.jobs {
            surface
                .view
                .update(cx, |jobs, cx| jobs.set_device_preview_visible(true, cx));
            cx.notify();
            return;
        }
        let Some(machine) = self.machine.clone() else {
            self.problems
                .push("Jobs need this Mac's Minicode service".into());
            cx.notify();
            return;
        };
        let inset = self.page_title_inset();
        let view = cx.new(|cx| {
            let mut view = JobsView::new(machine, cx);
            view.title_inset = inset;
            view
        });
        self.jobs = Some(JobsSurface { view });
        cx.notify();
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
