use super::*;

pub(super) fn check(out: &Path, selection: &Selection) -> Result<bool> {
    let verified = verify(out, &selection.required)?;
    for target in &selection.optional {
        if !verified.targets.contains(target) {
            println!("xtask payload: not in the payload: {}", target.name);
        }
    }
    if !native_version(out, &verified)? {
        return Ok(false);
    }
    println!(
        "xtask payload: {} (build {})",
        out.display(),
        verified.build_id
    );
    println!("xtask payload: ok ({} targets)", verified.targets.len());
    Ok(true)
}

pub(super) fn inspect(path: &Path, bytes: &[u8], target: Target) -> Result<Option<String>> {
    let kind = FileKind::parse(bytes)
        .map_err(|error| anyhow!("{}: not a binary this tool reads: {error}", path.display()))?;
    let fits = matches!(
        (target.os, kind),
        (Os::Darwin, FileKind::MachO64) | (Os::Linux, FileKind::Elf64)
    );
    if !fits {
        let expected = match target.os {
            Os::Darwin => "MachO64",
            Os::Linux => "Elf64",
        };
        bail!(
            "{}: expected a {expected} binary for {}, actual {kind:?}",
            path.display(),
            target.name
        );
    }
    let file = object::File::parse(bytes)
        .map_err(|error| anyhow!("{}: cannot parse: {error}", path.display()))?;
    if !file.is_64() {
        bail!(
            "{}: expected a 64-bit binary for {}",
            path.display(),
            target.name
        );
    }
    let architecture = match target.arch {
        Arch::Aarch64 => Architecture::Aarch64,
        Arch::X86_64 => Architecture::X86_64,
    };
    if file.architecture() != architecture {
        bail!(
            "{}: expected architecture {:?} for {}, actual {:?}",
            path.display(),
            target.arch,
            target.name,
            file.architecture()
        );
    }
    if file.endianness() != Endianness::Little {
        bail!(
            "{}: expected a little-endian binary for {}, actual {:?}",
            path.display(),
            target.name,
            file.endianness()
        );
    }
    match target.os {
        Os::Darwin => Ok(None),
        Os::Linux => glibc_need(path, bytes),
    }
}

fn glibc_need(path: &Path, bytes: &[u8]) -> Result<Option<String>> {
    let parse = |error: object::read::Error| anyhow!("{}: {error}", path.display());
    let elf = ElfFile64::<Endianness, &[u8]>::parse(bytes).map_err(parse)?;
    let endian = elf.endian();
    let sections = elf.elf_section_table();
    let Some((mut needs, link)) = sections.gnu_verneed(endian, bytes).map_err(parse)? else {
        return Ok(None);
    };
    let strings = sections.strings(endian, bytes, link).map_err(parse)?;
    let [floor_major, floor_minor] = GLIBC_FLOOR;
    let floor = [floor_major, floor_minor, 0];
    let mut highest: Option<([u32; 3], String)> = None;
    while let Some((_, mut entries)) = needs.next().map_err(parse)? {
        while let Some(entry) = entries.next().map_err(parse)? {
            let name = entry.name(endian, strings).map_err(parse)?;
            if !name.starts_with(b"GLIBC_") {
                continue;
            }
            let name = String::from_utf8_lossy(name).into_owned();
            let version = glibc_version(&name["GLIBC_".len()..]).ok_or_else(|| {
                anyhow!(
                    "{}: needs {name}, which isn't a glibc version number this check can hold \
                     against the GLIBC_{floor_major}.{floor_minor} floor",
                    path.display()
                )
            })?;
            if version > floor {
                bail!(
                    "{}: needs {name}, above the GLIBC_{floor_major}.{floor_minor} floor",
                    path.display()
                );
            }
            if highest.as_ref().is_none_or(|(seen, _)| version > *seen) {
                highest = Some((version, name));
            }
        }
    }
    Ok(highest.map(|(_, name)| name))
}

