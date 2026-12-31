use std::collections::HashMap;
use std::time::Duration;

use gpui::{App, Context, Subscription, Task};
use minicode_app_client::rules::agent_rows::{
    AgentRowStatus, FollowedAgentStatus, agent_row_status,
};
use minicode_app_client::rules::agent_tree::{
    AgentSources, AgentTreeRow, SessionAgents, followed_agent_status, overview_agent_status,
    session_agents,
};
use minicode_connection::leases::{Lease, Leases};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::agent::{
    ActiveSession, AgentsActive, AgentsActiveParams, AgentsWatching, AgentsWatchingParams,
    WatchRelation, WatchedSession,
};
use minicode_connection::minicode_protocol::sessions::AgentModeSetting;
use minicode_connection::minicode_protocol::sessions::{
    SessionTopic, SessionTopicParams, SessionView as TopicView,
};

use super::SessionView;
use crate::live::{LiveSession, Synced};
use crate::machine::Machine;
use crate::transcript::FailedFade;
use minicode_app_client::rules::requests::TurnRequest;
use minicode_ui::clock::ExecutorClock;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AgentListing {
    pub lineage: Vec<AgentTreeRow>,
    pub job_descendants: Vec<AgentTreeRow>,
    pub asking: Vec<String>,
    pub paths: HashMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveFacts {
    pub title: String,
    pub busy: bool,
}

pub struct LiveAgent {
    view: TopicView,
    pub followed: Option<FollowedAgentStatus>,
    pub facts: Option<LiveFacts>,
    pub requests: Vec<TurnRequest>,
    pub blocks: Vec<std::sync::Arc<minicode_connection::minicode_protocol::sessions::Block>>,
    _follow: Task<()>,
}

pub struct AgentFeeds {
    watched: Vec<WatchedSession>,
    active: Vec<ActiveSession>,
    pub(super) listing: AgentListing,
    pub(super) agents: SessionAgents,
    pub(super) live: HashMap<String, LiveAgent>,
    pub(super) clock: ExecutorClock,
    failed: FailedFade,
    failed_wake: Option<(i64, Task<()>)>,
    _leases: Vec<Lease>,
    _observers: Vec<Subscription>,
}

fn follows(row: &AgentTreeRow, below: &[&AgentTreeRow]) -> bool {
    !row.is_tombstone()
        && [
            agent_row_status(&row.fields),
            overview_agent_status(row, below),
        ]
        .iter()
        .any(|status| {
            matches!(
                status,
                AgentRowStatus::Running { .. } | AgentRowStatus::Background { .. }
            )
        })
}

fn follow_live(
    machine: &Machine,
    id: String,
    view: TopicView,
    cx: &mut Context<SessionView>,
) -> Task<()> {
    let params = SessionTopicParams {
        session_id: id.clone(),
        view,
        app: None,
        window: None,
    };
    let machine = machine.clone();
    cx.spawn(async move |view, cx| {
        loop {
            let subscribed = cx.update(|cx| machine.subscribe::<SessionTopic>(params.clone(), cx));
            let Ok(mut subscription) = subscribed else {
                return;
            };
            let mut live = LiveSession::default();
            let mut restart = false;
            while let Some(step) = subscription.next().await {
                let data = match step {
                    Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => data,
                    Ok(Step::End {
                        reason:
                            minicode_connection::minicode_protocol::frames::EndReason::Gap
                            | minicode_connection::minicode_protocol::frames::EndReason::Overflow,
                        ..
                    }) => {
                        restart = true;
                        break;
                    }
                    _ => return,
                };
                if live.apply(data) != Synced::Applied {
                    restart = true;
                    break;
                }
                let Some(host) = live.value() else {
                    continue;
                };
                let requests = live.requests();
                let blocks = host.session.blocks.clone();
                let followed = followed_agent_status(host);
                let facts = LiveFacts {
                    title: host.session.title.clone(),
                    busy: host.session.busy,
                };
                let kept = view.update(cx, |view, cx| {
                    if let Some(agent) = view.agent_feeds.live.get_mut(&id) {
                        agent.followed = Some(followed);
                        agent.facts = Some(facts);
                        agent.requests = requests;
                        agent.blocks = blocks;
                        view.agents_changed(cx);
                    }
                });
                if kept.is_err() {
                    return;
                }
            }
            if !restart {
                return;
            }
        }
    })
}

impl AgentFeeds {
    pub fn follow(
        machine: &Machine,
        session_id: &str,
        cx: &mut Context<SessionView>,
    ) -> AgentFeeds {
        let watching = Leases::<AgentsWatching>::shared(cx);
        let active = Leases::<AgentsActive>::shared(cx);
        let watch = watching.update(cx, |leases, cx| {
            leases.acquire(
                &machine.machines,
                &machine.id,
                session_id.to_owned(),
                AgentsWatchingParams {
                    session_id: session_id.to_owned(),
                    app: None,
                },
                cx,
            )
        });
        let feed = active.update(cx, |leases, cx| {
            leases.acquire(
                &machine.machines,
                &machine.id,
                String::new(),
                AgentsActiveParams::default(),
                cx,
            )
        });
        let (id, key) = (machine.id.clone(), session_id.to_owned());
        let (watched_now, active_now) = AgentFeeds::current(machine, session_id, cx);
        let watched_by = cx.observe(&watching, move |view, leases, cx| {
            let watched = leases
                .read(cx)
                .state(&id, &key)
                .value()
                .map(|watched| watched.sessions.clone())
                .unwrap_or_default();
            view.take_agent_feeds(Some(watched), None, cx);
        });
        let id = machine.id.clone();
        let active_by = cx.observe(&active, move |view, leases, cx| {
            let active = leases
                .read(cx)
                .state(&id, "")
                .value()
                .map(|active| active.sessions.clone())
                .unwrap_or_default();
            view.take_agent_feeds(None, Some(active), cx);
        });
        AgentFeeds {
            watched: watched_now.unwrap_or_default(),
            active: active_now.unwrap_or_default(),
            listing: AgentListing::default(),
            agents: SessionAgents::default(),
            live: HashMap::new(),
            clock: ExecutorClock::start(cx),
            failed: FailedFade::default(),
            failed_wake: None,
            _leases: vec![watch, feed],
            _observers: vec![watched_by, active_by],
        }
    }

    fn current(
        machine: &Machine,
        session_id: &str,
        cx: &mut App,
    ) -> (Option<Vec<WatchedSession>>, Option<Vec<ActiveSession>>) {
        let watched = Leases::<AgentsWatching>::shared(cx)
            .read(cx)
            .state(&machine.id, session_id)
            .value()
            .map(|watched| watched.sessions.clone());
        let active = Leases::<AgentsActive>::shared(cx)
            .read(cx)
            .state(&machine.id, "")
            .value()
            .map(|active| active.sessions.clone());
        (watched, active)
    }

    pub fn follow_again(
        &mut self,
        machine: &Machine,
        session_id: &str,
        cx: &mut Context<SessionView>,
    ) {
        let AgentFeeds {
            _leases,
            _observers,
            ..
        } = AgentFeeds::follow(machine, session_id, cx);
        self._leases = _leases;
        self._observers = _observers;
        let (watched, active) = AgentFeeds::current(machine, session_id, cx);
        if let Some(watched) = watched {
            self.watched = watched;
        }
        if let Some(active) = active {
            self.active = active;
        }
    }
}

impl SessionView {
    pub fn builtin_runs(&self) -> &[minicode_app_client::rules::builtin_runs::BuiltinRun] {
        &self.builtin_runs
    }

    pub fn agents(&self) -> &SessionAgents {
        &self.agent_feeds.agents
    }

    pub fn follows_agent(&self, agent_id: &str) -> bool {
        self.agent_feeds.live.contains_key(agent_id)
    }

    pub fn followed_agent(&self, agent_id: &str) -> Option<&FollowedAgentStatus> {
        self.agent_feeds
            .live
            .get(agent_id)
            .and_then(|agent| agent.followed.as_ref())
    }

    pub fn live_agent(&self, agent_id: &str) -> Option<&LiveFacts> {
        self.agent_feeds
            .live
            .get(agent_id)
            .and_then(|agent| agent.facts.as_ref())
    }

    pub fn parent_row(&self) -> Option<&AgentTreeRow> {
        let parent = self.live.value()?.session.parent_session_id.as_deref()?;
        self.agent_feeds
            .agents
            .tree
            .iter()
            .find(|row| row.id == parent)
    }

    fn sync_live_agents(&mut self, cx: &mut Context<Self>) {
        let cwd = self
            .live
            .value()
            .map(|host| host.session.cwd.clone())
            .unwrap_or_default();
        let mut wanted: Vec<String> = self
            .agent_feeds
            .agents
            .children
            .iter()
            .filter(|row| follows(row, &self.agent_feeds.agents.below(&row.id)))
            .map(|row| row.id.clone())
            .collect();
        if let Some(parent) = self.parent_row().filter(|parent| parent.cwd != cwd) {
            wanted.push(parent.id.clone());
        }
        let waiting = self
            .waiting_agents()
            .into_iter()
            .map(|(row, _)| row.id.clone())
            .collect::<std::collections::HashSet<_>>();
        wanted.extend(waiting.iter().cloned());
        self.agent_feeds.live.retain(|id, _| wanted.contains(id));
        let machine = self.machine.clone();
        for id in wanted {
            let view = if waiting.contains(&id) {
                TopicView::Full
            } else {
                TopicView::Chat
            };
            if self
                .agent_feeds
                .live
                .get(&id)
                .is_some_and(|agent| agent.view == view)
            {
                continue;
            }
            let follow = follow_live(&machine, id.clone(), view, cx);
            if let Some(agent) = self.agent_feeds.live.get_mut(&id) {
                agent.view = view;
                agent._follow = follow;
                continue;
            }
            self.agent_feeds.live.insert(
                id,
                LiveAgent {
                    view,
                    followed: None,
                    facts: None,
                    requests: Vec::new(),
                    blocks: Vec::new(),
                    _follow: follow,
                },
            );
        }
    }

    fn agents_changed(&mut self, cx: &mut Context<Self>) {
        let children = self
            .agent_feeds
            .agents
            .children
            .iter()
            .map(|row| crate::transcript::ChildAgent { row: row.clone() })
            .collect();
        self.transcript.set_child_agents(children);
        self.sync_head_agents(cx);
        self.tick_statuses(cx);
        cx.notify();
    }

    pub(super) fn sync_head_agents(&mut self, cx: &mut Context<Self>) -> bool {
        let scope = crate::scope::Scope::of(&self.row_id);
        let agents = &self.agent_feeds.agents;
        let children = agents.children.iter().rev().filter_map(|row| {
            crate::transcript::child_head_agent(
                row,
                &agents.below(&row.id),
                (!row.is_tombstone()).then(|| scope.id(&row.id)),
            )
        });
        let builtin = self
            .builtin_runs
            .iter()
            .rev()
            .filter_map(crate::transcript::builtin_head_agent);
        let head = children.chain(builtin).collect();
        let now = self.agent_feeds.clock.now_ms(cx);
        let (shown, leaves) = self.agent_feeds.failed.shown(head, now);
        self.wake_when_a_failure_leaves(leaves, now, cx);
        self.transcript.set_head_agents(shown)
    }

    fn wake_when_a_failure_leaves(&mut self, at: Option<i64>, now: i64, cx: &mut Context<Self>) {
        let feeds = &mut self.agent_feeds;
        if feeds.failed_wake.as_ref().map(|(wake, _)| *wake) == at {
            return;
        }
        feeds.failed_wake = at.map(|at| {
            let wait = Duration::from_millis((at - now).max(0) as u64);
            let wake = cx.spawn(async move |view, cx| {
                cx.background_executor().timer(wait).await;
                let _gone = view.update(cx, |view, cx| {
                    view.agent_feeds.failed_wake = None;
                    if view.sync_head_agents(cx) {
                        cx.notify();
                    }
                });
            });
            (at, wake)
        });
    }

    pub fn set_agent_listing(&mut self, listing: AgentListing, cx: &mut Context<Self>) {
        if self.agent_feeds.listing == listing {
            return;
        }
        self.agent_feeds.listing = listing;
        self.sync_asking_agents(cx);
        self.refresh_agents(cx);
    }

    pub(crate) fn take_agent_feeds(
        &mut self,
        watched: Option<Vec<WatchedSession>>,
        active: Option<Vec<ActiveSession>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(watched) = watched {
            self.agent_feeds.watched = watched;
        }
        if let Some(active) = active {
            self.agent_feeds.active = active;
        }
        self.refresh_agents(cx);
    }

    pub(super) fn refresh_agents(&mut self, cx: &mut Context<Self>) {
        let host = self.live.value();
        let operator = host.is_some_and(|host| host.agent_mode == Some(AgentModeSetting::Operator));
        let cwd = host
            .map(|host| host.session.cwd.as_str())
            .unwrap_or_default();
        let feeds = &self.agent_feeds;
        let paths = &feeds.listing.paths;
        let next = session_agents(AgentSources {
            session_id: &self.key.session_id,
            cwd,
            operator,
            watched: &feeds.watched,
            lineage: &feeds.listing.lineage,
            active: &feeds.active,
            path_of: &|project_id| paths.get(project_id).cloned(),
        });
        let changed = next != self.agent_feeds.agents;
        self.agent_feeds.agents = next;
        self.sync_job_agents(cx);
        self.sync_live_agents(cx);
        if changed {
            self.agents_changed(cx);
        } else if self.sync_head_agents(cx) {
            cx.notify();
        }
    }

    fn sync_job_agents(&self, cx: &mut Context<Self>) {
        let feeds = &self.agent_feeds;
        let root = self.key.session_id.as_str();
        let mut rows: HashMap<_, _> = feeds
            .listing
            .job_descendants
            .iter()
            .filter(|row| !row.is_tombstone())
            .map(|row| (row.id.as_str(), row))
            .collect();
        for row in &feeds.agents.tree {
            if row.is_tombstone() {
                rows.remove(row.id.as_str());
            } else if row.project_id.is_some() {
                rows.insert(row.id.as_str(), row);
            }
        }
        let mut children: HashMap<&str, Vec<&AgentTreeRow>> = HashMap::new();
        for row in rows.into_values() {
            if let Some(parent) = row.parent_session_id.as_deref() {
                children.entry(parent).or_default().push(row);
            }
        }
        let mut local = HashMap::new();
        let mut parents = vec![root];
        while let Some(parent) = parents.pop() {
            for row in children
                .remove(parent)
                .into_iter()
                .flatten()
                .filter(|row| row.id != root)
            {
                local.insert(row.id.clone(), row.title.clone());
                parents.push(row.id.as_str());
            }
        }
        let mut agents = HashMap::new();
        if !local.is_empty() {
            agents.insert(self.machine.id.clone(), local);
        }
        for watched in &feeds.watched {
            if watched.relation != WatchRelation::Child
                || watched.tombstone.is_some()
                || watched.row.is_some()
            {
                continue;
            }
            if let Some(remote) = &watched.remote
                && !remote.offline
                && let Some(id) = &remote.remote_session_id
            {
                let machine = MachineId(remote.environment_id.clone());
                if machine != self.machine.id && machine != MachineId::local() {
                    agents
                        .entry(machine)
                        .or_default()
                        .insert(id.clone(), remote.title.clone());
                }
            }
        }
        self.composer.update(cx, |composer, cx| {
            composer.set_session_job_agents(agents, cx)
        });
    }
}
