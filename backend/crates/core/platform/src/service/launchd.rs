use std::path::Path;
use std::time::Duration;

use tokio::time::Instant;

use super::{
    LABEL, POLL, STOP_SECONDS, STOP_TOOL_WITHIN, ServiceHost, ServiceSpec, TOOL_WITHIN, failed,
    poll_until, tool_error,
};
use crate::payload::APP_IDENTIFIER;
use minicode_kernel::error::{BackendError, ErrorCode};

const NOT_LOADED: [i32; 2] = [3, 113];

fn xml(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '&' => escaped.push_str("&amp;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

pub(crate) fn launch_agent_plist(spec: &ServiceSpec) -> String {
    let arguments: String = spec
        .arguments()
        .iter()
        .map(|argument| format!("<string>{}</string>", xml(argument)))
        .collect();
    let log = xml(&spec.log());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\"><dict>\n\
         <key>Label</key><string>{LABEL}</string>\n\
         <key>AssociatedBundleIdentifiers</key><array><string>{APP_IDENTIFIER}</string></array>\n\
         <key>ProgramArguments</key><array>{arguments}</array>\n\
         <key>RunAtLoad</key><true/>\n\
         <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>\n\
         <key>ThrottleInterval</key><integer>10</integer>\n\
         <key>ProcessType</key><string>Interactive</string>\n\
         <key>ExitTimeOut</key><integer>{STOP_SECONDS}</integer>\n\
         <key>EnvironmentVariables</key><dict><key>PATH</key><string>{path}</string></dict>\n\
         <key>StandardOutPath</key><string>{log}</string>\n\
         <key>StandardErrorPath</key><string>{log}</string>\n\
         </dict></plist>\n",
        path = xml(&spec.path_env),
    )
}

pub(super) fn program_arguments(plist: &str) -> Result<Vec<String>, String> {
    const ARGUMENTS: &str = "<key>ProgramArguments</key>";
    let label = format!("<key>Label</key><string>{LABEL}</string>");
    if plist.matches(label.as_str()).count() != 1 {
        return Err(format!("it doesn't name the label {LABEL} exactly once"));
    }
    if plist.contains("<key>Program</key>") {
        return Err("it has a Program key, which launchd runs instead".to_owned());
    }
    if plist.matches(ARGUMENTS).count() != 1 {
        return Err("it doesn't hold exactly one ProgramArguments".to_owned());
    }
    let after_key = plist.split_once(ARGUMENTS).map_or("", |(_, rest)| rest);
    let array = after_key
        .strip_prefix("<array>")
        .and_then(|rest| rest.split_once("</array>"))
        .map(|(array, _)| array)
        .ok_or("its ProgramArguments isn't one <array> as this build writes it")?;
    let mut arguments = Vec::new();
    let mut rest = array;
    while !rest.is_empty() {
        let (value, after) = rest
            .strip_prefix("<string>")
            .and_then(|inner| inner.split_once("</string>"))
            .ok_or("its ProgramArguments holds something other than <string> entries")?;
        arguments.push(xml_decode(value)?);
        rest = after;
    }
    Ok(arguments)
}

fn xml_decode(value: &str) -> Result<String, String> {
    let mut decoded = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find(['&', '<', '>', '"', '\'']) {
        decoded.push_str(&rest[..at]);
        let tail = &rest[at..];
        let (entity, character) = [
            ("&lt;", '<'),
            ("&gt;", '>'),
            ("&amp;", '&'),
            ("&quot;", '"'),
            ("&apos;", '\''),
        ]
        .into_iter()
        .find(|(entity, _)| tail.starts_with(entity))
        .ok_or_else(|| {
            format!("an argument has a character or entity this build doesn't write: {tail:.16}")
        })?;
        decoded.push(character);
        rest = &tail[entity.len()..];
    }
    decoded.push_str(rest);
    Ok(decoded)
}

fn domain(host: &ServiceHost) -> String {
    format!("gui/{}", host.uid)
}

fn service(host: &ServiceHost) -> String {
    format!("{}/{LABEL}", domain(host))
}

pub(super) async fn prepare(host: &ServiceHost) -> Result<(), BackendError> {
    let service = service(host);
    let output = host.run("launchctl", &["print", service.as_str()]).await?;
    if matches!(output.code, Some(0)) || output.code.is_some_and(|code| NOT_LOADED.contains(&code))
    {
        return Ok(());
    }
    Err(BackendError::new(
        ErrorCode::Unavailable,
        "Sign in at the Mac's desktop once, then reconnect. Minicode Host runs as a login \
         service; keep the Mac signed in and awake.",
    )
    .with_reason("gui_session_required"))
}

pub(super) async fn loaded(host: &ServiceHost) -> Result<bool, BackendError> {
    loaded_within(host, TOOL_WITHIN).await
}

async fn loaded_within(host: &ServiceHost, within: Duration) -> Result<bool, BackendError> {
    let service = service(host);
    let args = ["print", service.as_str()];
    let output = host.run_within("launchctl", &args, within).await?;
    match output.code {
        Some(0) => Ok(true),
        Some(code) if NOT_LOADED.contains(&code) => Ok(false),
        _ => Err(failed("launchctl", &args, &output)),
    }
}

pub(super) async fn unload(host: &ServiceHost) -> Result<bool, BackendError> {
    if !loaded(host).await? {
        return Ok(false);
    }
    let deadline = Instant::now() + STOP_TOOL_WITHIN;
    let left = || deadline.saturating_duration_since(Instant::now());
    let service = service(host);
    let waited = host
        .run_within(
            "launchctl",
            &["bootout", "--wait", service.as_str()],
            left(),
        )
        .await?;
    if waited.succeeded() || !loaded_within(host, left().min(TOOL_WITHIN)).await? {
        return Ok(true);
    }
    let args = ["bootout", service.as_str()];
    let plain = host.run_within("launchctl", &args, left()).await?;
    if !plain.succeeded() && loaded_within(host, left().min(TOOL_WITHIN)).await? {
        return Err(failed("launchctl", &args, &plain));
    }
    let gone = poll_until(deadline, move |left| async move {
        loaded_within(host, left.min(TOOL_WITHIN))
            .await
            .map(|loaded| !loaded)
    })
    .await?;
    if gone {
        return Ok(true);
    }
    Err(tool_error(
        "service_still_loaded",
        format!(
            "{service} was still loaded after bootout (service_stop_tool_ms={}, polled every {} \
             ms)",
            STOP_TOOL_WITHIN.as_millis(),
            POLL.as_millis()
        ),
    ))
}

pub(super) async fn start_existing(host: &ServiceHost) -> Result<(), BackendError> {
    if loaded(host).await? {
        let service = service(host);
        return host
            .run_ok("launchctl", &["kickstart", service.as_str()])
            .await
            .map(drop);
    }
    load(host, &host.unit_file()).await
}

pub(super) async fn load(host: &ServiceHost, plist: &Path) -> Result<(), BackendError> {
    enable(host).await?;
    let domain = domain(host);
    let plist = plist.to_string_lossy();
    host.run_ok("launchctl", &["bootstrap", domain.as_str(), &*plist])
        .await
        .map(drop)
}

async fn enable(host: &ServiceHost) -> Result<(), BackendError> {
    let service = service(host);
    host.run_ok("launchctl", &["enable", service.as_str()])
        .await
        .map(drop)
}

pub(super) async fn start(host: &ServiceHost) -> Result<(), BackendError> {
    if !loaded(host).await? {
        return load(host, &host.unit_file()).await;
    }
    enable(host).await?;
    let service = service(host);
    host.run_ok("launchctl", &["kickstart", service.as_str()])
        .await
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn spec(program: &str) -> ServiceSpec {
        ServiceSpec {
            data_dir: PathBuf::from("/Users/u/.minicode/prod"),
            port: 3784,
            program: PathBuf::from(program),
            path_env: "/usr/bin:/bin".to_owned(),
        }
    }

    #[test]
    fn the_plist_runs_the_bundle_and_names_the_app() {
        let program = "/Users/u/.minicode/prod/current/darwin-arm64/Minicode.app/Contents/MacOS/minicode-host";
        let plist = launch_agent_plist(&spec(program));
        assert!(
            plist.contains(
                "<key>AssociatedBundleIdentifiers</key><array><string>com.minicode.desktop\
                 </string></array>"
            ),
            "{plist}"
        );
        assert_eq!(
            program_arguments(&plist).unwrap(),
            [
                program,
                "serve",
                "--namespace",
                "prod",
                "--data-dir",
                "/Users/u/.minicode/prod",
                "--port",
                "3784"
            ]
        );
    }
}
