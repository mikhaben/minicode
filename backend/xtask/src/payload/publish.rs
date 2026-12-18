use super::*;

struct OutputLock {
    _file: File,
}

impl OutputLock {
    fn acquire(parent: &Path, name: &str) -> Result<OutputLock> {
        let path = parent.join(format!("{name}.lock"));
        let fd = rustix::fs::open(
            path.as_path(),
            OFlags::CREATE | OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )
        .map_err(io::Error::from)
        .with_context(|| {
            format!(
                "opening the output lock {} (a link is refused)",
                path.display()
            )
        })?;
        let file = File::from(fd);
        let metadata = file
            .metadata()
            .with_context(|| format!("inspecting {}", path.display()))?;
        if !metadata.is_file() {
            bail!("the output lock {} isn't a regular file", path.display());
        }
        match file.try_lock() {
            Ok(()) => Ok(OutputLock { _file: file }),
            Err(TryLockError::WouldBlock) => bail!(
                "{} is held by another payload build writing the same folder; run this again once \
                 it finishes",
                path.display()
            ),
            Err(TryLockError::Error(error)) => {
                Err(error).with_context(|| format!("locking {}", path.display()))
            }
        }
    }
}

fn existing_payload(out: &Path) -> Result<bool> {
    match fs::symlink_metadata(out) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(error).with_context(|| format!("inspecting {}", out.display()));
        }
    }
    layout_files(out)?;
    for name in [MANIFEST, VERSION] {
        let path = out.join(name);
        if let Err(error) = fs::symlink_metadata(&path)
            && error.kind() == io::ErrorKind::NotFound
        {
            bail!(
                "{} isn't a payload (it has no {name}); move it away or choose another --out",
                out.display()
            );
        }
    }
    let manifest = read_regular(&out.join(MANIFEST))?;
    let version = read_regular(&out.join(VERSION))?;
    let parsed = serde_json::from_slice::<Manifest>(&manifest).is_ok()
        && serde_json::from_slice::<VersionFile>(&version).is_ok();
    if !parsed {
        bail!(
            "{} isn't a payload this tool wrote (its metadata doesn't parse); move it away or \
             choose another --out",
            out.display()
        );
    }
    Ok(true)
}