fn glibc_version(text: &str) -> Option<[u32; 3]> {
    let parts: Vec<&str> = text.split('.').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let mut version = [0; 3];
    for (slot, part) in version.iter_mut().zip(&parts) {
        if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        *slot = part.parse().ok()?;
    }
    Some(version)
}

pub(super) fn describe(target: Target, glibc: Option<&str>) -> String {
    match (target.os, glibc) {
        (Os::Darwin, _) => format!("Mach-O {:?}", target.arch),
        (Os::Linux, Some(need)) => format!("ELF {:?}, highest glibc need {need}", target.arch),
        (Os::Linux, None) => format!(
            "ELF {:?}, no glibc version needs recorded (no claim about where it runs)",
            target.arch
        ),
    }
}

pub(super) struct Verified {
    pub(super) targets: Vec<Target>,
    pub(super) build_id: String,
    pub(super) version: String,
}

pub(super) fn verify(root: &Path, required: &[Target]) -> Result<Verified> {
    let present = layout_files(root)?;
    let manifest_path = root.join(MANIFEST);
    let payload = layout::read_and_check(root, env!("CARGO_PKG_VERSION"), PROTOCOL)?
        .ok_or_else(|| anyhow!("{} has no payload metadata", root.display()))?;
    let manifest = payload.manifest;
    let version = payload.version;
    let build_id = version.build_id.clone();
    for name in &present {
        if !manifest.files.contains_key(name) {
            bail!(
                "{} holds {name}, which {} doesn't list",
                root.display(),
                manifest_path.display()
            );
        }
    }
    let mut targets = Vec::new();
    for target in TARGETS {
        let name = format!("{}/{HOST_FILE}", target.name);
        if !manifest.files.contains_key(&name) {
            continue;
        }
        if !required.contains(&target) && !present.contains(&name) {
            continue;
        }
        for file in target_file_names(target.name) {
            let name = format!("{}/{file}", target.name);
            let entry = manifest
                .files
                .get(&name)
                .ok_or_else(|| anyhow!("{} doesn't list {name}", manifest_path.display()))?;
            let needs = verify_file(root, &name, entry, target, &present)?;
            if *file == HOST_FILE {
                println!(
                    "xtask payload: checked {name}: {}",
                    describe(target, needs.as_deref())
                );
            }
        }
        if target.os == Os::Darwin {
            check_bundle(root, target)?;
        }
        targets.push(target);
    }
    for target in required {
        if !targets.contains(target) {
            bail!(
                "{} carries no {} build, which this run requires",
                root.display(),
                target.name
            );
        }
    }
    Ok(Verified {
        targets,
        build_id,
        version: version.version,
    })
}

fn check_bundle(root: &Path, target: Target) -> Result<()> {
    if std::env::consts::OS != "macos" {
        println!(
            "xtask payload: {}'s app bundle not checked: codesign runs only on macOS",
            target.name
        );
        return Ok(());
    }
    let (identifier, team) = bundle::check(target.name, &root.join(target.name))?;
    println!(
        "xtask payload: checked {}'s app bundle: sealed as {identifier}, team {team}",
        target.name
    );
    Ok(())
}

fn verify_file(
    root: &Path,
    name: &str,
    entry: &FileEntry,
    target: Target,
    present: &BTreeSet<String>,
) -> Result<Option<String>> {
    let path = root.join(name);
    if !present.contains(name) {
        bail!("{} is listed but missing", path.display());
    }
    let file = open_regular(&path)?;
    let mode = file
        .metadata()
        .with_context(|| format!("reading {}", path.display()))?
        .permissions()
        .mode()
        & 0o777;
    let mut bytes = Vec::new();
    let mut checked = Checked::new(file);
    checked
        .read_to_end(&mut bytes)
        .with_context(|| format!("reading {}", path.display()))?;
    let (_, sha256, size) = checked.finish();
    let file_name = name.rsplit('/').next().unwrap_or(name);
    let expected = file_mode(file_name);
    if entry.mode != expected {
        bail!(
            "{}: the manifest gives mode {:o}; the payload's {file_name} is {expected:o}",
            path.display(),
            entry.mode
        );
    }
    if layout::verify_file(&path, entry, &(sha256.clone(), size)).is_err() || mode != entry.mode {
        bail!(
            "{}: expected sha256 {} size {} mode {:o}, actual sha256 {sha256} size {size} mode \
             {mode:o}",
            path.display(),
            entry.sha256,
            entry.size,
            entry.mode
        );
    }
    if file_name != HOST_FILE {
        return Ok(None);
    }
    inspect(&path, &bytes, target)
}

