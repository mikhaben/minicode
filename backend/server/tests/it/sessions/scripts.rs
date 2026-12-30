use minicode_harness::admission::RotationRequest;
pub(crate) use minicode_testkit::session_helpers::{
    claude_fake, continues, ended, rotation_request, text, tool,
};

use super::Engine;

pub(crate) async fn prepared(engine: &Engine, request: &RotationRequest) {
    let work = async {
        while !engine
            .core()
            .prepare_rotation(request.clone())
            .await
            .unwrap()
            .ready
        {
            tokio::task::yield_now().await;
        }
    };
    tokio::time::timeout(crate::support::test_module::WAIT, work)
        .await
        .expect("rotation did not park its members");
}
