use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use jiff::Timestamp;
use minicode_client::{Client, ClientOptions};
use minicode_kernel::clock::ZoneSource;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{EnvMap, GuardConfig, testing};
use minicode_platform::process::{ProbeError, binaries::is_executable, run_probe};
use minicode_protocol::auth::{
    AuthDevicesList, AuthDevicesRevoke, AuthPairingCreate, DeviceRevokeParams, PairingCreateParams,
    PairingQr,
};
use qrcode::types::QrError;
use qrcode::{Color, QrCode, render::unicode::Dense1x2};
use serde::Deserialize;
use serde_json::Value;

use super::cli::{CliError, DevicesCommand, Place, out, runtime};
use super::lifecycle::{cli_options, connect_once_as};

const PROBE_WITHIN: Duration = Duration::from_secs(15);

pub(crate) fn pair(
    place: &Place,
    base: Option<String>,
    tailscale: bool,
) -> Result<ExitCode, CliError> {
    runtime()?.block_on(async {
        let client = connect(place, "pair").await?;
        let result = client
            .call::<AuthPairingCreate>(PairingCreateParams {
                base,
                tailscale: tailscale.then_some(true),
            })
            .await
            .map_err(failed)?;
        let qr = link_qr(&result.link).map_err(failed)?;
        let expires = local_time(result.expires_at)?;
        out(&result.link);
        out(&qr.render::<Dense1x2>().build());
        out(&format!("expires {expires}"));
        Ok(ExitCode::SUCCESS)
    })
}

pub(crate) fn devices(place: &Place, command: DevicesCommand) -> Result<ExitCode, CliError> {
    runtime()?.block_on(async {
        let client = connect(place, "devices").await?;
        match command {
            DevicesCommand::List => {
                let result = client
                    .call::<AuthDevicesList>(minicode_protocol::backend::NoParams {})
                    .await
                    .map_err(failed)?;
                out("id  name  kind  created  last seen  expires");
                for device in result.devices {
                    out(&format!(
                        "{}  {}  {}  {}  {}  {}",
                        device.device_id,
                        device.name,
                        device.kind.as_str(),
                        local_time(device.created_at)?,
                        local_time(device.last_seen_at)?,
                        local_time(
                            device
                                .last_seen_at
                                .saturating_add(crate::auth::DEVICE_IDLE_MS)
                        )?
                    ));
                }
            }
            DevicesCommand::Revoke { id } => {
                client
                    .call::<AuthDevicesRevoke>(DeviceRevokeParams { device_id: id })
                    .await
                    .map_err(failed)?;
            }
        }
        Ok(ExitCode::SUCCESS)
    })
}

async fn connect(place: &Place, command: &str) -> Result<Client, CliError> {
    connect_as(place, cli_options(command)).await
}

pub(crate) async fn connect_as(place: &Place, options: ClientOptions) -> Result<Client, CliError> {
    let client = connect_once_as(&place.data, options)
        .await
        .map_err(failed)?;
    if client.welcome().namespace != place.namespace {
        return Err(CliError::Failed(
            "the daemon serves a different namespace".to_owned(),
        ));
    }
    Ok(client)
}

fn link_qr(link: &str) -> Result<QrCode, QrError> {
    QrCode::new(link.as_bytes())
}

pub(crate) fn pairing_qr(link: &str) -> Option<PairingQr> {
    let qr = match link_qr(link) {
        Ok(qr) => qr,
        Err(error) => {
            tracing::warn!(
                error_kind = %minicode_kernel::cause::variant("qr", &error),
                event = "auth.pairing_qr",
                bytes = link.len(),
                "the pairing link has no QR code: {error}"
            );
            return None;
        }
    };
    let modules = qr
        .to_colors()
        .into_iter()
        .map(|color| if color == Color::Dark { '1' } else { '0' })
        .collect();
    let size = u16::try_from(qr.width()).ok()?;
    Some(PairingQr { size, modules })
}

pub(crate) fn failed(error: impl std::fmt::Display) -> CliError {
    CliError::Failed(error.to_string())
}

pub(crate) fn local_time(ms: i64) -> Result<String, CliError> {
    let tz = if testing::test_mode() {
        Some("UTC".into())
    } else {
        std::env::var_os("TZ")
    };
    let zone = minicode_automations::zone::HostZone::new(tz)
        .current()
        .map_err(failed)?;
    Ok(Timestamp::from_millisecond(ms)
        .map_err(failed)?
        .to_zoned(zone)
        .strftime("%Y-%m-%d %H:%M:%S %:z")
        .to_string())
}

fn tailscale_binary() -> Result<PathBuf, BackendError> {
    let binary = testing::external_tool("tailscale")?;
    if testing::test_mode() {
        return Ok(binary);
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let candidate = dir.join(&binary);
            if is_executable(&candidate) {
                return Ok(candidate);
            }
        }
    }
    if let Some(path) = minicode_platform::TAILSCALE_APP_BINARY.map(PathBuf::from)
        && is_executable(&path)
    {
        return Ok(path);
    }
    Err(tailscale_failed(
        "Tailscale isn't installed on this computer. Install it from tailscale.com, or use your own HTTPS address.",
    ))
}

fn tailscale_failed(message: impl Into<String>) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message).with_reason("tailscale_failed")
}

