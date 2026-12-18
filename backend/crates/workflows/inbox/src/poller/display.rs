use super::*;

impl Inner {
    pub(super) async fn refresh_display(
        &self,
        force: bool,
        epoch: u64,
    ) -> Result<(), BackendError> {
        let scope = self.deps.settings.snapshot().await?.inbox_scope;
        let listed = match &scope {
            Some(scope) => scope.projects.clone(),
            None => self
                .deps
                .organization
                .listed(AppId::MINICODE)
                .await?
                .into_iter()
                .map(|project| project.cwd)
                .collect(),
        };
        let paths: Vec<String> = listed
            .into_iter()
            .filter(|path| !path.starts_with("remote://"))
            .collect();
        if paths.is_empty() {
            if !self.current(epoch) {
                return Ok(());
            }
            {
                let mut state = lock(&self.state);
                state.items.clear();
                state.errors.clear();
                state.visible = None;
            }
            self.publish();
            return Ok(());
        }
        let query = InboxQuery {
            assigned_to_me: scope
                .as_ref()
                .is_some_and(|scope| scope.filters.assigned_to_me),
            state: scope
                .as_ref()
                .map_or(StateFilter::All, |scope| fetch_state(&scope.filters)),
            search: String::new(),
            review_requested: false,
        };
        let listing = self.deps.work_items.list(&paths, &query, force).await;
        let list = &listing.list;
        if !self.current(epoch) {
            return Ok(());
        }
        let now = self.deps.clock.now_ms();
        let floor = match &scope {
            Some(scope) => time_floor(scope.filters.time, now, || self.deps.zone.current())?,
            None => 0,
        };
        self.prepare_notifications().await?;
        let scope_key = list_cache_key(&paths, &query);
        let watermarks = self.watermarks(DISPLAY_SCOPE).await?;
        if !self.current(epoch) {
            return Ok(());
        }
        let forges = self.deps.work_items.forges();
        let failed = failed_forges(forges, list);
        if failed.is_empty() {
            tracing::debug!(
                event = "inbox.poll.completed",
                outcome = "ok",
                forced = force,
                projects = paths.len() as u64,
                items = list.items.len() as u64,
                failed_forges = 0u64
            );
        } else {
            tracing::info!(
                event = "inbox.poll.completed",
                outcome = "partial",
                forced = force,
                projects = paths.len() as u64,
                items = list.items.len() as u64,
                failed_forges = failed.len() as u64
            );
        }
        let mut tracker = lock(&self.state).tracker.clone();
        let observed = tracker.observe(forges, &list.items, &scope_key, &failed, &watermarks);
        let whole = whole_forges(&listing, &failed);
        let keys: Vec<String> = paths.iter().map(|path| path_key(path)).collect();
        self.store_events(&[], DISPLAY_SCOPE, &keys, &whole, now)
            .await?;
        if !self.current(epoch) {
            return Ok(());
        }
        let visible = scope
            .as_ref()
            .map(|scope| visible_keys(&list.items, &scope.filters, floor));
        let shown = |item: &InboxItem| {
            visible
                .as_ref()
                .is_none_or(|keys| keys.contains(&inbox_item_key(item)))
        };
        {
            let mut state = lock(&self.state);
            state.tracker = tracker;
            state.items.clone_from(&list.items);
            state.errors.clone_from(&list.errors);
            state.visible.clone_from(&visible);
        }
        let work_items = &self.deps.work_items;
        let seeds: Vec<InboxSeenEntry> = list
            .items
            .iter()
            .filter(|&item| shown(item) && !work_items.notifies(item.provider))
            .map(entry)
            .collect();
        let mut marks = Vec::new();
        let mut announced = Vec::new();
        for &index in &observed.changed {
            let item = &list.items[index];
            if self
                .deps
                .work_items
                .self_activity()
                .consume(&self_item(item))
            {
                if !work_items.notifies(item.provider) {
                    marks.push(entry(item));
                }
            } else {
                announced.push(index);
            }
        }
        let desktop = self.desktop_attached();
        let mut banners: Vec<((String, NotificationCategory), Vec<usize>)> = Vec::new();
        for index in announced {
            let item = &list.items[index];
            if !shown(item) || !desktop {
                continue;
            }
            let project = project_id(item);
            let category = if item.kind == InboxKind::Pr {
                NotificationCategory::PullRequests
            } else {
                NotificationCategory::Issues
            };
            let occurred_at = revision_ms(item);
            if !self
                .deps
                .notifications
                .allows(Some(&project), category, occurred_at)
            {
                continue;
            }
            let group = (project, category);
            match banners.iter_mut().find(|(key, _)| *key == group) {
                Some((_, items)) => items.push(index),
                None => banners.push((group, vec![index])),
            }
        }
        if let Err(error) = self
            .write_seen(move |tx| seen::seed(tx, &seeds, now), false)
            .await
        {
            poll_failed("the inbox's seen state could not be seeded", &error);
        }
        if !marks.is_empty()
            && let Err(error) = self
                .write_seen(move |tx| seen::mark(tx, &marks, now).map(Some), false)
                .await
        {
            poll_failed("the user's own changes could not be marked seen", &error);
        }
        let listed: HashSet<String> = list.items.iter().map(inbox_item_key).collect();
        let prefixes: Vec<String> = whole
            .iter()
            .map(|forge| format!("{}:", forge.as_str()))
            .collect();
        let cutoff = now.saturating_sub(SEEN_RETENTION_MS);
        if let Err(error) = self
            .write_seen(
                move |tx| seen::observe(tx, &listed, &prefixes, now, cutoff),
                false,
            )
            .await
        {
            poll_failed("the seen marks' listing could not be recorded", &error);
        }
        for ((project, category), indices) in banners {
            let items: Vec<&InboxItem> = indices.iter().map(|&index| &list.items[index]).collect();
            self.banner(project, category, &items).await;
        }
        if let Some(scope) = &scope
            && !scope.project.is_empty()
            && self.desktop_attached()
            && let Err(error) = self.fallback(&scope.project, epoch).await
        {
            poll_failed("the linked sessions' items could not be looked up", &error);
        }
        if self.current(epoch) {
            self.publish();
        }
        Ok(())
    }

