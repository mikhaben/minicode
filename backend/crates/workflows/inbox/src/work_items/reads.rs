use super::*;

impl WorkItems {
    pub(super) async fn unread(
        &self,
        forge: &dyn Forge,
        source: &dyn WorkItemSource,
    ) -> Option<HashMap<String, Thread>> {
        let descriptor = forge.descriptor();
        if !descriptor.caps.notifications {
            return None;
        }
        let _gate = self.inner.notifications.lock().await;
        let now = self.inner.clock.now_ms();
        if let Some((threads, at)) = self.cache().notifications.get(&descriptor.id)
            && now.saturating_sub(*at) < NOTIFICATIONS_FRESH_MS
        {
            return threads.clone();
        }
        let generation = self.cache().generation;
        let threads = match source.unread_threads().await {
            Ok(threads) => {
                let threads = threads
                    .into_iter()
                    .map(|thread| {
                        (
                            lookup_key(&thread.repo, thread.kind.as_str(), thread.number),
                            Thread {
                                updated_ms: parse_timestamp_ms(&thread.updated_at),
                                id: thread.id,
                            },
                        )
                    })
                    .collect::<HashMap<_, _>>();
                self.settle_holds(descriptor.id, &threads);
                Some(threads)
            }
            Err(error) => {
                tracing::warn!(
                    event = "inbox.notifications",
                    subsystem = "inbox",
                    outcome = "error",
                    error_kind = %error.error().cause(),
                    forge = descriptor.id.as_str(),
                    "{}'s unread notifications could not be read: {}",
                    descriptor.label,
                    error.error().message
                );
                None
            }
        };
        let mut cache = self.cache();
        if cache.generation == generation {
            cache
                .notifications
                .insert(descriptor.id, (threads.clone(), self.inner.clock.now_ms()));
        }
        threads
    }

    pub(crate) fn hold_reads(&self, provider: ForgeId, ids: &[String]) -> ForgeResult<Vec<String>> {
        self.forge(provider, "notifications", |caps| caps.notifications)?;
        let mut unique: Vec<String> = Vec::new();
        for id in ids {
            if !unique.contains(id) {
                unique.push(id.clone());
            }
        }
        if unique.len() > MAX_MARK_READ {
            let exceeded = LimitExceeded {
                name: "max_inbox_mark_read",
                limit: MAX_MARK_READ as u64,
                actual: unique.len() as u64,
            };
            return Err(BackendError::limit(
                exceeded,
                "Too many notification threads to mark read:",
            )
            .into());
        }
        let known: HashMap<String, Option<i64>> = match self.cache().notifications.get(&provider) {
            Some((Some(threads), _)) => threads
                .values()
                .map(|thread| (thread.id.clone(), thread.updated_ms))
                .collect(),
            _ => HashMap::new(),
        };
        let mut reads = self.reads();
        let held = reads.entry(provider).or_default();
        for id in &unique {
            held.insert(
                id.clone(),
                Held {
                    read_at: None,
                    updated_ms: known.get(id).copied().flatten(),
                },
            );
        }
        Ok(unique)
    }

    pub(crate) async fn mark_read(
        &self,
        provider: ForgeId,
        ids: &[String],
    ) -> Vec<(String, ForgeError)> {
        let mut running = RunningReads {
            work_items: self,
            provider,
            ids,
            settled: false,
        };
        let (forge, source) = match self.forge(provider, "notifications", |caps| caps.notifications)
        {
            Ok(found) => found,
            Err(error) => return ids.iter().map(|id| (id.clone(), error.clone())).collect(),
        };
        let paced = &self.inner.paced;
        let descriptor = forge.descriptor();
        let results = join_all(ids.iter().map(|id| async move {
            let lease = paced.lease(descriptor).await?;
            let marked = source.mark_thread_read(id).await;
            if let Err(error) = &marked
                && matches!(
                    error,
                    ForgeError::RateLimited { .. } | ForgeError::CredentialsInvalid(_)
                )
            {
                paced.record(provider, lease.generation(), Outcome::of_error(error));
            }
            marked
        }))
        .await;
        let now = self.inner.clock.now_ms();
        let mut failed = Vec::new();
        let mut reads = self.reads();
        let held = reads.entry(provider).or_default();
        running.settled = true;
        for (id, result) in ids.iter().zip(results) {
            match result {
                Ok(()) => {
                    held.entry(id.clone())
                        .or_insert(Held {
                            read_at: None,
                            updated_ms: None,
                        })
                        .read_at = Some(now);
                }
                Err(error) => {
                    held.remove(id);
                    failed.push((id.clone(), error));
                }
            }
        }
        failed
    }

    pub(super) fn settle_holds(&self, provider: ForgeId, threads: &HashMap<String, Thread>) {
        let now = self.inner.clock.now_ms();
        let mut reads = self.reads();
        let Some(held) = reads.get_mut(&provider) else {
            return;
        };
        let unread: HashMap<&str, Option<i64>> = threads
            .values()
            .map(|thread| (thread.id.as_str(), thread.updated_ms))
            .collect();
        held.retain(|id, hold| {
            let Some(read_at) = hold.read_at else {
                return true;
            };
            let Some(updated_ms) = unread.get(id.as_str()) else {
                return false;
            };
            let newer = matches!((updated_ms, hold.updated_ms), (Some(now_at), Some(then)) if now_at > &then);
            !newer && now.saturating_sub(read_at) < READ_HOLD_MS
        });
    }

    pub(crate) fn held_read(&self, provider: ForgeId, id: &str) -> bool {
        let now = self.inner.clock.now_ms();
        self.reads()
            .get(&provider)
            .and_then(|held| held.get(id))
            .is_some_and(|hold| {
                hold.read_at
                    .is_none_or(|at| now.saturating_sub(at) < READ_HOLD_MS)
            })
    }

    pub(crate) fn settle(&self, items: &mut [InboxItem]) {
        for item in items {
            if item
                .notification_id
                .as_deref()
                .is_some_and(|id| self.held_read(item.provider, id))
            {
                item.unread = Some(false);
                item.notification_id = None;
            }
        }
    }
}
