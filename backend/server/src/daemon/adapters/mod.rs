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

pub(crate) fn decode_saved_machines(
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::decode_saved_machines;

    #[test]
    fn decode_saved_machines_reads_top_level_array_and_rejects_object_wrapper() {
        let valid = json!([{
            "id": "m1",
            "name": "box",
            "environmentId": "env-box",
            "target": "aarch64-apple-darwin",
            "createdAt": 1,
            "ssh": { "target": "user@box" },
            "connection": "connected"
        }]);
        let decoded = decode_saved_machines(valid).expect("top-level array must decode");
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].id, "m1");
        assert_eq!(decoded[0].name, "box");

        let wrapped = json!({ "machines": [] });
        assert!(
            decode_saved_machines(wrapped).is_err(),
            "wrapped object must fail loudly instead of returning an empty list"
        );
    }
}