    pub(super) async fn prepare_notifications(&self) -> Result<(), BackendError> {
        let Some(ctx) = self.context.get() else {
            return Err(stopped());
        };
        tokio::select! {
            biased;
            () = self.stop.cancelled() => Err(stopped()),
            started = self.deps.notifications.start(ctx) => started,
        }
    }

    pub(super) async fn banner(
        &self,
        project: String,
        category: NotificationCategory,
        items: &[&InboxItem],
    ) {
        let Some(first) = items.first() else {
            return;
        };
        let (title, body) = if items.len() == 1 {
            (first.title.clone(), first.url.clone())
        } else {
            (
                project_name(first),
                format!("{} and {} more", first.title, items.len() - 1),
            )
        };
        let banner = NewNotification {
            id: Some(banner_id(&project, items)),
            kind: NotificationKind::Inbox,
            session_id: None,
            project_id: Some(project),
            category,
            title,
            body: Some(body),
            occurred_at: items.iter().filter_map(|&item| revision_ms(item)).max(),
            app: Some(AppId::MINICODE),
        };
        if let Err(error) = self.deps.notifications.notify(banner).await {
            tracing::warn!(
                error_kind = %error.cause(),
                event = "inbox.poll",
                subsystem = "inbox",
                outcome = "error",
                "an inbox banner could not be saved: {error}"
            );
        }
    }

