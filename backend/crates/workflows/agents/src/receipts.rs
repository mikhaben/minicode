use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures::FutureExt;
use futures::future::{BoxFuture, Shared};
use rusqlite::{OptionalExtension, Transaction};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::contract::AgentFailure;
use crate::store::now_ms;
use minicode_platform::store::{Store, StoreError};
use minicode_protocol::agent::{AgentErrorCode, AgentReply};

pub(crate) fn signature(
    app: minicode_protocol::AppId,
    action: &str,
    input: &Map<String, Value>,
) -> String {
    let addressed = app == minicode_protocol::AppId::MINICODE && action == "sessions.send";
    digest(action, input, addressed)
}

fn digest(action: &str, input: &Map<String, Value>, addressed: bool) -> String {
    let mut call = Map::new();
    if addressed {
        call.insert("addressedDelivery".into(), Value::Bool(true));
    }
    call.insert("action".to_owned(), Value::String(action.to_owned()));
    call.insert("input".to_owned(), Value::Object(input.clone()));
    let canonical = canonical(&Value::Object(call));
    hex::encode(Sha256::digest(canonical.to_string().as_bytes()))
}

fn canonical(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(canonical).collect()),
        Value::Object(fields) => {
            let mut keys: Vec<&String> = fields.keys().collect();
            keys.sort();
            let mut sorted = Map::new();
            for key in keys {
                if let Some(item) = fields.get(key) {
                    sorted.insert(key.clone(), canonical(item));
                }
            }
            Value::Object(sorted)
        }
        other => other.clone(),
    }
}

type Key = (String, String);

struct Flight {
    signature: String,
    reply: Shared<BoxFuture<'static, AgentReply>>,
}

enum Reservation {
    Reserved,
    Found {
        signature: String,
        reply: Option<String>,
    },
}

pub(crate) struct AgentReceipts {
    store: Store,
    admission: tokio::sync::Mutex<()>,
    flights: Arc<Mutex<HashMap<Key, Flight>>>,
}

impl AgentReceipts {
    pub(crate) fn new(store: Store) -> AgentReceipts {
        AgentReceipts {
            store,
            admission: tokio::sync::Mutex::new(()),
            flights: Arc::default(),
        }
    }

    pub(crate) async fn run<F>(
        &self,
        session_id: &str,
        request_id: &str,
        signature: String,
        recheck: impl FnOnce() -> Result<(), AgentFailure>,
        effect: F,
    ) -> AgentReply
    where
        F: Future<Output = AgentReply> + Send + 'static,
    {
        let key = (session_id.to_owned(), request_id.to_owned());
        let admission = self.admission.lock().await;
        let running = self
            .flights()
            .get(&key)
            .map(|flight| (flight.signature == signature, flight.reply.clone()));
        match running {
            Some((false, _)) => return conflict(request_id),
            Some((true, joined)) => {
                drop(admission);
                return joined.await;
            }
            None => {}
        }
        let reserved = {
            let (session, request, signature) = (key.0.clone(), key.1.clone(), signature.clone());
            if let Err(failure) = recheck() {
                return failed(request_id, failure);
            }
            self.store
                .write(move |tx| reserve(tx, &session, &request, &signature))
                .await
        };
        match reserved {
            Err(error) => {
                return AgentReply::failure(
                    request_id,
                    AgentErrorCode::Blocked,
                    format!("cannot reserve the request: {error}"),
                    Some(serde_json::json!({ "reason": "receipt_unavailable" })),
                );
            }
            Ok(Reservation::Found {
                signature: stored, ..
            }) if stored != signature => {
                return conflict(request_id);
            }
            Ok(Reservation::Found {
                reply: Some(reply), ..
            }) => {
                return serde_json::from_str(&reply).unwrap_or_else(|error| {
                    uncertain(
                        request_id,
                        format!("The call ran; its recorded result does not decode: {error}"),
                    )
                });
            }
            Ok(Reservation::Found { reply: None, .. }) => {
                return uncertain(
                    request_id,
                    "The call may have run; its result was not recorded".to_owned(),
                );
            }
            Ok(Reservation::Reserved) => {}
        }
        let reply = {
            let mut flights = self.flights();
            let task = tokio::spawn(execute(
                self.store.clone(),
                Arc::clone(&self.flights),
                key.clone(),
                effect,
            ));
            let request = request_id.to_owned();
            let reply = async move {
                task.await.unwrap_or_else(|error| {
                    uncertain(
                        &request,
                        format!("The call may have run; it ended early: {error}"),
                    )
                })
            }
            .boxed()
            .shared();
            flights.insert(
                key,
                Flight {
                    signature,
                    reply: reply.clone(),
                },
            );
            reply
        };
        drop(admission);
        reply.await
    }

