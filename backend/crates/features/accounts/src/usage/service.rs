use super::*;

impl UsageService {
    pub fn new(cli: AccountCli, renewal: crate::oauth::Refresher, store: Store) -> UsageService {
        UsageService {
            inner: Arc::new(Inner {
                cli,
                lock: renewal.deps().lock.clone(),
                fence: renewal.deps().fence.clone(),
                store,
                running: Mutex::default(),
                gates: Mutex::default(),
                topics: tokio::sync::Mutex::default(),
                bindings: Mutex::default(),
                inventory: Mutex::default(),
                refreshers: Mutex::default(),
                renewal,
                stop: CancellationToken::new(),
                changes: Events::new(),
            }),
        }
    }

    pub(crate) fn now(&self) -> i64 {
        self.inner.cli.pool().now()
    }

    pub(super) fn running(&self) -> MutexGuard<'_, HashMap<String, Running>> {
        self.inner
            .running
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn gate(&self, key: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut gates = self
            .inner
            .gates
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        gates.retain(|_, gate| Arc::strong_count(gate) > 1);
        Arc::clone(gates.entry(key.to_owned()).or_default())
    }

    pub(crate) async fn gated<T>(
        &self,
        source: &UsageSource,
        work: impl std::future::Future<Output = T>,
    ) -> Result<T, BackendError> {
        let gate = self.gate(&source_key(source)?);
        let _held = gate.lock().await;
        Ok(work.await)
    }

    pub(crate) async fn get(&self, source: UsageSource) -> Result<UsageResult, BackendError> {
        let key = source_key(&source)?;
        let generation = self.generation(&key);
        if !matches!(&source, UsageSource::Pi { .. })
            && let Ok(Some(stored)) = self.stored(&key).await
            && stored
                .retry_at
                .is_some_and(|at| self.inner.cli.pool().now() < at)
            && self.matches_binding(&source, &key, generation, &stored)
            && self.matches_source(&source, &stored).await?
        {
            return Ok(wire(stored));
        }
        self.read_now(source, key).await.map(wire)
    }

    fn inventory(&self) -> MutexGuard<'_, HashMap<String, InventoryAsked>> {
        self.inner
            .inventory
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn inventory_due(&self, identity: Option<&str>, now: i64) -> bool {
        let Some(identity) = identity else {
            return true;
        };
        self.inventory().get(identity).is_none_or(|asked| {
            let every = if asked.refused {
                INVENTORY_REFUSED_EVERY_MS
            } else {
                INVENTORY_EVERY_MS
            };
            now.saturating_sub(asked.at) >= every
        })
    }

    pub(super) fn note_inventory(&self, identity: &str, read: ResetsRead, now: i64) {
        if read == ResetsRead::NotAsked {
            return;
        }
        self.inventory().insert(
            identity.to_owned(),
            InventoryAsked {
                at: now,
                refused: read == ResetsRead::Refused,
            },
        );
    }

    pub(super) fn generation(&self, key: &str) -> u64 {
        self.inner
            .bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(key.to_owned())
            .or_default()
            .generation
    }

    pub(super) fn matches_binding(
        &self,
        source: &UsageSource,
        key: &str,
        generation: u64,
        result: &UsageReport,
    ) -> bool {
        let bindings = self
            .inner
            .bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(binding) = bindings.get(key) else {
            return false;
        };
        binding.generation == generation
            && !binding.changing
            && (!matches!(source, UsageSource::Place { .. } | UsageSource::Pool { .. })
                || (binding.identity_key.is_some() && result.identity_key == binding.identity_key))
    }

    pub(crate) async fn invalidate_account(
        &self,
        provider: Provider,
        account_id: &str,
        read: bool,
    ) {
        self.invalidate_key(pool_key(provider, account_id), false, read)
            .await;
    }

    pub(super) async fn invalidate_key(&self, key: String, changing: bool, read: bool) {
        self.invalidate_report(key, changing, read, true, true)
            .await;
    }

