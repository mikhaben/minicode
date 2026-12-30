pub mod access_picker;
pub mod activity;
pub mod app;
pub mod app_menu;
#[cfg(target_os = "macos")]
pub mod artifact_window;
pub mod artifacts;
pub mod automations;
pub mod composer;
pub mod composer_files;
pub mod composer_menus;
pub mod confirm;
pub use minicode_app_core::device;
pub mod drafts;
pub mod drive;
pub mod fallback_chain;
pub mod files {
    pub use minicode_files::{document_preview, editor_pane, file_actions, preview, tree};
}
#[cfg(all(test, target_os = "macos"))]
mod files_capture_tests;
pub mod glass;
pub mod inbox;
pub mod jobs;
pub mod link_preview;
pub mod listing;
pub use minicode_app_core::live;
pub use minicode_app_core::machine;
pub mod machine_services;
pub mod model_picker;
pub mod nav;
pub mod new_session;
pub mod notes;
pub mod notice;
pub mod notifications;
pub mod objective_editor;
pub mod offline;
pub mod overlays;
pub mod overview;
pub mod palette;
pub mod parent_pill;
pub mod photos;
pub mod pins;
pub mod plugin_buttons;
pub mod project_appearance;
pub mod project_picker;
pub mod prompt_history;
pub mod question_form;
pub mod quick_composer;
pub mod rail;
pub mod remote_project;
pub mod reset_requests;
pub mod restore;
pub mod restore_update;
pub use minicode_app_core::scope;
pub use minicode_app_core::session_notice;
pub mod session_review;
pub mod session_view;
pub mod sessions;
pub mod settings;
pub use minicode_app_core::shortcuts;
pub mod source_control {
    pub use minicode_app_core::index_changes;
    pub(crate) use minicode_app_core::problem::problem;
    pub(crate) use minicode_app_core::resource;
    pub use minicode_source_control::{actions, changes, commit_diff, history, working_tree_diff};
}
#[cfg(test)]
mod source_control_resource_tests;
pub mod subagent_tab;
pub mod swatches;
pub mod task_card;
pub mod terminal;
pub mod transcript;
pub mod transcript_find;
pub mod transcript_prefs;
pub mod usage_footer;
pub mod usage_limit;
pub mod video;
pub mod window;
pub mod workspace;

#[cfg(test)]
#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

impl minicode_inbox::visibility::InboxVisibilityHost for crate::workspace::Workspace {
    fn inbox_shown(&self, id: gpui::EntityId) -> bool {
        self.inbox_shown(id)
    }
}
