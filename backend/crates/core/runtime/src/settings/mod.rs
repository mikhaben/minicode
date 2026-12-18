pub const SCHEMA: &str = include_str!("schema.sql");
mod service;
mod validate;
mod worktrees;

use std::sync::Arc;

pub use service::SettingsService;
pub use validate::KnownIds;

use crate::{Module, ModuleId, Registrar};

const NEW_CHAT_DEFAULTS_V1: &str = "new-chat-defaults-v1";
use minicode_protocol::settings::{
    SettingChange, SettingsGet, SettingsGetResult, SettingsSet, SettingsTopic,
};

pub struct SettingsModule {
    service: SettingsService,
}

impl SettingsModule {
    pub fn new(service: SettingsService) -> Arc<SettingsModule> {
        Arc::new(SettingsModule { service })
    }
}

impl Module for SettingsModule {
    const ID: ModuleId = "settings";
    const SCHEMA: &'static str = SCHEMA;

    fn api(api: &mut Registrar<Self>) {
        api.method::<SettingsGet, _, _>(|m, _ctx, params| async move {
            let values = m.service.values(params.keys).await?;
            Ok(SettingsGetResult { values })
        });
        api.method::<SettingsSet, _, _>(|m, _ctx, params| async move {
            if let Some(refused) = validate::set_refusal(params.key) {
                return Err(refused);
            }
            let change = SettingChange::decode(params.key, params.value).map_err(|error| {
                service::refused(
                    params.key,
                    &error.path().to_string(),
                    &error.inner().to_string(),
                )
            })?;
            m.service.set(change).await
        });
        api.watch_topic::<SettingsTopic, _, _>(|m, _ctx, _params| async move {
            let (_, latest) = m.service.subscribe().await?;
            Ok(latest)
        });
        api.capability(NEW_CHAT_DEFAULTS_V1);
    }
}
