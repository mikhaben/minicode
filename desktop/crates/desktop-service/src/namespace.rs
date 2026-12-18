use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{HostConfig, HostError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Namespace {
    Dev,
    Prod,
}

impl Namespace {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dev => "dev",
            Self::Prod => "prod",
        }
    }

    pub fn parse(debug: bool, value: Option<&str>) -> Result<Self, HostError> {
        match value {
            Some("dev") => Ok(Self::Dev),
            Some("prod") => Ok(Self::Prod),
            None if debug => Ok(Self::Dev),
            None => Ok(Self::Prod),
            Some(other) => Err(HostError::new(
                "unavailable",
                format!("MINICODE_NAMESPACE={other}; use dev or prod"),
            )),
        }
    }
}

pub fn data_dir(home: &Path, namespace: Namespace) -> PathBuf {
    home.join(match namespace {
        Namespace::Dev => ".minicode/dev",
        Namespace::Prod => ".minicode/prod",
    })
}

pub fn resolve(
    debug: bool,
    namespace: Option<&str>,
    bin: Option<PathBuf>,
    home: &Path,
) -> Result<HostConfig, HostError> {
    let namespace = Namespace::parse(debug, namespace)?;
    let data_dir = data_dir(home, namespace);
    let bin = match bin {
        Some(bin) => bin,
        None if debug => {
            return Err(HostError::new(
                "not_installed",
                "Set MINICODE_HOST_BIN to the development daemon binary",
            ));
        }
        None => {
            return Err(HostError::new(
                "not_installed",
                "The bundled host payload is not installed.",
            ));
        }
    };
    Ok(HostConfig {
        bin,
        namespace,
        data_dir,
    })
}

pub fn from_env(
    debug: bool,
    home: &Path,
    var: impl Fn(&str) -> Option<OsString>,
) -> Result<HostConfig, HostError> {
    let namespace = var("MINICODE_NAMESPACE");
    let namespace = namespace
        .as_deref()
        .map(|value| {
            value
                .to_str()
                .ok_or_else(|| HostError::new("unavailable", "MINICODE_NAMESPACE is not UTF-8"))
        })
        .transpose()?;
    resolve(
        debug,
        namespace,
        var("MINICODE_HOST_BIN").map(PathBuf::from),
        home,
    )
}
