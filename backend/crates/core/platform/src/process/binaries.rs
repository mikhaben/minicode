use std::collections::HashSet;
use std::ffi::OsStr;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use super::LoginEnvironment;
use super::login_env::{SHELL_TIMEOUT, binary_dir_first, home_of, install_dirs};
use super::probe::{ProbeError, run_probe};
use minicode_kernel::env::is_scrubbed;
use minicode_kernel::{EnvMap, GuardConfig, LimitExceeded};

const HARNESS_BINARIES_ENV: &str = "MINICODE_HARNESS_BINARIES";

const MARKER_BYTES: u64 = 64 * 1024;

const VERSION_TIMEOUT: Duration = Duration::from_secs(15);

const HELP_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy)]
pub struct BinaryQuery<'a> {
    pub name: &'a str,
    pub also: &'a [&'a str],
    pub configured: Option<&'a Path>,
    pub version_names_itself: bool,
    pub markers: &'a [&'a str],
    pub package_names: &'a [&'a str],
    pub help_markers: &'a [&'a str],
    pub native_place: &'a [&'a str],
}

#[derive(Debug, thiserror::Error)]
pub enum BinaryError {
    #[error("the configured {name} binary path must be absolute and non-empty: {path:?}")]
    NotAbsolute { name: String, path: PathBuf },
    #[error("the configured path is not a {name} binary: {}", path.display())]
    WrongName { name: String, path: PathBuf },
    #[error("the configured path is not a valid {name} binary: {}", path.display())]
    Invalid { name: String, path: PathBuf },
    #[error("the configured {name} binary returned an invalid version: {output:?}")]
    Version { name: String, output: String },
    #[error("`{} {arg}` failed: {message}", path.display())]
    Probe {
        path: PathBuf,
        arg: &'static str,
        message: String,
    },
    #[error("`{} {arg}` printed too much{}: {limit}", path.display(), unconfirmed(cleanup))]
    ProbeOutput {
        path: PathBuf,
        arg: &'static str,
        limit: LimitExceeded,
        cleanup: Option<String>,
    },
    #[error(transparent)]
    Refused(minicode_kernel::error::BackendError),
    #[error("launcher package {}: {limit}", path.display())]
    ManifestOutput { path: PathBuf, limit: LimitExceeded },
    #[error("{HARNESS_BINARIES_ENV}: {0}")]
    TestMap(String),
    #[error("harness binary lookup on PATH is disabled in test mode")]
    PathDisabled,
    #[error(
        "{name} is not installed on this machine or is missing from its PATH (searched {}){}",
        list(searched),
        dropped(*login_timed_out)
    )]
    NotFound {
        name: String,
        searched: Vec<PathBuf>,
        login_timed_out: bool,
    },
}

fn dropped(login_timed_out: bool) -> String {
    if !login_timed_out {
        return String::new();
    }
    format!(
        "; the login shell's PATH was left out because the shell did not finish within \
         login_shell_ms={}",
        SHELL_TIMEOUT.as_millis()
    )
}

fn unconfirmed(cleanup: &Option<String>) -> String {
    match cleanup {
        Some(cleanup) => format!(", then its process tree couldn't be confirmed gone ({cleanup})"),
        None => String::new(),
    }
}

