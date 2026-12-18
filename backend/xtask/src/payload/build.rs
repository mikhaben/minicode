use super::*;

enum Route {
    Cargo,
    Zigbuild { zig: PathBuf, zigbuild: PathBuf },
}

pub(super) fn build(root: &Path, out: &Path, selection: &Selection) -> Result<bool> {
    let _ = build_stamp(root)?;
    let mut tools = Prerequisites::new(root);
    let mut routes = Vec::new();
    for target in TARGETS {
        let required = selection.required.contains(&target);
        if !required && !selection.optional.contains(&target) {
            continue;
        }
        match tools.route(target)? {
            Ok(route) => routes.push((target, route)),
            Err(reason) if required => bail!("cannot build {}: {reason}", target.name),
            Err(reason) => println!("xtask payload: not built: {} ({reason})", target.name),
        }
    }
    let identity = std::env::var_os(CODESIGN_IDENTITY_VARIABLE);
    let mut built = Vec::new();
    for (target, route) in routes {
        let executables = build_target(root, target, &route)?;
        for (name, path) in &executables {
            let bytes = read_regular(path)?;
            let needs = inspect(path, &bytes, target)?;
            println!(
                "xtask payload: built {} {name}: {} ({} bytes)",
                target.name,
                describe(target, needs.as_deref()),
                bytes.len()
            );
        }
        built.push((target, executables));
    }
    publish(out, &built, identity.as_deref(), build_stamp(root)?)
}

struct Prerequisites<'a> {
    root: &'a Path,
    sysroot: Option<std::result::Result<PathBuf, String>>,
    apple_sdk: Option<std::result::Result<(), String>>,
    zig: Option<std::result::Result<PathBuf, String>>,
    zigbuild: Option<std::result::Result<PathBuf, String>>,
}

