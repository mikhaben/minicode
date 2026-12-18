use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use minicode_platform::payload::{
    AD_HOC_IDENTIFIER, AD_HOC_NAME, APP_BUNDLE, APP_IDENTIFIER, APP_NAME, HOST_FILE, bundle_member,
    file_mode, target_file_names,
};

pub(crate) const CODESIGN_IDENTITY_VARIABLE: &str = "MINICODE_CODESIGN_IDENTITY";

const USAGE_DESCRIPTIONS: [(&str, &str); 13] = [
    (
        "NSDesktopFolderUsageDescription",
        "Agents you run in Minicode read and edit your projects, including those on the Desktop.",
    ),
    (
        "NSDocumentsFolderUsageDescription",
        "Agents you run in Minicode read and edit your projects, including those in Documents.",
    ),
    (
        "NSDownloadsFolderUsageDescription",
        "Agents you run in Minicode read and edit your projects, including those in Downloads.",
    ),
    (
        "NSFileProviderDomainUsageDescription",
        "Agents you run in Minicode read and edit your projects, including those in iCloud Drive.",
    ),
    (
        "NSRemovableVolumesUsageDescription",
        "Agents you run in Minicode read and edit your projects, including those on removable \
         drives.",
    ),
    (
        "NSNetworkVolumesUsageDescription",
        "Agents you run in Minicode read and edit your projects, including those on network \
         drives.",
    ),
    (
        "NSAppleEventsUsageDescription",
        "Agents you run in Minicode control other apps when a task needs it.",
    ),
    (
        "NSCameraUsageDescription",
        "Tools that agents run in Minicode use the camera when a task needs it.",
    ),
    (
        "NSMicrophoneUsageDescription",
        "Tools that agents run in Minicode use the microphone when a task needs it.",
    ),
    (
        "NSContactsUsageDescription",
        "Tools that agents run in Minicode read your contacts when a task needs it.",
    ),
    (
        "NSCalendarsUsageDescription",
        "Tools that agents run in Minicode read your calendars when a task needs it.",
    ),
    (
        "NSRemindersUsageDescription",
        "Tools that agents run in Minicode read your reminders when a task needs it.",
    ),
    (
        "NSLocalNetworkUsageDescription",
        "Minicode connects to the machines you add on your local network.",
    ),
];

pub(crate) fn identity(signed: bool) -> (&'static str, &'static str) {
    if signed {
        (APP_IDENTIFIER, APP_NAME)
    } else {
        (AD_HOC_IDENTIFIER, AD_HOC_NAME)
    }
}

pub(crate) fn info_plist(version: &str, signed: bool) -> String {
    let (identifier, name) = identity(signed);
    let mut keys = vec![
        ("CFBundleDevelopmentRegion", "en".to_owned()),
        ("CFBundleDisplayName", name.to_owned()),
        ("CFBundleExecutable", HOST_FILE.to_owned()),
        ("CFBundleIdentifier", identifier.to_owned()),
        ("CFBundleInfoDictionaryVersion", "6.0".to_owned()),
        ("CFBundleName", name.to_owned()),
        ("CFBundlePackageType", "APPL".to_owned()),
        ("CFBundleShortVersionString", version.to_owned()),
        ("CFBundleVersion", "0".to_owned()),
    ];
    keys.extend(
        USAGE_DESCRIPTIONS
            .iter()
            .map(|(key, text)| (*key, (*text).to_owned())),
    );
    keys.sort();
    let mut plist = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n",
    );
    for (key, value) in keys {
        plist.push_str(&format!("\t<key>{key}</key>\n\t<string>{value}</string>\n"));
    }
    plist.push_str("\t<key>LSUIElement</key>\n\t<true/>\n</dict>\n</plist>\n");
    plist
}

pub(crate) fn codesign_command(identity: Option<&OsStr>, bundle: &Path) -> Command {
    let identity = signing(identity).unwrap_or(OsStr::new("-"));
    let mut command = Command::new("/usr/bin/codesign");
    command
        .args(["--force", "--sign"])
        .arg(identity)
        .arg(bundle);
    command
}

pub(crate) fn signing(identity: Option<&OsStr>) -> Option<&OsStr> {
    identity.filter(|identity| !identity.is_empty())
}

