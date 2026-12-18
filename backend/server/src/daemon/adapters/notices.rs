use minicode_kernel::LogCause;
use std::sync::Arc;

use futures::FutureExt;

use minicode_accounts::Provider;
use minicode_accounts::notices::{
    AccountNotice, NoticeSink, account_notice_id, failure_id, log_notice,
};
use minicode_kernel::Clock;
use minicode_notifications::service::{NewNotification, NotificationService};
use minicode_protocol::accounts::AccountStatus;
use minicode_protocol::notifications::NotificationKind;
use minicode_protocol::settings::NotificationCategory;

pub(crate) fn account_notice_sink(notifications: NotificationService, clock: Clock) -> NoticeSink {
    Arc::new(move |notice| {
        let notifications = notifications.clone();
        let new = banner(&notice, clock.now_ms());
        async move {
            if let Err(error) = notifications.notify(new).await {
                tracing::error!(
                    error_kind = %error.cause(),
                    event = "accounts.notice",
                    subsystem = "notifications",
                    outcome = "error",
                    "cannot store an account notification: {error}"
                );
                log_notice(&notice);
            }
        }
        .boxed()
    })
}

fn banner(notice: &AccountNotice, now: i64) -> NewNotification {
    let (id, title, body) = match notice {
        AccountNotice::Failed { detail, .. } => (
            format!("account-error:{}:{now}", failure_id(detail)),
            "Provider account needs attention".to_owned(),
            "An account operation failed. Open Provider accounts to inspect it.",
        ),
        AccountNotice::NeedsAttention {
            provider,
            account_id,
            status,
            refreshed_at,
        } => (
            format!(
                "account:{}",
                account_notice_id(*provider, account_id, *status, *refreshed_at)
            ),
            format!(
                "{} account needs attention",
                match provider {
                    Provider::Claude => "Claude",
                    Provider::Codex => "Codex",
                    Provider::Opencode => "OpenCode",
                    Provider::Antigravity => "Google",
                }
            ),
            if *status == AccountStatus::Reconnect {
                "Sign in again to reconnect this account."
            } else {
                "The login's refresh result is uncertain. Open Provider accounts to inspect it."
            },
        ),
    };
    NewNotification {
        id: Some(id),
        kind: NotificationKind::Account,
        session_id: None,
        project_id: None,
        category: NotificationCategory::AgentInput,
        title,
        body: Some(body.to_owned()),
        occurred_at: None,
        app: None,
    }
}
