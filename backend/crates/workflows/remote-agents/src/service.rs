use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures::future::BoxFuture;
use minicode_jobs::ports::{AwakeKeeper, RemoteLinks};
use minicode_kernel::Clock;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::process::git::GitRunner;
use minicode_protocol::remote_agents::{
    RemoteAgentDiscardCheckoutParams, RemoteAgentDiscardCheckoutResult, RemoteAgentListParams,
    RemoteAgentListResult,
};
use minicode_protocol::{AppId, ClientKind};
use minicode_runtime::settings::SettingsService;
use minicode_runtime::storage::Storage;
use minicode_runtime::{CallContext, TopicItem, WorkFence, WorkLease};
use minicode_sessions::api::{SessionEvent, SessionsApi};
use minicode_sessions::attributes::ModuleAttributes;
use tokio::sync::{Mutex, Notify, watch};
use tokio_util::sync::CancellationToken;

use crate::checkouts::CheckoutManager;
use crate::store::{RemoteAgentsStore, RemoteOutcomeWriter, RemoteTreePauseCheck};

pub trait ProjectMachineAccess: Send + Sync {
    fn is_machine_allowed<'a>(
        &'a self,
        project_id: &'a str,
        environment_id: &'a str,
    ) -> BoxFuture<'a, Result<bool, BackendError>>;
}

pub struct RemoteAgentsDeps {
    pub store: RemoteAgentsStore,
    pub sessions: SessionsApi,
    pub settings: SettingsService,
    pub fence: WorkFence,
    pub clock: Clock,
    pub git: GitRunner,
    pub data_dir: PathBuf,
    pub storage: Storage,
    pub attributes: ModuleAttributes,
    pub remote: Arc<dyn RemoteLinks>,
    pub awake: Arc<dyn AwakeKeeper>,
    pub project_access: Arc<dyn ProjectMachineAccess>,
    pub outcomes: Arc<dyn RemoteOutcomeWriter>,
    pub pause_check: Arc<dyn RemoteTreePauseCheck>,
    pub links_notify: watch::Sender<u64>,
}

pub(crate) struct LiveState {
    pub(crate) drivers: HashSet<String>,
    pub(crate) wakes: HashMap<String, Arc<Notify>>,
    pub(crate) runner_leases: HashMap<String, WorkLease>,
    pub(crate) awake_guard: Option<Box<dyn Send + Sync>>,
    pub(crate) active_topics: HashMap<AppId, watch::Sender<TopicItem>>,
    pub(crate) revision: u64,
}

impl LiveState {
    fn new() -> LiveState {
        LiveState {
            drivers: HashSet::new(),
            wakes: HashMap::new(),
            runner_leases: HashMap::new(),
            awake_guard: None,
            active_topics: HashMap::new(),
            revision: 0,
        }
    }
}

#[derive(Clone)]
pub struct RemoteAgentsService {
    pub(crate) store: RemoteAgentsStore,
    pub(crate) sessions: SessionsApi,
    pub(crate) settings: SettingsService,
    pub(crate) fence: WorkFence,
    pub(crate) clock: Clock,
    pub(crate) git: GitRunner,
    pub(crate) data_dir: PathBuf,
    pub(crate) storage: Storage,
    pub(crate) attributes: ModuleAttributes,
    pub(crate) checkouts: CheckoutManager,
    pub(crate) remote: Arc<dyn RemoteLinks>,
    pub(crate) awake: Arc<dyn AwakeKeeper>,
    pub(crate) project_access: Arc<dyn ProjectMachineAccess>,
    pub(crate) outcomes: Arc<dyn RemoteOutcomeWriter>,
    pub(crate) pause_check: Arc<dyn RemoteTreePauseCheck>,
    pub(crate) links_notify: watch::Sender<u64>,
    pub(crate) prepare_lock: Arc<Mutex<()>>,
    pub(crate) live: Arc<Mutex<LiveState>>,
}

impl RemoteAgentsService {
    pub fn new(deps: RemoteAgentsDeps) -> RemoteAgentsService {
        let checkouts = CheckoutManager::new(deps.data_dir.clone(), deps.git.clone());
        RemoteAgentsService {
            store: deps.store,
            sessions: deps.sessions,
            settings: deps.settings,
            fence: deps.fence,
            clock: deps.clock,
            git: deps.git,
            data_dir: deps.data_dir,
            storage: deps.storage,
            attributes: deps.attributes,
            checkouts,
            remote: deps.remote,
            awake: deps.awake,
            project_access: deps.project_access,
            outcomes: deps.outcomes,
            pause_check: deps.pause_check,
            links_notify: deps.links_notify,
            prepare_lock: Arc::new(Mutex::new(())),
            live: Arc::new(Mutex::new(LiveState::new())),
        }
    }

    pub fn store(&self) -> &RemoteAgentsStore {
        &self.store
    }

    pub async fn initialize(&self) -> Result<(), BackendError> {
        self.cleanup_orphaned_uploads().await;
        self.resume_origin_drivers().await;
        self.sync_runner_guards().await;
        Ok(())
    }

    async fn cleanup_orphaned_uploads(&self) {
        let mut keep = HashSet::new();
        if let Ok(active) = self.store.list_active_links().await {
            for link in active {
                keep.insert(link.child_id);
            }
        }
        if let Ok(checkouts) = self.store.list_all_checkouts().await {
            for rec in checkouts {
                if !rec.released
                    && let Some(cid) = rec.child_id
                {
                    keep.insert(cid);
                }
            }
        }
        self.checkouts.cleanup_stale_uploads(&keep).await;
    }

