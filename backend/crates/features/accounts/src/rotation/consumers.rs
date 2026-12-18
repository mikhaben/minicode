use std::sync::PoisonError;
use std::time::Duration;

use super::super::Provider;
use super::super::operations::AccountOperations;

const LEASE_TABLE_RECHECK: Duration = Duration::from_secs(1);

pub(super) fn hold(ops: &AccountOperations, provider: Provider, place: &str) {
    ops.rotation
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .consumer_held
        .push((provider, place.to_owned()));
}

pub(super) fn take(ops: &AccountOperations) -> Vec<(Provider, String)> {
    std::mem::take(
        &mut ops
            .rotation
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .consumer_held,
    )
}

pub(super) async fn one_left(ops: &AccountOperations, held: &[(Provider, String)]) {
    if held.is_empty() {
        return std::future::pending().await;
    }
    loop {
        tokio::time::sleep(LEASE_TABLE_RECHECK).await;
        for (provider, place) in held {
            match ops.rotation_consumers(*provider, place).await {
                Ok((_, blockers)) if !blockers.is_empty() => {}
                _ => return,
            }
        }
    }
}
