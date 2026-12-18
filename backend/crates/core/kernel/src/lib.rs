pub mod build_order;
pub mod cause;
pub mod clock;
pub mod env;
pub mod error;
pub mod service_budget;
pub mod testing;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use futures::future::BoxFuture;

pub use cause::LogCause;
pub use clock::{Clock, ManualClock};
use error::BackendError;

pub fn js_space(c: char) -> bool {
    c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}')
}

pub fn js_trim(value: &str) -> &str {
    value.trim_matches(js_space)
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SessionId(pub String);

impl SessionId {
    pub fn new() -> Self {
        Self(uuid::Uuid::now_v7().to_string())
    }
}

impl Default for SessionId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClientId(pub String);

impl fmt::Display for ClientId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CommandId(pub String);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvMap(pub BTreeMap<OsString, OsString>);

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn now_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_millis()).unwrap_or(i64::MAX),
        Err(before) => -i64::try_from(before.duration().as_millis()).unwrap_or(i64::MAX),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitExceeded {
    pub name: &'static str,
    pub limit: u64,
    pub actual: u64,
}

impl fmt::Display for LimitExceeded {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}={}, asked for {}", self.name, self.limit, self.actual)
    }
}

impl std::error::Error for LimitExceeded {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub pgid: u32,
    pub started_at: String,
}

#[derive(Clone)]
pub struct GuardConfig {
    pub guard_exe: PathBuf,
    pub admission: Option<Arc<dyn SpawnAdmission>>,
}

impl fmt::Debug for GuardConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuardConfig")
            .field("guard_exe", &self.guard_exe)
            .field("admission", &self.admission.is_some())
            .finish()
    }
}

impl PartialEq for GuardConfig {
    fn eq(&self, other: &GuardConfig) -> bool {
        self.guard_exe == other.guard_exe
            && match (&self.admission, &other.admission) {
                (Some(left), Some(right)) => Arc::ptr_eq(left, right),
                (None, None) => true,
                _ => false,
            }
    }
}

impl Eq for GuardConfig {}

pub trait SpawnAdmission: Send + Sync {
    fn admit(&self, env: &EnvMap, cwd: &Path) -> Result<Box<dyn SpawnRetention>, BackendError>;
}

pub trait SpawnRetention: Send {
    fn started(&mut self, process: ProcessIdentity, stop: StopSpawn);
    fn exited(self: Box<Self>);
}

pub type StopSpawn = Arc<dyn Fn() -> BoxFuture<'static, Result<(), BackendError>> + Send + Sync>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_exceeded_names_limit_and_actual() {
        let err = LimitExceeded {
            name: "page_limit",
            limit: 1000,
            actual: 1500,
        };
        assert_eq!(err.to_string(), "page_limit=1000, asked for 1500");
    }
}