fn list(dirs: &[PathBuf]) -> String {
    dirs.iter()
        .map(|dir| dir.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

struct MarkerSpec {
    name: String,
    markers: Vec<String>,
    package_names: Vec<String>,
}

impl MarkerSpec {
    fn from_query(q: &BinaryQuery<'_>) -> Self {
        Self {
            name: q.name.to_owned(),
            markers: q
                .markers
                .iter()
                .map(|marker| (*marker).to_owned())
                .collect(),
            package_names: q
                .package_names
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
        }
    }
}

enum SearchOutcome {
    Found(PathBuf),
    Error(BinaryError),
    Searched(Vec<PathBuf>),
}

enum ConfiguredCheck {
    Validated(PathBuf),
    NeedsProbe {
        fingerprint: Fingerprint,
        marked: bool,
    },
}

fn blocking_join_error(error: tokio::task::JoinError) -> BinaryError {
    BinaryError::Refused(minicode_kernel::error::BackendError::new(
        minicode_kernel::error::ErrorCode::Internal,
        format!("binary lookup worker failed: {error}"),
    ))
}

pub async fn resolve_binary(
    q: BinaryQuery<'_>,
    login: &LoginEnvironment,
    guard: &GuardConfig,
) -> Result<PathBuf, BinaryError> {
    if let Some(configured) = q.configured {
        return configured_binary(&q, configured, login, guard).await;
    }
    if login.test_mode() {
        return test_binary(q.name, login.inherited())?.ok_or(BinaryError::PathDisabled);
    }
    let env = login.get().await;
    let spec = MarkerSpec::from_query(&q);
    let names: Vec<String> = q
        .also
        .iter()
        .copied()
        .chain([q.name])
        .map(str::to_owned)
        .collect();
    let outcome = tokio::task::spawn_blocking(move || {
        let dirs = install_dirs(home_of(&env), &env);
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let failure = std::cell::RefCell::new(None);
        let found = resolve_named(&name_refs, &dirs, &env, &|candidate, name| match marked(
            &spec, candidate, name,
        ) {
            Ok(accepted) => accepted,
            Err(error) => {
                failure.replace(Some(error));
                false
            }
        });
        match found {
            Ok(path) => SearchOutcome::Found(path),
            Err(searched) => match failure.into_inner() {
                Some(error) => SearchOutcome::Error(error),
                None => SearchOutcome::Searched(searched),
            },
        }
    })
    .await
    .map_err(blocking_join_error)?;
    match outcome {
        SearchOutcome::Found(path) => Ok(path),
        SearchOutcome::Error(error) => Err(error),
        SearchOutcome::Searched(searched) => Err(BinaryError::NotFound {
            name: q.name.to_owned(),
            searched,
            login_timed_out: login.login_path_timed_out().await,
        }),
    }
}

fn test_binary(name: &str, env: &EnvMap) -> Result<Option<PathBuf>, BinaryError> {
    let Some(map) = env.0.get(OsStr::new(HARNESS_BINARIES_ENV)) else {
        return Ok(None);
    };
    let map = map
        .to_str()
        .ok_or_else(|| BinaryError::TestMap("not valid UTF-8".to_owned()))?;
    for entry in map.split(',').filter(|entry| !entry.is_empty()) {
        let (id, path) = entry
            .split_once('=')
            .filter(|(id, path)| !id.is_empty() && !path.is_empty())
            .ok_or_else(|| BinaryError::TestMap(format!("{entry:?} is not <id>=<path>")))?;
        if id == name {
            return std::path::absolute(path)
                .map(Some)
                .map_err(|error| BinaryError::TestMap(format!("{path}: {error}")));
        }
    }
    Ok(None)
}

async fn configured_binary(
    q: &BinaryQuery<'_>,
    path: &Path,
    login: &LoginEnvironment,
    guard: &GuardConfig,
) -> Result<PathBuf, BinaryError> {
    let name = q.name.to_owned();
    if !path.is_absolute() || path.as_os_str().as_bytes().contains(&0) {
        return Err(BinaryError::NotAbsolute {
            name,
            path: path.to_owned(),
        });
    }
    let named = path
        .file_name()
        .and_then(OsStr::to_str)
        .filter(|file| *file == q.name || q.also.contains(file));
    let Some(file_name) = named else {
        return Err(BinaryError::WrongName {
            name,
            path: path.to_owned(),
        });
    };
    let file_name = file_name.to_owned();
    let check_path = path.to_owned();
    let spec = MarkerSpec::from_query(q);
    let no_help_markers = q.help_markers.is_empty();
    let (fingerprint, marked) = match tokio::task::spawn_blocking(move || {
        let invalid = || BinaryError::Invalid {
            name: spec.name.clone(),
            path: check_path.clone(),
        };
        let meta = std::fs::metadata(&check_path).map_err(|_| invalid())?;
        if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
            return Err(invalid());
        }
        let fingerprint = Fingerprint {
            name: spec.name.clone(),
            path: check_path.clone(),
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.size(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
        };
        if validated().contains(&fingerprint) {
            return Ok(ConfiguredCheck::Validated(check_path));
        }
        let marked = marked(&spec, &check_path, &file_name)?;
        if !marked && no_help_markers {
            return Err(invalid());
        }
        Ok(ConfiguredCheck::NeedsProbe {
            fingerprint,
            marked,
        })
    })
    .await
    .map_err(blocking_join_error)??
    {
        ConfiguredCheck::Validated(path) => return Ok(path),
        ConfiguredCheck::NeedsProbe {
            fingerprint,
            marked,
        } => (fingerprint, marked),
    };
    let invalid = || BinaryError::Invalid {
        name: q.name.to_owned(),
        path: path.to_owned(),
    };
    let env = probe_environment(login, q.native_place, path).await;
    let version = probe(path, "--version", VERSION_TIMEOUT, &env, guard)
        .await?
        .to_lowercase();
    if !has_version_token(&version) || (q.version_names_itself && !version.contains(q.name)) {
        return Err(BinaryError::Version {
            name,
            output: version.trim().to_owned(),
        });
    }
    if !marked {
        let help = probe(path, "--help", HELP_TIMEOUT, &env, guard)
            .await?
            .to_lowercase();
        if !q.help_markers.iter().all(|marker| help.contains(marker)) {
            return Err(invalid());
        }
    }
    validated().insert(fingerprint);
    Ok(path.to_owned())
}

pub async fn binary_version(
    path: &Path,
    login: &LoginEnvironment,
    guard: &GuardConfig,
    native_place: &[&str],
) -> Result<String, BinaryError> {
    let env = probe_environment(login, native_place, path).await;
    let version = probe(path, "--version", VERSION_TIMEOUT, &env, guard).await?;
    Ok(version.trim().to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Fingerprint {
    name: String,
    path: PathBuf,
    dev: u64,
    ino: u64,
    size: u64,
    mtime: (i64, i64),
}

struct Validated(Mutex<HashSet<Fingerprint>>);

impl Validated {
    fn contains(&self, fingerprint: &Fingerprint) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(fingerprint)
    }

    fn insert(&self, fingerprint: Fingerprint) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(fingerprint);
    }
}

fn validated() -> &'static Validated {
    static VALIDATED: OnceLock<Validated> = OnceLock::new();
    VALIDATED.get_or_init(|| Validated(Mutex::new(HashSet::new())))
}

fn has_version_token(output: &str) -> bool {
    output.split_whitespace().any(|token| {
        let token = token.strip_prefix('v').unwrap_or(token);
        let (number, suffix) = match token.split_once('-') {
            Some((number, suffix)) => (number, Some(suffix)),
            None => (token, None),
        };
        let parts: Vec<&str> = number.split('.').collect();
        let number_ok = parts.len() == 3
            && parts
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()));
        let suffix_ok = suffix.is_none_or(|suffix| {
            !suffix.is_empty()
                && suffix.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-')
                })
        });
        number_ok && suffix_ok
    })
}

