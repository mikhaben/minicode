pub mod backups;
pub mod cli;
pub mod credits;
pub mod env;
pub(crate) mod error;
pub mod folders;
pub mod gate;
pub(crate) mod ghost;
pub(crate) mod heartbeat;
pub(crate) mod http;
pub(crate) mod identity;
pub mod journal;
pub mod leases;
pub mod manager;
pub(crate) mod meters;
pub mod notices;
pub mod oauth;
pub mod occupancy;
pub mod operations;
pub mod places;
mod provider_error;
pub mod reconcile;
pub(crate) mod records;
pub(crate) mod resets;
pub mod restore;
pub mod rotation;
pub mod signin;
pub(crate) mod slots;
pub(crate) mod snapshot;
pub mod store;
pub(crate) mod sweep;
#[cfg(test)]
mod tests;
pub(crate) mod topics;
pub mod usage;

use std::sync::{Arc, Mutex, PoisonError};

use futures::FutureExt;
use futures::future::BoxFuture;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::HarnessId;
use minicode_protocol::accounts::{
    AccountProvider, AccountsActivate, AccountsAddToken, AccountsDone, AccountsForget,
    AccountsMove, AccountsPark, AccountsReplaceToken, AccountsRevealToken, AccountsRevealedToken,
    AccountsTopic,
};
use minicode_runtime::settings::SettingsService;
use minicode_runtime::{Events, Module, ModuleId, Registrar, WorkKind};

use self::credits::ResetCredits;
use self::notices::Notices;
use self::oauth::Refresher;
use self::operations::{AccountOperations, Running};
use self::signin::SignInService;
use self::topics::AccountsTopicHandler;
use self::usage::UsageService;

pub(crate) const SCHEMA: &str = include_str!("schema.sql");

pub(crate) const WORK_ACCOUNT_OPERATION: WorkKind = WorkKind::new("accountOperation");

pub(crate) const WORK_ACCOUNT_REFRESH: WorkKind = WorkKind::new("accountRefresh");

pub(crate) const OPENCODE_KEYS_V1: &str = "opencode-keys-v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountsChanged {
    pub provider: HarnessId,
}

pub type AccountEvents = Events<AccountsChanged>;

pub struct Watcher {
    pub stop: CancellationToken,
    pub task: JoinHandle<()>,
}

pub struct AccountServices {
    pub ops: AccountOperations,
    pub refresher: Refresher,
    pub usage: UsageService,
    pub credits: ResetCredits,
    pub signin: SignInService,
    pub rotation: rotation::RotationService,
    pub settings: SettingsService,
    pub notices: Arc<Notices>,
    pub watchers: Vec<Watcher>,
}

pub struct AccountsModule {
    ops: AccountOperations,
    refresher: Refresher,
    usage: UsageService,
    credits: ResetCredits,
    signin: SignInService,
    rotation: rotation::RotationService,
    settings: SettingsService,
    events: AccountEvents,
    notices: Arc<Notices>,
    notice_events: Mutex<Option<broadcast::Receiver<AccountsChanged>>>,
    watchers: Mutex<Vec<Watcher>>,
}

impl AccountsModule {
    pub fn new(services: AccountServices, events: AccountEvents) -> Arc<AccountsModule> {
        services.ops.bind_usage(services.usage.clone());
        services.refresher.bind_usage(services.usage.ingress());
        Arc::new(AccountsModule {
            ops: services.ops,
            refresher: services.refresher,
            usage: services.usage,
            credits: services.credits,
            signin: services.signin,
            rotation: services.rotation,
            settings: services.settings,
            notice_events: Mutex::new(Some(events.subscribe())),
            events,
            notices: services.notices,
            watchers: Mutex::new(services.watchers),
        })
    }
}

pub(crate) use minicode_kernel::lock;

fn wire_provider(provider: AccountProvider) -> Result<Provider, BackendError> {
    Provider::from_wire(provider)
        .ok_or_else(|| BackendError::new(ErrorCode::BadRequest, "unknown account provider"))
}

fn running(force: bool, keep_running: bool) -> Running {
    if keep_running {
        Running::Keep
    } else {
        Running::stop_if(force)
    }
}

impl Module for AccountsModule {
    const ID: ModuleId = "accounts";
    const SCHEMA: &'static str = SCHEMA;

