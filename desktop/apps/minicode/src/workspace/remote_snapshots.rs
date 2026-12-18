use std::collections::VecDeque;

use minicode_connection::minicode_protocol::sessions::HostSession;

pub const REMEMBERED_SNAPSHOTS: usize = 8;

#[derive(Default)]
pub struct RemoteSnapshots {
    newest_last: VecDeque<((String, String), HostSession)>,
}

impl RemoteSnapshots {
    pub fn remember(&mut self, env: &str, session_id: &str, snapshot: HostSession) {
        let key = (env.to_owned(), session_id.to_owned());
        self.newest_last.retain(|(held, _)| *held != key);
        self.newest_last.push_back((key, snapshot));
        if self.newest_last.len() > REMEMBERED_SNAPSHOTS {
            self.newest_last.pop_front();
        }
    }

    pub fn get(&self, env: &str, session_id: &str) -> Option<&HostSession> {
        self.newest_last
            .iter()
            .find(|((held_env, held_id), _)| held_env == env && held_id == session_id)
            .map(|(_, snapshot)| snapshot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(revision: u64) -> HostSession {
        serde_json::from_value(serde_json::json!({
            "projectId": "p1",
            "app": "minicode",
            "revision": revision,
            "status": "idle",
            "createdAt": 0,
            "updatedAt": 0,
            "session": {
                "id": "s",
                "harness": "claude",
                "model": "claude:opus-5-5",
                "modelSettings": {},
                "runtimeMode": "supervised",
                "title": "Work",
                "cwd": "/work",
                "blocks": [],
            },
        }))
        .expect("a session snapshot")
    }

    #[test]
    fn keeps_the_eight_most_recently_remembered_sessions_apart_by_machine() {
        let mut snapshots = RemoteSnapshots::default();
        snapshots.remember("a", "s", snapshot(1));
        snapshots.remember("b", "s", snapshot(2));
        assert_eq!(snapshots.get("a", "s").map(|held| held.revision), Some(1));
        assert_eq!(snapshots.get("b", "s").map(|held| held.revision), Some(2));
        for index in 0..REMEMBERED_SNAPSHOTS - 2 {
            snapshots.remember("c", &index.to_string(), snapshot(3));
        }
        snapshots.remember("a", "s", snapshot(4));
        snapshots.remember("c", "last", snapshot(5));
        assert_eq!(snapshots.get("b", "s"), None);
        assert_eq!(snapshots.get("a", "s").map(|held| held.revision), Some(4));
        assert_eq!(
            snapshots.get("c", "last").map(|held| held.revision),
            Some(5)
        );
        assert_eq!(snapshots.newest_last.len(), REMEMBERED_SNAPSHOTS);
    }
}
