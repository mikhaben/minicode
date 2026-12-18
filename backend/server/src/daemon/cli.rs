use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};

use super::endpoint::DataDir;
use super::fault::{self, Fault};
use super::service::{self, ServiceCommand};
use super::{api, bridge, lifecycle, logging, pair, payload, push_cli, serve, start};
use minicode_kernel::testing;
use minicode_platform::fs::ensure_private_dir;
use minicode_platform::payload::{HOME_ROOT, HOST_DATA_DIR};
use minicode_protocol::{AppId, Namespace};
use minicode_remote::askpass;

const NAMESPACE_ENV: &str = "MINICODE_NAMESPACE";

const PROD_PORT: u16 = 3784;
const DEV_PORT: u16 = 3785;
const PROD_DIR: &str = HOST_DATA_DIR;
const DEV_DIR: &str = ".minicode/dev";

#[derive(Parser)]
#[command(
    name = "minicode-host",
    about = "Minicode's backend daemon",
    disable_version_flag = true,
    disable_help_subcommand = true
)]
struct Cli {
    #[arg(long, global = true, value_parser = parse_namespace)]
    namespace: Option<Namespace>,
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,
    #[arg(long, global = true)]
    port: Option<u16>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    Serve {
        #[arg(long, hide = true)]
        reset_start_count: bool,
    },
    Start {
        #[arg(long, help = "Remove a Stop's request first")]
        clear_stop: bool,
    },
    Stop {
        #[arg(long, help = "Keep the daemon stopped until a Start with --clear-stop")]
        hold: bool,
    },
    Status,
    Bridge,
    Pair {
        #[arg(
            long,
            required_unless_present = "tailscale",
            conflicts_with = "tailscale"
        )]
        url: Option<String>,
        #[arg(long, required_unless_present = "url")]
        tailscale: bool,
    },
    #[command(subcommand)]
    Devices(DevicesCommand),
    #[command(subcommand)]
    Push(PushCommand),
    #[command(subcommand)]
    Api(ApiCommand),
    #[command(subcommand)]
    Service(ServiceCommand),
    Logs(LogsArgs),
}

#[derive(clap::Args)]
pub(crate) struct LogsArgs {
    #[arg(long)]
    follow: bool,
    #[arg(long)]
    since: Option<String>,
    #[arg(long)]
    component: Option<String>,
    #[arg(long)]
    session: Option<String>,
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand)]
pub(crate) enum DevicesCommand {
    List,
    Revoke { id: String },
}

#[derive(Subcommand)]
pub(crate) enum PushCommand {
    Status,
    On,
    Off,
}

#[derive(Subcommand)]
pub(crate) enum ApiCommand {
    Schema,
    Call {
        method: String,
        params: Option<String>,
        #[arg(long)]
        command_id: Option<String>,
        #[arg(long, default_value_t = AppId::MINICODE)]
        app: AppId,
    },
    Sub {
        topic: String,
        params: Option<String>,
        #[arg(long)]
        cursor: Option<String>,
        #[arg(long)]
        input_stdin: bool,
        #[arg(long, default_value_t = AppId::MINICODE)]
        app: AppId,
    },
}

pub(crate) const NOT_RUNNING_EXIT: u8 = 69;

#[derive(Debug, thiserror::Error)]
pub(crate) enum CliError {
    #[error("{0}")]
    Usage(String),
    #[error("{0}")]
    Config(String),
    #[error("{0}")]
    NotRunning(String),
    #[error("{0}")]
    Failed(String),
}

pub(crate) fn runtime() -> Result<tokio::runtime::Runtime, CliError> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| CliError::Failed(format!("cannot start the runtime: {error}")))
}

#[derive(Debug, Clone)]
pub struct Place {
    pub namespace: Namespace,
    pub data: DataDir,
    pub port: u16,
}

pub fn run(args: Vec<OsString>) -> ExitCode {
    if let Err(error) = minicode_platform::payload::target_for_platform(
        std::env::consts::OS,
        std::env::consts::ARCH,
    ) {
        match serde_json::to_string(&error) {
            Ok(json) => eprintln!("{json}"),
            Err(_) => eprintln!("minicode-host: {}", error.message),
        }
        return ExitCode::FAILURE;
    }
    if args.get(1).is_some_and(|arg| arg == askpass::HELPER_ARG) {
        return askpass::run_helper(&args[2..]);
    }
    if args.get(1).is_some_and(|arg| arg == "--version") {
        return match payload::identity() {
            Ok(identity) => {
                out(&format!(
                    "minicode-host {} ({})",
                    env!("CARGO_PKG_VERSION"),
                    identity.build_id()
                ));
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("minicode-host: {error}");
                ExitCode::FAILURE
            }
        };
    }
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(error) => {
            let _ = error.print();
            return ExitCode::from(u8::try_from(error.exit_code()).unwrap_or(2));
        }
    };
    match dispatch(cli) {
        Ok(code) => code,
        Err(CliError::Usage(message) | CliError::Config(message)) => {
            eprintln!("minicode-host: {message}");
            ExitCode::from(2)
        }
        Err(CliError::NotRunning(message)) => {
            eprintln!("minicode-host: {message}");
            ExitCode::from(NOT_RUNNING_EXIT)
        }
        Err(CliError::Failed(message)) => {
            eprintln!("minicode-host: {message}");
            ExitCode::FAILURE
        }
    }
}

