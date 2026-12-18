use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use minicode_platform::fs::ensure_private_dir;
use minicode_platform::payload::target_file_names;
use serde_json::json;
use sha2::{Digest, Sha256};

use super::daemon::{Daemon, DaemonOptions};
use super::{FAKE, HOST};

const TOOLS: [&str; 3] = ["launchctl", "systemctl", "loginctl"];

pub struct Build {
    pub root: PathBuf,
    pub id: String,
}

pub struct ServiceFixture {
    daemon: Daemon,
    binary: (String, u64),
}

impl ServiceFixture {
    pub fn new() -> ServiceFixture {
        let mut daemon = Daemon::new(DaemonOptions::default());
        let root = daemon.sandbox().root().to_owned();
        let tools = root.join("service-bin");
        let state = root.join("service-state");
        let xdg = root.join("xdg");
        for folder in [&tools, &state, &xdg] {
            fs::create_dir(folder).unwrap();
        }
        fs::write(xdg.join("bus"), b"").unwrap();
        let mut env = Vec::new();
        for tool in TOOLS {
            symlink(FAKE, tools.join(tool)).unwrap();
            let variable: &'static str = match tool {
                "launchctl" => "MINICODE_LAUNCHCTL_BINARY",
                "systemctl" => "MINICODE_SYSTEMCTL_BINARY",
                _ => "MINICODE_LOGINCTL_BINARY",
            };
            env.push((variable, tools.join(tool).into_os_string()));
        }
        env.push(("MINICODE_FAKE_SERVICE_DIR", state.into_os_string()));
        env.push(("XDG_RUNTIME_DIR", xdg.into_os_string()));
        daemon.add_env(env);
        ServiceFixture {
            daemon,
            binary: host_digest(),
        }
    }

    pub fn daemon(&self) -> &Daemon {
        &self.daemon
    }

    pub fn payload(&self, label: &str) -> Build {
        let committed_at = label
            .bytes()
            .fold(1_700_000_000_i64, |time, byte| time * 256 + i64::from(byte));
        self.payload_stamped(label, Some(committed_at), label)
    }

    pub fn payload_of_commit(&self, label: &str, commit: &str) -> Build {
        let committed_at = commit
            .bytes()
            .fold(1_700_000_000_i64, |time, byte| time * 256 + i64::from(byte));
        self.payload_stamped(label, Some(committed_at), commit)
    }

    pub fn payload_unstamped(&self, label: &str) -> Build {
        self.payload_stamped(label, None, label)
    }

    fn payload_stamped(&self, label: &str, committed_at: Option<i64>, commit: &str) -> Build {
        let target = minicode_platform::payload::native_target()
            .expect("a payload target for this system")
            .name;
        let other = ["linux-x64", "linux-arm64", "darwin-arm64"]
            .into_iter()
            .find(|name| *name != target)
            .unwrap();
        let root = self.root().join(format!("payload-{label}"));
        ensure_private_dir(&root.join(target)).unwrap();
        let binary = root.join(target).join("minicode-host");
        if fs::hard_link(HOST, &binary).is_err() {
            let copy = self.root().join("host-binary");
            if !copy.exists() {
                fs::copy(HOST, &copy).unwrap();
            }
            fs::hard_link(&copy, &binary).unwrap();
        }
        let (sha256, size) = &self.binary;
        let mut files = serde_json::Map::new();
        files.insert(
            format!("{target}/minicode-host"),
            json!({ "sha256": sha256, "size": size, "mode": 0o700 }),
        );
        files.insert(
            format!("{other}/minicode-host"),
            json!({
                "sha256": hex::encode(Sha256::digest(label)), "size": label.len(), "mode": 0o700,
            }),
        );
        for file in &target_file_names(target)[1..] {
            let bytes = format!("{file} of {label}");
            fs::write(root.join(target).join(file), &bytes).unwrap();
            files.insert(
                format!("{target}/{file}"),
                json!({
                    "sha256": hex::encode(Sha256::digest(&bytes)), "size": bytes.len(),
                    "mode": 0o600,
                }),
            );
        }
        let manifest = serde_json::to_vec(&json!({ "version": 1, "files": files })).unwrap();
        let id = hex::encode(Sha256::digest(&manifest));
        fs::write(root.join("manifest.json"), &manifest).unwrap();
        let mut version = json!({
            "version": env!("CARGO_PKG_VERSION"),
            "buildId": id,
            "protocol": minicode_protocol::PROTOCOL_GENERATION,
        });
        if let Some(committed_at) = committed_at {
            version["stamp"] =
                json!({ "committedAt": committed_at, "commit": commit, "dirty": false });
        }
        fs::write(
            root.join("version.json"),
            serde_json::to_vec(&version).unwrap(),
        )
        .unwrap();
        Build { root, id }
    }

    pub fn runtime_of(&self, build: &Build, folder: &Path) {
        let target = minicode_platform::payload::native_target().unwrap().name;
        ensure_private_dir(&folder.join(target)).unwrap();
        for file in ["manifest.json", "version.json"] {
            fs::copy(build.root.join(file), folder.join(file)).unwrap();
        }
        for file in target_file_names(target) {
            let file = Path::new(target).join(file);
            fs::hard_link(build.root.join(&file), folder.join(&file)).unwrap();
        }
    }

    pub fn install(&self, build: &Build, env: &[(&str, &str)]) -> Output {
        self.install_with(build, &[], env)
    }

    pub fn install_with(&self, build: &Build, flags: &[&str], env: &[(&str, &str)]) -> Output {
        self.install_command(build, flags, env).output().unwrap()
    }

    pub fn install_command(&self, build: &Build, flags: &[&str], env: &[(&str, &str)]) -> Command {
        let args: Vec<&str> = ["service", "install"]
            .into_iter()
            .chain(flags.iter().copied())
            .collect();
        let mut command = self.payload_command(build, &args);
        command.envs(env.iter().copied());
        command
    }

    pub fn payload_command(&self, build: &Build, args: &[&str]) -> Command {
        let target = minicode_platform::payload::native_target().unwrap().name;
        let mut command = self.host_command(&build.root.join(target).join("minicode-host"));
        command.args(args).args(self.place());
        command
    }

    pub fn forget_registration(&self) {
        if std::env::consts::OS == "linux" {
            fs::remove_file(
                self.daemon
                    .sandbox()
                    .home()
                    .join(".config/systemd/user/minicode-host.service"),
            )
            .unwrap();
            return;
        }
        let path = self.root().join("service-state/state.json");
        let mut state: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        state["loaded"] = false.into();
        fs::write(&path, serde_json::to_vec(&state).unwrap()).unwrap();
    }

    pub fn stop(&self) {
        let output = self
            .host_command(Path::new(HOST))
            .arg("stop")
            .args(self.place())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    pub async fn answering(&self) -> String {
        self.daemon.connect().await.welcome().build.clone()
    }

    pub fn claim_current(&self, build: &Build) {
        for file in ["manifest.json", "version.json"] {
            fs::copy(
                build.root.join(file),
                self.daemon.data("current").join(file),
            )
            .unwrap();
        }
    }

    pub fn status(&self) -> Output {
        self.service(&["status"])
    }

    pub fn service(&self, args: &[&str]) -> Output {
        self.host_command(Path::new(HOST))
            .arg("service")
            .args(args)
            .args(self.place())
            .output()
            .unwrap()
    }

    pub fn launcher(&self, args: &[&str], env: &[(&str, &str)]) -> Command {
        let mut command = self.host_command(&self.daemon.data("bin/minicode-host"));
        command
            .args(args)
            .args(self.place())
            .envs(env.iter().copied());
        command
    }

    pub fn unit_file(&self) -> PathBuf {
        let home = self.daemon.sandbox().home();
        if std::env::consts::OS == "linux" {
            home.join(".config/systemd/user/minicode-host.service")
        } else {
            home.join("Library/LaunchAgents/com.minicode.host.plist")
        }
    }

    pub fn start_from_launcher(&self) -> Output {
        self.host_command(&self.daemon.data("bin/minicode-host"))
            .arg("start")
            .args(self.place())
            .output()
            .unwrap()
    }

    pub fn runtime_good(&self) -> Option<PathBuf> {
        recorded_path(&self.daemon.data("runtime-good"))
    }

    pub fn build_of(runtime: &Path) -> String {
        let version: serde_json::Value =
            serde_json::from_slice(&fs::read(runtime.join("version.json")).unwrap()).unwrap();
        version["buildId"].as_str().unwrap().to_owned()
    }

    pub fn runtime_builds(&self) -> Vec<String> {
        let mut builds: Vec<String> = fs::read_dir(self.daemon.data("runtime"))
            .unwrap()
            .map(|entry| ServiceFixture::build_of(&entry.unwrap().path()))
            .collect();
        builds.sort();
        builds
    }

    pub fn calls(&self) -> Vec<Vec<String>> {
        fs::read_to_string(self.root().join("service-state/calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    pub fn fail_next_load(&self) {
        fs::write(self.root().join("service-state/fail-load"), b"").unwrap();
    }

    fn root(&self) -> &Path {
        self.daemon.sandbox().root()
    }

    fn place(&self) -> Vec<std::ffi::OsString> {
        vec![
            "--namespace".into(),
            "prod".into(),
            "--data-dir".into(),
            self.daemon.data_dir().into_os_string(),
            "--port".into(),
            "0".into(),
        ]
    }

    fn host_command(&self, program: &Path) -> Command {
        let template = self.daemon.command();
        let mut command = Command::new(program);
        command
            .env_clear()
            .envs(
                template
                    .get_envs()
                    .filter_map(|(key, value)| value.map(|value| (key, value))),
            )
            .current_dir(self.root())
            .stdin(Stdio::null());
        command
    }
}

fn host_digest() -> (String, u64) {
    let metadata = fs::metadata(HOST).unwrap();
    let modified = metadata
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let cache = scratch.join(format!("host-{}-{modified}.sha256", metadata.len()));
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(scratch.join("host-digest.lock"))
        .unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
    let digest = match fs::read_to_string(&cache) {
        Ok(digest) => digest,
        Err(_) => {
            let digest = hex::encode(Sha256::digest(fs::read(HOST).unwrap()));
            fs::write(&cache, &digest).unwrap();
            digest
        }
    };
    (digest, metadata.len())
}

fn recorded_path(file: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(file).ok()?;
    Some(PathBuf::from(text.trim_end_matches('\n')))
}
