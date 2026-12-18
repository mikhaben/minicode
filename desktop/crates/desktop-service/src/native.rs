use crate::{HelperIdentity, HostConfig, HostError, ServiceTools, daemon};
use std::{path::Path, process::Output};

#[cfg(target_os = "macos")]
fn io_error(error: std::io::Error) -> HostError {
    HostError::new("unavailable", error.to_string())
}

pub struct NativeTools;
impl ServiceTools for NativeTools {
    fn process(&self, config: &HostConfig, args: &[&str]) -> Result<Output, HostError> {
        daemon::cli(config, args)
    }
    fn helper_identity(&self, payload: &Path) -> Result<HelperIdentity, HostError> {
        #[cfg(target_os = "linux")]
        {
            let _ = payload;
            Ok(HelperIdentity::NotApplicable)
        }
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
            use std::process::{Command, Stdio};
            use std::time::Duration;
            let root = std::env::temp_dir().join(format!("mc-helper-{}", uuid::Uuid::new_v4()));
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&root)
                .map_err(io_error)?;
            let result = (|| {
                let bundle = root.join("Minicode.app");
                let target = payload.join("darwin-arm64");
                for (source, dest) in [
                    ("minicode-host", "Contents/MacOS/minicode-host"),
                    ("Info.plist", "Contents/Info.plist"),
                    ("CodeResources", "Contents/_CodeSignature/CodeResources"),
                ] {
                    let dest = bundle.join(dest);
                    std::fs::create_dir_all(
                        dest.parent()
                            .expect("the destination has a bundle-relative parent"),
                    )
                    .map_err(io_error)?;
                    std::fs::copy(target.join(source), &dest).map_err(io_error)?;
                    std::fs::set_permissions(
                        &dest,
                        std::fs::Permissions::from_mode(if source == "minicode-host" {
                            0o700
                        } else {
                            0o600
                        }),
                    )
                    .map_err(io_error)?;
                }

                let run = |args: &[&str]| {
                    daemon::run_command(
                        Command::new("/usr/bin/codesign")
                            .args(args)
                            .arg(&bundle)
                            .stdin(Stdio::null()),
                        Duration::from_secs(15),
                    )
                };
                let verified = run(&["--verify", "--strict"])?;
                if !verified.status.success() {
                    return Err(HostError::new(
                        "identity_mismatch",
                        format!(
                            "Invalid canonical helper signature: {}",
                            String::from_utf8_lossy(&verified.stderr).trim()
                        ),
                    ));
                }
                let shown = run(&["-d", "-r-", "--verbose=4"])?;
                let text = format!(
                    "{}\n{}",
                    String::from_utf8_lossy(&shown.stdout),
                    String::from_utf8_lossy(&shown.stderr)
                );
                let requirement = text
                    .lines()
                    .find_map(|line| {
                        line.strip_prefix("designated => ")
                            .or_else(|| line.strip_prefix("# designated => "))
                    })
                    .ok_or_else(|| {
                        HostError::new(
                            "identity_mismatch",
                            "Canonical helper has no designated requirement",
                        )
                    })?;
                let adhoc = requirement.starts_with("cdhash ");
                let identifier = if adhoc {
                    "Identifier=com.minicode.host"
                } else {
                    "Identifier=com.minicode.desktop"
                };
                if !shown.status.success() || !text.lines().any(|line| line == identifier) {
                    return Err(HostError::new(
                        "identity_mismatch",
                        format!("Canonical helper requires {identifier}"),
                    ));
                }
                Ok(if adhoc {
                    HelperIdentity::AdHoc
                } else {
                    HelperIdentity::Signed(requirement.to_owned())
                })
            })();
            let _ = std::fs::remove_dir_all(root);
            result
        }
    }
}
