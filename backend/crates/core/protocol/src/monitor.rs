//! Live machine load while a client watches the monitor.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::backend::NoParams;
use crate::{Attrs, Topic, TopicKind};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MachineStats {
    pub cpu: CpuStats,
    pub memory: MemoryStats,
    /// `None` when the home directory's filesystem cannot be read.
    #[serde(default)]
    pub disk: Option<DiskStats>,
    pub gpus: Vec<GpuStats>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CpuStats {
    pub model: String,
    pub cores: u32,
    /// Rounded percent of total CPU capacity.
    #[schemars(range(min = 0, max = 100))]
    pub usage_percent: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MemoryStats {
    pub used_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DiskStats {
    pub used_bytes: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GpuStats {
    pub name: String,
    #[serde(default)]
    #[schemars(range(min = 0, max = 100))]
    pub usage_percent: Option<u8>,
    #[serde(default)]
    pub memory_used_bytes: Option<u64>,
    #[serde(default)]
    pub memory_total_bytes: Option<u64>,
}

pub struct MonitorStatsTopic;

impl Topic for MonitorStatsTopic {
    const NAME: &'static str = "monitor.stats";
    const KIND: TopicKind = TopicKind::Value;
    const ATTRS: Attrs = Attrs::SHARED;
    type Params = NoParams;
    type Snapshot = Option<MachineStats>;
    type Event = Option<MachineStats>;
}
