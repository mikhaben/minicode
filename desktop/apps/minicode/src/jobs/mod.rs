mod detail;
pub mod state;
#[cfg(test)]
mod tests;
pub mod view;

pub use state::{
    JobDisplayState, LOG_VIEW_MAX_BYTES, LogBuffer, can_stop, classify_job, local_output_notice,
    machine_slots_label,
};
pub use view::JobsView;
