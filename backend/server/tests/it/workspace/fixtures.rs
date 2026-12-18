use std::ffi::OsString;
use std::path::{Path, PathBuf};

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_git::git::GitService;
use minicode_kernel::EnvMap;
use minicode_platform::process::LoginEnvironment;
use minicode_platform::process::git::GitRunner;
use minicode_runtime::paths::TerminalsInPath;
use minicode_testkit::gh::{GhCall, GhRule, LOG_ENV, SCENARIO_ENV};

use crate::support::FAKE;
use crate::support::sandbox::Sandbox;

pub(crate) struct Repository {
    pub sandbox: Sandbox,
    pub env: EnvMap,
    pub runner: GitRunner,
    pub root: PathBuf,
    pub bare: PathBuf,
}

impl Repository {
    pub async fn new() -> Self {
        let sandbox = Sandbox::new();
        let root = sandbox.root().join("repository");
        let bare = sandbox.root().join("remote.git");
        let empty_bin = sandbox.root().join("empty-bin");
        let xdg = sandbox.root().join("xdg");
        for dir in [&root, &bare, &empty_bin, &xdg] {
            std::fs::create_dir(dir).unwrap();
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
            crate::support::guard(),
            0o022,
        )
        .unwrap();
        let fixture = Self {
            sandbox,
            env,
            runner,
            root,
            bare,
        };
        fixture.git(&["init"]).await;
        fixture
            .runner
            .checked(&fixture.bare, &["init", "--bare"], fixture.runner.options())
            .await
            .unwrap();
        fixture
            .git(&["remote", "add", "origin", fixture.bare.to_str().unwrap()])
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
            crate::support::guard(),
            0o022,
        )
        .unwrap()
    }

    pub fn service(&self) -> GitService {
        GitService::new(self.runner.clone(), self.sandbox.home().to_owned())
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
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    pub fn read(&self, relative: &str) -> String {
        std::fs::read_to_string(self.root.join(relative)).unwrap()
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
                &["clone", "-q", self.bare.to_str().unwrap(), name],
                self.runner.options(),
            )
            .await
            .unwrap();
        peer
    }

    pub async fn git_in(&self, cwd: &Path, args: &[&str]) -> String {
        self.runner
            .checked(cwd, args, self.runner.options())
            .await
            .unwrap()
    }

    pub async fn git(&self, args: &[&str]) -> String {
        self.runner
            .checked(&self.root, args, self.runner.options())
            .await
            .unwrap()
    }

    pub async fn commit_file(&self, content: &[u8]) -> String {
        std::fs::write(self.root.join("file.txt"), content).unwrap();
        self.git(&["add", "file.txt"]).await;
        self.git(&["commit", "-m", "fixture"]).await;
        self.git(&["rev-parse", "HEAD"]).await.trim().to_owned()
    }
}

pub(crate) struct FakeGh {
    pub link: PathBuf,
    pub scenario: PathBuf,
    pub log: PathBuf,
}

impl FakeGh {
    pub fn new(root: &Path, rules: &[GhRule]) -> FakeGh {
        let dir = root.join("gh-bin");
        std::fs::create_dir_all(&dir).unwrap();
        let link = dir.join("gh");
        std::os::unix::fs::symlink(FAKE, &link).unwrap();
        let scenario = root.join("gh-scenario.json");
        std::fs::write(&scenario, serde_json::to_vec(rules).unwrap()).unwrap();
        FakeGh {
            link,
            scenario,
            log: root.join("gh-log.jsonl"),
        }
    }

    pub fn rule(args: &[&str], stdout: &str) -> GhRule {
        GhRule {
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            stdout: stdout.to_owned(),
            stderr: String::new(),
            exit: 0,
        }
    }

    pub fn signed_in() -> Vec<GhRule> {
        vec![
            FakeGh::rule(&["--version"], "gh version 2.0.0\n"),
            FakeGh::rule(&["auth", "status"], ""),
            FakeGh::rule(
                &["repo", "view", "--json", "nameWithOwner,parent"],
                r#"{"nameWithOwner":"acme/app"}"#,
            ),
        ]
    }

    pub fn env(&self) -> Vec<(&'static str, OsString)> {
        vec![
            ("MINICODE_GH_BINARY", self.link.clone().into_os_string()),
            (SCENARIO_ENV, self.scenario.clone().into_os_string()),
            (LOG_ENV, self.log.clone().into_os_string()),
        ]
    }

    pub fn calls(&self) -> Vec<GhCall> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
}

#[derive(Default)]
pub struct Terminals(pub std::sync::Mutex<Vec<String>>);

impl TerminalsInPath for Terminals {
    fn terminals_in_path<'a>(&'a self, _path: &'a Path) -> BoxFuture<'a, Vec<String>> {
        let listed = self.0.lock().unwrap().clone();
        async move { listed }.boxed()
    }
}
