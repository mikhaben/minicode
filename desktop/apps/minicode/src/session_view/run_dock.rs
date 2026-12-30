use gpui::{AnyElement, Context, Entity, IntoElement, Window, div, prelude::*};
use minicode_app_client::rules::automation_status::is_run_session;
use minicode_app_client::rules::models::is_effort_setting_id;
use minicode_app_client::rules::subagents::agent_runtime_label;
use minicode_connection::minicode_protocol::sessions::SessionStatus;
use minicode_connection::model_catalogs::ModelCatalogs;
use minicode_theme::Theme;

use super::{Reading, SessionView};
use crate::composer::Composer;
use crate::subagent_tab::{FINISHED, OnStop, runtime_dock};

impl SessionView {
    pub(crate) fn shown_composer(&self) -> Option<&Entity<Composer>> {
        (!self.is_run_session() && self.reading != Reading::Gone).then_some(&self.composer)
    }

    pub(super) fn is_run_session(&self) -> bool {
        self.live
            .value()
            .is_some_and(|host| is_run_session(&host.attributes))
    }

    pub(super) fn composer_or_run_dock(
        &mut self,
        theme: &Theme,
        queue: Option<impl IntoElement>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(host) = self
            .live
            .value()
            .filter(|host| is_run_session(&host.attributes))
        else {
            let composer = self.composer_motion.wrap(self.composer.clone());
            return queue
                .map(IntoElement::into_any_element)
                .into_iter()
                .chain([composer.into_any_element()])
                .collect();
        };
        let running = (host.status == SessionStatus::Running).then(|| host.run_id.clone());
        let effort = host
            .session
            .model_settings
            .iter()
            .find(|(id, _)| is_effort_setting_id(id))
            .map(|(_, value)| value.as_str());
        let catalogs = ModelCatalogs::shared(cx);
        let label = agent_runtime_label(
            &host.session.harness,
            Some(host.session.model.as_str()),
            effort,
            catalogs
                .read(cx)
                .state(&self.machine.id, Some(&host.project_id))
                .and_then(|state| state.catalog.models.get(&host.session.harness))
                .map_or(&[][..], Vec::as_slice),
        );
        let this = cx.weak_entity();
        let stop = running.clone().map(|run_id| {
            let on_stop: OnStop = Box::new(move |_, cx| {
                let run_id = run_id.clone();
                let _gone = this.update(cx, |view, cx| view.cancel_delivery_run(run_id, cx));
            });
            (true, on_stop)
        });
        let finished = running.is_none().then(|| FINISHED.to_owned());
        let _ = self.composer.read(cx);
        let jobs = self.composer.update(cx, |composer, cx| {
            composer.render_jobs_entry(false, theme, window, cx)
        });
        [
            runtime_dock(theme, &host.session.harness, &label, stop, finished, false)
                .into_any_element(),
        ]
        .into_iter()
        .chain(jobs.map(|jobs| div().flex().justify_end().child(jobs).into_any_element()))
        .collect()
    }
}
