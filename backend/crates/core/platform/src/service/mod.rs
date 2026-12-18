mod launchd;
mod systemd;

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::HostOs;
use super::process::command::{CommandError, CommandOutput, RunOptions, run_command};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{EnvMap, LimitExceeded, testing};

pub(crate) use launchd::launch_agent_plist;
pub(crate) use systemd::systemd_unit;

pub const LABEL: &str = "com.minicode.host";

pub const UNIT: &str = "minicode-host.service";

const STOP_SECONDS: u32 = 20;

pub const TOOL_WITHIN: Duration = Duration::from_secs(15);

pub(crate) const STOP_TOOL_WITHIN: Duration =
    Duration::from_secs(TOOL_WITHIN.as_secs() + STOP_SECONDS as u64);

pub(crate) const TOOL_STDOUT_BYTES: usize = 128 * 1024;

const POLL: Duration = Duration::from_millis(200);

const USER_MANAGER_WITHIN: Duration = Duration::from_secs(5);

const PROGRAM_NAME: &str = "minicode-host";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Registered {
    Missing,
    Minicode {
        program: PathBuf,
        data_dir: PathBuf,
        namespace: String,
    },
    Foreign {
        program: String,
    },
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceSpec {
    pub data_dir: PathBuf,
    pub port: u16,
    pub program: PathBuf,
    pub path_env: String,
}

impl ServiceSpec {
    fn arguments(&self) -> Vec<String> {
        vec![
            self.program.to_string_lossy().into_owned(),
            "serve".to_owned(),
            "--namespace".to_owned(),
            "prod".to_owned(),
            "--data-dir".to_owned(),
            self.data_dir.to_string_lossy().into_owned(),
            "--port".to_owned(),
            self.port.to_string(),
        ]
    }

    fn log(&self) -> String {
        self.data_dir
            .join("logs")
            .join("service.log")
            .to_string_lossy()
            .into_owned()
    }
}

pub fn service_path(inherited: Option<&OsStr>, home: &Path) -> String {
    let local = home.join(".local/bin").to_string_lossy().into_owned();
    let inherited = inherited.map(OsStr::to_string_lossy).unwrap_or_default();
    let mut entries: Vec<String> = Vec::new();
    let candidates = inherited
        .split(':')
        .map(str::to_owned)
        .chain([local])
        .chain(
            ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"]
                .into_iter()
                .map(str::to_owned),
        );
    for entry in candidates {
        if !entry.is_empty() && !entries.contains(&entry) {
            entries.push(entry);
        }
    }
    entries.join(":")
}

pub(crate) struct ToolOutput {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl ToolOutput {
    fn succeeded(&self) -> bool {
        self.code == Some(0)
    }
}

pub struct ServiceHost {
    os: HostOs,
    home: PathBuf,
    uid: u32,
    user: String,
    env: EnvMap,
}

impl ServiceHost {
    pub fn new(home: PathBuf, uid: u32, user: String) -> ServiceHost {
        let os = super::host_os();
        let mut env = EnvMap(std::env::vars_os().collect());
        if os == HostOs::Linux {
            let runtime = env
                .0
                .get(OsStr::new("XDG_RUNTIME_DIR"))
                .cloned()
                .unwrap_or_else(|| OsString::from(format!("/run/user/{uid}")));
            if !env.0.contains_key(OsStr::new("DBUS_SESSION_BUS_ADDRESS")) {
                let mut bus = OsString::from("unix:path=");
                bus.push(&runtime);
                bus.push("/bus");
                env.0.insert("DBUS_SESSION_BUS_ADDRESS".into(), bus);
            }
            env.0.insert("XDG_RUNTIME_DIR".into(), runtime);
        }
        ServiceHost {
            os,
            home,
            uid,
            user,
            env,
        }
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn unit_file(&self) -> PathBuf {
        match self.os {
            HostOs::MacOs => self
                .home
                .join("Library/LaunchAgents")
                .join(format!("{LABEL}.plist")),
            HostOs::Linux => self.home.join(".config/systemd/user").join(UNIT),
        }
    }

    pub fn render(&self, spec: &ServiceSpec) -> String {
        match self.os {
            HostOs::MacOs => launch_agent_plist(spec),
            HostOs::Linux => systemd_unit(spec),
        }
    }

    pub fn installed(&self) -> Result<bool, BackendError> {
        let path = self.unit_file();
        match std::fs::symlink_metadata(&path) {
            Ok(_) => Ok(true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(tool_error(
                "service_unit_unreadable",
                format!("cannot inspect {}: {error}", path.display()),
            )),
        }
    }

    pub fn registered(&self) -> Registered {
        let path = self.unit_file();
        let text = match read_unit(&path) {
            Ok(Some(text)) => text,
            Ok(None) => return Registered::Missing,
            Err(why) => return Registered::Unknown(format!("{}: {why}", path.display())),
        };
        let arguments = match self.os {
            HostOs::MacOs => launchd::program_arguments(&text),
            HostOs::Linux => systemd::exec_start(&text),
        };
        match arguments {
            Ok(arguments) => classify(arguments),
            Err(why) => Registered::Unknown(format!("{}: {why}", path.display())),
        }
    }

    pub fn manual_removal(&self) -> String {
        let file = shell_quote(&self.unit_file().to_string_lossy());
        match self.os {
            HostOs::MacOs => format!("launchctl bootout gui/{}/{LABEL}; rm {file}", self.uid),
            HostOs::Linux => format!(
                "systemctl --user disable --now {UNIT}; rm {file}; systemctl --user daemon-reload"
            ),
        }
    }

    pub fn preparation_effect(&self) -> Option<String> {
        match self.os {
            HostOs::MacOs => None,
            HostOs::Linux => Some(format!(
                "service preparation ran `loginctl enable-linger {user}`, so lingering is on for \
                 {user}, and may have been turned on by it; `loginctl disable-linger {user}` turns \
                 it off if nothing else needs it",
                user = self.user
            )),
        }
    }

    pub async fn prepare(&self) -> Result<(), BackendError> {
        match self.os {
            HostOs::MacOs => launchd::prepare(self).await,
            HostOs::Linux => systemd::prepare(self).await,
        }
    }

    pub async fn loaded(&self) -> Result<bool, BackendError> {
        match self.os {
            HostOs::MacOs => launchd::loaded(self).await,
            HostOs::Linux => systemd::loaded(self).await,
        }
    }

    pub async fn unload(&self) -> Result<bool, BackendError> {
        match self.os {
            HostOs::MacOs => launchd::unload(self).await,
            HostOs::Linux => systemd::unload(self).await,
        }
    }

    pub async fn load(&self, unit: &str) -> Result<(), BackendError> {
        let path = self.unit_file();
        let current = match std::fs::read(&path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(tool_error(
                    "service_unit_unreadable",
                    format!("cannot read {}: {error}", path.display()),
                ));
            }
        };
        if current.as_deref() != Some(unit.as_bytes()) {
            write_unit(&path, unit)?;
        }
        match self.os {
            HostOs::MacOs => launchd::load(self, &path).await,
            HostOs::Linux => systemd::load(self).await,
        }
    }

    pub async fn start(&self) -> Result<(), BackendError> {
        match self.os {
            HostOs::MacOs => launchd::start(self).await,
            HostOs::Linux => systemd::start(self).await,
        }
    }

    pub async fn start_existing(&self) -> Result<(), BackendError> {
        match self.os {
            HostOs::MacOs => launchd::start_existing(self).await,
            HostOs::Linux => systemd::start_existing(self).await,
        }
    }

    pub async fn remove(&self) -> Result<Vec<String>, BackendError> {
        match self.os {
            HostOs::MacOs => launchd::unload(self).await?,
            HostOs::Linux => systemd::disable(self).await?,
        };
        let path = self.unit_file();
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(tool_error(
                    "service_unit_unwritable",
                    format!("cannot remove {}: {error}", path.display()),
                ));
            }
        }
        match self.os {
            HostOs::MacOs => Ok(Vec::new()),
            HostOs::Linux => systemd::removed(self).await,
        }
    }

    async fn run(&self, tool: &str, args: &[&str]) -> Result<ToolOutput, BackendError> {
        self.run_within(tool, args, TOOL_WITHIN).await
    }

    async fn run_within(
        &self,
        tool: &str,
        args: &[&str],
        within: Duration,
    ) -> Result<ToolOutput, BackendError> {
        let program = testing::external_tool(tool)?;
        let cancel = CancellationToken::new();
        let timer = tokio::spawn({
            let cancel = cancel.clone();
            async move {
                tokio::time::sleep(within).await;
                cancel.cancel();
            }
        });
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let mut options = RunOptions {
            input: None,
            max_bytes: TOOL_STDOUT_BYTES + 1,
            env: self.env.clone(),
            cancel,
            guard: None,
            user_umask: super::process::user_umask().unwrap_or(0o077),
            on_chunk: None,
        };
        let ran = run_command(program.as_os_str(), Path::new("/"), &args, &mut options).await;
        timer.abort();
        let call = || format!("{tool} {}", args_text(&args));
        let output = match ran {
            Ok(output) => output,
            Err(CommandError::Cancelled) => {
                return Err(BackendError::new(
                    ErrorCode::Timeout,
                    format!(
                        "{} did not finish within service_tool_ms={}",
                        call(),
                        within.as_millis()
                    ),
                )
                .with_reason("service_tool_timeout"));
            }
            Err(CommandError::Limit(limit)) => {
                return Err(BackendError::limit(
                    limit,
                    &format!("{} printed too much:", call()),
                ));
            }
            Err(error) => {
                return Err(tool_error(
                    "service_tool_failed",
                    format!("cannot run {}: {error}", call()),
                ));
            }
        };
        tool_output(&call(), output)
    }

    async fn run_ok(&self, tool: &str, args: &[&str]) -> Result<ToolOutput, BackendError> {
        self.run_ok_within(tool, args, TOOL_WITHIN).await
    }

    async fn run_ok_within(
        &self,
        tool: &str,
        args: &[&str],
        within: Duration,
    ) -> Result<ToolOutput, BackendError> {
        let output = self.run_within(tool, args, within).await?;
        if output.succeeded() {
            return Ok(output);
        }
        Err(failed(tool, args, &output))
    }
}

fn read_unit(path: &Path) -> Result<Option<String>, String> {
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;
    let Some(mut file) = super::fs::open_regular(path).map_err(|error| error.to_string())? else {
        return Ok(None);
    };
    let owner = file.metadata().map_err(|error| error.to_string())?.uid();
    if owner != super::fs::current_uid() {
        return Err(format!("it belongs to uid {owner}, not this user"));
    }
    let mut text = String::new();
    file.read_to_string(&mut text)
        .map_err(|error| format!("cannot read it as UTF-8 text: {error}"))?;
    Ok(Some(text))
}

fn classify(arguments: Vec<String>) -> Registered {
    let names_program =
        |argument: &String| Path::new(argument).file_name() == Some(OsStr::new(PROGRAM_NAME));
    let Some(program) = arguments.first() else {
        return Registered::Unknown("it names no program".to_owned());
    };
    if !names_program(program) {
        if let Some(wrapped) = arguments[1..]
            .iter()
            .find(|argument| names_program(argument))
        {
            return Registered::Unknown(format!("it runs {program}, which is given {wrapped}"));
        }
        return Registered::Foreign {
            program: program.clone(),
        };
    }
    let [
        program_path,
        serve,
        namespace_flag,
        namespace,
        data_flag,
        data_dir,
        port_flag,
        port,
    ] = arguments.as_slice()
    else {
        return Registered::Unknown(format!(
            "it runs {program} with {} arguments, not the 7 this build writes",
            arguments.len() - 1
        ));
    };
    let layout = serve == "serve"
        && namespace_flag == "--namespace"
        && data_flag == "--data-dir"
        && port_flag == "--port";
    if !layout {
        return Registered::Unknown(format!(
            "it runs {program} with arguments this build doesn't write"
        ));
    }
    if !matches!(namespace.as_str(), "prod" | "dev") {
        return Registered::Unknown(format!("it names the namespace {namespace:?}"));
    }
    if port.parse::<u16>().is_err() {
        return Registered::Unknown(format!("it names the port {port:?}"));
    }
    if !Path::new(data_dir).is_absolute() {
        return Registered::Unknown(format!("it names the relative data directory {data_dir:?}"));
    }
    Registered::Minicode {
        program: PathBuf::from(program_path),
        data_dir: PathBuf::from(data_dir),
        namespace: namespace.clone(),
    }
}

pub fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn failed(tool: &str, args: &[&str], output: &ToolOutput) -> BackendError {
    let status = output.code.map_or_else(
        || "no exit status".to_owned(),
        |code| format!("exit {code}"),
    );
    let stderr = output.stderr.trim();
    let said = if stderr.is_empty() {
        String::new()
    } else {
        format!(": {stderr}")
    };
    tool_error(
        "service_tool_failed",
        format!("{tool} {} failed ({status}){said}", args.join(" ")),
    )
}

fn tool_error(reason: &'static str, message: String) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message).with_reason(reason)
}

fn args_text(args: &[OsString]) -> String {
    args.iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

fn write_unit(path: &Path, unit: &str) -> Result<(), BackendError> {
    if let Some(folder) = path.parent() {
        super::fs::ensure_private_dir(folder).map_err(|error| {
            tool_error(
                "service_unit_unwritable",
                format!("cannot create {}: {error}", folder.display()),
            )
        })?;
    }
    super::fs::write_atomic(path, unit.as_bytes()).map_err(|error| {
        tool_error(
            "service_unit_unwritable",
            format!("cannot write {}: {error}", path.display()),
        )
    })
}

fn tool_output(call: &str, output: CommandOutput) -> Result<ToolOutput, BackendError> {
    if output.truncated {
        return Err(BackendError::limit(
            LimitExceeded {
                name: "service_tool_stdout_bytes",
                limit: TOOL_STDOUT_BYTES as u64,
                actual: output.stdout_bytes,
            },
            &format!("{call} printed too much:"),
        ));
    }
    Ok(ToolOutput {
        code: output.code,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: output.stderr,
    })
}

async fn poll_until<F, Fut>(
    deadline: tokio::time::Instant,
    mut ready: F,
) -> Result<bool, BackendError>
where
    F: FnMut(Duration) -> Fut,
    Fut: Future<Output = Result<bool, BackendError>>,
{
    loop {
        if ready(deadline.saturating_duration_since(tokio::time::Instant::now())).await? {
            return Ok(true);
        }
        if tokio::time::Instant::now() + POLL > deadline {
            return Ok(false);
        }
        tokio::time::sleep(POLL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn printed(truncated: bool, kept: usize, read: u64) -> CommandOutput {
        CommandOutput {
            stdout: vec![b'x'; kept],
            stderr: String::new(),
            code: Some(0),
            truncated,
            stdout_bytes: read,
        }
    }

    #[test]
    fn stdout_over_the_cap_reports_the_bytes_read() {
        let error = tool_output(
            "launchctl print",
            printed(true, TOOL_STDOUT_BYTES + 1, 204_800),
        )
        .err()
        .unwrap();
        assert!(
            error
                .to_string()
                .contains("service_tool_stdout_bytes=131072, asked for 204800"),
            "{error}"
        );
    }

    #[test]
    fn stdout_within_the_cap_succeeds() {
        let output = tool_output("launchctl print", printed(false, 10, 10)).unwrap();
        assert_eq!(output.stdout.len(), 10);
    }
}
