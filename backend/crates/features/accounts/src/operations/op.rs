use super::*;

impl Op {
    pub(super) fn pool(&self) -> &Pool {
        &self.ops.inner.pool
    }

    pub(super) fn state(&self) -> MutexGuard<'_, OpState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn id(&self) -> Result<OpId, AccountsError> {
        self.state().id.clone().ok_or_else(|| {
            AccountsError::Backend(BackendError::new(
                ErrorCode::Internal,
                "an account operation wrote before its intent was journaled",
            ))
        })
    }

    pub(super) async fn begin(&self, place_ids: &[String]) -> Result<(), AccountsError> {
        let pool = self.pool();
        let mut places = Vec::new();
        let mut paths: Vec<PathBuf> = Vec::new();
        for id in place_ids {
            let path = place_path(&pool.env, self.provider, id)?;
            if !paths.contains(&path) {
                places.push(JournalPlace {
                    place_id: id.clone(),
                    path: path.to_string_lossy().into_owned(),
                });
                paths.push(path);
            }
        }
        let reconciler = &self.ops.inner.reconciler;
        for (place, path) in places.iter().zip(&paths) {
            let folder = canonical_folder(&pool.env, path)?;
            if reconciler.fences_folder(&folder) {
                return Err(conflict(
                    "recovery_pending",
                    format!(
                        "{} has an account operation pending recovery; it can change again once \
                         that is settled",
                        pool.label(self.provider, &place.place_id)
                    ),
                ));
            }
        }
        let id = pool
            .journal
            .begin(self.kind, self.provider, &places)
            .await?;
        self.state().id = Some(id.clone());
        self.state().places = place_ids.to_vec();
        self.ops
            .invalidate_usage(self.provider, place_ids, true)
            .await;
        if !paths.is_empty() {
            let fence = pool.occupancy.leases().fence(&paths).await?;
            self.ops.inner.reconciler.retain(&id, fence);
        }
        Ok(())
    }

    pub(super) async fn note(&self, entry: JournalEntry) -> Result<(), AccountsError> {
        let id = self.id()?;
        self.state().wrote = true;
        self.pool().journal.note(&id, entry).await
    }

    pub(super) async fn note_cleared(
        &self,
        id: &str,
        account_id: Option<&str>,
        credential: &Credential,
    ) -> Result<(), AccountsError> {
        self.note(JournalEntry::Cleared {
            place_id: id.to_owned(),
            account_id: account_id.map(str::to_owned),
            fingerprint: credential.fingerprint()?,
        })
        .await
    }

    pub(super) async fn stop(&self, id: &str, force: bool) -> Result<(), AccountsError> {
        let path = place_path(&self.pool().env, self.provider, id)?;
        self.pool().occupancy.stop(&[path], force).await
    }

    pub(super) async fn settle(&self, id: &str, running: Running) -> Result<(), AccountsError> {
        match running {
            Running::Keep => Ok(()),
            Running::Refuse | Running::Stop => self.stop(id, running == Running::Stop).await,
        }
    }

    pub(super) async fn assigned(&self, id: &str) -> Result<Option<Record>, AccountsError> {
        if self.provider != Provider::Claude {
            return Ok(None);
        }
        Ok(self
            .pool()
            .records(self.provider)
            .await?
            .into_iter()
            .find(|record| {
                record.kind == RecordKind::Token && record.token_place_ids.iter().any(|p| p == id)
            }))
    }

    pub(super) async fn activate_account(
        &self,
        account_id: String,
        place_id: String,
        running: Running,
        activation: Activation,
    ) -> Result<AccountMoveResult, AccountsError> {
        self.state().wait_for_finish = true;
        self.state().activation_target = Some((account_id.clone(), place_id.clone()));
        let pool = self.pool();
        let provider = self.provider;
        let record = pool.record(provider, &account_id).await?;
        if record.refresh_uncertain {
            return Err(conflict(
                "reconnect_needed",
                "This login needs to be reconnected before it can be activated",
            ));
        }
        let mut affected = vec![place_id.clone()];
        if pool.parked(provider, &record.id).await?.is_none() {
            let (held, _) = pool.places_state(provider, &record).await?;
            affected.extend(held);
        }
        self.begin(&affected).await?;
        if provider == Provider::Opencode {
            existing_place(&pool.env, provider, &place_id).await?;
            let force = running.force(&pool.label(provider, &place_id))?;
            return self.opencode_activate(record, force, activation).await;
        }
        self.activate_locked(account_id, place_id, running, activation)
            .await
    }

    pub(super) async fn holds_login(&self, id: &str) -> Result<bool, AccountsError> {
        if self.provider == Provider::Opencode {
            return self.opencode_holds_key().await;
        }
        let target = self.pool().slot(self.provider, id).await?;
        Ok(target.occupied().await? || self.assigned(id).await?.is_some())
    }

    pub(super) async fn save_signed_in(
        &self,
        credential: &Credential,
    ) -> Result<Adopted, AccountsError> {
        let pool = self.pool();
        let mut record = new_record(
            uuid::Uuid::new_v4().to_string(),
            self.provider,
            credential,
            pool.now(),
        )?;
        record.parked_at = Some(pool.now());
        self.note(JournalEntry::Parked {
            account_id: record.id.clone(),
        })
        .await?;
        pool.put_secret(
            self.provider,
            &record.id,
            SecretSlot::Credential,
            Some(credential),
        )
        .await?;
        let _ = tokio::task::spawn_blocking(|| testing::pause(AFTER_SIGNIN_SECRET)).await;
        pool.store.save(&record).await?;
        Ok(Adopted {
            account_id: record.id,
            reason: None,
            error: None,
        })
    }

    pub(super) async fn replace_pooled(
        &self,
        mut record: Record,
        credential: &Credential,
        was_active: bool,
        reason: Option<&'static str>,
    ) -> Result<Adopted, AccountsError> {
        let pool = self.pool();
        let provider = self.provider;
        let previous = match pool.parked(provider, &record.id).await? {
            Some(previous) => previous.fingerprint()?,
            None => Fingerprint {
                access_sha: None,
                refresh_sha: None,
            },
        };
        self.note(JournalEntry::Refreshing {
            account_id: record.id.clone(),
            fingerprint: previous,
        })
        .await?;
        pool.put_secret(
            provider,
            &record.id,
            SecretSlot::Credential,
            Some(credential),
        )
        .await?;
        let _ = tokio::task::spawn_blocking(|| testing::pause(AFTER_SIGNIN_SECRET)).await;
        if was_active {
            pool.put_secret(provider, &record.id, SecretSlot::Tracked, None)
                .await?;
            record.parked_at = Some(pool.now());
        }
        signed_in(&mut record, credential, pool.now())?;
        pool.store.save(&record).await?;
        Ok(Adopted {
            account_id: record.id,
            reason: reason.map(str::to_owned),
            error: None,
        })
    }

    pub(super) async fn repair(
        &self,
        mut record: Record,
        credential: &Credential,
        held: &[String],
    ) -> Result<Adopted, AccountsError> {
        let pool = self.pool();
        let provider = self.provider;
        pool.put_secret(provider, &record.id, SecretSlot::Tracked, Some(credential))
            .await?;
        let _ = tokio::task::spawn_blocking(|| testing::pause(AFTER_SIGNIN_SECRET)).await;
        let mut repaired = false;
        for id in held {
            let target = pool.slot(provider, id).await?;
            let current = target.read().await?;
            let Some(current) = current.filter(|_| target.accepts(credential)) else {
                continue;
            };
            backup(
                &pool.env,
                provider,
                id,
                target.as_ref(),
                "signin",
                &[&record.id],
            )
            .await?;
            self.note(JournalEntry::Written {
                place_id: id.clone(),
                account_id: record.id.clone(),
                fingerprint: credential.fingerprint()?,
                replaces: Some(current.fingerprint()?),
            })
            .await?;
            let _ = tokio::task::spawn_blocking(|| testing::pause(AFTER_SIGNIN_WRITTEN)).await;
            repaired |= self.replace_login(id, &record, credential).await?;
            let _ = tokio::task::spawn_blocking(|| testing::pause(AFTER_SIGNIN_SLOT)).await;
        }
        if !repaired {
            return self
                .replace_pooled(record, credential, true, Some("place_changed"))
                .await;
        }
        signed_in(&mut record, credential, pool.now())?;
        record.parked_at = None;
        record.op_id = Some(self.id()?.0);
        pool.store.save(&record).await?;
        Ok(Adopted {
            account_id: record.id,
            reason: None,
            error: None,
        })
    }

    pub(super) async fn replace_login(
        &self,
        id: &str,
        expected: &Record,
        credential: &Credential,
    ) -> Result<bool, AccountsError> {
        let pool = self.pool();
        let place = pool.label(self.provider, id);
        let target = pool.slot(self.provider, id).await?;
        let current = target.read().await.map_err(AccountsError::from)?;
        let same = match &current {
            Some(current) => matches(expected, current).map_err(in_place(&place))?,
            None => false,
        };
        if !same {
            return Ok(false);
        }
        match target.write(credential, Some(current.as_ref())).await {
            Ok(()) => {}
            Err(minicode_harness::api::accounts::SlotError::SlotChanged { .. }) => {
                return Ok(false);
            }
            Err(error) => return Err(error.into()),
        }
        let landed = target
            .read()
            .await?
            .map(|read| read.secrets())
            .transpose()
            .map_err(AccountsError::from)?
            == Some(credential.secrets()?);
        if !landed {
            return Err(AccountsError::PlaceUnreadable {
                message: format!("{place} did not read back the login after the write"),
            });
        }
        Ok(true)
    }

    pub(super) async fn unassign(&self, id: &str) -> Result<Option<AccountView>, AccountsError> {
        let pool = self.pool();
        let Some(mut token) = self.assigned(id).await? else {
            return Ok(None);
        };
        token.token_place_ids.retain(|place| place != id);
        if token.token_place_ids.is_empty() {
            token.parked_at = Some(pool.now());
        }
        pool.store.save(&token).await?;
        Ok(Some(pool.view(self.provider, &token).await?))
    }

    pub(super) async fn park_locked(
        &self,
        id: &str,
        force: bool,
    ) -> Result<AccountView, AccountsError> {
        let pool = self.pool();
        let provider = self.provider;
        existing_place(&pool.env, provider, id).await?;
        self.stop(id, force).await?;
        if let Some(token) = self.unassign(id).await? {
            return Ok(token);
        }
        let place = pool.label(provider, id);
        let unreadable = in_place(&place);
        let target = pool.slot(provider, id).await?;
        let Some(initial) = target.read().await? else {
            return Err(conflict("no_login", format!("No login to park in {place}")));
        };
        let mut credential = initial;
        if provider == Provider::Antigravity
            && matches!(credential, Credential::AntigravityOauth { .. })
            && credential.identity_key().ok().flatten().is_none()
        {
            credential =
                crate::oauth::google::ensure_google_identity(&pool.env, credential, true).await;
        }
        require_identity(&credential, &place, !id.starts_with('@')).map_err(&unreadable)?;
        guard_login(pool, provider, &credential, id).map_err(&unreadable)?;
        let pooled = pool.records(provider).await?;
        let key = credential
            .identity_key()
            .map_err(AccountsError::from)
            .map_err(&unreadable)?;
        let mut previous = None;
        if let Some(key) = &key {
            previous = pooled
                .iter()
                .find(|record| record.kind == RecordKind::Oauth && &record.identity_key == key)
                .cloned();
        }
        if previous.is_none() {
            for record in &pooled {
                if matches(record, &credential).map_err(&unreadable)? {
                    previous = Some(record.clone());
                    break;
                }
            }
        }
        let (previous_parked, shell) = match &previous {
            Some(record) => (
                pool.parked(provider, &record.id).await?,
                pool.store
                    .read_secret(provider, &record.id, SecretSlot::Shell)
                    .await?,
            ),
            None => (None, None),
        };
        let mut record = match &previous {
            Some(record) => record.clone(),
            None => new_record(
                uuid::Uuid::new_v4().to_string(),
                provider,
                &credential,
                pool.now(),
            )
            .map_err(&unreadable)?,
        };
        if let Some(key) = &key {
            record.identity_key = key.clone();
        }
        let op_id = self.id()?;
        let stored = |raw: &Credential| -> Result<Credential, AccountsError> {
            if let Some(shell) = &shell
                && id.starts_with('@')
                && shell.identity_key().ok().flatten()
                    == raw
                        .identity_key()
                        .map_err(AccountsError::from)
                        .map_err(&unreadable)?
            {
                return merge_shell(shell, raw).map_err(&unreadable);
            }
            Ok(raw.clone())
        };
        let original_custody = (record.refresh_uncertain, record.refresh_retried);
        let take = |record: &mut Record, raw: &Credential| -> Result<Credential, AccountsError> {
            record.identity = raw
                .identity()
                .map_err(&unreadable)?
                .or(record.identity.take());
            record.expires_at = raw
                .expires_at()
                .map_err(AccountsError::from)
                .map_err(&unreadable)?;
            if record.kind == RecordKind::Oauth {
                (record.refresh_uncertain, record.refresh_retried) = original_custody;
                let refresh = raw.secrets().map_err(AccountsError::from)?.refresh;
                let previous_refresh = previous_parked
                    .as_ref()
                    .map(Credential::secrets)
                    .transpose()
                    .map_err(AccountsError::from)?
                    .and_then(|secrets| secrets.refresh);
                if refresh.is_some() && previous_refresh.is_some() && refresh != previous_refresh {
                    record.refresh_uncertain = false;
                    record.refresh_retried = false;
                }
                record.op_id = Some(op_id.0.clone());
            }
            stored(raw)
        };
        let mut pool_credential = previous_parked.clone();
        if record.kind == RecordKind::Oauth || pool_credential.is_none() {
            pool_credential = Some(take(&mut record, &credential)?);
        }
        record.parked_at = Some(pool.now());
        let backup_id = backup(
            &pool.env,
            provider,
            id,
            target.as_ref(),
            "park",
            &[&record.id],
        )
        .await?;
        if let (Some(previous), Some(parked)) = (&previous, &previous_parked)
            && previous.kind == RecordKind::Oauth
        {
            let bytes = serde_json::to_vec_pretty(parked).map_err(|_| AccountsError::Encode {
                what: format!("the pool credential of account {}", previous.id),
            })?;
            pool.store
                .write_backup_file(provider, &backup_id, "pool-credential.json", bytes)
                .await?;
        }
        pool.save_parked(&record, pool_credential.as_ref()).await?;
        pool.store
            .clear_secret(provider, &record.id, SecretSlot::Tracked)
            .await?;
        if record.kind == RecordKind::Oauth {
            let newer = target.read().await.map_err(|error| {
                annotated(
                    error.into(),
                    format!(
                        "Could not read {place} again before clearing it; nothing was cleared. \
                         The pool kept a copy as {}, which the next sweep drops while {place} \
                         still holds the login",
                        record.id
                    ),
                )
            })?;
            if let Some(newer) = newer
                && newer
                    .identity_key()
                    .map_err(AccountsError::from)
                    .map_err(&unreadable)?
                    == key
                && newer
                    .secrets()
                    .map_err(AccountsError::from)
                    .map_err(&unreadable)?
                    != credential
                        .secrets()
                        .map_err(AccountsError::from)
                        .map_err(&unreadable)?
            {
                let saved = take(&mut record, &newer)?;
                pool.save_parked(&record, Some(&saved)).await?;
                credential = newer;
            }
        }
        let cleared = async {
            self.note_cleared(id, Some(&record.id), &credential).await?;
            match target
                .clear(Some(&credential))
                .await
                .map_err(AccountsError::from)
            {
                Err(AccountsError::SlotChanged { path }) => {
                    let newer = target.read().await?;
                    let same = match &newer {
                        Some(newer) => {
                            newer
                                .identity_key()
                                .map_err(AccountsError::from)
                                .map_err(&unreadable)?
                                == key
                        }
                        None => false,
                    };
                    let Some(newer) = newer.filter(|_| same) else {
                        return Err(AccountsError::SlotChanged { path });
                    };
                    let saved = take(&mut record, &newer)?;
                    pool.save_parked(&record, Some(&saved)).await?;
                    credential = newer;
                    self.note_cleared(id, Some(&record.id), &credential).await?;
                    Ok(target.clear(Some(&credential)).await?)
                }
                other => other,
            }
        }
        .await;
        if let Err(error) = cleared {
            let current = match target.read().await {
                Ok(current) => current,
                Err(read) => {
                    return Err(annotated(
                        error,
                        format!(
                            "Could not clear {place}; its state is unknown ({read}). The login is \
                             parked as {} and backed up as {backup_id}",
                            record.id
                        ),
                    ));
                }
            };
            let still_held = match &current {
                Some(current) => current.secrets().ok() == credential.secrets().ok(),
                None => false,
            };
            let older = match (&previous, &previous_parked) {
                (Some(previous), Some(parked)) if previous.kind == RecordKind::Oauth => {
                    parked.secrets().ok() != credential.secrets().ok()
                }
                _ => false,
            };
            if still_held && !older {
                match &previous {
                    Some(previous) => {
                        pool.save_parked(previous, previous_parked.as_ref()).await?;
                    }
                    None => {
                        pool.store
                            .clear_secret(provider, &record.id, SecretSlot::Credential)
                            .await?;
                        pool.store.remove(provider, &record.id).await?;
                    }
                }
                return Err(annotated(
                    error,
                    format!("Could not clear {place}. Nothing was parked; backup {backup_id}"),
                ));
            }
            if still_held {
                return Err(annotated(
                    error,
                    format!(
                        "Could not clear {place}. Its newer login is parked as {} in place of \
                         the older one, and {place} still holds it too; backup {backup_id}",
                        record.id
                    ),
                ));
            }
            return Err(annotated(
                error,
                format!("Parked as {} but {place} was not fully cleared", record.id),
            ));
        }
        let _ = tokio::task::spawn_blocking(|| testing::pause(AFTER_CLEAR)).await;
        if id.starts_with('@') && !record.harness_marks.is_empty() {
            record.harness_marks.retain(|mark| mark.place_id != id);
            pool.store.save(&record).await?;
        }
        if record.kind == RecordKind::Oauth
            && let Some(key) = key
        {
            self.state().cleared.push(Cleared {
                place_id: id.to_owned(),
                identity_key: key,
                op_id: op_id.clone(),
            });
        }
        let held = match record.kind {
            RecordKind::Token | RecordKind::Key => pool.places_state(provider, &record).await?.0,
            RecordKind::Oauth => Vec::new(),
        };
        Ok(account_view(
            &record,
            held,
            pool_credential.is_some(),
            record.identity.clone(),
            record.expires_at,
        ))
    }
}
