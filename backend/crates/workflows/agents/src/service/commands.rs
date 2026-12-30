use super::*;

pub(crate) fn tree_paused() -> AgentFailure {
    AgentFailure::new(
        AgentErrorCode::Busy,
        "The user must resume the paused tree before assigning work",
    )
    .with_data(json!({"reason":"tree_paused"}))
}

impl AgentService {
    pub(crate) async fn check_tree(&self, id: &str) -> Result<(), AgentFailure> {
        let id = id.to_owned();
        if self
            .sessions
            .store()
            .read(move |conn| Ok(AgentStore::new(conn).tree_paused(&id)?))
            .await?
        {
            return Err(tree_paused());
        }
        Ok(())
    }

    pub(super) async fn send(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
        request_id: &str,
    ) -> Result<Value, AgentFailure> {
        if let Some(remote) = &self.remote_children {
            let id = text(input, "sessionId");
            let caller = Self::caller_of(grant);
            if remote
                .is_remote_child(&caller, &id)
                .await
                .map_err(from_backend)?
            {
                let body = actions::prompt(input.get("prompt"))?;
                if let Some(result) = self
                    .send_remote(remote, grant, &id, request_id, &body, true)
                    .await?
                {
                    return Ok(result);
                }
            }
        }
        let target = self.target(grant, input).await?;
        let session = &target.session;
        if session.id == grant.session_id {
            return Err(AgentFailure::new(
                AgentErrorCode::InvalidInput,
                "Use the current conversation to continue this session",
            ));
        }
        let body = actions::prompt(input.get("prompt"))?;
        if session_needs_input(session) {
            return Err(AgentFailure::blocked(
                "waiting_for_user",
                "Session is waiting for the user to answer an approval or question",
            ));
        }
        let steer = target.status == SessionStatus::Running;
        let drafted = session
            .blocks
            .iter()
            .any(|block| matches!(&**block, Block::User(user) if user.draft));
        if !steer && drafted {
            return Err(AgentFailure::blocked(
                "draft_exists",
                "Session already has a draft; send or remove it first",
            ));
        }
        let message = AgentMessage {
            version: 1,
            kind: if steer {
                AgentMessageKind::Message
            } else {
                AgentMessageKind::Task
            },
            from: grant.session_id.clone(),
            to: session.id.clone(),
            generation: Some(actions::delivered(session, &grant.session_id) + 1),
            request_id: Some(request_id.to_owned()),
            body,
            exchange_id: self.caller_exchange(grant).await,
            ..AgentMessage::default()
        };
        let text = agent_turn_text(std::slice::from_ref(&message));
        let behind_user = !steer
            && session
                .sending
                .iter()
                .any(|message| message.refused.is_none());
        let held = !steer && (behind_user || session.queue_status == Some(QueueStatus::Paused));
        let (method, params) = if steer {
            (
                SessionsSteer::NAME,
                json!({ "sessionId": session.id, "text": text }),
            )
        } else if held {
            (
                SessionsQueue::NAME,
                json!({ "sessionId": session.id, "text": text, "followUp": "queue" }),
            )
        } else {
            (
                SessionsSend::NAME,
                json!({ "sessionId": session.id, "text": text }),
            )
        };
        self.guard(grant)?;
        let ctx = CommandContext {
            messages: vec![message],
            ..Self::command_context(grant)
        };
        self.sessions
            .command(method, params, ctx)
            .await
            .map_err(from_backend)?;
        let after = self.session(grant.app, &session.id).await.ok();
        let waits = after.as_ref().and_then(|after| {
            after
                .session
                .queued_messages
                .iter()
                .find(|queued| {
                    queued
                        .agent_messages
                        .iter()
                        .any(|sent| sent.request_id.as_deref() == Some(request_id))
                })
                .map(|queued| queued.follow_up)
                .filter(|follow_up| *follow_up != Some(FollowUpBehavior::Steer))
        });
        let paused = after
            .as_ref()
            .map(|after| &after.session)
            .filter(|after| after.queue_status == Some(QueueStatus::Paused));
        let next = match (held, waits) {
            (true, _) if behind_user => "Queued: the user is sending this session a message, \
                                         which goes first; yours goes after it."
                .to_owned(),
            (true, _) => paused_reply(paused.unwrap_or(session)).to_owned(),
            (false, Some(Some(FollowUpBehavior::Queue))) => format!(
                "Queued: this session's harness has no safe way to take a message into a running \
                 turn, so it goes as the next turn once this one ends.{}",
                paused.map(paused_after).unwrap_or_default()
            ),
            (false, Some(_)) => format!(
                "Queued first: it goes as the session's next turn, once its running turn ends.{}",
                paused.map(paused_after).unwrap_or_default()
            ),
            (false, None) if steer => "Steered into its running turn.".to_owned(),
            (false, None) => "Sent as its next turn.".to_owned(),
        };
        Ok(json!({
            "sessionId": session.id,
            "submitted": true,
            "steered": steer && waits.is_none(),
            "next": format!(
                "{next} If this session watches it, its outcome arrives here when that turn ends."
            ),
        }))
    }

