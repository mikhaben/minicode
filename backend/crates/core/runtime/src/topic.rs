use std::future::Future;
use std::marker::PhantomData;
use std::sync::Arc;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use super::context::CallContext;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::binary::InputKind;
use minicode_protocol::{EndReason, Topic};

#[derive(Debug, Clone, PartialEq)]
pub struct TopicItem {
    pub data: TopicData,
    pub cursor: String,
}

#[derive(Debug, Clone)]
pub enum TopicData {
    Value(Value),
    Json(String),
}

impl From<Value> for TopicData {
    fn from(value: Value) -> TopicData {
        TopicData::Value(value)
    }
}

impl TopicData {
    pub fn to_value(&self) -> Value {
        match self {
            TopicData::Value(value) => value.clone(),
            TopicData::Json(text) => serde_json::from_str(text).unwrap_or(Value::Null),
        }
    }
}

impl PartialEq for TopicData {
    fn eq(&self, other: &TopicData) -> bool {
        match (self, other) {
            (TopicData::Value(a), TopicData::Value(b)) => a == b,
            (TopicData::Json(a), TopicData::Json(b)) if a == b => true,
            _ => self.to_value() == other.to_value(),
        }
    }
}

impl PartialEq<Value> for TopicData {
    fn eq(&self, other: &Value) -> bool {
        match self {
            TopicData::Value(value) => value == other,
            TopicData::Json(_) => self.to_value() == *other,
        }
    }
}

impl TopicItem {
    pub fn frame_text(&self, id: u64, snapshot: bool, cursor: &str, have: Option<&str>) -> String {
        #[derive(Serialize)]
        #[serde(tag = "t", rename_all = "lowercase")]
        enum Frame<'a> {
            Snap {
                id: u64,
                data: &'a Value,
                cursor: &'a str,
                #[serde(skip_serializing_if = "Option::is_none")]
                digest: Option<&'a str>,
                #[serde(skip_serializing_if = "Option::is_none")]
                unchanged: Option<bool>,
            },
            Evt {
                id: u64,
                data: &'a Value,
                cursor: &'a str,
                #[serde(skip_serializing_if = "Option::is_none")]
                digest: Option<&'a str>,
            },
        }
        let kind = if snapshot { "snap" } else { "evt" };
        let digest = have.map(|_| value_digest(self.data.to_value()));
        let unchanged = (snapshot && digest.is_some() && digest.as_deref() == have).then_some(true);
        let digest = digest.as_deref();
        match &self.data {
            TopicData::Value(data) => {
                let data = if unchanged.is_some() {
                    &Value::Null
                } else {
                    data
                };
                let frame = if snapshot {
                    Frame::Snap {
                        id,
                        data,
                        cursor,
                        digest,
                        unchanged,
                    }
                } else {
                    Frame::Evt {
                        id,
                        data,
                        cursor,
                        digest,
                    }
                };
                serde_json::to_string(&frame)
                    .expect("a topic item is plain data and always serializes")
            }
            TopicData::Json(data) => {
                let data = if unchanged.is_some() { "null" } else { data };
                let cursor = Value::from(cursor).to_string();
                let mut text = String::with_capacity(data.len() + cursor.len() + 96);
                text.push_str("{\"t\":\"");
                text.push_str(kind);
                text.push_str("\",\"id\":");
                text.push_str(&id.to_string());
                text.push_str(",\"data\":");
                text.push_str(data);
                text.push_str(",\"cursor\":");
                text.push_str(&cursor);
                if let Some(digest) = digest {
                    text.push_str(",\"digest\":");
                    text.push_str(&Value::from(digest).to_string());
                }
                if unchanged.is_some() {
                    text.push_str(",\"unchanged\":true");
                }
                text.push('}');
                text
            }
        }
    }
}

const DIGEST_CHARS: usize = 22;

pub fn digest<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    let mut digest = URL_SAFE_NO_PAD.encode(hasher.finalize());
    digest.truncate(DIGEST_CHARS);
    digest
}

pub fn canonical_json(mut value: Value) -> String {
    value.sort_all_objects();
    value.to_string()
}

pub fn value_digest(value: Value) -> String {
    digest([canonical_json(value).as_bytes()])
}

#[derive(Debug, Clone, PartialEq)]
pub enum TopicStep {
    Event(TopicItem),
    Bytes {
        offset: u64,
        bytes: Bytes,
    },
    Replay {
        bytes: Bytes,
    },
    End {
        reason: EndReason,
        resume_cursor: Option<String>,
    },
}

pub const STREAM_GAP: &str = "stream_gap";

pub fn stream_gap(message: impl Into<String>) -> BackendError {
    BackendError::new(ErrorCode::NotFound, message).with_reason(STREAM_GAP)
}

#[async_trait]
pub trait TopicHandler: Send + Sync {
    async fn open(
        &self,
        ctx: CallContext,
        params: Value,
        cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError>;
}

#[async_trait]
pub trait TopicStream: Send {
    async fn next(&mut self) -> Option<TopicStep>;

    fn input(&self) -> Option<Arc<dyn TopicInput>> {
        None
    }
}

pub trait TopicInput: Send + Sync {
    fn input(&self, bytes: Bytes, kind: InputKind) -> Result<(), BackendError>;

