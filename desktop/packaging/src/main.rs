mod descriptor;
mod linux;
mod notices;

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use descriptor::{App, Descriptor, Identity, Platform};
use linux::Libraries;
use tauri_bundler::bundle::{
    AppCategory, AppImageSettings, BundleBinary, BundleSettings, DebianSettings, Entitlements,
    MacOsSettings, PackageSettings, PackageType, PlistKind, RpmSettings, SettingsBuilder,
};

const USAGE: &str = "usage: minicode-package --app minicode|minibot --identity preview|release --target darwin-arm64|linux-x64|linux-arm64 --payload <dir> --out <dir> [--backend-rev <rev>]";
const CODESIGN_IDENTITY: &str = "MINICODE_CODESIGN_IDENTITY";
const AD_HOC: &str = "-";
const PRODUCT_ENV: &str = "MINICODE_PRODUCT";
pub const NOTARIZATION_ENV: [&str; 8] = [
    "APPLE_ID",
    "APPLE_PASSWORD",
    "APPLE_TEAM_ID",
    "APPLE_API_KEY",
    "APPLE_API_ISSUER",
    "APPLE_API_KEY_PATH",
    "APPLE_CERTIFICATE",
    "APPLE_CERTIFICATE_PASSWORD",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    DarwinArm64,
    LinuxX64,
    LinuxArm64,
}

impl Target {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "darwin-arm64" => Ok(Target::DarwinArm64),
            "linux-x64" => Ok(Target::LinuxX64),
            "linux-arm64" => Ok(Target::LinuxArm64),
            other => Err(format!(
                "--target is darwin-arm64, linux-x64 or linux-arm64, not {other}"
            )),
        }
    }

    fn platform(self) -> Platform {
        match self {
            Target::DarwinArm64 => Platform::MacOs,
            Target::LinuxX64 | Target::LinuxArm64 => Platform::Linux,
        }
    }

    fn triple(self) -> &'static str {
        match self {
            Target::DarwinArm64 => "aarch64-apple-darwin",
            Target::LinuxX64 => "x86_64-unknown-linux-gnu",
            Target::LinuxArm64 => "aarch64-unknown-linux-gnu",
        }
    }

    fn payload_name(self) -> &'static str {
        match self {
            Target::DarwinArm64 => "darwin-arm64",
            Target::LinuxX64 => "linux-x64",
            Target::LinuxArm64 => "linux-arm64",
        }
    }
}

#[derive(Debug)]
struct Args {
    app: App,
    identity: Identity,
    target: Target,
    payload: PathBuf,
    out: PathBuf,
    backend_rev: Option<String>,
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut values: HashMap<String, String> = HashMap::new();
    while let Some(flag) = args.next() {
        let known = [
            "--app",
            "--identity",
            "--target",
            "--payload",
            "--out",
            "--backend-rev",
        ];
        if !known.contains(&flag.as_str()) {
            return Err(format!("unknown argument {flag}\n{USAGE}"));
        }
        let value = args
            .next()
            .ok_or_else(|| format!("{flag} needs a value\n{USAGE}"))?;
        values.insert(flag, value);
    }
    let mut take = |flag: &str| {
        values
            .remove(flag)
            .ok_or_else(|| format!("{flag} is required\n{USAGE}"))
    };
    Ok(Args {
        app: App::parse(&take("--app")?)?,
        identity: Identity::parse(&take("--identity")?)?,
        target: Target::parse(&take("--target")?)?,
        payload: PathBuf::from(take("--payload")?),
        out: PathBuf::from(take("--out")?),
        backend_rev: take("--backend-rev").ok(),
    })
}

fn refuse_notarization(set: impl Fn(&str) -> bool) -> Result<(), String> {
    let found: Vec<&str> = NOTARIZATION_ENV
        .iter()
        .copied()
        .filter(|name| set(name))
        .collect();
    if found.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{} is set, which would make the bundler notarize or import a certificate. minicode-package does not notarize (--notarize is not implemented); unset it and run again.",
        found.join(", ")
    ))
}

