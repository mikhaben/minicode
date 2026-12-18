use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Output;

use serde::Deserialize;

use super::{HostConfig, HostError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperIdentity {
    Signed(String),
    AdHoc,
    NotApplicable,
}

pub trait ServiceTools: Send + Sync {
    fn process(&self, config: &HostConfig, args: &[&str]) -> Result<Output, HostError>;
    fn helper_identity(&self, payload: &Path) -> Result<HelperIdentity, HostError>;
}

#[derive(Deserialize)]
struct Manifest {
    version: u32,
    files: BTreeMap<String, serde_json::Value>,
}

pub fn bundled_bin(root: &Path) -> Result<PathBuf, HostError> {
    bundled_bin_for(root, std::env::consts::OS, std::env::consts::ARCH)
}

fn bundled_bin_for(root: &Path, os: &str, arch: &str) -> Result<PathBuf, HostError> {
    let target = match (os, arch) {
        ("macos", "aarch64") => "darwin-arm64",
        ("linux", "x86_64") => "linux-x64",
        ("linux", "aarch64") => "linux-arm64",
        _ => {
            return Err(HostError::new(
                "not_installed",
                format!("No bundled desktop host for platform {os}, arch {arch}"),
            ));
        }
    };
    let manifest: Manifest = read_json(&root.join("manifest.json"))?;
    let name = format!("{target}/minicode-host");
    if manifest.version != 1 || !manifest.files.contains_key(&name) || !root.join(&name).is_file() {
        return Err(HostError::new(
            "not_installed",
            format!(
                "{} carries no {name} (manifest version {})",
                root.display(),
                manifest.version
            ),
        ));
    }
    Ok(root.join(name))
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T, HostError> {
    let bytes = std::fs::read(path)
        .map_err(|error| HostError::new("not_installed", format!("{}: {error}", path.display())))?;
    serde_json::from_slice(&bytes)
        .map_err(|error| HostError::new("unavailable", format!("{}: {error}", path.display())))
}

#[cfg(test)]
mod payload_tests {
    #![allow(clippy::unwrap_used, reason = "synthetic fixture assertions")]
    use super::*;

    #[test]
    fn linux_bundled_binary_requires_the_matching_manifest_entry_and_file() {
        let root = std::env::temp_dir().join(format!("mc-payload-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        for (arch, target) in [("x86_64", "linux-x64"), ("aarch64", "linux-arm64")] {
            std::fs::write(root.join("manifest.json"), r#"{"version":1,"files":{}}"#).unwrap();
            assert_eq!(
                bundled_bin_for(&root, "linux", arch).unwrap_err().reason,
                "not_installed"
            );
            std::fs::write(
                root.join("manifest.json"),
                format!(r#"{{"version":1,"files":{{"{target}/minicode-host":{{}}}}}}"#),
            )
            .unwrap();
            assert_eq!(
                bundled_bin_for(&root, "linux", arch).unwrap_err().reason,
                "not_installed"
            );
            std::fs::create_dir(root.join(target)).unwrap();
            let bin = root.join(target).join("minicode-host");
            std::fs::write(&bin, "fixture").unwrap();
            assert_eq!(bundled_bin_for(&root, "linux", arch).unwrap(), bin);
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
