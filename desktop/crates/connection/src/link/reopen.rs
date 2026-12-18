use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use minicode_client::Step;
use minicode_protocol::Topic;
use minicode_protocol::sessions::{
    HostSessionSummary, KnownSession, SessionsListEvent, SessionsListParams, SessionsListResume,
    SessionsListSnapshot, SessionsListTopic,
};

pub trait Reopen<T: Topic>: Send + 'static {
    fn params(&mut self, serving_env: Option<&str>, serving_build: Option<&str>) -> T::Params;
    fn delivered(&mut self, step: &Step<T>);
}

#[derive(Clone, Default)]
pub struct HeldSessions(Arc<Mutex<Held>>);

#[derive(Default)]
struct Held {
    rows: Option<BTreeMap<String, u64>>,
    environment_id: Option<String>,
    build: Option<String>,
    serving_env: Option<String>,
    serving_build: Option<String>,
    follow: u64,
    unapplied: u64,
}

fn revisions(rows: &[HostSessionSummary]) -> BTreeMap<String, u64> {
    rows.iter()
        .map(|row| (row.id.clone(), row.revision))
        .collect()
}

impl Held {
    fn clear_held(&mut self) {
        self.rows = None;
        self.environment_id = None;
        self.build = None;
    }

    fn snapshot(&mut self, data: &SessionsListSnapshot) {
        match data {
            SessionsListSnapshot::List(rows) => self.rows = Some(revisions(rows)),
            SessionsListSnapshot::Resume(SessionsListResume::Unchanged) => {}
            SessionsListSnapshot::Resume(SessionsListResume::Changed { sessions, removed }) => {
                let rows = self.rows.get_or_insert_default();
                for id in removed {
                    rows.remove(id);
                }
                rows.extend(revisions(sessions));
            }
            SessionsListSnapshot::Resume(SessionsListResume::Unknown) => {
                self.clear_held();
                return;
            }
        }
        self.environment_id = self.serving_env.clone();
        self.build = self.serving_build.clone();
    }

    fn event(&mut self, data: &SessionsListEvent) {
        match (data, self.rows.as_mut()) {
            (SessionsListEvent::Upsert { session }, Some(rows)) => {
                rows.insert(session.id.clone(), session.revision);
            }
            (SessionsListEvent::Remove { session_id }, Some(rows)) => {
                rows.remove(session_id);
            }
            (SessionsListEvent::Unknown, _) => self.clear_held(),
            _ => {}
        }
    }
}

impl HeldSessions {
    pub fn seeded(
        environment_id: Option<String>,
        build: Option<String>,
        rows: impl IntoIterator<Item = (String, u64)>,
    ) -> HeldSessions {
        HeldSessions(Arc::new(Mutex::new(Held {
            rows: Some(rows.into_iter().collect()),
            environment_id,
            build,
            ..Held::default()
        })))
    }

    pub fn build(&self) -> Option<String> {
        let held = self.held();
        if held.unapplied == 0 {
            held.build.clone()
        } else {
            None
        }
    }

    pub fn rows(&self) -> Option<BTreeMap<String, u64>> {
        self.held().rows.clone()
    }

    pub fn applied(&self) {
        let mut held = self.held();
        held.unapplied = held.unapplied.saturating_sub(1);
    }

