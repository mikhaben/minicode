//! Frames, parts, binary frames, wire errors, schema export.
//!
//! Clients speak WebSocket at [`WS_PATH`]: JSON text frames ([`frames`]), split into [`parts`]
//! past [`MAX_FRAME_BYTES`], plus [`binary`] frames for terminal bytes. Every type here derives
//! `JsonSchema`, and [`schema`] exports the methods, topics and client requests the host lists.

pub mod accounts;
pub mod agent;
pub mod artifacts;
pub mod auth;
pub mod automations;
pub mod backend;
pub mod binary;
pub mod blobs;
pub mod checkpoints;
pub mod common;
pub mod context;
pub mod devices;
pub mod frames;
pub mod git;
pub mod history;
pub mod inbox;
pub mod jobs;
pub mod minibot;
pub mod monitor;
pub mod notifications;
pub mod organization;
pub mod parts;
pub mod plugins;
pub mod presentation;
pub mod projects;
pub mod providers;
pub mod push;
pub mod relay;
pub mod remote;
pub mod remote_agents;
pub mod schema;
pub mod search;
pub mod session_notes;
pub mod sessions;
pub mod settings;
pub mod terminals;
pub mod text_runs;
pub mod traits;
pub mod visuals;
pub mod workspace;
pub mod worktrees;

pub use common::{AppId, ClientKind, ForgeId, HarnessId, Namespace};
pub use frames::{
    BuildStamp, ByeReason, ClientFrame, EndReason, Hello, HelloClient, Outcome, Part, ServerFrame,
    Welcome,
};
pub use traits::{Attrs, ClientRequestKind, Method, Topic, TopicKind, Wire};

/// The schema's name for [`minicode_kernel::error::BackendError`].
pub use minicode_kernel::error::BackendError as WireError;
pub use minicode_kernel::error::{ErrorCode, LimitInfo};

/// The protocol generation this build speaks. A `hello` of another generation gets
/// `bye {reason: "protocol_mismatch", supported: [7]}`; a breaking change bumps it (D63).
pub const PROTOCOL_GENERATION: u32 = 7;

/// The one WebSocket path both listeners serve (root §3.2).
pub const WS_PATH: &str = "/ws";

/// A server frame whose JSON is longer than this many bytes travels as `part` frames, each
/// carrying at most this many bytes of it. The product's value (`MC/host/server/subscriptions.ts:6`).
pub const MAX_FRAME_BYTES: usize = 4 * 1024 * 1024;

/// The server capability and the hello feature of multiplexed parts (D208): a server that
/// advertises it sends every `part` with its `id` to a client whose `hello` names it, and starts
/// every `res`, `snap` and `evt` frame with `{"t":"<kind>","id":<id>`. The gateway forwards to
/// another environment only when both ends speak it.
pub const GATEWAY_STREAM: &str = "gateway-stream-v1";

/// D327: a client whose `hello` names it answers `editorPreflight`, so a destructive change asks
/// it about unsaved editors; a client that doesn't is never asked.
pub const EDITOR_PREFLIGHT_FEATURE: &str = "editor-preflight-v1";

/// D327: a client whose `hello` names it answers `ssh.prompt`: it gets its own SSH setups'
/// prompts, and as the focused one, the prompts no caller can answer.
pub const SSH_PROMPT_FEATURE: &str = "ssh-prompt-v1";

/// CH22: outgoing text messages may use the bounded raw-deflate binary envelope.
pub const DEFLATE_TEXT: &str = "deflate-v1";

/// The loopback upgrade also admits a paired device by `Authorization: Bearer <deviceToken>` beside
/// `minicode.1`, without a ticket entry, so a paired client may skip `POST /auth/ticket`.
pub const DEVICE_UPGRADE: &str = "device-upgrade-v1";

/// CH23: session subscriptions may replace growing text blocks with UTF-16-addressed appends.
pub const SESSION_APPEND: &str = "session-append-v1";

/// D8 of `docs/plans/2026-11-15-connection-sync.md`: a value topic's `sub`, or a `req` for
/// `backend.describe` or `models.list`, may carry `have`. Only then do its snapshots and events,
/// or its result, carry `digest`, and an answer whose digest equals `have` comes as `unchanged`
/// with null data. Forwarded subscriptions and requests ignore `have`.
pub const VALUE_UNCHANGED: &str = "value-unchanged-v1";

/// What `minicode-host bridge` prints on stdout before the WebSocket stream starts (D99); the SSH
/// side reads up to it, because a login shell can print banners first.
pub const BRIDGE_READY_LINE: &[u8] = b"minicode-bridge-ready:1\n";

/// How the bridge's stderr starts when it had to start a detached daemon (D99); the SSH side
/// looks for it.
pub const BRIDGE_DETACHED_WARNING: &str =
    "minicode-host bridge: warning: no login service installed";

/// The reason of a call that crossed a link to a saved machine that is not connected.
pub const ENVIRONMENT_OFFLINE: &str = "environment_offline";

/// The reason of a call to an environment no saved machine serves.
pub const UNKNOWN_ENVIRONMENT: &str = "unknown_environment";

/// The reason of a call that would take a paired device past the machine it paired with: another
/// environment, this machine's SSH machines, or an automation of a project on one of them
/// (D03a of `minicode-frontend/docs/plans/2026-10-12-multi-machine_part-1.md`).
pub const DEVICE_DIRECT_ONLY: &str = "device_direct_only";

/// The refusal of such a call: `forbidden` with reason [`DEVICE_DIRECT_ONLY`].
pub fn device_direct_only() -> WireError {
    WireError::new(
        ErrorCode::Forbidden,
        "This device can reach only the machine it paired with. Pair it with that machine \
         directly.",
    )
    .with_reason(DEVICE_DIRECT_ONLY)
}
