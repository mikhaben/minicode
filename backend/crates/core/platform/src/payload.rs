use crate::fs::open_regular;
use minicode_kernel::error::{BackendError, ErrorCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

pub const HOST_FILE: &str = "minicode-host";
pub const MANIFEST: &str = "manifest.json";
pub const VERSION: &str = "version.json";
pub const MANIFEST_VERSION: u32 = 1;
pub const BINARY_MODE: u32 = 0o700;
pub const DATA_MODE: u32 = 0o600;

pub const BUNDLE_INFO: &str = "Info.plist";
pub const BUNDLE_SEAL: &str = "CodeResources";
pub const APP_BUNDLE: &str = "Minicode.app";
pub const APP_IDENTIFIER: &str = "com.minicode.desktop";
pub const APP_NAME: &str = "Minicode";
pub const AD_HOC_IDENTIFIER: &str = "com.minicode.host";
pub const AD_HOC_NAME: &str = "Minicode Host";
pub const HOME_ROOT: &str = ".minicode";
pub const HOST_DATA_DIR: &str = ".minicode/prod";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Darwin,
    Linux,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    Aarch64,
    X86_64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub name: &'static str,
    pub triple: &'static str,
    pub os: Os,
    pub arch: Arch,
}

pub const TARGETS: [Target; 3] = [
    Target {
        name: "darwin-arm64",
        triple: "aarch64-apple-darwin",
        os: Os::Darwin,
        arch: Arch::Aarch64,
    },
    Target {
        name: "linux-x64",
        triple: "x86_64-unknown-linux-gnu",
        os: Os::Linux,
        arch: Arch::X86_64,
    },
    Target {
        name: "linux-arm64",
        triple: "aarch64-unknown-linux-gnu",
        os: Os::Linux,
        arch: Arch::Aarch64,
    },
];

pub fn native_target() -> Option<Target> {
    target_for_platform(std::env::consts::OS, std::env::consts::ARCH).ok()
}

pub fn target_for_platform(system: &str, machine: &str) -> Result<Target, BackendError> {
    let os = match system {
        "macos" | "Darwin" => Some(Os::Darwin),
        "linux" | "Linux" => Some(Os::Linux),
        _ => None,
    };
    let arch = match machine {
        "aarch64" | "arm64" => Some(Arch::Aarch64),
        "x86_64" | "amd64" => Some(Arch::X86_64),
        _ => None,
    };
    TARGETS
        .into_iter()
        .find(|target| Some(target.os) == os && Some(target.arch) == arch)
        .ok_or_else(|| {
            BackendError::new(
                ErrorCode::Unsupported,
                format!(
                    "Minicode Host does not support {system}-{machine}; supported platforms: {}.",
                    TARGETS.map(|target| target.name).join(", ")
                ),
            )
            .with_reason("platform_unsupported")
        })
}

pub fn target_file_names(target: &str) -> &'static [&'static str] {
    match TARGETS.iter().find(|known| known.name == target) {
        Some(Target { os: Os::Darwin, .. }) => &[HOST_FILE, BUNDLE_INFO, BUNDLE_SEAL],
        Some(Target { os: Os::Linux, .. }) => &[HOST_FILE],
        None => &[],
    }
}

pub fn file_mode(file: &str) -> u32 {
    if file == HOST_FILE {
        BINARY_MODE
    } else {
        DATA_MODE
    }
}

pub fn bundle_member(file: &str) -> Option<&'static str> {
    match file {
        HOST_FILE => Some("Contents/MacOS/minicode-host"),
        BUNDLE_INFO => Some("Contents/Info.plist"),
        BUNDLE_SEAL => Some("Contents/_CodeSignature/CodeResources"),
        _ => None,
    }
}

pub fn bundle_executable(target_dir: &Path) -> PathBuf {
    target_dir
        .join(APP_BUNDLE)
        .join("Contents/MacOS")
        .join(HOST_FILE)
}

pub fn bundle_name(info_plist: &str) -> Option<&str> {
    let after = info_plist.split_once("<key>CFBundleName</key>")?.1;
    let value = after.trim_start().strip_prefix("<string>")?;
    Some(value.split_once("</string>")?.0)
}