    fn api(api: &mut Registrar<Self>) {
        api.capability(OPENCODE_KEYS_V1);
        api.method::<minicode_protocol::accounts::AccountsRotationSet, _, _>(
            |m, _ctx, params| async move { m.rotation.set(params).await },
        );
        api.job("rotation", |m, _ctx, stop| {
            m.rotation.clone().run(stop).boxed()
        });
        api.method::<AccountsActivate, _, _>(|m, _ctx, p| async move {
            let provider = wire_provider(p.provider)?;
            Ok(m.ops
                .activate(
                    provider,
                    p.account_id,
                    p.place_id,
                    running(p.force, p.keep_running),
                )
                .await?)
        });
        api.method::<AccountsPark, _, _>(|m, _ctx, p| async move {
            Ok(m.ops
                .park(
                    wire_provider(p.provider)?,
                    p.place_id,
                    running(p.force, p.keep_running),
                )
                .await?)
        });
        api.method::<AccountsMove, _, _>(|m, _ctx, p| async move {
            let provider = wire_provider(p.provider)?;
            Ok(m.ops
                .move_login(provider, p.from_place_id, p.to_place_id, p.force)
                .await?)
        });
        api.method::<AccountsForget, _, _>(|m, _ctx, p| async move {
            m.ops
                .forget(wire_provider(p.provider)?, p.account_id)
                .await?;
            Ok(AccountsDone {})
        });
        api.method::<AccountsAddToken, _, _>(|m, _ctx, p| async move {
            Ok(m.ops.add_token(wire_provider(p.provider)?, p.token).await?)
        });
        api.method::<AccountsReplaceToken, _, _>(|m, _ctx, p| async move {
            let provider = wire_provider(p.provider)?;
            Ok(m.ops.replace_token(provider, p.account_id, p.token).await?)
        });
        api.method::<AccountsRevealToken, _, _>(|m, _ctx, p| async move {
            let provider = wire_provider(p.provider)?;
            Ok(AccountsRevealedToken {
                token: m.ops.reveal_token(provider, p.account_id).await?,
            })
        });
        api.topic::<AccountsTopic>(|m| {
            Arc::new(AccountsTopicHandler {
                ops: m.ops.clone(),
                events: m.events.clone(),
            })
        });
        oauth::keep_alive_api(api);
        usage::usage_api(api);
        credits::credits_api(api);
        signin::signin_api(api);
        folders::folders_api(api);
        api.job("heartbeat", |m, ctx, stop| {
            heartbeat::run(m.refresher.clone(), ctx.namespace, ctx.desktops, stop).boxed()
        });
        api.job("notices", |m, _ctx, stop| {
            async move {
                let events = m
                    .notice_events
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                if let Some(events) = events {
                    Arc::clone(&m.notices)
                        .follow(m.ops.clone(), events, stop)
                        .await;
                }
            }
            .boxed()
        });
    }

    fn stop(&self) -> BoxFuture<'_, ()> {
        async move {
            self.signin.stop().await;
            self.usage.stop().await;
            self.credits.stop().await;
            let watchers =
                std::mem::take(&mut *self.watchers.lock().unwrap_or_else(PoisonError::into_inner));
            for watcher in &watchers {
                watcher.stop.cancel();
            }
            for watcher in watchers {
                let _ = watcher.task.await;
            }
        }
        .boxed()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    Claude,
    Codex,
    Opencode,
    Antigravity,
}

impl Provider {
    pub(crate) const ALL: [Provider; 4] = [
        Provider::Claude,
        Provider::Codex,
        Provider::Opencode,
        Provider::Antigravity,
    ];

    pub(crate) const OAUTH: [Provider; 3] =
        [Provider::Claude, Provider::Codex, Provider::Antigravity];

    pub(crate) fn title(self) -> &'static str {
        match self {
            Provider::Claude => "Claude",
            Provider::Codex => "Codex",
            Provider::Opencode => "OpenCode",
            Provider::Antigravity => "Google",
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::Opencode => "opencode",
            Provider::Antigravity => "antigravity",
        }
    }

    pub(crate) fn harness(self) -> HarnessId {
        match self {
            Provider::Claude => HarnessId::new("claude"),
            Provider::Codex => HarnessId::new("codex"),
            Provider::Opencode => OPENCODE_GO.1,
            Provider::Antigravity => HarnessId::new("antigravity"),
        }
    }

    pub(crate) fn parse(raw: &str) -> Option<Provider> {
        match raw {
            "claude" => Some(Provider::Claude),
            "codex" => Some(Provider::Codex),
            "opencode" => Some(Provider::Opencode),
            "antigravity" => Some(Provider::Antigravity),
            _ => None,
        }
    }

    pub(crate) fn from_wire(provider: AccountProvider) -> Option<Provider> {
        match provider {
            AccountProvider::Claude => Some(Provider::Claude),
            AccountProvider::Codex => Some(Provider::Codex),
            AccountProvider::Opencode => Some(Provider::Opencode),
            AccountProvider::Antigravity => Some(Provider::Antigravity),
            AccountProvider::Unknown => None,
        }
    }
}

impl From<Provider> for AccountProvider {
    fn from(provider: Provider) -> AccountProvider {
        match provider {
            Provider::Claude => AccountProvider::Claude,
            Provider::Codex => AccountProvider::Codex,
            Provider::Opencode => AccountProvider::Opencode,
            Provider::Antigravity => AccountProvider::Antigravity,
        }
    }
}

pub(crate) const OPENCODE_GO: (&str, HarnessId) = ("OpenCode Go", HarnessId::new("opencode"));
