use std::rc::Rc;

use gpui::EntityId;
use minicode_app_client::rules::agent_tree::RowStatusTree;
use minicode_connection::minicode_protocol::sessions::HostSessionSummary;

use crate::session_view::AgentListing;
use crate::sessions::{Generation, SessionList};

#[derive(Default)]
pub(super) struct AgentMemo {
    generation: Option<Generation>,
    statuses: Option<Rc<RowStatusTree>>,
    listed_to: Option<EntityId>,
}

impl AgentMemo {
    fn sync(&mut self, list: &SessionList) {
        gpui::frame_stats::count("agent memo syncs");
        if self.generation != Some(list.generation()) {
            gpui::frame_stats::count("agent memo rebuilds");
            self.generation = Some(list.generation());
            self.statuses = None;
            self.listed_to = None;
        }
    }

    pub(super) fn statuses(&mut self, list: &SessionList) -> Rc<RowStatusTree> {
        gpui::frame_stats::count("agent memo status requests");
        self.sync(list);
        self.statuses
            .get_or_insert_with(|| {
                let rows: Vec<&HostSessionSummary> = list.rows().collect();
                let activity = list.active_sessions(&crate::scope::MachineScope::All);
                Rc::new(RowStatusTree::new(&rows, &activity, list.operator_extras()))
            })
            .clone()
    }

    pub(super) fn new_listing(
        &mut self,
        list: &SessionList,
        view: EntityId,
        env: &Option<String>,
        own: &str,
    ) -> Option<AgentListing> {
        gpui::frame_stats::count("agent memo listing requests");
        self.sync(list);
        if self.listed_to == Some(view) {
            return None;
        }
        self.listed_to = Some(view);
        Some(super::overview_panel::agent_listing(
            env,
            own,
            list.rows(),
            list.projects(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::ProjectRef;
    use minicode_app_client::rules::agent_tree::AgentTreeRow;
    use minicode_connection::minicode_protocol::sessions::SessionsListEvent;
    use serde_json::json;

    fn row(id: &str, project: &str, status: &str, parent: Option<&str>) -> HostSessionSummary {
        let mut row = json!({"id": id, "projectId": project, "revision": 1, "status": status,
            "createdAt": 1, "updatedAt": 2, "title": id, "harness": "claude",
            "cwd": format!("/work/{project}"), "model": "claude:opus", "runtimeMode": "supervised"});
        if let Some(parent) = parent {
            row["parentSessionId"] = json!(parent);
        }
        serde_json::from_value(row).expect("a summary")
    }

    fn project(id: &str, cwd: &str) -> ProjectRef {
        ProjectRef {
            id: id.into(),
            cwd: cwd.into(),
            listed: true,
            look: Default::default(),
        }
    }

    fn upsert(list: &mut SessionList, row: HostSessionSummary) {
        let project = row.project_id.clone();
        list.apply_event(
            &project,
            SessionsListEvent::Upsert {
                session: Box::new(row),
            },
        )
        .expect("an upsert");
    }

    fn assert_fresh(memo: &mut AgentMemo, list: &SessionList, step: &str) {
        let rows: Vec<&HostSessionSummary> = list.rows().collect();
        let activity = list.active_sessions(&crate::scope::MachineScope::All);
        let fresh = RowStatusTree::new(&rows, &activity, list.operator_extras());
        let kept = memo.statuses(list);
        for row in &rows {
            assert_eq!(
                kept.row_status(row),
                fresh.row_status(row),
                "{step}: the memo's status of {} is stale",
                row.id
            );
        }
        assert_eq!(
            memo.new_listing(list, EntityId::from(1), &None, "op"),
            Some(super::super::overview_panel::agent_listing(
                &None,
                "op",
                list.rows(),
                list.projects()
            )),
            "{step}: the open session was not handed the changed agent listing"
        );
    }

    #[test]
    fn the_memo_matches_a_fresh_build_after_every_kind_of_list_change() {
        let mut list = SessionList::new(vec![project("p", "/work/p"), project("q", "/work/q")]);
        let mut memo = AgentMemo::default();
        upsert(&mut list, row("op", "p", "idle", None));
        upsert(&mut list, row("child", "p", "idle", Some("op")));
        upsert(&mut list, row("other", "q", "idle", None));
        assert_fresh(&mut memo, &list, "listed");

        upsert(&mut list, row("child", "p", "running", Some("op")));
        assert_fresh(&mut memo, &list, "live status transition");

        let mut asking = row("child", "p", "running", Some("op"));
        asking.open_ask = serde_json::from_value(json!({"kind": "question", "title": "Keep it?"}))
            .expect("an open question");
        upsert(&mut list, asking);
        assert_fresh(&mut memo, &list, "an async question beside running work");

        let mut limited = row("op", "p", "idle", None);
        limited.latest_turn = serde_json::from_value(json!({"runId": "r", "state": "settled",
            "quota": {"reason": "usageLimit", "resetsAt": 5_000}}))
        .expect("a limited turn");
        upsert(&mut list, limited);
        assert_fresh(
            &mut memo,
            &list,
            "a limited parent beside its working agent",
        );

        let active = serde_json::from_value(json!([{"id": "other", "revision": 2,
            "row": {"projectId": "q", "title": "other", "status": "running", "needsInput": true,
                "createdAt": 1}}]))
        .expect("machine activity");
        list.set_activity([(None, active)].into());
        assert_fresh(&mut memo, &list, "active override");

        let child = list
            .rows()
            .find(|row| row.id == "child")
            .cloned()
            .expect("child");
        let watched = vec![AgentTreeRow::of_summary("child".into(), &child)];
        list.set_operator_extras([("op".to_owned(), watched)].into());
        assert_fresh(&mut memo, &list, "operator lineage");

        list.set_projects(
            None,
            vec![project("p", "/moved/p"), project("q", "/work/q")],
        );
        assert_fresh(&mut memo, &list, "project move");

        list.apply_event(
            "p",
            SessionsListEvent::Remove {
                session_id: "child".into(),
            },
        )
        .expect("a removal");
        assert_fresh(&mut memo, &list, "removal");

        list.set_activity(Default::default());
        list.set_operator_extras(Default::default());
        assert_fresh(&mut memo, &list, "activity and lineage cleared");

        let mut replaced = SessionList::new(vec![project("p", "/work/p")]);
        upsert(&mut replaced, row("op", "p", "running", None));
        assert_fresh(&mut memo, &replaced, "a replaced list");
    }

    #[test]
    fn an_unchanged_list_rebuilds_nothing_until_another_session_opens() {
        let mut list = SessionList::new(vec![project("p", "/work/p")]);
        upsert(&mut list, row("op", "p", "running", None));
        let mut memo = AgentMemo::default();
        let first = memo.statuses(&list);
        assert!(
            memo.new_listing(&list, EntityId::from(1), &None, "op")
                .is_some()
        );
        list.set_activity(Default::default());
        list.set_operator_extras(Default::default());
        list.retain_activity(|_| true);
        assert!(
            Rc::ptr_eq(&first, &memo.statuses(&list)),
            "an unchanged list rebuilt its statuses"
        );
        assert_eq!(
            memo.new_listing(&list, EntityId::from(1), &None, "op"),
            None
        );
        assert!(
            memo.new_listing(&list, EntityId::from(2), &None, "op")
                .is_some(),
            "a newly opened session was not handed its agents"
        );
    }
}
