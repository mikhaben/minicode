use std::collections::HashSet;

use gpui::{AnyElement, AnyView, Context, Focusable, IntoElement, Window};
use minicode_app_client::rules::agent_tree::{AgentTreeRow, descendants_of, lineage};
use minicode_connection::minicode_protocol::sessions::HostSessionSummary;

use super::Workspace;
use crate::scope::unscoped;
use crate::session_view::AgentListing;
use crate::sessions::Project;

pub fn agent_listing<'a>(
    env: &Option<String>,
    own: &str,
    rows: impl Iterator<Item = &'a HostSessionSummary>,
    projects: &[Project],
) -> AgentListing {
    let raw = |id: &str| unscoped(id).1;
    let rows: Vec<&HostSessionSummary> = rows.filter(|row| unscoped(&row.id).0 == *env).collect();
    let asking: HashSet<String> = rows
        .iter()
        .filter(|row| row.open_ask.is_some() && !row.archived)
        .map(|row| raw(&row.id))
        .collect();
    let rows: Vec<AgentTreeRow> = rows
        .into_iter()
        .map(|row| AgentTreeRow {
            parent_session_id: row.parent_session_id.as_deref().map(raw),
            project_id: Some(raw(&row.project_id)),
            ..AgentTreeRow::of_summary(raw(&row.id), row)
        })
        .collect();
    let paths = projects
        .iter()
        .filter(|project| project.env == *env)
        .map(|project| (raw(&project.id), project.cwd.clone()))
        .collect();
    let descendants = descendants_of(&rows, own);
    AgentListing {
        lineage: lineage(&rows, own),
        asking: descendants
            .iter()
            .map(|row| &row.id)
            .filter(|id| asking.contains(*id))
            .cloned()
            .collect(),
        job_descendants: descendants.into_iter().cloned().collect(),
        paths,
    }
}

impl Workspace {
    pub(super) fn overview_panel(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.sync_overview(cx);
        let slot = self.overview.read(cx).slot(window)?;
        Some(
            AnyView::from(self.overview.clone())
                .cached(slot)
                .into_any_element(),
        )
    }

    pub(super) fn sync_overview(&self, cx: &mut Context<Self>) {
        let view = self.open.clone();
        if let Some(view) = &view {
            let (env, own) = unscoped(view.read(cx).row_id());
            let listing = self.agent_memo.borrow_mut().new_listing(
                &self.sessions,
                view.entity_id(),
                &env,
                &own,
            );
            if let Some(listing) = listing {
                view.update(cx, |view, cx| view.set_agent_listing(listing, cx));
            }
        }
        let draft = self.new_session_draft().cloned();
        let tab = self
            .decks
            .active()
            .map(|tab| (tab.id.as_str(), tab.overview_open));
        self.overview
            .update(cx, |overview, cx| overview.show(view, draft, tab, cx));
    }

    pub(super) fn history_panel(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let view = self.decks.active_session().and(self.open.as_ref())?;
        let shown = self.history.read(cx).shows(view)
            && view.read(cx).history_open()
            && !self.overview.read(cx).is_open();
        let slot = self.history.read(cx).slot(window);
        shown.then(|| {
            minicode_ui::orb::layer("turn-history-orbs", self.history.clone().cached(slot))
                .into_any_element()
        })
    }

    pub(super) fn turn_history_changed(
        &mut self,
        open: bool,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if open && let Some(view) = self.open.clone() {
            self.history
                .update(cx, |history, cx| history.show(&view, cx));
            self.overview.update(cx, |overview, cx| overview.close(cx));
            if focus {
                window.focus(&self.history.focus_handle(cx), cx);
            }
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn row(id: &str, parent: Option<&str>) -> HostSessionSummary {
        serde_json::from_value(json!({
            "id": id, "projectId": "[\"m\",\"p\"]", "revision": 1, "status": "idle",
            "createdAt": 0, "updatedAt": 0, "title": id, "harness": "claude",
            "cwd": "remote://m/work/p", "model": "", "runtimeMode": "supervised",
            "parentSessionId": parent
        }))
        .expect("a session summary")
    }

    #[test]
    fn only_a_sessions_own_agents_with_an_open_async_question_are_listed_as_asking() {
        let asks = |mut row: HostSessionSummary| {
            row.open_ask = serde_json::from_value(json!({"kind": "question", "title": "Keep it?"}))
                .expect("an open question");
            row
        };
        let mut put_away = asks(row("[\"m\",\"put-away\"]", Some("[\"m\",\"root\"]")));
        put_away.archived = true;
        let rows = [
            asks(row("[\"m\",\"root\"]", None)),
            row("[\"m\",\"middle\"]", Some("[\"m\",\"root\"]")),
            asks(row("[\"m\",\"nested\"]", Some("[\"m\",\"middle\"]"))),
            asks(row("[\"m\",\"stranger\"]", None)),
            asks(row("nested", Some("root"))),
            put_away,
        ];
        let asking = |own| agent_listing(&Some("m".to_owned()), own, rows.iter(), &[]).asking;
        assert_eq!(asking("root"), ["nested"]);
        assert_eq!(asking("middle"), ["nested"]);
        assert!(asking("nested").is_empty());
    }

    #[test]
    fn a_remote_sessions_lineage_reaches_its_parent_by_the_daemons_own_ids() {
        let rows = [
            row("[\"m\",\"root\"]", None),
            row("[\"m\",\"child\"]", Some("[\"m\",\"root\"]")),
            row("child", None),
        ];
        let env = Some("m".to_owned());
        let listing = agent_listing(&env, "child", rows.iter(), &[]);
        let ids: Vec<(&str, Option<&str>, Option<&str>)> = listing
            .lineage
            .iter()
            .map(|row| {
                (
                    row.id.as_str(),
                    row.parent_session_id.as_deref(),
                    row.project_id.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            ids,
            [
                ("child", Some("root"), Some("p")),
                ("root", None, Some("p"))
            ]
        );
    }
}