    pub fn reopening(&self, params: SessionsListParams) -> ListReopen {
        let mut held = self.held();
        if held.unapplied > 0 {
            held.clear_held();
        }
        held.unapplied = 0;
        held.follow += 1;
        ListReopen {
            params,
            held: self.clone(),
            follow: held.follow,
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct ListReopen {
    params: SessionsListParams,
    held: HeldSessions,
    follow: u64,
}

impl Reopen<SessionsListTopic> for ListReopen {
    fn params(
        &mut self,
        serving_env: Option<&str>,
        serving_build: Option<&str>,
    ) -> SessionsListParams {
        let mut held = self.held.held();
        if held.follow != self.follow {
            return self.params.clone();
        }
        if serving_env.is_none() || held.environment_id.as_deref() != serving_env {
            held.clear_held();
        }
        let known = match (
            &held.rows,
            held.environment_id.as_deref(),
            serving_env,
            held.build.as_deref(),
            serving_build,
        ) {
            (Some(rows), Some(from_env), Some(to_env), Some(from_build), Some(to_build))
                if from_env == to_env && from_build == to_build =>
            {
                Some(
                    rows.iter()
                        .map(|(id, revision)| KnownSession {
                            id: id.clone(),
                            revision: *revision,
                        })
                        .collect(),
                )
            }
            _ => None,
        };
        held.serving_env = serving_env.map(str::to_owned);
        held.serving_build = serving_build.map(str::to_owned);
        SessionsListParams {
            known,
            ..self.params.clone()
        }
    }

    fn delivered(&mut self, step: &Step<SessionsListTopic>) {
        let mut held = self.held.held();
        if held.follow != self.follow {
            return;
        }
        match step {
            Step::Snapshot { data, .. } => {
                held.unapplied += 1;
                held.snapshot(data);
            }
            Step::Event { data, .. } => {
                held.unapplied += 1;
                held.event(data);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod follows {
    use super::super::environment::connected_build;
    use super::*;
    use minicode_protocol::remote::Machine;
    use serde_json::json;

    const ENV_A: &str = "env-a";
    const ENV_B: &str = "env-b";

    fn row(id: &str, revision: u64) -> HostSessionSummary {
        serde_json::from_value(json!({
            "id": id, "projectId": "p1", "revision": revision, "status": "idle",
            "createdAt": 1, "updatedAt": 1, "title": id, "harness": "claude",
            "cwd": "/tmp/p", "model": "claude:sonnet", "runtimeMode": "full-access"
        }))
        .expect("a summary")
    }

    fn base() -> SessionsListParams {
        SessionsListParams {
            project_id: "p1".into(),
            ..Default::default()
        }
    }

    fn known(params: &SessionsListParams) -> Option<Vec<(&str, u64)>> {
        params.known.as_ref().map(|known| {
            known
                .iter()
                .map(|held| (held.id.as_str(), held.revision))
                .collect()
        })
    }

    fn snapshot(rows: Vec<HostSessionSummary>) -> Step<SessionsListTopic> {
        Step::Snapshot {
            data: SessionsListSnapshot::List(rows),
            cursor: "c".into(),
        }
    }

    fn event(data: SessionsListEvent) -> Step<SessionsListTopic> {
        Step::Event {
            data,
            cursor: "c".into(),
        }
    }

    #[test]
    fn each_open_names_the_rows_held_at_that_open_not_the_first_opens() {
        let mut reopen = HeldSessions::default().reopening(base());
        assert_eq!(known(&reopen.params(Some(ENV_A), Some("b1"))), None);
        reopen.delivered(&snapshot(vec![row("a", 1), row("b", 1)]));
        reopen.delivered(&event(SessionsListEvent::Upsert {
            session: Box::new(row("live", 1)),
        }));
        reopen.delivered(&event(SessionsListEvent::Upsert {
            session: Box::new(row("a", 2)),
        }));
        reopen.delivered(&event(SessionsListEvent::Remove {
            session_id: "b".into(),
        }));
        assert_eq!(
            known(&reopen.params(Some(ENV_A), Some("b1"))),
            Some(vec![("a", 2), ("live", 1)])
        );
        reopen.delivered(&Step::Snapshot {
            data: SessionsListSnapshot::Resume(SessionsListResume::Changed {
                sessions: vec![row("n", 1)],
                removed: vec!["live".into()],
            }),
            cursor: "d".into(),
        });
        assert_eq!(
            known(&reopen.params(Some(ENV_A), Some("b1"))),
            Some(vec![("a", 2), ("n", 1)])
        );
    }

    #[test]
    fn rows_from_another_or_an_unknown_build_reopen_without_known() {
        let held =
            HeldSessions::seeded(Some(ENV_A.into()), Some("b1".into()), [("a".to_owned(), 1)]);
        let mut reopen = held.reopening(base());
        assert_eq!(known(&reopen.params(Some(ENV_A), Some("b2"))), None);
        assert_eq!(known(&reopen.params(Some(ENV_A), None)), None);
        reopen.delivered(&snapshot(vec![row("a", 3)]));
        held.applied();
        assert_eq!(held.build(), None);
        assert_eq!(known(&reopen.params(Some(ENV_A), Some("b1"))), None);
        reopen.delivered(&snapshot(vec![row("a", 3)]));
        held.applied();
        assert_eq!(held.build().as_deref(), Some("b1"));
        assert_eq!(
            known(&reopen.params(Some(ENV_A), Some("b1"))),
            Some(vec![("a", 3)])
        );
    }

    #[test]
    fn rows_from_another_or_unattributed_environment_on_the_same_build_reopen_without_known() {
        let seeded_a =
            HeldSessions::seeded(Some(ENV_A.into()), Some("b1".into()), [("a".to_owned(), 1)]);
        let mut reopen_b = seeded_a.reopening(base());
        assert_eq!(known(&reopen_b.params(Some(ENV_B), Some("b1"))), None);
        assert_eq!(seeded_a.rows(), None);
        assert_eq!(seeded_a.build(), None);
        reopen_b.delivered(&snapshot(vec![row("b", 2)]));
        seeded_a.applied();
        assert_eq!(
            known(&reopen_b.params(Some(ENV_B), Some("b1"))),
            Some(vec![("b", 2)])
        );
        assert_eq!(known(&reopen_b.params(Some(ENV_A), Some("b1"))), None);
        assert_eq!(seeded_a.rows(), None);
        assert_eq!(seeded_a.build(), None);

        let unattributed =
            HeldSessions::seeded(None, Some("b1".into()), [("legacy".to_owned(), 1)]);
        let mut reopen_unattributed = unattributed.reopening(base());
        assert_eq!(
            known(&reopen_unattributed.params(Some(ENV_A), Some("b1"))),
            None
        );
        assert_eq!(unattributed.rows(), None);
        assert_eq!(unattributed.build(), None);
    }

    #[test]
    fn an_event_or_resume_it_cannot_read_forgets_the_rows_so_the_next_open_lists_all() {
        let mut reopen =
            HeldSessions::seeded(Some(ENV_A.into()), Some("b1".into()), [("a".to_owned(), 1)])
                .reopening(base());
        reopen.params(Some(ENV_A), Some("b1"));
        reopen.delivered(&event(SessionsListEvent::Unknown));
        assert_eq!(known(&reopen.params(Some(ENV_A), Some("b1"))), None);
    }

    #[test]
    fn a_new_follow_names_only_rows_whose_every_delivered_step_was_applied() {
        let held = HeldSessions::default();
        let mut first = held.reopening(base());
        first.params(Some(ENV_A), Some("b1"));
        first.delivered(&snapshot(vec![row("a", 1)]));
        held.applied();
        first.delivered(&event(SessionsListEvent::Upsert {
            session: Box::new(row("a", 2)),
        }));
        held.applied();
        let mut second = held.reopening(base());
        assert_eq!(
            known(&second.params(Some(ENV_A), Some("b1"))),
            Some(vec![("a", 2)]),
            "every delivered step was applied, so the rows carry over"
        );
        second.delivered(&event(SessionsListEvent::Remove {
            session_id: "a".into(),
        }));
        assert_eq!(held.build(), None, "an unapplied step vouches for no build");
        let mut third = held.reopening(base());
        assert_eq!(
            known(&third.params(Some(ENV_A), Some("b1"))),
            None,
            "a step dropped before it was applied leaves the rows unknown"
        );
        third.delivered(&snapshot(vec![row("b", 1)]));
        held.applied();
        second.delivered(&event(SessionsListEvent::Upsert {
            session: Box::new(row("late", 1)),
        }));
        assert_eq!(
            known(&second.params(Some(ENV_A), Some("b1"))),
            None,
            "an ended follow neither names rows nor sets the serving build"
        );
        assert_eq!(
            known(&third.params(Some(ENV_A), Some("b1"))),
            Some(vec![("b", 1)])
        );
        assert_eq!(held.build().as_deref(), Some("b1"));
    }

    fn machine(env: &str, connection: &str, build: Option<&str>) -> Machine {
        serde_json::from_value(json!({
            "id": format!("machine-{env}"), "name": env, "ssh": { "target": "demo@gateway" },
            "environmentId": env, "target": "linux-x64", "createdAt": 0,
            "connection": connection, "build": build
        }))
        .expect("a machine row")
    }

    #[test]
    fn a_bridged_follow_serves_from_its_machines_listed_build_only_while_connected() {
        let machines = [
            machine("other", "connected", Some("other-build")),
            machine("remote", "connected", Some("remote-build")),
            machine("gone", "disconnected", None),
        ];
        assert_eq!(
            connected_build(&machines, "remote").as_deref(),
            Some("remote-build")
        );
        assert_eq!(connected_build(&machines, "gone"), None);
        assert_eq!(connected_build(&machines, "missing"), None);
    }
}