fn absolute(path: &Path) -> Result<PathBuf, String> {
    path.canonicalize()
        .map_err(|error| format!("{}: {error}", path.display()))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct PayloadVersion {
    build_id: String,
    stamp: Option<PayloadStamp>,
}

#[derive(serde::Deserialize)]
struct PayloadStamp {
    commit: String,
    dirty: bool,
}

fn check_payload(
    payload: &Path,
    target: Target,
    backend_rev: Option<&str>,
) -> Result<String, String> {
    let host = payload.join(target.payload_name()).join("minicode-host");
    if !payload.join("manifest.json").is_file() || !host.is_file() {
        return Err(format!(
            "{} is not a {} host payload: it needs manifest.json and {}",
            payload.display(),
            target.payload_name(),
            host.display()
        ));
    }
    let path = payload.join("version.json");
    let text =
        std::fs::read_to_string(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let version: PayloadVersion =
        serde_json::from_str(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    if let Some(rev) = backend_rev {
        match &version.stamp {
            Some(stamp) if !stamp.dirty && !rev.is_empty() && stamp.commit.starts_with(rev) => {}
            Some(stamp) => {
                return Err(format!(
                    "{} was built from backend {}{}, not --backend-rev {rev}",
                    payload.display(),
                    stamp.commit,
                    if stamp.dirty {
                        " with uncommitted changes"
                    } else {
                        ""
                    }
                ));
            }
            None => {
                return Err(format!(
                    "{} carries no backend stamp, so it cannot be checked against --backend-rev {rev}",
                    payload.display()
                ));
            }
        }
    }
    Ok(version.build_id)
}

fn stage(descriptor: &Descriptor, out: &Path, binary: &Path) -> Result<PathBuf, String> {
    let out = absolute(out)?;
    let staged = out.join(&descriptor.executable);
    std::fs::copy(binary, &staged).map_err(|error| {
        format!(
            "copying {} to {}: {error}",
            binary.display(),
            staged.display()
        )
    })?;
    Ok(out)
}

fn resources(
    repo: &Path,
    descriptor: &Descriptor,
    payload: &Path,
) -> Result<HashMap<String, String>, String> {
    let mut resources: HashMap<String, String> = descriptor
        .resources
        .iter()
        .map(|(source, target)| (source.display().to_string(), target.clone()))
        .collect();
    resources.extend(notices::notice_resources(repo)?);
    resources.insert(
        format!("{}/", absolute(payload)?.display()),
        format!("{}/", descriptor.payload_target),
    );
    Ok(resources)
}

fn package_settings(descriptor: &Descriptor) -> PackageSettings {
    PackageSettings {
        product_name: descriptor.bundle_name.clone(),
        version: descriptor.version.clone(),
        description: descriptor.product_name.clone(),
        homepage: None,
        authors: None,
        default_run: None,
    }
}

fn bundle(settings: SettingsBuilder, descriptor: &Descriptor) -> Result<Vec<PathBuf>, String> {
    let settings = settings
        .binaries(vec![BundleBinary::new(descriptor.executable.clone(), true)])
        .binary_patching(false)
        .build()
        .map_err(|error| format!("bundler settings: {error}"))?;
    let bundles = tauri_bundler::bundle_project(&settings)
        .map_err(|error| format!("bundling {}: {error:#}", descriptor.product_name))?;
    Ok(bundles
        .into_iter()
        .flat_map(|bundle| bundle.bundle_paths)
        .collect())
}

const LINUX_PACKAGES: [PackageType; 3] =
    [PackageType::Deb, PackageType::Rpm, PackageType::AppImage];

fn package_linux(
    repo: &Path,
    descriptor: &Descriptor,
    payload: &Path,
    out: &Path,
    binary: &Path,
    target: Target,
    packages: &[PackageType],
) -> Result<Vec<PathBuf>, String> {
    let built = std::fs::read(binary).map_err(|error| format!("{}: {error}", binary.display()))?;
    let libraries = Libraries::read()?;
    libraries.check(&descriptor.executable, &built)?;
    let out = stage(descriptor, out, binary)?;
    let category = descriptor
        .category
        .as_deref()
        .map(|category| {
            category
                .parse::<AppCategory>()
                .map_err(|_| format!("the descriptor's category {category} is not a known one"))
        })
        .transpose()?;
    let settings = SettingsBuilder::new()
        .project_out_directory(&out)
        .package_types(packages.to_vec())
        .package_settings(package_settings(descriptor))
        .bundle_settings(BundleSettings {
            identifier: Some(descriptor.bundle_id.clone()),
            icon: Some(
                descriptor
                    .icons
                    .iter()
                    .map(|icon| icon.display().to_string())
                    .collect(),
            ),
            resources_map: Some(resources(repo, descriptor, payload)?),
            category,
            deb: DebianSettings {
                depends: Some(libraries.deb_depends()),
                ..DebianSettings::default()
            },
            rpm: RpmSettings {
                depends: Some(libraries.rpm_requires()),
                ..RpmSettings::default()
            },
            appimage: AppImageSettings::default(),
            ..BundleSettings::default()
        })
        .target(target.triple().to_owned());
    bundle(settings, descriptor)
}

fn package_macos(
    repo: &Path,
    descriptor: &Descriptor,
    payload: &Path,
    out: &Path,
    binary: &Path,
    signing: Option<String>,
) -> Result<Vec<PathBuf>, String> {
    let out = stage(descriptor, out, binary)?;
    let resources = resources(repo, descriptor, payload)?;
    let unsigned = signing.is_none();
    let settings = SettingsBuilder::new()
        .project_out_directory(&out)
        .package_types(vec![PackageType::MacOsBundle])
        .package_settings(package_settings(descriptor))
        .bundle_settings(BundleSettings {
            identifier: Some(descriptor.bundle_id.clone()),
            icon: Some(
                descriptor
                    .icons
                    .iter()
                    .map(|icon| icon.display().to_string())
                    .collect(),
            ),
            resources_map: Some(resources),
            macos: MacOsSettings {
                signing_identity: signing,
                hardened_runtime: true,
                entitlements: descriptor.entitlements.clone().map(Entitlements::Path),
                info_plist: Some(PlistKind::Plist(plist::Value::Dictionary(
                    descriptor.info_plist.clone(),
                ))),
                ..MacOsSettings::default()
            },
            ..BundleSettings::default()
        })
        .target(Target::DarwinArm64.triple().to_owned())
        .no_sign(unsigned);
    bundle(settings, descriptor)
}

fn build_binary(
    cargo: &OsStr,
    repo: &Path,
    app: App,
    descriptor: &Descriptor,
) -> Result<PathBuf, String> {
    let native = repo.join("desktop");
    let bin = app.native_binary()?;
    let status = Command::new(cargo)
        .current_dir(&native)
        .args(["build", "--release", "--locked", "--bin", &bin])
        .env(PRODUCT_ENV, &descriptor.product_name)
        .status()
        .map_err(|error| format!("cargo build --release: {error}"))?;
    if !status.success() {
        return Err(format!(
            "cargo build --release --bin {bin} with {PRODUCT_ENV}={} ended with {status}",
            descriptor.product_name
        ));
    }
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| native.join("target"));
    Ok(target.join("release").join(bin))
}

fn run() -> Result<Vec<PathBuf>, String> {
    let args = parse(std::env::args().skip(1))?;
    refuse_notarization(|name| std::env::var_os(name).is_some())?;
    let repo = absolute(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))?;
    if args.app == App::Minibot && args.target.platform() == Platform::Linux {
        return Err(format!(
            "Mini ships on macOS only, as today's release matrix does; {} is Minicode's",
            args.target.payload_name()
        ));
    }
    let descriptor = Descriptor::read(&repo, args.app, args.identity, args.target.platform())?;
    let build = check_payload(&args.payload, args.target, args.backend_rev.as_deref())?;
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let binary = build_binary(&cargo, &repo, args.app, &descriptor)?;
    std::fs::create_dir_all(&args.out)
        .map_err(|error| format!("{}: {error}", args.out.display()))?;
    eprintln!(
        "minicode-package: {} ({}, {}) with payload build {build}",
        descriptor.product_name, descriptor.bundle_id, descriptor.executable
    );
    match args.target {
        Target::DarwinArm64 => {
            let signing = std::env::var(CODESIGN_IDENTITY)
                .ok()
                .filter(|identity| !identity.is_empty())
                .unwrap_or_else(|| AD_HOC.to_owned());
            if signing == AD_HOC && std::env::var_os("MINICODE_AD_HOC_WARNING_SHOWN").is_none() {
                eprintln!(
                    "Signed ad hoc: macOS will ask for this app's permissions again after each rebuild."
                );
            }
            package_macos(
                &repo,
                &descriptor,
                &args.payload,
                &args.out,
                &binary,
                Some(signing),
            )
        }
        Target::LinuxX64 | Target::LinuxArm64 => package_linux(
            &repo,
            &descriptor,
            &args.payload,
            &args.out,
            &binary,
            args.target,
            &LINUX_PACKAGES,
        ),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(paths) => {
            for path in paths {
                eprintln!("minicode-package: built {}", path.display());
            }
            ExitCode::SUCCESS
        }
        Err(problem) => {
            eprintln!("minicode-package: {problem}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests;
