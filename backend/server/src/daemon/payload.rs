use std::fs::{self, DirBuilder, File};
use std::io::{self, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub(crate) use minicode_platform::payload::HOST_FILE;
use minicode_platform::payload::{
    APP_BUNDLE, BINARY_MODE, MANIFEST, VERSION, VersionFile, bundle_executable, bundle_member,
    hash_copy, payload_error, read_metadata, target_file_names, verify_file,
};
pub use minicode_platform::payload::{Payload, PayloadError, read_payload, verify_target};

use super::endpoint::DataDir;
use minicode_kernel::build_order::BuildOrder;
use minicode_platform::fs::{
    check_private, create_private_executable, create_private_file, ensure_private_dir,
    open_regular, write_atomic, write_atomic_executable,
};
use minicode_platform::user_files::{exchange, rename_no_replace};
use minicode_protocol::{BuildStamp, PROTOCOL_GENERATION};

pub(crate) const DEV_BUILD: &str = "dev";

const INSTALLING: &str = ".install-";

pub(crate) fn native_target() -> Option<&'static str> {
    minicode_platform::payload::native_target().map(|target| target.name)
}

#[derive(Debug, Clone)]
pub(crate) enum Identity {
    Dev,
    Release(Payload),
}

impl Identity {
    pub(crate) fn build_id(&self) -> &str {
        match self {
            Identity::Dev => DEV_BUILD,
            Identity::Release(payload) => payload.build_id(),
        }
    }
}

pub(crate) fn identity() -> Result<&'static Identity, PayloadError> {
    static IDENTITY: OnceLock<Result<Identity, PayloadError>> = OnceLock::new();
    IDENTITY
        .get_or_init(load_identity)
        .as_ref()
        .map_err(Clone::clone)
}

pub(crate) fn build_version() -> (Option<String>, Option<BuildStamp>) {
    let Ok(Identity::Release(payload)) = identity() else {
        return (None, None);
    };
    (
        Some(payload.version.version.clone()),
        payload.version.stamp.as_ref().map(|stamp| BuildStamp {
            committed_at: stamp.committed_at,
            commit: stamp.commit.clone(),
            dirty: stamp.dirty,
        }),
    )
}

pub(crate) fn build_order() -> BuildOrder {
    let (version, stamp) = build_version();
    BuildOrder {
        version,
        committed_at: stamp.map(|stamp| stamp.committed_at),
    }
}

pub(crate) fn build_label() -> &'static str {
    match identity() {
        Ok(identity) => identity.build_id(),
        Err(_) => "invalid-payload",
    }
}

fn load_identity() -> Result<Identity, PayloadError> {
    let exe = std::env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|error| payload_error(format!("cannot find this executable: {error}")))?;
    let Some(folder) = target_folder(&exe) else {
        return Ok(Identity::Dev);
    };
    let Some(root) = folder.parent() else {
        return Ok(Identity::Dev);
    };
    let Some(payload) = read_payload(root)? else {
        return Ok(Identity::Dev);
    };
    let target = folder
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    if Some(target) != native_target() {
        return Err(payload_error(format!(
            "{} lies in folder {target} of payload {}, which isn't this system's target {}",
            exe.display(),
            root.display(),
            native_target().unwrap_or("(none)")
        )));
    }
    payload.target_files(target)?;
    check_release(&payload)?;
    Ok(Identity::Release(payload))
}

fn target_folder(exe: &Path) -> Option<&Path> {
    let folder = exe.parent()?;
    let bundle = folder
        .parent()
        .and_then(Path::parent)
        .filter(|bundle| bundle.file_name().is_some_and(|name| name == APP_BUNDLE))
        .and_then(|bundle| bundle.parent());
    match bundle {
        Some(target) if bundle_executable(target) == exe => Some(target),
        _ => Some(folder),
    }
}

pub(crate) fn service_program(data: &DataDir, target: &str, bundled: bool) -> PathBuf {
    if bundled {
        bundle_executable(&data.current().join(target))
    } else {
        data.launcher()
    }
}

