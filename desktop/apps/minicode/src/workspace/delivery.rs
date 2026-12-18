use super::*;
use gpui::App;
use minicode_app_client::rules::session_filters::{ActivityRow, project_working};
use minicode_app_client::rules::session_list::{
    RowIndicatorKind, SessionRowStatus, session_row_indicator,
};

impl Workspace {
    pub(super) fn project_delivery_working(
        &self,
        rows: &[HostSessionSummary],
        active: &[ActivityRow],
        sessions: &[&HostSessionSummary],
    ) -> bool {
        if !rows
            .iter()
            .any(|row| self.delivery_sending.contains(&row.id))
            && !active
                .iter()
                .any(|row| self.delivery_sending.contains(&row.id))
        {
            return project_working(rows, active, sessions);
        }
        let mut projected_rows = rows.to_vec();
        for row in &mut projected_rows {
            if self.delivery_sending.contains(&row.id) {
                row.sending = true;
            }
        }
        let mut projected_active = active.to_vec();
        for row in &mut projected_active {
            if self.delivery_sending.contains(&row.id) {
                row.at_work = true;
            }
        }
        project_working(&projected_rows, &projected_active, sessions)
    }

    pub(super) fn delivery_changed(&mut self, cx: &mut Context<Self>) {
        self.release(cx);
        self.refresh_rail(cx);
        cx.notify();
    }

    pub(super) fn present_delivery_navigation(&mut self, items: &mut [RailItem], cx: &App) {
        self.delivery_sending = self
            .views
            .iter()
            .filter_map(|(id, (view, _))| view.read(cx).is_sending().then_some(id.clone()))
            .collect();
        for row in items {
            if let Item::Session(card) = &mut row.item
                && self.delivery_sending.contains(card.id.as_str())
                && !card.needs_approval
                && card.indicator.kind != RowIndicatorKind::Working
            {
                card.indicator = session_row_indicator(SessionRowStatus::Sending, 0, false);
            }
        }
    }

    pub(super) fn delivery_tab_row<'a>(
        &self,
        row: Option<&'a HostSessionSummary>,
    ) -> Option<std::borrow::Cow<'a, HostSessionSummary>> {
        row.map(|row| {
            if self.delivery_sending.contains(&row.id) {
                std::borrow::Cow::Owned(HostSessionSummary {
                    sending: true,
                    ..row.clone()
                })
            } else {
                std::borrow::Cow::Borrowed(row)
            }
        })
    }

    pub(super) fn composer_foreground_busy(&self, cx: &App) -> bool {
        let Some(view) = &self.open else { return false };
        let view = view.read(cx);
        let summary = self.sessions.rows().find(|row| row.id == view.row_id());
        match (view.live().value(), summary) {
            (Some(host), Some(row)) if host.revision < row.revision => {
                row.status == SessionStatus::Running
            }
            (Some(host), _) => host.status == SessionStatus::Running,
            (_, Some(row)) => row.status == SessionStatus::Running,
            _ => false,
        }
    }
}