async fn probe_environment(
    login: &LoginEnvironment,
    native_place: &[&str],
    binary: &Path,
) -> EnvMap {
    let mut env = login.get().await;
    env.0.retain(|key, _| !is_scrubbed(key));
    for key in native_place {
        env.0.remove(std::ffi::OsStr::new(key));
    }
    binary_dir_first(&mut env, binary);
    env
}

async fn probe(
    path: &Path,
    arg: &'static str,
    limit: Duration,
    env: &EnvMap,
    guard: &GuardConfig,
) -> Result<String, BinaryError> {
    let failed = |message: String| BinaryError::Probe {
        path: path.to_owned(),
        arg,
        message,
    };
    let output = run_probe(path, &[arg], env, guard, Path::new("/"), limit)
        .await
        .map_err(|error| {
            if let Some((limit, cleanup)) = error.output_limit() {
                return BinaryError::ProbeOutput {
                    path: path.to_owned(),
                    arg,
                    limit,
                    cleanup: cleanup.map(ToString::to_string),
                };
            }
            match error {
                ProbeError::Spawn(super::ProcessError::Refused(refused)) => {
                    BinaryError::Refused(refused)
                }
                error => failed(error.to_string()),
            }
        })?;
    if output.exit.code != Some(0) {
        return Err(failed(format!("exited with {}", output.exit)));
    }
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    if arg == "--help" {
        text.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    Ok(text)
}

pub fn resolve_named(
    names: &[&str],
    extra_dirs: &[PathBuf],
    env: &EnvMap,
    accept: &dyn Fn(&Path, &str) -> bool,
) -> Result<PathBuf, Vec<PathBuf>> {
    let path = env.0.get(OsStr::new("PATH"));
    let dirs = path
        .into_iter()
        .flat_map(std::env::split_paths)
        .chain(extra_dirs.iter().cloned())
        .map(unquote);
    let mut searched = Vec::new();
    let mut seen = HashSet::new();
    for dir in dirs {
        if dir.as_os_str().is_empty() || !seen.insert(dir.clone()) {
            continue;
        }
        for name in names {
            let candidate = dir.join(name);
            if is_executable(&candidate) && accept(&candidate, name) {
                return Ok(candidate);
            }
        }
        searched.push(dir);
    }
    Err(searched)
}

fn marked(spec: &MarkerSpec, path: &Path, name: &str) -> Result<bool, BinaryError> {
    let markers: Vec<&str> = spec.markers.iter().map(String::as_str).collect();
    if name != spec.name || markers.is_empty() || file_contains(path, &markers, MARKER_BYTES) {
        return Ok(true);
    }
    if spec.package_names.is_empty() {
        return Ok(false);
    }
    let Ok(canonical) = std::fs::canonicalize(path) else {
        return Ok(false);
    };
    let boundary = if minicode_kernel::testing::test_mode() {
        let root = minicode_kernel::testing::test_root().map_err(|error| {
            BinaryError::Refused(
                minicode_kernel::error::BackendError::new(
                    minicode_kernel::error::ErrorCode::Internal,
                    error.to_string(),
                )
                .with_reason("outside_test_root"),
            )
        })?;
        Some(std::fs::canonicalize(root).map_err(|error| {
            BinaryError::Refused(
                minicode_kernel::error::BackendError::new(
                    minicode_kernel::error::ErrorCode::Internal,
                    error.to_string(),
                )
                .with_reason("outside_test_root"),
            )
        })?)
    } else {
        None
    };
    for dir in canonical.parent().into_iter().flat_map(Path::ancestors) {
        if boundary.as_ref().is_some_and(|root| !dir.starts_with(root)) {
            break;
        }
        let manifest = dir.join("package.json");
        minicode_kernel::testing::require_contained(&manifest).map_err(|error| {
            BinaryError::Refused(
                minicode_kernel::error::BackendError::new(
                    minicode_kernel::error::ErrorCode::Internal,
                    error.to_string(),
                )
                .with_reason("outside_test_root"),
            )
        })?;
        let file = match crate::fs::open_regular_nonblocking(&manifest) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Ok(false),
        };
        let mut bytes = Vec::new();
        if file.take(MARKER_BYTES + 1).read_to_end(&mut bytes).is_err() {
            return Ok(false);
        }
        if bytes.len() as u64 > MARKER_BYTES {
            return Err(BinaryError::ManifestOutput {
                path: manifest,
                limit: LimitExceeded {
                    name: "launcher_package_bytes",
                    limit: MARKER_BYTES,
                    actual: bytes.len() as u64,
                },
            });
        }
        return Ok(serde_json::from_slice::<serde_json::Value>(&bytes)
            .ok()
            .and_then(|value| {
                value
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned)
            })
            .is_some_and(|name| spec.package_names.iter().any(|expected| expected == &name)));
    }
    Ok(false)
}