fn dispatch(cli: Cli) -> Result<ExitCode, CliError> {
    let binds = matches!(
        cli.command,
        Command::Serve { .. }
            | Command::Start { .. }
            | Command::Bridge
            | Command::Service(
                ServiceCommand::Install { .. }
                    | ServiceCommand::Start { .. }
                    | ServiceCommand::Restart
            )
    );
    if let Command::Api(ApiCommand::Schema) = cli.command {
        return Ok(api::schema());
    }
    let place = match place(&cli, binds) {
        Ok(place) => place,
        Err(CliError::Config(message)) if matches!(cli.command, Command::Serve { .. }) => {
            return Ok(fault::refuse_unrecorded(&Fault::invalid_namespace_config(
                message,
            )));
        }
        Err(error) => return Err(error),
    };
    match cli.command {
        Command::Serve { reset_start_count } => Ok(serve::run(&place, reset_start_count)),
        Command::Start { clear_stop } => start::start(&place, clear_stop),
        Command::Stop { hold } => lifecycle::stop(&place, hold),
        Command::Status => lifecycle::status(&place),
        Command::Bridge => bridge::bridge(&place),
        Command::Pair { url, tailscale } => pair::pair(&place, url, tailscale),
        Command::Devices(command) => pair::devices(&place, command),
        Command::Push(command) => push_cli::run(&place, command),
        Command::Api(command) => api::run(&place, command),
        Command::Service(command) => service::run(place, command),
        Command::Logs(args) => logging::read::run(
            &place,
            logging::read::Selection {
                follow: args.follow,
                since: args.since,
                component: args.component,
                session: args.session,
                json: args.json,
            },
        ),
    }
}

fn place(cli: &Cli, binds: bool) -> Result<Place, CliError> {
    let namespace = match cli.namespace {
        Some(namespace) => namespace,
        None => match std::env::var(NAMESPACE_ENV) {
            Ok(text) => parse_namespace(&text)
                .map_err(|error| CliError::Config(format!("{NAMESPACE_ENV}: {error}")))?,
            Err(std::env::VarError::NotPresent) => Namespace::Prod,
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err(CliError::Config(format!("{NAMESPACE_ENV} is not UTF-8")));
            }
        },
    };
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from);
    if let Some(home) = &home {
        reserve_worktrees(home)?;
    }
    let place = resolve(
        namespace,
        cli.data_dir.as_deref(),
        cli.port,
        home.as_deref(),
        binds,
    )
    .map_err(CliError::Config)?;
    if testing::test_mode() {
        testing::require_under_root(place.data.root())
            .map_err(|error| CliError::Config(error.to_string()))?;
        if binds && matches!(place.port, PROD_PORT | DEV_PORT) {
            return Err(CliError::Config(format!(
                "test mode never listens on port {}; pass --port 0",
                place.port
            )));
        }
    } else if binds && place.port == 0 {
        return Err(CliError::Config(
            "--port 0 is for tests only (MINICODE_TEST=1)".to_owned(),
        ));
    }
    Ok(place)
}

fn reserve_worktrees(home: &Path) -> Result<(), CliError> {
    let worktrees = home.join(HOME_ROOT).join("worktrees");
    if testing::test_mode() {
        testing::require_contained(&worktrees)
            .map_err(|error| CliError::Config(error.to_string()))?;
    }
    ensure_private_dir(&worktrees).map_err(|error| {
        CliError::Config(format!("cannot create {}: {error}", worktrees.display()))
    })
}

pub fn resolve(
    namespace: Namespace,
    data_dir: Option<&Path>,
    port: Option<u16>,
    home: Option<&Path>,
    binds: bool,
) -> Result<Place, String> {
    let (default_dir, default_port) = match namespace {
        Namespace::Prod => (PROD_DIR, PROD_PORT),
        Namespace::Dev => (DEV_DIR, DEV_PORT),
    };
    let data_dir = match (data_dir, home) {
        (Some(dir), _) => std::path::absolute(dir)
            .map_err(|error| format!("cannot resolve {}: {error}", dir.display()))?,
        (None, Some(home)) => home.join(default_dir),
        (None, None) => return Err("HOME is not set; pass --data-dir".to_owned()),
    };
    let port = port.unwrap_or(default_port);
    if let Some(home) = home {
        let data = testing::resolve(&data_dir);
        let root = testing::resolve(&home.join(HOME_ROOT));
        if root.starts_with(&data) {
            return Err(format!(
                "data directory {} would hold {}, which both namespaces share; use ~/{default_dir}",
                data_dir.display(),
                root.display()
            ));
        }
        let worktrees = testing::resolve(&home.join(HOME_ROOT).join("worktrees"));
        if data.starts_with(&worktrees) {
            return Err(format!(
                "data directory {} is inside the worktrees folder {}; use ~/{default_dir}",
                data_dir.display(),
                worktrees.display()
            ));
        }
    }
    if namespace == Namespace::Dev {
        if let Some(home) = home
            && testing::resolve(&data_dir).starts_with(testing::resolve(&home.join(PROD_DIR)))
        {
            return Err(format!(
                "dev namespace refuses prod data directory {}; use ~/{DEV_DIR}",
                data_dir.display()
            ));
        }
        if binds && port == PROD_PORT {
            return Err(format!(
                "dev namespace refuses prod port {PROD_PORT}; use port {DEV_PORT}"
            ));
        }
    }
    Ok(Place {
        namespace,
        data: DataDir::new(data_dir),
        port,
    })
}

pub fn parse_namespace(text: &str) -> Result<Namespace, String> {
    match text {
        "prod" => Ok(Namespace::Prod),
        "dev" => Ok(Namespace::Dev),
        other => Err(format!("invalid namespace {other}; use prod or dev")),
    }
}

pub(crate) fn out(line: &str) {
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{line}");
    let _ = stdout.flush();
}
