use futures::future::BoxFuture;
use minicode_harness::admission::{
    RotationOutcome, RotationPreparation, RotationRequest, RotationSessions,
};
use minicode_kernel::error::BackendError;
use minicode_sessions::api::SessionsApi;
use tokio::sync::watch;

pub struct SessionRotation(pub SessionsApi);

impl RotationSessions for SessionRotation {
    fn changes(&self) -> watch::Receiver<()> {
        self.0.rotation_changes()
    }
    fn pending(&self) -> BoxFuture<'_, Result<Vec<RotationRequest>, BackendError>> {
        Box::pin(self.0.rotation_pending())
    }
    fn prepare(
        &self,
        request: RotationRequest,
    ) -> BoxFuture<'_, Result<RotationPreparation, BackendError>> {
        Box::pin(self.0.prepare_rotation(request))
    }
    fn finish(
        &self,
        request: RotationRequest,
        outcome: RotationOutcome,
    ) -> BoxFuture<'_, Result<RotationPreparation, BackendError>> {
        Box::pin(self.0.finish_rotation(request, outcome))
    }
    fn refusals(
        &self,
        provider: minicode_protocol::accounts::AccountProvider,
        place_id: String,
        credential: String,
    ) -> BoxFuture<'_, Result<Vec<String>, BackendError>> {
        Box::pin(self.0.rotation_refusals(provider, place_id, credential))
    }
    fn rotation_models(
        &self,
        provider: minicode_protocol::accounts::AccountProvider,
        place_id: String,
        refused_only: bool,
    ) -> BoxFuture<'_, Result<Vec<String>, BackendError>> {
        Box::pin(self.0.rotation_models(provider, place_id, refused_only))
    }
    fn explain(
        &self,
        provider: minicode_protocol::accounts::AccountProvider,
        reasons: Vec<(String, String)>,
    ) -> BoxFuture<'_, Result<(), BackendError>> {
        Box::pin(self.0.explain_rotation(provider, reasons))
    }
    fn rotation_off(
        &self,
        provider: minicode_protocol::accounts::AccountProvider,
    ) -> BoxFuture<'_, Result<(), BackendError>> {
        Box::pin(self.0.rotation_off(provider))
    }
}
