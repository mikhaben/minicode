use std::sync::Arc;
mod command;

use gpui::{App, Entity, Task};
use minicode_connection::link::{CommandError, ConnectInfoSource, LinkSubscription, MachineStatus};
use minicode_connection::machines::{Bridge, MachineId, Machines};
use minicode_connection::minicode_peer_store::ReservedEnvironment;
use minicode_connection::minicode_protocol::{Method, Topic};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    pub machines: Entity<Machines>,
    pub id: MachineId,
}

impl From<Machine> for (Entity<Machines>, MachineId) {
    fn from(machine: Machine) -> Self {
        (machine.machines, machine.id)
    }
}

impl Machine {
    pub fn local(
        machines: Entity<Machines>,
        source: Arc<dyn ConnectInfoSource>,
        cx: &mut App,
    ) -> Machine {
        let id = MachineId::local();
        machines.update(cx, |machines, cx| machines.connect(id.clone(), source, cx));
        Machine { machines, id }
    }

    pub fn bridged(&self, env: &str, cx: &mut App) -> Result<Machine, ReservedEnvironment> {
        let id = MachineId(env.to_owned());
        let bridge = Bridge {
            via: self.id.clone(),
            env: env.to_owned(),
        };
        self.machines
            .update(cx, |machines, cx| machines.bridge(id.clone(), bridge, cx))?;
        Ok(Machine {
            machines: self.machines.clone(),
            id,
        })
    }

    pub fn forget(&self, cx: &mut App) {
        let id = self.id.clone();
        self.machines
            .update(cx, |machines, cx| machines.disconnect(&id, cx));
    }

    pub fn reconnect(&self, cx: &App) {
        self.machines.read(cx).reconnect(&self.id);
    }

    pub fn status(&self, cx: &App) -> Option<MachineStatus> {
        self.machines.read(cx).status(&self.id).cloned()
    }

    pub fn checking(&self, cx: &App) -> bool {
        self.machines.read(cx).checking(&self.id)
    }

    pub fn request<M: Method>(
        &self,
        params: M::Params,
        cx: &App,
    ) -> Task<Result<M::Result, CommandError>> {
        self.machines.read(cx).request::<M>(&self.id, params, cx)
    }

    pub fn request_as<M: Method>(
        &self,
        params: M::Params,
        command_id: String,
        cx: &App,
    ) -> Task<Result<M::Result, CommandError>> {
        self.machines
            .read(cx)
            .request_as::<M>(&self.id, params, command_id, cx)
    }

    pub fn retry<M: Method>(
        &self,
        command_id: &str,
        cx: &App,
    ) -> Task<Result<M::Result, CommandError>> {
        self.machines.read(cx).retry::<M>(&self.id, command_id, cx)
    }

    pub fn discard(&self, command_id: &str, cx: &App) {
        self.machines.read(cx).discard(&self.id, command_id);
    }

    pub fn subscribe<T: Topic>(
        &self,
        params: T::Params,
        cx: &App,
    ) -> Result<LinkSubscription<T>, CommandError> {
        self.machines.read(cx).subscribe::<T>(&self.id, params)
    }

    pub fn subscribe_reopening<T: Topic>(
        &self,
        reopen: impl minicode_connection::link::Reopen<T>,
        cx: &App,
    ) -> Result<LinkSubscription<T>, CommandError> {
        self.machines
            .read(cx)
            .subscribe_reopening::<T>(&self.id, reopen)
    }
}
