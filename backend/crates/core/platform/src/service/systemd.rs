use std::path::Path;

use super::{
    STOP_SECONDS, STOP_TOOL_WITHIN, ServiceHost, ServiceSpec, UNIT, USER_MANAGER_WITHIN, failed,
    poll_until, tool_error,
};
use minicode_kernel::error::BackendError;

const NOT_FOUND: &str = "not-found";

fn unit_quote(value: &str) -> String {
    let escaped = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('\n', "\\n");
    format!("\"{escaped}\"")
}

pub(crate) fn systemd_unit(spec: &ServiceSpec) -> String {
    let exec: Vec<String> = spec
        .arguments()
        .iter()
        .map(|argument| unit_quote(&argument.replace('$', "$$")))
        .collect();
    format!(
        "[Unit]\n\
         Description=Minicode Host\n\
         After=network.target\n\
         \n\
         [Service]\n\
         ExecStart={exec}\n\
         Environment={path}\n\
         Restart=on-failure\n\
         RestartSec=5\n\
         KillMode=mixed\n\
         OOMPolicy=continue\n\
         TimeoutStopSec={STOP_SECONDS}\n\
         RestartPreventExitStatus=78\n\
         \n\
         [Install]\n\
         WantedBy=default.target\n",
        exec = exec.join(" "),
        path = unit_quote(&format!("PATH={}", spec.path_env)),
    )
}

pub(super) fn exec_start(unit: &str) -> Result<Vec<String>, String> {
    let mut lines = unit.lines().filter(|line| {
        line.split_once('=')
            .is_some_and(|(key, _)| key.trim() == "ExecStart")
    });
    let (Some(line), None) = (lines.next(), lines.next()) else {
        return Err("it doesn't have exactly one ExecStart line".to_owned());
    };
    let value = line
        .strip_prefix("ExecStart=")
        .ok_or("its ExecStart line isn't written ExecStart=")?;
    let mut arguments = Vec::new();
    let mut chars = value.chars();
    loop {
        if chars.next() != Some('"') {
            return Err("an ExecStart argument isn't double-quoted".to_owned());
        }
        let mut argument = String::new();
        loop {
            let decoded = match chars.next() {
                None => return Err("an ExecStart argument's quote isn't closed".to_owned()),
                Some('"') => break,
                Some('\\') => match chars.next() {
                    Some('\\') => '\\',
                    Some('"') => '"',
                    Some('n') => '\n',
                    _ => {
                        return Err(
                            "an ExecStart argument has an escape this build doesn't write"
                                .to_owned(),
                        );
                    }
                },
                Some(doubled @ ('%' | '$')) => {
                    if chars.next() != Some(doubled) {
                        return Err(format!(
                            "an ExecStart argument has a single {doubled}, which systemd expands"
                        ));
                    }
                    doubled
                }
                Some(other) => other,
            };
            argument.push(decoded);
        }
        arguments.push(argument);
        match chars.next() {
            None => return Ok(arguments),
            Some(' ') => {}
            Some(_) => {
                return Err("ExecStart's arguments aren't separated by one space".to_owned());
            }
        }
    }
}

pub(super) async fn prepare(host: &ServiceHost) -> Result<(), BackendError> {
    let user = host.user.as_str();
    host.run("loginctl", &["enable-linger", user, "--no-ask-password"])
        .await?;
    let linger = host
        .run(
            "loginctl",
            &["show-user", user, "--property=Linger", "--value"],
        )
        .await?;
    if !(linger.succeeded() && linger.stdout.trim() == "yes") {
        return Err(tool_error(
            "linger_disabled",
            format!(
                "This host needs systemd user services and lingering to keep sessions running \
                 after SSH disconnects. An administrator can enable it with: sudo loginctl \
                 enable-linger {user}"
            ),
        ));
    }
    let runtime = host
        .env
        .0
        .get(std::ffi::OsStr::new("XDG_RUNTIME_DIR"))
        .map(Path::new)
        .map(Path::to_owned)
        .unwrap_or_default();
    let deadline = tokio::time::Instant::now() + USER_MANAGER_WITHIN;
    let ready = poll_until(deadline, |_| {
        let runtime = runtime.clone();
        async move { Ok(runtime.join("bus").exists() || runtime.join("systemd/private").exists()) }
    })
    .await?;
    if ready {
        return Ok(());
    }
    Err(tool_error(
        "user_manager_unavailable",
        format!(
            "The systemd user manager did not start within user_manager_ms={} after lingering \
             was enabled. Check it with: systemctl --user status",
            USER_MANAGER_WITHIN.as_millis()
        ),
    ))
}

pub(super) async fn loaded(host: &ServiceHost) -> Result<bool, BackendError> {
    let args = ["--user", "show", UNIT, "--property=LoadState", "--value"];
    let output = host.run_ok("systemctl", &args).await?;
    let state = output.stdout.trim();
    Ok(!state.is_empty() && state != NOT_FOUND)
}

pub(super) async fn unload(host: &ServiceHost) -> Result<bool, BackendError> {
    if !loaded(host).await? {
        return Ok(false);
    }
    host.run_ok_within("systemctl", &["--user", "stop", UNIT], STOP_TOOL_WITHIN)
        .await?;
    Ok(true)
}

pub(super) async fn disable(host: &ServiceHost) -> Result<bool, BackendError> {
    if !loaded(host).await? {
        return Ok(false);
    }
    host.run_ok_within(
        "systemctl",
        &["--user", "disable", "--now", UNIT],
        STOP_TOOL_WITHIN,
    )
    .await?;
    Ok(true)
}

pub(super) async fn start_existing(host: &ServiceHost) -> Result<(), BackendError> {
    host.run_ok("systemctl", &["--user", "start", UNIT])
        .await
        .map(drop)
}

pub(super) async fn start(host: &ServiceHost) -> Result<(), BackendError> {
    host.run_ok("systemctl", &["--user", "enable", "--now", UNIT])
        .await
        .map(drop)
}

pub(super) async fn load(host: &ServiceHost) -> Result<(), BackendError> {
    host.run_ok("systemctl", &["--user", "daemon-reload"])
        .await?;
    host.run_ok("systemctl", &["--user", "enable", "--now", UNIT])
        .await
        .map(drop)
}

pub(super) async fn removed(host: &ServiceHost) -> Result<Vec<String>, BackendError> {
    let args = ["--user", "daemon-reload"];
    let output = host.run("systemctl", &args).await?;
    if !output.succeeded() {
        return Err(failed("systemctl", &args, &output));
    }
    Ok(vec![format!(
        "Lingering is still enabled for {user}; other user services may rely on it. To turn it \
         off: loginctl disable-linger {user}",
        user = host.user
    )])
}
