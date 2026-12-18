use std::collections::{BTreeMap, BTreeSet};

use super::*;
use crate::transcript::LimitAccounts;
use crate::usage_limit::{LIMIT_REACHED, LimitOwner};
use minicode_app_client::accounts::login_provider;
use minicode_app_client::rules::accounts::{provider_logins_view, turn_usage_limit};
use minicode_app_client::rules::session_turns::Turn;
use minicode_connection::accounts::{AccountsSession, MemoryLedger, Scope};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_connection::minicode_protocol::accounts::AccountProvider;
use minicode_connection::minicode_protocol::sessions::{Block, Session, TurnQuota};

const DEFAULT_PLACE: &str = "default";

pub(super) struct LimitAccountsFeed {
    harnesses: BTreeSet<HarnessId>,
    accounts: Entity<AccountsSession>,
    _changed: Subscription,
}

fn account_provider(harness: &HarnessId) -> Option<AccountProvider> {
    match harness.as_str() {
        "claude" => Some(AccountProvider::Claude),
        "codex" => Some(AccountProvider::Codex),
        "antigravity" => Some(AccountProvider::Antigravity),
        "opencode" => Some(AccountProvider::Opencode),
        _ => None,
    }
}

fn last_quota(session: &Session) -> Option<&TurnQuota> {
    session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match block.as_ref() {
            Block::User(user) => user.turn.as_ref(),
            _ => None,
        })?
        .quota
        .as_ref()
}

impl SessionView {
    pub(super) fn sync_usage_limit_signal(&mut self, cx: &mut Context<Self>) {
        let Some(host) = self.live.value() else {
            return;
        };
        let limited = host.session.usage_limit.is_some();
        let prev = self.last_usage_limited;
        if prev == Some(limited) {
            return;
        }
        self.last_usage_limited = Some(limited);
        let had_turn_quota = host
            .session
            .blocks
            .iter()
            .rev()
            .find_map(|block| match block.as_ref() {
                Block::User(user) => user.turn.as_ref(),
                _ => None,
            })
            .is_some_and(|turn| turn.quota.is_some());
        if prev.is_some() || limited || had_turn_quota {
            cx.emit(SessionEvent::UsageLimitChanged(
                self.row_id.clone(),
                limited,
            ));
        }
    }

    pub(super) fn wake_for_limit(&mut self, cx: &mut Context<Self>) {
        let now = unix_ms();
        let until = |at: i64| Duration::from_millis((at - now) as u64);
        let session = self.live.value().map(|host| &host.session);
        let banner = session
            .and_then(|session| session.usage_limit.as_ref())
            .filter(|limit| waiting(limit, now))
            .and_then(|limit| limit.resets_at)
            .map(|at| TICK.min(until(at)));
        let card = session
            .and_then(last_quota)
            .and_then(|quota| quota.resets_at)
            .filter(|at| *at > now)
            .map(until);
        let wait = banner.into_iter().chain(card).min();
        self.limit_wake = wait.map(|wait| {
            cx.spawn(async move |view, cx| {
                cx.background_executor().timer(wait).await;
                let _ = view.update(cx, |view, cx| {
                    view.wake_for_limit(cx);
                    cx.notify();
                });
            })
        });
    }

    pub(super) fn follow_limit_accounts(&mut self, cx: &mut Context<Self>) {
        #[cfg(test)]
        gpui::frame_stats::add("limit turns visited", self.transcript.turns().len() as u32);
        let harnesses: BTreeSet<HarnessId> = self
            .transcript
            .turns()
            .iter()
            .filter_map(|turn| match turn {
                Turn::Agent(agent) => Some(agent),
                Turn::User(_) => None,
            })
            .filter(|agent| {
                agent
                    .user
                    .as_ref()
                    .and_then(|user| user.turn.as_ref())
                    .and_then(|turn| turn.quota.as_ref())
                    .is_some_and(|quota| quota.account_id.is_some())
            })
            .map(|agent| agent.harness)
            .filter(|harness| account_provider(harness).is_some())
            .collect();
        if harnesses.is_empty() {
            self.limit_accounts = None;
            return;
        }
        if self
            .limit_accounts
            .as_ref()
            .is_some_and(|feed| feed.harnesses == harnesses)
        {
            return;
        }
        let machine = self.machine.clone();
        let providers = harnesses.iter().filter_map(account_provider).collect();
        let accounts = cx.new(|cx| {
            AccountsSession::new(
                machine.machines.clone(),
                machine.id.clone(),
                Scope::Names { providers },
                crate::settings::accounts::WORDING,
                Box::new(MemoryLedger::default()),
                cx,
            )
        });
        let changed = cx.observe(&accounts, |view, _, cx| view.name_limit_accounts(cx));
        self.limit_accounts = Some(LimitAccountsFeed {
            harnesses,
            accounts,
            _changed: changed,
        });
        self.name_limit_accounts(cx);
    }

