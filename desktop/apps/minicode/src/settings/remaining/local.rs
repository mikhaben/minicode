use super::super::PreferencesStore;
use gpui::{App, Global};

pub const NOTES: &str = "monocode.notesEnabled";
pub const SOUNDS: &str = "monocode.sounds";
pub const SUPPRESS_ASYNC_ASK_NOTICES: &str = "monocode.suppressAsyncAskNotices";
pub const REVEAL_UNSUPPORTED_FILES: &str = "minicode.revealUnsupportedFiles";
pub use minicode_app_client::rules::quick_shortcut::QUICK_COMPOSER_ENABLED_KEY as QUICK_COMPOSER;
pub const DIFF_VIEWER: &str = "monocode.diffViewer";

#[derive(Clone, Debug, PartialEq)]
pub struct Local {
    pub notes: bool,
    pub sounds: bool,
    pub suppress_async_ask_notices: bool,
    pub reveal_unsupported_files: bool,
    pub quick_composer: bool,
    pub diff_viewer: String,
    pub follow_up: String,
    pub undo_send: bool,
}
impl Global for Local {}

impl Local {
    pub fn load(store: &PreferencesStore) -> Self {
        let store = store.borrow();
        let flag =
            |key| minicode_app_client::rules::appearance_prefs::parse_flag(store.get(key), true);
        Self {
            notes: flag(NOTES),
            sounds: flag(SOUNDS),
            suppress_async_ask_notices: minicode_app_client::rules::appearance_prefs::parse_flag(
                store.get(SUPPRESS_ASYNC_ASK_NOTICES),
                false,
            ),
            reveal_unsupported_files: minicode_app_client::rules::appearance_prefs::parse_flag(
                store.get(REVEAL_UNSUPPORTED_FILES),
                false,
            ),
            quick_composer: flag(QUICK_COMPOSER),
            diff_viewer: if store.get(DIFF_VIEWER) == Some("unified") {
                "unified"
            } else {
                "editor"
            }
            .into(),
            follow_up: if store.follow_up()
                == minicode_connection::minicode_protocol::settings::FollowUpBehavior::Queue
            {
                "queue"
            } else {
                "steer"
            }
            .into(),
            undo_send: store.undo_send(),
        }
    }

    pub fn write(
        store: &PreferencesStore,
        key: &str,
        value: &str,
        cx: &mut App,
    ) -> Result<(), String> {
        store.borrow_mut().set(key, value)?;
        let local = Self::load(store);
        let changed = cx.try_global::<Self>() != Some(&local);
        cx.set_global(local);
        if changed {
            minicode_ui::redraw::redraw_windows(cx);
        }
        if key == QUICK_COMPOSER {
            crate::quick_composer::panel::apply_settings(store, cx)?;
        }
        Ok(())
    }
}
