use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

pub const GATE_BUDGET: Duration = Duration::from_secs(5);

pub const GATE_TIMEOUT_S: u64 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchRule {
    Exact,
    ClaudeNormalized,
    PiNormalized,
    OpenCodeNormalized,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffHunk {
    pub old: Option<String>,
    pub new: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Written {
    Text { content: String, rule: PatchRule },
    Patch { patch: String, rule: PatchRule },
    TurnDiff { diff: String },
    DisplayDiff { diff: String },
    AcpDiff { diffs: Vec<DiffHunk> },
    Deleted,
    Nothing,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditReceipt {
    pub path: String,
    pub original: Option<String>,
    pub written: Written,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateCall {
    pub call_id: String,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallEnd {
    Denied,
    Failed,
}

#[async_trait]
pub trait EditGate: Send + Sync + fmt::Debug {
    async fn before(&self, call: GateCall);
    async fn granted(&self, call_id: &str);
    async fn after(&self, call_id: &str, receipts: Vec<EditReceipt>);
    async fn closed(&self, call_id: &str, end: CallEnd);
    async fn receipts(&self, receipts: Vec<EditReceipt>);
}

pub type EditGateSlot = Option<Arc<dyn EditGate>>;
