use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::watch;

use crate::{TopicData, TopicItem};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::{folder_access, payload};
use minicode_protocol::backend::{FullDiskAccess, PermissionsReport, Platform};

pub(super) struct Machine {
    pub(super) platform: Platform,
    pub(super) executable: String,
    pub(super) full_disk_access: Option<FullDiskAccess>,
    pub(super) listed_as: Option<String>,
}

type ReadMachine = Arc<dyn Fn() -> Result<Machine, BackendError> + Send + Sync>;

pub(super) struct Permissions {
    read: ReadMachine,
    version: Mutex<u64>,
    tx: watch::Sender<TopicItem>,
}

impl Permissions {
    pub(super) fn new() -> Arc<Permissions> {
        Permissions::with(Arc::new(read_machine))
    }

    fn with(read: ReadMachine) -> Arc<Permissions> {
        Arc::new(Permissions {
            read,
            version: Mutex::default(),
            tx: watch::Sender::new(TopicItem {
                data: serde_json::Value::Null.into(),
                cursor: String::new(),
            }),
        })
    }

    pub(super) fn get(&self) -> Result<PermissionsReport, BackendError> {
        (self.read)().map(report)
    }

    pub(super) fn subscribe(&self) -> Result<watch::Receiver<TopicItem>, BackendError> {
        let now = self.get()?;
        let data = serde_json::to_value(&now)
            .expect("the permissions report is plain data and always serializes");
        let mut version = self.version.lock().unwrap_or_else(PoisonError::into_inner);
        self.tx.send_if_modified(|current| {
            if matches!(&current.data, TopicData::Value(current) if *current == data) {
                return false;
            }
            *version += 1;
            *current = TopicItem {
                data: data.into(),
                cursor: version.to_string(),
            };
            true
        });
        Ok(self.tx.subscribe())
    }
}

fn report(machine: Machine) -> PermissionsReport {
    PermissionsReport {
        platform: machine.platform,
        executable: machine.executable,
        full_disk_access: machine.full_disk_access,
        listed_as: machine.listed_as,
    }
}

fn read_machine() -> Result<Machine, BackendError> {
    let home = minicode_kernel::testing::user_home()?.ok_or_else(|| {
        BackendError::new(ErrorCode::Unavailable, "the daemon has no home folder")
    })?;
    let executable = std::env::current_exe().map_err(|error| {
        BackendError::new(
            ErrorCode::Unavailable,
            format!("cannot read the daemon's executable path: {error}"),
        )
    })?;
    let full_disk_access = folder_access::full_disk_access(&home).map_err(|error| {
        BackendError::new(
            ErrorCode::Internal,
            format!("cannot check Full Disk Access: {error}"),
        )
    })?;
    Ok(Machine {
        platform: super::platform(),
        listed_as: listed_as(&executable),
        executable: executable.to_string_lossy().into_owned(),
        full_disk_access: full_disk_access.map(|access| match access {
            folder_access::FullDiskAccess::On => FullDiskAccess::On,
            folder_access::FullDiskAccess::Off => FullDiskAccess::Off,
            folder_access::FullDiskAccess::Unknown => FullDiskAccess::Unknown,
        }),
    })
}

fn listed_as(executable: &Path) -> Option<String> {
    let contents = executable.parent()?.parent()?;
    let bundle = contents.parent()?;
    if executable.parent()?.file_name()? != "MacOS"
        || contents.file_name()? != "Contents"
        || bundle.extension()? != "app"
    {
        return None;
    }
    let plist = std::fs::read_to_string(contents.join("Info.plist")).ok()?;
    payload::bundle_name(&plist).map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn macos(access: Arc<Mutex<FullDiskAccess>>) -> ReadMachine {
        Arc::new(move || {
            Ok(Machine {
                platform: Platform::Darwin,
                executable: "/data/current/darwin-arm64/Minicode.app/Contents/MacOS/minicode-host"
                    .to_owned(),
                full_disk_access: Some(*access.lock().unwrap()),
                listed_as: Some("Minicode".to_owned()),
            })
        })
    }

    fn published(rx: &watch::Receiver<TopicItem>) -> (String, serde_json::Value) {
        let item = rx.borrow();
        (item.cursor.clone(), item.data.to_value())
    }

    #[test]
    fn a_mac_reports_full_disk_access_and_linux_reports_none() {
        let access = Arc::new(Mutex::new(FullDiskAccess::Off));
        assert_eq!(
            serde_json::to_value(Permissions::with(macos(access)).get().unwrap()).unwrap(),
            serde_json::json!({
                "platform": "darwin",
                "executable": "/data/current/darwin-arm64/Minicode.app/Contents/MacOS/minicode-host",
                "fullDiskAccess": "off",
                "listedAs": "Minicode",
            })
        );
        let linux = Permissions::with(Arc::new(|| {
            Ok(Machine {
                platform: Platform::Linux,
                executable: "/data/current/linux-x64/minicode-host".to_owned(),
                full_disk_access: None,
                listed_as: None,
            })
        }));
        assert_eq!(
            serde_json::to_value(linux.get().unwrap()).unwrap(),
            serde_json::json!({
                "platform": "linux",
                "executable": "/data/current/linux-x64/minicode-host",
            })
        );
    }

    #[test]
    fn each_subscribe_reads_full_disk_access_again() {
        let access = Arc::new(Mutex::new(FullDiskAccess::Off));
        let permissions = Permissions::with(macos(Arc::clone(&access)));
        let first = permissions.subscribe().unwrap();
        assert_eq!(published(&first).0, "1");
        assert_eq!(published(&first).1["fullDiskAccess"], "off");
        let again = permissions.subscribe().unwrap();
        assert_eq!(published(&again).0, "1");
        *access.lock().unwrap() = FullDiskAccess::On;
        let after = permissions.subscribe().unwrap();
        assert_eq!(published(&after).0, "2");
        assert_eq!(published(&after).1["fullDiskAccess"], "on");
        assert_eq!(published(&first).1["fullDiskAccess"], "on");
    }

    #[test]
    fn the_daemon_is_listed_under_its_bundles_name() {
        let root = tempfile::tempdir().unwrap();
        let bundle = root.path().join("Minicode.app/Contents");
        std::fs::create_dir_all(bundle.join("MacOS")).unwrap();
        std::fs::write(
            bundle.join("Info.plist"),
            "<dict>\n\t<key>CFBundleName</key>\n\t<string>Minicode Host</string>\n</dict>",
        )
        .unwrap();
        assert_eq!(
            listed_as(&bundle.join("MacOS/minicode-host")).as_deref(),
            Some("Minicode Host")
        );
        assert_eq!(listed_as(&root.path().join("minicode-host")), None);
        assert_eq!(listed_as(&bundle.join("Info.plist")), None);
    }
}
