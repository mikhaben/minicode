pub mod ports;
pub mod queue;
pub mod service;
pub mod store;

use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_kernel::error::BackendError;
use minicode_protocol::jobs::{
    JOBS_CAPABILITY, JobGetResult, JobsActiveTopic, JobsFinished, JobsFollowTopic, JobsGet,
    JobsList, JobsStarted, JobsStop, JobsSubmit,
};
use minicode_runtime::{Module, ModuleContext, ModuleId, Registrar};
use tokio_util::sync::CancellationToken;

pub use ports::{
    AwakeKeeper, BatteryReader, BatteryReading, ProcessInspector, ProjectInfo, Projects,
    RemoteLinks, RemoteMachineRef, ResultDelivery, SessionAccess, SessionAccessInfo,
    SystemProcessInspector,
};
pub use queue::{Held, QueuedJob, admit, default_slots_for_memory};
pub use service::{JobsDeps, JobsPorts, JobsService, WORK_JOBS};
pub use store::{JobRecord, JobState, JobStore, NewJob};

pub struct JobsModule {
    service: Arc<JobsService>,
}

impl JobsModule {
    pub fn new(service: Arc<JobsService>) -> Arc<JobsModule> {
        Arc::new(JobsModule { service })
    }

    pub fn service(&self) -> Arc<JobsService> {
        Arc::clone(&self.service)
    }
}

impl Module for JobsModule {
    const ID: ModuleId = "jobs";
    const SCHEMA: &'static str = include_str!("schema.sql");

    fn api(api: &mut Registrar<Self>) {
        api.capability(JOBS_CAPABILITY);
        api.method::<JobsSubmit, _, _>(|m, ctx, params| async move {
            m.service.submit(&ctx, params).await
        });
        api.method::<JobsStarted, _, _>(|m, ctx, params| async move {
            m.service.started(&ctx, params).await
        });
        api.method::<JobsFinished, _, _>(|m, ctx, params| async move {
            m.service.finished(&ctx, params).await
        });
        api.method::<JobsStop, _, _>(
            |m, ctx, params| async move { m.service.stop(&ctx, params).await },
        );
        api.method::<JobsList, _, _>(
            |m, ctx, params| async move { m.service.list(&ctx, params).await },
        );
        api.method::<JobsGet, _, _>(|m, ctx, params| async move {
            let job = m
                .service
                .get(&ctx, &params.job_id, params.app.as_ref())
                .await?;
            Ok(JobGetResult { job })
        });
        api.topic::<JobsFollowTopic>(|m| service::JobsFollowHandler::new(Arc::clone(&m.service)));
        api.watch_topic::<JobsActiveTopic, _, _>(|m, ctx, params| async move {
            m.service.subscribe_active(&ctx, params.app.as_ref()).await
        });
        api.job("jobs-monitor", run_monitor);
    }

    fn start(self: Arc<Self>, _ctx: ModuleContext) -> BoxFuture<'static, Result<(), BackendError>> {
        async move { self.service.initialize().await }.boxed()
    }
}

fn run_monitor(
    module: Arc<JobsModule>,
    _ctx: ModuleContext,
    stop: CancellationToken,
) -> BoxFuture<'static, ()> {
    async move {
        Arc::clone(&module.service)
            .as_ref()
            .clone()
            .run_monitor(stop)
            .await;
    }
    .boxed()
}
