use minicode_kernel::error::BackendError;
use minicode_protocol::Topic;
use minicode_protocol::backend::BackendStatusTopic;
use minicode_runtime::storage::{StorageUse, refusal};
use tokio_util::sync::CancellationToken;

use super::{RemoteHost, within};

pub(super) async fn admitted_by_its_disk(
    host: &dyn RemoteHost,
    stop: &CancellationToken,
) -> Result<(), BackendError> {
    if !host
        .topics()
        .iter()
        .any(|topic| topic == BackendStatusTopic::NAME)
    {
        return Ok(());
    }
    let what = format!("{} {}", host.name(), BackendStatusTopic::NAME);
    match within(stop, &what, false, host.storage()).await? {
        Some(storage) => refusal(host.name(), &storage, StorageUse::AutomationRun),
        None => Ok(()),
    }
}
