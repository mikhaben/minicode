pub const SCHEMA: &str = include_str!("schema.sql");
mod service;
mod validate;
mod worktrees;

use std::sync::Arc;

pub use service::SettingsService;
pub use validate::KnownIds;

use crate::{CallContext, Module, ModuleId, Registrar};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_platform::{HostOs, host_os};
use minicode_protocol::ClientKind;

const NEW_CHAT_DEFAULTS_V1: &str = "new-chat-defaults-v1";
use minicode_protocol::settings::{
    SettingChange, SettingKey, SettingsGet, SettingsGetResult, SettingsSet, SettingsTopic,
};

fn local_desktop(ctx: &CallContext) -> bool {
    ctx.client.kind == ClientKind::Desktop && ctx.client.device.is_none() && ctx.grant.is_none()
}

fn check_local_access(local: bool, os: HostOs) -> Result<(), BackendError> {
    if !local {
        return Err(BackendError::new(
            ErrorCode::Forbidden,
            "Local connections are turned on or off only in the desktop app on this machine.",
        )
        .with_reason("local_desktop_only"));
    }
    if os != HostOs::MacOs {
        return Err(BackendError::new(
            ErrorCode::Unsupported,
            "Local phone connections require macOS.",
        )
        .with_reason("macos_required"));
    }
    Ok(())
}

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
        api.method::<SettingsSet, _, _>(|m, ctx, params| async move {
            if let Some(refused) = validate::set_refusal(params.key) {
                return Err(refused);
            }
            if params.key == SettingKey::ConnectionsAllowLocal {
                check_local_access(local_desktop(&ctx), host_os())?;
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

#[test]
fn local_phone_permission_requires_a_mac_and_its_own_desktop() {
    assert!(check_local_access(true, HostOs::MacOs).is_ok());
    assert_eq!(
        check_local_access(true, HostOs::Linux).unwrap_err().code,
        ErrorCode::Unsupported
    );
    for os in [HostOs::MacOs, HostOs::Linux] {
        assert_eq!(
            check_local_access(false, os).unwrap_err().code,
            ErrorCode::Forbidden
        );
    }
}
