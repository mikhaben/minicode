pub(crate) mod filters;
pub(crate) mod helpers;
pub(crate) mod link_preview;
pub(crate) mod media;
pub(crate) const SCHEMA: &str = include_str!("schema.sql");
pub(crate) mod observation;
pub(crate) mod operations;
pub mod poller;
pub(crate) mod public_ip;
pub(crate) mod seen;
pub(crate) mod self_activity;
pub(crate) mod urls;
pub(crate) mod work_items;

use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;
use tokio_util::sync::CancellationToken;

use self::link_preview::LinkPreviews;
use self::media::Media;
use self::operations::Operations;
use self::poller::{PollServices, Poller};
use self::work_items::{WorkItems, check_state};
use minicode_forges::Forges;
use minicode_forges::github::Github;
use minicode_kernel::error::BackendError;
use minicode_kernel::{Clock, CommandId};
use minicode_platform::http::{HttpClient, ResolveHost};
use minicode_platform::store::Store;
use minicode_protocol::Method;
use minicode_protocol::inbox::{
    InboxCommentParams, InboxCommentPost, InboxConfigure, InboxDetails, InboxDiffGet,
    InboxGithubCheckDetails, InboxGithubPrAction, InboxGithubPrChecks, InboxItemGet, InboxListGet,
    InboxMarkRead, InboxMarkReadFailure, InboxMarkedRead, InboxMediaFetch, InboxMediaRelease,
    InboxMediaReleased, InboxSeenMark, InboxStatus, InboxThreadGet, InboxTopic, LinksPreview,
};
use minicode_runtime::blobs::BlobStore;
use minicode_runtime::receipts::{InFlight, signature};
use minicode_runtime::{Admitted, Module, ModuleContext, ModuleId, Registrar};

pub struct InboxModule {
    work_items: WorkItems,
    comments: InFlight<String>,
    media: Media,
    previews: LinkPreviews,
    operations: Arc<Operations>,
    poller: Poller,
    forges: Forges,
    stop: CancellationToken,
}

const CAPABILITY: &str = "inbox";

pub struct InboxDeps {
    pub store: Store,
    pub clock: Clock,
    pub forges: Forges,
    pub github: Github,
    pub http: Arc<dyn HttpClient>,
    pub resolver: Arc<dyn ResolveHost>,
    pub blobs: Arc<dyn BlobStore>,
    pub services: PollServices,
}

impl InboxModule {
    pub fn new(deps: InboxDeps) -> Arc<InboxModule> {
        let InboxDeps {
            store,
            clock,
            forges,
            github,
            http,
            resolver,
            blobs,
            services,
        } = deps;
        let stop = CancellationToken::new();
        let operations = Arc::new(Operations::new());
        let previews = LinkPreviews::new(Arc::clone(&http), resolver, stop.clone());
        let media = Media::new(
            http,
            github,
            store.clone(),
            clock.clone(),
            Arc::clone(&operations),
            blobs,
            stop.clone(),
        );
        let work_items = WorkItems::new(forges.clone(), clock.clone());
        let poller = Poller::new(
            store.clone(),
            clock.clone(),
            work_items.clone(),
            services,
            stop.clone(),
        );
        Arc::new(InboxModule {
            work_items,
            comments: InFlight::new(),
            media,
            previews,
            operations,
            poller,
            forges,
            stop,
        })
    }

    fn admit_comment(
        &self,
        command_id: &CommandId,
        params: InboxCommentParams,
    ) -> Result<Admitted<String>, BackendError> {
        self.work_items.check_comment(&params)?;
        let hashed = signature(InboxCommentPost::NAME, &params);
        let work_items = self.work_items.clone();
        self.comments.admit(command_id, hashed, move || {
            async move {
                let posted = work_items
                    .comment(
                        params.provider,
                        &params.item,
                        &params.body,
                        params.reply_to.as_deref(),
                    )
                    .await;
                posted.map_err(BackendError::from)
            }
            .boxed()
        })
    }
}

impl Module for InboxModule {
    const ID: ModuleId = "inbox";
    const SCHEMA: &'static str = SCHEMA;

