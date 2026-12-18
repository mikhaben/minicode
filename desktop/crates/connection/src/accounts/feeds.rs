use futures::future::join_all;
use gpui::Context;
use minicode_app_client::accounts::{Feed, FeedProblem, Op};
use minicode_app_client::rules::accounts as rules;
use minicode_client::Step;
use minicode_protocol::Topic;
use minicode_protocol::accounts::{
    AccountProvider, AccountsKeepAlive, AccountsKeepAliveParams, AccountsSignInTopic,
    AccountsSignInTopicParams, AccountsTopic, AccountsTopicParams, UsageGet, UsageGetParams,
    UsageResult, UsageSource, UsageTopic, UsageTopicParams,
};
use minicode_protocol::settings::{SettingsTopic, SettingsTopicParams};

use super::{AccountsSession, ReadCursor, Scope, source_account_place, source_provider};

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

impl AccountsSession {
    fn follow<T, V>(
        &mut self,
        feed: Feed,
        params: T::Params,
        mut apply: impl FnMut(&mut Self, V, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) where
        T: Topic<Snapshot = V, Event = V>,
        V: 'static,
    {
        let subscribed = self.machines.read(cx).subscribe::<T>(&self.machine, params);
        let mut subscription = match subscribed {
            Ok(subscription) => subscription,
            Err(error) => {
                self.store
                    .feed_failed(feed, FeedProblem::Unavailable(error.to_string()));
                return;
            }
        };
        let key = feed.clone();
        let task = cx.spawn(async move |session, cx| {
            while let Some(step) = subscription.next().await {
                let applied = session.update(cx, |session, cx| {
                    match step {
                        Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                            apply(session, data, cx)
                        }
                        Ok(Step::End { reason, .. }) => session
                            .store
                            .feed_failed(key.clone(), FeedProblem::Ended(reason.as_str().into())),
                        Err(error) => session
                            .store
                            .feed_failed(key.clone(), FeedProblem::Failed(error.to_string())),
                        Ok(_) => {}
                    }
                    cx.notify();
                });
                if applied.is_err() {
                    return;
                }
            }
        });
        self.feeds.insert(feed, task);
    }

    pub(super) fn follow_all(&mut self, cx: &mut Context<Self>) {
        match self.scope.clone() {
            Scope::Logins { providers } => {
                for provider in &providers {
                    self.follow_accounts(*provider, cx);
                    if *provider != AccountProvider::Opencode {
                        self.follow_sign_in(*provider, cx);
                    }
                }
                self.follow_labels(cx);
                self.sync_usage(cx);
            }
            Scope::Names { providers } => {
                for provider in providers {
                    self.follow_accounts(provider, cx);
                }
                self.follow_labels(cx);
            }
            Scope::Source(source) => {
                self.follow_usage(source.clone(), cx);
                if let Some(provider) = source_account_place(&source)
                    .map(|(provider, _)| provider)
                    .or_else(|| source_provider(&source))
                {
                    self.follow_accounts(provider, cx);
                    self.follow_labels(cx);
                }
            }
        }
    }

    fn follow_accounts(&mut self, provider: AccountProvider, cx: &mut Context<Self>) {
        self.follow::<AccountsTopic, _>(
            Feed::Accounts(provider),
            AccountsTopicParams { provider },
            move |session, snapshot, cx| session.receive_accounts(provider, snapshot, cx),
            cx,
        );
    }

    pub fn receive_accounts(
        &mut self,
        provider: AccountProvider,
        snapshot: minicode_protocol::accounts::AccountsSnapshot,
        cx: &mut Context<Self>,
    ) {
        self.flow.accounts_changed(&snapshot);
        self.store.receive_accounts(provider, snapshot);
        self.jobs.update(cx, |jobs, cx| {
            jobs.settle(
                provider,
                |op| matches!(op, Op::Rotation | Op::RotationLogin(_)),
                cx,
            )
        });
        self.sync_usage(cx);
        cx.notify();
    }

    fn follow_labels(&mut self, cx: &mut Context<Self>) {
        self.follow::<SettingsTopic, _>(
            Feed::Labels,
            SettingsTopicParams {},
            |session, state, cx| {
                session.store.receive_settings(
                    state.settings.accounts_labels,
                    state.settings.accounts_manage_credentials,
                );
                for provider in session.providers() {
                    session.jobs.update(cx, |jobs, cx| {
                        jobs.settle(
                            provider,
                            |op| matches!(op, Op::ManageCredentials | Op::Label(_)),
                            cx,
                        )
                    });
                }
            },
            cx,
        );
    }

    fn follow_sign_in(&mut self, provider: AccountProvider, cx: &mut Context<Self>) {
        self.follow::<AccountsSignInTopic, _>(
            Feed::SignIn(provider),
            AccountsSignInTopicParams { provider },
            move |session, progress, _| session.receive_sign_in(provider, progress),
            cx,
        );
    }