pub(crate) fn package(
    target: &str,
    binary: &Path,
    identity: Option<&OsStr>,
    scratch: &Path,
    target_dir: &Path,
) -> Result<()> {
    let bundle = scratch.join(APP_BUNDLE);
    let executable = bundle.join("Contents/MacOS").join(HOST_FILE);
    fs::create_dir_all(executable.parent().unwrap_or(&bundle))
        .with_context(|| format!("creating {}", bundle.display()))?;
    fs::copy(binary, &executable)
        .with_context(|| format!("copying {} into {}", binary.display(), bundle.display()))?;
    fs::write(
        bundle.join("Contents/Info.plist"),
        info_plist(
            env!("CARGO_PKG_VERSION")
                .split('-')
                .next()
                .unwrap_or_default(),
            signing(identity).is_some(),
        ),
    )
    .with_context(|| format!("writing {}'s Info.plist", bundle.display()))?;
    let mut codesign = codesign_command(identity, &bundle);
    let status = codesign
        .stdin(Stdio::null())
        .status()
        .with_context(|| format!("starting {codesign:?}"))?;
    if !status.success() {
        bail!("signing {target}'s {APP_BUNDLE} failed ({status}): {codesign:?}");
    }
    fs::create_dir_all(target_dir).with_context(|| format!("creating {}", target_dir.display()))?;
    for file in target_file_names(target) {
        let member = bundle_member(file).unwrap_or(file);
        let destination = target_dir.join(file);
        fs::copy(bundle.join(member), &destination)
            .with_context(|| format!("copying {member} to {}", destination.display()))?;
        fs::set_permissions(&destination, fs::Permissions::from_mode(file_mode(file)))
            .with_context(|| format!("setting the mode of {}", destination.display()))?;
    }
    Ok(())
}

pub(crate) fn check(target: &str, target_dir: &Path) -> Result<(String, String)> {
    let scratch = tempfile::tempdir().context("creating a folder to check the app bundle in")?;
    let bundle = scratch.path().join(APP_BUNDLE);
    for file in target_file_names(target) {
        let member = bundle.join(bundle_member(file).unwrap_or(file));
        fs::create_dir_all(member.parent().unwrap_or(&bundle))
            .with_context(|| format!("creating {}", bundle.display()))?;
        let source = target_dir.join(file);
        fs::hard_link(&source, &member)
            .or_else(|_| fs::copy(&source, &member).map(drop))
            .with_context(|| format!("putting {} in {}", source.display(), bundle.display()))?;
    }
    let verified = codesign(&["--verify", "--strict"], &bundle)?;
    if !verified.0 {
        bail!(
            "{}'s files don't make a validly signed {APP_BUNDLE}: {}",
            target_dir.display(),
            verified.1.trim()
        );
    }
    let (_, described) = codesign(&["-dv"], &bundle)?;
    let field = |name: &str| {
        described
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{name}=")))
            .map(str::to_owned)
    };
    let identifier = field("Identifier").unwrap_or_default();
    let team = field("TeamIdentifier").unwrap_or_else(|| "not set".to_owned());
    let (expected, _) = identity(team != "not set");
    if identifier != expected {
        bail!(
            "{}'s {APP_BUNDLE} is signed as {identifier:?} by team {team}, expected {expected}",
            target_dir.display()
        );
    }
    Ok((identifier, team))
}

