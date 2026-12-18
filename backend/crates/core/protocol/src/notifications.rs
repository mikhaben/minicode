//! Notifications (task 7.1, `MC/src/shared/contracts/backend/notifications.ts`): banners the
//! daemon keeps until a desktop shows them, and the clicks on them. Callable by the webview and
//! forwarded to a remote environment (D90), so one desktop shows a remote daemon's banners too.
//! Every enum that can grow decodes an unknown value as `unknown`; categories reuse the settings'
//! [`NotificationCategory`].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::common::AppId;
use super::settings::NotificationCategory;
use super::traits::{Attrs, Method, Topic, TopicKind};

/// What a banner is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum NotificationKind {
    Reminder,
    Approval,
    Question,
    Finished,
    Inbox,
    Account,
    #[serde(other)]
    Unknown,
}

impl NotificationKind {
    pub fn as_str(self) -> &'static str {
        match self {
            NotificationKind::Reminder => "reminder",
            NotificationKind::Approval => "approval",
            NotificationKind::Question => "question",
            NotificationKind::Finished => "finished",
            NotificationKind::Inbox => "inbox",
            NotificationKind::Account => "account",
            NotificationKind::Unknown => "unknown",
        }
    }

    pub fn parse(raw: &str) -> NotificationKind {
        match raw {
            "reminder" => NotificationKind::Reminder,
            "approval" => NotificationKind::Approval,
            "question" => NotificationKind::Question,
            "finished" => NotificationKind::Finished,
            "inbox" => NotificationKind::Inbox,
            "account" => NotificationKind::Account,
            _ => NotificationKind::Unknown,
        }
    }
}

/// One banner. Times are milliseconds since the Unix epoch: `acknowledged_at` once a desktop
/// claimed it to show, `opened_at` once clicked, `open_consumed_at` once a window acted on the
/// click.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Notification {
    pub id: String,
    pub kind: NotificationKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<NotificationCategory>,
    /// The session's display title, or what the banner is about.
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    pub created_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acknowledged_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opened_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_consumed_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NotificationsClaimParams {
    pub ids: Vec<String>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NotificationsOpenParams {
    pub id: String,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NotificationsConsumeOpenParams {
    pub ids: Vec<String>,
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// A click recorded; the `notifications` topic carries the new pending list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NotificationsOpened {}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct NotificationsTopicParams {
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `notifications.claim {ids}`: acknowledges and returns the banners this client shows. A desktop
/// that isn't the display owner, the most recently focused desktop subscribed to the topic, gets
/// none.
pub struct NotificationsClaim;

impl Method for NotificationsClaim {
    const NAME: &'static str = "notifications.claim";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = NotificationsClaimParams;
    type Result = Vec<Notification>;
}

/// `notifications.open {id}`: records the first click on a banner; an unknown id is `not_found`.
pub struct NotificationsOpen;

impl Method for NotificationsOpen {
    const NAME: &'static str = "notifications.open";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = NotificationsOpenParams;
    type Result = NotificationsOpened;
}

/// `notifications.consumeOpen {ids}`: the clicked banners a window acts on, each once.
pub struct NotificationsConsumeOpen;

impl Method for NotificationsConsumeOpen {
    const NAME: &'static str = "notifications.consumeOpen";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = NotificationsConsumeOpenParams;
    type Result = Vec<Notification>;
}

/// `notifications`: the pending banners, unclaimed or clicked and not yet acted on, oldest first;
/// the whole list again after each change.
pub struct NotificationsTopic;

impl Topic for NotificationsTopic {
    const NAME: &'static str = "notifications";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = NotificationsTopicParams;
    type Snapshot = Vec<Notification>;
    type Event = Vec<Notification>;
}