pub fn members(target: &str) -> Vec<String> {
    [MANIFEST.to_owned(), VERSION.to_owned()]
        .into_iter()
        .chain(
            target_file_names(target)
                .iter()
                .map(|file| format!("{target}/{file}")),
        )
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub version: u32,
    pub files: BTreeMap<String, FileEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileEntry {
    pub sha256: String,
    pub size: u64,
    pub mode: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VersionFile {
    pub version: String,
    pub build_id: String,
    pub protocol: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamp: Option<Stamp>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Stamp {
    pub committed_at: i64,
    pub commit: String,
    pub dirty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct PayloadError {
    pub message: String,
}

impl minicode_kernel::LogCause for PayloadError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        "payload.invalid".into()
    }
}

pub fn payload_error(message: impl Into<String>) -> PayloadError {
    PayloadError {
        message: message.into(),
    }
}

#[derive(Debug, Clone)]
pub struct Payload {
    pub root: PathBuf,
    pub manifest_bytes: Vec<u8>,
    pub version_bytes: Vec<u8>,
    pub manifest: Manifest,
    pub version: VersionFile,
}

impl Payload {
    pub fn build_id(&self) -> &str {
        &self.version.build_id
    }

    pub fn target_files(&self, target: &str) -> Result<Vec<(String, &FileEntry)>, PayloadError> {
        let files = target_file_names(target);
        if files.is_empty() {
            return Err(payload_error(format!("{target} isn't a payload target")));
        }
        let entry = |file: &str| {
            let name = format!("{target}/{file}");
            let entry = self.manifest.files.get(&name);
            entry.map(|entry| (name, entry))
        };
        let missing = |file: &str| {
            payload_error(format!(
                "{} names no {target}/{file}, so it carries no {target} build",
                self.root.join(MANIFEST).display()
            ))
        };
        let (binary, bundle) = files.split_first().ok_or_else(|| missing(HOST_FILE))?;
        let mut found = vec![entry(binary).ok_or_else(|| missing(binary))?];
        let present: Vec<_> = bundle.iter().filter_map(|file| entry(file)).collect();
        if !present.is_empty() && present.len() != bundle.len() {
            let absent = bundle
                .iter()
                .find(|file| entry(file).is_none())
                .copied()
                .unwrap_or_default();
            return Err(missing(absent));
        }
        found.extend(present);
        Ok(found)
    }

    pub fn is_bundled(&self, target: &str) -> bool {
        target_file_names(target).get(1).is_some_and(|file| {
            self.manifest
                .files
                .contains_key(&format!("{target}/{file}"))
        })
    }
}

pub fn read_payload(root: &Path) -> Result<Option<Payload>, PayloadError> {
    let manifest_path = root.join(MANIFEST);
    let version_path = root.join(VERSION);
    let manifest_bytes = read_metadata(&manifest_path)?;
    let version_bytes = read_metadata(&version_path)?;
    let (manifest_bytes, version_bytes) = match (manifest_bytes, version_bytes) {
        (None, None) => return Ok(None),
        (Some(manifest), Some(version)) => (manifest, version),
        (Some(_), None) => {
            return Err(payload_error(format!(
                "{} is missing beside {}",
                version_path.display(),
                manifest_path.display()
            )));
        }
        (None, Some(_)) => {
            return Err(payload_error(format!(
                "{} is missing beside {}",
                manifest_path.display(),
                version_path.display()
            )));
        }
    };
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes).map_err(|error| {
        payload_error(format!("{} is malformed: {error}", manifest_path.display()))
    })?;
    let version: VersionFile = serde_json::from_slice(&version_bytes).map_err(|error| {
        payload_error(format!("{} is malformed: {error}", version_path.display()))
    })?;
    if manifest.version != MANIFEST_VERSION {
        return Err(payload_error(format!(
            "{}: expected format version {MANIFEST_VERSION}, actual {}",
            manifest_path.display(),
            manifest.version
        )));
    }
    for (name, entry) in &manifest.files {
        check_entry(&manifest_path, name, entry)?;
    }
    let build_id = hex::encode(Sha256::digest(&manifest_bytes));
    if version.build_id != build_id {
        return Err(payload_error(format!(
            "{}: expected buildId {build_id} (the SHA-256 of {}), actual {}",
            version_path.display(),
            manifest_path.display(),
            version.build_id
        )));
    }
    Ok(Some(Payload {
        root: root.to_owned(),
        manifest_bytes,
        version_bytes,
        manifest,
        version,
    }))
}

pub fn read_metadata(path: &Path) -> Result<Option<Vec<u8>>, PayloadError> {
    let file = open_regular(path)
        .map_err(|error| payload_error(format!("cannot read {}: {error}", path.display())))?;
    let Some(mut file) = file else {
        return Ok(None);
    };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|error| payload_error(format!("cannot read {}: {error}", path.display())))?;
    Ok(Some(bytes))
}

fn check_entry(manifest: &Path, name: &str, entry: &FileEntry) -> Result<(), PayloadError> {
    let file = name.split_once('/').and_then(|(target, file)| {
        target_file_names(target)
            .iter()
            .find(|known| **known == file)
    });
    let Some(file) = file else {
        return Err(payload_error(format!(
            "{} names {name}, which isn't a file of this payload layout",
            manifest.display()
        )));
    };
    let hex = entry.sha256.len() == 64
        && entry
            .sha256
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if !hex {
        return Err(payload_error(format!(
            "{}: {name}'s sha256 isn't 64 lowercase hex digits",
            manifest.display()
        )));
    }
    let mode = file_mode(file);
    if entry.mode != mode {
        return Err(payload_error(format!(
            "{}: {name}: expected mode {mode} (0o{mode:o}), actual {}",
            manifest.display(),
            entry.mode
        )));
    }
    Ok(())
}

