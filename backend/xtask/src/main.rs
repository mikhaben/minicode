#![allow(clippy::print_stdout, reason = "xtask reports to the terminal")]

mod bundle;
mod captures;
mod gate_lock;
mod linux;
mod orphans;
mod payload;
mod rules;
mod steps;

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::OnceLock;

use anyhow::Result;

const USAGE: &str = "\
usage: cargo xtask <command>

commands:
  check          source policy, fmt, clippy, nextest, then service install's tests, an orphan scan after each, check-architecture; stops at the first failure
  check-architecture [--root <dir>] [--config <file>]
                 crate layers, target_os cfgs, unsafe allowances, schema files and provider ids per architecture.toml
                 and, before the first public release, no declared migration steps
  linux-check    the nextest suite in rust:1.99 Docker images for linux/arm64 and linux/amd64
  captures import [--check]
                 convert checked-in real-CLI captures offline, or check for stale conversions
  payload [--target <target>]... [--all-available] [--out <dir>] [--check] [--assets <dir>]
                 build the release payload (this machine's target by default) into
                 target/host-payload, or check it; targets: darwin-arm64, linux-x64,
                 linux-arm64";

fn main() -> ExitCode {
    let raw: Vec<OsString> = std::env::args_os().collect();
    if raw.get(1).map(OsString::as_os_str) == Some(OsStr::new(payload::GUARD_COMMAND)) {
        minicode_platform::process::run_guard(raw[2..].to_vec());
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("check") => check(),
        Some("check-architecture") => rules::check_architecture(&args[1..], &workspace_root()),
        Some("linux-check") => linux::linux_check(&workspace_root()),
        Some("captures") if args.get(1).map(String::as_str) == Some("import") => {
            captures::import(&args[2..], &workspace_root())
        }
        Some("payload") => payload::payload(&args[1..], &workspace_root()),
        _ => {
            println!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            eprintln!("xtask: {err:#}");
            ExitCode::FAILURE
        }
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives one level below the workspace root")
        .to_path_buf()
}

fn cargo() -> Command {
    let mut command = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    command.current_dir(workspace_root());
    command
}

static GATE_HOLDER: OnceLock<String> = OnceLock::new();

fn check() -> Result<bool> {
    let root = workspace_root();
    let lock = gate_lock::acquire(
        "backend",
        &gate_lock::lock_path(
            std::env::var_os(gate_lock::LOCK_ENV),
            std::env::var_os("TMPDIR"),
        ),
        root.parent().unwrap_or(&root),
        std::env::var(gate_lock::HOLDER_ENV).ok().as_deref(),
        gate_lock::POLL,
        &mut |line| println!("{line}"),
    )?;
    GATE_HOLDER.get_or_init(|| lock.holder().to_string());
    steps::forward_signals()?;
    let run_id = orphans::run_id()?;
    let steps: [steps::Step<'_>; 8] = [
        ("source standards", &|| {
            run(Command::new("node").current_dir(workspace_root()).args([
                "../scripts/check-code-standards.mjs",
                "--rust",
                "--backend",
            ]))
        }),
        ("fmt", &|| run(cargo().args(["fmt", "--all", "--check"]))),
        ("clippy", &|| {
            run(cargo().args([
                "clippy",
                "--workspace",
                "--all-targets",
                "--locked",
                "--",
                "-D",
                "warnings",
            ]))
        }),
        ("test", &|| {
            nextest(&run_id, &format!("not ({SERVICE_INSTALL_TESTS})"))
        }),
        ("orphans", &|| orphans::check(&run_id)),
        ("service-install", &|| {
            nextest(&run_id, SERVICE_INSTALL_TESTS)
        }),
        ("service-install orphans", &|| orphans::check(&run_id)),
        ("check-architecture", &|| {
            rules::check_architecture(&[], &workspace_root())
        }),
    ];
    steps::run_steps(&steps)
}

const SERVICE_INSTALL_TESTS: &str = "binary_id(minicode-host::it) & test(/^daemon::service::/)";

fn nextest(run_id: &str, filter: &str) -> Result<bool> {
    run(cargo()
        .args(["nextest", "run", "--workspace", "--locked", "-E", filter])
        .env("MINICODE_TEST", "1")
        .env(orphans::RUN_ENV, run_id))
}

fn run(command: &mut Command) -> Result<bool> {
    if let Some(holder) = GATE_HOLDER.get() {
        command.env(gate_lock::HOLDER_ENV, holder);
    }
    steps::run(command)
}
