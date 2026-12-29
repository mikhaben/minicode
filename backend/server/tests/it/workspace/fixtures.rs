use std::ffi::OsString;
use std::ops::Deref;
use std::path::{Path, PathBuf};

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_git::git::GitService;
use minicode_runtime::paths::TerminalsInPath;
use minicode_testkit::gh::{GhCall, GhRule, LOG_ENV, SCENARIO_ENV};

use crate::support::FAKE;

pub(crate) struct Repository(minicode_testkit::repo::Repository);

impl Repository {
    pub async fn new() -> Self {
        Self(minicode_testkit::repo::Repository::new(crate::support::guard()).await)
    }

    pub fn service(&self) -> GitService {
        GitService::new(self.runner.clone(), self.sandbox.home().to_owned())
    }

    pub fn daemon_env(&self) -> Vec<(String, String)> {
        self.0.daemon_env()
    }
}

impl Deref for Repository {
    type Target = minicode_testkit::repo::Repository;

    fn deref(&self) -> &Self::Target {
        &self.0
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