fn codesign(args: &[&str], bundle: &Path) -> Result<(bool, String)> {
    let output = Command::new("/usr/bin/codesign")
        .args(args)
        .arg(bundle)
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("running codesign {}", args.join(" ")))?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_info_plist_is_the_desktop_apps_identity_with_explanations() {
        let ad_hoc = info_plist("1.2.3", false);
        for (key, value) in [
            ("CFBundleIdentifier", "com.minicode.host"),
            ("CFBundleName", "Minicode Host"),
            ("CFBundleDisplayName", "Minicode Host"),
        ] {
            assert!(
                ad_hoc.contains(&format!("<key>{key}</key>\n\t<string>{value}</string>")),
                "{key}: {ad_hoc}"
            );
        }
        assert_eq!(
            minicode_platform::payload::bundle_name(&ad_hoc),
            Some("Minicode Host")
        );
        let plist = info_plist("1.2.3", true);
        for (key, value) in [
            ("CFBundleIdentifier", "com.minicode.desktop"),
            ("CFBundleExecutable", "minicode-host"),
            ("CFBundleName", "Minicode"),
            ("CFBundleDisplayName", "Minicode"),
            ("CFBundlePackageType", "APPL"),
            ("CFBundleShortVersionString", "1.2.3"),
            ("CFBundleVersion", "0"),
        ] {
            assert!(
                plist.contains(&format!("<key>{key}</key>\n\t<string>{value}</string>")),
                "{key}: {plist}"
            );
        }
        assert!(plist.contains("<key>LSUIElement</key>\n\t<true/>"));
        for key in [
            "NSDocumentsFolderUsageDescription",
            "NSDownloadsFolderUsageDescription",
            "NSDesktopFolderUsageDescription",
            "NSFileProviderDomainUsageDescription",
            "NSAppleEventsUsageDescription",
        ] {
            assert!(plist.contains(&format!("<key>{key}</key>")), "{key}");
        }
        for key in ["CFBundleURLTypes", "CFBundleDocumentTypes", "NSServices"] {
            assert!(!plist.contains(key), "{key}");
        }
        for (_, text) in USAGE_DESCRIPTIONS {
            assert!(!text.contains(['<', '>', '&']), "{text}");
        }
    }

    #[test]
    fn codesign_signs_the_whole_bundle_with_the_identity_or_ad_hoc() {
        let bundle = Path::new("/scratch/Minicode.app");
        let identity = OsStr::new("Apple Development: Test Owner (TEAM123456)");
        let command = codesign_command(Some(identity), bundle);
        assert_eq!(command.get_program(), "/usr/bin/codesign");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "--force",
                "--sign",
                "Apple Development: Test Owner (TEAM123456)",
                "/scratch/Minicode.app",
            ]
            .map(OsStr::new)
        );
        for identity in [None, Some(OsStr::new(""))] {
            assert_eq!(
                codesign_command(identity, bundle)
                    .get_args()
                    .collect::<Vec<_>>(),
                ["--force", "--sign", "-", "/scratch/Minicode.app"].map(OsStr::new)
            );
        }
    }

    #[test]
    fn packaged_files_put_back_as_a_bundle_verify() {
        if std::env::consts::OS != "macos" {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let scratch = root.path().join("scratch");
        fs::create_dir(&scratch).unwrap();
        let folder = root.path().join("darwin-arm64");
        let binary = std::env::current_exe().unwrap();
        package("darwin-arm64", &binary, None, &scratch, &folder).unwrap();
        for (file, mode) in [
            ("minicode-host", 0o700),
            ("Info.plist", 0o600),
            ("CodeResources", 0o600),
        ] {
            let metadata = fs::metadata(folder.join(file)).unwrap();
            assert_eq!(metadata.permissions().mode() & 0o777, mode, "{file}");
        }
        assert_eq!(
            check("darwin-arm64", &folder).unwrap(),
            ("com.minicode.host".to_owned(), "not set".to_owned())
        );
        let mut plist = fs::read_to_string(folder.join("Info.plist")).unwrap();
        plist = plist.replace("<string>0</string>", "<string>1</string>");
        fs::write(folder.join("Info.plist"), plist).unwrap();
        let error = check("darwin-arm64", &folder).unwrap_err();
        assert!(
            error.to_string().contains("validly signed Minicode.app"),
            "{error}"
        );

        let bundle = root.path().join("claims/Minicode.app");
        fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
        fs::copy(&binary, bundle.join("Contents/MacOS/minicode-host")).unwrap();
        fs::write(
            bundle.join("Contents/Info.plist"),
            info_plist("1.2.3", true),
        )
        .unwrap();
        assert!(codesign_command(None, &bundle).status().unwrap().success());
        let claims = root.path().join("claims/darwin-arm64");
        fs::create_dir(&claims).unwrap();
        for file in target_file_names("darwin-arm64") {
            fs::copy(bundle.join(bundle_member(file).unwrap()), claims.join(file)).unwrap();
        }
        let error = check("darwin-arm64", &claims).unwrap_err();
        assert!(
            error.to_string().contains("expected com.minicode.host"),
            "{error}"
        );
    }
}
