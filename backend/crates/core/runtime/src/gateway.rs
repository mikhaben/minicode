use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use serde_json::Value;
use tokio::sync::Notify;
use tokio::time::Instant;

use super::context::CallContext;
use super::registry::Admitted;
use super::topic::TopicInput;
use minicode_kernel::error::BackendError;
use minicode_protocol::{EndReason, Part};

#[async_trait]
pub trait Gateway: Send + Sync {
    async fn request(
        &self,
        env: &str,
        ctx: CallContext,
        method: &str,
        params: Value,
    ) -> Result<Admitted<Reply>, BackendError>;

    async fn subscribe(
        &self,
        env: &str,
        ctx: CallContext,
        topic: &str,
        params: Value,
        cursor: Option<String>,
    ) -> Result<Box<dyn RelayStream>, BackendError>;
}

pub enum Reply {
    Value(Value),
    Relay(Box<dyn RelayAnswer>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum RelayFrame {
    Text(String),
    Part(Part),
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
        error: Option<BackendError>,
    },
    Overflow {
        asked: usize,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Relayed {
    pub frame: RelayFrame,
    pub bytes: usize,
}

#[async_trait]
pub trait RelayAnswer: Send {
    async fn next(&mut self) -> Option<Result<RelayFrame, BackendError>>;
}

#[async_trait]
pub trait RelayStream: Send {
    async fn next(&mut self) -> Option<Relayed>;

    fn input(&self) -> Option<Arc<dyn TopicInput>> {
        None
    }

    fn budget(&self) -> Arc<dyn RelayBudget>;
}

pub trait RelayBudget: Send + Sync {
    fn transfer(&self, received: usize, queued: usize) -> Result<(), usize>;

    fn written(&self, bytes: usize);

    fn held_since(&self) -> Option<Instant>;

    fn hold_changed(&self) -> &Notify;
}
