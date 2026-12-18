use std::collections::HashMap;
use std::net::{Ipv4Addr, TcpListener};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use super::protocol::{SUPPORTED_VERSIONS, check_version, server_url};
use minicode_harness::api::{HarnessError, VERSION_TIMEOUT};
use minicode_harness::shared::http_sse::{BasicAuth, LoopbackHttp};
use minicode_harness::shared::jsonl::{HARNESS_LINE_BYTES, LineReader};
use minicode_harness::shared::output_tail::{Tail, exit_detail};
use minicode_kernel::{EnvMap, GuardConfig, ProcessIdentity};
use minicode_platform::process::{self, CommandSpec, ProbeError, SupervisedChild, run_probe};

pub(crate) const SERVER_USER: &str = "opencode";

pub(crate) const PASSWORD_VARS: [&str; 2] = ["OPENCODE_SERVER_PASSWORD", "OPENCODE_PASSWORD"];

pub(crate) const SERVER_START_TIMEOUT: Duration = Duration::from_secs(30);

const START_ATTEMPTS: usize = 2;

pub(crate) struct Server {
    pub child: SupervisedChild,
    pub http: LoopbackHttp,
    pub identity: ProcessIdentity,
    pub tail: Tail,
}

pub(crate) async fn require_v2(
    binary: &Path,
    env: &EnvMap,
    guard: &GuardConfig,
) -> Result<(), HarnessError> {
    let identity = Identity::of(binary);
    if let Some(identity) = &identity
        && verified().contains(binary, identity)
    {
        return Ok(());
    }
    let version = version(binary, env, guard)
        .await
        .map_err(|message| HarnessError::Spawn { message })?;
    check_version(&version).map_err(|found| HarnessError::VersionUnsupported {
        found,
        supported: SUPPORTED_VERSIONS.into(),
    })?;
    if let Some(identity) = identity {
        verified().remember(binary, identity);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Identity {
    dev: u64,
    ino: u64,
    size: u64,
    mtime: (i64, i64),
}

impl Identity {
    fn of(binary: &Path) -> Option<Identity> {
        let meta = std::fs::metadata(binary).ok()?;
        Some(Identity {
            dev: meta.dev(),
            ino: meta.ino(),
            size: meta.size(),
            mtime: (meta.mtime(), meta.mtime_nsec()),
        })
    }
}

struct Verified(Mutex<HashMap<PathBuf, Identity>>);

impl Verified {
    fn contains(&self, binary: &Path, identity: &Identity) -> bool {
        let known = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        known.get(binary) == Some(identity)
    }

    fn remember(&self, binary: &Path, identity: Identity) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(binary.to_owned(), identity);
    }
}

fn verified() -> &'static Verified {
    static VERIFIED: OnceLock<Verified> = OnceLock::new();
    VERIFIED.get_or_init(|| Verified(Mutex::new(HashMap::new())))
}

pub(crate) async fn version(
    binary: &Path,
    env: &EnvMap,
    guard: &GuardConfig,
) -> Result<String, String> {
    let run = format!("`{} --version`", binary.display());
    let output = run_probe(
        binary,
        &["--version"],
        &child_env(env),
        guard,
        Path::new("/"),
        VERSION_TIMEOUT,
    )
    .await
    .map_err(|error| match error {
        ProbeError::Spawn(error) => format!("could not run {run}: {error}"),
        error => format!("{run} failed: {error}"),
    })?;
    let first = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_owned)
    };
    let (stdout, stderr) = (first(&output.stdout), first(&output.stderr));
    if output.exit.code != Some(0) {
        return Err(format!(
            "{run} exited with {}: {}",
            output.exit,
            stderr.or(stdout).unwrap_or_default()
        ));
    }
    Ok(stdout.or(stderr).unwrap_or_default())
}

fn child_env(env: &EnvMap) -> EnvMap {
    let mut env = env.clone();
    for name in PASSWORD_VARS {
        env.0.remove(std::ffi::OsStr::new(name));
    }
    env
}

pub(crate) async fn start(
    binary: &Path,
    cwd: &Path,
    env: &EnvMap,
    guard: &GuardConfig,
) -> Result<Server, HarnessError> {
    let mut exits = 0;
    loop {
        match start_once(binary, cwd, env, guard).await {
            Ok(server) => return Ok(server),
            Err(StartError::Failed(message)) => return Err(HarnessError::Spawn { message }),
            Err(StartError::Refused(refused)) => return Err(HarnessError::Refused(refused)),
            Err(StartError::TimedOut(message)) => {
                return Err(HarnessError::StartTimedOut { message });
            }
            Err(StartError::Exited(message)) => {
                exits += 1;
                if exits == START_ATTEMPTS {
                    return Err(HarnessError::Spawn {
                        message: format!(
                            "{message}: start_attempts={START_ATTEMPTS}, asked for {}",
                            START_ATTEMPTS + 1
                        ),
                    });
                }
            }
        }
    }
}

enum StartError {
    Exited(String),
    Failed(String),
    Refused(minicode_kernel::error::BackendError),
    TimedOut(String),
}