    pub async fn run_monitor(self, stop: CancellationToken) {
        let mut session_events = self.sessions.events();
        let tick = monitor_tick_interval();
        let mut ticker = tokio::time::interval(tick);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                () = stop.cancelled() => break,
                ev = session_events.recv() => {
                    match ev {
                        Ok(SessionEvent::ListChanged { session: Some(id), .. }) => {
                            if self.store.is_known_runner_session(&id.0).await.unwrap_or(false) {
                                self.sync_runner_guards().await;
                            }
                            if self
                                .store
                                .has_active_children_for_parent(&id.0)
                                .await
                                .unwrap_or(false)
                            {
                                self.notify_children_for_parents(&[id.0]).await;
                            }
                        }
                        Ok(SessionEvent::ListChanged { session: None, .. }) => {
                            self.sync_runner_guards().await;
                            self.resume_origin_drivers().await;
                        }
                        Ok(_) => {}
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            self.sync_runner_guards().await;
                            self.resume_origin_drivers().await;
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
                _ = ticker.tick() => {
                    self.sync_runner_guards().await;
                    self.resume_origin_drivers().await;
                }
            }
        }
    }

    pub async fn list_links(
        &self,
        ctx: &CallContext,
        params: RemoteAgentListParams,
    ) -> Result<RemoteAgentListResult, BackendError> {
        let app = ctx.owner(params.app.as_ref())?;
        let rows = self
            .store
            .list_links(
                app,
                params.parent_session_id.as_deref(),
                params.include_archived,
            )
            .await?;
        Ok(RemoteAgentListResult {
            children: rows.into_iter().map(|r| r.to_wire()).collect(),
        })
    }

    pub async fn discard_remote_checkout(
        &self,
        ctx: &CallContext,
        params: RemoteAgentDiscardCheckoutParams,
    ) -> Result<RemoteAgentDiscardCheckoutResult, BackendError> {
        if !matches!(
            ctx.client.kind,
            ClientKind::Desktop | ClientKind::Web | ClientKind::Mobile | ClientKind::Cli
        ) {
            return Err(BackendError::new(
                ErrorCode::Forbidden,
                "only a user client may discard unreturned remote changes",
            )
            .with_reason("user_only"));
        }
        let app = ctx.owner(params.app.as_ref())?;
        let Some(link) = self.store.get_link(&params.child_id).await? else {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("remote child {} was not found", params.child_id),
            ));
        };
        if link.app != app {
            return Err(BackendError::new(
                ErrorCode::NotFound,
                format!("remote child {} was not found", params.child_id),
            ));
        }
        let now = self.clock.now_ms();
        self.store
            .request_forced_discard(&params.child_id, now)
            .await?;
        self.publish_links(app).await;
        self.spawn_or_wake_driver(params.child_id.clone()).await;
        Ok(RemoteAgentDiscardCheckoutResult {
            child_id: params.child_id,
            discard_requested: true,
        })
    }

    pub async fn subscribe_active(
        &self,
        ctx: &CallContext,
        app: Option<&AppId>,
    ) -> Result<watch::Receiver<TopicItem>, BackendError> {
        let app = ctx.owner(app)?;
        let rows = self.store.list_links(app, None, false).await?;
        let list = RemoteAgentListResult {
            children: rows.into_iter().map(|r| r.to_wire()).collect(),
        };
        let mut live = self.live.lock().await;
        if let Some(tx) = live.active_topics.get(&app) {
            return Ok(tx.subscribe());
        }
        live.revision += 1;
        let item = TopicItem {
            data: serde_json::to_value(&list).unwrap_or_default().into(),
            cursor: live.revision.to_string(),
        };
        let (tx, rx) = watch::channel(item);
        live.active_topics.insert(app, tx);
        Ok(rx)
    }

    pub(crate) async fn publish_links(&self, app: AppId) {
        self.links_notify.send_modify(|v| *v = v.wrapping_add(1));
        let has_topic = self.live.lock().await.active_topics.contains_key(&app);
        if !has_topic {
            return;
        }
        let Ok(rows) = self.store.list_links(app, None, false).await else {
            return;
        };
        let list = RemoteAgentListResult {
            children: rows.into_iter().map(|r| r.to_wire()).collect(),
        };
        let mut live = self.live.lock().await;
        live.revision += 1;
        let item = TopicItem {
            data: serde_json::to_value(&list).unwrap_or_default().into(),
            cursor: live.revision.to_string(),
        };
        if let Some(tx) = live.active_topics.get(&app) {
            tx.send_replace(item);
        }
    }

    pub async fn notify_children_for_parents(&self, parent_ids: &[String]) {
        if let Ok(active) = self.store.list_active_links().await {
            for link in active {
                if (link.machine_removed || link.session_deleted)
                    && link.state != minicode_protocol::remote_agents::RemoteChildState::Archiving
                {
                    continue;
                }
                if parent_ids.iter().any(|p| p == &link.parent_session_id) {
                    self.spawn_or_wake_driver(link.child_id).await;
                    self.publish_links(link.app).await;
                }
            }
        }
    }
}

fn monitor_tick_interval() -> Duration {
    if minicode_kernel::testing::test_mode()
        && let Ok(raw) = std::env::var("MINICODE_TEST_REMOTE_AGENTS_TICK_MS")
        && let Ok(ms) = raw.parse::<u64>()
    {
        return Duration::from_millis(ms.max(20));
    }
    Duration::from_secs(5)
}
