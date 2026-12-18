//! The account pool's wire types (part 3 Phase 5, D66): accounts, places and the credential
//! manager's state. Behavior follows `MC/src/shared/contracts/backend/accounts.ts`; the shapes are
//! this protocol's own. Times are milliseconds since the Unix epoch. Every enum that can grow
//! decodes an unknown value as `unknown`. Methods and topics that carry these types are
//! registered by the tasks that serve them.
//!
//! The account operations (task 5.3) are local webview methods, never forwarded to a remote
//! environment, and plain requests rather than commands: each returns its authoritative result
//! (D81). The `accounts` topic carries a provider's snapshot and the credential manager's state.
//!
//! Usage and reset credits (task 5.5) are webview methods too: `usage.get` reads one source and
//! the `usage` topic shows its last completed read, which the daemon refreshes while the topic is
//! watched; `usage.codex.consumeResetCredit` replays a key's stored outcome (D71).
//!
//! Sign-in (multi-machine D09a) is the daemon's own OAuth flow into the pool:
//! `accounts.signin.start` answers at once with the sign-in's first progress, the
//! `accounts.signin {provider}` topic shows each later one, `accounts.signin.code` hands over a
//! pasted code and `accounts.signin.cancel` stops it.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::HarnessId;
use super::traits::{Attrs, Method, Topic, TopicKind};

/// A provider whose logins the pool parks and moves: Claude's and Codex's CLI logins, and
/// OpenCode Go API keys. `antigravity` only signs the machine's `agy` in through
/// `accounts.signin.*`; it has no pool, places or usage source of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AccountProvider {
    Claude,
    Codex,
    Opencode,
    Antigravity,
    #[serde(other)]
    Unknown,
}

/// Who a login belongs to, as far as its credentials say.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountIdentity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organization: Option<String>,
}

/// An OAuth login with a refresh chain, a pasted token without one, or an OpenCode API key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AccountKind {
    Oauth,
    Token,
    Key,
    #[serde(other)]
    Unknown,
}

/// Whether the pool's last refresh of a parked login is settled: `uncertain` when its outcome is
/// unknown, `reconnect` when a retry couldn't settle it and the user must sign in again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum AccountStatus {
    Ok,
    Uncertain,
    Reconnect,
    #[serde(other)]
    Unknown,
}

/// One account of the pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    pub id: String,
    pub provider: AccountProvider,
    pub kind: AccountKind,
    /// What makes two logins the same account: Claude `<account>/<organization>`, Codex
    /// `<account>/<user>`, a token `token:<id>`.
    pub identity_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<AccountIdentity>,
    /// The places that hold this login now.
    pub place_ids: Vec<String>,
    /// When it was parked; absent while a place holds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parked_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    pub created_at: i64,
    /// The pool holds its credential.
    pub pooled: bool,
    pub status: AccountStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refreshed_at: Option<i64>,
    /// An API key's last four characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_hint: Option<String>,
}

/// The login a place holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlaceLogin {
    pub kind: AccountKind,
    pub account_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
}

/// A folder a CLI reads its login from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountPlace {
    /// `default` for the native folder, `@pi` for pi's agent folder.
    pub id: String,
    pub provider: AccountProvider,
    pub path: String,
    pub native: bool,
    /// The daemon's own processes that run in it.
    pub live_sessions: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<PlaceLogin>,
    /// The CLI whose login the place holds.
    pub harness: HarnessId,
    pub label: String,
    /// A session can run in it.
    pub spawnable: bool,
    /// Why the place's login can't be read now, when it can't: OpenCode's place without OpenCode
    /// 2 or with a server that fails. Absent when it was read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<PlaceUnavailable>,
}

/// Why a place can't be read: `reason` is `not_installed`, `version_unsupported` or
/// `opencode_unavailable`; `message` says so for the user and names the program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PlaceUnavailable {
    pub reason: String,
    pub message: String,
}

/// Which daemon manages the machine's credentials (D66, D135).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ManagerState {
    /// This daemon holds the manager lock and is reconciling; mutations wait.
    Initializing,
    /// This daemon manages credentials.
    Managing,
    /// Another daemon holds the manager lock.
    ManagedElsewhere,
    /// No daemon manages them, and this one may not.
    Unmanaged,
    #[serde(other)]
    Unknown,
}

