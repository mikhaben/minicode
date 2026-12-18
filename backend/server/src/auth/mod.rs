mod devices;
mod pairing;
pub(crate) mod secrets;

pub(crate) use devices::{DEVICE_IDLE_MS, check_key, check_name};
pub use devices::{DeviceId, DeviceStore};
pub use pairing::PairingCodes;

use std::sync::Arc;

use futures::FutureExt;
use minicode_protocol::auth::AuthDevicesTopic;
use minicode_runtime::{Module, ModuleId, Registrar};

pub(crate) struct Auth {
    devices: Arc<DeviceStore>,
}

impl Auth {
    pub(crate) fn new(devices: Arc<DeviceStore>) -> Arc<Auth> {
        Arc::new(Auth { devices })
    }
}

pub const AUTH_SCHEMA: &str = include_str!("schema.sql");

impl Module for Auth {
    const ID: ModuleId = "auth";
    const SCHEMA: &'static str = AUTH_SCHEMA;

    fn api(api: &mut Registrar<Self>) {
        api.watch_topic::<AuthDevicesTopic, _, _>(|m, _ctx, _params| async move {
            m.devices.subscribe().await
        });
        api.job("device-expiry", |m, _ctx, stop| {
            async move { m.devices.expire_on_time(stop).await }.boxed()
        });
    }
}
