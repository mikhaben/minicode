use gpui::App;
use minicode_app_client::rules::stop_all::ComposerStopScope;
use minicode_connection::link::CommandError;

use super::SessionView;

impl SessionView {
    pub(super) fn has_cancel_target(&self, cx: &App) -> bool {
        !matches!(self.composer.read(cx).stop_scope(), ComposerStopScope::None)
    }

    pub(super) fn restore_after_refusal(&self, error: &CommandError, cx: &App) -> bool {
        let uncertain = match error {
            CommandError::Uncertain { .. } => true,
            CommandError::Server(error) => error.uncertain,
            _ => false,
        };
        !uncertain && self.composer.read(cx).is_empty(cx)
    }
}