/// The credential manager as a snapshot shows it: the holder's namespace and pid when another
/// daemon manages and its lock file reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CredentialManagerView {
    pub status: ManagerState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
}

/// One provider's places and accounts, and who manages credentials (`MA/snapshot.ts:44-140`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountsSnapshot {
    pub places: Vec<AccountPlace>,
    pub accounts: Vec<AccountView>,
    pub manager: CredentialManagerView,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotation: Option<AccountRotationView>,
}

/// What an activate or move did: the login it parked to make room, and the backup of the place
/// it wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountMoveResult {
    #[serde(default)]
    pub displaced: Option<AccountView>,
    pub backup_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountsTopicParams {
    pub provider: AccountProvider,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountsActivateParams {
    pub provider: AccountProvider,
    pub account_id: String,
    pub place_id: String,
    /// Stop the daemon's own processes in the place first.
    #[serde(default)]
    pub force: bool,
    /// Leave them running on the login they started with; only a Claude setup token's
    /// assignment changes this way (D271).
    #[serde(default)]
    pub keep_running: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountsParkParams {
    pub provider: AccountProvider,
    pub place_id: String,
    #[serde(default)]
    pub force: bool,
    /// As in [`AccountsActivateParams::keep_running`].
    #[serde(default)]
    pub keep_running: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountsMoveParams {
    pub provider: AccountProvider,
    pub from_place_id: String,
    pub to_place_id: String,
    #[serde(default)]
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountsForgetParams {
    pub provider: AccountProvider,
    pub account_id: String,
}

/// A pasted token: printed without it (D137).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountsAddTokenParams {
    pub provider: AccountProvider,
    pub token: String,
}

impl fmt::Debug for AccountsAddTokenParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountsAddTokenParams")
            .field("provider", &self.provider)
            .finish_non_exhaustive()
    }
}

/// A replacement token for a token account: printed without it (D137).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountsReplaceTokenParams {
    pub provider: AccountProvider,
    pub account_id: String,
    pub token: String,
}

impl fmt::Debug for AccountsReplaceTokenParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountsReplaceTokenParams")
            .field("provider", &self.provider)
            .field("account_id", &self.account_id)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountsRevealTokenParams {
    pub provider: AccountProvider,
    pub account_id: String,
}

/// A token account's token, read back for its owner: printed without it (D137).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AccountsRevealedToken {
    pub token: String,
}

impl fmt::Debug for AccountsRevealedToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountsRevealedToken")
            .finish_non_exhaustive()
    }
}

/// A change done; the `accounts` topic carries the new state.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AccountsDone {}

macro_rules! account_method {
    ($marker:ident, $name:literal, $params:ty, $result:ty) => {
        pub struct $marker;

        impl Method for $marker {
            const NAME: &'static str = $name;
            const ATTRS: Attrs = Attrs::SHARED;
            type Params = $params;
            type Result = $result;
        }
    };
}

account_method!(
    AccountsActivate,
    "accounts.activate",
    AccountsActivateParams,
    AccountMoveResult
);
account_method!(
    AccountsPark,
    "accounts.park",
    AccountsParkParams,
    AccountView
);
account_method!(
    AccountsMove,
    "accounts.move",
    AccountsMoveParams,
    AccountMoveResult
);
account_method!(
    AccountsForget,
    "accounts.forget",
    AccountsForgetParams,
    AccountsDone
);
account_method!(
    AccountsAddToken,
    "accounts.addToken",
    AccountsAddTokenParams,
    AccountView
);
account_method!(
    AccountsReplaceToken,
    "accounts.replaceToken",
    AccountsReplaceTokenParams,
    AccountView
);
account_method!(
    AccountsRevealToken,
    "accounts.revealToken",
    AccountsRevealTokenParams,
    AccountsRevealedToken
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountsKeepAliveParams {
    pub provider: AccountProvider,
}

account_method!(
    AccountsKeepAlive,
    "accounts.keepAlive",
    AccountsKeepAliveParams,
    AccountsSnapshot
);

/// `accounts {provider}`: the provider's snapshot, again after each change to it.
pub struct AccountsTopic;

impl Topic for AccountsTopic {
    const NAME: &'static str = "accounts";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = AccountsTopicParams;
    type Snapshot = AccountsSnapshot;
    type Event = AccountsSnapshot;
}

/// Which pi login `usage.get` reads: pi's own names for its two entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub enum PiUsageProvider {
    #[serde(rename = "anthropic")]
    Anthropic,
    #[serde(rename = "openai-codex")]
    OpenaiCodex,
    #[serde(other, rename = "unknown")]
    Unknown,
}

