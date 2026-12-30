mod antigravity;
mod antigravity_edits;
mod antigravity_edits_stop;
mod antigravity_fallback;
mod antigravity_features;
mod antigravity_flow;
mod antigravity_poisoned;
mod codex;
mod golden;
mod opencode;
mod opencode_stop;

use minicode_harness::api::AgentGrant;
pub(super) use minicode_testkit::captures;
pub(super) use minicode_testkit::contract::{Fixture, process_alive};
pub(super) use minicode_testkit::harness_helpers::{
    HeldEnd, Seen, agent_grant, all_gone, assert_checked, assert_full_report,
    cli_and_grandchild_gone, end_at_partial, events, model_config, position, position_of, prompt,
    settled, skips, started, text_outcome, watched,
};
pub(super) use minicode_testkit::recorder;

pub(super) fn foreign_environment(
    fixture: &mut Fixture,
    foreign: &[(&str, &str)],
    grant: AgentGrant,
) {
    minicode_testkit::harness_helpers::foreign_environment(
        fixture,
        foreign,
        grant,
        &crate::support::native_place(),
    );
}
