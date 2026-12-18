use minicode_harness::api::accounts::*;
use minicode_harness::api::{Harness, HarnessDescriptor, HarnessError, OpenRequest, OpenedSession};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

pub(crate) type Sequence = Arc<Mutex<VecDeque<Credential>>>;

pub(crate) fn harness(native: Arc<dyn Harness>) -> (Arc<dyn Harness>, Sequence) {
    let sequence = Arc::new(Mutex::new(VecDeque::new()));
    (
        Arc::new(SequenceHarness {
            native,
            sequence: sequence.clone(),
        }),
        sequence,
    )
}

struct SequenceHarness {
    native: Arc<dyn Harness>,
    sequence: Sequence,
}

#[async_trait::async_trait]
impl Harness for SequenceHarness {
    fn descriptor(&self) -> &HarnessDescriptor {
        self.native.descriptor()
    }
    fn login_slot(&self, context: SlotContext) -> Option<Box<dyn LoginSlot>> {
        Some(Box::new(SequenceSlot {
            inner: self.native.login_slot(context)?,
            sequence: self.sequence.clone(),
        }))
    }
    async fn open(&self, _: OpenRequest) -> Result<OpenedSession, HarnessError> {
        Err(HarnessError::Unsupported {
            operation: "a synthetic credential sequence",
        })
    }
}

struct SequenceSlot {
    inner: Box<dyn LoginSlot>,
    sequence: Sequence,
}

#[async_trait::async_trait]
impl LoginSlot for SequenceSlot {
    async fn read(&self) -> Result<Option<Credential>, SlotError> {
        let next = { self.sequence.lock().unwrap().pop_front() };
        if let Some(next) = next {
            self.inner.write(&next, None).await?;
        }
        let snapshot = self.inner.read().await?;
        let after = { self.sequence.lock().unwrap().front().cloned() };
        if let Some(after) = after {
            self.inner.write(&after, None).await?;
        }
        Ok(snapshot)
    }
    async fn write(
        &self,
        credential: &Credential,
        expected: Option<Option<&Credential>>,
    ) -> Result<(), SlotError> {
        self.inner.write(credential, expected).await
    }
    async fn clear(&self, expected: Option<&Credential>) -> Result<(), SlotError> {
        self.inner.clear(expected).await
    }
    async fn snapshot(&self) -> Result<Vec<(String, BackupFile)>, SlotError> {
        self.inner.snapshot().await
    }
    fn accepts(&self, credential: &Credential) -> bool {
        self.inner.accepts(credential)
    }
    async fn held_secrets(&self) -> Result<Option<[Option<String>; 2]>, SlotError> {
        self.inner.held_secrets().await
    }
    async fn unnamed_login(&self) -> Result<Option<UnnamedLogin>, SlotError> {
        self.inner.unnamed_login().await
    }
    async fn held_login(&self, now: i64) -> Result<HeldLogin, NoHeldLogin> {
        self.inner.held_login(now).await
    }
    async fn require_rotation_provenance(&self) -> Result<(), SlotError> {
        self.inner.require_rotation_provenance().await
    }
}