fn check_release(payload: &Payload) -> Result<(), PayloadError> {
    payload.check_release(env!("CARGO_PKG_VERSION"), PROTOCOL_GENERATION)
}

#[derive(Debug, Clone)]
pub struct Installed {
    pub path: PathBuf,
    pub reused: bool,
    pub previous: Option<PathBuf>,
    pub absent: Vec<String>,
}

pub(crate) struct Active {
    pub build: VersionFile,
    pub runtime: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Damage(pub String);

pub(crate) fn installed_build(data: &DataDir) -> Option<VersionFile> {
    read_payload(&data.current())
        .ok()
        .flatten()
        .map(|payload| payload.version)
}

pub(crate) fn active(data: &DataDir) -> Result<Option<Active>, Damage> {
    let current = data.current();
    match fs::symlink_metadata(&current) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(Damage(format!(
                "cannot inspect {}: {error}",
                current.display()
            )));
        }
    }
    let build = match read_payload(&current) {
        Ok(Some(payload)) => payload.version,
        Ok(None) => {
            return Err(Damage(format!(
                "{} holds no build: its {MANIFEST} and {VERSION} are missing",
                current.display()
            )));
        }
        Err(error) => return Err(Damage(error.message)),
    };
    let target = native_target().ok_or_else(|| {
        Damage(format!(
            "no payload target for {}-{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ))
    })?;
    let runtime = runtime_of_build(data, &build.build_id, target)?;
    Ok(Some(Active { build, runtime }))
}

fn runtime_of_build(data: &DataDir, build_id: &str, target: &str) -> Result<PathBuf, Damage> {
    let root = data.runtime();
    let prefix = format!("{build_id}-{target}-");
    let entries = fs::read_dir(&root)
        .map_err(|error| Damage(format!("cannot list {}: {error}", root.display())))?;
    let mut matching: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(&prefix))
        .map(|entry| entry.path())
        .filter(|path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()))
        .filter(|path| {
            matches!(read_payload(path), Ok(Some(payload)) if payload.build_id() == build_id)
        })
        .collect();
    matching.sort();
    let good = good_folder(data).filter(|good| matching.contains(good));
    good.or_else(|| matching.into_iter().next()).ok_or_else(|| {
        Damage(format!(
            "{} holds build {build_id}, but no folder in {} holds that build; reinstall to \
             repair it",
            data.current().display(),
            root.display()
        ))
    })
}

const REPLACED_RECORDS: [&str; 3] = [
    "runtime-path",
    "desktop-failed-update.json",
    "desktop-lifecycle.lock",
];

pub(crate) fn remove_replaced_records(data: &DataDir) -> Vec<String> {
    REPLACED_RECORDS
        .iter()
        .map(|name| data.root().join(name))
        .filter_map(|path| match fs::remove_file(&path) {
            Ok(()) => None,
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => Some(format!(
                "kept {}: cannot remove it: {error}",
                path.display()
            )),
        })
        .collect()
}

pub(crate) fn last_good(data: &DataDir) -> Option<PathBuf> {
    let runtime = good_folder(data)?;
    let payload = read_payload(&runtime).ok()??;
    native_target()
        .is_some_and(|target| verify_target(&payload, target).is_ok())
        .then_some(runtime)
}

pub(crate) fn last_good_build(data: &DataDir) -> Option<String> {
    let payload = read_payload(&good_folder(data)?).ok()??;
    Some(payload.version.build_id)
}

fn good_folder(data: &DataDir) -> Option<PathBuf> {
    recorded_runtime(&data.runtime_good())
        .ok()?
        .filter(|runtime| runtime.parent() == Some(data.runtime().as_path()))
}

pub(crate) fn record_serving_as_good(data: &DataDir, build_id: &str) -> Option<String> {
    let active = active(data).ok().flatten()?;
    if active.build.build_id != build_id {
        return None;
    }
    record_good(data, &active.runtime)
}

