use super::*;

fn failed(error: impl std::fmt::Display) -> BackendError {
    BackendError::new(
        ErrorCode::Internal,
        format!("Worktree cleanup storage: {error}"),
    )
}

impl WorktreeService {
    pub(crate) async fn managed_created_at(
        &self,
        path: &std::path::Path,
    ) -> Result<Option<i64>, BackendError> {
        use minicode_sessions::api::removal::{self, Instance};

        let Some(state) = &self.cleanup else {
            return Ok(None);
        };
        let named = path.to_string_lossy().into_owned();
        let row = state
            .store
            .read(move |conn| {
                let mut statement = conn.prepare(
                    "SELECT created_at, identity FROM managed_worktrees WHERE path = ?1",
                )?;
                let mut rows = statement.query_map([named], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?;
                Ok(rows.next().transpose()?)
            })
            .await
            .map_err(failed)?;
        let Some((created_at, identity)) = row else {
            return Ok(None);
        };
        let identity = serde_json::from_str(&identity).map_err(failed)?;
        Ok((removal::check(path, Some(&identity)).await? == Instance::Same).then_some(created_at))
    }

    pub(super) async fn save_managed(&self, managed: Managed) -> Result<(), BackendError> {
        let state = self
            .cleanup
            .as_ref()
            .ok_or_else(|| refused("Cleanup is unavailable"))?;
        let identity = serde_json::to_string(&managed.identity).map_err(failed)?;
        let now = state.clock.now_ms();
        state.store.write(move |tx| {
            tx.execute("DELETE FROM managed_worktrees WHERE path = ?1", [&managed.path])?;
            tx.execute(
                "INSERT INTO managed_worktrees (path, project_id, main, branch, identity, token, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                (&managed.path, &managed.project, &managed.main, &managed.branch, identity, &managed.identity.token, now)
            )?;
            Ok(())
        }).await.map_err(failed)
    }

    pub(super) async fn managed(
        &self,
        project: Option<&str>,
    ) -> Result<Vec<Managed>, BackendError> {
        let state = self
            .cleanup
            .as_ref()
            .ok_or_else(|| refused("Cleanup is unavailable"))?;
        let project = project.map(str::to_owned);
        let rows = state.store.read(move |conn| {
            let mut statement = conn.prepare("SELECT path, project_id, main, branch, identity FROM managed_worktrees WHERE ?1 IS NULL OR project_id = ?1 ORDER BY path")?;
            let rows = statement.query_map([project], |row| Ok((
                row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?, row.get::<_, String>(4)?
            )))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        }).await.map_err(failed)?;
        rows.into_iter()
            .map(|(path, project, main, branch, identity)| {
                Ok(Managed {
                    path,
                    project,
                    main,
                    branch,
                    identity: serde_json::from_str(&identity).map_err(failed)?,
                })
            })
            .collect()
    }

    pub(super) async fn owners(
        &self,
        managed: &Managed,
    ) -> Result<Vec<(String, String, bool)>, BackendError> {
        let state = self
            .cleanup
            .as_ref()
            .ok_or_else(|| refused("Cleanup is unavailable"))?;
        let token = managed.identity.token.clone();
        state.store.read(move |conn| {
            let mut statement = conn.prepare("SELECT session_id, app, deleted FROM worktree_owners WHERE token = ?1 ORDER BY session_id")?;
            let rows = statement.query_map([token], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        }).await.map_err(failed)
    }

    pub(crate) async fn unregister(&self, path: &str) -> Result<(), BackendError> {
        let Some(state) = &self.cleanup else {
            return Ok(());
        };
        let path = path.to_owned();
        state
            .store
            .write(move |tx| {
                tx.execute("DELETE FROM managed_worktrees WHERE path = ?1", [path])?;
                Ok(())
            })
            .await
            .map_err(failed)
    }
}