    fn refusal(&self, _error: &BackendError) -> Option<Value> {
        None
    }
}

pub fn topic_params<T: Topic>(params: Value) -> Result<T::Params, BackendError> {
    serde_path_to_error::deserialize(params).map_err(|error| {
        BackendError::new(
            ErrorCode::NotFound,
            format!("{} params at {}: {}", T::NAME, error.path(), error.inner()),
        )
    })
}

pub fn watch_stream(rx: watch::Receiver<TopicItem>) -> Box<dyn TopicStream> {
    Box::new(WatchStream { rx })
}

struct WatchStream {
    rx: watch::Receiver<TopicItem>,
}

#[async_trait]
impl TopicStream for WatchStream {
    async fn next(&mut self) -> Option<TopicStep> {
        self.rx.changed().await.ok()?;
        Some(TopicStep::Event(self.rx.borrow_and_update().clone()))
    }
}

pub(crate) struct WatchTopic<T, M, F> {
    pub module: Arc<M>,
    pub watch: F,
    pub topic: PhantomData<fn() -> T>,
}

#[async_trait]
impl<T, M, F, Fut> TopicHandler for WatchTopic<T, M, F>
where
    T: Topic,
    M: Send + Sync + 'static,
    F: Fn(Arc<M>, CallContext, T::Params) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<watch::Receiver<TopicItem>, BackendError>> + Send + 'static,
{
    async fn open(
        &self,
        ctx: CallContext,
        params: Value,
        _cursor: Option<String>,
    ) -> Result<(TopicItem, Box<dyn TopicStream>), BackendError> {
        let params = topic_params::<T>(params)?;
        let mut receiver = (self.watch)(Arc::clone(&self.module), ctx, params).await?;
        let first = receiver.borrow_and_update().clone();
        Ok((first, watch_stream(receiver)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(n: u32) -> TopicItem {
        TopicItem {
            data: Value::from(n).into(),
            cursor: format!("c{n}"),
        }
    }

    #[test]
    fn frame_text_is_the_protocol_frame() {
        use minicode_protocol::ServerFrame;
        let data =
            serde_json::json!({"kind": "delta", "text": "a \"quoted\" line\n", "n": [1, 2.5]});
        let cursor = "p:c\u{e9}\"\\".to_owned();
        for item in [
            TopicItem {
                data: data.clone().into(),
                cursor: "c".to_owned(),
            },
            TopicItem {
                data: TopicData::Json(data.to_string()),
                cursor: "c".to_owned(),
            },
        ] {
            for snapshot in [false, true] {
                let frame = if snapshot {
                    ServerFrame::Snap {
                        id: 7,
                        data: data.clone(),
                        cursor: cursor.clone(),
                        digest: None,
                        unchanged: None,
                    }
                } else {
                    ServerFrame::Evt {
                        id: 7,
                        data: data.clone(),
                        cursor: cursor.clone(),
                        digest: None,
                    }
                };
                assert_eq!(
                    item.frame_text(7, snapshot, &cursor, None),
                    serde_json::to_string(&frame).unwrap()
                );
            }
        }
    }

    #[test]
    fn frame_text_with_have_carries_the_key_order_free_digest_and_is_unchanged_only_on_a_matching_snapshot()
     {
        use minicode_protocol::ServerFrame;
        let data = serde_json::json!({"b": [1, {"d": 2, "c": "x"}], "a": null});
        let digest = value_digest(serde_json::json!({"a": null, "b": [1, {"c": "x", "d": 2}]}));
        assert_eq!(digest.len(), 22);
        for item in [
            TopicItem {
                data: data.clone().into(),
                cursor: "c".to_owned(),
            },
            TopicItem {
                data: TopicData::Json(data.to_string()),
                cursor: "c".to_owned(),
            },
        ] {
            for (snapshot, have, unchanged) in [
                (true, "", false),
                (true, digest.as_str(), true),
                (false, digest.as_str(), false),
            ] {
                let sent = if unchanged { Value::Null } else { data.clone() };
                let frame = if snapshot {
                    ServerFrame::Snap {
                        id: 7,
                        data: sent,
                        cursor: "c".to_owned(),
                        digest: Some(digest.clone()),
                        unchanged: unchanged.then_some(true),
                    }
                } else {
                    ServerFrame::Evt {
                        id: 7,
                        data: sent,
                        cursor: "c".to_owned(),
                        digest: Some(digest.clone()),
                    }
                };
                assert_eq!(
                    item.frame_text(7, snapshot, "c", Some(have)),
                    serde_json::to_string(&frame).unwrap()
                );
            }
        }
    }

    #[tokio::test]
    async fn watch_stream_skips_to_the_latest_value() {
        let (tx, mut rx) = watch::channel(item(0));
        rx.borrow_and_update();
        let mut stream = watch_stream(rx);
        for n in 1..=3 {
            tx.send_replace(item(n));
        }
        assert_eq!(stream.next().await, Some(TopicStep::Event(item(3))));
        drop(tx);
        assert_eq!(stream.next().await, None);
    }
}
