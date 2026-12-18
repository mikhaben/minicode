use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use tokio_util::sync::CancellationToken;

use minicode_kernel::EnvMap;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::process::command::{CommandError, RunOptions, run_command};
use minicode_platform::process::{user_umask, within_deadline};

const INFO_TIMEOUT: Duration = Duration::from_secs(10);

const INFO_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Keg {
    pub(crate) brew: PathBuf,
    pub(crate) name: String,
    pub(crate) cask: bool,
}

impl Keg {
    pub(crate) fn upgrade_args(&self) -> Vec<String> {
        let mut args = vec!["upgrade".to_owned()];
        if self.cask {
            args.push("--cask".to_owned());
        }
        args.push(self.name.clone());
        args
    }

    pub(crate) async fn latest(&self, env: EnvMap) -> Result<String, BackendError> {
        let args: Vec<OsString> = ["info", "--json=v2", self.name.as_str()]
            .map(OsString::from)
            .to_vec();
        let mut options = RunOptions {
            input: None,
            max_bytes: INFO_BYTES,
            env,
            cancel: CancellationToken::new(),
            guard: None,
            user_umask: user_umask().unwrap_or(0o077),
            on_chunk: None,
        };
        let cancel = options.cancel.clone();
        let ran = run_command(self.brew.as_os_str(), Path::new("/"), &args, &mut options);
        let (ran, timed_out) = within_deadline(ran, &cancel, INFO_TIMEOUT).await;
        if timed_out {
            return Err(unavailable(&format!(
                "brew info did not answer: brew_info_ms={}",
                INFO_TIMEOUT.as_millis()
            )));
        }
        let output = match ran {
            Ok(output) => output,
            Err(CommandError::Limit(limit)) => {
                return Err(unavailable(&format!(
                    "brew info answered too much: {limit}"
                )));
            }
            Err(error) => return Err(unavailable(&format!("brew info failed: {error}"))),
        };
        if output.truncated {
            return Err(unavailable(&format!(
                "brew info answered too much: brew_info_bytes={INFO_BYTES}, asked for {}",
                output.stdout_bytes
            )));
        }
        if output.code != Some(0) {
            let line = output
                .stderr
                .lines()
                .map(str::trim)
                .rfind(|l| !l.is_empty());
            return Err(unavailable(&format!(
                "brew info failed: {}",
                line.unwrap_or("no output")
            )));
        }
        let info: Value = serde_json::from_slice(&output.stdout)
            .map_err(|_| unavailable("brew info returned invalid JSON"))?;
        let version = if self.cask {
            info.pointer("/casks/0/version")
                .and_then(Value::as_str)
                .and_then(|version| version.split(',').next())
        } else {
            info.pointer("/formulae/0/versions/stable")
                .and_then(Value::as_str)
        };
        match version.map(str::trim) {
            Some(version) if !version.is_empty() => Ok(version.to_owned()),
            _ => Err(unavailable("brew info names no version")),
        }
    }
}

pub(crate) async fn keg_of(binary: &Path) -> Option<Keg> {
    let real = tokio::fs::canonicalize(binary).await.ok()?;
    let parts: Vec<&OsStr> = real
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part),
            _ => None,
        })
        .collect();
    if parts.iter().any(|part| *part == "node_modules") {
        return None;
    }
    let at = parts.iter().position(|part| {
        part.to_str().is_some_and(|part| {
            part.eq_ignore_ascii_case("cellar") || part.eq_ignore_ascii_case("caskroom")
        })
    })?;
    if parts.len() < at + 4 {
        return None;
    }
    let cask = parts[at]
        .to_str()
        .is_some_and(|part| part.eq_ignore_ascii_case("caskroom"));
    let name = parts[at + 1].to_str()?.to_owned();
    if !cask && name.eq_ignore_ascii_case("mise") {
        return None;
    }
    let prefix: PathBuf = std::iter::once(OsStr::new("/"))
        .chain(parts[..at].iter().copied())
        .collect();
    let brew = prefix.join("bin/brew");
    tokio::fs::metadata(&brew)
        .await
        .is_ok_and(|meta| meta.is_file())
        .then_some(Keg { brew, name, cask })
}

fn unavailable(message: &str) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message)
        .with_reason("registry_unavailable")
        .retryable()
}
