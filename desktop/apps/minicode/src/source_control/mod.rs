pub mod actions;
pub mod branch_picker;
pub mod changes;
pub mod commit_diff;
mod commit_message;
pub mod create_worktree;
pub mod diff_loader;
pub mod diff_view;
pub mod history;
pub mod index_changes;
pub(crate) mod resource;
pub mod session_changes;
pub mod working_tree_diff;
pub mod workspace_picker;
pub mod worktree_picker;
pub mod worktrees;

use minicode_connection::link::CommandError;

pub(crate) fn problem(error: CommandError) -> String {
    match error {
        CommandError::Server(error) => error.message,
        other => other.to_string(),
    }
}
