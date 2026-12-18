use std::collections::HashSet;

use gpui::{App, Context, Entity, Subscription};
use minicode_app_client::rules::automation_mentions::{
    AutomationMention, automation_spans, outgoing_text, pick_automation, rank_automations,
};
use minicode_app_client::rules::file_mentions::Trigger;
use minicode_app_client::rules::skills::Token;
use minicode_connection::leases::{Lease, Leases};
use minicode_connection::minicode_protocol::automations::{Automation, AutomationsTopic};

use super::{ComposerMenus, MenusEvent};

#[derive(Default)]
pub(super) struct AutomationSource {
    feed: Option<(Entity<Leases<AutomationsTopic>>, Lease, Subscription)>,
    picks: Vec<AutomationMention>,
}

impl ComposerMenus {
    pub(super) fn follow_automations(&mut self, cx: &mut Context<Self>) {
        if self.automations.feed.is_some() {
            return;
        }
        let leases = Leases::<AutomationsTopic>::shared(cx);
        let lease = leases.update(cx, |leases, cx| {
            leases.acquire(
                &self.machine.machines,
                &self.machine.id,
                String::new(),
                Default::default(),
                cx,
            )
        });
        let observer = cx.observe(&leases, |menus, _, cx| {
            menus.clamp_active(cx);
            cx.notify();
        });
        self.automations.feed = Some((leases, lease, observer));
    }

    fn automation_rows(&self, cx: &App) -> Vec<Automation> {
        let Some((leases, _, _)) = &self.automations.feed else {
            return Vec::new();
        };
        leases
            .read(cx)
            .state(&self.machine.id, "")
            .value()
            .cloned()
            .unwrap_or_default()
    }

    pub fn ranked_automations(&self, cx: &App) -> Vec<Automation> {
        let Some(Trigger::Automation(token)) = self.shown() else {
            return Vec::new();
        };
        let rows = self.automation_rows(cx);
        rank_automations(&rows, |row| row.definition.name.as_str(), &token.query)
            .into_iter()
            .cloned()
            .collect()
    }

    pub(super) fn automation_token(&self, cx: &App) -> Option<&Token> {
        match self.shown() {
            Some(Trigger::Automation(token)) if !self.ranked_automations(cx).is_empty() => {
                Some(token)
            }
            _ => None,
        }
    }

    pub(super) fn pick_automation(&mut self, automation: Automation, cx: &mut Context<Self>) {
        let Some(token) = self.automation_token(cx).cloned() else {
            return;
        };
        self.dismissed = self.trigger.clone();
        let mention = AutomationMention {
            id: automation.definition.id,
            name: automation.definition.name,
        };
        let (text, caret) = pick_automation(&self.text, &token, &mention.name);
        self.automations.picks.push(mention);
        cx.emit(MenusEvent::Insert { text, caret });
        cx.notify();
    }

    pub fn automation_picks(&self) -> &[AutomationMention] {
        &self.automations.picks
    }

    pub fn restore_automation_picks(&mut self, picks: Vec<AutomationMention>) {
        self.automations.picks = picks;
    }

    pub(super) fn drop_absent_automation_picks(&mut self) {
        let present: HashSet<usize> = automation_spans(&self.text, &self.automations.picks)
            .into_iter()
            .map(|(_, index)| index)
            .collect();
        let mut index = 0;
        self.automations.picks.retain(|_| {
            let kept = present.contains(&index);
            index += 1;
            kept
        });
    }

    pub fn outgoing(&self, text: &str) -> String {
        self.with_mcp_context(&outgoing_text(text, &self.automations.picks))
    }
}
