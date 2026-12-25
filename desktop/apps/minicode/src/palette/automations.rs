use gpui::{Context, Entity, Subscription};
use minicode_app_client::rules::app_search as search;
use minicode_connection::leases::{Lease, Leases};
use minicode_connection::minicode_protocol::automations::AutomationsTopic;

use super::PaletteView;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutomationEntry {
    pub id: String,
    pub name: String,
    pub status: String,
}

pub(super) struct AutomationFeed {
    _lease: Lease,
    _observer: Subscription,
}

impl PaletteView {
    pub(super) fn follow_automations(&mut self, cx: &mut Context<Self>) -> AutomationFeed {
        let leases = Leases::<AutomationsTopic>::shared(cx);
        let machine = self.model.read(cx).machine.clone();
        let lease = leases.update(cx, |leases, cx| {
            leases.acquire(
                &machine.machines,
                &machine.id,
                String::new(),
                Default::default(),
                cx,
            )
        });
        let observer = cx.observe(&leases, |view, leases, cx| {
            view.take_automations(&leases, cx);
            view.refresh(cx);
        });
        self.take_automations(&leases, cx);
        AutomationFeed {
            _lease: lease,
            _observer: observer,
        }
    }

    fn take_automations(
        &mut self,
        leases: &Entity<Leases<AutomationsTopic>>,
        cx: &mut Context<Self>,
    ) {
        let machine = self.model.read(cx).machine.id.clone();
        let entries: Vec<AutomationEntry> = leases
            .read(cx)
            .state(&machine, "")
            .value()
            .into_iter()
            .flatten()
            .map(|automation| AutomationEntry {
                id: automation.definition.id.clone(),
                name: automation.definition.name.clone(),
                status: crate::automations::status_look(automation, cx).line,
            })
            .collect();
        if entries.is_empty() && self.scope == search::SearchScope::Automations {
            self.scope = search::SearchScope::All;
            self.header.update(cx, |header, cx| {
                header.scope = search::SearchScope::All;
                cx.notify();
            });
        }
        let has = !entries.is_empty();
        self.header.update(cx, |header, cx| {
            if header.automations != has {
                header.automations = has;
                cx.notify();
            }
        });
        self.model.update(cx, |model, _| {
            model.automations = std::sync::Arc::from(entries)
        });
    }
}