pub fn file_contains(path: &Path, markers: &[&str], max_bytes: u64) -> bool {
    let markers: Vec<Vec<u8>> = markers
        .iter()
        .filter_map(|marker| latin1_lower(marker))
        .filter(|marker| !marker.is_empty())
        .collect();
    let Some(keep) = markers.iter().map(Vec::len).max() else {
        return false;
    };
    let Ok(file) = crate::fs::open_regular_nonblocking(path) else {
        return false;
    };
    let mut file = file.take(max_bytes);
    let mut window: Vec<u8> = Vec::with_capacity(READ_CHUNK + keep);
    let mut chunk = vec![0; READ_CHUNK];
    loop {
        let read = match file.read(&mut chunk) {
            Ok(0) | Err(_) => return false,
            Ok(read) => read,
        };
        window.extend(chunk[..read].iter().map(|&b| fold_latin1(b)));
        if markers
            .iter()
            .any(|marker| window.windows(marker.len()).any(|w| w == marker.as_slice()))
        {
            return true;
        }
        let tail = window.len().saturating_sub(keep - 1);
        window.drain(..tail);
    }
}

const READ_CHUNK: usize = 64 * 1024;

fn latin1_lower(marker: &str) -> Option<Vec<u8>> {
    marker
        .chars()
        .map(|c| u8::try_from(u32::from(c)).ok().map(fold_latin1))
        .collect()
}

