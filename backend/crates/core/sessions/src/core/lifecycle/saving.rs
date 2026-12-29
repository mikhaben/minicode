use super::*;

impl SessionCore {
    pub(super) async fn mark_seen(
        &mut self,
        session_id: &str,
        owner: AppId,
        project_id: &str,
        seen_at: i64,
    ) -> Result<HostSessionSummary, SessionError> {
        if self.state.closing {
            return Err(SessionError::Stopping);
        }
        self.check_owner(session_id, owner).await?;
        if !self.state.sessions.contains_key(session_id) {
            let (id, project) = (session_id.to_owned(), project_id.to_owned());
            let summary = SessionStore::write(&self.store, move |tx| {
                SessionStore::mark_seen(tx, &id, &project, seen_at)
            })
            .await?;
            if let Some((summary, value)) = summary {
                self.track_cold_usage_limit(session_id, &value);
                self.events.publish(SessionEvent::Changed {
                    session_id: SessionId(session_id.to_owned()),
                    app: value.app,
                    revision: summary.revision,
                });
                self.events.publish(SessionEvent::ListChanged {
                    project_id: summary.project_id.clone(),
                    session: Some(SessionId(session_id.to_owned())),
                });
                return Ok(summary);
            }
        }
        self.update(
            session_id,
            Some(owner),
            Some(project_id),
            &Change::of(SessionPatch {
                seen_at: Some(seen_at),
                ..SessionPatch::default()
            }),
            None,
            Actor::user(),
        )
        .await
        .map(|(updated, _)| updated.session)
    }

    pub(in crate::core) async fn update(
        &mut self,
        session_id: &str,
        owner: Option<AppId>,
        project_id: Option<&str>,
        change: &Change,
        receipt: Option<Receipt>,
        actor: Actor,
    ) -> Result<(SessionUpdateResult, u32), SessionError> {
        let patch = &change.patch;
        if patch.fallback_models.is_some() && !actor.is_user() {
            return Err(SessionError::Wire(
                BackendError::new(
                    ErrorCode::Forbidden,
                    "Only the user can set fallback models",
                )
                .with_reason("fallback_user_only"),
            ));
        }
        if self.state.closing {
            return Err(SessionError::Stopping);
        }
        if let Some(receipt) = &receipt
            && let Some(summary) = self.stored(receipt).await?
        {
            return Ok((summary, 0));
        }
        if let Some(owner) = owner {
            self.check_owner(session_id, owner).await?;
        }
        self.load(session_id).await?;
        let Some(state) = self.state.sessions.get(session_id) else {
            return Err(SessionError::SessionNotFound(session_id.to_owned()));
        };
        if project_id.is_some_and(|project| state.value.project_id != project) {
            return Err(SessionError::SessionInOtherProject(session_id.to_owned()));
        }
        let below = match patch.archived {
            Some(_) => self.attached_below(session_id).await?,
            None => Vec::new(),
        };
        if patch.archived == Some(true) {
            let held = match change.unless_held {
                true => self.refuse_held(session_id, &below).await,
                false => Ok(()),
            };
            let refused = match held {
                Ok(()) => self.refuse_working(session_id, &below).await,
                held => held,
            };
            if let Err(refused) = refused {
                for member in &below {
                    self.release_if_idle(member);
                }
                return Err(refused);
            }
        }
        if patch.archived == Some(true) {
            self.supersede_rotation(session_id).await?;
            for member in &below {
                self.supersede_rotation(member).await?;
            }
        }
        let saved = self
            .save_patch(session_id, change, &below, receipt, actor.clone())
            .await;
        if saved.is_ok() {
            let members = below.iter().map(String::as_str).chain([session_id]);
            match patch.archived {
                Some(true) => {
                    for member in members {
                        self.stop_archived(member, &actor);
                        self.track_usage_limit(member);
                    }
                }
                Some(false) => {
                    for member in members {
                        self.track_usage_limit(member);
                        super::super::boxed(|| self.drain(member)).await;
                    }
                }
                None => {}
            }
            self.reports_dirty |= patch.archived.is_some();
        }
        for member in &below {
            self.release_if_idle(member);
        }
        saved
    }

    fn stop_archived(&mut self, id: &str, actor: &Actor) {
        self.background_news.remove(id);
        self.end_wake(id);
        let process = self
            .runtime
            .get(id)
            .is_some_and(|runtime| runtime.process.is_some());
        if process || self.running(id).is_some() {
            let (reply, _) = oneshot::channel();
            self.stop_by(id, Some(actor.clone()), reply);
        }
    }

    async fn refuse_working(
        &mut self,
        session_id: &str,
        below: &[String],
    ) -> Result<(), SessionError> {
        for id in std::iter::once(session_id).chain(below.iter().map(String::as_str)) {
            self.load(id).await?;
            let starting = self
                .runtime
                .get(id)
                .is_some_and(|runtime| runtime.kickoff.is_some());
            if starting
                || self.state.sessions.get(id).is_some_and(|state| {
                    !state.value.archived
                        && (state.run.is_some()
                            || state.value.status == SessionStatus::Running
                            || state.value.session.busy
                            || !state.value.session.background_tasks.is_empty())
                })
            {
                return Err(SessionError::ArchiveWorking(id.to_owned()));
            }
        }
        Ok(())
    }

    async fn refuse_held(
        &mut self,
        session_id: &str,
        below: &[String],
    ) -> Result<(), SessionError> {
        for id in std::iter::once(session_id).chain(below.iter().map(String::as_str)) {
            self.load(id).await?;
            if self.state.sessions.get(id).is_some_and(|state| {
                !state.value.archived && !state.value.session.sending.is_empty()
            }) {
                return Err(SessionError::ArchiveHeldMessage(id.to_owned()));
            }
        }
        Ok(())
    }

