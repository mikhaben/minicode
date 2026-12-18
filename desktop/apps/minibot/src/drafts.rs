use std::collections::HashMap;

use gpui::{Context, Entity, Subscription};
use minicode_connection::machines::MachineId;
use minicode_ui::photos::Decoded;

use crate::draft_files::DraftFile;
use crate::live::{Accepted, Live, Outcome};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DraftKey {
    pub environment: String,
    pub session: String,
}

#[derive(Clone, Debug, Default)]
struct Draft {
    text: String,
    files: Vec<DraftFile>,
    revision: u64,
}

#[derive(Debug, PartialEq, Eq)]
struct Submitted {
    send_id: String,
    revision: u64,
    files: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Drafts {
    values: HashMap<DraftKey, Draft>,
    submitted: HashMap<DraftKey, Submitted>,
}

impl Drafts {
    pub fn text(&self, key: &DraftKey) -> &str {
        self.values.get(key).map_or("", |draft| draft.text.as_str())
    }

    pub fn files(&self, key: &DraftKey) -> &[DraftFile] {
        self.values
            .get(key)
            .map_or(&[], |draft| draft.files.as_slice())
    }

    pub fn revision(&self, key: &DraftKey) -> u64 {
        self.values.get(key).map_or(0, |draft| draft.revision)
    }

    pub fn set(&mut self, key: &DraftKey, text: String) {
        let draft = self.values.entry(key.clone()).or_default();
        draft.text = text;
        draft.revision += 1;
    }

    pub fn set_files(&mut self, key: &DraftKey, files: Vec<DraftFile>) {
        let draft = self.values.entry(key.clone()).or_default();
        draft.files = files;
        draft.revision += 1;
    }

    pub fn photo(&mut self, id: &str, photo: Decoded) {
        for draft in self.values.values_mut() {
            for file in draft.files.iter_mut().filter(|file| file.id == id) {
                file.photo = Some(photo.clone());
            }
        }
    }

    pub fn submit(&mut self, key: &DraftKey, send_id: String, revision: u64, files: Vec<String>) {
        self.submitted.insert(
            key.clone(),
            Submitted {
                send_id,
                revision,
                files,
            },
        );
    }

    pub fn accepted(&mut self, send_id: &str) -> Option<DraftKey> {
        let key = self
            .submitted
            .iter()
            .find(|(_, submitted)| submitted.send_id == send_id)
            .map(|(key, _)| key.clone())?;
        let submitted = self.submitted.remove(&key)?;
        let draft = self.values.get_mut(&key)?;
        let unchanged = draft.revision == submitted.revision;
        draft
            .files
            .retain(|file| !unchanged && !submitted.files.contains(&file.id));
        draft.revision += 1;
        if !unchanged {
            return None;
        }
        draft.text.clear();
        Some(key)
    }
}

struct Held {
    live: Entity<Live>,
    send_id: String,
    machine: Option<MachineId>,
    home: bool,
    _accepted: Subscription,
    _settled: Subscription,
}

#[derive(Default)]
pub struct DraftStore {
    pub drafts: Drafts,
    held: HashMap<DraftKey, Held>,
}

fn refused_or_replaced(live: &Live, send_id: &str) -> bool {
    live.sending.as_ref().is_some_and(|sending| {
        sending.send_id != send_id || matches!(sending.outcome, Outcome::Refused(_))
    })
}

impl DraftStore {
    pub fn submit(
        &mut self,
        key: &DraftKey,
        send_id: String,
        revision: u64,
        files: Vec<String>,
        live: &Entity<Live>,
        cx: &mut Context<DraftStore>,
    ) {
        self.drafts.submit(key, send_id.clone(), revision, files);
        let accepted = cx.subscribe(live, |store, _, accepted: &Accepted, cx| {
            store.drafts.accepted(&accepted.send_id);
            store
                .held
                .retain(|_, held| held.send_id != accepted.send_id);
            cx.notify();
        });
        let settled = cx.observe(live, |store, live, cx| {
            let gone: Vec<DraftKey> = store
                .held
                .iter()
                .filter(|(_, held)| {
                    held.live == live && refused_or_replaced(live.read(cx), &held.send_id)
                })
                .map(|(key, _)| key.clone())
                .collect();
            for key in gone {
                store.held.remove(&key);
            }
        });
        let home = live.read(cx).follows().is_none();
        let machine = live.read(cx).machine().map(|(_, id)| id);
        self.held.insert(
            key.clone(),
            Held {
                live: live.clone(),
                send_id,
                machine,
                home,
                _accepted: accepted,
                _settled: settled,
            },
        );
        cx.notify();
    }

    pub fn side_live(&self, machine: &MachineId, session: &str) -> Option<Entity<Live>> {
        self.held
            .iter()
            .find(|(key, held)| {
                !held.home && held.machine.as_ref() == Some(machine) && key.session == session
            })
            .map(|(_, held)| held.live.clone())
    }

    pub fn home_live(&self, machine: &MachineId) -> Option<Entity<Live>> {
        self.held
            .values()
            .find(|held| held.home && held.machine.as_ref() == Some(machine))
            .map(|held| held.live.clone())
    }
}

#[cfg(test)]
mod tests;
