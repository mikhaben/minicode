#![allow(
    clippy::unwrap_used,
    reason = "helpers outside `#[test]` functions unwrap too; a failed unwrap is a failed test"
)]

mod accounts;
mod artifacts;
mod automations;
mod backend;
mod blobs;
mod checkpoints;
mod client;
mod context;
mod daemon;
mod flow;
mod forges;
mod fs;
mod harness;
mod harness_updates;
mod inbox;
mod inventory;
mod jobs;
mod minibot;
mod monitor;
mod organization;
mod ownership;
mod plugins;
mod process;
mod projects;
mod protocol;
mod providers;
mod pty;
mod remote;
mod remote_agents;
mod sessions;
mod settings;
mod storage;
mod store;
mod support;
mod terminals;
mod testkit;
mod text_runs;
mod transcript;
mod transport;
mod workspace;
