use minicode_protocol::backend::{MachineStorage, StorageLevel};

use super::monitor::format_bytes;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageNotice {
    pub level: StorageLevel,
    pub title: String,
    pub detail: String,
    pub dismissible: bool,
}

pub fn storage_notice(name: &str, storage: Option<&MachineStorage>) -> Option<StorageNotice> {
    let storage = storage?;
    let room = format!(
        "{} free of {}.",
        format_bytes(storage.available_bytes),
        format_bytes(storage.total_bytes)
    );
    let limit = format_bytes(storage.critical_bytes);
    match storage.level {
        StorageLevel::Critical => Some(StorageNotice {
            level: StorageLevel::Critical,
            title: format!("Disk full on {name}"),
            detail: format!(
                "{room} New worktrees and automation runs are paused below {limit}. Free space to continue."
            ),
            dismissible: false,
        }),
        StorageLevel::Low => Some(StorageNotice {
            level: StorageLevel::Low,
            title: format!("Disk almost full on {name}"),
            detail: format!(
                "{room} New worktrees and automation runs pause below {limit}. Free space before then."
            ),
            dismissible: true,
        }),
        StorageLevel::Ok | StorageLevel::Unknown => None,
    }
}

pub fn storage_dismiss_key(machine: &str, boot_id: &str) -> String {
    format!("{machine}:{boot_id}")
}
