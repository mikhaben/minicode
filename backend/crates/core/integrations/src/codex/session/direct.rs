use super::*;

impl CodexSession {
    pub(super) async fn message(&self, op: NativeAgentOperation) -> NativeAdmission {
        let receipt = match self.shared.core().direct_message(&self.shared.rpc, &op) {
            Ok(receipt) => receipt,
            Err(refusal) => return refusal,
        };
        let result = tokio::time::timeout(REQUEST_TIMEOUT, receipt).await;
        if let Ok(Ok(outcome)) = result {
            return outcome;
        }
        self.shared.core().forget_message(&op.operation_id);
        NativeAdmission::Uncertain {
            message: "Codex did not confirm delivery. Check the subagent before sending again."
                .into(),
        }
    }
}
