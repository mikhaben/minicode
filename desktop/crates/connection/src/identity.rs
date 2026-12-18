use std::time::Duration;

use futures::future::{Either, join_all, select};
use gpui::{App, Entity, Task};
use minicode_protocol::auth::{AuthDevicesUpdate, DeviceIdentity, DeviceUpdateParams};

use crate::link::MachineStatus;
use crate::machines::{MachineId, Machines};
use crate::peers::Peer;

pub const IDENTITY_UPDATE_DEADLINE: Duration = Duration::from_millis(12_000);
pub const NO_ANSWER: &str = "didn't answer";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentityPush {
    pub machine: MachineId,
    pub device_id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentityFailure {
    pub machine: MachineId,
    pub name: String,
    pub message: String,
}

pub fn identity_pushes(peers: &[Peer], machines: &Machines) -> Vec<IdentityPush> {
    peers
        .iter()
        .filter(|peer| {
            matches!(
                machines.status(&peer.machine()),
                Some(MachineStatus::Open { .. })
            )
        })
        .map(|peer| IdentityPush {
            machine: peer.machine(),
            device_id: peer.device_id.clone(),
            name: peer.name.clone(),
        })
        .collect()
}

pub fn push_device_identity(
    machines: &Entity<Machines>,
    pushes: Vec<IdentityPush>,
    identity: &DeviceIdentity,
    cx: &App,
) -> Task<Vec<IdentityFailure>> {
    let sent: Vec<_> = pushes
        .into_iter()
        .map(|push| {
            let request = machines.read(cx).request::<AuthDevicesUpdate>(
                &push.machine,
                DeviceUpdateParams {
                    device_id: push.device_id.clone(),
                    name: Some(identity.name.clone()),
                    icon: identity.icon.clone(),
                },
                cx,
            );
            let deadline = cx.background_executor().timer(IDENTITY_UPDATE_DEADLINE);
            async move {
                let message = match select(request, deadline).await {
                    Either::Left((Ok(_), _)) => return None,
                    Either::Left((Err(error), _)) => error.to_string(),
                    Either::Right(_) => NO_ANSWER.to_owned(),
                };
                Some(IdentityFailure {
                    machine: push.machine,
                    name: push.name,
                    message,
                })
            }
        })
        .collect();
    cx.foreground_executor()
        .spawn(async move { join_all(sent).await.into_iter().flatten().collect() })
}
