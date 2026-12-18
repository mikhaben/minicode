mod build;
mod publish;
#[cfg(test)]
mod tests;
mod verify;

use build::{build, probe, probe_env};
use publish::{build_stamp, publish};
use verify::{check, describe, inspect, layout_files, native_version, read_regular, verify};

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, TryLockError};
use std::io::{self, BufReader, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use cargo_metadata::Message;
use minicode_kernel::{EnvMap, GuardConfig};
use minicode_platform::payload::{
    self as layout, Arch, Checked, FileEntry, HOST_FILE, MANIFEST, MANIFEST_VERSION, Manifest, Os,
    Stamp, TARGETS, Target, VERSION, VersionFile, file_mode, native_target, target_file_names,
};
use minicode_platform::process::{GUARD_VARIABLES, ProbeOutput, run_probe};
use object::read::elf::ElfFile64;
use object::{Architecture, Endianness, FileKind, Object};
use rustix::fs::{Mode, OFlags};
use sha2::{Digest, Sha256};

use crate::bundle::{self, CODESIGN_IDENTITY_VARIABLE};
use crate::cargo;

const USAGE: &str = "usage: cargo xtask payload \
                     [--target darwin-arm64|linux-x64|linux-arm64]... \
                     [--all-available] [--out <dir>] [--check] [--assets <new-output-folder>]";

const OUT: &str = "target/host-payload";

const LICENSE_ASSET: &str = "LICENSE";
const CRATE_NOTICES_ASSET: &str = "crates.NOTICE";

const PROTOCOL: u32 = minicode_protocol::PROTOCOL_GENERATION;

const GLIBC_FLOOR: [u32; 2] = [2, 28];

const ZIG_VERSION: &str = "0.16.0";
const ZIG_PATH: &str = "target/tools/zig-0.16.0/zig";
const ZIGBUILD_VERSION: &str = "0.23.4";
const ZIGBUILD_PATH: &str = "target/tools/bin/cargo-zigbuild";

const NO_PYTHON: &str = "/dev/null";

const PROBE_TIMEOUT: Duration = Duration::from_secs(15);

pub(crate) const GUARD_COMMAND: &str = "guard";

struct Args {
    check: bool,
    assets: Option<PathBuf>,
    all_available: bool,
    targets: Vec<Target>,
    out: Option<PathBuf>,
}

fn usage(problem: impl std::fmt::Display) -> anyhow::Error {
    anyhow!("{problem}\n{USAGE}")
}

fn parse_args(args: &[String]) -> Result<Args> {
    let mut parsed = Args {
        check: false,
        assets: None,
        all_available: false,
        targets: Vec::new(),
        out: None,
    };
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--check" => parsed.check = true,
            "--assets" => {
                let dir = args
                    .next()
                    .ok_or_else(|| usage("--assets needs a folder"))?;
                if dir.is_empty() {
                    return Err(usage("--assets needs a folder"));
                }
                if parsed.assets.replace(PathBuf::from(dir)).is_some() {
                    return Err(usage("--assets is given twice"));
                }
            }
            "--all-available" => parsed.all_available = true,
            "--target" => {
                let name = args
                    .next()
                    .ok_or_else(|| usage("--target needs a target name"))?;
                let target = TARGETS
                    .into_iter()
                    .find(|target| target.name == name)
                    .ok_or_else(|| usage(format!("unknown target {name}")))?;
                if !parsed.targets.contains(&target) {
                    parsed.targets.push(target);
                }
            }
            "--out" => {
                let dir = args.next().ok_or_else(|| usage("--out needs a folder"))?;
                if dir.is_empty() {
                    return Err(usage("--out needs a folder"));
                }
                if parsed.out.replace(PathBuf::from(dir)).is_some() {
                    return Err(usage("--out is given twice"));
                }
            }
            other => return Err(usage(format!("unknown argument {other}"))),
        }
    }
    if parsed.assets.is_some()
        && (parsed.check || parsed.all_available || !parsed.targets.is_empty())
    {
        return Err(usage("--assets only accepts --out as its payload source"));
    }
    Ok(parsed)
}

struct Selection {
    required: Vec<Target>,
    optional: Vec<Target>,
}

