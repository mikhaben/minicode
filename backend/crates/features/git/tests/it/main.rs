#![allow(
    clippy::unwrap_used,
    reason = "helpers outside `#[test]` functions unwrap too; a failed unwrap is a failed test"
)]

mod checkpoints;
mod support;
mod workspace;
