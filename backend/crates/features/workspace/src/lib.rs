pub mod error;
pub mod files;
pub mod search;

use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;

use self::files::FilesService;
use self::search::{SearchHandler, SearchService};
use minicode_kernel::CommandId;
use minicode_kernel::error::BackendError;
use minicode_platform::fs::paths::{expand_home, text};
use minicode_protocol::Method;
use minicode_protocol::search::{SearchProject, SearchTopic};
use minicode_protocol::workspace::{
    DirListing, FilePath, FileText, FileTimes, FilesCopy, FilesCreate, FilesDelete, FilesInspect,
    FilesListDir, FilesListProjectFiles, FilesMove, FilesReadBytes, FilesReadText, FilesRename,
    FilesStat, FilesWriteText, PathInfos, ProjectFiles, TransferParams,
};
use minicode_runtime::receipts::{InFlight, signature};
use minicode_runtime::{Admitted, Module, ModuleId, Registrar};

pub struct WorkspaceModule {
    files: FilesService,
    search: SearchService,
    copies: InFlight<FilePath>,
}

impl WorkspaceModule {
    pub fn new(files: FilesService, search: SearchService) -> Arc<WorkspaceModule> {
        Arc::new(WorkspaceModule {
            files,
            search,
            copies: InFlight::new(),
        })
    }

    fn admit_copy(
        &self,
        command_id: &CommandId,
        params: TransferParams,
    ) -> Result<Admitted<FilePath>, BackendError> {
        self.files
            .check_paths(&[params.from.as_str(), params.dest_parent.as_str()])?;
        let hashed = signature(FilesCopy::NAME, &params);
        let files = self.files.clone();
        self.copies.admit(command_id, hashed, move || {
            async move {
                let path = files.copy(&params.from, &params.dest_parent).await?;
                Ok::<_, BackendError>(FilePath { path: text(&path) })
            }
            .boxed()
        })
    }
}

impl Module for WorkspaceModule {
    const ID: ModuleId = "workspace";

    fn api(api: &mut Registrar<Self>) {
        api.method::<FilesListDir, _, _>(|m, _ctx, params| async move {
            let entries = m.files.list_dir(&params.path).await?;
            Ok(DirListing { entries })
        });
        api.method::<FilesListProjectFiles, _, _>(|m, ctx, params| async move {
            let (listed, truncated) = m
                .files
                .list_project_files(&params.cwd, &ctx.cancel, false)
                .await?;
            Ok(ProjectFiles {
                root: text(&expand_home(&params.cwd, m.files.home())),
                files: listed,
                truncated,
            })
        });
        api.method::<FilesReadText, _, _>(|m, _ctx, params| async move {
            let content = m.files.read_text(&params.path).await?;
            Ok(FileText { content })
        });
        api.method::<FilesReadBytes, _, _>(|m, _ctx, params| async move {
            let offset = params.offset.unwrap_or(0);
            m.files
                .read_bytes(
                    &params.path,
                    params.purpose,
                    offset,
                    params.within.as_deref(),
                )
                .await
                .map_err(BackendError::from)
        });
        api.method::<FilesStat, _, _>(|m, _ctx, params| async move {
            let times = m.files.stat(params.paths).await?;
            Ok(FileTimes { files: times })
        });
        api.method::<FilesInspect, _, _>(|m, _ctx, params| async move {
            let infos = m.files.inspect(params.paths).await?;
            Ok(PathInfos { files: infos })
        });
        api.method::<FilesWriteText, _, _>(|m, _ctx, params| async move {
            let path = m
                .files
                .write_text(&params.path, params.content, params.expected)
                .await?;
            Ok(FilePath { path: text(&path) })
        });
        api.method::<FilesCreate, _, _>(|m, _ctx, params| async move {
            let path = m
                .files
                .create(&params.parent, &params.name, params.is_dir)
                .await?;
            Ok(FilePath { path: text(&path) })
        });
        api.method::<FilesRename, _, _>(|m, _ctx, params| async move {
            let path = m.files.rename(&params.path, &params.name).await?;
            Ok(FilePath { path: text(&path) })
        });
        api.command::<FilesCopy, _, _>(|m, _ctx, command_id, params| {
            let admitted = m.admit_copy(&command_id, params);
            async move { admitted }
        });
        api.method::<FilesMove, _, _>(|m, _ctx, params| async move {
            let path = m.files.move_to(&params.from, &params.dest_parent).await?;
            Ok(FilePath { path: text(&path) })
        });
        api.method::<FilesDelete, _, _>(|m, _ctx, params| async move {
            let path = m.files.delete(&params.path).await?;
            Ok(FilePath { path: text(&path) })
        });
        api.method::<SearchProject, _, _>(|m, ctx, params| async move {
            m.search.run(params, &ctx.cancel).await
        });
        api.topic::<SearchTopic>(|m| {
            Arc::new(SearchHandler {
                search: m.search.clone(),
            })
        });
    }

    fn stop(&self) -> BoxFuture<'_, ()> {
        self.search.stop().boxed()
    }
}
