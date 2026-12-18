use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::connection::ConnectError;
use minicode_protocol::Namespace;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EndpointRecord {
    pub pid: u32,
    pub boot_id: String,
    pub namespace: Namespace,
    pub socket: PathBuf,
    pub port: u16,
    pub protocol: u32,
    pub build: String,
}

pub fn read_endpoint(path: &Path) -> Result<EndpointRecord, ConnectError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(ConnectError::NotRunning);
        }
        Err(error) => {
            return Err(ConnectError::Io(format!(
                "cannot read {}: {error}",
                path.display()
            )));
        }
    };
    serde_json::from_str(&text)
        .map_err(|error| ConnectError::Io(format!("{} is malformed: {error}", path.display())))
}
