#[cfg(test)]
pub(crate) mod capture_tests;
mod detail;
pub mod device;
mod machine_filter;
mod output;
pub(crate) mod row;
mod sidebar;
pub mod state;
#[cfg(test)]
mod tests;
pub mod view;

pub use view::JobsView;

pub(crate) const JOBS_ICON: minicode_ui::icon::HugeIcon = minicode_ui::icon::HugeIcon::ListEnd;