    fn api(api: &mut Registrar<Self>) {
        api.capability(CAPABILITY);
        api.method::<InboxStatus, _, _>(|m, _ctx, params| async move {
            Ok(m.work_items.status(params.provider).await?)
        });
        api.method::<InboxConfigure, _, _>(|m, _ctx, params| async move {
            let status = m.work_items.configure(&params).await?;
            if m.work_items.polls_on_configure(params.provider) {
                m.poller.pull(true);
            }
            Ok(status)
        });
        api.method::<InboxItemGet, _, _>(|m, _ctx, params| async move {
            Ok(m.work_items
                .item(params.provider, &params.item, params.force == Some(true))
                .await?)
        });
        api.method::<InboxDetails, _, _>(|m, _ctx, params| async move {
            Ok(m.work_items
                .details(params.provider, &params.item, params.max_age_ms)
                .await?)
        });
        api.method::<InboxThreadGet, _, _>(|m, _ctx, params| async move {
            Ok(m.work_items
                .thread(
                    params.provider,
                    &params.item,
                    params.force == Some(true),
                    params.max_age_ms,
                )
                .await?)
        });
        api.command::<InboxCommentPost, _, _>(|m, _ctx, command_id, params| {
            let admitted = m.admit_comment(&command_id, params);
            async move { admitted }
        });
        api.method::<InboxDiffGet, _, _>(|m, _ctx, params| async move {
            Ok(m.work_items
                .diff(
                    params.provider,
                    &params.item,
                    params.full_context == Some(true),
                    params.max_age_ms,
                )
                .await?)
        });
        api.method::<InboxGithubPrAction, _, _>(|m, _ctx, params| async move {
            Ok(m.work_items
                .pr_action(&params.cwd, &params.repo, params.number, params.action)
                .await?)
        });
        api.method::<InboxGithubPrChecks, _, _>(|m, _ctx, params| async move {
            Ok(m.work_items
                .pr_checks(&params.cwd, &params.repo, params.number)
                .await?)
        });
        api.method::<InboxGithubCheckDetails, _, _>(|m, _ctx, params| async move {
            Ok(m.work_items
                .check_details(&params.cwd, &params.repo, &params.job_id)
                .await?)
        });
        api.method::<InboxListGet, _, _>(|m, _ctx, params| async move {
            check_state(params.query.state)?;
            let projects: Vec<String> = params
                .projects
                .into_iter()
                .map(|project| project.path)
                .collect();
            let mut list = if params.cursors.is_empty() {
                m.work_items
                    .list(&projects, &params.query, params.force == Some(true))
                    .await
                    .list
            } else {
                m.work_items
                    .more(&projects, &params.query, &params.cursors)
                    .await
            };
            m.work_items.settle(&mut list.items);
            Ok(list)
        });
        api.method::<InboxMarkRead, _, _>(|m, _ctx, params| async move {
            let ids = m
                .work_items
                .hold_reads(params.provider, &params.notification_ids)?;
            m.poller.republish();
            let mut failed = m.work_items.mark_read(params.provider, &ids).await;
            m.poller.republish();
            if !ids.is_empty() && failed.len() == ids.len() {
                let (_, error) = failed.swap_remove(0);
                return Err(error.into());
            }
            Ok(InboxMarkedRead {
                failed: failed
                    .into_iter()
                    .map(|(notification_id, error)| InboxMarkReadFailure {
                        notification_id,
                        error: error.into_error(),
                    })
                    .collect(),
            })
        });
        api.method::<InboxMediaFetch, _, _>(|m, ctx, params| async move {
            m.media.fetch(ctx.client.id, &params.url).await
        });
        api.method::<InboxMediaRelease, _, _>(|m, ctx, params| async move {
            m.media.release(ctx.client.id, params.blob_id).await?;
            Ok(InboxMediaReleased {})
        });
        api.method::<LinksPreview, _, _>(|m, _ctx, params| async move {
            let previews = m.previews.clone();
            m.operations
                .run(async move { previews.preview(&params.url).await })
                .await
        });
        api.method::<InboxSeenMark, _, _>(|m, _ctx, params| async move {
            m.poller.mark_seen(params.entries).await
        });
        api.watch_topic::<InboxTopic, _, _>(|m, _ctx, _params| async move {
            let (_, later) = m.poller.subscribe().await?;
            Ok(later)
        });
        api.job("poll", |m, _ctx, _stop| {
            async move { m.poller.run().await }.boxed()
        });
    }

    fn start(self: Arc<Self>, ctx: ModuleContext) -> BoxFuture<'static, Result<(), BackendError>> {
        async move {
            self.media.start();
            self.poller.start(&ctx);
            Ok(())
        }
        .boxed()
    }

    fn stop(&self) -> BoxFuture<'_, ()> {
        async move {
            let drained = self.comments.close_and_drain();
            let tasks = self.operations.close();
            self.poller.close();
            self.forges.stop();
            self.stop.cancel();
            drained.await;
            operations::drain(tasks).await;
            self.media.finish().await;
        }
        .boxed()
    }
}
