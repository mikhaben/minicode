use std::collections::BTreeMap;

use super::status_card::{CARD_ICON, CardTone, LINE_ICON, StatusCard, card_body, card_line};
use super::*;
use crate::composer::{brand_mark, brand_name, mono_mark};
use crate::usage_limit::unix_ms;
use minicode_app_client::rules::accounts::{
    AccountAction, TurnUsageLimit, account_action, turn_usage_limit, usage_limit_reset_line,
};

pub const LIMIT_CARD: &str = "feed-limit-card";
pub const OPEN_ACCOUNTS: &str = "Open Accounts";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LimitAccounts {
    pub names: BTreeMap<String, String>,
    pub signed_in: BTreeMap<HarnessId, String>,
}

impl LimitAccounts {
    pub fn owner(&self, harness: &HarnessId, account_id: Option<&str>) -> String {
        account_id
            .and_then(|id| self.names.get(id).cloned())
            .or_else(|| brand_name(harness).map(str::to_owned))
            .or_else(|| harness_title(harness).map(str::to_owned))
            .unwrap_or_else(|| harness.as_str().to_owned())
    }

    fn still_signed_in(&self, harness: &HarnessId, account_id: Option<&str>) -> bool {
        match (account_id, self.signed_in.get(harness)) {
            (Some(limited), Some(current)) => limited == current,
            _ => true,
        }
    }
}

pub fn owner_mark(harness: &HarnessId, side: Pixels, ink: gpui::Hsla) -> AnyElement {
    match brand_mark(harness) {
        Some(mark) => Icon::new(mark, side, ink).into_any_element(),
        None => mono_mark(harness, side, ink),
    }
}

pub(super) fn limit_line(owner: String, resets_at: Option<i64>, now: i64, clock: &Clock) -> String {
    match resets_at {
        Some(at) => format!(
            "{owner} \u{2022} {}",
            usage_limit_reset_line(at, now, clock.format, &clock.tz, clock.text.as_ref())
        ),
        None => owner,
    }
}

pub(super) struct Blocked {
    pub owner: String,
    pub action: Option<AccountAction>,
}

impl Transcript {
    pub(super) fn blocked(&self, turn: &AgentTurnView) -> Option<Blocked> {
        let quota = turn.user.as_ref()?.turn.as_ref()?.quota.as_ref()?;
        let reason = quota.account_block?;
        Some(Blocked {
            owner: self
                .limit_accounts
                .owner(&turn.harness, quota.account_id.as_deref()),
            action: account_action(turn.harness.as_str(), reason),
        })
    }

    pub fn set_limit_accounts(&mut self, accounts: LimitAccounts) -> bool {
        let changed = self.limit_accounts != accounts;
        self.limit_accounts = accounts;
        changed
    }

    pub fn limit_accounts(&self) -> &LimitAccounts {
        &self.limit_accounts
    }

    pub fn latest_agent_turn(&self) -> Option<&AgentTurnView> {
        self.turns().iter().rev().find_map(|turn| match turn {
            Turn::Agent(agent) => Some(agent.as_ref()),
            Turn::User(_) => None,
        })
    }

    pub(super) fn holds_the_session(
        &self,
        turn: &AgentTurnView,
        limit: &TurnUsageLimit,
        last: bool,
        now: i64,
    ) -> bool {
        last && self.limited
            && limit.resets_at.is_none_or(|at| at > now)
            && self.limited_harness == Some(turn.harness)
            && self
                .limit_accounts
                .still_signed_in(&turn.harness, limit.account_id.as_deref())
    }

    pub(super) fn limit_card(
        &self,
        turn: &AgentTurnView,
        last: bool,
        paint: &Paint,
    ) -> Option<AnyElement> {
        let limit = turn_usage_limit(turn)?;
        let theme = paint.theme;
        let now = unix_ms();
        let holds = self.holds_the_session(turn, &limit, last, now);
        let tone = if holds {
            CardTone::Needs
        } else {
            CardTone::Past
        };
        let owner = self
            .limit_accounts
            .owner(&turn.harness, limit.account_id.as_deref());
        let line = limit_line(owner, limit.resets_at, now, paint.clock);
        let title = limit.title();
        let drawn = || {
            let mark = owner_mark(&turn.harness, px(LINE_ICON), tone.line(theme));
            card_line(Some(mark), line.clone())
        };
        let action = paint
            .actions
            .open_accounts
            .clone()
            .filter(|_| holds)
            .map(|open| {
                card_button(
                    format!("{LIMIT_CARD}-accounts-{}", turn.id),
                    OPEN_ACCOUNTS,
                    HugeIcon::Users,
                    theme,
                    move |window, cx| open(window, cx),
                )
                .into_any_element()
            });
        let selector = format!("{LIMIT_CARD}-{}", turn.id);
        let words = limit
            .message
            .clone()
            .filter(|_| limit.resets_at.is_none())
            .map(|message| (message.text, paint.look.mono_family.clone()));
        let key = format!("{selector}-{}", if holds { "holds" } else { "past" });
        let card = StatusCard {
            toggle: format!("{LIMIT_CARD}-toggle-{}", turn.id),
            name: format!("{title}, {line}").into(),
            tone,
            mark: Icon::new(HugeIcon::Gauge, px(CARD_ICON), tone.ink(theme)).into_any_element(),
            title: title.into_any_element(),
            summary: Some(drawn()),
            body: card_body(&selector, Some(drawn()), words, action),
            open: self.phase_open.get(&key).copied().unwrap_or(holds),
            selector,
        };
        let toggle = paint.actions.toggle_phase.clone();
        let resume = paint
            .actions
            .continue_turn
            .clone()
            .filter(|_| last && !turn.auth_required)
            .filter(|_| {
                turn.limit.as_ref().is_none_or(|live| {
                    live.account_block.is_none() && crate::usage_limit::waiting(live, now)
                })
            })
            .map(|action| continue_button(&turn.id, action, None, theme).into_any_element());
        Some(
            card.draw_with_action(theme, resume, move |open, window, cx| {
                toggle(&key, open, window, cx);
            })
            .into_any_element(),
        )
    }
}