    pub(super) async fn send_remote(
        &self,
        remote: &Arc<dyn AgentRemoteChildren>,
        grant: &TurnGrant,
        id: &str,
        request_id: &str,
        body: &str,
        steer: bool,
    ) -> Result<Option<Value>, AgentFailure> {
        let caller = Self::caller_of(grant);
        self.check_tree(&grant.session_id).await?;
        let command = format!("send:{}:{request_id}", grant.session_id);
        let sent = remote
            .send(&caller, id, &command, body, steer)
            .await
            .map_err(from_backend)?;
        self.stop_if_paused(remote, grant, id, request_id).await?;
        Ok(sent)
    }

    pub(crate) async fn stop_if_paused(
        &self,
        remote: &Arc<dyn AgentRemoteChildren>,
        grant: &TurnGrant,
        id: &str,
        request_id: &str,
    ) -> Result<(), AgentFailure> {
        let Err(paused) = self.check_tree(&grant.session_id).await else {
            return Ok(());
        };
        let command = format!("paused:{}:{request_id}", grant.session_id);
        remote
            .stop(&Self::caller_of(grant), id, &command)
            .await
            .map_err(from_backend)?;
        Err(paused)
    }

    pub(super) async fn draft(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let target = self.target(grant, input).await?;
        let text = actions::prompt(input.get("prompt"))?;
        if target.session.id == grant.session_id {
            return Err(AgentFailure::new(
                AgentErrorCode::InvalidInput,
                "Use the composer to save a draft in this session",
            ));
        }
        let drafted = target
            .session
            .blocks
            .iter()
            .any(|block| matches!(&**block, Block::User(user) if user.draft));
        if drafted || target.status == SessionStatus::Running {
            return Err(AgentFailure::blocked(
                "draft_unavailable",
                "This session cannot save another draft right now",
            ));
        }
        self.guard(grant)?;
        let params = json!({ "sessionId": target.session.id, "text": text });
        self.sessions
            .command(SessionsDraft::NAME, params, Self::command_context(grant))
            .await
            .map_err(from_backend)?;
        Ok(json!({
            "sessionId": target.session.id,
            "saved": true,
            "alreadySaved": false,
            "draft": true,
        }))
    }

    pub(super) async fn rename(
        &self,
        grant: &TurnGrant,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let target = self.target(grant, input).await?;
        let title = input
            .get("title")
            .and_then(Value::as_str)
            .filter(|title| !title.trim().is_empty() && title.chars().count() <= TITLE_CHARS)
            .ok_or_else(|| {
                AgentFailure::new(AgentErrorCode::InvalidInput, "Invalid session title")
            })?;
        self.guard(grant)?;
        let id = SessionId(target.session.id.clone());
        let patch = SessionPatch {
            title: Some(title.to_owned()),
            ..SessionPatch::default()
        };
        self.sessions
            .update_session_as(&id, patch, grant.clone())
            .await
            .map_err(from_backend)?;
        Ok(json!({ "sessionId": id.0, "title": title.trim(), "persisted": true }))
    }

