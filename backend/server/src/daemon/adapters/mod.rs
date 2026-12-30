pub(crate) mod automations;
pub(crate) mod context;
pub(crate) mod jobs;
pub(crate) mod links;
pub(crate) mod machines;
pub(crate) mod notices;
pub(crate) mod opencode_keys;
pub(crate) mod plugins;
mod project_files;
pub(crate) mod push;
pub(crate) mod remote_agents;
pub(crate) mod rotation;
pub(crate) mod session_hooks;
mod usage;

pub(crate) use project_files::WorkspaceProjectFiles;
pub(crate) use usage::{AccountUsageObservations, AccountUsageResets, CachedAgentUsage};

pub fn decode_saved_machines(
    value: serde_json::Value,
) -> Result<Vec<minicode_protocol::remote::Machine>, minicode_kernel::error::BackendError> {
    serde_json::from_value(value).map_err(|error| {
        minicode_kernel::error::BackendError::new(
            minicode_kernel::error::ErrorCode::Internal,
            format!("cannot decode machines topic snapshot: {error}"),
        )
    })
}

pub(crate) fn saved_machines(
    remote: &minicode_remote::setup::RemoteService,
) -> Result<Vec<minicode_protocol::remote::Machine>, minicode_kernel::error::BackendError> {
    let value = remote.machines().borrow().data.to_value();
    decode_saved_machines(value)
}
