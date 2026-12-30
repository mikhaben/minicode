use std::ffi::OsString;
use std::path::{Path, PathBuf};

use minicode_kernel::{EnvMap, GuardConfig};
use minicode_platform::process::LoginEnvironment;
use minicode_platform::process::git::GitRunner;

use crate::sandbox::Sandbox;

pub struct Repository {
    pub sandbox: Sandbox,
    pub env: EnvMap,
    pub runner: GitRunner,
    pub root: PathBuf,
    pub bare: PathBuf,
    guard: GuardConfig,
}

impl Repository {
    pub async fn new(guard: GuardConfig) -> Self {
        let sandbox = Sandbox::new();
        let root = sandbox.root().join("repository");
        let bare = sandbox.root().join("remote.git");
        let empty_bin = sandbox.root().join("empty-bin");
        let xdg = sandbox.root().join("xdg");
        for dir in [&root, &bare, &empty_bin, &xdg] {
            std::fs::create_dir(dir).expect("create repository dir");
        }
        let mut env = sandbox.env();
        env.0.remove(std::ffi::OsStr::new("SHELL"));
        for (key, value) in sandbox.isolated_git() {
            env.0.insert(key.into(), value);
        }
        for (key, value) in [
            ("PATH", empty_bin.into_os_string()),
            ("XDG_CONFIG_HOME", xdg.into_os_string()),
        ] {
            env.0.insert(key.into(), value);
        }
        let runner = GitRunner::with_user_umask(
            std::sync::Arc::new(LoginEnvironment::new(None, true).with_inherited(env.clone())),
            guard.clone(),
            0o022,
        )
        .expect("git runner");
        let fixture = Self {
            sandbox,
            env,
            runner,
            root,
            bare,
            guard,
        };
        fixture.git(&["init"]).await;
        fixture
            .runner
            .checked(&fixture.bare, &["init", "--bare"], fixture.runner.options())
            .await
            .expect("init bare remote");
        fixture
            .git(&[
                "remote",
                "add",
                "origin",
                fixture.bare.to_str().expect("bare path utf8"),
            ])
            .await;
        fixture
    }

    pub fn runner_with(&self, extra: &[(&str, OsString)]) -> GitRunner {
        let mut env = self.env.clone();
        for (key, value) in extra {
            env.0.insert((*key).into(), value.clone());
        }
        GitRunner::with_user_umask(
            std::sync::Arc::new(LoginEnvironment::new(None, true).with_inherited(env)),
            self.guard.clone(),
            0o022,
        )
        .expect("git runner")
    }

    pub fn daemon_env(&self) -> Vec<(String, String)> {
        self.env
            .0
            .iter()
            .filter_map(|(key, value)| {
                let key = key.to_str()?;
                (key.starts_with("GIT_")
                    || key == "MINICODE_GIT_BINARY"
                    || key == "XDG_CONFIG_HOME")
                    .then(|| (key.to_owned(), value.to_string_lossy().into_owned()))
            })
            .collect()
    }

    pub fn write(&self, relative: &str, content: &str) {
        let path = self.root.join(relative);
        std::fs::create_dir_all(path.parent().expect("file parent")).expect("create file dirs");
        std::fs::write(path, content).expect("write repo file");
    }

    pub fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.root.join(relative)).expect("read repo file")
    }

    pub async fn commit_all(&self, message: &str) -> String {
        self.git(&["add", "-A"]).await;
        self.git(&["commit", "-qm", message]).await;
        self.git(&["rev-parse", "HEAD"]).await.trim().to_owned()
    }

    pub async fn clone_remote(&self, name: &str) -> PathBuf {
        let peer = self.sandbox.root().join(name);
        self.runner
            .checked(
                self.sandbox.root(),
                &["clone", "-q", self.bare.to_str().expect("bare utf8"), name],
                self.runner.options(),
            )
            .await
            .expect("clone remote");
        peer
    }

    pub async fn git_in(&self, cwd: &Path, args: &[&str]) -> String {
        self.runner
            .checked(cwd, args, self.runner.options())
            .await
            .expect("git in cwd")
    }

    pub async fn git(&self, args: &[&str]) -> String {
        self.runner
            .checked(&self.root, args, self.runner.options())
            .await
            .expect("git")
    }

    pub async fn commit_file(&self, content: &[u8]) -> String {
        std::fs::write(self.root.join("file.txt"), content).expect("write file.txt");
        self.git(&["add", "file.txt"]).await;
        self.git(&["commit", "-m", "fixture"]).await;
        self.git(&["rev-parse", "HEAD"]).await.trim().to_owned()
    }
}
