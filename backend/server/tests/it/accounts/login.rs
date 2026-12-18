use minicode_client::RawRequest;
use serde_json::Value;

pub(crate) fn request(method: &str, params: Value) -> RawRequest {
    RawRequest {
        method: method.to_owned(),
        params,
        command_id: None,
        env: None,
    }
}