/// Whose usage `usage.get` reads (task 5.5, D68: MC's `usage.claude`, `usage.codex`, `usage.pool`,
/// `usage.opencodeGo` and `usage.pi` in one method).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum UsageSource {
    /// The login a Claude or Codex place runs now: a Claude place's assigned token, else the login
    /// it holds. A Codex place is read through its CLI.
    #[serde(rename_all = "camelCase")]
    Place {
        provider: AccountProvider,
        place_id: String,
    },
    /// A pool account's own login; refused while a folder holds it, unless the folder is a Claude
    /// folder whose assigned token it runs instead.
    #[serde(rename_all = "camelCase")]
    Pool {
        provider: AccountProvider,
        account_id: String,
    },
    /// The OpenCode Go subscription of the key OpenCode is configured with.
    OpencodeGo,
    /// A login pi keeps in its own `auth.json`; read, never changed.
    Pi { provider: PiUsageProvider },
    #[serde(other)]
    Unknown,
}

/// What kind of limit a usage window is. A model's own weekly limit names its model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum LimitWindowKind {
    /// The rolling 5-hour window.
    Session,
    Weekly,
    /// A free plan's 30-day window.
    Monthly,
    /// A weekly limit of one model only, beside the all-models one.
    ModelWeekly,
    #[serde(other)]
    Unknown,
}

/// One usage window of a login. `kind` with `model` names it across reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LimitWindow {
    /// When this window was observed, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at: Option<i64>,
    pub kind: LimitWindowKind,
    /// The model a `modelWeekly` limit applies to, as the provider names it ("Fable").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// "5-hour", "Weekly", "Monthly", "Extra usage", or "<model> weekly".
    pub label: String,
    /// How much of the window is used, 0 to 100.
    pub used_percent: f64,
    pub window_minutes: u64,
    /// When the window resets, in milliseconds since the Unix epoch; absent until the window's
    /// first request starts it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
}

/// A limit reset the login was granted and can still use: a Codex reset credit or a free Claude
/// reset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageReset {
    /// What `usage.codex.consumeResetCredit` takes as `creditId`.
    pub id: String,
    pub title: String,
    /// Milliseconds since the Unix epoch; absent when it doesn't expire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    /// Why the reset can't be used right now, worded for the user ("Usable once you reach a limit
    /// it refills"); absent when it can be. A Claude reset the provider holds back has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable: Option<String>,
}

/// Why a usage read gave no usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum UsageFailureReason {
    /// No login to read with: the place holds none, the CLI says it isn't signed in, OpenCode
    /// holds no key, or the pool keeps no credential for the account.
    NotSignedIn,
    /// The provider refused the login (401), or it expired. The message carries the provider's
    /// own reason when it gave one.
    SignInExpired,
    /// The account's plan doesn't include the product: the OpenCode Go key has no Go
    /// subscription, or Codex names a Free, Go or guest plan with no Codex usage. The report keeps
    /// no windows.
    NoSubscription,
    /// The provider refused the usage read (403) without naming an account restriction; the
    /// message carries the provider's reason and the last windows stay beside it.
    Forbidden,
    /// The provider answered without usage for this login.
    NotReported,
    /// The provider answered with another error status.
    ProviderError,
    /// The provider couldn't be reached.
    Unreachable,
    /// The answer was longer than the read's limit, `response_bytes`.
    TooLarge,
    /// The answer couldn't be read as usage.
    UnexpectedResponse,
    /// The CLI that reads the place's usage failed.
    CliFailed,
    /// The CLI that reads the place's usage isn't installed.
    CliNotInstalled,
    /// The login changed while it was read.
    LoginChanged,
    /// The login's credentials or configuration can't be read.
    CredentialUnreadable,
    /// The provider paused the account's subscription until an unpaid invoice is paid: Claude's
    /// profile names a `past_due`, `unpaid` or `paused` subscription, or Claude refuses OAuth for
    /// a personal plan's organization, which Claude Code attributes to a payment past due. The
    /// report keeps no windows.
    SubscriptionPaused,
    /// The daemon couldn't complete the read; the message says why. A watched source shows it
    /// beside the last read's windows and their read time, or alone when there was none.
    ReadFailed,
    /// Someone must add credits or raise a spend cap before the account works again: Codex names
    /// depleted workspace credits or a reached spend cap. It doesn't reset by itself. The report
    /// keeps no windows.
    CreditsExhausted,
    /// The provider says the account's usage limit is reached although no window shows 100%;
    /// the windows and their reset times stay beside it.
    UsageLimited,
    /// The provider names a restriction on the account itself: Claude's `billing_error`,
    /// `account_on_hold`, `verification_required` or `oauth_org_not_allowed`, or an OpenCode
    /// request its upstream provider blocked. The last good read's windows stay in the report,
    /// from `fetchedAt`; clients show the restriction instead of them.
    AccountRestricted,
    #[serde(other)]
    Unknown,
}

