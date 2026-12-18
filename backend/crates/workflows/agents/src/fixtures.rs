use std::path::PathBuf;

use serde_json::json;
use tokio::sync::broadcast;

use crate::store::AgentStore;
use minicode_kernel::SessionId;
use minicode_platform::store::{ModuleSchema, Store};
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::HostSession;
use minicode_sessions::agents::{AgentCreation, CreationKind};
use minicode_sessions::api::SessionEvent;
use minicode_sessions::store::{SaveEvent, SessionStore};
use minicode_transcript::apply::ChangedBlocks;

#[derive(Debug, Clone)]
pub(crate) struct Fixture {
    pub id: &'static str,
    pub project: &'static str,
    pub app: &'static str,
    pub parent: Option<&'static str>,
    pub running: bool,
    pub archived: bool,
    pub background: usize,
    pub question: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub revision: u64,
    pub context: Option<u64>,
    pub title: &'static str,
    pub mascot: Option<&'static str>,
}

impl Fixture {
    pub(crate) fn new(id: &'static str, created_at: i64) -> Fixture {
        Fixture {
            id,
            project: "p1",
            app: "minicode",
            parent: None,
            running: false,
            archived: false,
            background: 0,
            question: false,
            created_at,
            updated_at: created_at,
            revision: 1,
            context: None,
            title: id,
            mascot: None,
        }
    }

    pub(crate) fn child_of(mut self, parent: &'static str) -> Fixture {
        self.parent = Some(parent);
        self
    }

    pub(crate) fn in_project(mut self, project: &'static str) -> Fixture {
        self.project = project;
        self
    }

    pub(crate) fn in_app(mut self, app: &'static str) -> Fixture {
        self.app = app;
        self
    }

    fn value(&self) -> HostSession {
        let mut session = json!({
            "id": self.id, "harness": "claude", "model": "claude:sonnet-5", "modelSettings": {},
            "runtimeMode": "supervised", "title": self.title, "cwd": "/repo",
            "backgroundTasks": (0..self.background).map(|n| format!("task-{n}")).collect::<Vec<_>>(),
        });
        if let Some(parent) = self.parent {
            session["parentSessionId"] = json!(parent);
        }
        if self.question {
            session["pendingQuestion"] =
                json!({"requestId": "q1", "title": "Pick", "questions": []});
        }
        if let Some(used) = self.context {
            session["context"] = json!({"used": used});
        }
        let attributes = match self.mascot {
            Some(mascot) => json!({ "module:agents": { "mascot": mascot } }),
            None => json!({}),
        };
        serde_json::from_value(json!({
            "attributes": attributes,
            "projectId": self.project, "app": self.app, "revision": self.revision,
            "status": if self.running { "running" } else { "idle" },
            "archived": self.archived,
            "createdAt": self.created_at, "updatedAt": self.updated_at, "session": session,
        }))
        .unwrap()
    }
}

pub(crate) struct Db {
    pub store: Store,
    pub events: broadcast::Sender<SessionEvent>,
    dir: PathBuf,
}

impl Drop for Db {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Db {
    pub(crate) async fn new(capacity: usize) -> Db {
        let dir = std::env::temp_dir().join(format!("mc-agents-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir(&dir).unwrap();
        let store = Store::open(
            &dir.join("host.db"),
            &[
                ModuleSchema {
                    id: "backend",
                    schema: minicode_runtime::backend::SCHEMA,
                    migrations: &[],
                },
                ModuleSchema {
                    id: "sessions",
                    schema: minicode_sessions::SCHEMA,
                    migrations: &[],
                },
                ModuleSchema {
                    id: "agents",
                    schema: include_str!("schema.sql"),
                    migrations: &[],
                },
            ],
        )
        .unwrap();
        store
            .write(|tx| {
                for project in ["p1", "p2"] {
                    tx.execute(
                        "INSERT INTO projects (id, cwd, name) VALUES (?1, ?2, ?1)",
                        [project, &format!("/{project}")],
                    )?;
                }
                Ok(())
            })
            .await
            .unwrap();
        Db {
            store,
            events: broadcast::channel(capacity).0,
            dir,
        }
    }

    pub(crate) async fn save_quietly(&self, fixture: &Fixture) {
        let value = fixture.value();
        SessionStore::write(&self.store, move |tx| {
            SessionStore::save(
                tx,
                &value,
                None,
                &ChangedBlocks::default(),
                &SaveEvent::Changed,
                None,
            )
        })
        .await
        .unwrap();
    }

    pub(crate) async fn save(&self, fixture: &Fixture) {
        self.save_quietly(fixture).await;
        self.changed(fixture.project, fixture.id);
    }

    pub(crate) fn changed(&self, project: &str, id: &str) {
        let _ = self.events.send(SessionEvent::ListChanged {
            project_id: project.to_owned(),
            session: Some(SessionId(id.to_owned())),
        });
    }

    pub(crate) fn all_changed(&self) {
        let _ = self.events.send(SessionEvent::ListChanged {
            project_id: "p1".to_owned(),
            session: None,
        });
    }

    pub(crate) async fn create(&self, child: &Fixture, creator: &'static str) {
        self.save_quietly(child).await;
        let creation = AgentCreation {
            session_id: child.id.to_owned(),
            creator_id: creator.to_owned(),
            creator_harness: "claude".parse::<HarnessId>().unwrap(),
            parent_id: child.parent.map(str::to_owned),
            kind: if child.parent.is_some() {
                CreationKind::Attached
            } else {
                CreationKind::Tab
            },
            depth: 1,
            may_orchestrate: true,
            reports_at_creation: true,
        };
        SessionStore::write(&self.store, move |tx| {
            Ok(AgentStore::new(tx).record_creation(&creation)?)
        })
        .await
        .unwrap();
        self.changed(child.project, child.id);
    }

    pub(crate) async fn turn(&self, project: &str, id: &'static str, state: &'static str) {
        self.store
            .write(move |tx| {
                tx.execute(
                    "UPDATE sessions SET turn_run_id = 'run', turn_state = ?2 WHERE id = ?1",
                    [id, state],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        self.changed(project, id);
    }

    pub(crate) async fn watch(&self, watcher: &'static str, target: &'static str) {
        SessionStore::write(&self.store, move |tx| {
            Ok(AgentStore::new(tx).set_watch(watcher, target, false)?)
        })
        .await
        .unwrap();
    }

    pub(crate) async fn delete(&self, project: &str, ids: &[&str]) {
        let owned: Vec<String> = ids.iter().map(|id| (*id).to_owned()).collect();
        SessionStore::write(&self.store, move |tx| {
            for id in owned {
                tx.execute("DELETE FROM sessions WHERE id = ?1", [id])?;
            }
            Ok(())
        })
        .await
        .unwrap();
        for id in ids {
            self.changed(project, id);
        }
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<SessionEvent> {
        self.events.subscribe()
    }
}
