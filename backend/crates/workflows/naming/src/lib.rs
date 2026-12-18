pub(crate) mod branches;
pub(crate) mod titles;

use std::sync::{Arc, Mutex, PoisonError};

use futures::FutureExt;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use minicode_forges::Forges;
use minicode_harness::api::HarnessRegistry;
use minicode_platform::process::git::GitRunner;
use minicode_runtime::paths::PathLifecycle;
use minicode_runtime::{Module, ModuleId, Registrar};
use minicode_sessions::api::SessionsApi;
use minicode_sessions::ports::{NamingRequest, NamingRequests};

pub struct NamingQueue(mpsc::UnboundedSender<NamingRequest>);

impl NamingRequests for NamingQueue {
    fn request(&self, request: NamingRequest) {
        if let Err(dropped) = self.0.send(request) {
            tracing::debug!(
                event = "naming.queue",
                subsystem = "naming",
                outcome = "dropped",
                session = %dropped.0.session_id,
                "the naming workflow has stopped"
            );
        }
    }
}

pub fn queue() -> (NamingQueue, mpsc::UnboundedReceiver<NamingRequest>) {
    let (sender, receiver) = mpsc::unbounded_channel();
    (NamingQueue(sender), receiver)
}

pub struct NamingDeps {
    pub settings: minicode_runtime::settings::SettingsService,
    pub sessions: SessionsApi,
    pub forges: Forges,
    pub git: GitRunner,
    pub paths: Arc<PathLifecycle>,
    pub harnesses: HarnessRegistry,
}

pub struct NamingModule {
    deps: Arc<NamingDeps>,
    requests: Mutex<Option<mpsc::UnboundedReceiver<NamingRequest>>>,
}

impl NamingModule {
    pub fn new(
        deps: NamingDeps,
        requests: mpsc::UnboundedReceiver<NamingRequest>,
    ) -> Arc<NamingModule> {
        Arc::new(NamingModule {
            deps: Arc::new(deps),
            requests: Mutex::new(Some(requests)),
        })
    }
}

impl Module for NamingModule {
    const ID: ModuleId = "naming";

    fn api(api: &mut Registrar<Self>) {
        api.job("naming", |module, _ctx, stop| {
            let requests = module
                .requests
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            async move {
                if let Some(requests) = requests {
                    run(Arc::clone(&module.deps), requests, stop).await;
                }
            }
            .boxed()
        });
    }
}

async fn run(
    deps: Arc<NamingDeps>,
    mut requests: mpsc::UnboundedReceiver<NamingRequest>,
    stop: CancellationToken,
) {
    let mut naming = JoinSet::new();
    loop {
        tokio::select! {
            biased;
            () = stop.cancelled() => break,
            Some(_) = naming.join_next(), if !naming.is_empty() => {}
            request = requests.recv() => {
                let Some(request) = request else {
                    break;
                };
                if request.wants_title {
                    let title = titles::name(Arc::clone(&deps), request.clone());
                    let stop = stop.clone();
                    naming.spawn(async move { stop.run_until_cancelled(title).await; });
                }
                if request.temporary_branch.is_some() {
                    naming.spawn(branches::name(Arc::clone(&deps), request, stop.clone()));
                }
            }
        }
    }
    while naming.join_next().await.is_some() {}
}
