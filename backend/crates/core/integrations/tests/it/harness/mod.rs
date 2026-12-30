mod antigravity;
mod antigravity_edges;
mod antigravity_features;
mod antigravity_fork;
mod antigravity_turns;
mod binaries;
mod captures;
mod claude;
mod contract;
mod pi;
mod rotation;

use minicode_harness::api::AgentGrant;
use minicode_testkit::contract::Fixture;
pub(super) use minicode_testkit::harness_helpers::{
    HeldEnd, Seen, agent_grant, all_gone, assert_checked, assert_skips_only,
    cli_and_grandchild_gone, end_at_partial, events, model_config, position, position_of, prompt,
    settled, skips, started, watched,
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
