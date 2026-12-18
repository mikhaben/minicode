use serde::{Deserialize, Serialize};

use minicode_kernel::Clock;
use minicode_platform::store::Store;

use super::Provider;
use super::error::AccountsError;
use super::records::{Fingerprint, Record};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct OpId(pub String);

impl OpId {
    pub(crate) fn new() -> OpId {
        OpId(uuid::Uuid::new_v4().to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OperationKind {
    Park,
    Activate,
    Move,
    Forget,
    AddToken,
    ReplaceToken,
    SignIn,
    Refresh,
    DataFolder,
}

impl OperationKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            OperationKind::Park => "park",
            OperationKind::Activate => "activate",
            OperationKind::Move => "move",
            OperationKind::Forget => "forget",
            OperationKind::AddToken => "addToken",
            OperationKind::ReplaceToken => "replaceToken",
            OperationKind::SignIn => "signIn",
            OperationKind::Refresh => "refresh",
            OperationKind::DataFolder => "dataFolder",
        }
    }

    pub(crate) fn parse(raw: &str) -> Option<OperationKind> {
        Some(match raw {
            "park" => OperationKind::Park,
            "activate" => OperationKind::Activate,
            "move" => OperationKind::Move,
            "forget" => OperationKind::Forget,
            "addToken" => OperationKind::AddToken,
            "replaceToken" => OperationKind::ReplaceToken,
            "signIn" => OperationKind::SignIn,
            "refresh" => OperationKind::Refresh,
            "dataFolder" => OperationKind::DataFolder,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OperationState {
    Pending,
    Applied,
}

impl OperationState {
    fn as_str(self) -> &'static str {
        match self {
            OperationState::Pending => "pending",
            OperationState::Applied => "applied",
        }
    }

    fn parse(raw: &str) -> Option<OperationState> {
        match raw {
            "pending" => Some(OperationState::Pending),
            "applied" => Some(OperationState::Applied),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct JournalPlace {
    pub place_id: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum JournalEntry {
    #[serde(rename_all = "camelCase")]
    Cleared {
        place_id: String,
        account_id: Option<String>,
        fingerprint: Fingerprint,
    },
    #[serde(rename_all = "camelCase")]
    Written {
        place_id: String,
        account_id: String,
        fingerprint: Fingerprint,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replaces: Option<Fingerprint>,
    },
    #[serde(rename_all = "camelCase")]
    Parked { account_id: String },
    #[serde(rename_all = "camelCase")]
    Refreshing {
        account_id: String,
        fingerprint: Fingerprint,
    },
    #[serde(rename_all = "camelCase")]
    Released {
        place_id: String,
        account_id: String,
        leaves_pool: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingOperation {
    pub op_id: OpId,
    pub kind: OperationKind,
    pub provider: Provider,
    pub state: OperationState,
    pub places: Vec<JournalPlace>,
    pub entries: Vec<JournalEntry>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl PendingOperation {
    pub(crate) fn involves(&self, record: &Record) -> bool {
        record.op_id.as_deref() == Some(self.op_id.0.as_str())
            || self.entries.iter().any(|entry| match entry {
                JournalEntry::Cleared {
                    account_id: Some(id),
                    ..
                }
                | JournalEntry::Written { account_id: id, .. }
                | JournalEntry::Refreshing { account_id: id, .. }
                | JournalEntry::Parked { account_id: id }
                | JournalEntry::Released { account_id: id, .. } => id == &record.id,
                JournalEntry::Cleared {
                    account_id: None, ..
                } => false,
            })
    }
}

#[derive(Clone)]
pub struct Journal {
    store: Store,
    clock: Clock,
}

impl Journal {
    pub fn new(store: Store, clock: Clock) -> Journal {
        Journal { store, clock }
    }

    pub(crate) async fn begin(
        &self,
        kind: OperationKind,
        provider: Provider,
        places: &[JournalPlace],
    ) -> Result<OpId, AccountsError> {
        let op = OpId::new();
        let places = encode("the places", places)?;
        let now = self.clock.now_ms();
        let id = op.0.clone();
        self.store
            .write(move |tx| {
                tx.execute(
                    "INSERT INTO account_operations \
                     (op_id, kind, provider, state, places, entries, created_at, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, '[]', ?6, ?6)",
                    rusqlite::params![
                        id,
                        kind.as_str(),
                        provider.as_str(),
                        OperationState::Pending.as_str(),
                        places,
                        now
                    ],
                )?;
                Ok(())
            })
            .await?;
        Ok(op)
    }

    pub(crate) async fn note(&self, op: &OpId, entry: JournalEntry) -> Result<(), AccountsError> {
        let entry = serde_json::to_value(&entry).map_err(|_| AccountsError::Encode {
            what: format!("a journal entry of operation {}", op.0),
        })?;
        let now = self.clock.now_ms();
        let id = op.0.clone();
        let found = self
            .store
            .write(move |tx| {
                let entries: Option<String> = rusqlite::OptionalExtension::optional(tx.query_row(
                    "SELECT entries FROM account_operations WHERE op_id = ?1",
                    [&id],
                    |row| row.get(0),
                ))?;
                let Some(entries) = entries else {
                    return Ok(Err(None));
                };
                let Ok(serde_json::Value::Array(mut list)) = serde_json::from_str(&entries) else {
                    return Ok(Err(Some(entries)));
                };
                list.push(entry);
                let encoded = serde_json::Value::Array(list).to_string();
                tx.execute(
                    "UPDATE account_operations SET entries = ?1, updated_at = ?2 WHERE op_id = ?3",
                    rusqlite::params![encoded, now, id],
                )?;
                Ok(Ok(()))
            })
            .await?;
        found.map_err(|malformed| AccountsError::MalformedJournal {
            op_id: op.0.clone(),
            detail: match malformed {
                None => "the row is gone".to_owned(),
                Some(_) => "its entries aren't a list".to_owned(),
            },
        })
    }

    pub(crate) async fn applied(&self, op: &OpId) -> Result<(), AccountsError> {
        let now = self.clock.now_ms();
        let id = op.0.clone();
        let changed = self
            .store
            .write(move |tx| {
                Ok(tx.execute(
                    "UPDATE account_operations SET state = ?1, updated_at = ?2 WHERE op_id = ?3",
                    rusqlite::params![OperationState::Applied.as_str(), now, id],
                )?)
            })
            .await?;
        if changed == 0 {
            return Err(AccountsError::MalformedJournal {
                op_id: op.0.clone(),
                detail: "the row is gone".to_owned(),
            });
        }
        Ok(())
    }

    pub(crate) async fn finish(&self, op: &OpId) -> Result<(), AccountsError> {
        let id = op.0.clone();
        self.store
            .write(move |tx| {
                tx.execute("DELETE FROM account_operations WHERE op_id = ?1", [&id])?;
                Ok(())
            })
            .await?;
        Ok(())
    }

    pub(crate) async fn pending(&self) -> Result<Vec<PendingOperation>, AccountsError> {
        let rows = self
            .store
            .read(|conn| {
                let mut statement = conn.prepare(
                    "SELECT op_id, kind, provider, state, places, entries, created_at, updated_at \
                     FROM account_operations ORDER BY created_at, op_id",
                )?;
                let rows = statement.query_map([], |row| {
                    Ok(RawRow {
                        op_id: row.get(0)?,
                        kind: row.get(1)?,
                        provider: row.get(2)?,
                        state: row.get(3)?,
                        places: row.get(4)?,
                        entries: row.get(5)?,
                        created_at: row.get(6)?,
                        updated_at: row.get(7)?,
                    })
                })?;
                let mut found = Vec::new();
                for row in rows {
                    found.push(row?);
                }
                Ok(found)
            })
            .await?;
        rows.into_iter().map(RawRow::decode).collect()
    }
}

struct RawRow {
    op_id: String,
    kind: String,
    provider: String,
    state: String,
    places: String,
    entries: String,
    created_at: i64,
    updated_at: i64,
}

impl RawRow {
    fn decode(self) -> Result<PendingOperation, AccountsError> {
        let malformed = |detail: &str| AccountsError::MalformedJournal {
            op_id: self.op_id.clone(),
            detail: detail.to_owned(),
        };
        let kind = OperationKind::parse(&self.kind).ok_or_else(|| malformed("unknown kind"))?;
        let provider =
            Provider::parse(&self.provider).ok_or_else(|| malformed("unknown provider"))?;
        let state = OperationState::parse(&self.state).ok_or_else(|| malformed("unknown state"))?;
        let places: Vec<JournalPlace> =
            serde_json::from_str(&self.places).map_err(|_| malformed("unreadable places"))?;
        let entries: Vec<JournalEntry> =
            serde_json::from_str(&self.entries).map_err(|_| malformed("unreadable entries"))?;
        Ok(PendingOperation {
            op_id: OpId(self.op_id),
            kind,
            provider,
            state,
            places,
            entries,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

fn encode<T: Serialize + ?Sized>(what: &str, value: &T) -> Result<String, AccountsError> {
    serde_json::to_string(value).map_err(|_| AccountsError::Encode {
        what: what.to_owned(),
    })
}
