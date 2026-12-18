//! Names every domain shares on the wire.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The most bytes an open id holds: inline, so an id stays `Copy` (M10).
const ID_BYTES: usize = 15;

/// The pattern every open id matches.
const ID_PATTERN: &str = "^[a-z][a-z0-9-]*$";

/// Why a text is not an open id.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdError {
    #[error("an id is 1 to {ID_BYTES} bytes, asked for {0}")]
    Length(usize),
    #[error("an id starts with a-z and holds only a-z, 0-9 and '-'")]
    Malformed,
}

/// An open id's text: 1 to 15 bytes of `[a-z][a-z0-9-]*`, zero-padded, so two ids compare as their
/// texts do.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct InlineId {
    len: u8,
    bytes: [u8; ID_BYTES],
}

impl InlineId {
    /// `text` as an id; a malformed one fails the build where it is a constant.
    const fn new(text: &str) -> InlineId {
        match InlineId::check(text) {
            Ok(id) => id,
            Err(_) => panic!("an id is 1 to 15 bytes of [a-z][a-z0-9-]*"),
        }
    }

    const fn check(text: &str) -> Result<InlineId, IdError> {
        let source = text.as_bytes();
        if source.is_empty() || source.len() > ID_BYTES {
            return Err(IdError::Length(source.len()));
        }
        let mut bytes = [0; ID_BYTES];
        let mut index = 0;
        while index < source.len() {
            let byte = source[index];
            let allowed =
                byte.is_ascii_lowercase() || (index > 0 && (byte.is_ascii_digit() || byte == b'-'));
            if !allowed {
                return Err(IdError::Malformed);
            }
            bytes[index] = byte;
            index += 1;
        }
        Ok(InlineId {
            len: source.len() as u8,
            bytes,
        })
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }
}

impl PartialOrd for InlineId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for InlineId {
    fn cmp(&self, other: &Self) -> Ordering {
        self.bytes.cmp(&other.bytes)
    }
}

/// An open id type over [`InlineId`]: `Copy`, on the wire the string it holds, and an over-long
/// or malformed string fails to decode.
macro_rules! open_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(InlineId);

        impl $name {
            /// `text` as an id; a malformed one fails the build where it is a constant.
            pub const fn new(text: &str) -> $name {
                $name(InlineId::new(text))
            }

            pub fn as_str(&self) -> &str {
                self.0.as_str()
            }
        }

        impl FromStr for $name {
            type Err = IdError;

            fn from_str(text: &str) -> Result<$name, IdError> {
                InlineId::check(text).map($name)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({:?})", stringify!($name), self.as_str())
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<$name, D::Error> {
                let text = Cow::<'de, str>::deserialize(deserializer)?;
                text.parse().map_err(serde::de::Error::custom)
            }
        }

        impl JsonSchema for $name {
            fn inline_schema() -> bool {
                true
            }

            fn schema_name() -> Cow<'static, str> {
                stringify!($name).into()
            }

            fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
                json_schema!({
                    "type": "string",
                    "minLength": 1,
                    "maxLength": ID_BYTES,
                    "pattern": ID_PATTERN,
                })
            }
        }
    };
}

open_id! {
    /// A forge: a code host or tracker the inbox reads and pull requests go to (M10). Each forge
    /// provider defines its own; an id no forge registers is reported where it is used.
    ForgeId
}

open_id! {
    /// A harness: a coding-agent CLI an integration runs (D75, M10). Each integration defines its
    /// own; an id no integration registers is reported where it is used.
    HarnessId
}

open_id! {
    /// An app: the product a client is, such as `minicode` or `minibot` (D322). Each owns its
    /// sessions and their organization; an id needs no registration.
    AppId
}

impl AppId {
    pub const MINICODE: AppId = AppId::new("minicode");
}

/// What kind of client a connection says it is in its `hello`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum ClientKind {
    Desktop,
    Web,
    Mobile,
    Cli,
    /// The agent CLI, `minicode-cli`, which presents its turn's grant (D237).
    Agent,
    Bridge,
    #[serde(other)]
    Unknown,
}

impl ClientKind {
    /// Interactive clients that own editors and show the daemon's prompts (CH19).
    pub fn is_interactive(self) -> bool {
        matches!(self, ClientKind::Desktop | ClientKind::Web)
    }

    /// The UI clients, which state their app in `hello` (D323).
    pub fn states_app(self) -> bool {
        matches!(
            self,
            ClientKind::Desktop | ClientKind::Web | ClientKind::Mobile
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ClientKind::Desktop => "desktop",
            ClientKind::Web => "web",
            ClientKind::Mobile => "mobile",
            ClientKind::Cli => "cli",
            ClientKind::Agent => "agent",
            ClientKind::Bridge => "bridge",
            ClientKind::Unknown => "unknown",
        }
    }
}

/// A daemon's namespace (root §3.1): `prod` or `dev`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Namespace {
    Prod,
    Dev,
}

impl Namespace {
    pub fn as_str(self) -> &'static str {
        match self {
            Namespace::Prod => "prod",
            Namespace::Dev => "dev",
        }
    }
}