fn digest(path: &Path) -> Result<Option<(String, u64)>, PayloadError> {
    let file = open_regular(path)
        .map_err(|error| payload_error(format!("cannot read {}: {error}", path.display())))?;
    let Some(file) = file else {
        return Ok(None);
    };
    hash_copy(file, None, path).map(Some)
}

pub fn hash_copy(
    source: File,
    mut copy: Option<&mut File>,
    path: &Path,
) -> Result<(String, u64), PayloadError> {
    let mut reader = BufReader::new(Checked::new(source));
    loop {
        let chunk = reader
            .fill_buf()
            .map_err(|error| payload_error(format!("cannot read {}: {error}", path.display())))?;
        if chunk.is_empty() {
            break;
        }
        if let Some(copy) = copy.as_deref_mut() {
            copy.write_all(chunk).map_err(|error| {
                payload_error(format!("cannot copy {}: {error}", path.display()))
            })?;
        }
        let read = chunk.len();
        reader.consume(read);
    }
    let (_, sha256, size) = reader.into_inner().finish();
    Ok((sha256, size))
}

pub fn verify_file(
    path: &Path,
    entry: &FileEntry,
    (sha256, size): &(String, u64),
) -> Result<(), PayloadError> {
    if *size != entry.size {
        return Err(payload_error(format!(
            "{}: expected size {}, actual {size}",
            path.display(),
            entry.size
        )));
    }
    if *sha256 != entry.sha256 {
        return Err(payload_error(format!(
            "{}: expected sha256 {}, actual {sha256}",
            path.display(),
            entry.sha256
        )));
    }
    Ok(())
}

pub fn verify_target(payload: &Payload, target: &str) -> Result<(), PayloadError> {
    for (name, entry) in payload.target_files(target)? {
        let path = payload.root.join(&name);
        let read = digest(&path)?
            .ok_or_else(|| payload_error(format!("{} is missing", path.display())))?;
        verify_file(&path, entry, &read)?;
    }
    Ok(())
}

impl Payload {
    pub fn check_release(
        &self,
        expected_version: &str,
        expected_protocol: u32,
    ) -> Result<(), PayloadError> {
        let file = self.root.join(VERSION);
        if self.version.version != expected_version {
            return Err(payload_error(format!(
                "{}: expected version {expected_version}, actual {}",
                file.display(),
                self.version.version
            )));
        }
        if self.version.protocol != expected_protocol {
            return Err(payload_error(format!(
                "{}: expected protocol {expected_protocol}, actual {}",
                file.display(),
                self.version.protocol
            )));
        }
        Ok(())
    }
}

pub fn read_and_check(
    root: &Path,
    expected_version: &str,
    expected_protocol: u32,
) -> Result<Option<Payload>, PayloadError> {
    let payload = read_payload(root)?;
    if let Some(payload) = &payload {
        payload.check_release(expected_version, expected_protocol)?;
    }
    Ok(payload)
}

pub struct Checked<R> {
    inner: R,
    hasher: Sha256,
    read: u64,
}

impl<R> Checked<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
            read: 0,
        }
    }
    pub fn finish(self) -> (R, String, u64) {
        (self.inner, hex::encode(self.hasher.finalize()), self.read)
    }
}

