use gpui::{Context, Entity, IntoElement, div, prelude::*};

use super::SessionOverview;
use crate::jobs::row::JobRow;
use crate::session_view::{SessionEvent, SessionView};

impl SessionOverview {
    pub(super) fn render_jobs(
        &self,
        view: &Entity<SessionView>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let jobs = view.read(cx).jobs();
        let held = jobs.read(cx);
        div()
            .flex()
            .flex_col()
            .children(held.rows().iter().map(|row| {
                let (source, id) = (row.source.clone(), row.job.id.clone());
                let (machine, stop_id) = (row.machine.clone(), row.job.id.clone());
                let owner = jobs.downgrade();
                JobRow {
                    job: &row.job,
                    actions: held.actions(&row.machine),
                    offline: row.offline,
                    selected: false,
                    key: &row.key,
                    agent: row.agent.as_deref(),
                }
                .render(
                    cx,
                    cx.listener(move |overview, _, _, cx| {
                        overview.emit(SessionEvent::SelectJob(source.clone(), id.clone()), cx)
                    }),
                    move |_, _, cx| {
                        let _gone = owner.update(cx, |jobs, cx| jobs.stop(&machine, &stop_id, cx));
                    },
                )
            }))
    }
}
