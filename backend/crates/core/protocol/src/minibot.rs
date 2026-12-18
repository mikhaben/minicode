//! MiniBot (D349, D350): the bot's profile per app and its home session, the one endless
//! conversation MiniBot keeps on a machine. Only app `minibot` may call these; another app is
//! refused `forbidden` with reason `minibot_app_only`. Every enum that can grow decodes an unknown
//! value as `unknown`.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

use super::sessions::RuntimeMode;
use super::traits::{Attrs, Method, Topic, TopicKind};
use super::{AppId, HarnessId};

/// The app MiniBot's clients state, the only one these methods serve.
pub const MINIBOT_APP: AppId = AppId::new("minibot");

/// The reason of the refusal of a caller of another app.
pub const MINIBOT_APP_ONLY: &str = "minibot_app_only";

/// How the bot words its replies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MinibotTone {
    Brief,
    Warm,
    Thorough,
    #[serde(other)]
    Unknown,
}

/// The bot as the user set it up; before the first change, the defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MinibotProfile {
    pub name: String,
    /// The face's shape id, opaque to the daemon.
    pub shape: String,
    /// `#RRGGBB`.
    pub color: String,
    pub tone: MinibotTone,
    /// The user's "Always keep in mind" text, which the instruction files carry; `""` when unset.
    /// The daemon always sends it.
    #[serde(default)]
    pub keep_in_mind: String,
    /// The agent a new side chat starts with; absent, it starts with the home session's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_chat_agent: Option<MinibotSideChatAgent>,
    /// The user finished onboarding.
    pub onboarded: bool,
    /// The home session; absent until `minibot.home.ensure` made one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<MinibotHome>,
    /// In ms since the Unix epoch; 0 before the first change.
    pub updated_at: i64,
}

/// The home session and the folder it works in, `<data dir>/minibot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MinibotHome {
    pub session_id: String,
    pub project_id: String,
    pub cwd: String,
}

/// The harness, model and model settings side chats start with instead of the home session's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MinibotSideChatAgent {
    pub harness: HarnessId,
    #[schemars(length(min = 1, max = 200))]
    pub model: String,
    /// At most 20 settings. Keys are letters and digits starting with a letter, at most 64
    /// characters; values are at most 128 characters.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(extend("maxProperties" = 20))]
    pub model_settings: BTreeMap<String, String>,
}

/// `minibot.home.ensure` params: the agent a new home session starts with. An existing home
/// keeps its own.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MinibotHomeEnsureParams {
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    pub harness: HarnessId,
    #[schemars(length(min = 1, max = 200))]
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_settings: Option<BTreeMap<String, String>>,
    pub runtime_mode: RuntimeMode,
}

/// `minibot.profile.update` params: each present field replaces the profile's; an absent one
/// stays.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MinibotProfileUpdateParams {
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    /// 1 to 64 characters, no control characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 1 to 32 of `a-z`, `0-9` and `-`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<String>,
    /// `#RRGGBB`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<MinibotTone>,
    /// At most 4,000 characters once trailing whitespace is trimmed, and no NUL; `""` clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_in_mind: Option<String>,
    /// `null` makes side chats start with the home session's agent again.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub side_chat_agent: Option<Option<MinibotSideChatAgent>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub onboarded: Option<bool>,
}

/// A field that is present, `null` included: `Some(None)` for `null`, `Some(Some(_))` for a value.
/// An absent field stays `None` through `#[serde(default)]`.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error> {
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MinibotProfileTopicParams {
    /// The app the call acts for; absent, the connection's own (D323).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
}

/// `minibot.home.ensure`: the app's home session, made on first call in `<data dir>/minibot`,
/// listed as a project of the app, titled with the bot's name and carrying its instruction files
/// (`AGENTS.md`, `CLAUDE.md`). Idempotent: a later call answers the same session, unarchives an
/// archived one and replaces a deleted one. Fails `bad_request` naming a field, `internal` naming
/// the folder or file it couldn't write, and as `sessions.create` does when that refuses.
pub struct MinibotHomeEnsure;

impl Method for MinibotHomeEnsure {
    const NAME: &'static str = "minibot.home.ensure";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = MinibotHomeEnsureParams;
    type Result = MinibotHome;
}

/// `minibot.profile.update`: changes the profile and answers it. A new name, tone or
/// `keepInMind` rewrites the instruction files; a new name or `onboarded: true` titles the home
/// session with the name. Fails `bad_request` naming the field, and `limit_exceeded` for a name
/// over `minibot_name_chars`, a shape over `minibot_shape_chars`, a `keepInMind` over
/// `minibot_keep_in_mind_chars`, or a `sideChatAgent` over `sessions.create`'s model limits.
pub struct MinibotProfileUpdate;

impl Method for MinibotProfileUpdate {
    const NAME: &'static str = "minibot.profile.update";
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = MinibotProfileUpdateParams;
    type Result = MinibotProfile;
}

/// `minibot.profile`: the app's profile, again after every change.
pub struct MinibotProfileTopic;

impl Topic for MinibotProfileTopic {
    const NAME: &'static str = "minibot.profile";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = MinibotProfileTopicParams;
    type Snapshot = MinibotProfile;
    type Event = MinibotProfile;
}
