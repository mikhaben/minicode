use std::collections::{BTreeMap, BTreeSet, HashSet};

use gpui::{AnyElement, App, Context, Global, IntoElement};
use minicode_app_client::rules::machine_storage::{
    StorageNotice, storage_dismiss_key, storage_notice,
};
use minicode_connection::minicode_protocol::backend::{MachineStorage, StorageLevel};
use minicode_ui::notice::{NoticeShell, NoticeTone};

use super::super::Workspace;
use crate::device::WriteFailure;
use crate::notice::cards::actions::ActionNotice;

pub(crate) const STORAGE_DEVICE: &str = "storage-device";

pub(crate) const DEVICE_SETTINGS: &str = "save-device-settings";

#[derive(Default)]
pub(crate) struct Disks {
    machines: BTreeMap<String, Disk>,
    full_saves: BTreeSet<String>,
}

#[derive(Default)]
pub(crate) struct DismissedDisks(HashSet<String>);

impl Global for DismissedDisks {}

struct Disk {
    boot_id: String,
    storage: Option<MachineStorage>,
}

pub(crate) struct SaveFailure {
    pub key: String,
    pub title: String,
    pub name: String,
    pub reason: String,
    pub path: Option<String>,
    pub storage_full: bool,
}

impl Disks {
    pub(crate) fn note(
        &mut self,
        machine: &str,
        boot_id: String,
        storage: Option<MachineStorage>,
    ) -> bool {
        let shown = |storage: Option<&MachineStorage>| storage_notice("", storage);
        let changed = self.machines.get(machine).is_none_or(|disk| {
            disk.boot_id != boot_id || shown(disk.storage.as_ref()) != shown(storage.as_ref())
        });
        self.machines
            .insert(machine.to_owned(), Disk { boot_id, storage });
        changed
    }

    pub(crate) fn keep(&mut self, machines: &dyn Fn(&str) -> bool) {
        self.machines.retain(|machine, _| machines(machine));
    }

    fn critical(&self, machine: Option<&str>) -> bool {
        machine
            .and_then(|machine| self.machines.get(machine))
            .and_then(|disk| disk.storage.as_ref())
            .is_some_and(|storage| storage.level == StorageLevel::Critical)
    }
}

impl Workspace {
    pub(crate) fn storage_notices(&self, cx: &App) -> Vec<(String, String, StorageNotice)> {
        let disks = &self.machine_states.disks;
        let dismissed = cx.try_global::<DismissedDisks>();
        disks
            .machines
            .iter()
            .filter_map(|(machine, disk)| {
                let fallback = if self.environment_id.as_deref() == Some(machine.as_str()) {
                    crate::notice::THIS_COMPUTER
                } else {
                    machine.as_str()
                };
                let name = self.identity_name(Some(machine), fallback, true);
                let notice = storage_notice(&name, disk.storage.as_ref())?;
                let key = storage_dismiss_key(machine, &disk.boot_id);
                let hidden = notice.dismissible
                    && dismissed.is_some_and(|dismissed| dismissed.0.contains(&key));
                (!hidden).then(|| (machine.clone(), key, notice))
            })
            .collect()
    }

    pub(crate) fn render_storage_notices(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        self.storage_notices(cx)
            .into_iter()
            .map(|(machine, key, notice)| self.storage_shell(&machine, key, notice, cx))
            .collect()
    }

    fn storage_shell(
        &self,
        machine: &str,
        key: String,
        notice: StorageNotice,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tone = if notice.level == StorageLevel::Critical {
            NoticeTone::Error
        } else {
            NoticeTone::Warn
        };
        let shell = NoticeShell::new(
            format!("storage-notice-{machine}"),
            notice.title.clone(),
            notice.title.clone(),
        )
        .tone(tone)
        .footer(notice.detail);
        if !notice.dismissible {
            return shell.into_any_element();
        }
        shell
            .on_dismiss(
                format!("Dismiss: {}", notice.title),
                false,
                cx.listener(move |_, _, _, cx| {
                    cx.default_global::<DismissedDisks>().0.insert(key.clone());
                    cx.refresh_windows();
                }),
            )
            .into_any_element()
    }

    pub(crate) fn note_storage(
        &mut self,
        machine: &str,
        boot_id: String,
        storage: Option<MachineStorage>,
        cx: &mut Context<Self>,
    ) {
        if self.machine_states.disks.note(machine, boot_id, storage) {
            if self
                .machine_states
                .disks
                .critical(self.environment_id.as_deref())
            {
                self.cards.dismiss_action(STORAGE_DEVICE, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn save_failed(&mut self, failure: SaveFailure, cx: &mut Context<Self>) {
        if !failure.storage_full {
            return self.cards.show_action(
                ActionNotice {
                    key: failure.key,
                    title: failure.title,
                    name: failure.name,
                    reason: failure.reason,
                    path: failure.path,
                    action: None,
                },
                cx,
            );
        }
        eprintln!(
            "storage full: {} could not be saved: {}",
            failure.name, failure.reason
        );
        self.cards.dismiss_action(&failure.key, cx);
        self.machine_states.disks.full_saves.insert(failure.key);
        if self
            .machine_states
            .disks
            .critical(self.environment_id.as_deref())
        {
            return;
        }
        self.cards.show_action(
            ActionNotice {
                key: STORAGE_DEVICE.into(),
                title: format!("{}’s disk is full", crate::notice::THIS_COMPUTER),
                name: failure.name,
                reason: "Free space on this Mac. Minicode saves it again with the next change."
                    .into(),
                path: failure.path,
                action: None,
            },
            cx,
        );
    }

    pub(crate) fn device_saved(&mut self, saved: Result<(), WriteFailure>, cx: &mut Context<Self>) {
        let failure = match saved {
            Ok(()) => return self.saved(DEVICE_SETTINGS, cx),
            Err(failure) => failure,
        };
        self.save_failed(
            SaveFailure {
                key: DEVICE_SETTINGS.into(),
                title: "Couldn’t save this Mac’s settings".into(),
                name: "Device settings".into(),
                reason: failure.reason,
                path: None,
                storage_full: failure.storage_full,
            },
            cx,
        );
    }

    pub(crate) fn saved(&mut self, key: &str, cx: &mut Context<Self>) {
        self.cards.dismiss_action(key, cx);
        let disks = &mut self.machine_states.disks;
        if disks.full_saves.remove(key) && disks.full_saves.is_empty() {
            self.cards.dismiss_action(STORAGE_DEVICE, cx);
        }
    }
}

#[cfg(test)]
#[path = "machine_states_storage_tests.rs"]
mod tests;