    pub(super) async fn watermarks(
        &self,
        prefix: &'static str,
    ) -> Result<Watermarks, BackendError> {
        let rows = self
            .deps
            .store
            .read(move |conn| {
                let mut statement = conn.prepare_cached(
                    "SELECT forge, scope, watermark FROM inbox_watermarks WHERE scope LIKE ?1",
                )?;
                let rows = statement.query_map([format!("{prefix}%")], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                })?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .await
            .map_err(store_failed)?;
        Ok(rows
            .into_iter()
            .filter_map(|(forge, scope, watermark)| {
                let path = scope.strip_prefix(prefix)?.to_owned();
                Some(((forge.parse().ok()?, path), watermark))
            })
            .collect())
    }

    pub(super) async fn forget_watermarks(&self, keys: &[String]) -> Result<(), BackendError> {
        let stored = self.watermarks(TRIGGER_SCOPE).await?;
        let stale: Vec<String> = stored
            .into_keys()
            .map(|(_, path)| path)
            .filter(|path| !keys.contains(path))
            .map(|path| format!("{TRIGGER_SCOPE}{path}"))
            .collect();
        if stale.is_empty() {
            return Ok(());
        }
        self.deps
            .store
            .write(move |tx| {
                let mut forget =
                    tx.prepare_cached("DELETE FROM inbox_watermarks WHERE scope = ?1")?;
                for scope in &stale {
                    forget.execute([scope])?;
                }
                Ok(())
            })
            .await
            .map_err(store_failed)
    }

    pub(super) async fn store_events(
        &self,
        items: &[&InboxItem],
        prefix: &'static str,
        projects: &[String],
        whole: &[ForgeId],
        now: i64,
    ) -> Result<(), BackendError> {
        let mut rows = Vec::new();
        for item in items {
            let Some(event) = appeared(self.deps.work_items.forges(), item) else {
                continue;
            };
            let key = event_key(item);
            let payload = serde_json::to_string(item).map_err(|error| {
                BackendError::new(
                    ErrorCode::Internal,
                    format!("cannot encode an inbox event: {error}"),
                )
            })?;
            rows.push((
                format!("inbox/event/{key}"),
                item.provider.as_str().to_owned(),
                key,
                payload,
                event,
            ));
        }
        if rows.is_empty() && whole.is_empty() {
            return Ok(());
        }
        let scopes: Vec<String> = projects
            .iter()
            .map(|project| format!("{prefix}{project}"))
            .collect();
        let whole: Vec<String> = whole
            .iter()
            .map(|forge| forge.as_str().to_owned())
            .collect();
        self.deps
            .store
            .write(move |tx| {
                let mut insert = tx.prepare_cached(
                    "INSERT OR IGNORE INTO inbox_pending_events \
                     (key, source, event_key, payload_json, created_at, event) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )?;
                for (key, source, event_key, payload, event) in &rows {
                    insert.execute(params![key, source, event_key, payload, now, event])?;
                }
                let mut advance = tx.prepare_cached(
                    "INSERT INTO inbox_watermarks (forge, scope, watermark) VALUES (?1, ?2, ?3) \
                     ON CONFLICT (forge, scope) DO UPDATE \
                     SET watermark = MAX(watermark, excluded.watermark)",
                )?;
                for forge in &whole {
                    for scope in &scopes {
                        advance.execute(params![forge, scope, now])?;
                    }
                }
                Ok(())
            })
            .await
            .map_err(store_failed)
    }

    pub(super) async fn offer_events(&self, epoch: u64) -> Result<bool, BackendError> {
        let stored = self
            .deps
            .store
            .read(|conn| {
                let mut statement = conn.prepare_cached(
                    "SELECT key, source, event_key, payload_json, event, created_at \
                     FROM inbox_pending_events ORDER BY rowid",
                )?;
                let rows = statement.query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, i64>(5)?,
                    ))
                })?;
                Ok(rows.collect::<Result<Vec<_>, _>>()?)
            })
            .await
            .map_err(store_failed)?;
        for (key, source, event_key, payload, event, created_at) in stored {
            if !self.current(epoch) {
                return Ok(false);
            }
            let forges = self.deps.work_items.forges();
            let offered =
                match decode_event(forges, &source, event, event_key, &payload, created_at) {
                    Ok(offered) => self.deps.events.offer(offered).await,
                    Err(error) => Err(error),
                };
            match offered {
                Ok(()) => {}
                Err(error) if permanent(&error) => {
                    tracing::warn!(
                        error_kind = %error.cause(),
                        event = "inbox.poll",
                        subsystem = "inbox",
                        outcome = "dropped",
                        "inbox automation event {key} can't be offered and is dropped: {error}"
                    );
                }
                Err(error) => {
                    tracing::warn!(
                        error_kind = %error.cause(),
                        event = "inbox.poll",
                        subsystem = "inbox",
                        outcome = "retained",
                        "inbox automation event {key} kept for retry: {error}"
                    );
                    continue;
                }
            }
            let removed = self
                .deps
                .store
                .write(move |tx| {
                    tx.execute("DELETE FROM inbox_pending_events WHERE key = ?1", [&key])?;
                    Ok(())
                })
                .await;
            if let Err(error) = removed {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "inbox.poll",
                    subsystem = "inbox",
                    outcome = "error",
                    "an offered inbox automation event stays stored: {error}"
                );
            }
        }
        Ok(true)
    }

    pub(super) async fn fallback(&self, cwd: &str, epoch: u64) -> Result<(), BackendError> {
        let Some(linking) = self
            .deps
            .work_items
            .forges()
            .linking()
            .map(|forge| *forge.descriptor())
        else {
            return Ok(());
        };
        let sessions = session_reads::linked(&self.deps.store, AppId::MINICODE, None).await?;
        let mut targets: Vec<(String, Target)> = Vec::new();
        for session in sessions {
            let Some(item) = session.linked_work_item else {
                continue;
            };
            if session.archived || !same_project_path(&session.cwd, cwd) {
                continue;
            }
            let kind = match item.kind {
                LinkedKind::Issue => WorkItemKind::Issue,
                LinkedKind::Pr => WorkItemKind::Pr,
                LinkedKind::Unknown => continue,
            };
            let key = linked_key(&item.repo, kind, item.number);
            let target = Target {
                repo: item.repo,
                kind,
                number: item.number,
                cwd: session.cwd,
            };
            match targets.iter_mut().find(|(known, _)| *known == key) {
                Some((_, known)) => *known = target,
                None => targets.push((key, target)),
            }
        }
        let now = self.deps.clock.now_ms();
        let missing: Vec<(String, Target)> = {
            let mut state = lock(&self.state);
            let mut listed = HashSet::new();
            let mut found = Vec::new();
            for item in &state.items {
                let kind = match item.kind {
                    InboxKind::Issue => WorkItemKind::Issue,
                    InboxKind::Pr => WorkItemKind::Pr,
                    _ => continue,
                };
                if item.provider != linking.id {
                    continue;
                }
                let key = linked_key(&item.repo, kind, item.number);
                if targets.iter().any(|(target, _)| *target == key) && revision_ms(item).is_some() {
                    found.push((key.clone(), item.clone()));
                }
                listed.insert(key);
            }
            for (key, item) in found {
                upsert(&mut state.linked, key, item);
            }
            targets
                .into_iter()
                .filter(|(key, _)| {
                    !listed.contains(key)
                        && state
                            .fallback_at
                            .get(key)
                            .is_none_or(|at| now - at >= FALLBACK_REFRESH_MS)
                })
                .collect()
        };
        let next = AtomicUsize::new(0);
        let workers = missing.len().min(MAX_CONCURRENT_LOOKUPS);
        join_all((0..workers).map(|_| self.look_up(&linking, &missing, &next, cwd, epoch))).await;
        Ok(())
    }

    pub(super) async fn look_up(
        &self,
        forge: &ForgeDescriptor,
        missing: &[(String, Target)],
        next: &AtomicUsize,
        cwd: &str,
        epoch: u64,
    ) {
        let paced = self.deps.work_items.paced();
        while self.current(epoch) && paced.waiting(forge).is_none() {
            let Some((key, target)) = missing.get(next.fetch_add(1, Ordering::SeqCst)) else {
                return;
            };
            let lookup_cwd = if target.cwd.is_empty() {
                cwd.to_owned()
            } else {
                target.cwd.clone()
            };
            lock(&self.state)
                .fallback_at
                .insert(key.clone(), self.deps.clock.now_ms());
            let since = paced.generation(forge.id);
            let item = ItemRef {
                cwd: Some(lookup_cwd.clone()),
                repo: Some(target.repo.clone()),
                kind: Some(target.kind),
                number: Some(target.number),
            };
            match self.deps.work_items.item(forge.id, &item, true).await {
                Ok(mut found) => {
                    if self.current(epoch) && revision_ms(&found).is_some() {
                        found.provider = forge.id;
                        found.project_path = lookup_cwd;
                        upsert(&mut lock(&self.state).linked, key.clone(), found);
                    }
                }
                Err(failure) => {
                    if failure.limited().is_some() {
                        paced.record(forge.id, since, Outcome::of_error(&failure));
                    }
                }
            }
        }
    }
}
