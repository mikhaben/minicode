#[cfg(test)]
mod capture_tests;
mod detail;
pub mod device;
pub mod state;
#[cfg(test)]
mod tests;
pub mod view;

pub use state::{
    JobDisplayState, LOG_VIEW_MAX_BYTES, LogBuffer, can_discard_checkout, can_stop, classify_job,
    is_discarding_checkout, is_job_machine_offline, is_remote_child_active_state,
    local_output_notice, machine_slots_label, remote_child_state_label, remote_state_str_label,
};
pub use view::JobsView;
