use std::path::PathBuf;

use minicode_kernel::GuardConfig;
use minicode_protocol::HarnessId;
use minicode_runtime::settings::KnownIds;
pub use minicode_testkit::support::WAIT;

pub mod test_module {
    pub use minicode_testkit::support::WAIT;
}

pub mod logs {
    pub use minicode_testkit::trace_capture::Captured;
}

pub fn guard() -> GuardConfig {
    GuardConfig {
        guard_exe: PathBuf::from("scripted-guard"),
        admission: None,
    }
}

pub fn known_ids() -> KnownIds {
    KnownIds {
        harnesses: ["claude", "codex", "opencode", "pi", "antigravity"]
            .into_iter()
            .map(HarnessId::new)
            .collect(),
    }
}
