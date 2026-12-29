use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use minicode_client::CallError;
use minicode_protocol::Namespace;
use minicode_protocol::jobs::{
    DeviceActionKind, DeviceActionParams, DeviceCloseParams, DeviceListParams, DeviceOpenParams,
    DevicesAction, DevicesClose, DevicesList, DevicesOpen,
};
use serde_json::{Value, json};
use uuid::Uuid;

use super::jobs::{ConnectFailure, EXIT_DAEMON, connect_once, parse_duration, resolve_target};

const EXIT_USAGE: u8 = 2;

const DEVICES_USAGE: &str =
    "minicode-cli devices: control an existing iOS simulator locally or on another machine.

  minicode-cli devices list [--on <machine>]
  minicode-cli devices open [--on <machine>] --id <udid>
  minicode-cli devices launch --device <handle> --app <bundleId> [--relaunch]
  minicode-cli devices screenshot --device <handle> [--out <path>]
  minicode-cli devices tap --device <handle> (--target <ref> | --x <n> --y <n>)
  minicode-cli devices press --device <handle> (--target <ref> | --x <n> --y <n>) --hold-ms <ms>
  minicode-cli devices type --device <handle> [--target <ref>] --text <text>
  minicode-cli devices swipe --device <handle> --from-x <n> --from-y <n> --to-x <n> --to-y <n> [--duration-ms <ms>]
  minicode-cli devices tree --device <handle>
  minicode-cli devices install --device <handle> --job <jobId> --path <collected path>
  minicode-cli devices close --device <handle>";

pub(super) fn main(args: Vec<OsString>) -> ExitCode {
    let Some(sub) = args.first().and_then(|arg| arg.to_str()) else {
        let _ = writeln!(io::stderr(), "{DEVICES_USAGE}");
        return ExitCode::from(EXIT_USAGE);
    };
    if matches!(sub, "help" | "--help" | "-h") {
        let _ = writeln!(io::stdout(), "{DEVICES_USAGE}");
        return ExitCode::SUCCESS;
    }
    let rest = args[1..].to_vec();
    if rest
        .iter()
        .any(|arg| arg.to_str().is_some_and(|s| matches!(s, "-h" | "--help")))
    {
        let _ = writeln!(io::stdout(), "{DEVICES_USAGE}");
        return ExitCode::SUCCESS;
    }
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(error) => {
            let _ = writeln!(io::stderr(), "minicode: cannot start runtime: {error}");
            return ExitCode::from(EXIT_DAEMON);
        }
    };
    let code = runtime.block_on(run_subcommand(sub, rest));
    ExitCode::from(code)
}

fn print_json(value: Value, exit: u8) -> u8 {
    let mut out = io::stdout().lock();
    if writeln!(out, "{value}").and_then(|()| out.flush()).is_err() {
        return 1;
    }
    exit
}

fn print_call_error(error: CallError) -> u8 {
    match error {
        CallError::Server(err) => print_json(
            json!({
                "ok": false,
                "code": err.reason.unwrap_or_else(|| format!("{:?}", err.code).to_lowercase()),
                "error": err.message,
            }),
            1,
        ),
        other => print_json(
            json!({
                "ok": false,
                "code": "daemon_error",
                "error": other.to_string(),
            }),
            EXIT_DAEMON,
        ),
    }
}

fn parse_namespace(value: &str) -> Result<Namespace, String> {
    match value {
        "prod" => Ok(Namespace::Prod),
        "dev" => Ok(Namespace::Dev),
        other => Err(format!("invalid namespace {other:?}; expected dev or prod")),
    }
}

fn next_str(args: &[OsString], index: &mut usize, flag: &str) -> Result<String, String> {
    let value = args
        .get(*index)
        .ok_or_else(|| format!("missing value for {flag}"))?
        .to_str()
        .ok_or_else(|| format!("value for {flag} must be UTF-8"))?
        .to_owned();
    *index += 1;
    Ok(value)
}

fn next_f64(args: &[OsString], index: &mut usize, flag: &str) -> Result<f64, String> {
    let raw = next_str(args, index, flag)?;
    raw.parse::<f64>()
        .map_err(|_| format!("invalid number for {flag}: {raw:?}"))
}

fn next_u64(args: &[OsString], index: &mut usize, flag: &str) -> Result<u64, String> {
    let raw = next_str(args, index, flag)?;
    raw.parse::<u64>()
        .map_err(|_| format!("invalid integer for {flag}: {raw:?}"))
}

async fn connect_cli(
    data_dir: Option<&PathBuf>,
    namespace: Option<Namespace>,
) -> Result<minicode_client::Client, u8> {
    let target = match resolve_target(data_dir.map(|p| p.as_path()), namespace) {
        Ok(t) => t,
        Err(msg) => {
            return Err(print_json(
                json!({ "ok": false, "code": "daemon_error", "error": msg }),
                EXIT_DAEMON,
            ));
        }
    };
    match connect_once(&target).await {
        Ok(client) => Ok(client),
        Err(ConnectFailure::Transient(msg) | ConnectFailure::Fatal(msg)) => Err(print_json(
            json!({ "ok": false, "code": "daemon_error", "error": msg }),
            EXIT_DAEMON,
        )),
    }
}