impl<R: Read> Read for Checked<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        self.hasher.update(&buf[..read]);
        self.read = self
            .read
            .saturating_add(u64::try_from(read).unwrap_or(u64::MAX));
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intel_mac_is_unsupported_locally_and_remotely() {
        for system in ["macos", "Darwin"] {
            let error = target_for_platform(system, "x86_64").unwrap_err();
            assert_eq!(error.code, ErrorCode::Unsupported);
            assert_eq!(error.reason.as_deref(), Some("platform_unsupported"));
            assert!(error.message.contains(&format!("{system}-x86_64")));
            assert!(
                error
                    .message
                    .contains("darwin-arm64, linux-x64, linux-arm64")
            );
        }
    }

    #[test]
    fn supported_platforms_resolve_rust_and_uname_names() {
        for (system, machine, expected) in [
            ("macos", "aarch64", "darwin-arm64"),
            ("Darwin", "arm64", "darwin-arm64"),
            ("linux", "x86_64", "linux-x64"),
            ("Linux", "amd64", "linux-x64"),
            ("linux", "aarch64", "linux-arm64"),
            ("Linux", "arm64", "linux-arm64"),
        ] {
            assert_eq!(target_for_platform(system, machine).unwrap().name, expected);
        }
    }

    fn entry(mode: u32) -> FileEntry {
        FileEntry {
            sha256: "0".repeat(64),
            size: 1,
            mode,
        }
    }

    fn check(name: &str, mode: u32) -> Result<(), PayloadError> {
        check_entry(Path::new("manifest.json"), name, &entry(mode))
    }

    #[test]
    fn apple_builds_carry_their_bundle_files() {
        assert_eq!(
            members("darwin-arm64"),
            [
                "manifest.json",
                "version.json",
                "darwin-arm64/minicode-host",
                "darwin-arm64/Info.plist",
                "darwin-arm64/CodeResources",
            ]
        );
        assert_eq!(
            members("linux-x64"),
            ["manifest.json", "version.json", "linux-x64/minicode-host"]
        );
        assert!(target_file_names("windows-x64").is_empty());
    }

    #[test]
    fn an_apple_build_is_a_bundle_or_the_bare_binary_but_not_half_a_bundle() {
        let payload = |files: &[&str]| Payload {
            root: PathBuf::from("/p"),
            manifest_bytes: Vec::new(),
            version_bytes: Vec::new(),
            manifest: Manifest {
                version: MANIFEST_VERSION,
                files: files
                    .iter()
                    .map(|file| (format!("darwin-arm64/{file}"), entry(file_mode(file))))
                    .collect(),
            },
            version: VersionFile {
                version: "0".to_owned(),
                build_id: String::new(),
                protocol: 1,
                stamp: None,
            },
        };
        let names = |payload: &Payload| -> Vec<String> {
            payload
                .target_files("darwin-arm64")
                .unwrap()
                .into_iter()
                .map(|(name, _)| name)
                .collect()
        };
        let bundled = payload(&[HOST_FILE, BUNDLE_INFO, BUNDLE_SEAL]);
        assert!(bundled.is_bundled("darwin-arm64"));
        assert_eq!(
            names(&bundled),
            [
                "darwin-arm64/minicode-host",
                "darwin-arm64/Info.plist",
                "darwin-arm64/CodeResources"
            ]
        );
        let bare = payload(&[HOST_FILE]);
        assert!(!bare.is_bundled("darwin-arm64"));
        assert_eq!(names(&bare), ["darwin-arm64/minicode-host"]);
        let half = payload(&[HOST_FILE, BUNDLE_INFO]);
        let error = half.target_files("darwin-arm64").unwrap_err();
        assert!(
            error
                .message
                .contains("names no darwin-arm64/CodeResources"),
            "{error}"
        );
        let error = payload(&[BUNDLE_INFO, BUNDLE_SEAL])
            .target_files("darwin-arm64")
            .unwrap_err();
        assert!(
            error
                .message
                .contains("names no darwin-arm64/minicode-host"),
            "{error}"
        );
    }

    #[test]
    fn each_file_has_its_own_mode_and_target() {
        check("darwin-arm64/minicode-host", BINARY_MODE).unwrap();
        check("darwin-arm64/Info.plist", DATA_MODE).unwrap();
        check("darwin-arm64/CodeResources", DATA_MODE).unwrap();
        check("linux-x64/minicode-host", BINARY_MODE).unwrap();
        for (name, mode) in [
            ("darwin-arm64/Info.plist", BINARY_MODE),
            ("darwin-arm64/minicode-host", DATA_MODE),
            ("linux-x64/Info.plist", DATA_MODE),
            ("Info.plist", DATA_MODE),
            ("darwin-arm64/../Info.plist", DATA_MODE),
        ] {
            assert!(check(name, mode).is_err(), "{name} with mode {mode:o}");
        }
    }

    #[test]
    fn a_bundles_name_is_its_cfbundlename() {
        let plist = "<dict>\n\t<key>CFBundleDisplayName</key>\n\t<string>Other</string>\n\t\
                     <key>CFBundleName</key>\n\t<string>Minicode Host</string>\n</dict>";
        assert_eq!(bundle_name(plist), Some("Minicode Host"));
        assert_eq!(bundle_name("<dict>\n</dict>"), None);
        assert_eq!(bundle_name("<key>CFBundleName</key><true/>"), None);
    }

    #[test]
    fn bundle_members_are_where_codesign_sealed_them() {
        assert_eq!(
            bundle_executable(Path::new("/d/darwin-arm64")),
            Path::new("/d/darwin-arm64/Minicode.app/Contents/MacOS/minicode-host")
        );
        assert_eq!(
            bundle_member(BUNDLE_SEAL),
            Some("Contents/_CodeSignature/CodeResources")
        );
        assert_eq!(bundle_member(BUNDLE_INFO), Some("Contents/Info.plist"));
        assert_eq!(bundle_member(MANIFEST), None);
    }
}
