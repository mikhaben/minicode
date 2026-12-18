use sha2::{Digest, Sha256};

use crate::api::{HarnessEvent, HarnessSignal, OBJECTIVES_REMOVED};

pub const UNKNOWN: &str = "unknown";

pub fn derived(delivered: Option<String>) -> Option<String> {
    delivered.map(|_| UNKNOWN.to_owned())
}

#[derive(Debug, Default)]
pub struct Objectives {
    delivered: Option<String>,
}

pub struct Delivery {
    pub text: String,
    hash: String,
}

impl Objectives {
    pub fn seeded(hash: Option<String>) -> Self {
        Self { delivered: hash }
    }

    pub fn change(&self, text: &str, block: Option<&str>) -> Option<Delivery> {
        if text.trim_start().starts_with('/') || (block.is_none() && self.delivered.is_none()) {
            return None;
        }
        let text = block.unwrap_or(OBJECTIVES_REMOVED);
        let hash = hex::encode(Sha256::digest(text.as_bytes()));
        if self.delivered.as_deref() == Some(hash.as_str()) {
            return None;
        }
        Some(Delivery {
            text: text.to_owned(),
            hash,
        })
    }

    pub fn accepted(&mut self, delivery: Delivery) -> HarnessSignal {
        self.delivered = Some(delivery.hash);
        self.signal()
    }

    pub fn clear(&mut self) -> Option<HarnessSignal> {
        self.delivered.take().map(|_| self.signal())
    }

    pub fn derive(&mut self) -> Option<HarnessSignal> {
        let next = derived(self.delivered.clone());
        if next == self.delivered {
            return None;
        }
        self.delivered = next;
        Some(self.signal())
    }

    fn signal(&self) -> HarnessSignal {
        HarnessSignal::Event(HarnessEvent::ObjectivesDelivered {
            hash: self.delivered.clone(),
        })
    }
}
