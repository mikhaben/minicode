mod authors;
pub mod config;
pub mod forge;
pub mod git_remote;
pub mod github;
pub mod gitlab;
pub mod helpers;
pub mod http;
pub mod paced;
pub mod rate_limit;
pub(crate) mod registry;

use std::path::PathBuf;
use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;

use self::authors::{AuthorCache, check_emails, fetch_authors};
use self::forge::PrDraft;
pub use self::forge::{
    CodeHost, CommitAuthor, Forge, ForgeDescriptor, ForgeError, ForgeResult, WorkItemEvent,
    WorkItemEventSink, WorkItemSource, stopped, unsupported,
};
pub use self::registry::Forges;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::fs::paths::absolute_path;
use minicode_protocol::git::{
    GitCommitAuthor, GitCommitAuthors, GitCommitAuthorsMethod, GitPrCreateMethod, GitPrCreated,
    GitPrStatus, GitPrStatusMethod,
};
use minicode_runtime::{Module, ModuleId, Registrar};

pub struct ForgesModule {
    forges: Forges,
    home: PathBuf,
    authors: AuthorCache,
}

impl ForgesModule {
    pub fn new(forges: Forges, home: PathBuf) -> Arc<ForgesModule> {
        Arc::new(ForgesModule {
            forges,
            home,
            authors: AuthorCache::default(),
        })
    }

    fn root(&self, cwd: &str) -> Result<PathBuf, BackendError> {
        absolute_path(cwd, &self.home).map_err(|error| {
            BackendError::new(ErrorCode::BadRequest, error.message).with_reason(error.reason)
        })
    }
}

impl Module for ForgesModule {
    const ID: ModuleId = "forges";

    fn api(api: &mut Registrar<Self>) {
        api.method::<GitPrStatusMethod, _, _>(|m, ctx, params| async move {
            let root = m.root(&params.cwd)?;
            let pr = match m.forges.code_host().and_then(Forge::code_host) {
                Some(host) => host.current_pr(&root, &ctx.cancel).await?,
                None => None,
            };
            Ok(GitPrStatus { pr })
        });
        api.method::<GitCommitAuthorsMethod, _, _>(|m, _ctx, params| async move {
            check_emails(&params.emails)?;
            let root = m.root(&params.cwd)?;
            let forge = m
                .forges
                .code_host()
                .and_then(|host| m.forges.shared(host.descriptor().id))
                .ok_or_else(|| unsupported("This provider", "commit authors").into_error())?;
            let lookup_root = root.clone();
            let authors = m
                .authors
                .authors(&root, &params.emails, move |repo| {
                    async move {
                        let host = forge
                            .code_host()
                            .ok_or_else(|| unsupported("This provider", "commit authors"))?;
                        fetch_authors(host, &lookup_root, repo).await
                    }
                    .boxed()
                })
                .await
                .map_err(ForgeError::into_error)?;
            Ok(GitCommitAuthors {
                authors: authors
                    .into_iter()
                    .map(|author| GitCommitAuthor {
                        email: author.email,
                        login: author.login,
                        avatar_url: author.avatar_url,
                    })
                    .collect(),
            })
        });
        api.method::<GitPrCreateMethod, _, _>(|m, _ctx, params| async move {
            let root = m.root(&params.cwd)?;
            let host = m
                .forges
                .code_host()
                .and_then(Forge::code_host)
                .ok_or_else(|| unsupported("This provider", "pull requests").into_error())?;
            let draft = PrDraft {
                title: &params.title,
                body: &params.body,
                base: &params.base,
                head: &params.head,
            };
            let url = host.create_pr(&root, draft).await?;
            Ok(GitPrCreated { url })
        });
    }

    fn stop(&self) -> BoxFuture<'_, ()> {
        self.forges.stop();
        async {}.boxed()
    }
}
