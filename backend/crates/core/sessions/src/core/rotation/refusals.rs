use super::*;

impl SessionCore {
    pub(in crate::core) async fn refuse(&mut self, id: &str) -> Result<(), SessionError> {
        self.load_refusals().await?;
        let refusal = Refusal {
            run_id: self
                .state
                .sessions
                .get(id)
                .and_then(|state| state.value.run_id.clone()),
            credential: self
                .runtime
                .get(id)
                .and_then(|runtime| runtime.process.as_ref())
                .and_then(|process| process.login.credential.clone()),
            at: Some(self.clock.now_ms()),
            superseded: false,
        };
        self.save_refusal(id, Some(refusal)).await
    }

    async fn load_refusals(&mut self) -> Result<(), SessionError> {
        if self.rotations.refusals_loaded {
            return Ok(());
        }
        let saved = SessionStore::read(&self.store, |conn| {
            let mut stmt = conn.prepare("SELECT id FROM sessions WHERE archived = 0 AND json_valid(body) AND json_type(body, '$.rotationRefusal') = 'object' ORDER BY id")?;
            let ids = stmt.query_map([], |row| row.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
            ids.into_iter().map(|id| Ok((id.clone(), read_refusal(conn, &id)?))).collect::<Result<Vec<_>, SessionError>>()
        })
        .await?;
        for (id, refusal) in saved {
            if let Some(refusal) = refusal {
                self.rotations.refused.entry(id).or_insert(refusal);
            }
        }
        self.rotations.refusals_loaded = true;
        Ok(())
    }

    async fn save_refusal(&mut self, id: &str, value: Option<Refusal>) -> Result<(), SessionError> {
        let (key, saved) = (id.to_owned(), value.clone());
        SessionStore::write(&self.store, move |tx| {
            let json = saved.as_ref().map(serde_json::to_string).transpose().map_err(|source| SessionError::Encode { what: "rotation refusal".into(), source })?;
            tx.execute("UPDATE sessions SET body = CASE WHEN ?2 IS NULL THEN json_remove(body, '$.rotationRefusal') ELSE json_set(body, '$.rotationRefusal', json(?2)) END WHERE id = ?1", rusqlite::params![key, json])?;
            Ok(())
        }).await?;
        match value {
            Some(value) => {
                self.rotations.refused.insert(id.to_owned(), value);
            }
            None => {
                self.rotations.refused.remove(id);
            }
        }
        Ok(())
    }

    pub(super) async fn refused_sessions(&mut self) -> Result<Vec<String>, SessionError> {
        self.load_refusals().await?;
        let ids: Vec<_> = self.rotations.refused.keys().cloned().collect();
        let mut present = Vec::new();
        for id in ids {
            match self.load(&id).await {
                Ok(()) => {}
                Err(SessionError::SessionNotFound(_)) => {
                    self.rotations.refused.remove(&id);
                    continue;
                }
                Err(error) => return Err(error),
            }
            let value = &self.state.sessions[&id].value;
            let keep = value.session.usage_limit.is_some()
                && !value.archived
                && self
                    .rotations
                    .refused
                    .get(&id)
                    .is_some_and(|refusal| refusal.run_id == value.run_id);
            if self.rotations.refused(value) {
                present.push(id);
            } else if !keep {
                self.save_refusal(&id, None).await?;
            }
        }
        present.sort();
        Ok(present)
    }

    pub(super) async fn rotation_refusals(
        &mut self,
        provider: AccountProvider,
        place_id: &str,
        credential: &str,
    ) -> Result<Vec<String>, SessionError> {
        let mut keys = Vec::new();
        for id in self.refused_sessions().await? {
            let value = &self.state.sessions[&id].value;
            if self.rotation_place_of(value, provider).as_deref() != Some(place_id) {
                continue;
            }
            if self.rotations.refused[&id].credential.as_deref() == Some(credential) {
                if spent(value, self.clock.now_ms()) {
                    let run = value.run_id.as_deref().unwrap_or_default();
                    keys.push(format!("{id}:{run}"));
                }
            } else {
                let mut superseded = self.rotations.refused[&id].clone();
                superseded.superseded = true;
                self.save_refusal(&id, Some(superseded)).await?;
                self.set_rotation_error(&id, None).await?;
            }
        }
        Ok(keys)
    }

    pub(super) async fn rotation_models(
        &mut self,
        provider: AccountProvider,
        place_id: &str,
        refused_only: bool,
    ) -> Result<Vec<String>, SessionError> {
        let ids: Vec<String> = if refused_only {
            self.refused_sessions().await?
        } else {
            self.runtime
                .iter()
                .filter(|(_, runtime)| runtime.process.is_some())
                .map(|(id, _)| id.clone())
                .collect()
        };
        let mut models: Vec<String> = ids
            .iter()
            .filter_map(|id| {
                let value = &self.state.sessions.get(id)?.value;
                (self.rotation_place_of(value, provider).as_deref() == Some(place_id))
                    .then(|| value.session.model.clone())
            })
            .collect();
        models.sort();
        models.dedup();
        Ok(models)
    }

    pub(super) async fn explain_rotation(
        &mut self,
        provider: AccountProvider,
        reasons: &[(String, String)],
    ) -> Result<(), SessionError> {
        for id in self.refused_sessions().await? {
            let value = &self.state.sessions[&id].value;
            if self.rotation_place_of(value, provider).is_none() {
                continue;
            }
            let key = format!("{id}:{}", value.run_id.as_deref().unwrap_or_default());
            let reason = reasons
                .iter()
                .find(|(refused, _)| *refused == key)
                .map(|(_, reason)| reason.clone());
            if reason.is_some() && self.rotation_falls_back(&id).await? {
                continue;
            }
            self.set_rotation_error(&id, reason).await?;
        }
        Ok(())
    }

    pub(super) async fn set_rotation_error(
        &mut self,
        id: &str,
        reason: Option<String>,
    ) -> Result<(), SessionError> {
        let Some(state) = self.state.sessions.get_mut(id) else {
            return Ok(());
        };
        let Some(limit) = state.value.session.usage_limit.as_mut() else {
            self.rotations.explained.remove(id);
            return Ok(());
        };
        if reason.is_some() {
            self.rotations.explained.insert(id.to_owned());
        } else {
            self.rotations.explained.remove(id);
        }
        if limit.rotation_error == reason {
            return Ok(());
        }
        limit.rotation_error = reason;
        state.pending.fields = true;
        self.apply(id, crate::decide::saves_now()).await
    }

    pub(super) async fn rotation_off(
        &mut self,
        provider: AccountProvider,
    ) -> Result<(), SessionError> {
        if !self.rotations.explained_loaded {
            let saved = SessionStore::read(&self.store, |conn| {
                let mut stmt = conn.prepare("SELECT id FROM sessions WHERE archived = 0 AND json_valid(body) AND json_type(body, '$.session.usageLimit.rotationError') = 'text' ORDER BY id")?;
                let ids = stmt.query_map([], |row| row.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
                Ok(ids)
            })
            .await?;
            self.rotations.explained.extend(saved);
            self.rotations.explained_loaded = true;
        }
        for id in self.refused_sessions().await? {
            if self.rotations.deferred.contains(&id)
                && self
                    .rotation_place_of(&self.state.sessions[&id].value, provider)
                    .is_some()
            {
                self.rotation_falls_back(&id).await?;
            }
        }
        let mut ids: Vec<_> = self.rotations.explained.iter().cloned().collect();
        ids.sort();
        for id in ids {
            match self.load(&id).await {
                Ok(()) => {}
                Err(SessionError::SessionNotFound(_)) => {
                    self.rotations.explained.remove(&id);
                    continue;
                }
                Err(error) => return Err(error),
            }
            if self
                .rotation_place_of(&self.state.sessions[&id].value, provider)
                .is_some()
            {
                self.set_rotation_error(&id, None).await?;
            }
        }
        Ok(())
    }

    pub(super) async fn continue_failed(
        &mut self,
        id: &str,
        run_id: Option<&str>,
    ) -> Result<(), SessionError> {
        let paused = self.state.sessions.get(id).is_some_and(|state| {
            state.value.session.usage_limit.is_some() && state.value.run_id.as_deref() == run_id
        });
        if !paused {
            return Ok(());
        }
        self.drop_refusal(id).await?;
        self.set_rotation_error(id, Some(CONTINUE_FAILED.into()))
            .await
    }

    pub(in crate::core) async fn limit_refusal(
        &mut self,
        id: &str,
    ) -> Result<Option<Refusal>, SessionError> {
        self.load_refusals().await?;
        let Some(value) = self.state.sessions.get(id).map(|state| &state.value) else {
            return Ok(None);
        };
        Ok(self
            .rotations
            .refused
            .get(id)
            .filter(|refusal| refusal.run_id == value.run_id)
            .cloned())
    }

    pub(in crate::core) async fn drop_refusal(&mut self, id: &str) -> Result<(), SessionError> {
        self.rotations.deferred.remove(id);
        self.load_refusals().await?;
        if self.rotations.refused.contains_key(id) {
            self.save_refusal(id, None).await?;
        }
        Ok(())
    }

    pub(in crate::core) async fn usage_limit_dismissed(
        &mut self,
        id: &str,
    ) -> Result<(), SessionError> {
        self.drop_refusal(id).await?;
        if self
            .rotations
            .saved
            .get(id)
            .is_some_and(|saved| saved.holds() && !saved.run_stopped)
        {
            self.save_continuation(id, None).await?;
        }
        Ok(())
    }
}
