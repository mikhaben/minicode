use super::*;

impl Op {
    pub(super) fn activate_locked(
        &self,
        account_id: String,
        id: String,
        running: Running,
        activation: Activation,
    ) -> BoxFuture<'_, Result<AccountMoveResult, AccountsError>> {
        async move {
            let pool = self.pool();
            let provider = self.provider;
            let mut record = pool.record(provider, &account_id).await?;
            if record.refresh_uncertain {
                return Err(conflict(
                    "reconnect_needed",
                    "This login needs to be reconnected before it can be activated",
                ));
            }
            existing_place(&pool.env, provider, &id).await?;
            let place = pool.label(provider, &id);
            if activation == Activation::EmptyOnly && self.holds_login(&id).await? {
                return Err(automatic_place_changed(&place));
            }
            if provider == Provider::Claude && record.kind == RecordKind::Token {
                return self.assign_token(record, &id, &place, running).await;
            }
            if provider == Provider::Claude && self.assigned(&id).await?.is_some() {
                let (held, _) = pool.places_state(provider, &record).await?;
                if held.contains(&id) {
                    return self.unshadow(&record, &id, running).await;
                }
            }
            let force = running.force(&place)?;
            let Some(mut credential) = pool.parked(provider, &record.id).await? else {
                if activation == Activation::EmptyOnly {
                    return Err(conflict("no_login", "The pool no longer holds the login"));
                }
                let (held, _) = pool.places_state(provider, &record).await?;
                if held.contains(&id) {
                    return Err(already_active(&place));
                }
                let Some(from) = held.into_iter().next() else {
                    return Err(conflict(
                        "no_login",
                        "This account holds no login; log in to it again",
                    ));
                };
                return self.move_locked(from, id, force).await;
            };
            let parked = parked_unreadable(record.id.clone());
            if !pool.slot(provider, &id).await?.accepts(&credential) {
                return Err(conflict(
                    "place_cannot_hold",
                    format!("{place} cannot hold this kind of login"),
                ));
            }
            if !id.starts_with('@') && !has_id_token(&credential).map_err(&parked)? {
                let refused = |reason: String| {
                    conflict(
                        "id_token_missing",
                        format!(
                            "This Codex login has no id_token and could not be refreshed for one \
                             ({reason}); nothing was written to {place}"
                        ),
                    )
                };
                let outcome = self
                    .ops
                    .inner
                    .refresh
                    .refresh_locked(&self.guard, provider, &record.id)
                    .await
                    .map_err(|error| refused(error.to_string()))?;
                match outcome {
                    RefreshOutcome::Refreshed => {}
                    RefreshOutcome::Declined => {
                        return Err(refused(
                            "Codex declined just now; try again later".to_owned(),
                        ));
                    }
                    RefreshOutcome::NotDue | RefreshOutcome::Failed => {
                        return Err(refused("it needs to be reconnected".to_owned()));
                    }
                }
                record = pool.record(provider, &account_id).await?;
                let Some(fresh) = pool.parked(provider, &record.id).await? else {
                    return Err(refused("Codex returned none".to_owned()));
                };
                if !has_id_token(&fresh).map_err(&parked)? {
                    return Err(refused("Codex returned none".to_owned()));
                }
                credential = fresh;
            }
            self.stop(&id, force).await?;
            let mut displaced = None;
            if self.assigned(&id).await?.is_some() {
                displaced = Some(self.park_locked(&id, force).await?);
            }
            let current = pool.slot(provider, &id).await?.read().await?;
            if let Some(current) = current {
                if activation == Activation::EmptyOnly {
                    return Err(automatic_place_changed(&place));
                }
                let current = current
                    .secrets()
                    .map_err(AccountsError::from)
                    .map_err(in_place(&place))?;
                if current
                    == credential
                        .secrets()
                        .map_err(AccountsError::from)
                        .map_err(&parked)?
                {
                    return Err(already_active(&place));
                }
                displaced = Some(self.park_locked(&id, force).await?);
            }
            if displaced.as_ref().is_some_and(|view| view.id == record.id) {
                record = pool.record(provider, &account_id).await?;
                let Some(newer) = pool.parked(provider, &record.id).await? else {
                    return Err(conflict(
                        "no_login",
                        "This account holds no login; log in to it again",
                    ));
                };
                if !pool.slot(provider, &id).await?.accepts(&newer) {
                    return Err(conflict(
                        "place_cannot_hold",
                        format!("{place} cannot hold this kind of login"),
                    ));
                }
                if !id.starts_with('@') && !has_id_token(&newer).map_err(&parked)? {
                    return Err(conflict(
                        "id_token_missing",
                        format!(
                            "The newer Codex login just parked from {place} has no id_token; \
                             nothing was written there"
                        ),
                    ));
                }
                credential = newer;
            }
            let note = match &displaced {
                Some(view) => format!(" Its previous login is parked as {}.", view.id),
                None => String::new(),
            };
            let target = pool.slot(provider, &id).await?;
            if target.read().await?.is_some() {
                return Err(conflict(
                    "place_holds_login",
                    format!("{place} still holds a second login; park it first.{note}"),
                ));
            }
            let backup_id =
                backup(&pool.env, provider, &id, target.as_ref(), "activate", &[]).await?;
            let written = self
                .write_login(
                    target.as_ref(),
                    &mut record,
                    &credential,
                    &id,
                    (activation == Activation::Switch).then_some(force),
                    &mut displaced,
                )
                .await;
            if let Err(error) = written {
                let mut cleanup = String::new();
                if !matches!(error, AccountsError::SlotChanged { .. }) {
                    cleanup = self
                        .undo_write(target.as_ref(), &record.id, &credential, &id)
                        .await;
                }
                return Err(annotated(
                    error,
                    format!("Backup of {place}: {backup_id}.{note}{cleanup}"),
                ));
            }
            Ok(AccountMoveResult {
                displaced,
                backup_id,
            })
        }
        .boxed()
    }

    pub(super) async fn undo_write(
        &self,
        target: &dyn LoginSlot,
        account_id: &str,
        credential: &Credential,
        id: &str,
    ) -> String {
        let pool = self.pool();
        let place = pool.label(self.provider, id);
        let kept = match pool.parked(self.provider, account_id).await {
            Ok(Some(pooled)) if pooled.secrets().ok() == credential.secrets().ok() => None,
            Ok(Some(_)) => Some("the pool now holds another login of this account".to_owned()),
            Ok(None) => Some("the pool no longer holds it".to_owned()),
            Err(read) => Some(format!("the pool's copy can't be read ({read})")),
        };
        if let Some(reason) = kept {
            return format!(
                " {place} keeps the written login, since {reason}; the operation stays pending \
                 until reconciliation settles it."
            );
        }
        let held = match target.read().await {
            Ok(Some(held)) => held,
            Ok(None) => return String::new(),
            Err(read) => {
                return format!(
                    " {place} can't be read again ({read}), so it was left as it is; the \
                     operation stays pending until reconciliation settles it."
                );
            }
        };
        if held.secrets().ok() != credential.secrets().ok() {
            return format!(
                " {place} now holds another login, which was left as it is; the operation stays \
                 pending until reconciliation settles it."
            );
        }
        let cleared = async {
            self.note_cleared(id, Some(account_id), credential).await?;
            Ok::<(), AccountsError>(target.clear(Some(credential)).await?)
        }
        .await;
        match cleared {
            Ok(()) => String::new(),
            Err(clear) => format!(" Clearing {place} also failed ({clear}); it may hold a copy."),
        }
    }

    pub(super) async fn write_login(
        &self,
        target: &dyn LoginSlot,
        record: &mut Record,
        credential: &Credential,
        id: &str,
        switch_force: Option<bool>,
        displaced: &mut Option<AccountView>,
    ) -> Result<(), AccountsError> {
        let pool = self.pool();
        let provider = self.provider;
        if record.refresh_uncertain {
            return Err(conflict(
                "reconnect_needed",
                "This login needs to be reconnected before it can be activated",
            ));
        }
        let place = &pool.label(provider, id);
        let parked = parked_unreadable(record.id.clone());
        let secrets = credential
            .secrets()
            .map_err(AccountsError::from)
            .map_err(&parked)?;
        let written = Written {
            place_id: id.to_owned(),
            account_id: record.id.clone(),
            fingerprint: credential.fingerprint().map_err(&parked)?,
        };
        self.note(written.entry()).await?;
        let written_to_slot = if switch_force.is_some() {
            target.write_switched(credential).await
        } else {
            target.write(credential, Some(None)).await
        }
        .map_err(AccountsError::from);
        match (written_to_slot, switch_force) {
            (Err(AccountsError::SlotChanged { .. }), Some(force)) => {
                let newer = target.read().await?;
                let same = match &newer {
                    Some(newer) => {
                        newer
                            .secrets()
                            .map_err(AccountsError::from)
                            .map_err(in_place(place))?
                            == secrets
                    }
                    None => false,
                };
                if !same {
                    if newer.is_some() {
                        *displaced = Some(self.park_locked(id, force).await?);
                    }
                    self.note(written.entry()).await?;
                    target.write_switched(credential).await?;
                }
            }
            (other, _) => other?,
        }
        let _ = tokio::task::spawn_blocking(|| testing::pause(AFTER_WRITE)).await;
        let read_back = target.read().await?;
        let landed = match &read_back {
            Some(read_back) => {
                read_back
                    .secrets()
                    .map_err(AccountsError::from)
                    .map_err(in_place(place))?
                    == secrets
            }
            None => false,
        };
        if !landed {
            return Err(AccountsError::PlaceUnreadable {
                message: format!("{place} did not read back the login after the write"),
            });
        }
        if id.starts_with('@') {
            let shell = shell_of(credential).map_err(&parked)?;
            pool.put_secret(provider, &record.id, SecretSlot::Shell, shell.as_ref())
                .await?;
            if let (Credential::ClaudeOauth { .. }, Some(access), Some(refresh)) =
                (credential, &secrets.access, &secrets.refresh)
            {
                for mut other in pool.records(provider).await? {
                    if other.id != record.id
                        && other.harness_marks.iter().any(|mark| mark.place_id == id)
                    {
                        other.harness_marks.retain(|mark| mark.place_id != id);
                        pool.store.save(&other).await?;
                    }
                }
                record.harness_marks.retain(|mark| mark.place_id != id);
                record.harness_marks.push(HarnessMark {
                    place_id: id.to_owned(),
                    access_sha: token_digest(access),
                    refresh_sha: token_digest(refresh),
                });
                pool.store.save(record).await?;
            }
        } else {
            pool.store
                .clear_secret(provider, &record.id, SecretSlot::Shell)
                .await?;
        }
        if record.kind == RecordKind::Oauth {
            record.op_id = Some(self.id()?.0);
            pool.store.save(record).await?;
            pool.store
                .write_secret(provider, &record.id, SecretSlot::Tracked, credential)
                .await?;
            pool.store
                .clear_secret(provider, &record.id, SecretSlot::Credential)
                .await?;
            record.op_id = Some(self.id()?.0);
        }
        record.parked_at = None;
        pool.store.save(record).await
    }

    pub(super) async fn unshadow(
        &self,
        record: &Record,
        id: &str,
        running: Running,
    ) -> Result<AccountMoveResult, AccountsError> {
        let pool = self.pool();
        self.settle(id, running).await?;
        let target = pool.slot(self.provider, id).await?;
        let backup_id = backup(
            &pool.env,
            self.provider,
            id,
            target.as_ref(),
            "activate",
            &[&record.id],
        )
        .await?;
        Ok(AccountMoveResult {
            displaced: self.unassign(id).await?,
            backup_id,
        })
    }

    pub(super) async fn assign_token(
        &self,
        mut record: Record,
        id: &str,
        place: &str,
        running: Running,
    ) -> Result<AccountMoveResult, AccountsError> {
        let pool = self.pool();
        if id.starts_with('@') {
            return Err(conflict(
                "place_cannot_hold",
                format!("{place} cannot hold this kind of login"),
            ));
        }
        if record.token_place_ids.iter().any(|p| p == id) {
            return Err(already_active(place));
        }
        self.settle(id, running).await?;
        let target = pool.slot(self.provider, id).await?;
        let mut holders = Vec::new();
        if let Ok(Some(login)) = target.read().await {
            for other in pool.records(self.provider).await? {
                if matches(&other, &login).unwrap_or(false) {
                    holders.push(other.id);
                }
            }
        }
        let holders: Vec<&str> = holders.iter().map(String::as_str).collect();
        let backup_id = backup(
            &pool.env,
            self.provider,
            id,
            target.as_ref(),
            "activate",
            &holders,
        )
        .await?;
        let displaced = self.unassign(id).await?;
        record.token_place_ids.push(id.to_owned());
        record.parked_at = None;
        pool.store.save(&record).await?;
        Ok(AccountMoveResult {
            displaced,
            backup_id,
        })
    }

    pub(super) fn move_locked(
        &self,
        from: String,
        to: String,
        force: bool,
    ) -> BoxFuture<'_, Result<AccountMoveResult, AccountsError>> {
        async move {
            let pool = self.pool();
            let provider = self.provider;
            if from == to {
                return Err(AccountsError::BadInput {
                    message: "Pick another folder to move this login to".to_owned(),
                });
            }
            existing_place(&pool.env, provider, &from).await?;
            existing_place(&pool.env, provider, &to).await?;
            if self.assigned(&from).await?.is_some() {
                return Err(conflict(
                    "token_assigned",
                    format!(
                        "A setup token is assigned to {}; use the folder's own login there, or \
                         park the token, before moving its login",
                        pool.label(provider, &from)
                    ),
                ));
            }
            self.stop(&from, force).await?;
            self.stop(&to, force).await?;
            let to_label = pool.label(provider, &to);
            let destination = pool.slot(provider, &to).await?;
            if let Some(occupant) = destination.read().await? {
                let unreadable = in_place(&to_label);
                require_identity(&occupant, &to_label, !to.starts_with('@'))
                    .map_err(&unreadable)?;
                guard_login(pool, provider, &occupant, &to).map_err(&unreadable)?;
            }
            let from_label = pool.label(provider, &from);
            let source = pool.slot(provider, &from).await?;
            let login = source.read().await?;
            if let Some(login) = &login {
                guard_login(pool, provider, login, &from).map_err(in_place(&from_label))?;
            }
            if let Some(current) = source.read().await?
                && !destination.accepts(&current)
            {
                return Err(conflict(
                    "place_cannot_hold",
                    format!("{to_label} cannot hold this login"),
                ));
            }
            let parked = self.park_locked(&from, force).await?;
            match self
                .activate_locked(
                    parked.id.clone(),
                    to,
                    Running::stop_if(force),
                    Activation::Switch,
                )
                .await
            {
                Ok(moved) => Ok(moved),
                Err(error) => {
                    let state = match pool.parked(provider, &parked.id).await {
                        Ok(Some(_)) => {
                            format!("The login from {from_label} stays parked as {}", parked.id)
                        }
                        Ok(None) => format!(
                            "The login from {from_label} is no longer parked as {}; {to_label} \
                             may hold it",
                            parked.id
                        ),
                        Err(read) => format!(
                            "Where the login from {from_label} is now is unknown: its parked \
                             copy as {} can't be read ({read})",
                            parked.id
                        ),
                    };
                    Err(annotated(error, state))
                }
            }
        }
        .boxed()
    }
}