fn select(args: &Args) -> Result<Selection> {
    let mut required = args.targets.clone();
    if args.targets.is_empty() || args.all_available {
        let native = native_target().ok_or_else(|| {
            anyhow!(
                "no payload target for {}-{}; name one with --target",
                std::env::consts::OS,
                std::env::consts::ARCH
            )
        })?;
        if !required.contains(&native) {
            required.push(native);
        }
    }
    let required: Vec<Target> = TARGETS
        .into_iter()
        .filter(|target| required.contains(target))
        .collect();
    let optional = if args.all_available {
        TARGETS
            .into_iter()
            .filter(|target| !required.contains(target))
            .collect()
    } else {
        Vec::new()
    };
    Ok(Selection { required, optional })
}

pub(crate) fn payload(args: &[String], root: &Path) -> Result<bool> {
    let args = parse_args(args)?;
    let out = match &args.out {
        Some(dir) => std::env::current_dir()
            .context("reading the current folder")?
            .join(dir),
        None => root.join(OUT),
    };
    if let Some(assets) = &args.assets {
        let license = root
            .parent()
            .ok_or_else(|| anyhow!("{} has no repository folder above it", root.display()))?
            .join(LICENSE_ASSET);
        let notices = [
            (LICENSE_ASSET, license),
            (CRATE_NOTICES_ASSET, root.join(CRATE_NOTICES_ASSET)),
        ];
        split_assets(&out, assets, &notices)?;
        return Ok(true);
    }
    let (Some(_), Some(parent)) = (out.file_name(), out.parent()) else {
        return Err(usage(format!(
            "--out {} names no folder to write",
            out.display()
        )));
    };
    let selection = select(&args)?;
    if args.check {
        return check(&out, &selection);
    }
    if args.out.is_some() {
        if !parent.is_dir() {
            bail!(
                "{} isn't a folder, so --out {} can't be written",
                parent.display(),
                out.display()
            );
        }
    } else {
        fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    }
    build(root, &out, &selection)
}

fn split_assets(root: &Path, output: &Path, notices: &[(&str, PathBuf)]) -> Result<()> {
    if fs::symlink_metadata(output).is_ok() {
        bail!("output already exists: {}", output.display());
    }
    let payload = layout::read_payload(root)?
        .ok_or_else(|| anyhow!("{} has no payload metadata", root.display()))?;
    let mut assets = BTreeMap::from([
        (MANIFEST.to_owned(), payload.manifest_bytes.clone()),
        (VERSION.to_owned(), payload.version_bytes.clone()),
    ]);
    for target in TARGETS.map(|target| target.name) {
        for file in target_file_names(target) {
            let name = format!("{target}/{file}");
            let path = root.join(&name);
            let Some(opened) = minicode_platform::fs::open_regular(&path)? else {
                continue;
            };
            let entry = payload
                .manifest
                .files
                .get(&name)
                .ok_or_else(|| anyhow!("manifest does not list {name}"))?;
            let mut bytes = Vec::new();
            let mut checked = Checked::new(opened);
            checked.read_to_end(&mut bytes)?;
            let (_, sha256, size) = checked.finish();
            layout::verify_file(&path, entry, &(sha256, size))?;
            assets.insert(format!("{file}-{target}"), bytes);
        }
    }
    if assets.len() == 2 {
        bail!("no release platform binaries in {}", root.display());
    }
    for (asset, source) in notices {
        let bytes = fs::read(source).with_context(|| {
            format!(
                "reading {}, the {asset} notice the daemon's release assets carry",
                source.display()
            )
        })?;
        assets.insert((*asset).to_owned(), bytes);
    }
    let parent = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let stage = tempfile::Builder::new()
        .prefix(".release-assets-")
        .tempdir_in(parent)?;
    let folder = stage.path().join("assets");
    fs::create_dir(&folder)?;
    let mut sums = String::new();
    for (name, bytes) in &assets {
        fs::write(folder.join(name), bytes)?;
        use std::fmt::Write;
        writeln!(&mut sums, "{}  {name}", hex::encode(Sha256::digest(bytes)))?;
    }
    fs::write(folder.join("SHA256SUMS"), sums)?;
    minicode_platform::user_files::rename_no_replace(&folder, output)?;
    let mut names = assets
        .keys()
        .map(String::as_str)
        .chain(["SHA256SUMS"])
        .collect::<Vec<_>>();
    names.sort_unstable();
    println!("release assets: {}", names.join(", "));
    Ok(())
}
