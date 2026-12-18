mod homebrew;
pub(crate) mod registry;
pub(crate) mod service;

use std::collections::BTreeMap;
use std::sync::Arc;

use futures::FutureExt;

pub use registry::NpmRegistry;
pub use service::{HarnessUpdates, RegistryClient, ScriptedRegistry};

use crate::api::Harness;
use crate::binaries::HarnessBinaries;
use minicode_protocol::providers::{
    LatestVersion, ProvidersInspect, ProvidersUpdateCheck, ProvidersUpdateLatest,
    ProvidersUpdateRun, UpdateClaim,
};
use minicode_runtime::{Module, ModuleId, Registrar};

pub struct HarnessUpdatesModule {
    updates: Arc<HarnessUpdates>,
}

impl HarnessUpdatesModule {
    pub fn changes(
        &self,
    ) -> tokio::sync::watch::Receiver<BTreeMap<minicode_protocol::HarnessId, u64>> {
        self.updates.changes()
    }

    pub fn new(
        harnesses: &[Arc<dyn Harness>],
        binaries: HarnessBinaries,
        registry: Arc<dyn RegistryClient>,
    ) -> Arc<HarnessUpdatesModule> {
        let updaters: BTreeMap<_, _> = harnesses
            .iter()
            .filter_map(|harness| {
                let descriptor = harness.descriptor();
                Some((descriptor.id, descriptor.update.clone()?))
            })
            .collect();
        let registered = harnesses
            .iter()
            .map(|harness| harness.descriptor().id)
            .collect();
        Arc::new(HarnessUpdatesModule {
            updates: Arc::new(HarnessUpdates::new(
                binaries, registered, updaters, registry,
            )),
        })
    }
}

impl Module for HarnessUpdatesModule {
    const ID: ModuleId = "harness_updates";

    fn api(api: &mut Registrar<Self>) {
        api.method::<ProvidersInspect, _, _>(|m, _ctx, params| async move {
            m.updates
                .inspect(params.provider, params.binary_path.as_deref())
                .await
        });
        api.method::<ProvidersUpdateCheck, _, _>(|m, _ctx, _params| {
            let claimed = m.updates.check();
            async move { Ok(UpdateClaim { claimed }) }
        });
        api.method::<ProvidersUpdateLatest, _, _>(|m, _ctx, params| async move {
            let version = m.updates.latest(params.provider).await?;
            Ok(LatestVersion { version })
        });
        api.command::<ProvidersUpdateRun, _, _>(|m, _ctx, command_id, params| {
            let admitted = m.updates.run(&command_id, &params);
            async move { admitted }
        });
        api.job("desktop-watch", |m, ctx, stop| {
            async move {
                let mut desktops = ctx.desktops.subscribe();
                loop {
                    tokio::select! {
                        biased;
                        () = stop.cancelled() => return,
                        changed = desktops.changed() => {
                            if changed.is_err() {
                                return;
                            }
                        }
                    }
                    let attached = *desktops.borrow_and_update();
                    m.updates.desktops_attached(attached);
                }
            }
            .boxed()
        });
    }
}
