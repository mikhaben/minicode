use super::*;

impl SessionCoreHandle {
    pub(crate) fn new(
        store: Store,
        launcher: Arc<dyn SessionLauncher>,
        events: SessionEvents,
        fence: WorkFence,
        linked: Arc<dyn LinkedItemCheck>,
        deps: CoreDeps,
    ) -> (Self, CoreInbox) {
        let (inbox, receiver) = mpsc::channel(INBOX);
        let handle = SessionCoreHandle {
            inbox,
            text_runs: TextRuns::new(Arc::clone(&launcher), fence),
            launcher,
            store,
            events,
            rotation_changes: watch::Sender::new(()),
            switches: Arc::default(),
            retiring: Retiring::default(),
            catalogs: Arc::new(
                Catalogs::new().with_invalidation(deps.catalog_invalidation.clone()),
            ),
            linked,
            deps,
            grants: Arc::default(),
        };
        (handle, CoreInbox(receiver))
    }

    pub(crate) fn linked(&self) -> &dyn LinkedItemCheck {
        self.linked.as_ref()
    }

    pub(crate) fn agents(&self) -> Agents {
        self.deps.agents.clone()
    }

    pub(crate) fn runs(&self, id: HarnessId) -> bool {
        self.launcher.harness(id).is_some()
    }

    pub(crate) fn quota_account_provider(&self, id: HarnessId) -> Option<&'static str> {
        self.launcher.harness(id)?.descriptor().account_provider
    }

    pub(crate) async fn reports_ready(&self) {
        let _ = self
            .inbox
            .send(CoreMsg::Agents(AgentsMsg::ReportsReady))
            .await;
    }

    pub(crate) fn harness_ids(&self) -> Vec<HarnessId> {
        self.launcher
            .registered()
            .iter()
            .map(|harness| harness.descriptor().id)
            .collect()
    }

    pub async fn command(
        &self,
        method: &'static str,
        params: Value,
        ctx: CommandContext,
    ) -> Result<CommandReceipt, BackendError> {
        let mut command = parse_command(method, owned(params, ctx.owner))?;
        command.stamp_origin_from(ctx.client.as_ref());
        check_registered(&command, self.linked.as_ref(), &|id| self.runs(id))?;
        if let Some(receipt) = self.read_off_core(&mut command, &ctx).await? {
            return Ok(receipt);
        }
        let (reply, answer) = oneshot::channel();
        self.inbox
            .send(CoreMsg::Command {
                command,
                ctx: Box::new(ctx),
                reply,
            })
            .await
            .map_err(|_| SessionError::Stopping)?;
        Ok(answer.await.map_err(|_| SessionError::Stopping)??)
    }

    pub(crate) async fn apply_generated_title(
        &self,
        id: &SessionId,
        expected: String,
        title: Option<String>,
        linked: Option<LinkedWorkItem>,
    ) -> Result<(), BackendError> {
        let titled = CoreMsg::Titled {
            session_id: id.0.clone(),
            expected,
            title,
            linked,
        };
        self.inbox
            .send(titled)
            .await
            .map_err(|_| SessionError::Stopping)?;
        Ok(())
    }

    pub async fn open_project(&self, cwd: String) -> Result<HostProject, BackendError> {
        Ok(projects::open(&self.store, &self.events, &cwd).await?)
    }

    pub fn text_runs(&self) -> &TextRuns {
        &self.text_runs
    }

    pub async fn set_models(&self, harness: HarnessId, models: Vec<AgentModel>) {
        let _ = self.inbox.send(CoreMsg::Models { harness, models }).await;
    }

    pub fn catalog<'a>(
        &'a self,
        project_id: Option<&'a str>,
        harnesses: Option<&'a [HarnessId]>,
    ) -> BoxFuture<'a, Result<HostModelCatalog, BackendError>> {
        Box::pin(async move {
            if harnesses
                .into_iter()
                .flatten()
                .any(|id| self.launcher.harness(*id).is_none())
            {
                return Err(BackendError::new(
                    ErrorCode::BadRequest,
                    "harnesses names an unknown harness",
                )
                .with_reason("unknown_harness"));
            }
            let source = self.launcher.catalog();
            let cwd = match project_id {
                Some(id) => {
                    let id = id.to_owned();
                    SessionStore::read(&self.store, move |conn| SessionStore::project(conn, &id))
                        .await?
                        .cwd
                }
                None => String::new(),
            };
            let Some(source) = source else {
                return Ok(HostModelCatalog::default());
            };
            let home = source.home()?;
            let cwd = if project_id.is_some() {
                Path::new(&cwd)
            } else {
                &home
            };
            let mut listed = self
                .catalogs
                .list_with_update(source, &home, harnesses, Some(self.catalog_update()))
                .await;
            self.catalogs.scope(source, cwd, &mut listed.catalog).await;
            Ok(listed.catalog)
        })
    }

    pub(crate) fn catalog_topic(&self) -> super::super::catalog::ModelsHandler {
        super::super::catalog::ModelsHandler((*self.catalogs).clone())
    }

    pub(crate) async fn maintain_catalogs(&self, stop: CancellationToken) {
        let Some(source) = self.launcher.catalog() else {
            return;
        };
        let Ok(home) = source.home() else {
            return;
        };
        self.catalogs
            .maintain(source, &home, Some(self.catalog_update()), stop)
            .await;
    }

    fn catalog_update(&self) -> CatalogUpdate {
        let inbox = self.inbox.clone();
        let text_runs = self.text_runs.clone();
        let catalogs = Arc::clone(&self.catalogs);
        Arc::new(move |harness, value: Discovered, version| {
            let inbox = inbox.clone();
            let text_runs = text_runs.clone();
            let catalogs = Arc::clone(&catalogs);
            Box::pin(async move {
                if value.models.is_empty() {
                    return;
                }
                if catalogs.with_current(&version, || {
                    text_runs.set_models(harness, value.models.clone());
                    if let Some(default) = value.default {
                        text_runs.set_default(harness, default);
                    }
                }) {
                    let _ = inbox
                        .send(CoreMsg::CatalogModels {
                            harness,
                            models: value.models,
                            version,
                        })
                        .await;
                }
            })
        })
    }

    pub fn begin_branch_switch(
        &self,
        hold: CheckoutHold,
    ) -> Result<BranchSwitchGuard, BackendError> {
        Ok(self.switches.begin(hold)?)
    }

    pub async fn shutdown(&self) {
        self.shutdown_catalogs().await;
        let (done, stopped) = oneshot::channel();
        if self.inbox.send(CoreMsg::Shutdown { done }).await.is_ok() {
            let _ = stopped.await;
        }
    }

    pub(crate) async fn shutdown_catalogs(&self) {
        self.catalogs.begin_stop();
        if let Some(source) = self.launcher.catalog() {
            source.close().await;
        }
        self.catalogs.drain().await;
    }

    pub(crate) async fn forward_detaches(
        &self,
        detached: broadcast::Receiver<ClientId>,
        stop: CancellationToken,
    ) {
        queue::forward_detaches(detached, self.inbox.clone(), stop).await;
    }
}