    pub(crate) async fn drain(&self) {
        let running: Vec<_> = self
            .flights()
            .values()
            .map(|flight| flight.reply.clone())
            .collect();
        futures::future::join_all(running).await;
    }

    fn flights(&self) -> MutexGuard<'_, HashMap<Key, Flight>> {
        lock(&self.flights)
    }
}

fn lock(flights: &Mutex<HashMap<Key, Flight>>) -> MutexGuard<'_, HashMap<Key, Flight>> {
    flights.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Landing {
    flights: Arc<Mutex<HashMap<Key, Flight>>>,
    key: Key,
}

impl Drop for Landing {
    fn drop(&mut self) {
        lock(&self.flights).remove(&self.key);
    }
}

async fn execute<F>(
    store: Store,
    flights: Arc<Mutex<HashMap<Key, Flight>>>,
    key: Key,
    effect: F,
) -> AgentReply
where
    F: Future<Output = AgentReply> + Send + 'static,
{
    let _landing = Landing {
        flights,
        key: key.clone(),
    };
    let reply = effect.await;
    let recorded = match serde_json::to_string(&reply) {
        Ok(json) => {
            let (session, request) = key.clone();
            store
                .write(move |tx| finish(tx, &session, &request, &json))
                .await
                .map_err(|error| error.to_string())
        }
        Err(error) => Err(error.to_string()),
    };
    match recorded {
        Ok(()) => reply,
        Err(error) => uncertain(
            &key.1,
            format!("The call ran; its result could not be recorded: {error}"),
        ),
    }
}

fn reserve(
    tx: &Transaction<'_>,
    session_id: &str,
    request_id: &str,
    signature: &str,
) -> Result<Reservation, StoreError> {
    let found = tx
        .prepare_cached(
            "SELECT signature, reply_json FROM agent_receipts
             WHERE session_id = ?1 AND request_id = ?2",
        )?
        .query_row([session_id, request_id], |row| {
            Ok(Reservation::Found {
                signature: row.get(0)?,
                reply: row.get(1)?,
            })
        })
        .optional()?;
    if let Some(found) = found {
        return Ok(found);
    }
    tx.prepare_cached(concat!(
        "INSERT INTO agent_receipts (session_id, request_id, signature, created_at) \
         VALUES (?1, ?2, ?3, ",
        now_ms!(),
        ")"
    ))?
    .execute([session_id, request_id, signature])?;
    Ok(Reservation::Reserved)
}

pub(crate) fn finish(
    tx: &Transaction<'_>,
    session_id: &str,
    request_id: &str,
    reply: &str,
) -> Result<(), StoreError> {
    tx.prepare_cached(
        "UPDATE agent_receipts SET reply_json = ?3 WHERE session_id = ?1 AND request_id = ?2",
    )?
    .execute([session_id, request_id, reply])?;
    Ok(())
}

fn conflict(request_id: &str) -> AgentReply {
    AgentReply::failure(
        request_id,
        AgentErrorCode::RequestConflict,
        "Request ID was already used with a different payload",
        None,
    )
}

fn uncertain(request_id: &str, message: String) -> AgentReply {
    AgentReply::failure(
        request_id,
        AgentErrorCode::Uncertain,
        format!(
            "{message}. Inspect the session and its queue for request {request_id} before sending again. Retry the original payload with the same --request-id."
        ),
        None,
    )
}

pub(crate) fn failed(request_id: &str, failure: AgentFailure) -> AgentReply {
    AgentReply::failure(request_id, failure.code, failure.message, failure.data)
}
