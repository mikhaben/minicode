use std::ffi::{CStr, OsStr, OsString};
use std::io;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::DEFAULT_LOGIN_SHELL;
use minicode_kernel::{Clock, EnvMap, LimitExceeded};

#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error("login environment acquisition cancelled")]
pub struct LoginCancelled;

const REFRESH_MS: i64 = 5_000;

pub(super) const SHELL_TIMEOUT: Duration = Duration::from_secs(5);

const DEFAULT_LANG: &str = "en_US.UTF-8";

const HOME_FOLDERS: [&str; 8] = [
    ".local/bin",
    ".cargo/bin",
    ".claude/local",
    ".local/share/claude",
    ".opencode/bin",
    ".npm-global/bin",
    "n/bin",
    ".bun/bin",
];

const SYSTEM_FOLDERS: [&str; 5] = [
    "/opt/homebrew/bin",
    "/usr/local/bin",
    "/usr/bin",
    "/bin",
    "/snap/bin",
];

pub struct LoginEnvironment {
    shell: Option<PathBuf>,
    test_mode: bool,
    reads_login_shell: bool,
    clock: Clock,
    inherited: EnvMap,
    cache: Mutex<Option<(i64, ShellRead)>>,
}

impl LoginEnvironment {
    pub fn new(shell: Option<PathBuf>, test_mode: bool) -> Self {
        Self::with_clock(shell, test_mode, Clock::system())
    }

    pub fn with_clock(shell: Option<PathBuf>, test_mode: bool, clock: Clock) -> Self {
        Self {
            shell,
            test_mode,
            reads_login_shell: true,
            clock,
            inherited: EnvMap(std::env::vars_os().collect()),
            cache: Mutex::new(None),
        }
    }

    pub fn inherited_only(inherited: EnvMap) -> Self {
        Self {
            reads_login_shell: false,
            ..Self::new(None, false).with_inherited(inherited)
        }
    }

    #[must_use]
    pub fn with_inherited(mut self, inherited: EnvMap) -> Self {
        self.inherited = inherited;
        self
    }

    pub fn test_mode(&self) -> bool {
        self.test_mode
    }

    pub fn inherited(&self) -> &EnvMap {
        &self.inherited
    }

    pub async fn get(&self) -> EnvMap {
        self.get_cancellable(&CancellationToken::new())
            .await
            .unwrap_or_else(|_| self.inherited.clone())
    }

    pub async fn get_cancellable(
        &self,
        cancel: &CancellationToken,
    ) -> Result<EnvMap, LoginCancelled> {
        self.acquire(false, cancel).await.map(|(env, _)| env)
    }

    pub async fn refresh_cancellable(
        &self,
        cancel: &CancellationToken,
    ) -> Result<EnvMap, LoginCancelled> {
        self.acquire(true, cancel).await.map(|(env, _)| env)
    }

    pub async fn refresh_with_ssh_agent(
        &self,
        cancel: &CancellationToken,
    ) -> Result<(EnvMap, Option<OsString>), LoginCancelled> {
        self.acquire(true, cancel).await
    }

    async fn acquire(
        &self,
        force: bool,
        cancel: &CancellationToken,
    ) -> Result<(EnvMap, Option<OsString>), LoginCancelled> {
        if cancel.is_cancelled() {
            return Err(LoginCancelled);
        }
        let Some(shell) = self.shell() else {
            return Ok((self.inherited.clone(), None));
        };
        let read = self.login_read(shell, force, cancel).await?;
        let inherited = self.inherited.clone();
        let login_path = read.path.clone();
        let test_mode = self.test_mode;
        let env = tokio::task::spawn_blocking(move || {
            let user = login_user(test_mode, passwd_entry);
            gui_environment(&inherited, login_path.as_deref(), &user)
        })
        .await
        .unwrap_or_else(|_| self.inherited.clone());
        Ok((env, read.ssh_auth_sock))
    }

    fn shell(&self) -> Option<PathBuf> {
        if !self.reads_login_shell {
            return None;
        }
        if self.test_mode {
            return self.shell.clone();
        }
        let from_env = self
            .inherited
            .0
            .get(OsStr::new("SHELL"))
            .filter(|shell| !shell.is_empty())
            .cloned();
        Some(
            self.shell
                .clone()
                .or_else(|| from_env.map(PathBuf::from))
                .unwrap_or_else(|| PathBuf::from(DEFAULT_LOGIN_SHELL)),
        )
    }

