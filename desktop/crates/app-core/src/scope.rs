use minicode_connection::minicode_protocol::history::{FoldersState, SessionFolder};
use minicode_connection::minicode_protocol::organization::PinsView;
use minicode_connection::minicode_protocol::sessions::{
    HostProject, HostSessionSummary, SessionsListEvent, SessionsListResume, SessionsListSnapshot,
};

pub const REMOTE_PATH_PREFIX: &str = "remote://";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scope {
    pub env: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MachineScope {
    #[default]
    All,
    One(Option<String>),
}

impl MachineScope {
    pub fn shows(&self, env: Option<&str>) -> bool {
        match self {
            MachineScope::All => true,
            MachineScope::One(picked) => picked.as_deref() == env,
        }
    }
}

pub fn unscoped(id: &str) -> (Option<String>, String) {
    match serde_json::from_str::<(String, String)>(id) {
        Ok((env, raw)) if id.starts_with('[') => (Some(env), raw),
        _ => (None, id.to_owned()),
    }
}

pub fn host_path(path: &str) -> (Option<String>, String) {
    let Some(rest) = path.strip_prefix(REMOTE_PATH_PREFIX) else {
        return (None, path.to_owned());
    };
    match rest.split_once('/') {
        Some((env, raw)) if !env.is_empty() => (Some(env.to_owned()), format!("/{raw}")),
        _ => (None, path.to_owned()),
    }
}

impl Scope {
    pub fn of(id: &str) -> Scope {
        Scope {
            env: unscoped(id).0,
        }
    }

    pub fn id(&self, raw: &str) -> String {
        match &self.env {
            Some(env) => serde_json::to_string(&(env, raw)).unwrap_or_else(|_| raw.to_owned()),
            None => raw.to_owned(),
        }
    }

    pub fn path(&self, host_path: &str) -> String {
        match &self.env {
            Some(env) => format!(
                "{REMOTE_PATH_PREFIX}{env}/{}",
                host_path.replace('\\', "/").trim_start_matches('/')
            ),
            None => host_path.to_owned(),
        }
    }

    pub fn project(&self, mut project: HostProject) -> HostProject {
        project.id = self.id(&project.id);
        project.cwd = self.path(&project.cwd);
        project
    }

    pub fn summary(&self, mut row: HostSessionSummary) -> HostSessionSummary {
        if self.env.is_none() {
            return row;
        }
        row.id = self.id(&row.id);
        row.project_id = self.id(&row.project_id);
        row.parent_session_id = row.parent_session_id.map(|parent| self.id(&parent));
        row.cwd = self.path(&row.cwd);
        row
    }

    pub fn snapshot(&self, snapshot: SessionsListSnapshot) -> SessionsListSnapshot {
        match snapshot {
            SessionsListSnapshot::List(rows) => {
                SessionsListSnapshot::List(rows.into_iter().map(|row| self.summary(row)).collect())
            }
            SessionsListSnapshot::Resume(SessionsListResume::Changed { sessions, removed }) => {
                SessionsListSnapshot::Resume(SessionsListResume::Changed {
                    sessions: sessions.into_iter().map(|row| self.summary(row)).collect(),
                    removed: removed.iter().map(|id| self.id(id)).collect(),
                })
            }
            other => other,
        }
    }

    pub fn event(&self, event: SessionsListEvent) -> SessionsListEvent {
        match event {
            SessionsListEvent::Upsert { session } => SessionsListEvent::Upsert {
                session: Box::new(self.summary(*session)),
            },
            SessionsListEvent::Remove { session_id } => SessionsListEvent::Remove {
                session_id: self.id(&session_id),
            },
            other => other,
        }
    }

    pub fn folders(&self, mut state: FoldersState) -> FoldersState {
        state.folders = state
            .folders
            .into_iter()
            .map(|mut folder| {
                folder.project_id = self.id(&folder.project_id);
                folder.session_ids = folder.session_ids.iter().map(|id| self.id(id)).collect();
                folder
            })
            .collect();
        state
    }

    pub fn pins(&self, mut view: PinsView) -> PinsView {
        view.project_id = self.id(&view.project_id);
        view.session_ids = view.session_ids.iter().map(|id| self.id(id)).collect();
        view
    }
}

pub fn raw_folder(mut folder: SessionFolder) -> SessionFolder {
    folder.project_id = unscoped(&folder.project_id).1;
    folder.session_ids = folder.session_ids.iter().map(|id| unscoped(id).1).collect();
    folder
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn remote() -> Scope {
        Scope {
            env: Some("mock-remote".into()),
        }
    }

    #[test]
    fn a_remote_path_splits_back_into_its_machine_and_host_path() {
        let scoped = remote().path("/home/demo/src/app.ts");
        assert_eq!(scoped, "remote://mock-remote/home/demo/src/app.ts");
        assert_eq!(
            host_path(&scoped),
            (Some("mock-remote".into()), "/home/demo/src/app.ts".into())
        );
        assert_eq!(
            host_path("/Users/demo/a.ts"),
            (None, "/Users/demo/a.ts".into())
        );
        assert_eq!(
            host_path("remote://nowhere"),
            (None, "remote://nowhere".into())
        );
    }

    #[test]
    fn a_remote_id_scopes_and_unscopes_and_a_local_one_stays() {
        let scoped = remote().id("session-3");
        assert_eq!(scoped, r#"["mock-remote","session-3"]"#);
        assert_eq!(
            unscoped(&scoped),
            (Some("mock-remote".to_owned()), "session-3".to_owned())
        );
        assert_eq!(Scope::of(&scoped), remote());
        assert_eq!(Scope::default().id("session-3"), "session-3");
        assert_eq!(unscoped("session-3"), (None, "session-3".to_owned()));
        assert_eq!(Scope::of("session-3"), Scope::default());
    }

    #[test]
    fn a_remote_row_lists_under_its_machines_path_with_scoped_ids() {
        let row: HostSessionSummary = serde_json::from_value(json!({
            "id": "session-3", "projectId": "project-atlas", "parentSessionId": "session-1",
            "revision": 1, "status": "idle", "createdAt": 0, "updatedAt": 0, "title": "T",
            "harness": "claude", "cwd": "/home/demo/src/api-gateway", "model": "",
            "runtimeMode": "supervised"
        }))
        .expect("summary");
        let row = remote().summary(row);
        assert_eq!(row.id, r#"["mock-remote","session-3"]"#);
        assert_eq!(row.project_id, r#"["mock-remote","project-atlas"]"#);
        assert_eq!(
            row.parent_session_id.as_deref(),
            Some(r#"["mock-remote","session-1"]"#)
        );
        assert_eq!(row.cwd, "remote://mock-remote/home/demo/src/api-gateway");
    }

    #[test]
    fn a_folder_written_back_names_the_machines_own_ids() {
        let state: FoldersState = serde_json::from_value(json!({
            "revision": 1,
            "folders": [{ "id": "f", "projectId": "p", "name": "Review", "collapsed": false,
                          "sort": 0, "sessionIds": ["a", "b"] }]
        }))
        .expect("folders");
        let scoped = remote().folders(state.clone());
        assert_eq!(scoped.folders[0].session_ids[1], r#"["mock-remote","b"]"#);
        assert_eq!(raw_folder(scoped.folders[0].clone()), state.folders[0]);
    }
}
