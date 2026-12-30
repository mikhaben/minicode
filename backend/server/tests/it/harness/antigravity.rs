use std::path::PathBuf;

use minicode_harness::api::{HarnessError, OpenRequest};
use minicode_integrations::antigravity;
pub(super) use minicode_testkit::antigravity_lab::{Lab, MODEL, Run, approval, scenario_path};

use crate::support::{FAKE, guard};

pub(super) fn new_lab() -> Lab {
    Lab::new(PathBuf::from(FAKE), guard())
}

pub(super) async fn open_run(request: OpenRequest) -> Result<Run, HarnessError> {
    Run::open(&*antigravity::harness(), request).await
}
