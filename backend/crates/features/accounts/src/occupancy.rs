use minicode_kernel::LogCause;
use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use futures::future::join_all;

use super::env::AccountsEnv;
use super::error::{AccountsError, Refusal};
use super::leases::{AccountLeases, LeaseOccupant, plain, resolve};

#[derive(Clone)]
pub struct Occupancy {
    env: Arc<AccountsEnv>,
    leases: Arc<AccountLeases>,
}

impl Occupancy {
    pub fn new(env: Arc<AccountsEnv>, leases: Arc<AccountLeases>) -> Occupancy {
        Occupancy { env, leases }
    }

    pub(crate) fn leases(&self) -> &Arc<AccountLeases> {
        &self.leases
    }

    pub(crate) fn in_places(&self, paths: &[PathBuf]) -> Result<Vec<LeaseOccupant>, AccountsError> {
        let folders = paths
            .iter()
            .map(|path| canonical_folder(&self.env, path))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(self
            .leases
            .occupants()
            .into_iter()
            .filter(|occupant| folders.contains(&occupant.folder))
            .collect())
    }

    pub(crate) async fn stop(&self, paths: &[PathBuf], force: bool) -> Result<(), AccountsError> {
        let live = self.in_places(paths)?;
        if live.is_empty() {
            return Ok(());
        }
        if !force && live.iter().any(|occupant| !occupant.catalog) {
            let count = owners(&live).len();
            return Err(in_use(format!(
                "{count} running {} this account{}; stop {} first",
                if count == 1 {
                    "session uses"
                } else {
                    "sessions use"
                },
                names(&live),
                if count == 1 { "it" } else { "them" },
            )));
        }
        let mut stopping = BTreeSet::new();
        let owner_stops: Vec<_> = live
            .iter()
            .filter(|occupant| stopping.insert(occupant.key.clone()))
            .map(|occupant| (occupant.owner_stop)())
            .collect();
        join_all(owner_stops).await;
        let left = self.in_places(paths)?;
        let process_stops: Vec<_> = left
            .iter()
            .filter_map(|occupant| occupant.process_stop.as_ref().map(|stop| stop()))
            .collect();
        for stopped in join_all(process_stops).await {
            if let Err(error) = stopped {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "accounts.occupancy",
                    subsystem = "accounts",
                    outcome = "error",
                    "a process in an account folder didn't stop cleanly: {error}"
                );
            }
        }
        let left = self.in_places(paths)?;
        if left.is_empty() {
            return Ok(());
        }
        let count = left.len();
        Err(in_use(format!(
            "{count} {} this account after stopping{}; try again",
            if count == 1 {
                "process still uses"
            } else {
                "processes still use"
            },
            names(&left),
        )))
    }
}

fn in_use(message: String) -> AccountsError {
    AccountsError::Refused {
        code: Refusal::Busy,
        reason: "account_in_use",
        message,
    }
}

fn owners(occupants: &[LeaseOccupant]) -> Vec<&LeaseOccupant> {
    let mut seen = BTreeSet::new();
    occupants
        .iter()
        .filter(|occupant| seen.insert(occupant.key.as_str()))
        .collect()
}

fn names(occupants: &[LeaseOccupant]) -> String {
    let labels: Vec<&str> = owners(occupants)
        .into_iter()
        .map(|occupant| occupant.label.as_str())
        .filter(|label| !label.is_empty())
        .collect();
    if labels.is_empty() {
        String::new()
    } else {
        format!(" ({})", labels.join(", "))
    }
}

pub(crate) fn canonical_folder(env: &AccountsEnv, path: &Path) -> Result<PathBuf, AccountsError> {
    let plain = plain(path).ok_or_else(|| {
        AccountsError::io(
            "resolve",
            path,
            io::Error::other("the account folder isn't absolute"),
        )
    })?;
    env.guard_live(&plain)?;
    resolve(&plain).map_err(|error| AccountsError::io("resolve", &plain, error))
}
