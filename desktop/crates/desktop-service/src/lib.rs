use std::path::PathBuf;

use serde::Serialize;

pub mod daemon;
mod lifecycle;
pub mod namespace;
#[cfg(not(test))]
mod native;
pub mod paths;
pub mod service;
pub mod status;
pub mod ticket;

pub use lifecycle::{Lifecycle, LocalPolicy, Reason, UpdateOutcome};
pub use namespace::Namespace;
#[cfg(not(test))]
pub use native::NativeTools;
pub use paths::LifecyclePaths;
pub use service::{HelperIdentity, ServiceTools};
pub use status::{Order, ServiceStatus, State};

#[derive(Debug, Clone)]
pub struct HostConfig {
    pub bin: PathBuf,
    pub namespace: namespace::Namespace,
    pub data_dir: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostError {
    pub reason: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity_changed: Option<bool>,
}

impl HostError {
    pub fn new(reason: &str, message: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            message: message.into(),
            identity_changed: None,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectInfo {
    pub url: String,
    pub ticket: String,
    pub identity_changed: Option<bool>,
    #[serde(skip)]
    pub status: Option<ServiceStatus>,
}

#[cfg(all(test, unix))]
mod tests;