async fn probe(
    binary: &Path,
    args: &[&str],
    env: &EnvMap,
    guard: &GuardConfig,
    cwd: &Path,
) -> Result<Value, BackendError> {
    let output = run_probe(binary, args, env, guard, cwd, PROBE_WITHIN)
        .await
        .map_err(|error| {
            if let Some((limit, _)) = error.output_limit() {
                return BackendError::limit(limit, "tailscale printed too much:");
            }
            match error {
                ProbeError::TimedOut(_) => tailscale_failed(format!(
                    "tailscale timed out: probe_ms={}",
                    PROBE_WITHIN.as_millis()
                )),
                _ => tailscale_failed(
                    "tailscale could not be run or its process tree could not be confirmed gone",
                ),
            }
        })?;
    if output.exit.code != Some(0) {
        return Err(tailscale_failed(format!(
            "tailscale failed ({}): {}",
            output.exit,
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    if args.contains(&"--json") {
        serde_json::from_slice(&output.stdout).map_err(|_| {
            tailscale_failed(format!(
                "tailscale returned invalid JSON: {}",
                String::from_utf8_lossy(&output.stdout).trim()
            ))
        })
    } else {
        Ok(Value::Null)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ServeConfig {
    #[serde(default, rename = "TCP")]
    tcp: HashMap<String, Value>,
    #[serde(default)]
    web: HashMap<String, Value>,
    #[serde(default)]
    allow_funnel: HashMap<String, bool>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum TailscaleServePlan {
    AlreadyConfigured(String),
    Configure { proxy: String, url: String },
}

pub fn tailscale_dns(status: &Value) -> Result<String, BackendError> {
    match status["BackendState"].as_str() {
        None | Some("Running") => {}
        Some("Stopped") => {
            return Err(tailscale_failed(
                "Tailscale is turned off. Open Tailscale and connect, then try again.",
            ));
        }
        Some("NeedsLogin") => {
            return Err(tailscale_failed(
                "Tailscale is signed out. Open Tailscale and sign in, then try again.",
            ));
        }
        Some("NeedsMachineAuth") => {
            return Err(tailscale_failed(
                "This computer is waiting for approval in your Tailscale admin console.",
            ));
        }
        Some(state) => {
            return Err(tailscale_failed(format!(
                "Tailscale is {state}. Wait until it is connected, then try again."
            )));
        }
    }
    let dns = status["Self"]["DNSName"]
        .as_str()
        .unwrap_or("")
        .trim()
        .trim_end_matches('.');
    if dns.is_empty()
        || !dns
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
    {
        return Err(tailscale_failed("tailscale has no usable MagicDNS name"));
    }
    Ok(dns.to_owned())
}

pub fn tailscale_serve_plan(
    dns: &str,
    port: u16,
    config: Value,
) -> Result<TailscaleServePlan, BackendError> {
    let config: Option<ServeConfig> = serde_json::from_value(config)
        .map_err(|_| tailscale_failed("tailscale returned invalid serve configuration"))?;
    let proxy = format!("http://127.0.0.1:{port}");
    let authority = format!("{dns}:443");
    let url = format!("https://{dns}");
    if let Some(config) = &config {
        if config.allow_funnel.get(&authority) == Some(&true) {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                "Tailscale Funnel exposes this daemon publicly; run tailscale funnel --https=443 off",
            )
            .with_reason("tailscale_funnel_enabled"));
        }
        let mapping = config.web.get(&authority);
        if mapping.is_some_and(|mapping| {
            mapping["Handlers"]["/"]["Proxy"].as_str() == Some(proxy.as_str())
        }) && config
            .tcp
            .get("443")
            .is_some_and(|tcp| tcp["HTTPS"] == true)
        {
            return Ok(TailscaleServePlan::AlreadyConfigured(url));
        }
        let web443: HashMap<_, _> = config
            .web
            .iter()
            .filter(|(key, _)| key.ends_with(":443"))
            .collect();
        if config.tcp.contains_key("443") || !web443.is_empty() {
            return Err(BackendError::new(
                ErrorCode::Conflict,
                format!(
                    "tailscale port 443 is already configured: TCP={}, Web={}",
                    config.tcp.get("443").unwrap_or(&Value::Null),
                    serde_json::to_string(&web443).unwrap_or_default()
                ),
            )
            .with_reason("tailscale_port_taken"));
        }
    }
    Ok(TailscaleServePlan::Configure { proxy, url })
}

pub(crate) async fn tailscale_base(port: u16) -> Result<String, BackendError> {
    let binary = tailscale_binary()?;
    let mut env = EnvMap(std::env::vars_os().collect());
    env.0.insert("TAILSCALE_BE_CLI".into(), "1".into());
    let guard = GuardConfig {
        guard_exe: std::env::current_exe()
            .map_err(|_| tailscale_failed("cannot resolve the daemon guard"))?,
        admission: None,
    };
    let cwd = std::env::current_dir()
        .map_err(|_| tailscale_failed("cannot resolve the daemon directory"))?;
    let status = probe(&binary, &["status", "--json"], &env, &guard, &cwd).await?;
    let dns = tailscale_dns(&status)?;
    let config = probe(&binary, &["serve", "status", "--json"], &env, &guard, &cwd).await?;
    match tailscale_serve_plan(&dns, port, config)? {
        TailscaleServePlan::AlreadyConfigured(url) => Ok(url),
        TailscaleServePlan::Configure { proxy, url } => {
            probe(
                &binary,
                &["serve", "--bg", "--https=443", &proxy],
                &env,
                &guard,
                &cwd,
            )
            .await?;
            Ok(url)
        }
    }
}