pub(super) fn build_stamp(root: &Path) -> Result<Option<Stamp>> {
    let git = |args: &[&str]| -> std::result::Result<String, String> {
        let output = Command::new("git")
            .arg("-C")
            .arg(root)
            .args(args)
            .output()
            .map_err(|error| format!("cannot run git: {error}"))?;
        if !output.status.success() {
            return Err(format!(
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        String::from_utf8(output.stdout).map_err(|error| format!("git printed {error}"))
    };
    match git(&["rev-parse", "--is-shallow-repository"]) {
        Ok(value) if value.trim() == "false" => {}
        Ok(_) => {
            eprintln!("xtask payload: no build stamp: shallow Git history");
            return Ok(None);
        }
        Err(why) => {
            eprintln!("xtask payload: no build stamp: {why}");
            return Ok(None);
        }
    }
    let stamp = git(&["log", "-1", "--format=%ct %H", "--", "."]).and_then(|log| {
        let status = git(&["status", "--porcelain", "--untracked-files=no", "--", "."])?;
        parse_stamp(&log, &status)
    });
    match stamp {
        Ok(stamp) => Ok(Some(stamp)),
        Err(why) => {
            eprintln!("xtask payload: no build stamp: {why}");
            Ok(None)
        }
    }
}

pub(super) fn parse_stamp(log: &str, status: &str) -> std::result::Result<Stamp, String> {
    let unexpected = || format!("unexpected git log output {log:?}");
    let (time, commit) = log.trim().split_once(' ').ok_or_else(unexpected)?;
    let committed_at = time.parse::<i64>().map_err(|_| unexpected())?;
    if commit.is_empty() || !commit.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(unexpected());
    }
    Ok(Stamp {
        committed_at,
        commit: commit.to_owned(),
        dirty: !status.trim().is_empty(),
    })
}

pub(super) fn publish(
    out: &Path,
    built: &[(Target, BTreeMap<&'static str, PathBuf>)],
    identity: Option<&OsStr>,
    stamp: Option<Stamp>,
) -> Result<bool> {
    let name = out
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| anyhow!("{} has no usable folder name", out.display()))?;
    let parent = out
        .parent()
        .ok_or_else(|| anyhow!("{} has no parent folder", out.display()))?;
    let parent =
        fs::canonicalize(parent).with_context(|| format!("resolving {}", parent.display()))?;
    let out = parent.join(name);
    let _lock = OutputLock::acquire(&parent, name)?;
    let replacing = existing_payload(&out)?;

    let stage = tempfile::Builder::new()
        .prefix(&format!(".{name}.stage-"))
        .tempdir_in(&parent)
        .with_context(|| format!("creating a stage in {}", parent.display()))?;
    fs::set_permissions(stage.path(), fs::Permissions::from_mode(0o700))
        .with_context(|| format!("setting the mode of {}", stage.path().display()))?;
    let mut files = BTreeMap::new();
    for (target, executables) in built {
        let cargo_name = "minicode-host";
        let source = executables
            .get(cargo_name)
            .ok_or_else(|| anyhow!("no {cargo_name} was built for {}", target.name))?;
        let folder = stage.path().join(target.name);
        fs::create_dir_all(&folder).with_context(|| format!("creating {}", folder.display()))?;
        if target.os == Os::Darwin {
            let scratch = tempfile::Builder::new()
                .prefix(&format!(".{name}.bundle-"))
                .tempdir_in(&parent)
                .with_context(|| format!("creating a bundle folder in {}", parent.display()))?;
            bundle::package(target.name, source, identity, scratch.path(), &folder)?;
            let signer = bundle::signing(identity);
            let (identifier, _) = bundle::identity(signer.is_some());
            let signer = signer.map_or("ad hoc".into(), OsStr::to_string_lossy);
            println!(
                "xtask payload: signed {}/{} as {identifier} ({signer})",
                target.name,
                layout::APP_BUNDLE,
            );
        } else {
            let destination = folder.join(HOST_FILE);
            fs::copy(source, &destination).with_context(|| {
                format!("copying {} to {}", source.display(), destination.display())
            })?;
            fs::set_permissions(
                &destination,
                fs::Permissions::from_mode(file_mode(HOST_FILE)),
            )
            .with_context(|| format!("setting the mode of {}", destination.display()))?;
        }
        for file in target_file_names(target.name) {
            let bytes = read_regular(&folder.join(file))?;
            files.insert(
                format!("{}/{file}", target.name),
                FileEntry {
                    sha256: hex::encode(Sha256::digest(&bytes)),
                    size: bytes.len() as u64,
                    mode: file_mode(file),
                },
            );
        }
    }
    let manifest = Manifest {
        version: MANIFEST_VERSION,
        files,
    };
    let mut manifest_bytes = serde_json::to_vec_pretty(&manifest)?;
    manifest_bytes.push(b'\n');
    let version = VersionFile {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        build_id: hex::encode(Sha256::digest(&manifest_bytes)),
        protocol: PROTOCOL,
        stamp,
    };
    let mut version_bytes = serde_json::to_vec_pretty(&version)?;
    version_bytes.push(b'\n');
    fs::write(stage.path().join(MANIFEST), &manifest_bytes)
        .with_context(|| format!("writing {}", stage.path().join(MANIFEST).display()))?;
    fs::write(stage.path().join(VERSION), &version_bytes)
        .with_context(|| format!("writing {}", stage.path().join(VERSION).display()))?;
    let required: Vec<Target> = built.iter().map(|(target, _)| *target).collect();
    let verified = verify(stage.path(), &required)?;
    if !native_version(stage.path(), &verified)? {
        return Ok(false);
    }

    let staged = stage.keep();
    if replacing {
        let backup = tempfile::Builder::new()
            .prefix(&format!(".{name}.old-"))
            .tempdir_in(&parent)
            .with_context(|| {
                format!(
                    "creating a backup folder in {}; the new payload is staged at {}",
                    parent.display(),
                    staged.display()
                )
            })?
            .keep();
        if let Err(error) = fs::rename(&out, &backup) {
            let _ = fs::remove_dir(&backup);
            bail!(
                "cannot move {} aside to {}: {error}; it is unchanged, and the new payload is \
                 staged at {}",
                out.display(),
                backup.display(),
                staged.display()
            );
        }
        if let Err(error) = fs::rename(&staged, &out) {
            match fs::rename(&backup, &out) {
                Ok(()) => bail!(
                    "cannot publish {} at {}: {error}; the old payload is back in place, and the \
                     new one stays at {}",
                    staged.display(),
                    out.display(),
                    staged.display()
                ),
                Err(restore) => bail!(
                    "cannot publish {} at {}: {error}, and restoring the old payload failed: \
                     {restore}; {} is now absent, the old payload is at {} and the new one at {}",
                    staged.display(),
                    out.display(),
                    out.display(),
                    backup.display(),
                    staged.display()
                ),
            }
        }
        if let Err(error) = fs::remove_dir_all(&backup) {
            println!(
                "xtask payload: published, but the old payload at {} couldn't be removed: {error}",
                backup.display()
            );
        }
    } else if let Err(error) = fs::rename(&staged, &out) {
        bail!(
            "cannot publish {} at {}: {error}; the new payload stays at {}",
            staged.display(),
            out.display(),
            staged.display()
        );
    }
    println!(
        "xtask payload: wrote {} (build {})",
        out.display(),
        verified.build_id
    );
    println!("xtask payload: ok ({} targets)", verified.targets.len());
    Ok(true)
}
