pub mod update_notice;
#[cfg(test)]
pub(crate) mod workspace_tests;

pub use minicode_inbox::{Inbox, InboxEvent, Saved, linked_panel, links, project_rows, state};

#[cfg(test)]
pub(crate) mod control_tests {
    pub(crate) use minicode_app_core::testing::keyboard::tab_activate;
}
