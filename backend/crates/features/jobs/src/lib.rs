pub mod arguments;
pub mod devices;
pub mod files;
pub mod log;
pub mod origin;
pub mod policy;
pub mod ports;
pub mod queue;
pub mod runner;
pub mod service;
pub mod snapshot;
pub mod store;
pub mod workspace;

use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_kernel::error::BackendError;
use minicode_protocol::jobs::{
    DevicesAction, DevicesActive, DevicesClose, DevicesList, DevicesOpen, DevicesRunnerAction,
    DevicesRunnerActive, DevicesRunnerClose, DevicesRunnerList, DevicesRunnerOpen, JOBS_CAPABILITY,
    JobGetResult, JobsAck, JobsActiveTopic, JobsFilesGet, JobsFilesList, JobsFinished,
    JobsFollowTopic, JobsGet, JobsList, JobsLogAppend, JobsLogRead, JobsLogTopic, JobsProjectGet,
    JobsProjectSet, JobsSourceHave, JobsSourcePut, JobsStart, JobsStarted, JobsStop, JobsSubmit,
};
use minicode_runtime::{Module, ModuleContext, ModuleId, Registrar};
use tokio_util::sync::CancellationToken;

pub use ports::{
    AwakeKeeper, BatteryReader, BatteryReading, JobResultNotice, ProcessInspector, ProjectInfo,
    Projects, RemoteLinks, RemoteMachineRef, RemoteTopicStream, ResultDelivery, SessionAccess,
    SessionAccessInfo, SystemProcessInspector,
};
pub use queue::{Held, QueuedJob, admit, default_slots_for_memory};
pub use runner::RunnerRuntime;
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
            let (job, file_warnings, ssh_command) = m
                .service
                .get_with_warnings(&ctx, &params.job_id, params.app.as_ref())
                .await?;
            let files_dir = (!job.files.is_empty())
                .then(|| m.service.job_files_dir(&job.id))
                .flatten()
                .filter(|dir| dir.exists())
                .map(|dir| dir.display().to_string());
            Ok(JobGetResult {
                job,
                files_dir,
                file_warnings,
                ssh_command,
            })
        });
        api.method::<JobsSourceHave, _, _>(|m, ctx, params| async move {
            m.service.source_have(&ctx, params).await
        });
        api.method::<JobsStart, _, _>(|m, ctx, params| async move {
            m.service.start_remote(&ctx, params).await
        });
        api.method::<JobsSourcePut, _, _>(|m, ctx, params| async move {
            m.service.source_put(&ctx, params).await
        });
        api.method::<JobsAck, _, _>(|m, ctx, params| async move {
            m.service.ack_remote(&ctx, params).await
        });
        api.method::<JobsLogAppend, _, _>(|m, ctx, params| async move {
            m.service.append_log(&ctx, params).await
        });
        api.method::<JobsLogRead, _, _>(|m, ctx, params| async move {
            m.service.read_log(&ctx, params).await
        });
        api.method::<JobsFilesList, _, _>(|m, ctx, params| async move {
            m.service.files_list(&ctx, params).await
        });
        api.method::<JobsFilesGet, _, _>(|m, ctx, params| async move {
            m.service.files_get(&ctx, params).await
        });
        api.method::<JobsProjectGet, _, _>(|m, ctx, params| async move {
            m.service.project_get(&ctx, params).await
        });
        api.method::<JobsProjectSet, _, _>(|m, ctx, params| async move {
            m.service.project_set(&ctx, params).await
        });
        api.method::<DevicesList, _, _>(|m, ctx, params| async move {
            m.service.devices_list(&ctx, params).await
        });
        api.method::<DevicesOpen, _, _>(|m, ctx, params| async move {
            m.service.devices_open(&ctx, params).await
        });
        api.method::<DevicesAction, _, _>(|m, ctx, params| async move {
            m.service.devices_action(&ctx, params).await
        });
        api.method::<DevicesClose, _, _>(|m, ctx, params| async move {
            m.service.devices_close(&ctx, params).await
        });
        api.method::<DevicesActive, _, _>(|m, ctx, params| async move {
            m.service.devices_active(&ctx, params).await
        });
        api.method::<DevicesRunnerList, _, _>(|m, ctx, params| async move {
            m.service.devices_runner_list(&ctx, params).await
        });
        api.method::<DevicesRunnerOpen, _, _>(|m, ctx, params| async move {
            m.service.devices_runner_open(&ctx, params).await
        });
        api.method::<DevicesRunnerAction, _, _>(|m, ctx, params| async move {
            m.service.devices_runner_action(&ctx, params).await
        });
        api.method::<DevicesRunnerClose, _, _>(|m, ctx, params| async move {
            m.service.devices_runner_close(&ctx, params).await
        });
        api.method::<DevicesRunnerActive, _, _>(|m, ctx, params| async move {
            m.service.devices_runner_active(&ctx, params).await
        });
        api.topic::<JobsFollowTopic>(|m| service::JobsFollowHandler::new(Arc::clone(&m.service)));
        api.topic::<JobsLogTopic>(|m| runner::JobsLogHandler::new(Arc::clone(&m.service)));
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