/// A failed read: its reason and a message for the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageFailure {
    pub reason: UsageFailureReason,
    pub message: String,
}

/// A login's usage as the daemon read it from its provider. A read that fails after a good one
/// of the same login keeps the good one's `windows`, `resets` and `fetchedAt`, with the failure
/// and `retryAt` beside them; a read that says the login has no usage to read keeps none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageReport {
    /// The windows in order: 5-hour, weekly, monthly, then each model's own weekly limit.
    pub windows: Vec<LimitWindow>,
    pub resets: Vec<UsageReset>,
    /// Why the last read gave no usage, when it didn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<UsageFailure>,
    /// When `windows` and `resets` were read, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched_at: Option<i64>,
    /// After a failed read: no read runs before this time, in milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_at: Option<i64>,
    /// The login the usage was read for; a Codex place's reset credit is bound to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_key: Option<String>,
}

/// A source's usage read: the provider's answer as the daemon read it. Pi's logins answer it too.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageFetch {
    pub usage: UsageReport,
}

/// What `usage.get` read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum UsageResult {
    Fetch(UsageFetch),
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageGetParams {
    pub source: UsageSource,
}

/// `usage {source}`: the source's last stored result, `null` before its first, then each read that
/// completes. While it has a subscriber the daemon reads the source again on its own (capability
/// `served-usage-v1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageTopicParams {
    pub source: UsageSource,
}

/// A reset credit to spend (`MA/actions.ts:75-116`): a Codex place's reset credit, or a Claude
/// place's free limit reset. `account_id` is the place whose login the credit belongs to. Printed
/// without the key or the credit (D137).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageConsumeResetCreditParams {
    /// The caller's key: a retry with the same key and parameters never spends a second credit.
    pub idempotency_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit_id: Option<String>,
    /// Whose place `accountId` is: Codex when absent, or Claude.
    #[serde(default = "codex_provider")]
    pub provider: AccountProvider,
    #[serde(default = "native_place")]
    pub account_id: String,
    /// The identity key of the login whose usage offered the credit; the place must still hold
    /// it. Absent means a place without a named login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_identity_key: Option<String>,
}

fn native_place() -> String {
    "default".to_owned()
}

fn codex_provider() -> AccountProvider {
    AccountProvider::Codex
}

impl fmt::Debug for UsageConsumeResetCreditParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UsageConsumeResetCreditParams")
            .field("provider", &self.provider)
            .field("account_id", &self.account_id)
            .finish_non_exhaustive()
    }
}

/// What spending a reset credit did, as the provider reports it. Nothing was spent unless it is
/// `reset`. Codex answers `reset`, `nothingToReset`, `noCredit` or `alreadyRedeemed`; Claude
/// answers `nothingToReset` when its reset only works at a usage limit the login isn't at,
/// `cooldown` while another reset of the account settles, `paused` or `expired` for a grant that
/// can't be used now, and `ineligible` for one no longer on offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ResetOutcome {
    Reset,
    NothingToReset,
    NoCredit,
    AlreadyRedeemed,
    Cooldown,
    Paused,
    Expired,
    Ineligible,
    #[serde(other)]
    Unknown,
}