    fn follow_usage(&mut self, source: UsageSource, cx: &mut Context<Self>) {
        let key = rules::usage_source_key(&source);
        let mut cursor = ReadCursor::default();
        let read = source.clone();
        self.follow::<UsageTopic, _>(
            Feed::Usage(key.clone()),
            UsageTopicParams { source },
            move |session, result: Option<UsageResult>, _| {
                if let Some(UsageResult::Fetch(fetch)) = &result
                    && cursor.changed(&fetch.usage)
                {
                    session.acknowledge(&read, &fetch.usage);
                }
                session.store.receive_usage(&key, result);
            },
            cx,
        );
    }

    fn acknowledge(
        &mut self,
        source: &UsageSource,
        report: &minicode_protocol::accounts::UsageReport,
    ) {
        if let Err(error) = self.ledger.read_usage(source, report) {
            self.flow.error = Some(error);
        }
    }

    pub(super) fn sync_usage(&mut self, cx: &mut Context<Self>) {
        let Scope::Logins { providers } = &self.scope else {
            return;
        };
        let wanted = self.store.login_sources(providers);
        self.feeds.retain(|feed, _| match feed {
            Feed::Usage(key) => wanted.contains_key(key),
            _ => true,
        });
        self.store.usage.retain(|key, _| wanted.contains_key(key));
        for (key, source) in wanted {
            if !self.feeds.contains_key(&Feed::Usage(key)) {
                self.follow_usage(source, cx);
            }
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.flow.refreshing || self.flow.busy || !self.online {
            return;
        }
        self.flow.refreshing = true;
        self.flow.error = None;
        self.feeds.clear();
        self.follow_all(cx);
        let (providers, source_reads) = match &self.scope {
            Scope::Logins { providers } => (providers.clone(), Vec::new()),
            Scope::Names { .. } | Scope::Source(_) => (Vec::new(), self.refresh_reads(None, cx)),
        };
        let refreshes = providers
            .into_iter()
            .map(|provider| {
                let keep_alive = self.machines.read(cx).request::<AccountsKeepAlive>(
                    &self.machine,
                    AccountsKeepAliveParams { provider },
                    cx,
                );
                let (session, mut cx) = (cx.weak_entity(), cx.to_async());
                async move {
                    let snapshot = keep_alive.await;
                    let Ok(reads) = session.update(&mut cx, |session, cx| {
                        match snapshot {
                            Ok(snapshot) => {
                                session.flow.accounts_changed(&snapshot);
                                session.store.receive_accounts(provider, snapshot);
                            }
                            Err(error) => session.refresh_failed(error.to_string()),
                        }
                        session.sync_usage(cx);
                        let reads = session.refresh_reads(Some(provider), cx);
                        cx.notify();
                        reads
                    }) else {
                        return;
                    };
                    let (sources, reads): (Vec<_>, Vec<_>) = reads.into_iter().unzip();
                    let results = join_all(reads).await;
                    let _ = session.update(&mut cx, |session, cx| {
                        for (source, result) in sources.into_iter().zip(results) {
                            session.read_answered(&source, result);
                        }
                        cx.notify();
                    });
                }
            })
            .collect::<Vec<_>>();
        self.work = Some(cx.spawn(async move |session, cx| {
            join_all(refreshes).await;
            let (sources, reads): (Vec<_>, Vec<_>) = source_reads.into_iter().unzip();
            let results = join_all(reads).await;
            let _ = session.update(cx, |session, cx| {
                for (source, result) in sources.into_iter().zip(results) {
                    session.read_answered(&source, result);
                }
                session.flow.refreshing = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn refresh_failed(&mut self, message: String) {
        self.flow.refreshing = false;
        self.flow.error.get_or_insert(message);
    }

    fn refresh_reads(
        &mut self,
        provider: Option<AccountProvider>,
        cx: &mut Context<Self>,
    ) -> Vec<(
        UsageSource,
        gpui::Task<Result<UsageResult, crate::link::CommandError>>,
    )> {
        let sources = match &self.scope {
            Scope::Logins { .. } => self.store.refresh_sources(provider.as_slice()),
            Scope::Names { .. } => Vec::new(),
            Scope::Source(source) => vec![source.clone()],
        };
        sources
            .into_iter()
            .map(|source| {
                let read = self.machines.read(cx).request::<UsageGet>(
                    &self.machine,
                    UsageGetParams {
                        source: source.clone(),
                    },
                    cx,
                );
                (source, read)
            })
            .collect()
    }

    fn read_answered(
        &mut self,
        source: &UsageSource,
        result: Result<UsageResult, crate::link::CommandError>,
    ) {
        match result {
            Ok(UsageResult::Fetch(fetch)) => {
                self.acknowledge(source, &fetch.usage);
                self.store.receive_usage(
                    &rules::usage_source_key(source),
                    Some(UsageResult::Fetch(fetch)),
                );
            }
            Ok(UsageResult::Unknown) => self
                .store
                .receive_usage(&rules::usage_source_key(source), Some(UsageResult::Unknown)),
            Err(error) => self.refresh_failed(error.to_string()),
        }
    }
}
