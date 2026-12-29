pub mod actions;
pub mod branch_picker;
pub mod changes;
pub mod commit_diff;
mod commit_message;
pub mod create_worktree;
pub mod diff_loader;
pub mod diff_view;
pub mod history;
pub use minicode_app_core::index_changes;
pub(crate) use minicode_app_core::problem::problem;
pub(crate) use minicode_app_core::resource;
#[cfg(test)]
mod resource_tests;
pub mod session_changes;
pub mod working_tree_diff;
pub mod workspace_picker;
pub mod worktree_picker;
pub mod worktrees;