    async fn login_read(
        &self,
        shell: PathBuf,
        force: bool,
        cancel: &CancellationToken,
    ) -> Result<ShellRead, LoginCancelled> {
        let mut cache = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(LoginCancelled),
            cache = self.cache.lock() => cache,
        };
        if cancel.is_cancelled() {
            return Err(LoginCancelled);
        }
        let now = self.clock.now_ms();
        if !force
            && let Some((read_at, read)) = cache.as_ref()
            && (0..REFRESH_MS).contains(&now.saturating_sub(*read_at))
        {
            return Ok(read.clone());
        }
        let read = read_login_shell(shell, &self.inherited, cancel).await?;
        if cancel.is_cancelled() {
            return Err(LoginCancelled);
        }
        *cache = Some((now, read.clone()));
        Ok(read)
    }

    pub async fn login_path_timed_out(&self) -> bool {
        self.cache
            .lock()
            .await
            .as_ref()
            .is_some_and(|(_, read)| read.timed_out)
    }
}

fn login_user(test_mode: bool, lookup: impl FnOnce() -> PasswdEntry) -> PasswdEntry {
    if test_mode {
        PasswdEntry::default()
    } else {
        lookup()
    }
}

#[derive(Debug, Clone, Default)]
struct ShellRead {
    path: Option<OsString>,
    ssh_auth_sock: Option<OsString>,
    timed_out: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PasswdEntry {
    pub name: Option<OsString>,
    pub home: Option<PathBuf>,
    pub shell: Option<PathBuf>,
}

pub fn gui_environment(
    inherited: &EnvMap,
    login_path: Option<&OsStr>,
    user: &PasswdEntry,
) -> EnvMap {
    let mut env = inherited.clone();
    let get = |env: &EnvMap, key: &str| env.0.get(OsStr::new(key)).cloned();
    if get(&env, "HOME").is_none()
        && let Some(home) = &user.home
    {
        env.0.insert("HOME".into(), home.clone().into_os_string());
    }
    if get(&env, "USER").is_none()
        && let Some(name) = get(&env, "USERNAME").or_else(|| user.name.clone())
    {
        env.0.insert("USER".into(), name.clone());
        env.0.insert("LOGNAME".into(), name);
    }
    if get(&env, "SHELL").is_none()
        && let Some(shell) = &user.shell
    {
        env.0.insert("SHELL".into(), shell.clone().into_os_string());
    }
    if get(&env, "LANG").is_none() && get(&env, "LC_ALL").is_none() {
        env.0.insert("LANG".into(), DEFAULT_LANG.into());
    }
    let home = get(&env, "HOME").map(PathBuf::from);
    let mut parts: Vec<OsString> = Vec::new();
    parts.extend(login_path.map(OsStr::to_owned));
    parts.extend(get(&env, "PATH"));
    parts.extend(
        install_dirs(home.as_deref(), &env)
            .into_iter()
            .map(PathBuf::into_os_string),
    );
    let path = parts
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(OsStr::new(":"));
    env.0.insert("PATH".into(), path);
    env
}

const MAX_PASSWD_BUFFER: usize = 1024 * 1024;

pub fn install_dirs(home: Option<&Path>, env: &EnvMap) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(home) = home {
        dirs.extend(HOME_FOLDERS.iter().map(|folder| home.join(folder)));
    }
    dirs.extend(version_manager_dirs(home, env));
    dirs.extend(SYSTEM_FOLDERS.iter().map(PathBuf::from));
    dirs
}