pub(crate) fn record_good(data: &DataDir, runtime: &Path) -> Option<String> {
    write_pointer(&data.runtime_good(), runtime)
        .err()
        .map(|error| {
            format!(
                "cannot record {} as the last good runtime: {}",
                runtime.display(),
                error.message
            )
        })
}

pub(crate) fn record_own_serving(data: &DataDir) -> Option<String> {
    let Ok(Identity::Release(own)) = identity() else {
        return None;
    };
    let installed = fs::canonicalize(data.current()).ok()?;
    if own.root != installed {
        return None;
    }
    record_serving_as_good(data, own.build_id())
}

fn recorded_runtime(path: &Path) -> Result<Option<PathBuf>, PayloadError> {
    let Some(bytes) = read_metadata(path)? else {
        return Ok(None);
    };
    let text = String::from_utf8(bytes)
        .map_err(|_| payload_error(format!("{} isn't UTF-8", path.display())))?;
    let runtime = PathBuf::from(text.trim_end_matches('\n'));
    if !runtime.is_absolute() {
        return Err(payload_error(format!(
            "{} names {}, which isn't an absolute path",
            path.display(),
            runtime.display()
        )));
    }
    Ok(Some(runtime))
}

pub fn install_runtime(
    payload: &Payload,
    data: &DataDir,
    target: &str,
) -> Result<Installed, PayloadError> {
    let runtime_root = data.runtime();
    private_folder(&runtime_root)?;
    if let Ok(Some(active)) = active(data)
        && active.build.build_id == payload.build_id()
        && let Ok(Some(installed)) = read_payload(&active.runtime)
        && verify_target(&installed, target).is_ok()
    {
        let current = active.runtime;
        return Ok(Installed {
            previous: good_folder(data).filter(|good| *good != current),
            path: current,
            reused: true,
            absent: Vec::new(),
        });
    }
    let previous = good_folder(data);
    let id = uuid::Uuid::new_v4();
    let temp = runtime_root.join(format!("{INSTALLING}{id}"));
    DirBuilder::new()
        .mode(0o700)
        .create(&temp)
        .map_err(|error| payload_error(format!("cannot create {}: {error}", temp.display())))?;
    let copied = copy_payload(payload, &temp, target);
    let absent = match copied {
        Ok(absent) => absent,
        Err(error) => {
            let _ = fs::remove_dir_all(&temp);
            return Err(error);
        }
    };
    let destination = runtime_root.join(format!("{}-{target}-{id}", payload.build_id()));
    if let Err(error) =
        rename_no_replace(&temp, &destination).and_then(|()| sync_folder(&runtime_root))
    {
        let _ = fs::remove_dir_all(&temp);
        return Err(payload_error(format!(
            "cannot move {} to {}: {error}",
            temp.display(),
            destination.display()
        )));
    }
    Ok(Installed {
        path: destination,
        reused: false,
        previous,
        absent,
    })
}

fn copy_payload(payload: &Payload, into: &Path, target: &str) -> Result<Vec<String>, PayloadError> {
    write_new(&into.join(MANIFEST), &payload.manifest_bytes)?;
    write_new(&into.join(VERSION), &payload.version_bytes)?;
    let required: Vec<String> = payload
        .target_files(target)?
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    let mut absent = Vec::new();
    for (name, entry) in &payload.manifest.files {
        let source = payload.root.join(name);
        let file = open_regular(&source)
            .map_err(|error| payload_error(format!("cannot read {}: {error}", source.display())))?;
        let Some(file) = file else {
            if required.contains(name) {
                return Err(payload_error(format!("{} is missing", source.display())));
            }
            absent.push(name.clone());
            continue;
        };
        let destination = into.join(name);
        let folder = destination.parent().unwrap_or(into);
        ensure_private_dir(folder).map_err(|error| {
            payload_error(format!("cannot create {}: {error}", folder.display()))
        })?;
        let created = if entry.mode == BINARY_MODE {
            create_private_executable(&destination)
        } else {
            create_private_file(&destination)
        };
        let mut copy = created.map_err(|error| {
            payload_error(format!("cannot create {}: {error}", destination.display()))
        })?;
        let read = hash_copy(file, Some(&mut copy), &source)?;
        verify_file(&source, entry, &read)?;
        copy.sync_all().map_err(|error| {
            payload_error(format!("cannot sync {}: {error}", destination.display()))
        })?;
        sync_folder(folder)
            .map_err(|error| payload_error(format!("cannot sync {}: {error}", folder.display())))?;
    }
    sync_folder(into)
        .map_err(|error| payload_error(format!("cannot sync {}: {error}", into.display())))?;
    Ok(absent)
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), PayloadError> {
    let mut file = create_private_file(path)
        .map_err(|error| payload_error(format!("cannot create {}: {error}", path.display())))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| payload_error(format!("cannot write {}: {error}", path.display())))
}

