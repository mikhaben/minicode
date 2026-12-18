use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use minicode_kernel::error::BackendError;
use minicode_kernel::{Clock, LimitExceeded};
use sha2::{Digest, Sha256};

pub(crate) struct SecretPolicy {
    pub ttl_ms: i64,
    pub outstanding: usize,
    pub limit_name: &'static str,
    pub full_message: &'static str,
}

pub(crate) type Issued<V> = HashMap<[u8; 32], (i64, V)>;

pub(crate) struct SecretStore<V> {
    clock: Clock,
    policy: SecretPolicy,
    issued: Mutex<Issued<V>>,
}

impl<V> SecretStore<V> {
    pub(crate) fn new(clock: Clock, policy: SecretPolicy) -> Self {
        Self {
            clock,
            policy,
            issued: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Issued<V>> {
        self.issued.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn mint(&self, value: V) -> Result<(String, i64), BackendError> {
        let now = self.clock.now_ms();
        let expires_at = now + self.policy.ttl_ms;
        let secret = URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>());
        let mut issued = self.lock();
        issued.retain(|_, (expiry, _)| *expiry > now);
        if issued.len() >= self.policy.outstanding {
            return Err(BackendError::limit(
                LimitExceeded {
                    name: self.policy.limit_name,
                    limit: self.policy.outstanding as u64,
                    actual: issued.len() as u64 + 1,
                },
                self.policy.full_message,
            ));
        }
        issued.insert(digest(&secret), (expires_at, value));
        Ok((secret, expires_at))
    }

    pub(crate) fn redeem(&self, secret: &str) -> Option<V> {
        let now = self.clock.now_ms();
        self.lock()
            .remove(&digest(secret))
            .filter(|(expiry, _)| *expiry > now)
            .map(|(_, value)| value)
    }

    pub(crate) fn peek(&self, secret: &str) -> Option<V>
    where
        V: Clone,
    {
        self.lock()
            .get(&digest(secret))
            .filter(|(expiry, _)| *expiry > self.clock.now_ms())
            .map(|(_, value)| value.clone())
    }

    pub(crate) fn retain_values(&self, mut keep: impl FnMut(&V) -> bool) {
        self.lock().retain(|_, (_, value)| keep(value));
    }
}

fn digest(secret: &str) -> [u8; 32] {
    Sha256::digest(secret.as_bytes()).into()
}