fn fold_latin1(b: u8) -> u8 {
    match b {
        b'A'..=b'Z' | 0xC0..=0xD6 | 0xD8..=0xDE => b + 0x20,
        _ => b,
    }
}

fn unquote(dir: PathBuf) -> PathBuf {
    match dir.to_str() {
        Some(text) => {
            let text = text.strip_prefix('"').unwrap_or(text);
            PathBuf::from(text.strip_suffix('"').unwrap_or(text))
        }
        None => dir,
    }
}

pub fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::install_dirs;

    #[test]
    fn home_directories_come_before_system_ones() {
        let home = Path::new("/home/u");
        let got: Vec<String> = install_dirs(Some(home), &EnvMap::default())
            .iter()
            .map(|dir| dir.display().to_string())
            .collect();
        assert_eq!(
            got,
            [
                "/home/u/.local/bin",
                "/home/u/.cargo/bin",
                "/home/u/.claude/local",
                "/home/u/.local/share/claude",
                "/home/u/.opencode/bin",
                "/home/u/.npm-global/bin",
                "/home/u/n/bin",
                "/home/u/.bun/bin",
                "/home/u/.volta/bin",
                "/home/u/Library/pnpm",
                "/home/u/.local/share/pnpm",
                "/home/u/.local/share/fnm/aliases/default/bin",
                "/home/u/Library/Application Support/fnm/aliases/default/bin",
                "/home/u/.fnm/aliases/default/bin",
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/usr/bin",
                "/bin",
                "/snap/bin",
            ]
        );
    }

    #[test]
    fn a_version_needs_an_x_y_z_word() {
        for good in [
            "2.1.4 (claude code)",
            "codex-cli 0.160.0",
            "v1.2.3",
            "pi 0.9.0-beta.1",
        ] {
            assert!(has_version_token(good), "{good}");
        }
        for bad in [
            "claude code dev build",
            "1.2",
            "version1.2.3",
            "1.2.3.4",
            "1.2.3-",
        ] {
            assert!(!has_version_token(bad), "{bad}");
        }
    }
}
