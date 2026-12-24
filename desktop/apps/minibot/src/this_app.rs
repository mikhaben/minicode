use std::path::{Path, PathBuf};

use gpui::Global;
use minicode_app_client::rules::backend_labels::MachineRelease;
use minicode_app_client::rules::machines::{
    MachineIdentityChange, adopt_device_identity, device_name_problem, edit_device_identity,
    is_machine_icon,
};
use minicode_connection::minicode_protocol::auth::DeviceIdentity;
use minicode_connection::peers::PeerIdentity;

pub const DEFAULT_NAME: &str = "Mini Mac";
pub const IDENTITY_FILE: &str = "device-identity.json";

pub fn release() -> MachineRelease {
    minicode_release::app_release(env!("CARGO_PKG_VERSION"))
}

pub fn default_identity() -> DeviceIdentity {
    DeviceIdentity {
        name: DEFAULT_NAME.into(),
        icon: None,
        updated_at: 0,
    }
}

pub fn parse_identity(raw: &str) -> DeviceIdentity {
    serde_json::from_str::<DeviceIdentity>(raw)
        .ok()
        .filter(|identity| device_name_problem(&identity.name).is_none())
        .map(|identity| DeviceIdentity {
            icon: identity.icon.filter(|icon| is_machine_icon(Some(icon))),
            ..identity
        })
        .unwrap_or_else(default_identity)
}

pub fn peer_identity(identity: &DeviceIdentity) -> PeerIdentity {
    PeerIdentity {
        name: identity.name.clone(),
        icon: identity.icon.clone(),
        updated_at: identity.updated_at,
    }
}

pub struct ThisApp {
    path: PathBuf,
    identity: DeviceIdentity,
}

impl Global for ThisApp {}

impl ThisApp {
    pub fn load(root: &Path) -> Self {
        let path = root.join(IDENTITY_FILE);
        let identity = std::fs::read_to_string(&path)
            .map_or_else(|_| default_identity(), |raw| parse_identity(&raw));
        Self { path, identity }
    }

    pub fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }

    pub fn cache_dir(&self) -> Option<PathBuf> {
        self.path.parent().map(|root| root.join("cache"))
    }

    fn keep(&mut self, next: DeviceIdentity) -> Result<DeviceIdentity, String> {
        let bytes = serde_json::to_vec(&next).map_err(|error| error.to_string())?;
        let pending = self.path.with_extension("json.pending");
        self.path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&pending, bytes))
            .and_then(|()| std::fs::rename(&pending, &self.path))
            .map_err(|error| format!("Not saved to {}: {error}", self.path.display()))?;
        self.identity = next.clone();
        Ok(next)
    }

    pub fn save(
        &mut self,
        change: &MachineIdentityChange,
        now: i64,
    ) -> Result<DeviceIdentity, String> {
        let next = edit_device_identity(&self.identity, change, now)?;
        self.keep(next)
    }

    pub fn adopt(&mut self, remote: &DeviceIdentity) -> Option<DeviceIdentity> {
        let next = adopt_device_identity(&self.identity, remote)?;
        self.keep(next).ok()
    }
}
