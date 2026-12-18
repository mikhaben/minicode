use std::collections::HashSet;

use futures::future::LocalBoxFuture;
use minicode_protocol::notifications::{Notification, NotificationKind};
use minicode_protocol::settings::NotificationCategory;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Permission {
    Prompt,
    Granted,
    Denied,
    Unsupported,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlertToggles {
    pub attention: bool,
    pub finished: bool,
    pub automations: bool,
}

impl AlertToggles {
    pub const ALL: AlertToggles = AlertToggles {
        attention: true,
        finished: true,
        automations: true,
    };

    pub fn allows(self, key: AlertKey) -> bool {
        match key {
            AlertKey::Attention => self.attention,
            AlertKey::Finished => self.finished,
            AlertKey::Automations => self.automations,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AlertKey {
    Attention,
    Finished,
    Automations,
}

pub fn view_intent(mut row: Notification) -> Notification {
    if row.category == Some(NotificationCategory::Unknown) {
        row.category = None;
    }
    row
}

pub fn alert_class(
    kind: NotificationKind,
    category: Option<NotificationCategory>,
) -> Option<AlertKey> {
    match kind {
        NotificationKind::Approval | NotificationKind::Question => Some(AlertKey::Attention),
        NotificationKind::Finished
            if category == Some(NotificationCategory::AutomationFinished) =>
        {
            Some(AlertKey::Automations)
        }
        NotificationKind::Finished => Some(AlertKey::Finished),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShouldNotify {
    pub enabled: bool,
    pub permission: Permission,
    pub window_focused: bool,
    pub session_visible: bool,
    pub alerts: AlertToggles,
    pub kind: NotificationKind,
    pub category: Option<NotificationCategory>,
}

pub fn should_notify(input: ShouldNotify) -> bool {
    if !input.enabled || (input.window_focused && input.session_visible) {
        return false;
    }
    if alert_class(input.kind, input.category).is_some_and(|key| !input.alerts.allows(key)) {
        return false;
    }
    matches!(input.permission, Permission::Granted | Permission::Prompt)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Cue {
    TurnFinished,
    InboxUnseen,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subject {
    pub project_id: String,
    pub category: NotificationCategory,
    pub occurred_at: i64,
}

pub trait NotificationPresenter {
    fn allows(&self, subject: &Subject) -> bool;
    fn banner_allowed(&self, intent: &Notification) -> bool;
    fn banner<'a>(
        &'a self,
        intent: &'a Notification,
        identifier: &'a str,
    ) -> LocalBoxFuture<'a, Result<(), String>>;
    fn play_cue(&self, cue: Cue, subject: &Subject) -> bool;
}

fn fallback_category(kind: NotificationKind) -> NotificationCategory {
    match kind {
        NotificationKind::Reminder => NotificationCategory::Reminders,
        NotificationKind::Finished => NotificationCategory::AgentFinished,
        _ => NotificationCategory::AgentInput,
    }
}

fn preference_category(category: NotificationCategory) -> NotificationCategory {
    match category {
        NotificationCategory::AutomationFinished => NotificationCategory::AgentFinished,
        other => other,
    }
}

pub async fn present_notifications(
    batch: &[(Notification, String)],
    presenter: &dyn NotificationPresenter,
) {
    let mut played = HashSet::new();
    for (intent, identifier) in batch {
        let subject = intent.project_id.as_ref().map(|project_id| Subject {
            project_id: project_id.clone(),
            category: preference_category(
                intent
                    .category
                    .filter(|category| *category != NotificationCategory::Unknown)
                    .unwrap_or_else(|| fallback_category(intent.kind)),
            ),
            occurred_at: intent.created_at,
        });
        if subject
            .as_ref()
            .is_some_and(|subject| !presenter.allows(subject))
        {
            continue;
        }
        let shown =
            presenter.banner_allowed(intent) && presenter.banner(intent, identifier).await.is_ok();
        let cue = match intent.kind {
            NotificationKind::Finished => Some(Cue::TurnFinished),
            NotificationKind::Inbox => Some(Cue::InboxUnseen),
            _ => None,
        };
        if let (false, Some(cue), Some(subject)) = (shown, cue, &subject)
            && !played.contains(&cue)
            && presenter.play_cue(cue, subject)
        {
            played.insert(cue);
        }
    }
}