    pub(super) async fn create_worktree(
        &self,
        grant: &TurnGrant,
        caller: &HostSession,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let project = self.project(grant, caller, input).await?;
        let existing = input.get("existing") == Some(&Value::Bool(true));
        if existing && input.contains_key("base") {
            return Err(AgentFailure::new(
                AgentErrorCode::InvalidInput,
                "base is not allowed with existing",
            ));
        }
        let source = if !input.contains_key("projectCwd") {
            caller.session.cwd.clone()
        } else {
            project.cwd.clone()
        };
        let params = WorktreesCreateParams {
            project_id: project.id.clone(),
            branch: text(input, "branch"),
            base: Some(
                input
                    .get("base")
                    .and_then(Value::as_str)
                    .unwrap_or("HEAD")
                    .to_owned(),
            ),
            existing: Some(existing),
            cwd: Some(source),
            app: None,
        };
        let still_allowed = || self.still_allowed(grant);
        let mut created = self
            .worktrees
            .create_allowed(params, &still_allowed, &CancellationToken::new())
            .await
            .map_err(|error| {
                let next = match error.reason.as_deref() {
                    Some("not_a_repository") => {
                        Some("pass --projectCwd <the absolute folder of a Git project>")
                    }
                    Some("branch_exists") => {
                        Some("pass --existing true to use it, or another --branch")
                    }
                    _ => None,
                };
                let mut failure = from_backend(error);
                if let Some(next) = next {
                    failure.message = format!("{}; {next}", failure.message);
                }
                failure
            })?;
        let tree = std::slice::from_mut(&mut created.worktree);
        let of = SessionsOf::App(grant.app);
        self.worktrees.scope(of, tree).await.map_err(from_backend)?;
        let next = format!(
            "Start an agent in it: minicode-cli sessions start --projectCwd {} --worktreeCwd {} --prompt <task>",
            shell_quote(&project.cwd),
            shell_quote(&created.worktree.path)
        );
        let mut created = with_field(created, "canonicalProjectPath", Value::String(project.cwd));
        created["next"] = Value::String(next);
        Ok(created)
    }

    pub(super) async fn move_to_folder(
        &self,
        grant: &TurnGrant,
        caller: &HostSession,
        input: &Map<String, Value>,
    ) -> Result<Value, AgentFailure> {
        let invalid = |message: String| AgentFailure::new(AgentErrorCode::InvalidInput, message);
        let target = self.target(grant, input).await?;
        let project = self
            .sessions
            .project(&target.project_id)
            .await
            .map_err(from_backend)?;
        if input.contains_key("projectCwd")
            && self.project(grant, caller, input).await?.id != project.id
        {
            return Err(invalid(format!(
                "Session belongs to project {}",
                project.cwd
            )));
        }
        let folder_id = input.get("folderId").and_then(Value::as_str);
        let name = input.get("newFolderName");
        if folder_id.is_some() == name.is_some() {
            return Err(invalid(
                "Supply exactly one of folderId or newFolderName".to_owned(),
            ));
        }
        let name = match name {
            Some(name) => Some(
                name.as_str()
                    .filter(|name| {
                        !name.trim().is_empty() && name.chars().count() <= FOLDER_NAME_CHARS
                    })
                    .ok_or_else(|| {
                        invalid(
                            "Folder name must be nonempty and at most 100 characters".to_owned(),
                        )
                    })?,
            ),
            None => None,
        };
        self.guard(grant)?;
        let folders = self.organization.folders();
        let listed = folders
            .list(grant.app, &project.id)
            .await
            .map_err(from_backend)?;
        let session_id = target.session.id.clone();
        let folder = match (folder_id, name) {
            (Some(id), _) => {
                let mut folder = listed
                    .iter()
                    .find(|folder| folder.id == id)
                    .cloned()
                    .ok_or_else(|| {
                        AgentFailure::new(
                            AgentErrorCode::NotFound,
                            "Folder was not found in this project",
                        )
                    })?;
                folder.collapsed = false;
                if !folder.session_ids.contains(&session_id) {
                    folder.session_ids.push(session_id.clone());
                }
                folder
            }
            (None, name) => SessionFolder {
                id: Uuid::new_v4().to_string(),
                project_id: project.id.clone(),
                name: name.unwrap_or_default().trim().to_owned(),
                collapsed: false,
                sort: listed
                    .iter()
                    .map(|folder| folder.sort)
                    .min()
                    .unwrap_or(0)
                    .min(0)
                    - 1,
                color_index: None,
                custom_color: None,
                session_ids: vec![session_id.clone()],
            },
        };
        let (folder_id, folder_name) = (folder.id.clone(), folder.name.clone());
        folders
            .upsert(grant.app, folder)
            .await
            .map_err(from_backend)?;
        Ok(json!({ "sessionId": session_id, "folderId": folder_id, "folderName": folder_name }))
    }
}
