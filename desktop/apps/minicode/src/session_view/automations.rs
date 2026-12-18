use super::*;
use minicode_connection::leases::{Lease, Leases};
use minicode_connection::minicode_protocol::automations::AutomationsTopic;
use std::collections::HashSet;

fn current(
    leases: &Leases<AutomationsTopic>,
    id: &minicode_connection::machines::MachineId,
) -> HashSet<String> {
    leases
        .state(id, "")
        .value()
        .into_iter()
        .flatten()
        .map(|row| row.definition.id.clone())
        .collect()
}

pub(super) struct Feed {
    pub(super) leases: Entity<Leases<AutomationsTopic>>,
    _lease: Lease,
    _observer: Subscription,
}

impl SessionView {
    pub(super) fn follow_automations(
        machine: &Machine,
        cx: &mut Context<Self>,
    ) -> (HashSet<String>, Feed) {
        let leases = Leases::<AutomationsTopic>::shared(cx);
        let lease = leases.update(cx, |leases, cx| {
            leases.acquire(
                &machine.machines,
                &machine.id,
                String::new(),
                Default::default(),
                cx,
            )
        });
        let ids = current(leases.read(cx), &machine.id);
        let id = machine.id.clone();
        let observer = cx.observe(&leases, move |view, leases, cx| {
            view.transcript
                .set_automation_ids(current(leases.read(cx), &id));
            cx.notify();
        });
        (
            ids,
            Feed {
                leases,
                _lease: lease,
                _observer: observer,
            },
        )
    }
}
