use minicode_harness::api::SIGNAL_CHANNEL_CAPACITY;
use minicode_harness::shared::jsonrpc::RpcOptions;

pub(super) fn options(label: &'static str) -> RpcOptions {
    RpcOptions {
        header: false,
        label,
        incoming_capacity: SIGNAL_CHANNEL_CAPACITY,
    }
}