/// How a sign-in reaches the provider's consent: a callback to a listener on the daemon's machine
/// (`loopback`), a code the user pastes back (`code`, Claude), or a code the user enters on the
/// provider's page (`device`, Codex).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SignInFlow {
    Loopback,
    Code,
    Device,
    #[serde(other)]
    Unknown,
}

/// Where a sign-in stands. `waiting` until the provider answers, `exchanging` while the code is
/// traded for tokens, `adopting` while the pool saves the login; then one of the final states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SignInState {
    Waiting,
    Exchanging,
    Adopting,
    Succeeded,
    Failed,
    Cancelled,
    Expired,
    #[serde(other)]
    Unknown,
}

/// `accounts.signin.start`. With `accountId`, the sign-in must be that account's login ("Sign in
/// again"); another identity fails `conflict` reason `identity_mismatch` before anything is
/// saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountsSignInStartParams {
    pub provider: AccountProvider,
    pub flow: SignInFlow,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
}

/// `accounts.signin.code`: the code the provider's page showed, as `<code>#<state>` or the whole
/// callback URL.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountsSignInCodeParams {
    pub signin_id: String,
    pub code: String,
}

/// Names the sign-in only: the code is a secret.
impl fmt::Debug for AccountsSignInCodeParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountsSignInCodeParams")
            .field("signin_id", &self.signin_id)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountsSignInCancelParams {
    pub signin_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountsSignInTopicParams {
    pub provider: AccountProvider,
}

/// One sign-in's progress. `url` is the page the user opens, `userCode` the code a device flow
/// shows, `expiresAt` when the sign-in gives up. A final `succeeded` names the pool account in
/// `accountId`; `reason` says why a sign-in failed, or `place_changed` when a login that was
/// active stayed parked because its folder now holds another one. `error` is a message for the
/// user, without links.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SignInProgress {
    pub signin_id: String,
    pub provider: AccountProvider,
    pub flow: SignInFlow,
    pub state: SignInState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

account_method!(UsageGet, "usage.get", UsageGetParams, UsageResult);
account_method!(
    UsageConsumeResetCredit,
    "usage.codex.consumeResetCredit",
    UsageConsumeResetCreditParams,
    ResetOutcome
);
account_method!(
    AccountsSignInStart,
    "accounts.signin.start",
    AccountsSignInStartParams,
    SignInProgress
);
account_method!(
    AccountsSignInCode,
    "accounts.signin.code",
    AccountsSignInCodeParams,
    SignInProgress
);
account_method!(
    AccountsSignInCancel,
    "accounts.signin.cancel",
    AccountsSignInCancelParams,
    SignInProgress
);

/// `usage {source}`.
pub struct UsageTopic;

impl Topic for UsageTopic {
    const NAME: &'static str = "usage";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = UsageTopicParams;
    type Snapshot = Option<UsageResult>;
    type Event = Option<UsageResult>;
}

/// `accounts.signin {provider}`: the provider's latest sign-in, `null` before any.
pub struct AccountsSignInTopic;

impl Topic for AccountsSignInTopic {
    const NAME: &'static str = "accounts.signin";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = AccountsSignInTopicParams;
    type Snapshot = Option<SignInProgress>;
    type Event = Option<SignInProgress>;
}

/// Daemon-owned account rotation controls. Each edit changes one field atomically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum AccountRotationSetParams {
    Provider {
        provider: AccountProvider,
        enabled: bool,
    },
    #[serde(rename_all = "camelCase")]
    Account {
        provider: AccountProvider,
        account_id: String,
        included: bool,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum AccountRotationState {
    #[default]
    Off,
    Observing,
    Waiting,
    Switching,
    Resuming,
    Blocked,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RotationBlocker {
    pub session_id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct AccountRotationView {
    pub enabled: bool,
    pub excluded_account_ids: Vec<String>,
    pub state: AccountRotationState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_account_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_resume_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_sessions: Vec<RotationBlocker>,
}

account_method!(
    AccountsRotationSet,
    "accounts.rotation.set",
    AccountRotationSetParams,
    AccountsSnapshot
);
