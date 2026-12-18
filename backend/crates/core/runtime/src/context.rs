use std::path::PathBuf;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::blobs::BlobStore;
use super::fence::WorkFence;
use super::grant::GrantScope;
use super::presence::DesktopPresence;
use super::requests::ClientRequests;
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{ClientId, Clock, CommandId};
use minicode_platform::store::Store;
use minicode_protocol::{AppId, ClientKind, Namespace};

#[derive(Clone)]
pub struct ModuleContext {
    pub store: Store,
    pub fence: WorkFence,
    pub clock: Clock,
    pub data_dir: PathBuf,
    pub namespace: Namespace,
    pub desktops: DesktopPresence,
    pub requests: ClientRequests,
    pub blobs: Arc<dyn BlobStore>,
}

pub const BINARY_FEATURE: &str = "binary";

pub const TERMINAL_FEATURE: &str = "terminal-v1";

#[derive(Debug, Clone)]
pub struct CallContext {
    pub client: ClientInfo,
    pub connection: u64,
    pub env: Option<String>,
    pub grant: Option<GrantScope>,
    pub command_id: Option<CommandId>,
    pub cancel: CancellationToken,
}

impl CallContext {
    pub fn owner(&self, call_app: Option<&AppId>) -> Result<AppId, BackendError> {
        match (self.client.app, call_app) {
            (Some(connection), Some(asked)) if connection != *asked => {
                Err(app_mismatch(connection, *asked))
            }
            (Some(connection), _) => Ok(connection),
            (None, Some(asked)) => Ok(*asked),
            (None, None) => Err(BackendError::new(ErrorCode::BadRequest, "app is required")),
        }
    }
}

pub fn app_mismatch(connection: AppId, asked: AppId) -> BackendError {
    BackendError::new(
        ErrorCode::Forbidden,
        format!("this connection is app {connection}, the call names app {asked}"),
    )
    .with_reason("app_mismatch")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientInfo {
    pub id: ClientId,
    pub kind: ClientKind,
    pub name: String,
    pub app: Option<AppId>,
    pub features: Vec<String>,
    pub connected_at: i64,
    pub focused_at: Option<i64>,
    pub window: Option<String>,
    pub via: Via,
    pub device: Option<String>,
}

impl ClientInfo {
    pub fn has_feature(&self, feature: &str) -> bool {
        self.features.iter().any(|offered| offered == feature)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Via {
    Socket,
    Webview,
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn call(kind: ClientKind, app: Option<AppId>) -> CallContext {
        CallContext {
            client: ClientInfo {
                id: ClientId("client".to_owned()),
                kind,
                name: "test".to_owned(),
                app,
                features: vec![],
                connected_at: 0,
                focused_at: None,
                window: None,
                via: Via::Socket,
                device: None,
            },
            connection: 1,
            env: None,
            grant: None,
            command_id: None,
            cancel: CancellationToken::new(),
        }
    }

    #[test]
    fn owner_is_the_connections_app_or_the_bridges_param() {
        let minibot = AppId::new("minibot");
        let ui = call(ClientKind::Desktop, Some(AppId::MINICODE));
        assert_eq!(ui.owner(None).unwrap(), AppId::MINICODE);
        assert_eq!(ui.owner(Some(&AppId::MINICODE)).unwrap(), AppId::MINICODE);
        let refused = ui.owner(Some(&minibot)).unwrap_err();
        assert_eq!(
            (refused.code, refused.reason.as_deref()),
            (ErrorCode::Forbidden, Some("app_mismatch"))
        );
        let bridge = call(ClientKind::Bridge, None);
        assert_eq!(bridge.owner(Some(&minibot)).unwrap(), minibot);
        let refused = bridge.owner(None).unwrap_err();
        assert_eq!(
            (refused.code, refused.message.as_str()),
            (ErrorCode::BadRequest, "app is required")
        );
    }
}
