pub mod agents;
pub mod api;
pub mod attributes;
pub mod catalog;
mod catalog_work;
pub mod command;
pub mod core;
pub mod decide;
pub(crate) mod delete;
pub(crate) mod effects;
pub mod errors;
pub(crate) mod fallback;
pub(crate) mod history;
pub mod launcher;
pub mod media;
pub mod metadata;
pub const SCHEMA: &str = include_str!("schema.sql");

pub mod module;
pub(crate) mod native;
pub mod park;
#[cfg(test)]
mod perf;
pub mod ports;
pub(crate) mod projects;
pub(crate) mod provenance;
pub mod read;
mod recent;
pub(crate) mod recovery;
pub(crate) mod removals;
pub(crate) mod run;
pub mod store;
pub(crate) mod sync;
#[cfg(test)]
mod sync_tests;
pub mod text_runs;
pub(crate) mod topics;

pub use projects::{BranchSwitchGuard, CheckoutHold, is_mascot_id};