    async fn save_patch(
        &mut self,
        session_id: &str,
        change: &Change,
        below: &[String],
        receipt: Option<Receipt>,
        actor: Actor,
    ) -> Result<(SessionUpdateResult, u32), SessionError> {
        let patch = &change.patch;
        self.flush(session_id).await?;
        let now = self.clock.now_ms();
        let Some(state) = self.state.sessions.get(session_id) else {
            return Err(SessionError::SessionNotFound(session_id.to_owned()));
        };
        if let Some(expected) = change.expected_revision
            && expected != state.value.revision
        {
            return Err(SessionError::RevisionMismatch {
                expected,
                current: state.value.revision,
            });
        }
        let mut next = updated(&state.value, state.saved.revision, patch, &actor, now);
        if let Some(attributes) = &change.attributes {
            next.attributes = attributes::patched(&next.attributes, attributes)?;
        }
        let fact = patch
            .archived
            .filter(|archived| *archived != state.value.archived)
            .map(|archived| ActionFact {
                subject: session_id.to_owned(),
                actor: actor.clone(),
                operation: receipt.as_ref().map_or_else(
                    || format!("archive-{session_id}-{}", state.saved.revision),
                    |receipt| receipt.command_id.0.clone(),
                ),
                action: ActionDetail::Archive {
                    archived,
                    affected: 0,
                },
            });
        let mut saves = vec![(next, state.saved.clone())];
        let archived = SessionPatch {
            archived: patch.archived,
            ..SessionPatch::default()
        };
        for member in below {
            self.load(member).await?;
            self.flush(member).await?;
            let Some(state) = self.state.sessions.get(member.as_str()) else {
                return Err(SessionError::SessionNotFound(member.clone()));
            };
            if patch.archived != Some(state.value.archived) {
                saves.push((
                    updated(&state.value, state.saved.revision, &archived, &actor, now),
                    state.saved.clone(),
                ));
            }
        }
        let below_changed = u32::try_from(saves.len() - 1).unwrap_or(u32::MAX);
        let fact = fact.map(|mut fact| {
            if let ActionDetail::Archive { affected, .. } = &mut fact.action {
                *affected = below_changed;
            }
            fact
        });
        let (saved, agents) = (saves.clone(), self.agents.clone());
        let keep = self
            .auto_archive
            .keep
            .clone()
            .filter(|_| change.unless_kept);
        let (unless_held, user_unarchive) = (change.unless_held, change.user_unarchive);
        let archiving = patch.archived == Some(true);
        let stop_request = change.stop_request.clone();
        let deliveries = self.lifecycle.deliveries.clone().filter(|_| archiving);
        let confirmed = actor.is_user();
        let subtree: Vec<String> = std::iter::once(session_id.to_owned())
            .chain(below.iter().cloned())
            .collect();
        let (summary, notices, admitted, wake) = SessionStore::write(&self.store, move |tx| {
            if let Some(receipt) = &receipt
                && let Some(summary) =
                    receipts::lookup(tx, &receipt.command_id, &receipt.signature)?
            {
                return Ok((summary, Vec::new(), false, None));
            }
            if let Some(keep) = &keep
                && keep.kept(tx, saved[0].0.app, &subtree)?
            {
                return Err(SessionError::AutoArchiveKept(subtree[0].clone()));
            }
            if unless_held
                && let Some((_, holder)) = saved.iter().find(|(next, previous)| {
                    next.session.sending.is_empty() && !previous.session.sending.is_empty()
                })
            {
                return Err(SessionError::ArchiveHeldMessage(holder.session.id.clone()));
            }
            let notify = |tx| match (&agents, &fact) {
                (Some(agents), Some(fact)) => agents.action_committed(tx, fact),
                _ => Ok(Vec::new()),
            };
            let mut notices = match archiving {
                true => notify(tx)?,
                false => Vec::new(),
            };
            for (next, previous) in &saved {
                if let (Some(ledger), Some(request)) = (&agents, &stop_request) {
                    ledger.stopped(tx, previous, next, request)?;
                }
                SessionStore::save(
                    tx,
                    next,
                    Some(previous),
                    &fields_changed(),
                    &SaveEvent::Changed,
                    agents.as_deref(),
                )?;
                SessionStore::record_unarchive_as(tx, next, Some(previous), now, user_unarchive)?;
            }
            if !archiving {
                notices = notify(tx)?;
            }
            let (id, app) = (&saved[0].0.session.id, saved[0].0.app);
            let (paused, wake) =
                deliveries::pause(deliveries.as_deref(), tx, app, &subtree, confirmed)?;
            let summary = SessionUpdateResult {
                session: SessionStore::summary(tx, id)?
                    .ok_or_else(|| SessionError::SessionNotFound(id.clone()))?,
                paused_automations: paused,
            };
            if let Some(receipt) = &receipt {
                receipts::record(tx, &receipt.command_id, &receipt.signature, &summary, now)?;
            }
            Ok((summary, notices, true, wake))
        })
        .await?;
        deliveries::woken(wake);
        if admitted {
            super::super::agents::noticed(&notices);
            for (next, _) in &saves {
                if let Some(state) = self.state.sessions.get_mut(&next.session.id) {
                    state.saved = next.clone();
                    state.value = next.clone();
                    state.pending = ChangedBlocks::default();
                    state.unknown_reset_auto_guard &=
                        crate::store::keeps_unknown_reset_auto_guard(&state.value);
                }
                publish_saved(&self.events, next);
            }
        }
        Ok((summary, if admitted { below_changed } else { 0 }))
    }
}