pub(super) fn layout_files(root: &Path) -> Result<BTreeSet<String>> {
    let metadata =
        fs::symlink_metadata(root).with_context(|| format!("inspecting {}", root.display()))?;
    if !metadata.is_dir() {
        bail!(
            "{} isn't a folder (a link or a file), so it isn't a payload",
            root.display()
        );
    }
    let unknown = |path: &Path| {
        anyhow!(
            "{} isn't part of the payload layout; move it away or choose another --out",
            path.display()
        )
    };
    let mut files = BTreeSet::new();
    for entry in read_dir(root)? {
        let (name, path, kind) = entry;
        if name == MANIFEST || name == VERSION {
            if !kind.is_file() {
                return Err(unknown(&path));
            }
            continue;
        }
        let Some(target) = TARGETS.iter().find(|target| target.name == name) else {
            return Err(unknown(&path));
        };
        if !kind.is_dir() {
            return Err(unknown(&path));
        }
        for (name, path, kind) in read_dir(&path)? {
            if !kind.is_file() || !target_file_names(target.name).contains(&name.as_str()) {
                return Err(unknown(&path));
            }
            files.insert(format!("{}/{name}", target.name));
        }
    }
    Ok(files)
}

fn read_dir(dir: &Path) -> Result<Vec<(String, PathBuf, fs::FileType)>> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let entry = entry.with_context(|| format!("reading {}", dir.display()))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .with_context(|| format!("inspecting {}", path.display()))?;
        let name = entry.file_name().into_string().map_err(|name: OsString| {
            anyhow!(
                "{} isn't part of the payload layout; move it away or choose another --out",
                dir.join(name).display()
            )
        })?;
        entries.push((name, path, kind));
    }
    Ok(entries)
}

fn open_regular(path: &Path) -> Result<File> {
    let fd = rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(io::Error::from)
    .with_context(|| format!("opening {} (a link is refused)", path.display()))?;
    let file = File::from(fd);
    let metadata = file
        .metadata()
        .with_context(|| format!("inspecting {}", path.display()))?;
    if !metadata.is_file() {
        bail!("{} isn't a regular file", path.display());
    }
    Ok(file)
}

pub(super) fn read_regular(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open_regular(path)?
        .read_to_end(&mut bytes)
        .with_context(|| format!("reading {}", path.display()))?;
    Ok(bytes)
}

pub(super) fn native_version(root: &Path, verified: &Verified) -> Result<bool> {
    let Some(native) = native_target() else {
        println!(
            "xtask payload: --version not run: {}-{} has no payload target",
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        return Ok(true);
    };
    if !verified.targets.contains(&native) {
        println!(
            "xtask payload: --version not run: the payload carries no {} build, and other \
             targets' binaries aren't run here",
            native.name
        );
        return Ok(true);
    }
    let binary = root.join(native.name).join(HOST_FILE);
    let output = probe(&binary, &["--version"], Path::new("/"), &probe_env())?;
    let expected = format!("minicode-host {} ({})", verified.version, verified.build_id);
    let actual = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if output.exit.code != Some(0) || actual != expected {
        println!(
            "xtask payload: {} --version: expected `{expected}`, actual `{actual}` ({}): {}",
            binary.display(),
            output.exit,
            String::from_utf8_lossy(&output.stderr).trim()
        );
        return Ok(false);
    }
    Ok(true)
}
