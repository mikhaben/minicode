mod agent_steer;
mod agent_wake;
mod agent_worktrees;
pub(crate) mod agents;
mod automation_cli;
mod claude;
mod edit_restart;
mod golden;
mod notifications;
mod push;
mod visuals;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use minicode_client::{CallError, RawRequest, Step};
use minicode_kernel::CommandId;
use minicode_protocol::Method;
use minicode_protocol::sessions::{
    AttrValue, Attributes, Block, CommandReceipt, HostProject, HostSession, HostSessionSummary,
    ProjectsOpen, ProjectsOpenParams, SessionStatus, SessionSync, SessionTopic, SessionTopicParams,
    SessionView, SessionsCreate, SessionsListParams, SessionsListSnapshot, SessionsListTopic,
    SessionsSend,
};
use serde_json::json;

use crate::support::daemon::{Daemon, TestClient, TestSubscription};
use crate::support::fake::Fake;
use crate::support::schema::{SchemaRef, assert_payload};
use crate::workspace::fixtures::FakeGh;
use minicode_testkit::gh::GhRule;

pub const OWN_MODE_COMMANDS: [&str; 19] = [
    "whoami",
    "deliveries get",
    "sessions read",
    "sessions ask",
    "sessions answer",
    "sessions send",
    "artifacts write",
    "artifacts list",
    "artifacts read",
    "badge set",
    "badge clear",
    "sticky add",
    "sticky async-ask",
    "sticky decide",
    "sticky resolve",
    "sticky list",
    "visuals show",
    "machines list",
    "machines status",
];

pub struct Flow {
    pub daemon: Daemon,
    pub fake: Fake,
    pub project_dir: PathBuf,
}

impl Flow {
    pub fn start(scenarios: &[&str]) -> Flow {
        Flow::with_env(scenarios, &[])
    }

    pub fn with_env(scenarios: &[&str], env: &[(&str, &str)]) -> Flow {
        Flow::with_fake(Fake::claude(scenarios), env)
    }

    pub fn with_fake(fake: Fake, env: &[(&str, &str)]) -> Flow {
        Flow::with_gh(fake, env, &[])
    }

    pub fn with_forge(fake: Fake, env: &[(&str, &str)]) -> Flow {
        Flow::with_gh(fake, env, &FakeGh::signed_in())
    }

    pub fn with_gh(fake: Fake, env: &[(&str, &str)], gh: &[GhRule]) -> Flow {
        let mut opts = fake.options();
        opts.env.extend(
            env.iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned())),
        );
        let mut daemon = Daemon::new(opts);
        let project_dir = if gh.is_empty() {
            let project_dir = daemon.sandbox().root().join("project");
            std::fs::create_dir(&project_dir).unwrap();
            project_dir
        } else {
            daemon.add_env(FakeGh::new(daemon.sandbox().root(), gh).env());
            github_repository(&daemon, "project")
        };
        daemon.launch();
        Flow {
            daemon,
            fake,
            project_dir,
        }
    }

    pub async fn open_project(&self, client: &TestClient) -> HostProject {
        let cwd = self.project_dir.to_string_lossy().into_owned();
        client
            .call::<ProjectsOpen>(ProjectsOpenParams { cwd, app: None })
            .await
            .unwrap()
    }
}