fn version_manager_dirs(home: Option<&Path>, env: &EnvMap) -> Vec<PathBuf> {
    let var = |key: &str| {
        env.0
            .get(OsStr::new(key))
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let mut dirs = Vec::new();
    if let Some(home) = home {
        dirs.push(home.join(".volta/bin"));
    }
    dirs.extend(var("PNPM_HOME"));
    if let Some(home) = home {
        dirs.push(home.join("Library/pnpm"));
        dirs.push(home.join(".local/share/pnpm"));
    }
    let mut fnm_roots: Vec<PathBuf> = var("FNM_DIR").into_iter().collect();
    if let Some(home) = home {
        fnm_roots.push(home.join(".local/share/fnm"));
        fnm_roots.push(home.join("Library/Application Support/fnm"));
        fnm_roots.push(home.join(".fnm"));
    }
    dirs.extend(
        fnm_roots
            .into_iter()
            .map(|root| root.join("aliases/default/bin")),
    );
    if let Some(home) = home {
        dirs.extend(nvm_versions(&home.join(".nvm/versions/node")));
    }
    dirs
}

fn nvm_versions(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut versions: Vec<(Vec<u64>, PathBuf)> = entries
        .flatten()
        .map(|entry| {
            let name = entry.file_name();
            let number = name
                .to_string_lossy()
                .trim_start_matches('v')
                .split('.')
                .map(|part| part.parse().unwrap_or(0))
                .collect();
            (number, entry.path().join("bin"))
        })
        .collect();
    versions.sort_by(|a, b| b.cmp(a));
    versions.into_iter().map(|(_, dir)| dir).collect()
}

pub fn binary_dir_first(env: &mut EnvMap, binary: &Path) {
    let Some(dir) = binary.parent().filter(|dir| !dir.as_os_str().is_empty()) else {
        return;
    };
    let rest = env.0.get(OsStr::new("PATH")).cloned().unwrap_or_default();
    let mut parts = vec![dir.as_os_str().to_owned()];
    parts.extend(
        std::env::split_paths(&rest)
            .filter(|part| part.as_path() != dir)
            .map(PathBuf::into_os_string),
    );
    env.0.insert("PATH".into(), parts.join(OsStr::new(":")));
}

#[allow(
    unsafe_code,
    reason = "the user database is read through getpwuid_r, a libc call"
)]
pub fn passwd_entry() -> PasswdEntry {
    let suggested = unsafe { libc::sysconf(libc::_SC_GETPW_R_SIZE_MAX) };
    let mut size = usize::try_from(suggested)
        .ok()
        .filter(|size| *size > 0)
        .unwrap_or(16 * 1024);
    let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
    let mut found: *mut libc::passwd = std::ptr::null_mut();
    let mut buffer;
    loop {
        buffer = vec![0u8; size];
        let status = unsafe {
            libc::getpwuid_r(
                libc::getuid(),
                &raw mut entry,
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &raw mut found,
            )
        };
        if status == libc::ERANGE && size < MAX_PASSWD_BUFFER {
            size = (size * 2).min(MAX_PASSWD_BUFFER);
            continue;
        }
        if status != 0 || found.is_null() {
            if status == libc::ERANGE {
                tracing::warn!(
                    event = "process.passwd",
                    subsystem = "process",
                    outcome = "limit_exceeded",
                    "this user's entry in the user database doesn't fit: \
                     passwd_buffer_bytes={MAX_PASSWD_BUFFER}, asked for more than {MAX_PASSWD_BUFFER}"
                );
            }
            return PasswdEntry::default();
        }
        break;
    }
    let text = |pointer: *const libc::c_char| -> Option<OsString> {
        if pointer.is_null() {
            return None;
        }
        let bytes = unsafe { CStr::from_ptr(pointer) }.to_bytes();
        (!bytes.is_empty()).then(|| OsString::from_vec(bytes.to_vec()))
    };
    PasswdEntry {
        name: text(entry.pw_name),
        home: text(entry.pw_dir).map(PathBuf::from),
        shell: text(entry.pw_shell).map(PathBuf::from),
    }
}

async fn read_login_shell(
    shell: PathBuf,
    env: &EnvMap,
    cancel: &CancellationToken,
) -> Result<ShellRead, LoginCancelled> {
    if cancel.is_cancelled() {
        return Err(LoginCancelled);
    }
    let started = tokio::time::Instant::now();
    let deadline = started + SHELL_TIMEOUT;
    for flags in login_flags(&shell) {
        match capture_login_shell(&shell, flags, env, cancel, deadline).await? {
            Capture::Printed(output) => {
                if let Some(section) = marked_section(&output) {
                    let path = path_line(section);
                    if path.is_some() {
                        return Ok(ShellRead {
                            path,
                            ssh_auth_sock: variable_line(section, b"SSH_AUTH_SOCK="),
                            timed_out: false,
                        });
                    }
                }
            }
            Capture::TooLarge(exceeded) => {
                tracing::warn!(
                    event = "process.login_shell",
                    subsystem = "process",
                    outcome = "limit_exceeded",
                    "the login shell printed too much; harnesses start without its PATH: \
                     {exceeded}"
                );
            }
            Capture::TimedOut => {
                tracing::warn!(
                    event = "process.login_shell",
                    subsystem = "process",
                    outcome = "timeout",
                    "the login shell did not finish: login_shell_ms={}, still running after {} ms; \
                     harnesses start without its PATH",
                    SHELL_TIMEOUT.as_millis(),
                    started.elapsed().as_millis()
                );
                return Ok(ShellRead {
                    timed_out: true,
                    ..ShellRead::default()
                });
            }
        }
    }
    Ok(ShellRead::default())
}