fn sync_folder(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

fn private_folder(path: &Path) -> Result<(), PayloadError> {
    ensure_private_dir(path)
        .map_err(|error| payload_error(format!("cannot create {}: {error}", path.display())))?;
    check_private(path).map_err(|error| payload_error(error.to_string()))
}

fn launcher(target: &str, bundled: bool) -> String {
    let program = if bundled {
        format!("{target}/{APP_BUNDLE}/Contents/MacOS/{HOST_FILE}")
    } else {
        format!("{target}/{HOST_FILE}")
    };
    format!(
        "#!/bin/sh\n\
         set -eu\n\
         BASE=$(CDPATH= cd -- \"$(dirname -- \"$0\")/..\" && pwd)\n\
         exec \"$BASE/current/{program}\" \"$@\"\n"
    )
}

pub(crate) fn activate(data: &DataDir, runtime: &Path, target: &str) -> Result<bool, PayloadError> {
    let payload = read_payload(runtime)?
        .ok_or_else(|| payload_error(format!("{} holds no payload", runtime.display())))?;
    let bundled = payload.is_bundled(target);
    minicode_kernel::testing::pause("payload.activate.before_current");
    mirror_current(data, &payload, target)?;
    minicode_kernel::testing::pause("payload.activate.after_current");
    let bin = data.bin();
    private_folder(&bin)?;
    let launcher_path = data.launcher();
    let script = launcher(target, bundled);
    if fs::read(&launcher_path).ok().as_deref() != Some(script.as_bytes()) {
        write_atomic_executable(&launcher_path, script.as_bytes()).map_err(|error| {
            payload_error(format!("cannot write {}: {error}", launcher_path.display()))
        })?;
    }
    minicode_kernel::testing::pause("payload.activate.after_launcher");
    Ok(bundled)
}

fn mirror_current(data: &DataDir, payload: &Payload, target: &str) -> Result<(), PayloadError> {
    let current = data.current();
    let bundled = payload.is_bundled(target);
    if let Ok(Some(held)) = read_payload(&current)
        && held.build_id() == payload.build_id()
        && verify_target(&held, target).is_ok()
        && (!bundled || bundle_executable(&current.join(target)).is_file())
    {
        return Ok(());
    }
    let id = uuid::Uuid::new_v4();
    let temp = current.with_file_name(format!(".current-{id}"));
    DirBuilder::new()
        .mode(0o700)
        .create(&temp)
        .map_err(|error| payload_error(format!("cannot create {}: {error}", temp.display())))?;
    let copied = copy_payload(payload, &temp, target).and_then(|_| {
        if bundled {
            link_bundle(&temp.join(target))
        } else {
            Ok(())
        }
    });
    if let Err(error) = copied {
        let _ = fs::remove_dir_all(&temp);
        return Err(error);
    }
    let retired = current.with_file_name(format!(".current-old-{id}"));
    let had_current = fs::symlink_metadata(&current).is_ok();
    if had_current {
        match exchange(&temp, &current) {
            Ok(()) => {
                minicode_kernel::testing::pause("payload.activate.during_swap");
                let _ = fs::remove_dir_all(&temp);
                return sync_folder(data.root()).map_err(|error| {
                    payload_error(format!("cannot sync {}: {error}", data.root().display()))
                });
            }
            Err(error) if error.kind() == io::ErrorKind::Unsupported => {}
            Err(error) => {
                let _ = fs::remove_dir_all(&temp);
                return Err(payload_error(format!(
                    "cannot exchange {} and {}: {error}",
                    temp.display(),
                    current.display()
                )));
            }
        }
    }
    if had_current && let Err(error) = fs::rename(&current, &retired) {
        let _ = fs::remove_dir_all(&temp);
        return Err(payload_error(format!(
            "cannot move {} aside: {error}",
            current.display()
        )));
    }
    minicode_kernel::testing::pause("payload.activate.during_swap");
    if let Err(error) = rename_no_replace(&temp, &current) {
        if had_current {
            let _ = fs::rename(&retired, &current);
        }
        let _ = fs::remove_dir_all(&temp);
        return Err(payload_error(format!(
            "cannot move {} to {}: {error}",
            temp.display(),
            current.display()
        )));
    }
    if had_current {
        let _ = fs::remove_dir_all(&retired);
    }
    sync_folder(data.root())
        .map_err(|error| payload_error(format!("cannot sync {}: {error}", data.root().display())))
}

fn link_bundle(target_dir: &Path) -> Result<(), PayloadError> {
    let name = target_dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    for file in target_file_names(name) {
        let Some(member) = bundle_member(file) else {
            continue;
        };
        let link = target_dir.join(APP_BUNDLE).join(member);
        let folder = link.parent().unwrap_or(target_dir);
        ensure_private_dir(folder).map_err(|error| {
            payload_error(format!("cannot create {}: {error}", folder.display()))
        })?;
        fs::hard_link(target_dir.join(file), &link)
            .map_err(|error| payload_error(format!("cannot link {}: {error}", link.display())))?;
    }
    Ok(())
}

fn write_pointer(path: &Path, runtime: &Path) -> Result<(), PayloadError> {
    let runtime_text = runtime
        .to_str()
        .ok_or_else(|| payload_error(format!("{} isn't UTF-8", runtime.display())))?;
    let pointer = format!("{runtime_text}\n");
    if fs::read(path).ok().as_deref() != Some(pointer.as_bytes()) {
        write_atomic(path, pointer.as_bytes())
            .map_err(|error| payload_error(format!("cannot write {}: {error}", path.display())))?;
    }
    Ok(())
}

pub(crate) fn prune(data: &DataDir, keep: &[&Path]) -> Vec<String> {
    let root = data.runtime();
    let mut kept = Vec::new();
    let entries = match fs::read_dir(&root) {
        Ok(entries) => entries,
        Err(error) => {
            kept.push(format!("kept {}: cannot list it: {error}", root.display()));
            return kept;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                kept.push(format!(
                    "kept an entry of {}: cannot read it: {error}",
                    root.display()
                ));
                continue;
            }
        };
        let path = entry.path();
        if keep.contains(&path.as_path()) {
            continue;
        }
        if entry.file_name().to_string_lossy().starts_with(INSTALLING) {
            kept.push(format!(
                "kept {}: an install in progress, or one that was interrupted",
                path.display()
            ));
            continue;
        }
        let is_folder = fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir());
        let ours = is_folder
            && matches!(
                read_metadata(&path.join(VERSION)),
                Ok(Some(bytes)) if serde_json::from_slice::<VersionFile>(&bytes).is_ok()
            );
        if !ours {
            kept.push(format!(
                "kept {}: not written by minicode-host",
                path.display()
            ));
            continue;
        }
        if let Err(error) = fs::remove_dir_all(&path) {
            kept.push(format!(
                "kept {}: cannot remove it: {error}",
                path.display()
            ));
        }
    }
    kept
}
