use super::*;

impl SessionCoreHandle {
    pub async fn stop_session_as(
        &self,
        id: &SessionId,
        grant: TurnGrant,
    ) -> Result<bool, BackendError> {
        self.stop_as(id, Some(grant), None, None).await
    }

    pub async fn stop_session(&self, id: &SessionId) -> Result<bool, BackendError> {
        self.stop_as(id, None, None, None).await
    }

    pub(crate) async fn stop_as(
        &self,
        id: &SessionId,
        grant: Option<TurnGrant>,
        child_run: Option<String>,
        request: Option<String>,
    ) -> Result<bool, BackendError> {
        let (reply, answer) = oneshot::channel();
        let message = LifecycleMsg::Stop {
            session_id: id.0.clone(),
            grant,
            child_run,
            request,
            reply,
        };
        self.ask(message, answer).await
    }

    pub async fn archive_session_as(
        &self,
        id: &SessionId,
        archived: bool,
        grant: TurnGrant,
    ) -> Result<(SessionUpdateResult, u32), BackendError> {
        self.archive_for_request(id, archived, grant, None).await
    }

    pub(crate) async fn archive_for_request(
        &self,
        id: &SessionId,
        archived: bool,
        grant: TurnGrant,
        request: Option<String>,
    ) -> Result<(SessionUpdateResult, u32), BackendError> {
        let (reply, answer) = oneshot::channel();
        let message = LifecycleMsg::Archive {
            session_id: id.0.clone(),
            archived,
            grant,
            request,
            reply,
        };
        self.ask(message, answer).await
    }
}

impl SessionCore {
    pub(super) async fn commit_agent_stop(
        &mut self,
        id: &str,
        actor: Actor,
        request: String,
    ) -> Result<(), SessionError> {
        let Some(current) = self.state.sessions.get(id) else {
            return Ok(());
        };
        let mut next = current.clone();
        let Some(anchor) = stamp_stopped_by(&mut next.value.session, current, actor) else {
            return Ok(());
        };
        let mut changed = next.pending.clone();
        changed.ids.push(anchor);
        crate::effects::persist_extra(
            &self.store,
            &mut next,
            &changed,
            self.clock.now_ms(),
            &self.agents,
            crate::effects::ExtraWrite::AgentStop(request),
        )
        .await?;
        crate::effects::publish(&self.events, &next);
        self.state.sessions.insert(id.to_owned(), next);
        Ok(())
    }
}
