use std::ops::Deref;

use minicode_git::git::GitService;

pub(crate) struct Repository(minicode_testkit::repo::Repository);

impl Repository {
    pub(crate) async fn new() -> Self {
        Self(minicode_testkit::repo::Repository::new(crate::support::guard()).await)
    }

    pub(crate) fn service(&self) -> GitService {
        GitService::new(self.runner.clone(), self.sandbox.home().to_owned())
    }
}

impl Deref for Repository {
    type Target = minicode_testkit::repo::Repository;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