fn usage_err(msg: String) -> u8 {
    let _ = writeln!(io::stderr(), "minicode: {msg}");
    EXIT_USAGE
}

async fn run_subcommand(sub: &str, args: Vec<OsString>) -> u8 {
    let mut data_dir: Option<PathBuf> = None;
    let mut namespace: Option<Namespace> = None;
    let mut on: Option<String> = None;
    let mut udid: Option<String> = None;
    let mut device: Option<String> = None;
    let mut out_path: Option<PathBuf> = None;
    let mut target: Option<String> = None;
    let mut x: Option<f64> = None;
    let mut y: Option<f64> = None;
    let mut from_x: Option<f64> = None;
    let mut from_y: Option<f64> = None;
    let mut to_x: Option<f64> = None;
    let mut to_y: Option<f64> = None;
    let mut hold_ms: Option<u64> = None;
    let mut duration_ms: Option<u64> = None;
    let mut text: Option<String> = None;
    let mut job_id: Option<String> = None;
    let mut install_path: Option<String> = None;
    let mut app_bundle_id: Option<String> = None;
    let mut relaunch = false;

    let mut index = 0;
    while index < args.len() {
        let Some(flag) = args[index].to_str() else {
            return usage_err("arguments must be UTF-8".to_owned());
        };
        index += 1;
        let parsed = match flag {
            "--data-dir" => {
                next_str(&args, &mut index, flag).map(|v| data_dir = Some(PathBuf::from(v)))
            }
            "--namespace" => next_str(&args, &mut index, flag)
                .and_then(|v| parse_namespace(&v))
                .map(|ns| namespace = Some(ns)),
            "--on" => next_str(&args, &mut index, flag).map(|v| on = Some(v)),
            "--id" | "--udid" => next_str(&args, &mut index, flag).map(|v| udid = Some(v)),
            "--device" => next_str(&args, &mut index, flag).map(|v| device = Some(v)),
            "--out" => next_str(&args, &mut index, flag).map(|v| out_path = Some(PathBuf::from(v))),
            "--target" => next_str(&args, &mut index, flag).map(|v| target = Some(v)),
            "--x" => next_f64(&args, &mut index, flag).map(|v| x = Some(v)),
            "--y" => next_f64(&args, &mut index, flag).map(|v| y = Some(v)),
            "--from-x" => next_f64(&args, &mut index, flag).map(|v| from_x = Some(v)),
            "--from-y" => next_f64(&args, &mut index, flag).map(|v| from_y = Some(v)),
            "--to-x" => next_f64(&args, &mut index, flag).map(|v| to_x = Some(v)),
            "--to-y" => next_f64(&args, &mut index, flag).map(|v| to_y = Some(v)),
            "--hold-ms" => next_u64(&args, &mut index, flag).map(|v| hold_ms = Some(v)),
            "--duration-ms" => next_u64(&args, &mut index, flag).map(|v| duration_ms = Some(v)),
            "--duration" => next_str(&args, &mut index, flag)
                .and_then(|v| parse_duration(&v))
                .map(|d| {
                    let ms = d.as_millis() as u64;
                    if sub == "press" {
                        hold_ms = Some(ms);
                    } else {
                        duration_ms = Some(ms);
                    }
                }),
            "--text" => next_str(&args, &mut index, flag).map(|v| text = Some(v)),
            "--job" | "--jobId" => next_str(&args, &mut index, flag).map(|v| job_id = Some(v)),
            "--path" => next_str(&args, &mut index, flag).map(|v| install_path = Some(v)),
            "--app" => next_str(&args, &mut index, flag).map(|v| app_bundle_id = Some(v)),
            "--relaunch" => {
                relaunch = true;
                Ok(())
            }
            other => Err(format!("unknown option {other} for `devices {sub}`")),
        };
        if let Err(msg) = parsed {
            return usage_err(msg);
        }
    }

    let cwd = std::env::current_dir()
        .ok()
        .map(|p| p.display().to_string());

    match sub {
        "list" => {
            let client = match connect_cli(data_dir.as_ref(), namespace).await {
                Ok(c) => c,
                Err(code) => return code,
            };
            match client
                .call::<DevicesList>(DeviceListParams { app: None, on, cwd })
                .await
            {
                Ok(res) => print_json(json!({ "ok": true, "result": res }), 0),
                Err(err) => print_call_error(err),
            }
        }
        "open" => {
            let Some(udid) = udid else {
                return usage_err("devices open requires --id <udid>".to_owned());
            };
            let client = match connect_cli(data_dir.as_ref(), namespace).await {
                Ok(c) => c,
                Err(code) => return code,
            };
            match client
                .call::<DevicesOpen>(DeviceOpenParams {
                    app: None,
                    on,
                    cwd,
                    udid,
                })
                .await
            {
                Ok(res) => print_json(
                    json!({ "ok": true, "device": res.device, "result": res }),
                    0,
                ),
                Err(err) => print_call_error(err),
            }
        }
        "close" => {
            let Some(device) = device else {
                return usage_err("devices close requires --device <handle>".to_owned());
            };
            let client = match connect_cli(data_dir.as_ref(), namespace).await {
                Ok(c) => c,
                Err(code) => return code,
            };
            match client
                .call::<DevicesClose>(DeviceCloseParams { app: None, device })
                .await
            {
                Ok(res) => print_json(json!({ "ok": true, "result": res }), 0),
                Err(err) => print_call_error(err),
            }
        }
        "screenshot" | "launch" | "tap" | "press" | "type" | "swipe" | "tree" | "install" => {
            let Some(device) = device else {
                return usage_err(format!("devices {sub} requires --device <handle>"));
            };
            let action = match sub {
                "screenshot" => DeviceActionKind::Screenshot,
                "launch" => {
                    let Some(bundle) = app_bundle_id else {
                        return usage_err("devices launch requires --app <bundleId>".to_owned());
                    };
                    DeviceActionKind::Launch {
                        app_bundle_id: bundle,
                        relaunch,
                    }
                }
                "tree" => DeviceActionKind::Tree,
                "tap" => DeviceActionKind::Tap { target, x, y },
                "press" => {
                    let Some(ms) = hold_ms else {
                        return usage_err("devices press requires --hold-ms <ms>".to_owned());
                    };
                    DeviceActionKind::Press {
                        target,
                        x,
                        y,
                        hold_ms: ms,
                    }
                }
                "type" => {
                    let Some(text) = text else {
                        return usage_err("devices type requires --text <text>".to_owned());
                    };
                    DeviceActionKind::Type { target, text }
                }
                "swipe" => match (from_x, from_y, to_x, to_y) {
                    (Some(fx), Some(fy), Some(tx), Some(ty)) => DeviceActionKind::Swipe {
                        from_x: fx,
                        from_y: fy,
                        to_x: tx,
                        to_y: ty,
                        duration_ms,
                    },
                    _ => {
                        return usage_err(
                            "devices swipe requires --from-x, --from-y, --to-x and --to-y"
                                .to_owned(),
                        );
                    }
                },
                "install" => {
                    if app_bundle_id.is_some() {
                        return usage_err("devices install does not accept --app".to_owned());
                    }
                    match (job_id, install_path) {
                        (Some(job_id), Some(path)) => DeviceActionKind::Install { job_id, path },
                        _ => {
                            return usage_err(
                                "devices install requires --job <jobId> and --path <collected path>"
                                    .to_owned(),
                            );
                        }
                    }
                }
                _ => unreachable!(),
            };
            let client = match connect_cli(data_dir.as_ref(), namespace).await {
                Ok(c) => c,
                Err(code) => return code,
            };
            match client
                .call::<DevicesAction>(DeviceActionParams {
                    app: None,
                    device,
                    action,
                })
                .await
            {
                Ok(res) => {
                    if sub == "screenshot" {
                        let Some(b64) = res.png_base64.as_deref() else {
                            return print_json(
                                json!({
                                    "ok": false,
                                    "code": "missing_screenshot",
                                    "error": "daemon returned no screenshot bytes",
                                }),
                                1,
                            );
                        };
                        let out_file = out_path.unwrap_or_else(|| {
                            std::env::temp_dir()
                                .join(format!("minicode-device-{}.png", Uuid::now_v7()))
                        });
                        match BASE64.decode(b64) {
                            Ok(bytes) => {
                                if let Some(parent) = out_file.parent()
                                    && !parent.as_os_str().is_empty()
                                {
                                    let _ = fs::create_dir_all(parent);
                                }
                                if let Err(error) = fs::write(&out_file, &bytes) {
                                    return print_json(
                                        json!({
                                            "ok": false,
                                            "code": "io_error",
                                            "error": format!("cannot write {}: {error}", out_file.display()),
                                        }),
                                        1,
                                    );
                                }
                                return print_json(
                                    json!({
                                        "ok": true,
                                        "path": out_file.display().to_string(),
                                        "bytes": bytes.len(),
                                    }),
                                    0,
                                );
                            }
                            Err(error) => {
                                return print_json(
                                    json!({
                                        "ok": false,
                                        "code": "decode_error",
                                        "error": format!("invalid screenshot base64: {error}"),
                                    }),
                                    1,
                                );
                            }
                        }
                    }
                    print_json(json!({ "ok": true, "result": res }), 0)
                }
                Err(err) => print_call_error(err),
            }
        }
        other => usage_err(format!(
            "unknown devices subcommand {other:?}; run `minicode-cli devices --help`"
        )),
    }
}