impl<'a> Prerequisites<'a> {
    fn new(root: &'a Path) -> Prerequisites<'a> {
        Prerequisites {
            root,
            sysroot: None,
            apple_sdk: None,
            zig: None,
            zigbuild: None,
        }
    }

    fn route(&mut self, target: Target) -> Result<std::result::Result<Route, String>> {
        let host = std::env::consts::OS;
        match target.os {
            Os::Darwin if host != "macos" => {
                return Ok(Err(format!(
                    "Apple targets build only on macOS with Xcode's SDK; this host runs {host}"
                )));
            }
            Os::Linux if host != "macos" && host != "linux" => {
                return Ok(Err(format!(
                    "Linux targets build with cargo-zigbuild on macOS or Linux; this host runs \
                     {host}"
                )));
            }
            _ => {}
        }
        if let Err(reason) = self.rust_target(target)? {
            return Ok(Err(reason));
        }
        match target.os {
            Os::Darwin => {
                let sdk = self.apple_sdk.get_or_insert_with(apple_sdk);
                Ok(sdk.clone().map(|()| Route::Cargo))
            }
            Os::Linux => {
                let root = self.root;
                let zig = self.zig.get_or_insert_with(|| pinned_zig(root)).clone();
                let zigbuild = self
                    .zigbuild
                    .get_or_insert_with(|| pinned_zigbuild(root))
                    .clone();
                Ok(match (zig, zigbuild) {
                    (Ok(zig), Ok(zigbuild)) => Ok(Route::Zigbuild { zig, zigbuild }),
                    (Err(reason), _) | (_, Err(reason)) => Err(reason),
                })
            }
        }
    }

    fn rust_target(&mut self, target: Target) -> Result<std::result::Result<(), String>> {
        let root = self.root;
        let sysroot = match self.sysroot.get_or_insert_with(|| find_sysroot(root)) {
            Ok(sysroot) => sysroot.clone(),
            Err(reason) => return Ok(Err(reason.clone())),
        };
        let lib = sysroot.join("lib/rustlib").join(target.triple).join("lib");
        Ok(if lib.is_dir() {
            Ok(())
        } else {
            Err(format!(
                "the Rust target {} isn't installed for this toolchain (no {}): run rustup target \
                 add {}",
                target.triple,
                lib.display(),
                target.triple
            ))
        })
    }
}

fn find_sysroot(root: &Path) -> std::result::Result<PathBuf, String> {
    let rustc = PathBuf::from(std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()));
    let output = probe(&rustc, &["--print", "sysroot"], root, &probe_env())
        .map_err(|error| format!("{error:#}"))?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if output.exit.code != Some(0) || text.is_empty() {
        return Err(format!(
            "{} --print sysroot failed ({}): {}",
            rustc.display(),
            output.exit,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(PathBuf::from(text))
}

fn apple_sdk() -> std::result::Result<(), String> {
    let remedy = "install Xcode or the Command Line Tools (xcode-select --install)";
    let output = probe(
        Path::new("xcrun"),
        &["--sdk", "macosx", "--show-sdk-path"],
        Path::new("/"),
        &probe_env(),
    )
    .map_err(|error| format!("no macOS SDK ({error:#}): {remedy}"))?;
    let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if output.exit.code != Some(0) || path.is_empty() {
        return Err(format!(
            "no macOS SDK (xcrun --sdk macosx --show-sdk-path: {}, {}): {remedy}",
            output.exit,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(())
}

fn pinned_zig(root: &Path) -> std::result::Result<PathBuf, String> {
    let path = root.join(ZIG_PATH);
    let remedy = format!(
        "unpack Zig {ZIG_VERSION} for this host from https://ziglang.org/download/ (check its \
         sha256 in index.json) so its zig is at {ZIG_PATH}"
    );
    pinned_tool(&path, "version", ZIG_VERSION, &remedy)?;
    Ok(path)
}

fn pinned_zigbuild(root: &Path) -> std::result::Result<PathBuf, String> {
    let path = root.join(ZIGBUILD_PATH);
    let remedy = format!(
        "run cargo install --locked --root target/tools cargo-zigbuild --version \
         ={ZIGBUILD_VERSION}"
    );
    pinned_tool(
        &path,
        "--version",
        &format!("cargo-zigbuild {ZIGBUILD_VERSION}"),
        &remedy,
    )?;
    Ok(path)
}

fn pinned_tool(
    path: &Path,
    arg: &str,
    expected: &str,
    remedy: &str,
) -> std::result::Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(format!("missing {}: {remedy}", path.display()));
        }
        Err(error) => return Err(format!("cannot inspect {}: {error}", path.display())),
    }
    let mut env = probe_env();
    env.0.insert(ZIG_PYTHON_VARIABLE.into(), NO_PYTHON.into());
    for name in ZIG_COMMAND_VARIABLES {
        env.0.remove(OsStr::new(name));
    }
    let output = probe(path, &[arg], Path::new("/"), &env)
        .map_err(|error| format!("{error:#}; {remedy}"))?;
    let actual = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if output.exit.code != Some(0) || actual != expected {
        return Err(format!(
            "{} {arg}: expected `{expected}`, actual `{actual}` ({}): {remedy}",
            path.display(),
            output.exit
        ));
    }
    Ok(())
}

const ZIG_PYTHON_VARIABLE: &str = "CARGO_ZIGBUILD_PYTHON_PATH";
const ZIG_COMMAND_VARIABLES: [&str; 2] = [
    "CARGO_ZIGBUILD_ZIG_COMMAND",
    "CARGO_ZIGBUILD_ZIG_COMMAND_ARGS",
];

fn zig_environment(command: &mut Command) {
    command.env(ZIG_PYTHON_VARIABLE, NO_PYTHON);
    for name in ZIG_COMMAND_VARIABLES {
        command.env_remove(name);
    }
}

pub(super) fn probe_env() -> EnvMap {
    let mut env = EnvMap(std::env::vars_os().collect());
    for name in GUARD_VARIABLES {
        env.0.remove(OsStr::new(name));
    }
    env
}

pub(super) fn probe(
    program: &Path,
    args: &[&str],
    cwd: &Path,
    env: &EnvMap,
) -> Result<ProbeOutput> {
    let shown = format!("`{} {}`", program.display(), args.join(" "));
    let guard = GuardConfig {
        guard_exe: std::env::current_exe().context("finding this executable to guard a probe")?,
        admission: None,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .with_context(|| format!("starting a runtime for {shown}"))?;
    runtime
        .block_on(run_probe(program, args, env, &guard, cwd, PROBE_TIMEOUT))
        .map_err(|error| anyhow!("{shown}: {error}"))
}

fn build_target(
    root: &Path,
    target: Target,
    route: &Route,
) -> Result<BTreeMap<&'static str, PathBuf>> {
    let (mut command, target_arg) = match route {
        Route::Cargo => {
            let mut command = cargo();
            command.arg("build");
            (command, target.triple.to_owned())
        }
        Route::Zigbuild { zig, zigbuild } => {
            let mut command = Command::new(zigbuild);
            command
                .current_dir(root)
                .arg("zigbuild")
                .env("CARGO_ZIGBUILD_ZIG_PATH", zig);
            zig_environment(&mut command);
            let [major, minor] = GLIBC_FLOOR;
            (command, format!("{}.{major}.{minor}", target.triple))
        }
    };
    command.args(["--release", "--locked", "--target", target_arg.as_str()]);
    command.args(["--bin", "minicode-host"]);
    command
        .arg("--message-format=json-render-diagnostics")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    println!("xtask payload: building {} ({target_arg})", target.name);
    let mut child = command
        .spawn()
        .with_context(|| format!("starting {command:?}"))?;
    let read = artifacts(&mut child);
    let status = child
        .wait()
        .with_context(|| format!("waiting for {command:?}"))?;
    let found = read.with_context(|| format!("reading what {command:?} reported"))?;
    if !status.success() {
        bail!("building {} failed ({status})", target.name);
    }
    if !found.contains_key("minicode-host") {
        bail!(
            "building {} reported no executable for minicode-host, so there is nothing to package",
            target.name
        );
    }
    Ok(found)
}

fn artifacts(child: &mut Child) -> Result<BTreeMap<&'static str, PathBuf>> {
    let stdout = child
        .stdout
        .take()
        .context("the build started without a stdout pipe")?;
    let mut reader = BufReader::new(stdout);
    let mut found: BTreeMap<&'static str, PathBuf> = BTreeMap::new();
    let mut failure = None;
    for message in Message::parse_stream(&mut reader) {
        let message = match message {
            Ok(message) => message,
            Err(error) => {
                failure = Some(anyhow!(error));
                break;
            }
        };
        let Message::CompilerArtifact(artifact) = message else {
            continue;
        };
        if !artifact.target.is_bin() || artifact.target.name != "minicode-host" {
            continue;
        }
        let name = "minicode-host";
        let Some(executable) = artifact.executable else {
            failure = Some(anyhow!("Cargo reported {name} without an executable"));
            break;
        };
        let executable = executable.into_std_path_buf();
        if let Some(earlier) = found.insert(name, executable.clone())
            && earlier != executable
        {
            failure = Some(anyhow!(
                "Cargo reported two executables for {name}: {} and {}",
                earlier.display(),
                executable.display()
            ));
            break;
        }
    }
    io::copy(&mut reader, &mut io::sink()).context("draining the build's output")?;
    match failure {
        Some(error) => Err(error),
        None => Ok(found),
    }
}