    pub(super) async fn invalidate_report(
        &self,
        key: String,
        changing: bool,
        read: bool,
        erase: bool,
        invalidate_runtime: bool,
    ) {
        let mut topics = self.inner.topics.lock().await;
        {
            let mut bindings = self
                .inner
                .bindings
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let binding = bindings.entry(key.clone()).or_default();
            binding.generation += 1;
            binding.identity_key = None;
            binding.changing = changing;
            if invalidate_runtime {
                binding.sequence += 1;
                binding.runtime_revision = binding.sequence;
                binding.runtime_identity = None;
            }
        }
        if erase && let Err(error) = self.inner.cli.pool().store.remove_usage(key.clone()).await {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "accounts.usage_store",
                subsystem = "accounts",
                outcome = "error",
                source = key,
                "cannot invalidate usage: {error}"
            );
        }
        if let Some(published) = topics.get_mut(&key) {
            published.revision += 1;
            published.sender.send_replace(TopicItem {
                data: Value::Null.into(),
                cursor: published.revision.to_string(),
            });
            if read {
                published.wake.notify_one();
            }
        }
    }

    pub(super) async fn matches_source(
        &self,
        source: &UsageSource,
        result: &UsageReport,
    ) -> Result<bool, BackendError> {
        if !matches!(
            source,
            UsageSource::Place { .. } | UsageSource::Pool { .. } | UsageSource::Pi { .. }
        ) {
            return Ok(true);
        }
        let observer = match source {
            UsageSource::Place { provider, place_id }
                if *provider != AccountProvider::Opencode && place_id == NATIVE_PLACE =>
            {
                Some(
                    self.ingress()
                        .observe_place(wire_provider(*provider)?, place_id),
                )
            }
            UsageSource::Pi { provider } => {
                Some(self.ingress().observe_place(pi_owner(*provider)?, PI))
            }
            _ => None,
        };
        let identity = self
            .read_source_identity(source, observer)
            .await?
            .map(|(_, identity)| identity);
        if result.identity_key != identity {
            return Ok(false);
        }
        Ok(identity.is_some() || !has_usage(result))
    }

    pub(crate) async fn reread(&self, source: UsageSource) -> Result<UsageReport, BackendError> {
        let key = source_key(&source)?;
        if let Some((_, identity)) = self.source_identity(&source).await? {
            self.inventory().remove(&identity);
        }
        self.read_now(source, key).await
    }

    pub(super) async fn read_now(
        &self,
        source: UsageSource,
        key: String,
    ) -> Result<UsageReport, BackendError> {
        let read = {
            let mut running = self.running();
            match running.get(&key) {
                Some(read) => read.clone(),
                None => {
                    let service = self.clone();
                    let task_key = key.clone();
                    let task = tokio::spawn(async move {
                        let _entry = RunningEntry {
                            service: service.clone(),
                            key: task_key.clone(),
                        };
                        let gate = service.gate(&task_key);
                        let _held = tokio::select! {
                            held = gate.lock() => held,
                            () = service.inner.stop.cancelled() => {
                                return Err(BackendError::new(
                                    ErrorCode::Unavailable,
                                    "the daemon is stopping; usage was not read",
                                )
                                .with_reason("stopping"));
                            }
                        };
                        let generation = service.generation(&task_key);
                        let observed_at = service.inner.cli.pool().now();
                        let identity = service.source_identity(&source).await?;
                        if let Some((provider, identity)) = &identity
                            && let Some(cached) =
                                service.cached_identity(*provider, identity).await?
                            && cached.retry_at.is_some_and(|at| at > observed_at)
                        {
                            return service
                                .complete(
                                    &source,
                                    &task_key,
                                    generation,
                                    Read {
                                        usage: cached,
                                        failed: false,
                                        restriction: None,
                                        resets_read: ResetsRead::NotAsked,
                                    },
                                )
                                .await;
                        }
                        let ask_inventory = service.inventory_due(
                            identity.as_ref().map(|(_, identity)| identity.as_str()),
                            observed_at,
                        );
                        match service.read(source.clone(), ask_inventory).await {
                            Ok(mut result) => {
                                if let Some((Provider::Claude, identity)) = &identity {
                                    service.note_inventory(
                                        identity,
                                        result.resets_read,
                                        observed_at,
                                    );
                                }
                                if matches!(source, UsageSource::Pi { .. }) {
                                    result.usage.identity_key =
                                        identity.map(|(_, identity)| identity);
                                }
                                if !result.failed {
                                    result.usage.fetched_at = Some(observed_at);
                                }
                                for window in &mut result.usage.windows {
                                    window.observed_at = Some(observed_at);
                                }
                                service
                                    .complete(&source, &task_key, generation, result)
                                    .await
                            }
                            Err(error) => Err(error),
                        }
                    });
                    let read: Running = async move {
                        task.await.map_err(|error| {
                            BackendError::new(
                                ErrorCode::Internal,
                                format!("the usage read stopped: {error}"),
                            )
                        })?
                    }
                    .boxed()
                    .shared();
                    running.insert(key, read.clone());
                    read
                }
            }
        };
        read.await
    }

    #[cfg(test)]
    pub(crate) fn credit_parts(&self) -> (AccountCli, WorkFence, Store) {
        let inner = &self.inner;
        (inner.cli.clone(), inner.fence.clone(), inner.store.clone())
    }

    pub fn ticks(&self) -> watch::Receiver<()> {
        self.inner.changes.ticks()
    }

    pub(crate) async fn stored_report(
        &self,
        source: &UsageSource,
    ) -> Result<Option<UsageReport>, BackendError> {
        self.stored(&source_key(source)?).await.map_err(|error| {
            BackendError::new(
                ErrorCode::Internal,
                format!("rotation usage store: {error}"),
            )
        })
    }

    pub(crate) async fn stop(&self) {
        self.inner.stop.cancel();
        let refreshers = std::mem::take(
            &mut *self
                .inner
                .refreshers
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for refresher in refreshers {
            let _ = refresher.await;
        }
        let running: Vec<Running> = self.running().values().cloned().collect();
        for read in running {
            let _ = read.await;
        }
    }

    pub(super) async fn read(
        &self,
        source: UsageSource,
        ask_inventory: bool,
    ) -> Result<Read, BackendError> {
        let pool = self.inner.cli.pool();
        Ok(match source {
            UsageSource::Place { provider, place_id } => match wire_provider(provider)? {
                Provider::Claude => claude_place_usage(pool, &place_id, ask_inventory).await?,
                Provider::Codex => self.codex_place_usage(&place_id).await?,
                Provider::Opencode => opencode_go_usage(pool).await?,
                Provider::Antigravity => self.antigravity_place_usage(&place_id).await?,
            },
            UsageSource::Pool {
                provider,
                account_id,
            } => {
                self.pool_usage(wire_provider(provider)?, &account_id, ask_inventory)
                    .await?
            }
            UsageSource::OpencodeGo => opencode_go_usage(pool).await?,
            UsageSource::Pi { provider } => pi_usage(&pool.env, provider).await?,
            UsageSource::Unknown => return Err(bad_source("an unknown usage source")),
        })
    }

    pub(super) async fn pool_usage(
        &self,
        provider: Provider,
        account_id: &str,
        ask_inventory: bool,
    ) -> Result<Read, AccountsError> {
        let pool = self.inner.cli.pool();
        let (credential, identity_key, custody) = {
            let _guard = self.inner.lock.lock().await;
            let record = pool.record(provider, account_id).await?;
            let records = pool.records(provider).await?;
            let (held, _) = pool.places_state(provider, &record).await?;
            if let Some(folder) = held.iter().find(|place| reads_as(place, &record, &records)) {
                return Err(AccountsError::Refused {
                    code: Refusal::Conflict,
                    reason: "account_active",
                    message: format!(
                        "This account is active in {}; read its usage through that folder",
                        pool.label(provider, folder)
                    ),
                });
            }
            let (credential, custody) = match held.first() {
                Some(place) => {
                    let login = pool.slot(provider, place).await?.read().await?;
                    (login, GoogleCustody::Place)
                }
                None => (
                    pool.parked(provider, account_id).await?,
                    GoogleCustody::of(&record),
                ),
            };
            let Some(credential) = credential else {
                let mut read = missed(
                    Miss::NoUsage,
                    UsageFailureReason::NotSignedIn,
                    "This account holds no login to read usage with",
                );
                read.usage.identity_key = Some(record.identity_key);
                return Ok(read);
            };
            (credential, record.identity_key, custody)
        };
        let account = identity_key.split('/').next();
        let mut result = if provider == Provider::Antigravity {
            self.antigravity_account_usage(&credential, Some(account_id), custody)
                .await?
        } else {
            credential_usage(&pool.env, provider, &credential, account, ask_inventory).await?
        };
        result.usage.identity_key = Some(identity_key);
        Ok(result)
    }

    pub(super) async fn codex_place_usage(&self, place_id: &str) -> Result<Read, BackendError> {
        let _work = self
            .inner
            .fence
            .admit(crate::WORK_ACCOUNT_REFRESH, "codex.usage")
            .await?;
        let cli = &self.inner.cli;
        let watch = cli.watch();
        let identity_key = match cli
            .pool()
            .slot(Provider::Codex, place_id)
            .await?
            .read()
            .await?
        {
            Some(login) => usage_identity(&login)?,
            None => None,
        };
        let probe = cli.harness(Provider::Codex)?.usage().ok_or_else(|| {
            BackendError::new(
                ErrorCode::Unsupported,
                "the Codex integration has no usage probe",
            )
        })?;
        let (control, done) = RunControl::new(self.inner.stop.child_token());
        let owner = OccupantOwner::Probe {
            id: OccupantOwner::new_id(),
            label: "Codex usage probe".to_owned(),
            stop: control.stop(),
        };
        let command = match cli
            .command(Provider::Codex, place_id, owner, Some(watch))
            .await
        {
            Ok(command) => command,
            Err(error) if not_installed(&error) => {
                let mut read = missed(
                    Miss::NoUsage,
                    UsageFailureReason::CliNotInstalled,
                    &error.message,
                );
                read.usage.identity_key = identity_key;
                return Ok(read);
            }
            Err(error) => return Err(error),
        };
        let spawn = ProbeSpawn {
            binary: command.binary,
            env: command.env,
            cwd: command.cwd,
            guard: command.guard,
            cancel: control.cancel().clone(),
            discovery: PROBE_DISCOVERY,
            request: PROBE_REQUEST,
        };
        let limits = probe.read_rate_limits(spawn).await;
        drop(done);
        let mut result = match limits {
            Ok(limits) => super::codex::with_standing(
                answered(Ok(meters::codex_cli(&limits)), "No Codex usage data"),
                &limits,
            ),
            Err(
                error @ (HarnessError::TimedOut { .. }
                | HarnessError::Protocol { .. }
                | HarnessError::Closed
                | HarnessError::Failed { .. }
                | HarnessError::Spawn { .. }
                | HarnessError::StartTimedOut { .. }
                | HarnessError::VersionUnsupported { .. }),
            ) => missed(
                Miss::Failed,
                UsageFailureReason::CliFailed,
                &harness_error(error).message,
            ),
            Err(error @ HarnessError::NotAuthenticated { .. }) => missed(
                Miss::NoUsage,
                UsageFailureReason::NotSignedIn,
                &harness_error(error).message,
            ),
            Err(error) => return Err(harness_error(error)),
        };
        result.usage.identity_key = identity_key;
        Ok(result)
    }

    pub(super) async fn complete(
        &self,
        source: &UsageSource,
        key: &str,
        generation: u64,
        read: Read,
    ) -> Result<UsageReport, BackendError> {
        let _guard = self.inner.lock.lock().await;
        let mut topics = self.inner.topics.lock().await;
        let changing = self
            .inner
            .bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .is_some_and(|binding| binding.changing);
        if changing
            || generation != self.generation(key)
            || !self.matches_source(source, &read.usage).await?
        {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                "the login changed while its usage was read; refresh again",
            )
            .with_reason("usage_login_changed")
            .retryable());
        }
        let now = self.inner.cli.pool().now();
        let mut previous = match self.stored(key).await {
            Ok(previous) => previous,
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "accounts.usage_store",
                    subsystem = "accounts",
                    outcome = "error",
                    source = key,
                    "the stored usage result couldn't be read: {error}"
                );
                None
            }
        };
        if let Some(stored) = &previous
            && (stored.identity_key != read.usage.identity_key
                || (stored.identity_key.is_none() && has_usage(stored)))
        {
            previous = None;
        }
        let provider = match source {
            UsageSource::Place { provider, .. } | UsageSource::Pool { provider, .. } => {
                Some(wire_provider(*provider)?)
            }
            UsageSource::Pi { provider } => pi_owner(*provider).ok(),
            _ => None,
        };
        let account = match (provider, read.usage.identity_key.as_deref()) {
            (Some(provider), Some(identity)) => self.cached_identity(provider, identity).await?,
            _ => None,
        };
        if previous.is_none() {
            previous = account.clone();
        }
        let explicit_restriction =
            read.restriction.is_some()
                || read.usage.failure.as_ref().is_some_and(|failure| {
                    failure.reason == UsageFailureReason::SubscriptionPaused
                });
        let failed = read.failed;
        let mut result = settle(previous, read, now);
        if let Some(held) = account
            && held.retry_at.is_some_and(|at| at > now)
        {
            result.retry_at = held.retry_at.max(result.retry_at);
            if failed
                && !explicit_restriction
                && held
                    .failure
                    .as_ref()
                    .is_some_and(|failure| failure.reason == UsageFailureReason::AccountRestricted)
            {
                result.failure = held.failure;
            }
        }
        let aliases = match (source, result.identity_key.as_deref()) {
            (UsageSource::Place { provider, place_id }, Some(identity)) => {
                self.place_aliases(*provider, place_id, identity).await?
            }
            (UsageSource::Pi { provider }, Some(identity)) => {
                self.pi_aliases(*provider, identity).await?
            }
            _ => Vec::new(),
        };
        for (alias, identity) in &aliases {
            if alias != key
                && let Some(stored) = self.stored(alias).await.map_err(AccountsError::from)?
                && stored.identity_key.as_deref() == Some(identity)
                && has_usage(&result)
            {
                merge_windows(
                    &mut result.windows,
                    &stored.windows,
                    stored.fetched_at,
                    result.fetched_at,
                );
            }
        }
        if let Err(error) = self.save(key, &result).await {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "accounts.usage_store",
                subsystem = "accounts",
                outcome = "error",
                source = key,
                "a usage result couldn't be stored: {error}"
            );
        }
        self.inner
            .bindings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(key.to_owned())
            .or_default()
            .identity_key = result.identity_key.clone();
        let data = match serde_json::to_value(Some(wire(result.clone()))) {
            Ok(data) => data,
            Err(_) => return Ok(result),
        };
        if let Some(published) = topics.get_mut(key) {
            published.revision += 1;
            published.sender.send_replace(TopicItem {
                data: data.into(),
                cursor: published.revision.to_string(),
            });
        }
        for (alias, identity) in aliases {
            if alias == key {
                continue;
            }
            let mut report = result.clone();
            report.identity_key = Some(identity);
            self.save(&alias, &report)
                .await
                .map_err(AccountsError::from)?;
            if let Some(published) = topics.get_mut(&alias) {
                published.revision += 1;
                published.sender.send_replace(TopicItem {
                    data: serde_json::to_value(wire(report))
                        .map_err(|error| BackendError::new(ErrorCode::Internal, error.to_string()))?
                        .into(),
                    cursor: published.revision.to_string(),
                });
            }
        }
        self.inner.changes.publish(());
        Ok(result)
    }

    pub(super) async fn save(&self, key: &str, result: &UsageReport) -> Result<(), StoreError> {
        let text = serde_json::to_string(result).map_err(|_| StoreError::Decode {
            what: format!("the usage result of {key}"),
        })?;
        let key = key.to_owned();
        let now = self.inner.cli.pool().now();
        self.inner
            .store
            .write(move |tx| {
                tx.execute(
                    "INSERT INTO account_usage (source, result, fetched_at) VALUES (?1, ?2, ?3) \
                     ON CONFLICT (source) DO UPDATE SET result = excluded.result, \
                     fetched_at = excluded.fetched_at",
                    params![key, text, now],
                )?;
                Ok(())
            })
            .await
    }

    pub(super) async fn stored(&self, key: &str) -> Result<Option<UsageReport>, StoreError> {
        Ok(self.stored_row(key).await?.map(|(result, _)| result))
    }

    pub(super) async fn stored_row(
        &self,
        key: &str,
    ) -> Result<Option<(UsageReport, i64)>, StoreError> {
        let key = key.to_owned();
        self.inner
            .store
            .read(move |conn| {
                let row: Option<(String, i64)> = conn
                    .query_row(
                        "SELECT result, fetched_at FROM account_usage WHERE source = ?1",
                        [&key],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;
                Ok(row.and_then(|(text, stored_at)| {
                    match serde_json::from_str::<UsageReport>(&text).ok() {
                        Some(result) => Some((result, stored_at)),
                        None => {
                            tracing::debug!(
                                event = "accounts.usage_store",
                                subsystem = "accounts",
                                outcome = "skipped",
                                source = key,
                                "the stored usage isn't in this build's shape; the next read replaces it"
                            );
                            None
                        }
                    }
                }))
            })
            .await
    }

    pub(crate) async fn subscribe(
        &self,
        source: &UsageSource,
    ) -> Result<watch::Receiver<TopicItem>, BackendError> {
        let key = source_key(source)
            .map_err(|error| BackendError::new(ErrorCode::NotFound, error.message))?;
        let _guard = self.inner.lock.lock().await;
        let mut topics = self.inner.topics.lock().await;
        topics.retain(|_, published| published.sender.receiver_count() > 0);
        if let Some(published) = topics.get_mut(&key) {
            let shown =
                serde_json::from_value::<UsageResult>(published.sender.borrow().data.to_value())
                    .ok();
            if let Some(UsageResult::Fetch(shown)) = shown
                && !self.matches_source(source, &shown.usage).await?
            {
                published.revision += 1;
                published.sender.send_replace(TopicItem {
                    data: Value::Null.into(),
                    cursor: published.revision.to_string(),
                });
            }
        }
        if !topics.contains_key(&key) {
            let mut stored = self.stored(&key).await.map_err(|error| {
                BackendError::new(
                    ErrorCode::Unavailable,
                    format!("cannot read the stored usage: {error}"),
                )
            })?;
            if let Some(result) = &stored
                && !self.matches_source(source, result).await?
            {
                stored = None;
            }
            let data = serde_json::to_value(stored.map(wire)).map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot encode the usage: {error}"),
                )
            })?;
            let item = TopicItem {
                data: data.into(),
                cursor: "1".to_owned(),
            };
            topics.insert(
                key.clone(),
                Published {
                    sender: watch::Sender::new(item),
                    revision: 1,
                    wake: Arc::default(),
                    refreshing: false,
                },
            );
        }
        let Some(published) = topics.get_mut(&key) else {
            return Err(BackendError::new(
                ErrorCode::Internal,
                "the usage topic vanished while it opened",
            ));
        };
        let receiver = published.sender.subscribe();
        if !published.refreshing && !self.inner.stop.is_cancelled() {
            published.refreshing = true;
            let (service, source) = (self.clone(), source.clone());
            let (sender, wake) = (published.sender.clone(), Arc::clone(&published.wake));
            let task = tokio::spawn(service.refresh(source, key, sender, wake));
            let mut refreshers = self
                .inner
                .refreshers
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            refreshers.retain(|task| !task.is_finished());
            refreshers.push(task);
        }
        Ok(receiver)
    }

    pub(super) async fn refresh(
        self,
        source: UsageSource,
        key: String,
        sender: watch::Sender<TopicItem>,
        wake: Arc<Notify>,
    ) {
        let mut first = true;
        let (mut tried, mut woken) = (None, false);
        loop {
            let wait = self.until_read(&source, &key, first, tried, woken).await;
            let deadline = Instant::now() + wait;
            woken |= loop {
                tokio::select! {
                    () = tokio::time::sleep_until(deadline) => break false,
                    () = wake.notified() => break true,
                    () = sender.closed() => {
                        if self.unwatched(&key, &sender).await {
                            return;
                        }
                    }
                    () = self.inner.stop.cancelled() => return,
                }
            };
            if !self
                .until_read(&source, &key, first, tried, woken)
                .await
                .is_zero()
            {
                continue;
            }
            (first, woken) = (false, false);
            tried = Some(self.inner.cli.pool().now());
            let generation = self.generation(&key);
            if let Err(error) = self.read_now(source.clone(), key.clone()).await {
                tracing::debug!(
                    error_kind = %error.cause(),
                    event = "accounts.usage_refresh",
                    subsystem = "accounts",
                    outcome = "error",
                    source = key,
                    "a watched source's usage wasn't read: {error}"
                );
                self.show_failed_read(&source, &key, generation, &sender, &error)
                    .await;
            }
        }
    }

    pub(super) async fn show_failed_read(
        &self,
        source: &UsageSource,
        key: &str,
        generation: u64,
        sender: &watch::Sender<TopicItem>,
        error: &BackendError,
    ) {
        if self.inner.stop.is_cancelled()
            || self.generation(key) != generation
            || self
                .inner
                .bindings
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(key)
                .is_some_and(|binding| binding.changing)
        {
            return;
        }
        let identity_key = self
            .source_identity(source)
            .await
            .ok()
            .flatten()
            .map(|(_, identity)| identity);
        let report = UsageReport {
            windows: Vec::new(),
            resets: Vec::new(),
            failure: Some(UsageFailure {
                reason: UsageFailureReason::ReadFailed,
                message: error.message.clone(),
            }),
            fetched_at: None,
            retry_at: i64::try_from(REFRESH_EVERY.as_millis())
                .ok()
                .map(|every| self.inner.cli.pool().now().saturating_add(every)),
            identity_key,
        };
        let mut topics = self.inner.topics.lock().await;
        let Some(published) = topics
            .get_mut(key)
            .filter(|published| published.sender.same_channel(sender))
        else {
            return;
        };
        let shown = published.sender.borrow().data.to_value();
        let report = match serde_json::from_value::<Option<UsageResult>>(shown) {
            Ok(None) => report,
            Ok(Some(UsageResult::Fetch(UsageFetch { usage }))) if usage.failure.is_none() => {
                UsageReport {
                    failure: report.failure,
                    retry_at: report.retry_at,
                    ..usage
                }
            }
            _ => return,
        };
        let Ok(data) = serde_json::to_value(Some(wire(report))) else {
            return;
        };
        published.revision += 1;
        published.sender.send_replace(TopicItem {
            data: data.into(),
            cursor: published.revision.to_string(),
        });
    }

    pub(super) async fn unwatched(&self, key: &str, sender: &watch::Sender<TopicItem>) -> bool {
        let mut topics = self.inner.topics.lock().await;
        if sender.receiver_count() > 0 {
            return false;
        }
        if let Some(published) = topics.get_mut(key)
            && published.sender.same_channel(sender)
        {
            published.refreshing = false;
        }
        true
    }

    #[cfg(test)]
    pub(super) fn take_refreshers(&self) -> Vec<JoinHandle<()>> {
        std::mem::take(
            &mut *self
                .inner
                .refreshers
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        )
    }
}
