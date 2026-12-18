use minicode_app_client::rules::agent_tree::{AgentTreeRow, is_operator_entry};
use minicode_connection::leases::{Leases, ReadState};
use minicode_connection::minicode_protocol::agent::{AgentsWatching, AgentsWatchingParams};
use minicode_connection::minicode_protocol::sessions::AgentModeSetting;

use super::*;

impl Workspace {
    pub(super) fn sync_operator_watches(&mut self, cx: &mut Context<Self>) {
        let operators = self
            .sessions
            .rows()
            .filter(|row| row.agent_mode == Some(AgentModeSetting::Operator))
            .map(|row| row.id.clone())
            .collect::<Vec<_>>();
        if operators.is_empty() {
            self.operator_watches.clear();
            self.operator_watch_observer = None;
            self.sessions.set_operator_extras(HashMap::new());
            return;
        }
        let watching = Leases::<AgentsWatching>::shared(cx);
        if self.operator_watch_observer.is_none() {
            self.operator_watch_observer = Some(cx.observe(&watching, |workspace, _, cx| {
                workspace.refresh_rail(cx);
                cx.notify();
            }));
        }
        let mut holds = HashMap::new();
        let mut extras = HashMap::new();
        for id in operators {
            let (env, raw) = unscoped(&id);
            let Some(machine) = self.machine_of(env.as_deref()) else {
                continue;
            };
            let hold = watching.update(cx, |leases, cx| {
                leases.acquire(
                    &machine.machines,
                    &machine.id,
                    raw.clone(),
                    AgentsWatchingParams {
                        session_id: raw.clone(),
                        app: None,
                    },
                    cx,
                )
            });
            let state = watching.read(cx).state(&machine.id, &raw);
            if let ReadState::Error(error) = &state {
                self.report(format!("Watching Operator {raw} failed: {error}"));
            }
            if let Some(watched) = state.value() {
                let scope = Scope { env };
                let rows = watched
                    .sessions
                    .iter()
                    .filter(|entry| is_operator_entry(entry))
                    .filter_map(|entry| {
                        let row = entry.row.as_ref()?;
                        let mut agent = AgentTreeRow::of_watched(
                            scope.id(&entry.session_id),
                            row,
                            String::new(),
                        );
                        agent.parent_session_id =
                            row.parent_session_id.as_ref().map(|id| scope.id(id));
                        Some(agent)
                    })
                    .collect();
                extras.insert(id.clone(), rows);
            }
            holds.insert(id, hold);
        }
        self.operator_watches = holds;
        self.sessions.set_operator_extras(extras);
    }
}
