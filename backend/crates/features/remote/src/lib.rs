pub mod askpass;
pub mod gateway;
pub mod machines;
pub mod remote_log;
pub(crate) const SCHEMA: &str = include_str!("schema.sql");
pub mod setup;
pub mod ssh;
pub mod upload;

use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::backend::NoParams;
use minicode_protocol::device_direct_only;
use minicode_protocol::remote::{
    MachinesConnect, MachinesDescribe, MachinesDisconnect, MachinesReconnect, MachinesRemove,
    MachinesRemoved, MachinesRetry, MachinesTopic, MachinesUpdate, PromptRelay, SshAskpass,
    SshPrompt, SshPromptParams, SshSetupRun, SshSetupTopic,
};
use minicode_runtime::relay::{RelayOrigin, RequestRelay};
use minicode_runtime::{CallContext, Module, ModuleContext, ModuleId, Registrar};

use self::askpass::PROMPT_WITHIN;
use self::machines::machine_name;
use self::setup::{Caller, RemoteService, Started};
use self::ssh::validate_target;

pub struct RemoteModule {
    service: RemoteService,
}

impl RemoteModule {
    pub fn new(service: RemoteService) -> Arc<RemoteModule> {
        Arc::new(RemoteModule { service })
    }
}

impl Module for RemoteModule {
    const ID: ModuleId = "remote";
    const SCHEMA: &'static str = SCHEMA;

    fn api(api: &mut Registrar<Self>) {
        api.method::<SshSetupRun, _, _>(|m, ctx, params| async move {
            direct_only(&ctx)?;
            let target = validate_target(&params.target, params.port)?;
            let caller = Caller::of(&ctx, &params.job_id);
            let name = params.name.unwrap_or_default();
            m.service
                .setup(
                    caller,
                    target,
                    name,
                    None,
                    setup::update::InstallIntent::Setup,
                )
                .await
        });
        api.method::<MachinesReconnect, _, _>(|m, ctx, params| async move {
            direct_only(&ctx)?;
            again(
                &m.service,
                &ctx,
                &params.id,
                &params.job_id,
                setup::update::InstallIntent::Reconnect,
            )
            .await
        });
        api.method::<MachinesUpdate, _, _>(|m, ctx, params| async move {
            direct_only(&ctx)?;
            again(
                &m.service,
                &ctx,
                &params.id,
                &params.job_id,
                setup::update::InstallIntent::Update,
            )
            .await
        });
        api.method::<MachinesRemove, _, _>(|m, ctx, params| async move {
            direct_only(&ctx)?;
            m.service.remove(&params.id).await?;
            Ok(MachinesRemoved { removed: true })
        });
        api.method::<MachinesDisconnect, _, _>(|m, ctx, params| async move {
            direct_only(&ctx)?;
            m.service.disconnect(&params.id).await
        });
        api.method::<MachinesConnect, _, _>(|m, ctx, params| async move {
            direct_only(&ctx)?;
            m.service.connect(&params.id).await
        });
        api.method::<MachinesRetry, _, _>(|m, ctx, _params| async move {
            direct_only(&ctx)?;
            m.service.retry();
            Ok(NoParams {})
        });
        api.method::<MachinesDescribe, _, _>(|m, ctx, params| async move {
            direct_only(&ctx)?;
            m.service.describe(&params.id, &ctx.cancel).await
        });
        api.method::<SshAskpass, _, _>(|m, ctx, params| async move {
            let Some(started) = m.service.started() else {
                return Err(BackendError::new(
                    ErrorCode::Unavailable,
                    "the remote module has not started",
                ));
            };
            let requests = started.requests.clone();
            m.service
                .runner()
                .askpass()
                .answer(&requests, params, &ctx.cancel)
                .await
        });
        api.watch_topic::<MachinesTopic, _, _>(|m, ctx, _params| async move {
            direct_only(&ctx)?;
            Ok(m.service.machines())
        });
        api.watch_topic::<SshSetupTopic, _, _>(|m, ctx, params| async move {
            direct_only(&ctx)?;
            m.service.job(&params.job_id)
        });
        api.request::<SshPrompt>();
        api.relay_request(RequestRelay::focused::<SshPrompt>(
            PROMPT_WITHIN,
            relayed_prompt,
        ));
        api.job("desktop-watch", |m, _ctx, stop| {
            async move { m.service.watch_desktops(stop).await }.boxed()
        });
    }

    fn start(self: Arc<Self>, ctx: ModuleContext) -> BoxFuture<'static, Result<(), BackendError>> {
        async move {
            self.service
                .start(Started {
                    requests: ctx.requests.clone(),
                    desktops: ctx.desktops.clone(),
                })
                .await
        }
        .boxed()
    }

    fn stop(&self) -> BoxFuture<'_, ()> {
        async move { self.service.stop().await }.boxed()
    }
}

fn direct_only(ctx: &CallContext) -> Result<(), BackendError> {
    match ctx.client.device {
        Some(_) => Err(device_direct_only()),
        None => Ok(()),
    }
}

fn relayed_prompt(asked: SshPromptParams, origin: &RelayOrigin) -> SshPromptParams {
    SshPromptParams {
        job_id: uuid::Uuid::new_v4().to_string(),
        kind: asked.kind,
        text: asked.text,
        machine_id: Some(origin.machine_id.clone()),
        relay: Some(PromptRelay {
            environment_id: origin.environment_id.clone(),
            name: origin.name.clone(),
        }),
    }
}

async fn again(
    service: &RemoteService,
    ctx: &CallContext,
    id: &str,
    job_id: &str,
    intent: setup::update::InstallIntent<'static>,
) -> Result<minicode_protocol::remote::SshSetupResult, BackendError> {
    let machine = service.machines_store().stored(id).await?;
    let caller = Caller::of(ctx, job_id);
    let name = machine_name(&machine.name);
    service
        .setup(caller, machine.ssh, name, Some(machine.id), intent)
        .await
}
