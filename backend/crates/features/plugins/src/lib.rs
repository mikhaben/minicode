mod badges;
mod discovery;
mod listing;
mod manifest;
mod runner;
mod settings;

use std::path::PathBuf;
use std::sync::Arc;

use futures::FutureExt;
use futures::future::BoxFuture;

use minicode_kernel::{Clock, EnvMap, GuardConfig};
use minicode_protocol::automations::Acknowledged;
use minicode_protocol::plugins::{PluginsList, PluginsSettingsSet};
use minicode_runtime::settings::SettingsService;
use minicode_runtime::{Module, ModuleId, Registrar};
use minicode_sessions::api::SessionsApi;

pub use badges::{BADGE_KEY_BYTES, BADGE_TEXT_CHARS, Badges, badge_key, badge_text};
pub use runner::PluginTurns;

pub struct CommandPlace {
    pub env: EnvMap,
    pub guard: Option<GuardConfig>,
    pub user_umask: u32,
}

pub trait CommandEnvironment: Send + Sync {
    fn place(&self) -> BoxFuture<'_, CommandPlace>;
}

pub struct PluginsDeps {
    pub folder: PathBuf,
    pub badges: Badges,
    pub sessions: SessionsApi,
    pub settings: SettingsService,
    pub environment: Arc<dyn CommandEnvironment>,
    pub clock: Clock,
    pub turns: PluginTurns,
}

pub struct PluginsModule {
    runner: Arc<runner::Runner>,
}

impl PluginsModule {
    pub fn new(deps: PluginsDeps) -> Arc<PluginsModule> {
        Arc::new(PluginsModule {
            runner: runner::Runner::new(deps),
        })
    }
}

impl Module for PluginsModule {
    const ID: ModuleId = "plugins";

    fn api(api: &mut Registrar<Self>) {
        api.method::<PluginsList, _, _>(|module, _ctx, _params| async move {
            module.runner.list().await
        });
        api.method::<PluginsSettingsSet, _, _>(|module, _ctx, params| async move {
            module.runner.edit_setting(params).await?;
            Ok(Acknowledged::ok())
        });
        api.job("runner", |module, _ctx, stop| {
            Arc::clone(&module.runner).run(stop).boxed()
        });
    }
}
