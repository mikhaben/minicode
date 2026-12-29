use std::ffi::{OsStr, OsString};
use std::path::Path;
use std::process::ExitCode;

use minicode_host::process::{HARNESS_NOFILE_ENV, HARNESS_UMASK_ENV};

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().collect();
    if args
        .first()
        .and_then(|program| Path::new(program).file_name())
        .is_some_and(|name| name == minicode_host::agent_cli::NAME)
    {
        return minicode_host::agent_cli::main(args[1..].to_vec());
    }
    if args.get(1).map(OsString::as_os_str)
        == Some(OsStr::new(minicode_host::checkpoint_gate::NAME))
    {
        return minicode_host::checkpoint_gate::main(args[2..].to_vec());
    }
    if args.get(1).map(OsString::as_os_str) == Some(OsStr::new("guard")) {
        enter_guard();
        minicode_host::process::run_guard(args[2..].to_vec());
    }
    if args.get(1).map(OsString::as_os_str)
        == Some(OsStr::new(minicode_platform::process::held::HELD_ARG))
    {
        return ExitCode::from(minicode_platform::process::held::run_held(&args[2..]));
    }
    enter_daemon();
    minicode_host::host_cli(args)
}

#[allow(
    unsafe_code,
    reason = "edition 2024 makes environment writes unsafe; this runs before any thread exists"
)]
fn enter_daemon() {
    let passed = std::env::var(HARNESS_UMASK_ENV).ok();
    let dropped: Vec<OsString> = std::env::vars_os()
        .map(|(key, _)| key)
        .filter(|key| {
            minicode_host::is_scrubbed(key) || key == HARNESS_UMASK_ENV || key == HARNESS_NOFILE_ENV
        })
        .collect();
    for key in dropped {
        unsafe { std::env::remove_var(key) };
    }
    minicode_host::process::enter_private_umask(passed.as_deref());
}

#[allow(
    unsafe_code,
    reason = "edition 2024 makes environment writes unsafe; this runs before any thread exists"
)]
fn enter_guard() {
    let mask = std::env::var(HARNESS_UMASK_ENV)
        .ok()
        .and_then(|text| rustix::fs::RawMode::from_str_radix(&text, 8).ok());
    if let Some(mask) = mask {
        rustix::process::umask(rustix::fs::Mode::from_raw_mode(mask));
    }
    let soft = std::env::var(HARNESS_NOFILE_ENV)
        .ok()
        .and_then(|text| text.parse::<u64>().ok());
    if let Some(soft) = soft {
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        let limit = getrlimit(Resource::Nofile);
        let _ = setrlimit(
            Resource::Nofile,
            Rlimit {
                current: Some(limit.maximum.map_or(soft, |hard| soft.min(hard))),
                maximum: limit.maximum,
            },
        );
    }
    unsafe {
        std::env::remove_var(HARNESS_UMASK_ENV);
        std::env::remove_var(HARNESS_NOFILE_ENV);
    }
}
