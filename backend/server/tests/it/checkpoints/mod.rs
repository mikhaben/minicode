mod apps;
mod boundaries;
mod golden;

use std::future::Future;
use std::path::{Path, PathBuf};

use minicode_git::checkpoints::CheckpointError;
use minicode_git::checkpoints::service::CheckpointService;
use minicode_harness::api::{EditReceipt, GateCall, PatchRule, Written};
use minicode_protocol::checkpoints::CheckpointFile;

use crate::workspace::fixtures::Repository;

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
        let service = CheckpointService::new(&data, repo.service(), repo.sandbox.home().to_owned());
        Place {
            repo,
            service,
            data,
        }
    }

    pub(crate) fn root(&self) -> &Path {
        &self.repo.root
    }

    pub(crate) fn cwd(&self) -> String {
        self.repo.root.display().to_string()
    }

    pub(crate) async fn commit(&self, files: &[(&str, &str)]) {
        for (path, body) in files {
            self.repo.write(path, body);
        }
        self.repo.commit_all("fixture").await;
    }

    pub(crate) fn write(&self, relative: &str, body: &str) {
        let path = self.root().join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body.as_bytes()).unwrap();
    }

    pub(crate) async fn edit(&self, id: &str, files: &[(&str, Option<&str>)]) {
        self.edit_in(id, &self.repo.root, files).await;
    }

    pub(crate) async fn edit_in(&self, id: &str, root: &Path, files: &[(&str, Option<&str>)]) {
        let paths: Vec<String> = files.iter().map(|(path, _)| (*path).to_owned()).collect();
        self.service.prepare(id, root, &paths).await.unwrap();
        for (path, body) in files {
            match body {
                Some(body) => {
                    let full = root.join(path);
                    std::fs::create_dir_all(full.parent().unwrap()).unwrap();
                    std::fs::write(full, body.as_bytes()).unwrap();
                }
                None => std::fs::remove_file(root.join(path)).unwrap(),
            }
        }
        self.service.capture(id, root, &paths).await.unwrap();
    }

    pub(crate) async fn files(&self, id: &str) -> Vec<CheckpointFile> {
        self.service.status(id, &self.cwd()).await.unwrap().files
    }
}