    fn name_limit_accounts(&mut self, cx: &mut Context<Self>) {
        let Some(feed) = &self.limit_accounts else {
            return;
        };
        let accounts = feed.accounts.read(cx);
        let mut names = BTreeMap::new();
        let mut signed_in = BTreeMap::new();
        for harness in &feed.harnesses {
            let Some(provider) = account_provider(harness) else {
                continue;
            };
            let Some(kind) = login_provider(provider) else {
                continue;
            };
            let view = provider_logins_view(
                kind,
                accounts.store().snapshot(provider),
                &HashMap::new(),
                &accounts.labels(provider, cx),
            );
            for login in &view.logins {
                names.insert(login.id.clone(), login.display_name(harness.as_str()));
            }
            if let Some(login) = view
                .places
                .iter()
                .find(|place| place.id == DEFAULT_PLACE)
                .and_then(|place| place.login.as_ref())
            {
                signed_in.insert(*harness, login.account_id.clone());
            }
        }
        if self
            .transcript
            .set_limit_accounts(LimitAccounts { names, signed_in })
        {
            cx.notify();
        }
    }

    fn limit_owner(&self, session: &Session) -> LimitOwner {
        let turn = self
            .transcript
            .latest_agent_turn()
            .filter(|_| last_quota(session).is_some());
        let harness = turn.map_or(session.harness, |turn| turn.harness);
        let account = last_quota(session).and_then(|quota| quota.account_id.as_deref());
        LimitOwner {
            harness,
            name: self.transcript.limit_accounts().owner(&harness, account),
            title: turn
                .and_then(turn_usage_limit)
                .map_or_else(|| LIMIT_REACHED.to_owned(), |limit| limit.title()),
        }
    }

    fn update_usage_limit(
        &mut self,
        dismiss: bool,
        resume_at_reset: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        let request = self.machine.request::<SessionsUsageLimitUpdate>(
            SessionUsageLimitUpdateParams {
                session_id: self.key.session_id.clone(),
                dismiss,
                resume_at_reset,
                resets_at: None,
                app: None,
            },
            cx,
        );
        cx.spawn(async move |view, cx| {
            if let Err(error) = request.await {
                let _ = view.update(cx, |view, cx| {
                    view.problem(format!("Updating the usage limit failed: {error}"), cx)
                });
            }
        })
        .detach();
    }

    fn resume_after_limit(&mut self, cx: &mut Context<Self>) {
        if self.composer.read(cx).is_busy() {
            return;
        }
        self.continue_turn(None, cx);
    }

    pub(super) fn render_limit(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let session = &self.live.value()?.session;
        let limit = session.usage_limit.as_ref()?;
        let view = cx.entity().downgrade();
        let resume = view.clone();
        let toggle = view.clone();
        Some(usage_limit_notice(
            theme,
            limit,
            &self.limit_owner(session),
            unix_ms(),
            &self.clock,
            LimitActions {
                resume: Rc::new(move |_, cx| {
                    let _ = resume.update(cx, |view, cx| view.resume_after_limit(cx));
                }),
                resume_at_reset: Rc::new(move |on, _, cx| {
                    let _ =
                        toggle.update(cx, |view, cx| view.update_usage_limit(false, Some(on), cx));
                }),
                dismiss: Rc::new(move |_, cx| {
                    let _ = view.update(cx, |view, cx| view.update_usage_limit(true, None, cx));
                }),
            },
        ))
    }
}