fn git(daemon: &Daemon, cwd: &Path, args: &[&str]) {
    let status = daemon
        .sandbox()
        .command("/usr/bin/git")
        .envs(daemon.sandbox().isolated_git())
        .current_dir(cwd)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

pub fn github_repository(daemon: &Daemon, name: &str) -> PathBuf {
    let path = daemon.sandbox().root().join(name);
    std::fs::create_dir(&path).unwrap();
    git(daemon, &path, &["init"]);
    git(
        daemon,
        &path,
        &["remote", "add", "origin", "git@github.com:acme/app.git"],
    );
    path
}

pub async fn command<M: Method>(
    client: &TestClient,
    command_id: &str,
    params: serde_json::Value,
) -> Result<M::Result, CallError> {
    let value = client
        .request(RawRequest {
            method: M::NAME.to_owned(),
            params,
            command_id: Some(CommandId(command_id.to_owned())),
            env: None,
        })
        .await?;
    assert_payload(SchemaRef::MethodResult(M::NAME), &value);
    Ok(serde_json::from_value(value).unwrap())
}

pub async fn create(client: &TestClient, command_id: &str, project: &HostProject) -> String {
    let params = json!({ "projectId": project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised" });
    command::<SessionsCreate>(client, command_id, params)
        .await
        .unwrap()
        .session_id
}

pub async fn send(
    client: &TestClient,
    command_id: &str,
    session: &str,
    text: &str,
) -> Result<CommandReceipt, CallError> {
    let params = json!({ "sessionId": session, "text": text });
    command::<SessionsSend>(client, command_id, params).await
}

pub struct Follower {
    subscription: TestSubscription<SessionTopic>,
    pub value: HostSession,
}

impl Follower {
    pub async fn new(client: &TestClient, session: &str) -> Follower {
        let params = SessionTopicParams {
            app: None,
            session_id: session.to_owned(),
            view: SessionView::Full,
            window: None,
        };
        let mut subscription = client.subscribe::<SessionTopic>(params).await.unwrap();
        let value = match subscription.next().await {
            Step::Snapshot { data, .. } => apply(None, data),
            other => panic!("the session subscription opened with {other:?}"),
        };
        Follower {
            subscription,
            value,
        }
    }

    pub async fn until_past_quiet(
        &mut self,
        what: &str,
        quiet: u32,
        done: impl Fn(&HostSession) -> bool,
    ) -> &HostSession {
        let mut left = quiet;
        while !done(&self.value) {
            match self.subscription.next_or_quiet().await {
                Some(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                    self.value = apply(Some(&self.value), data);
                }
                None if left > 0 => left -= 1,
                other => panic!("{what}: the session subscription ended with {other:?}"),
            }
        }
        &self.value
    }

    pub async fn until(&mut self, what: &str, done: impl Fn(&HostSession) -> bool) -> &HostSession {
        while !done(&self.value) {
            match self.subscription.next().await {
                Step::Snapshot { data, .. } | Step::Event { data, .. } => {
                    self.value = apply(Some(&self.value), data);
                }
                other => panic!("{what}: the session subscription ended with {other:?}"),
            }
        }
        &self.value
    }
}

fn apply(known: Option<&HostSession>, sync: SessionSync) -> HostSession {
    match sync {
        SessionSync::Snapshot { value, .. } => value,
        SessionSync::Unchanged { .. } => known.expect("unchanged needs a known value").clone(),
        SessionSync::Delta {
            mut value,
            block_ids,
            blocks,
            ..
        } => {
            let known = known.expect("a delta needs a known value");
            let mut by_id: HashMap<String, Arc<Block>> = known
                .session
                .blocks
                .iter()
                .chain(&blocks)
                .map(|block| (block.id().to_owned(), Arc::clone(block)))
                .collect();
            let order = block_ids.unwrap_or_else(|| {
                known
                    .session
                    .blocks
                    .iter()
                    .map(|block| block.id().to_owned())
                    .collect()
            });
            value.session.blocks = order
                .iter()
                .map(|id| {
                    by_id
                        .remove(id)
                        .expect("the delta names a block the client has")
                })
                .collect();
            value
        }
        SessionSync::Unknown => panic!("an unknown sync"),
    }
}

pub fn mascot(attributes: &Attributes) -> Option<&str> {
    ["app:minicode", "module:agents"]
        .iter()
        .find_map(
            |namespace| match attributes.get(*namespace)?.get("mascot")? {
                AttrValue::Text(mascot) => Some(mascot.as_str()),
                _ => None,
            },
        )
}

pub async fn summary(
    client: &TestClient,
    project: &HostProject,
    session: &str,
) -> HostSessionSummary {
    let params = SessionsListParams {
        app: None,
        project_id: project.id.clone(),
        accept_unchanged: None,
        filter: None,
        known: None,
    };
    let mut list = client.subscribe::<SessionsListTopic>(params).await.unwrap();
    match list.next().await {
        Step::Snapshot {
            data: SessionsListSnapshot::List(data),
            ..
        } => data
            .into_iter()
            .find(|summary| summary.id == session)
            .expect("the session is listed"),
        other => panic!("sessions.list opened with {other:?}"),
    }
}

pub fn idle(value: &HostSession) -> bool {
    value.status == SessionStatus::Idle
}

pub fn texts(value: &HostSession, role: &str) -> Vec<String> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match (&**block, role) {
            (Block::User(user), "user") => Some(user.text.clone()),
            (Block::Assistant(assistant), "assistant") => Some(assistant.text.clone()),
            (Block::System(system), "system") => Some(system.text.clone()),
            _ => None,
        })
        .collect()
}

pub(crate) async fn held_full_turn(
    flow: &Flow,
    client: &TestClient,
    project: &HostProject,
    command_id: &str,
    mode: &str,
    start: usize,
) -> (String, std::collections::BTreeMap<String, String>) {
    let params = json!({ "projectId": project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "full-access", "agentMode": mode,
        "initialMessage": { "text": "Tidy every project" } });
    let session = command::<SessionsCreate>(client, command_id, params)
        .await
        .unwrap()
        .session_id;
    agents::reached(flow, agents::HELD_TURNS[start - 1]);
    (session, flow.fake.starts()[start - 1].env.clone())
}
