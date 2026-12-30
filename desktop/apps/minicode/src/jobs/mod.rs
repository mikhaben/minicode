#[cfg(test)]
pub(crate) mod capture_tests;
mod detail;
pub mod device;
mod machine_filter;
mod output;
pub(crate) mod row;
pub mod state;
#[cfg(test)]
mod tests;
pub mod view;

pub use view::JobsView;

pub(crate) const HISTORY_LIMIT: u32 = 50;
