mod hardening;
mod service;

use std::fs::File;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use minicode_git::checkpoints::CheckpointError;
use minicode_git::checkpoints::service::CheckpointService;
use minicode_git::git::GitService;
use minicode_harness::api::{EditReceipt, GateCall, PatchRule, Written};
use minicode_kernel::EnvMap;
use minicode_kernel::error::BackendError;
use minicode_platform::process::LoginEnvironment;
use minicode_platform::process::git::GitRunner;
use minicode_protocol::checkpoints::CheckpointFile;

use crate::support::WAIT;
use crate::workspace::fixtures::Repository;

pub(crate) const CHILD: &str = "MINICODE_CHECKPOINTS_CHILD";

pub(crate) fn child_service() -> (CheckpointService, PathBuf) {
    let root = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap());
    let mut env = EnvMap::default();
    env.0.extend(std::env::vars_os());
    let runner = GitRunner::with_user_umask(
        Arc::new(LoginEnvironment::new(None, true).with_inherited(env)),
        crate::support::guard(),
        0o022,
    )
    .unwrap();
    let home = root.join("home");
    let git = GitService::new(runner, home.clone());
    let service = CheckpointService::new(&root.join("data"), git, home);
    (service, root.join("repository"))
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(crate) trait Gated {
    fn prepare(
        &self,
        id: &str,
        cwd: &Path,
        paths: &[String],
    ) -> impl Future<Output = Result<(), CheckpointError>> + Send;
    fn capture(
        &self,
        id: &str,
        cwd: &Path,
        paths: &[String],
    ) -> impl Future<Output = Result<(), CheckpointError>> + Send;
}

fn call_id(paths: &[String]) -> String {
    format!("call:{}", paths.join(","))
}

impl Gated for CheckpointService {
    fn prepare(
        &self,
        id: &str,
        cwd: &Path,
        paths: &[String],
    ) -> impl Future<Output = Result<(), CheckpointError>> + Send {
        let call = GateCall {
            call_id: call_id(paths),
            paths: paths.to_vec(),
        };
        let (id, cwd) = (id.to_owned(), cwd.to_owned());
        async move { self.gate_before(&id, &cwd, call).await }
    }

    fn capture(
        &self,
        id: &str,
        cwd: &Path,
        paths: &[String],
    ) -> impl Future<Output = Result<(), CheckpointError>> + Send {
        let receipts = paths
            .iter()
            .map(|path| EditReceipt {
                path: path.clone(),
                original: None,
                written: match std::fs::read(cwd.join(path)) {
                    Ok(bytes) => match String::from_utf8(bytes) {
                        Ok(content) => Written::Text {
                            content,
                            rule: PatchRule::Exact,
                        },
                        Err(_) => Written::Unknown,
                    },
                    Err(_) => Written::Deleted,
                },
            })
            .collect();
        let (id, cwd, call) = (id.to_owned(), cwd.to_owned(), call_id(paths));
        async move { self.gate_after(&id, &cwd, &call, receipts).await }
    }
}

pub(crate) struct Place {
    pub(crate) repo: Repository,
    pub(crate) service: CheckpointService,
    pub(crate) data: PathBuf,
}

impl Place {
    pub(crate) async fn new() -> Place {
        let repo = Repository::new().await;
        let data = repo.sandbox.root().join("data");
        std::fs::create_dir(&data).unwrap();
        let service = Place::service_over(&repo, &data);
        Place {
            repo,
            service,
            data,
        }
    }

    pub(crate) fn service_over(repo: &Repository, data: &Path) -> CheckpointService {
        CheckpointService::new(data, repo.service(), repo.sandbox.home().to_owned())
    }

    pub(crate) fn root(&self) -> &Path {
        &self.repo.root
    }

    pub(crate) fn cwd(&self) -> String {
        self.repo.root.display().to_string()
    }

    fn child(&self, module: &str, test: &str, env: &[(&str, &str)]) -> Command {
        let (_, module) = module.split_once("::").unwrap();
        let log = File::create(self.child_log()).unwrap();
        let mut command = self.repo.sandbox.command(std::env::current_exe().unwrap());
        command
            .envs(&self.repo.env.0)
            .args([
                &format!("{module}::{test}"),
                "--exact",
                "--test-threads=1",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .envs(env.iter().copied())
            .stdout(Stdio::from(log.try_clone().unwrap()))
            .stderr(Stdio::from(log));
        command
    }

    fn child_log(&self) -> PathBuf {
        self.repo.sandbox.root().join("child.log")
    }

    pub(crate) fn run_child(&self, module: &str, test: &str, env: &[(&str, &str)]) {
        let status = self.child(module, test, env).status().unwrap();
        let log = std::fs::read_to_string(self.child_log()).unwrap();
        assert!(
            status.success() && log.contains("1 passed"),
            "{test}:\n{log}"
        );
    }

    pub(crate) async fn kill_child_at(
        &self,
        module: &str,
        test: &str,
        point: &str,
        env: &[(&str, &str)],
    ) {
        let reached = self
            .repo
            .sandbox
            .root()
            .join("pause")
            .join(format!("{point}.reached"));
        let _ = std::fs::remove_file(&reached);
        let mut command = self.child(module, test, env);
        command.env("MINICODE_TEST_PAUSE", point);
        let mut child = Running(command.spawn().unwrap());
        let deadline = tokio::time::Instant::now() + WAIT;
        while !reached.exists() {
            let log = || std::fs::read_to_string(self.child_log()).unwrap();
            if child.0.try_wait().unwrap().is_some() {
                panic!("{test} ended before {point}:\n{}", log());
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "{test} never reached {point}:\n{}",
                log()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    pub(crate) async fn commit(&self, files: &[(&str, &str)]) {
        for (path, body) in files {
            self.repo.write(path, body);
        }
        self.repo.commit_all("fixture").await;
    }

    pub(crate) fn write(&self, relative: &str, body: &str) {
        write_in(self.root(), relative, body.as_bytes());
    }

    pub(crate) fn read(&self, relative: &str) -> Option<String> {
        read_in(self.root(), relative)
    }

    pub(crate) async fn edit(&self, id: &str, files: &[(&str, Option<&str>)]) {
        self.edit_in(id, &self.repo.root, files).await;
    }

    pub(crate) async fn edit_in(&self, id: &str, root: &Path, files: &[(&str, Option<&str>)]) {
        let paths: Vec<String> = files.iter().map(|(path, _)| (*path).to_owned()).collect();
        self.service.prepare(id, root, &paths).await.unwrap();
        for (path, body) in files {
            match body {
                Some(body) => write_in(root, path, body.as_bytes()),
                None => std::fs::remove_file(root.join(path)).unwrap(),
            }
        }
        self.service.capture(id, root, &paths).await.unwrap();
    }

    pub(crate) async fn files(&self, id: &str) -> Vec<CheckpointFile> {
        self.service.status(id, &self.cwd()).await.unwrap().files
    }

    pub(crate) async fn relatives(&self, id: &str) -> Vec<String> {
        let files = self.files(id).await;
        files.into_iter().map(|file| file.relative).collect()
    }
}

pub(crate) fn write_in(root: &Path, relative: &str, body: &[u8]) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

pub(crate) fn read_in(root: &Path, relative: &str) -> Option<String> {
    std::fs::read_to_string(root.join(relative)).ok()
}

pub(crate) fn refusal(error: CheckpointError) -> (String, Option<String>, String) {
    let error = BackendError::from(error);
    let code = serde_json::to_value(error.code).unwrap();
    (
        code.as_str().unwrap().to_owned(),
        error.reason,
        error.message,
    )
}
