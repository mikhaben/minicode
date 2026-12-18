use std::path::Path;

use futures::FutureExt;
use futures::future::BoxFuture;
use tokio_util::sync::CancellationToken;

use minicode_context::ProjectFiles;
use minicode_kernel::error::BackendError;
use minicode_workspace::files::FilesService;

pub(crate) struct WorkspaceProjectFiles {
    files: FilesService,
}

impl WorkspaceProjectFiles {
    pub(crate) fn new(files: FilesService) -> WorkspaceProjectFiles {
        WorkspaceProjectFiles { files }
    }
}

impl ProjectFiles for WorkspaceProjectFiles {
    fn list<'a>(&'a self, cwd: &'a str) -> BoxFuture<'a, Result<Vec<String>, BackendError>> {
        async move {
            let never = CancellationToken::new();
            let (files, _) = self.files.list_project_files(cwd, &never, false).await?;
            Ok(files)
        }
        .boxed()
    }

    fn home(&self) -> &Path {
        self.files.home()
    }
}