async fn start_once(
    binary: &Path,
    cwd: &Path,
    env: &EnvMap,
    guard: &GuardConfig,
) -> Result<Server, StartError> {
    let port = free_port().map_err(StartError::Failed)?;
    let password = password();
    let mut env = env.clone();
    for name in PASSWORD_VARS {
        env.0.insert(name.into(), password.clone().into());
    }
    let spec = CommandSpec {
        program: binary.to_owned(),
        args: vec![
            "serve".into(),
            "--hostname=127.0.0.1".into(),
            format!("--port={port}").into(),
        ],
        cwd: cwd.to_owned(),
        env,
    };
    let mut child = process::spawn(spec, guard).map_err(|error| match error {
        process::ProcessError::Refused(refused) => StartError::Refused(refused),
        other => StartError::Failed(format!("could not start the OpenCode server: {other}")),
    })?;
    let identity = child.identity().clone();
    let mut tail = Tail::default();
    let url = match tokio::time::timeout(SERVER_START_TIMEOUT, ready_url(&mut child, &mut tail))
        .await
    {
        Ok(Some(url)) => url,
        Ok(None) => {
            let exit = child.wait().await;
            return Err(StartError::Exited(format!(
                "OpenCode server exited before it was listening{}",
                exit_detail(exit, &tail)
            )));
        }
        Err(_) => {
            child.terminate().await;
            let ms = SERVER_START_TIMEOUT.as_millis();
            let seconds = SERVER_START_TIMEOUT.as_secs();
            let mut message = format!(
                "OpenCode server didn't say it was listening within {seconds} s (opencode_start_ms={ms})"
            );
            if let Some(output) = tail.text() {
                message.push_str("\n\nRecent OpenCode output:\n");
                message.push_str(&output);
            }
            return Err(StartError::TimedOut(message));
        }
    };
    let auth = BasicAuth {
        user: SERVER_USER.into(),
        password,
    };
    match LoopbackHttp::new(&url, Some(auth)) {
        Ok(http) => Ok(Server {
            child,
            http,
            identity,
            tail,
        }),
        Err(error) => {
            child.terminate().await;
            Err(StartError::Failed(format!("OpenCode server: {error}")))
        }
    }
}

async fn ready_url(child: &mut SupervisedChild, tail: &mut Tail) -> Option<String> {
    let mut stdout = LineReader::new(&mut child.stdout, HARNESS_LINE_BYTES);
    let mut stderr = LineReader::new(&mut child.stderr, HARNESS_LINE_BYTES);
    let (mut out_open, mut err_open) = (true, true);
    while out_open || err_open {
        let line = tokio::select! {
            line = stdout.next_line(), if out_open => match line {
                Ok(Some(Ok(line))) => String::from_utf8_lossy(line.bytes).into_owned(),
                Ok(Some(Err(too_long))) => format!("stdout {too_long}"),
                Ok(None) | Err(_) => { out_open = false; continue; }
            },
            line = stderr.next_line(), if err_open => match line {
                Ok(Some(Ok(line))) => String::from_utf8_lossy(line.bytes).into_owned(),
                Ok(Some(Err(too_long))) => format!("stderr {too_long}"),
                Ok(None) | Err(_) => { err_open = false; continue; }
            },
        };
        tail.push(&line);
        if let Some(url) = server_url(&line) {
            return Some(url);
        }
    }
    None
}

fn free_port() -> Result<u16, String> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .and_then(|listener| listener.local_addr())
        .map(|addr| addr.port())
        .map_err(|e| format!("no free loopback port for the OpenCode server: {e}"))
}

fn password() -> String {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes[..]);
    hex::encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_password_is_fresh_and_256_bits() {
        let (a, b) = (password(), password());
        assert_ne!(a, b);
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    struct Refuse;

    impl minicode_kernel::SpawnAdmission for Refuse {
        fn admit(
            &self,
            _env: &EnvMap,
            _cwd: &Path,
        ) -> Result<Box<dyn minicode_kernel::SpawnRetention>, minicode_kernel::error::BackendError>
        {
            Err(minicode_kernel::error::BackendError::new(
                minicode_kernel::error::ErrorCode::Conflict,
                "the place is busy",
            )
            .with_reason("place_busy"))
        }
    }

    #[tokio::test]
    async fn a_refused_server_spawn_stays_a_typed_refusal() {
        let temp = tempfile::tempdir().unwrap();
        let guard = GuardConfig {
            guard_exe: temp.path().join("no-guard"),
            admission: Some(std::sync::Arc::new(Refuse)),
        };
        let binary = temp.path().join("opencode");
        let error = start(&binary, temp.path(), &EnvMap::default(), &guard)
            .await
            .err()
            .unwrap();
        assert!(
            matches!(&error, HarnessError::Refused(refused) if refused.reason.as_deref() == Some("place_busy")),
            "{error:?}"
        );
    }

    #[test]
    fn an_inherited_password_is_dropped() {
        let mut env = EnvMap::default();
        env.0.insert("OPENCODE_PASSWORD".into(), "known".into());
        env.0
            .insert("OPENCODE_SERVER_PASSWORD".into(), "known".into());
        env.0.insert("HOME".into(), "/home/u".into());
        let env = child_env(&env);
        assert_eq!(env.0.len(), 1);
    }
}