const BEGIN_MARKER: &[u8] = b"__MINICODE_LOGIN_ENV_BEGIN__";
const END_MARKER: &[u8] = b"__MINICODE_LOGIN_ENV_END__";

const MAX_LOGIN_OUTPUT_BYTES: usize = 2 * 1024 * 1024;

const EXIT_FLUSH_GRACE: Duration = Duration::from_millis(250);

fn login_flags(shell: &Path) -> &'static [&'static [&'static str]] {
    match shell.file_name().and_then(OsStr::to_str).unwrap_or("") {
        "csh" | "tcsh" => &[&["-c"]],
        "fish" => &[&["-l", "-c"], &["-c"]],
        _ => &[&["-l", "-i", "-c"], &["-l", "-c"]],
    }
}

enum Capture {
    Printed(Vec<u8>),
    TooLarge(LimitExceeded),
    TimedOut,
}

#[allow(unsafe_code, reason = "the login shell runs in its own session")]
async fn capture_login_shell(
    shell: &Path,
    flags: &[&str],
    env: &EnvMap,
    cancel: &CancellationToken,
    deadline: tokio::time::Instant,
) -> Result<Capture, LoginCancelled> {
    if tokio::time::Instant::now() >= deadline {
        return Ok(Capture::TimedOut);
    }
    let script = format!(
        "echo {}; printenv; echo {}",
        String::from_utf8_lossy(BEGIN_MARKER),
        String::from_utf8_lossy(END_MARKER)
    );
    let mut command = tokio::process::Command::new(shell);
    command
        .args(flags)
        .arg(script)
        .env_clear()
        .envs(&env.0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let Ok(child) = command.spawn() else {
        return Ok(Capture::Printed(Vec::new()));
    };
    let Ok(mut owner) = super::unix::DirectGroup::new(child) else {
        return Ok(Capture::Printed(Vec::new()));
    };
    let (Some(mut stdout), Some(pid)) = (owner.child.stdout.take(), owner.child.id()) else {
        let _ = owner.terminate().await;
        return Ok(Capture::Printed(Vec::new()));
    };
    let exit = super::unix::wait_unreaped(pid);
    tokio::pin!(exit);
    let mut exited_at: Option<tokio::time::Instant> = None;
    let mut output = Vec::new();
    let mut scanned = 0;
    let mut chunk = vec![0u8; 8192];
    let outcome = loop {
        let grace_end = exited_at.map(|at| at + EXIT_FLUSH_GRACE);
        tokio::select! {
            biased;
            () = cancel.cancelled() => {
                let _ = owner.terminate().await;
                return Err(LoginCancelled);
            }
            () = tokio::time::sleep_until(deadline) => break Capture::TimedOut,
            () = sleep_until_some(grace_end) => break Capture::Printed(output),
            _ = &mut exit, if exited_at.is_none() => {
                exited_at = Some(tokio::time::Instant::now());
            }
            read = stdout.read(&mut chunk) => {
                let read = match read {
                    Ok(0) | Err(_) => break Capture::Printed(output),
                    Ok(read) => read,
                };
                if output.len() + read > MAX_LOGIN_OUTPUT_BYTES {
                    break Capture::TooLarge(LimitExceeded {
                        name: "login_shell_output_bytes",
                        limit: MAX_LOGIN_OUTPUT_BYTES as u64,
                        actual: (output.len() + read) as u64,
                    });
                }
                output.extend_from_slice(&chunk[..read]);
                if end_marker_after_begin(&output, &mut scanned) {
                    break Capture::Printed(output);
                }
            }
        }
    };
    let _ = owner.terminate().await;
    Ok(outcome)
}

async fn sleep_until_some(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}

fn end_marker_after_begin(output: &[u8], scanned: &mut usize) -> bool {
    let from = scanned.saturating_sub(END_MARKER.len() - 1);
    let found = find(&output[from..], END_MARKER)
        .is_some_and(|end| rfind(&output[..from + end], BEGIN_MARKER).is_some());
    *scanned = output.len();
    found
}

fn marked_section(output: &[u8]) -> Option<&[u8]> {
    let begin = rfind(output, BEGIN_MARKER)? + BEGIN_MARKER.len();
    let after = &output[begin..];
    Some(&after[..find(after, END_MARKER)?])
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .rposition(|window| window == needle)
}

fn path_line(output: &[u8]) -> Option<OsString> {
    variable_line(output, b"PATH=")
}

fn variable_line(output: &[u8], prefix: &[u8]) -> Option<OsString> {
    output.split(|byte| *byte == b'\n').find_map(|line| {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let value = line.strip_prefix(prefix)?;
        (!value.is_empty()).then(|| OsStr::from_bytes(value).to_owned())
    })
}

pub(crate) fn home_of(env: &EnvMap) -> Option<&Path> {
    env.0
        .get(OsStr::new("HOME"))
        .filter(|home| !home.is_empty())
        .map(Path::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rh_test_login_metadata_never_queries_passwd() {
        let user = login_user(true, || panic!("passwd lookup in test mode"));
        assert!(user.name.is_none() && user.home.is_none() && user.shell.is_none());
        let real = login_user(false, || PasswdEntry {
            name: Some("fixture".into()),
            ..Default::default()
        });
        assert_eq!(real.name.as_deref(), Some(OsStr::new("fixture")));
    }

    fn env(pairs: &[(&str, &str)]) -> EnvMap {
        EnvMap(
            pairs
                .iter()
                .map(|(key, value)| (OsString::from(key), OsString::from(value)))
                .collect(),
        )
    }

    fn value(env: &EnvMap, key: &str) -> Option<String> {
        env.0
            .get(OsStr::new(key))
            .map(|value| value.to_string_lossy().into_owned())
    }

    #[test]
    fn login_path_comes_first_and_defaults_fill_only_gaps() {
        let user = PasswdEntry {
            name: Some("owner".into()),
            home: Some("/passwd/home".into()),
            shell: Some("/bin/zsh".into()),
        };
        let got = gui_environment(
            &env(&[("PATH", "/parent/bin"), ("HOME", "/fixture")]),
            Some(OsStr::new("/login/bin")),
            &user,
        );
        assert_eq!(
            value(&got, "PATH").as_deref(),
            Some(
                "/login/bin:/parent/bin:/fixture/.local/bin:/fixture/.cargo/bin:\
                 /fixture/.claude/local:/fixture/.local/share/claude:/fixture/.opencode/bin:\
                 /fixture/.npm-global/bin:/fixture/n/bin:/fixture/.bun/bin:/fixture/.volta/bin:\
                 /fixture/Library/pnpm:/fixture/.local/share/pnpm:\
                 /fixture/.local/share/fnm/aliases/default/bin:\
                 /fixture/Library/Application Support/fnm/aliases/default/bin:\
                 /fixture/.fnm/aliases/default/bin:/opt/homebrew/bin:/usr/local/bin:\
                 /usr/bin:/bin:/snap/bin"
            )
        );
        assert_eq!(value(&got, "HOME").as_deref(), Some("/fixture"));
        assert_eq!(value(&got, "USER").as_deref(), Some("owner"));
        assert_eq!(value(&got, "LOGNAME").as_deref(), Some("owner"));
        assert_eq!(value(&got, "SHELL").as_deref(), Some("/bin/zsh"));
        assert_eq!(value(&got, "LANG").as_deref(), Some("en_US.UTF-8"));

        let own = gui_environment(
            &env(&[("USER", "me"), ("SHELL", "/bin/sh"), ("LC_ALL", "C")]),
            None,
            &user,
        );
        assert_eq!(value(&own, "USER").as_deref(), Some("me"));
        assert_eq!(value(&own, "LOGNAME"), None);
        assert_eq!(value(&own, "SHELL").as_deref(), Some("/bin/sh"));
        assert_eq!(value(&own, "LANG"), None);
        assert_eq!(value(&own, "HOME").as_deref(), Some("/passwd/home"));
        assert!(
            value(&own, "PATH")
                .unwrap()
                .starts_with("/passwd/home/.local/bin:")
        );
    }

    #[test]
    fn only_a_non_empty_path_line_counts() {
        assert_eq!(
            path_line(b"MANPATH=/man\nPATH=/login/bin\r\nXAI_API_KEY=k\n"),
            Some(OsString::from("/login/bin"))
        );
        assert_eq!(path_line(b"PATH=\nHOME=/h\n"), None);
    }
}
