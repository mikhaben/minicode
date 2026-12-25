use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use minicode_app_client::rules::file_preview::local_file_url;

pub const NO_DEFAULT_BROWSER: &str = "No default web browser found";

fn validate_local_file(path: &Path) -> Result<String, String> {
    let metadata =
        std::fs::metadata(path).map_err(|error| format!("{}: {error}", path.display()))?;
    if !metadata.is_file() {
        return Err(format!("{}: Not a file", path.display()));
    }
    local_file_url(path)
}

#[cfg(target_os = "macos")]
pub fn default_browser_app() -> Option<PathBuf> {
    crate::macos::default_browser_app()
}

#[cfg(target_os = "macos")]
pub fn launch_command_with_browser(browser: Option<&Path>, path: &Path) -> Result<Command, String> {
    let url = validate_local_file(path)?;
    let browser = browser
        .filter(|app| app.is_dir())
        .ok_or_else(|| NO_DEFAULT_BROWSER.to_owned())?;
    let mut command = Command::new("/usr/bin/open");
    command.arg("-a").arg(browser).arg(url).stdin(Stdio::null());
    Ok(command)
}

#[cfg(target_os = "linux")]
fn parse_desktop_id(stdout: &[u8]) -> Option<String> {
    let first = String::from_utf8_lossy(stdout)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?
        .to_owned();
    let candidate = first
        .strip_prefix("Default application for")
        .and_then(|rest| rest.rsplit(':').next())
        .map(str::trim)
        .unwrap_or(&first);
    candidate
        .ends_with(".desktop")
        .then(|| candidate.to_owned())
}

#[cfg(target_os = "linux")]
pub fn default_browser_desktop_id() -> Option<String> {
    for (program, args) in [
        ("xdg-settings", &["get", "default-web-browser"][..]),
        ("gio", &["mime", "x-scheme-handler/https"][..]),
    ] {
        let Ok(output) = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        else {
            continue;
        };
        if output.status.success()
            && let Some(id) = parse_desktop_id(&output.stdout)
        {
            return Some(id);
        }
    }
    None
}

#[cfg(target_os = "linux")]
pub fn launch_command_with_desktop_id(
    desktop_id: Option<&str>,
    path: &Path,
) -> Result<Command, String> {
    let url = validate_local_file(path)?;
    let desktop_id = desktop_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| NO_DEFAULT_BROWSER.to_owned())?;
    let mut command = Command::new("gtk-launch");
    command.arg(desktop_id).arg(url).stdin(Stdio::null());
    Ok(command)
}

pub fn launch_command(path: &Path) -> Result<Command, String> {
    #[cfg(target_os = "macos")]
    {
        let browser = default_browser_app();
        launch_command_with_browser(browser.as_deref(), path)
    }
    #[cfg(target_os = "linux")]
    {
        let browser = default_browser_desktop_id();
        launch_command_with_desktop_id(browser.as_deref(), path)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        let _ = validate_local_file(path)?;
        Err("Opening files in the default browser is only supported on macOS and Linux".into())
    }
}

fn run_launch_command(mut command: Command) -> Result<(), String> {
    let output = command
        .output()
        .map_err(|error| format!("Could not open in default browser: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let detail = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if detail.is_empty() {
        Err(format!(
            "Could not open in default browser (exit {})",
            output.status
        ))
    } else {
        Err(detail)
    }
}

pub fn open_in_default_browser(path: &Path) -> Result<(), String> {
    run_launch_command(launch_command(path)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_launch_command_reaps_subprocess_and_reports_nonzero_exit() {
        let ok = Command::new("/usr/bin/true");
        assert!(run_launch_command(ok).is_ok());

        let fail = Command::new("/usr/bin/false");
        let error = run_launch_command(fail).expect_err("nonzero exit must fail");
        assert!(error.contains("exit"), "{error}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_launch_command_targets_default_browser_with_encoded_file_url() {
        let dir = tempfile::tempdir().expect("temp dir");
        let browser = dir.path().join("FakeBrowser.app");
        std::fs::create_dir(&browser).expect("app bundle dir");
        let html = dir.path().join("my report #1.html");
        std::fs::write(&html, "<h1>Report</h1>").expect("html file");

        let command =
            launch_command_with_browser(Some(&browser), &html).expect("browser launch command");
        let args: Vec<String> = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(command.get_program(), "/usr/bin/open");
        assert_eq!(
            args,
            [
                "-a".to_owned(),
                browser.to_string_lossy().into_owned(),
                local_file_url(&html).expect("file url"),
            ]
        );
        assert!(
            args[2].starts_with("file:///") && args[2].ends_with("/my%20report%20%231.html"),
            "encoded file URL passed directly without shell: {:?}",
            args[2]
        );
        assert_eq!(
            launch_command_with_browser(None, &html).expect_err("no browser"),
            NO_DEFAULT_BROWSER
        );
        assert!(launch_command_with_browser(Some(&browser), dir.path()).is_err());
        assert!(
            launch_command_with_browser(Some(&browser), &dir.path().join("missing.html")).is_err()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "Checks the Mac's configured HTTPS handler without launching a browser"]
    fn macos_resolves_the_default_https_browser_bundle_without_launching() {
        let browser = default_browser_app().expect("macOS has a default https browser");
        assert!(
            browser.is_dir(),
            "resolved browser path is an app bundle directory: {}",
            browser.display()
        );
        assert_eq!(
            browser.extension().and_then(|ext| ext.to_str()),
            Some("app"),
            "resolved default browser is a .app bundle: {}",
            browser.display()
        );
    }
}
