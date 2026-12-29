use minicode_connection::minicode_client::ClientOptions;
use minicode_connection::minicode_protocol::{AppId, ClientKind, EDITOR_PREFLIGHT_FEATURE};

pub const BINARY_FEATURE: &str = "binary";
pub const TERMINAL_FEATURE: &str = "terminal-v1";

pub fn client_options() -> ClientOptions {
    let release = minicode_release::app_release(env!("CARGO_PKG_VERSION"));
    ClientOptions {
        device: None,
        version: release.version,
        stamp: release.stamp,
        id: "minicode-native".into(),
        kind: ClientKind::Desktop,
        name: "Minicode".into(),
        app: Some(AppId::MINICODE),
        grant: None,
        features: [BINARY_FEATURE, TERMINAL_FEATURE, EDITOR_PREFLIGHT_FEATURE]
            .map(str::to_owned)
            .to_vec(),
        observer: None,
    }
}
